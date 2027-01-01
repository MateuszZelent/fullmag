#include "frequency_domain/driven_response_solver.hpp"
#include "fullmag_fem.h"

#include "cpu/frequency_domain/dense_driven_response.hpp"
#include "cpu/frequency_domain/production_cpu_driven_response.hpp"
#include "cpu/frequency_domain/bernstein_two_level.hpp"
#include "cpu/frequency_domain/bernstein_poisson.hpp"
#include "frequency_domain/canonical_digest.hpp"
#include "frequency_domain/linearized_dynamic_pencil.hpp"
#include "gpu/frequency_domain/driven_response_cudss.hpp"

#include <algorithm>
#include <array>
#include <cerrno>
#include <cstdarg>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <limits>
#include <memory>
#include <new>
#include <string>
#include <type_traits>
#include <vector>

#if defined(_WIN32)
#include <direct.h>
#else
#include <sys/stat.h>
#include <sys/types.h>
#endif

#if FULLMAG_HAS_CUDA_RUNTIME
extern "C" int fullmag_fem_frequency_domain_apply_mfem_gpu_operator(
    unsigned long long node_count,
    unsigned long long tangent_dof_count,
    const fullmag::fem::frequency_domain::TangentFrameNode *nodes,
    int exchange_enabled,
    const fullmag::fem::frequency_domain::TangentOperatorEdgeBlock *exchange_edges,
    unsigned long long exchange_edge_count,
    int zeeman_enabled,
    const double h_ext_a_per_m[3],
    int uniaxial_anisotropy_enabled,
    const double uniaxial_anisotropy_axis[3],
    double uniaxial_anisotropy_field_a_per_m,
    const double *alpha_per_node,
    const double *demag_tangent,
    double alpha,
    double gamma0,
    const double *tangent_in,
    double *out_stiffness,
    double *out_mass,
    char *error_message,
    unsigned long long error_message_len);
extern "C" int fullmag_fem_frequency_domain_create_mfem_gpu_operator_context(
    unsigned long long node_count,
    unsigned long long tangent_dof_count,
    const fullmag::fem::frequency_domain::TangentFrameNode *nodes,
    int exchange_enabled,
    const fullmag::fem::frequency_domain::TangentOperatorEdgeBlock *exchange_edges,
    unsigned long long exchange_edge_count,
    int zeeman_enabled,
    const double h_ext_a_per_m[3],
    int uniaxial_anisotropy_enabled,
    const double uniaxial_anisotropy_axis[3],
    double uniaxial_anisotropy_field_a_per_m,
    const double *alpha_per_node,
    int dmi_enabled,
    const fullmag::fem::frequency_domain::MfemDmiElementTangentData *dmi_elements,
    unsigned long long dmi_element_count,
    const double *dmi_lumped_mass,
    const double *dmi_ms_field,
    double dmi_uniform_ms,
    double alpha,
    double gamma0,
    void **out_context,
    char *error_message,
    unsigned long long error_message_len);
extern "C" int fullmag_fem_frequency_domain_set_mfem_gpu_operator_physics(
    void *opaque_context,
    const double *exchange_inv_mu0_ms_volume,
    unsigned long long exchange_inv_mu0_ms_volume_len,
    const double *static_h_eff_parallel_a_per_m,
    unsigned long long static_h_eff_parallel_len,
    char *error_message,
    unsigned long long error_message_len);
extern "C" int fullmag_fem_frequency_domain_apply_mfem_gpu_operator_context(
    void *opaque_context,
    const double *demag_tangent,
    const double *tangent_in,
    double *out_stiffness,
    double *out_mass,
    char *error_message,
    unsigned long long error_message_len);
extern "C" void fullmag_fem_frequency_domain_destroy_mfem_gpu_operator_context(
    void *opaque_context);
struct FullmagFemGpuDeviceKrylovStats {
    unsigned long long completed_frequency_count;
    unsigned long long total_iteration_count;
    unsigned long long max_iterations_for_frequency;
    unsigned long long operator_apply_count;
    unsigned long long gmres_restart_count;
    unsigned long long per_matvec_h2d_count;
    unsigned long long per_matvec_d2h_count;
    unsigned long long solution_d2h_count;
};
extern "C" int fullmag_fem_frequency_domain_solve_mfem_gpu_device_krylov(
    void *opaque_context,
    const double *frequencies_hz,
    unsigned long long frequency_count,
    double angular_frequency_sign,
    const double *drive_real,
    const double *drive_imag,
    const unsigned long long *static_periodic_rep_node,
    const unsigned long long *static_periodic_rep_count,
    const unsigned long long *floquet_pair_nodes,
    const double *floquet_pair_phases,
    unsigned long long floquet_pair_count,
    double relative_tolerance,
    double absolute_tolerance,
    unsigned long long max_iterations,
    unsigned long long restart_iterations,
    int (*cancel_requested)(void *user_data),
    void *cancel_user_data,
    double *out_response_real,
    double *out_response_imag,
    double *out_residual_l2,
    double *out_relative_residual_l2,
    FullmagFemGpuDeviceKrylovStats *out_stats,
    char *error_message,
    unsigned long long error_message_len);
#endif

namespace fullmag::fem::frequency_domain {

namespace {

char *duplicate_string(const char *value) noexcept
{
    if (value == nullptr) {
        value = "";
    }
    const std::size_t length = std::strlen(value);
    char *copy = new (std::nothrow) char[length + 1];
    if (copy == nullptr) {
        return nullptr;
    }
    std::memcpy(copy, value, length + 1);
    return copy;
}

bool append_format(std::string &out, char error_message[128], const char *format, ...) noexcept
{
    va_list args;
    va_start(args, format);
    va_list args_copy;
    va_copy(args_copy, args);
    const int needed = std::vsnprintf(nullptr, 0, format, args);
    va_end(args);
    if (needed < 0) {
        std::snprintf(error_message, 128, "failed to format frequency response JSON");
        va_end(args_copy);
        return false;
    }
    std::vector<char> buffer(static_cast<std::size_t>(needed) + 1);
    const int written = std::vsnprintf(buffer.data(), buffer.size(), format, args_copy);
    va_end(args_copy);
    if (written < 0 || written != needed) {
        std::snprintf(error_message, 128, "failed to write formatted frequency response JSON");
        return false;
    }
    out.append(buffer.data(), static_cast<std::size_t>(needed));
    return true;
}

bool production_gpu_frequency_response_uses_hybrid_cpu_poisson(
    const DrivenFrequencyResponseSolveRequest *request = nullptr) noexcept
{
    if (request != nullptr) {
        const std::uint32_t mode_flag =
            (request->reserved_contract_flags & FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK) >>
            FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT;
        if (mode_flag == FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_DEVICE) {
            return false;
        }
        if (mode_flag == FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON) {
            return true;
        }
    }
    auto trimmed_env = [](const char *name) -> std::string {
        const char *raw = std::getenv(name);
        if (raw == nullptr) {
            return {};
        }
        std::string value(raw);
        value.erase(
            value.begin(),
            std::find_if(
                value.begin(),
                value.end(),
                [](unsigned char ch) { return !std::isspace(ch); }));
        value.erase(
            std::find_if(
                value.rbegin(),
                value.rend(),
                [](unsigned char ch) { return !std::isspace(ch); })
                .base(),
            value.end());
        return value;
    };
    std::string mode = trimmed_env("FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE");
    if (mode.empty()) {
        mode = trimmed_env("FULLMAG_FEM_GPU_DEMAG_MODE");
    }
    if (mode.empty()) {
        return false;
    }
    std::transform(
        mode.begin(),
        mode.end(),
        mode.begin(),
        [](unsigned char ch) {
            return static_cast<char>(std::tolower(ch));
        });
    return mode == "hybrid_cpu_poisson" ||
        mode == "hybrid" ||
        mode == "compat";
}

const char *frequency_response_uses_gpu_poisson_json(
    bool production_gpu,
    const DrivenFrequencyResponseSolveRequest *request = nullptr) noexcept
{
    return production_gpu && !production_gpu_frequency_response_uses_hybrid_cpu_poisson(request)
        ? "true"
        : "false";
}

const char *frequency_response_demag_operator_mode(
    bool production_gpu,
    const DrivenFrequencyResponseSolveRequest *request = nullptr) noexcept
{
    if (!production_gpu) {
        return "host_mfem_poisson_provider";
    }
    return production_gpu_frequency_response_uses_hybrid_cpu_poisson(request)
        ? "hybrid_cpu_poisson"
        : "device_hypre_poisson";
}

const char *frequency_response_hypre_execution_policy(
    bool production_gpu,
    const DrivenFrequencyResponseSolveRequest *request = nullptr) noexcept
{
    return production_gpu && !production_gpu_frequency_response_uses_hybrid_cpu_poisson(request)
        ? "device"
        : "host";
}

const char *frequency_response_demag_provider_residency(
    bool production_gpu,
    const DrivenFrequencyResponseSolveRequest *request = nullptr) noexcept
{
    return production_gpu && !production_gpu_frequency_response_uses_hybrid_cpu_poisson(request)
        ? "gpu"
        : "cpu";
}

std::string escape_json_string(const char *value)
{
    std::string escaped;
    if (value == nullptr) {
        return escaped;
    }
    for (const char *cursor = value; *cursor != '\0'; ++cursor) {
        switch (*cursor) {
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
            escaped += *cursor;
            break;
        }
    }
    return escaped;
}

std::uint32_t sha256_rotr(std::uint32_t value, std::uint32_t shift) noexcept
{
    return (value >> shift) | (value << (32u - shift));
}

std::string sha256_hex(const std::string &input)
{
    static constexpr std::uint32_t k[64] = {
        0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u,
        0x3956c25bu, 0x59f111f1u, 0x923f82a4u, 0xab1c5ed5u,
        0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u,
        0x72be5d74u, 0x80deb1feu, 0x9bdc06a7u, 0xc19bf174u,
        0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu,
        0x2de92c6fu, 0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau,
        0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u,
        0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u,
        0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu, 0x53380d13u,
        0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u,
        0xa2bfe8a1u, 0xa81a664bu, 0xc24b8b70u, 0xc76c51a3u,
        0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u,
        0x19a4c116u, 0x1e376c08u, 0x2748774cu, 0x34b0bcb5u,
        0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
        0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u,
        0x90befffau, 0xa4506cebu, 0xbef9a3f7u, 0xc67178f2u,
    };
    std::uint32_t h[8] = {
        0x6a09e667u,
        0xbb67ae85u,
        0x3c6ef372u,
        0xa54ff53au,
        0x510e527fu,
        0x9b05688cu,
        0x1f83d9abu,
        0x5be0cd19u,
    };

    std::vector<unsigned char> bytes(input.begin(), input.end());
    const std::uint64_t bit_length = static_cast<std::uint64_t>(bytes.size()) * 8ull;
    bytes.push_back(0x80u);
    while ((bytes.size() % 64u) != 56u) {
        bytes.push_back(0u);
    }
    for (int shift = 56; shift >= 0; shift -= 8) {
        bytes.push_back(static_cast<unsigned char>((bit_length >> shift) & 0xffu));
    }

    for (std::size_t chunk = 0; chunk < bytes.size(); chunk += 64u) {
        std::uint32_t w[64]{};
        for (std::size_t i = 0; i < 16; ++i) {
            const std::size_t offset = chunk + i * 4u;
            w[i] =
                (static_cast<std::uint32_t>(bytes[offset]) << 24u) |
                (static_cast<std::uint32_t>(bytes[offset + 1]) << 16u) |
                (static_cast<std::uint32_t>(bytes[offset + 2]) << 8u) |
                static_cast<std::uint32_t>(bytes[offset + 3]);
        }
        for (std::size_t i = 16; i < 64; ++i) {
            const std::uint32_t s0 =
                sha256_rotr(w[i - 15], 7u) ^
                sha256_rotr(w[i - 15], 18u) ^
                (w[i - 15] >> 3u);
            const std::uint32_t s1 =
                sha256_rotr(w[i - 2], 17u) ^
                sha256_rotr(w[i - 2], 19u) ^
                (w[i - 2] >> 10u);
            w[i] = w[i - 16] + s0 + w[i - 7] + s1;
        }

        std::uint32_t a = h[0];
        std::uint32_t b = h[1];
        std::uint32_t c = h[2];
        std::uint32_t d = h[3];
        std::uint32_t e = h[4];
        std::uint32_t f = h[5];
        std::uint32_t g = h[6];
        std::uint32_t hh = h[7];
        for (std::size_t i = 0; i < 64; ++i) {
            const std::uint32_t s1 =
                sha256_rotr(e, 6u) ^ sha256_rotr(e, 11u) ^ sha256_rotr(e, 25u);
            const std::uint32_t ch = (e & f) ^ ((~e) & g);
            const std::uint32_t temp1 = hh + s1 + ch + k[i] + w[i];
            const std::uint32_t s0 =
                sha256_rotr(a, 2u) ^ sha256_rotr(a, 13u) ^ sha256_rotr(a, 22u);
            const std::uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
            const std::uint32_t temp2 = s0 + maj;
            hh = g;
            g = f;
            f = e;
            e = d + temp1;
            d = c;
            c = b;
            b = a;
            a = temp1 + temp2;
        }
        h[0] += a;
        h[1] += b;
        h[2] += c;
        h[3] += d;
        h[4] += e;
        h[5] += f;
        h[6] += g;
        h[7] += hh;
    }

    char word_hex[9]{};
    std::string hex;
    hex.reserve(64);
    for (std::uint32_t word : h) {
        std::snprintf(word_hex, sizeof(word_hex), "%08x", word);
        hex += word_hex;
    }
    return hex;
}

std::size_t find_matching_json_object_end(
    const std::string &json,
    std::size_t object_start) noexcept
{
    bool in_string = false;
    bool escaped = false;
    int depth = 0;
    for (std::size_t cursor = object_start; cursor < json.size(); ++cursor) {
        const char c = json[cursor];
        if (in_string) {
            if (escaped) {
                escaped = false;
            } else if (c == '\\') {
                escaped = true;
            } else if (c == '"') {
                in_string = false;
            }
            continue;
        }
        if (c == '"') {
            in_string = true;
        } else if (c == '{') {
            ++depth;
        } else if (c == '}') {
            --depth;
            if (depth == 0) {
                return cursor + 1u;
            }
        }
    }
    return std::string::npos;
}

bool canonical_periodic_pairs_payload_for_hash(
    const std::string &json,
    std::string &out,
    char error_message[128])
{
    static constexpr const char *kPairsKey = "\"pairs\":[";
    const std::size_t pairs_key = json.find(kPairsKey);
    if (pairs_key == std::string::npos) {
        std::snprintf(error_message, 128, "periodic pairs artifact is missing pairs array");
        return false;
    }
    std::vector<std::string> pair_objects;
    std::size_t cursor = pairs_key + std::strlen(kPairsKey);
    while (cursor < json.size()) {
        while (cursor < json.size() && (json[cursor] == ',' || json[cursor] == ' ')) {
            ++cursor;
        }
        if (cursor >= json.size() || json[cursor] == ']') {
            break;
        }
        if (json[cursor] != '{') {
            std::snprintf(error_message, 128, "periodic pairs artifact has malformed pair object");
            return false;
        }
        const std::size_t object_end = find_matching_json_object_end(json, cursor);
        if (object_end == std::string::npos) {
            std::snprintf(error_message, 128, "periodic pairs artifact has unterminated pair object");
            return false;
        }
        pair_objects.push_back(json.substr(cursor, object_end - cursor));
        cursor = object_end;
    }
    std::sort(pair_objects.begin(), pair_objects.end());
    out = json.substr(0, pairs_key);
    out += kPairsKey;
    for (std::size_t i = 0; i < pair_objects.size(); ++i) {
        if (i > 0) {
            out += ",";
        }
        out += pair_objects[i];
    }
    out += "]";
    return true;
}

bool annotate_periodic_pairs_artifact_hash(std::string &json, char error_message[128])
{
    if (json.empty()) {
        return true;
    }
    if (json.find("\"pair_map_sha256\"") != std::string::npos) {
        return true;
    }
    std::string canonical_payload;
    if (!canonical_periodic_pairs_payload_for_hash(json, canonical_payload, error_message)) {
        return false;
    }
    static constexpr const char *kSchemaPrefix =
        "\"schema_version\":\"periodic_pairs.v1\",";
    const std::size_t insert_pos = json.find(kSchemaPrefix);
    if (insert_pos == std::string::npos) {
        std::snprintf(error_message, 128, "periodic pairs artifact is missing schema version");
        return false;
    }
    const std::string digest = sha256_hex(canonical_payload);
    const std::string field =
        std::string("\"pair_map_sha256\":\"sha256:") + digest +
        "\",\"pair_map_hash_canonicalization\":\"periodic_pairs.v1_without_hash_sorted_pairs\",";
    json.insert(insert_pos + std::strlen(kSchemaPrefix), field);
    return true;
}

bool append_sweep_progress_artifact_json(
    std::string &out,
    char error_message[128],
    const char *status,
    bool complete,
    const char *state,
    std::uint64_t total_frequency_points,
    std::uint64_t completed_frequency_points,
    std::uint64_t written_frequency_point_artifacts,
    const char *current_frequency_hz_json,
    bool partial_artifacts_available,
    const char *latest_artifact_manifest_path) noexcept
{
    std::string checkpoint_json;
    const char *current_frequency =
        current_frequency_hz_json != nullptr ? current_frequency_hz_json : "null";
    const char *manifest_path =
        latest_artifact_manifest_path != nullptr ? latest_artifact_manifest_path : "";
    if (!append_format(
            checkpoint_json,
            error_message,
            "{\"schema_version\":\"frequency_domain_sweep_progress.v1\","
            "\"status\":\"%s\","
            "\"complete\":%s,"
            "\"state\":\"%s\","
            "\"total_frequency_points\":%llu,"
            "\"completed_frequency_points\":%llu,"
            "\"written_frequency_point_artifacts\":%llu,"
            "\"current_frequency_hz\":%s,"
            "\"partial_artifacts_available\":%s,"
            "\"latest_artifact_manifest_path\":\"%s\"}",
            status,
            complete ? "true" : "false",
            state,
            static_cast<unsigned long long>(total_frequency_points),
            static_cast<unsigned long long>(completed_frequency_points),
            static_cast<unsigned long long>(written_frequency_point_artifacts),
            current_frequency,
            partial_artifacts_available ? "true" : "false",
            escape_json_string(manifest_path).c_str())) {
        return false;
    }
    return append_format(
        out,
        error_message,
        "{\"schema_version\":\"frequency_domain_sweep_progress.v1\","
        "\"status\":\"%s\","
        "\"complete\":%s,"
        "\"state\":\"%s\","
        "\"total_frequency_points\":%llu,"
        "\"completed_frequency_points\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"current_frequency_hz\":%s,"
        "\"partial_artifacts_available\":%s,"
        "\"latest_artifact_manifest_path\":\"%s\","
        "\"missing_reason\":null,"
        "\"progress_json\":\"%s\"}",
        status,
        complete ? "true" : "false",
        state,
        static_cast<unsigned long long>(total_frequency_points),
        static_cast<unsigned long long>(completed_frequency_points),
        static_cast<unsigned long long>(written_frequency_point_artifacts),
        current_frequency,
        partial_artifacts_available ? "true" : "false",
        escape_json_string(manifest_path).c_str(),
        escape_json_string(checkpoint_json.c_str()).c_str());
}

std::string extract_json_string_field(const char *json, const char *field_name) noexcept
{
    if (json == nullptr || field_name == nullptr) {
        return "";
    }
    std::string needle = "\"";
    needle += field_name;
    needle += "\"";
    const char *cursor = std::strstr(json, needle.c_str());
    if (cursor == nullptr) {
        return "";
    }
    cursor += needle.size();
    while (*cursor == ' ' || *cursor == '\n' || *cursor == '\r' || *cursor == '\t') {
        ++cursor;
    }
    if (*cursor != ':') {
        return "";
    }
    ++cursor;
    while (*cursor == ' ' || *cursor == '\n' || *cursor == '\r' || *cursor == '\t') {
        ++cursor;
    }
    if (*cursor != '"') {
        return "";
    }
    ++cursor;
    std::string value;
    while (*cursor != '\0' && *cursor != '"') {
        if (*cursor == '\\' && cursor[1] != '\0') {
            ++cursor;
        }
        value += *cursor;
        ++cursor;
    }
    return value;
}

std::string domain_mesh_mode_json_field(
    const DrivenFrequencyResponseSolveRequest &request)
{
    const std::string mode = extract_json_string_field(
        request.operator_diagnostics_json,
        "domain_mesh_mode");
    if (mode.empty()) {
        return "";
    }
    return ",\"domain_mesh_mode\":\"" + escape_json_string(mode.c_str()) + "\"";
}

bool can_solve_floquet_projected_no_demag_response(
    const DrivenFrequencyResponseSolveRequest &request) noexcept;

bool driven_response_request_has_nonzero_floquet_metadata(
    const DrivenFrequencyResponseSolveRequest &request);

std::string included_operator_terms_json(
    const DrivenFrequencyResponseMfemValidationProblem &problem);

void assign_result_strings(
    DrivenFrequencyResponseSolveResult &result,
    const char *error_message,
    const char *diagnostics_json,
    const char *result_json,
    const char *artifact_manifest_path) noexcept
{
    result.error_message = duplicate_string(error_message);
    result.diagnostics_json = duplicate_string(diagnostics_json);
    result.result_json = duplicate_string(result_json);
    result.artifact_manifest_path = duplicate_string(artifact_manifest_path);
    if (result.error_message == nullptr ||
        result.diagnostics_json == nullptr ||
        result.result_json == nullptr ||
        result.artifact_manifest_path == nullptr) {
        result.status = FrequencyDomainStatus::artifact_error;
    }
}

const char *status_result_json(FrequencyDomainStatus status) noexcept
{
    switch (status) {
    case FrequencyDomainStatus::validation_error:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"validation_error\","
               "\"completed_frequency_count\":0,"
               "\"artifact_manifest_path\":\"\"}";
    case FrequencyDomainStatus::unavailable:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"unavailable\","
               "\"completed_frequency_count\":0,"
               "\"artifact_manifest_path\":\"\"}";
    case FrequencyDomainStatus::interrupted:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"interrupted\","
               "\"completed_frequency_count\":0,"
               "\"written_frequency_point_artifacts\":0,"
               "\"partial_artifacts_available\":false,"
               "\"artifact_manifest_path\":\"\"}";
    case FrequencyDomainStatus::operator_error:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"operator_error\","
               "\"completed_frequency_count\":0,"
               "\"artifact_manifest_path\":\"\"}";
    case FrequencyDomainStatus::solve_error:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"solve_error\","
               "\"completed_frequency_count\":0,"
               "\"artifact_manifest_path\":\"\"}";
    case FrequencyDomainStatus::artifact_error:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"artifact_error\","
               "\"completed_frequency_count\":0,"
               "\"artifact_manifest_path\":\"\"}";
    case FrequencyDomainStatus::ok:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"ok\","
               "\"completed_frequency_count\":0,"
               "\"artifact_manifest_path\":\"\"}";
    default:
        return "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
               "\"status\":\"artifact_error\","
               "\"completed_frequency_count\":0,"
               "\"artifact_manifest_path\":\"\"}";
    }
}

const char *status_diagnostics_json(FrequencyDomainStatus status) noexcept
{
    switch (status) {
    case FrequencyDomainStatus::validation_error:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"validation_error\","
               "\"complete\":false,"
               "\"completed_frequency_point_count\":0,"
               "\"production_solver_available\":false}";
    case FrequencyDomainStatus::unavailable:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"unavailable\","
               "\"complete\":false,"
               "\"completed_frequency_point_count\":0,"
               "\"production_solver_available\":false}";
    case FrequencyDomainStatus::interrupted:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"interrupted\","
               "\"complete\":false,"
               "\"completed_frequency_point_count\":0,"
               "\"partial_artifacts_available\":false,"
               "\"production_solver_available\":false}";
    case FrequencyDomainStatus::operator_error:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"operator_error\","
               "\"complete\":false,"
               "\"completed_frequency_point_count\":0,"
               "\"production_solver_available\":false}";
    case FrequencyDomainStatus::solve_error:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"solve_error\","
               "\"complete\":false,"
               "\"completed_frequency_point_count\":0,"
               "\"production_solver_available\":false}";
    case FrequencyDomainStatus::artifact_error:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"artifact_error\","
               "\"complete\":false,"
               "\"completed_frequency_point_count\":0,"
               "\"production_solver_available\":false}";
    case FrequencyDomainStatus::ok:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"ok\","
               "\"complete\":true,"
               "\"completed_frequency_point_count\":0,"
               "\"production_solver_available\":false}";
    default:
        return "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
               "\"solver_engine\":\"native_fem_mfem_driven_response\","
               "\"status\":\"artifact_error\","
               "\"complete\":false,"
               "\"completed_frequency_point_count\":0,"
               "\"production_solver_available\":false}";
    }
}

constexpr const char *kHostKrylovResidencyDiagnosticsJson =
    R"("krylov_vector_location":"host","operator_buffer_location":"gpu_if_enabled","preconditioner_buffer_location":"host_or_gpu_operator","gpu_device_resident_solver":false,)";

const char *phase_convention_to_string(FrequencyDomainPhaseConvention phase_convention) noexcept
{
    switch (phase_convention) {
    case FrequencyDomainPhaseConvention::exp_i_omega_t:
        return "exp_i_omega_t";
    case FrequencyDomainPhaseConvention::exp_minus_i_omega_t:
        return "exp_minus_i_omega_t";
    }
    return "unknown";
}

double angular_frequency_sign(FrequencyDomainPhaseConvention phase_convention) noexcept
{
    switch (phase_convention) {
    case FrequencyDomainPhaseConvention::exp_i_omega_t:
        return 1.0;
    case FrequencyDomainPhaseConvention::exp_minus_i_omega_t:
        return -1.0;
    }
    return 1.0;
}

double l2_norm(const double *values, std::uint64_t count) noexcept
{
    if (values == nullptr) {
        return 0.0;
    }
    double sum = 0.0;
    for (std::uint64_t index = 0; index < count; ++index) {
        const double value = values[index];
        sum += value * value;
    }
    return std::sqrt(sum);
}

const char *execution_lane_to_string(DrivenFrequencyResponseExecutionLane execution_lane) noexcept
{
    switch (execution_lane) {
    case DrivenFrequencyResponseExecutionLane::validation:
        return "validation";
    case DrivenFrequencyResponseExecutionLane::production_cpu:
        return "production_cpu";
    case DrivenFrequencyResponseExecutionLane::production_gpu:
        return "production_gpu";
    }
    return "validation";
}

bool has_output_directory(const char *output_directory) noexcept
{
    return output_directory != nullptr && output_directory[0] != '\0';
}

double env_positive_double(const char *name, double fallback) noexcept
{
    const char *raw = std::getenv(name);
    if (raw == nullptr || raw[0] == '\0') {
        return fallback;
    }
    char *end = nullptr;
    errno = 0;
    const double value = std::strtod(raw, &end);
    if (errno != 0 || end == raw || !std::isfinite(value) || !(value > 0.0)) {
        return fallback;
    }
    return value;
}

double env_positive_double_alias(
    const char *primary_name,
    const char *alias_name,
    double fallback) noexcept
{
    const double primary = env_positive_double(primary_name, -1.0);
    if (primary > 0.0) {
        return primary;
    }
    return env_positive_double(alias_name, fallback);
}

std::uint64_t env_positive_u64(const char *name, std::uint64_t fallback) noexcept
{
    const char *raw = std::getenv(name);
    if (raw == nullptr || raw[0] == '\0') {
        return fallback;
    }
    char *end = nullptr;
    errno = 0;
    const unsigned long long value = std::strtoull(raw, &end, 10);
    if (errno != 0 || end == raw || value == 0) {
        return fallback;
    }
    return static_cast<std::uint64_t>(value);
}

std::uint64_t env_positive_u64_alias(
    const char *primary_name,
    const char *alias_name,
    std::uint64_t fallback) noexcept
{
    const std::uint64_t primary = env_positive_u64(primary_name, 0);
    if (primary > 0) {
        return primary;
    }
    return env_positive_u64(alias_name, fallback);
}

double production_frequency_response_relative_tolerance() noexcept
{
    return env_positive_double_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_RTOL",
        "FULLMAG_FMR_RESPONSE_RTOL",
        kProductionFrequencyResponseDefaultRelativeTolerance);
}

double production_frequency_response_absolute_tolerance() noexcept
{
    return env_positive_double_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_ATOL",
        "FULLMAG_FMR_RESPONSE_ATOL",
        0.0);
}

std::uint64_t production_frequency_response_max_iterations() noexcept
{
    return env_positive_u64_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_MAX_ITERATIONS",
        "FULLMAG_FMR_RESPONSE_MAX_ITERATIONS",
        8192);
}

std::uint64_t production_frequency_response_restart_iterations(
    std::uint64_t max_iterations) noexcept
{
    const std::uint64_t restart =
        env_positive_u64_alias(
            "FULLMAG_FEM_FREQUENCY_RESPONSE_RESTART_ITERATIONS",
            "FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS",
            max_iterations);
    return std::max<std::uint64_t>(1, std::min(restart, max_iterations));
}

std::uint64_t production_frequency_response_progress_interval() noexcept
{
    return env_positive_u64_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_PROGRESS_INTERVAL",
        "FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL",
        kProductionCpuDrivenResponseDefaultProgressIntervalIterations);
}

std::uint64_t production_frequency_response_graph_preconditioner_sweeps() noexcept
{
    const std::uint64_t sweeps =
        env_positive_u64_alias(
            "FULLMAG_FEM_FREQUENCY_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS",
            "FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS",
            3);
    return std::max<std::uint64_t>(1, std::min<std::uint64_t>(sweeps, 8));
}

double production_frequency_response_graph_preconditioner_relaxation() noexcept
{
    const double relaxation =
        env_positive_double_alias(
            "FULLMAG_FEM_FREQUENCY_RESPONSE_GRAPH_PRECONDITIONER_RELAXATION",
            "FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_RELAXATION",
            0.05);
    if (!std::isfinite(relaxation)) {
        return 0.05;
    }
    return std::max(1.0e-4, std::min(relaxation, 1.0));
}

double production_frequency_response_relative_tolerance(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    const double requested = request.solver_options.relative_tolerance;
    if (std::isfinite(requested) && requested > 0.0) {
        return requested;
    }
    return production_frequency_response_relative_tolerance();
}

double production_frequency_response_absolute_tolerance(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    const double requested = request.solver_options.absolute_tolerance;
    if (std::isfinite(requested) && requested > 0.0) {
        return requested;
    }
    return production_frequency_response_absolute_tolerance();
}

std::uint64_t production_frequency_response_max_iterations(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    if (request.solver_options.max_iterations > 0) {
        return request.solver_options.max_iterations;
    }
    return production_frequency_response_max_iterations();
}

std::uint64_t production_frequency_response_restart_iterations(
    const DrivenFrequencyResponseSolveRequest &request,
    std::uint64_t max_iterations) noexcept
{
    const std::uint64_t requested = request.solver_options.restart_iterations;
    if (requested > 0) {
        return std::max<std::uint64_t>(1, std::min(requested, max_iterations));
    }
    return production_frequency_response_restart_iterations(max_iterations);
}

std::uint64_t production_frequency_response_progress_interval(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    if (request.solver_options.progress_interval_iterations > 0) {
        return request.solver_options.progress_interval_iterations;
    }
    return production_frequency_response_progress_interval();
}

bool checked_mul_u64(
    std::uint64_t lhs,
    std::uint64_t rhs,
    std::uint64_t &out) noexcept
{
    if (lhs != 0 && rhs > std::numeric_limits<std::uint64_t>::max() / lhs) {
        return false;
    }
    out = lhs * rhs;
    return true;
}

bool declared_length_covers(
    std::uint64_t declared,
    std::uint64_t expected) noexcept
{
    return declared == 0 || declared >= expected;
}

bool validate_length(
    const void *data,
    std::uint64_t declared,
    std::uint64_t expected,
    const char *name,
    char error_message[128]) noexcept
{
    if (data == nullptr && declared > 0) {
        std::snprintf(
            error_message,
            128,
            "%s buffer is missing for nonzero length",
            name);
        return false;
    }
    if (data != nullptr && !declared_length_covers(declared, expected)) {
        std::snprintf(
            error_message,
            128,
            "%s length is smaller than required dimension",
            name);
        return false;
    }
    return true;
}

bool validate_finite_values(
    const double *data,
    std::uint64_t expected,
    const char *name,
    char error_message[128]) noexcept
{
    if (data == nullptr || expected == 0) {
        return true;
    }
    for (std::uint64_t i = 0; i < expected; ++i) {
        if (!std::isfinite(data[i])) {
            std::snprintf(error_message, 128, "%s contains non-finite values", name);
            return false;
        }
    }
    return true;
}

bool complex_drive_has_nonzero_rhs(
    const double *drive_real,
    const double *drive_imag,
    std::uint64_t dof_count) noexcept
{
    for (std::uint64_t dof = 0; dof < dof_count; ++dof) {
        const double real = drive_real == nullptr ? 0.0 : drive_real[dof];
        const double imag = drive_imag == nullptr ? 0.0 : drive_imag[dof];
        if (real != 0.0 || imag != 0.0) {
            return true;
        }
    }
    return false;
}

bool validate_exactly_one_operator_source(
    bool dense_source,
    bool diagonal_or_real_callback_source,
    bool complex_callback_source,
    const char *name,
    char error_message[128]) noexcept
{
    const int source_count =
        (dense_source ? 1 : 0) +
        (diagonal_or_real_callback_source ? 1 : 0) +
        (complex_callback_source ? 1 : 0);
    if (source_count > 1) {
        std::snprintf(error_message, 128, "%s operator source is ambiguous", name);
        return false;
    }
    return true;
}

// Check the fixed header before reading or copying a versioned request.
// Legacy native callers (ABI 0/9/12) own only the prefix preceding
// artifact_identity; ABI 13 callers own up to gpu_direct_policy; ABI 14 callers
// own up to linearization_physics.
bool validate_driven_response_request_header(
    const DrivenFrequencyResponseSolveRequest &request,
    char error_message[128]) noexcept
{
    if (request.abi_version != 0 &&
        request.abi_version != 9u &&
        request.abi_version != 12u &&
        request.abi_version != 13u &&
        request.abi_version != 14u &&
        request.abi_version != kDrivenFrequencyResponseSolveRequestAbiVersion) {
        std::snprintf(error_message, 128, "unsupported driven response request ABI version");
        return false;
    }
    const auto legacy_size = offsetof(DrivenFrequencyResponseSolveRequest, artifact_identity);
    const auto v13_size = offsetof(DrivenFrequencyResponseSolveRequest, gpu_direct_policy);
    const auto v14_size = offsetof(DrivenFrequencyResponseSolveRequest, linearization_physics);
    if (request.struct_size != 0 &&
        request.struct_size != sizeof(DrivenFrequencyResponseSolveRequest) &&
        !(request.abi_version == 14u && request.struct_size == v14_size) &&
        !(request.abi_version == 13u && request.struct_size == v13_size) &&
        !(request.abi_version != 13u &&
          request.abi_version != 14u &&
          request.abi_version != kDrivenFrequencyResponseSolveRequestAbiVersion &&
          request.struct_size == legacy_size)) {
        std::snprintf(error_message, 128, "unsupported driven response request struct_size");
        return false;
    }
    constexpr std::uint32_t kAllowedContractFlagsMask =
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK |
        FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK;
    if ((request.reserved_contract_flags & ~kAllowedContractFlagsMask) != 0u) {
        std::snprintf(error_message, 128, "unsupported driven response reserved_contract_flags bits");
        return false;
    }
    const std::uint32_t precond_code =
        (request.reserved_contract_flags & FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK) >>
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
    if (precond_code > FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32) {
        std::snprintf(error_message, 128, "invalid driven response preconditioner_variant flag");
        return false;
    }
    const std::uint32_t gpu_demag_code =
        (request.reserved_contract_flags & FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK) >>
        FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT;
    if (gpu_demag_code > FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON) {
        std::snprintf(error_message, 128, "invalid driven response gpu_demag_mode flag");
        return false;
    }
    return true;
}

bool validate_driven_response_solve_contract(
    const DrivenFrequencyResponseSolveRequest &request,
    char error_message[128]) noexcept
{
    if (!validate_driven_response_request_header(request, error_message)) {
        return false;
    }
    if (request.abi_version >= 13u &&
        request.artifact_identity != nullptr &&
        !validate_artifact_identity_v1(request.artifact_identity, error_message)) {
        return false;
    }
    if (request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion &&
        request.linearization_physics != nullptr) {
        const DrivenFrequencyResponseLinearizationPhysics &phys =
            *request.linearization_physics;
        const std::uint64_t expected_nodes =
            request.solve_request.operator_request.node_count;
        const std::uint64_t expected_dofs =
            request.solve_request.operator_request.tangent_dof_count;
        if ((phys.exchange_inv_mu0_ms_volume != nullptr &&
             phys.exchange_inv_mu0_ms_volume_len != expected_nodes) ||
            (phys.exchange_inv_mu0_ms_volume == nullptr &&
             phys.exchange_inv_mu0_ms_volume_len != 0)) {
            std::snprintf(error_message, 128, "linearization_physics exchange_inv_mu0_ms_volume length mismatch");
            return false;
        }
        if ((phys.static_h_eff_parallel_a_per_m != nullptr &&
             phys.static_h_eff_parallel_a_per_m_len != expected_nodes) ||
            (phys.static_h_eff_parallel_a_per_m == nullptr &&
             phys.static_h_eff_parallel_a_per_m_len != 0)) {
            std::snprintf(error_message, 128, "linearization_physics static_h_eff_parallel_a_per_m length mismatch");
            return false;
        }
        if ((phys.observable_node_volumes_m3 != nullptr &&
             phys.observable_node_volumes_m3_len != expected_nodes) ||
            (phys.observable_node_volumes_m3 == nullptr &&
             phys.observable_node_volumes_m3_len != 0)) {
            std::snprintf(error_message, 128, "linearization_physics observable_node_volumes_m3 length mismatch");
            return false;
        }
        if ((phys.h_drive_tangent_real != nullptr &&
             phys.h_drive_tangent_real_len != expected_dofs) ||
            (phys.h_drive_tangent_real == nullptr &&
             (phys.h_drive_tangent_real_len != 0 ||
              phys.h_drive_tangent_imag != nullptr ||
              phys.h_drive_tangent_imag_len != 0)) ||
            (phys.h_drive_tangent_imag != nullptr &&
             phys.h_drive_tangent_imag_len != expected_dofs) ||
            (phys.h_drive_tangent_imag == nullptr &&
             phys.h_drive_tangent_imag_len != 0)) {
            std::snprintf(error_message, 128, "linearization_physics h_drive_tangent length mismatch");
            return false;
        }
        if (phys.exchange_inv_mu0_ms_volume != nullptr) {
            for (std::uint64_t i = 0; i < phys.exchange_inv_mu0_ms_volume_len; ++i) {
                const double w = phys.exchange_inv_mu0_ms_volume[i];
                if (!std::isfinite(w) || w <= 0.0) {
                    std::snprintf(error_message, 128, "linearization_physics exchange_inv_mu0_ms_volume must be finite and positive");
                    return false;
                }
            }
        }
        if (phys.static_h_eff_parallel_a_per_m != nullptr) {
            for (std::uint64_t i = 0; i < phys.static_h_eff_parallel_a_per_m_len; ++i) {
                if (!std::isfinite(phys.static_h_eff_parallel_a_per_m[i])) {
                    std::snprintf(error_message, 128, "linearization_physics static_h_eff_parallel must be finite");
                    return false;
                }
            }
        }
        if (phys.observable_node_volumes_m3 != nullptr) {
            for (std::uint64_t i = 0; i < phys.observable_node_volumes_m3_len; ++i) {
                const double v = phys.observable_node_volumes_m3[i];
                if (!std::isfinite(v) || v <= 0.0) {
                    std::snprintf(error_message, 128, "linearization_physics observable_node_volumes_m3 must be finite and positive");
                    return false;
                }
            }
        }
        if (phys.h_drive_tangent_real != nullptr) {
            for (std::uint64_t i = 0; i < phys.h_drive_tangent_real_len; ++i) {
                if (!std::isfinite(phys.h_drive_tangent_real[i]) ||
                    (phys.h_drive_tangent_imag != nullptr &&
                     !std::isfinite(phys.h_drive_tangent_imag[i]))) {
                    std::snprintf(error_message, 128, "linearization_physics h_drive_tangent values must be finite");
                    return false;
                }
            }
        }
    }
    if (request.phase_convention != request.solve_request.phase_convention) {
        std::snprintf(error_message, 128, "solve_request.phase_convention must match phase_convention");
        return false;
    }
    if (request.solver_options.relative_tolerance != 0.0 &&
        (!std::isfinite(request.solver_options.relative_tolerance) ||
         request.solver_options.relative_tolerance <= 0.0)) {
        std::snprintf(error_message, 128, "solver relative tolerance must be positive and finite");
        return false;
    }
    if (request.solver_options.absolute_tolerance != 0.0 &&
        (!std::isfinite(request.solver_options.absolute_tolerance) ||
         request.solver_options.absolute_tolerance < 0.0)) {
        std::snprintf(error_message, 128, "solver absolute tolerance must be non-negative and finite");
        return false;
    }
    if (request.solver_options.restart_iterations > 0 &&
        request.solver_options.max_iterations > 0 &&
        request.solver_options.restart_iterations > request.solver_options.max_iterations) {
        std::snprintf(error_message, 128, "solver restart iterations exceed max iterations");
        return false;
    }
    const std::uint64_t node_count =
        request.solve_request.operator_request.node_count;
    const std::uint64_t tangent_dof_count =
        request.solve_request.operator_request.tangent_dof_count;
    if (node_count > std::numeric_limits<std::uint64_t>::max() / 3 ||
        node_count > std::numeric_limits<std::uint64_t>::max() / 2) {
        std::snprintf(error_message, 128, "frequency response node_count is too large");
        return false;
    }

    const DrivenFrequencyResponseTinyValidationProblem &tiny =
        request.tiny_validation_problem;
    if (tiny.enabled) {
        std::uint64_t tiny_dense_value_count = 0;
        if (!checked_mul_u64(
                tiny.tangent_dof_count,
                tiny.tangent_dof_count,
                tiny_dense_value_count)) {
            std::snprintf(error_message, 128, "tiny validation dense matrix dimension overflows");
            return false;
        }
        if (!validate_length(
                tiny.stiffness_matrix_row_major,
                tiny.stiffness_matrix_value_count,
                tiny_dense_value_count,
                "tiny stiffness matrix",
                error_message) ||
            !validate_length(
                tiny.mass_matrix_row_major,
                tiny.mass_matrix_value_count,
                tiny_dense_value_count,
                "tiny mass matrix",
                error_message) ||
            !validate_length(
                tiny.stiffness_diagonal,
                tiny.stiffness_diagonal_value_count,
                tiny.tangent_dof_count,
                "tiny stiffness diagonal",
                error_message) ||
            !validate_length(
                tiny.mass_diagonal,
                tiny.mass_diagonal_value_count,
                tiny.tangent_dof_count,
                "tiny mass diagonal",
                error_message) ||
            !validate_length(
                tiny.drive_real,
                tiny.drive_real_value_count,
                tiny.tangent_dof_count,
                "tiny drive real",
                error_message) ||
            !validate_length(
                tiny.drive_imag,
                tiny.drive_imag_value_count,
                tiny.tangent_dof_count,
                "tiny drive imag",
                error_message)) {
            return false;
        }
        if (!validate_finite_values(
                tiny.stiffness_matrix_row_major,
                tiny_dense_value_count,
                "tiny stiffness matrix",
                error_message) ||
            !validate_finite_values(
                tiny.mass_matrix_row_major,
                tiny_dense_value_count,
                "tiny mass matrix",
                error_message) ||
            !validate_finite_values(
                tiny.stiffness_diagonal,
                tiny.tangent_dof_count,
                "tiny stiffness diagonal",
                error_message) ||
            !validate_finite_values(
                tiny.mass_diagonal,
                tiny.tangent_dof_count,
                "tiny mass diagonal",
                error_message) ||
            !validate_finite_values(
                tiny.drive_real,
                tiny.tangent_dof_count,
                "tiny drive real",
                error_message) ||
            !validate_finite_values(
                tiny.drive_imag,
                tiny.tangent_dof_count,
                "tiny drive imag",
                error_message)) {
            return false;
        }
        if (request.require_nonzero_rhs &&
            !complex_drive_has_nonzero_rhs(
                tiny.drive_real,
                tiny.drive_imag,
                tiny.tangent_dof_count)) {
            std::snprintf(
                error_message,
                128,
                "require_nonzero_rhs requires nonzero tangent RHS");
            return false;
        }
        if (!validate_exactly_one_operator_source(
                tiny.stiffness_matrix_row_major != nullptr,
                tiny.stiffness_diagonal != nullptr,
                false,
                "tiny stiffness",
                error_message) ||
            !validate_exactly_one_operator_source(
                tiny.mass_matrix_row_major != nullptr,
                tiny.mass_diagonal != nullptr,
                false,
                "tiny mass",
                error_message)) {
            return false;
        }
    }

    const DrivenFrequencyResponseMfemValidationProblem &mfem =
        request.mfem_validation_problem;
    if (mfem.enabled) {
        std::uint64_t full_dof_count = 0;
        std::uint64_t demag_matrix_value_count = 0;
        if (!checked_mul_u64(node_count, 3, full_dof_count) ||
            !checked_mul_u64(tangent_dof_count, tangent_dof_count, demag_matrix_value_count)) {
            std::snprintf(error_message, 128, "MFEM frequency response dimensions overflow");
            return false;
        }
        if (!validate_length(
                mfem.nodes,
                mfem.node_count,
                node_count,
                "MFEM tangent frame node",
                error_message) ||
            !validate_length(
                mfem.h_ext_a_per_m,
                mfem.h_ext_value_count,
                3,
                "MFEM external field",
                error_message) ||
            !validate_length(
                mfem.uniaxial_anisotropy_axis,
                mfem.uniaxial_anisotropy_axis_value_count,
                3,
                "MFEM anisotropy axis",
                error_message) ||
            !validate_length(
                mfem.alpha_per_node,
                mfem.alpha_value_count,
                node_count,
                "MFEM alpha field",
                error_message) ||
            !validate_length(
                mfem.drive_real,
                mfem.drive_real_value_count,
                tangent_dof_count,
                "MFEM drive real",
                error_message) ||
            !validate_length(
                mfem.drive_imag,
                mfem.drive_imag_value_count,
                tangent_dof_count,
                "MFEM drive imag",
                error_message) ||
            !validate_length(
                mfem.dmi_lumped_mass,
                mfem.dmi_lumped_mass_value_count,
                node_count,
                "MFEM DMI lumped mass",
                error_message) ||
            !validate_length(
                mfem.dmi_ms_field,
                mfem.dmi_ms_field_value_count,
                node_count,
                "MFEM DMI Ms field",
                error_message) ||
            !validate_length(
                mfem.demag_tangent_matrix_row_major,
                mfem.demag_tangent_matrix_value_count,
                demag_matrix_value_count,
                "MFEM demag tangent matrix",
                error_message)) {
            return false;
        }
        if (request.require_nonzero_rhs &&
            !complex_drive_has_nonzero_rhs(
                mfem.drive_real,
                mfem.drive_imag,
                tangent_dof_count)) {
            std::snprintf(
                error_message,
                128,
                "require_nonzero_rhs requires nonzero tangent RHS");
            return false;
        }
        (void)full_dof_count;
    }

    const DrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem &airbox =
        request.periodic_airbox_coupled_block_problem;
    if (airbox.enabled) {
        std::uint64_t coupled_dof_count = 0;
        if (airbox.delta_m_tangent_dof_count >
            std::numeric_limits<std::uint64_t>::max() - airbox.delta_phi_dof_count) {
            std::snprintf(error_message, 128, "periodic airbox coupled dimension overflows");
            return false;
        }
        coupled_dof_count =
            airbox.delta_m_tangent_dof_count + airbox.delta_phi_dof_count;
        std::uint64_t coupled_dense_value_count = 0;
        if (!checked_mul_u64(
                coupled_dof_count,
                coupled_dof_count,
                coupled_dense_value_count)) {
            std::snprintf(error_message, 128, "periodic airbox dense matrix dimension overflows");
            return false;
        }
        if (!validate_length(
                airbox.stiffness_matrix_row_major,
                airbox.stiffness_matrix_value_count,
                coupled_dense_value_count,
                "periodic airbox stiffness matrix",
                error_message) ||
            !validate_length(
                airbox.mass_matrix_row_major,
                airbox.mass_matrix_value_count,
                coupled_dense_value_count,
                "periodic airbox mass matrix",
                error_message) ||
            !validate_length(
                airbox.drive_real,
                airbox.drive_real_value_count,
                coupled_dof_count,
                "periodic airbox drive real",
                error_message) ||
            !validate_length(
                airbox.drive_imag,
                airbox.drive_imag_value_count,
                coupled_dof_count,
                "periodic airbox drive imag",
                error_message)) {
            return false;
        }
        if (!validate_finite_values(
                airbox.stiffness_matrix_row_major,
                coupled_dense_value_count,
                "periodic airbox stiffness matrix",
                error_message) ||
            !validate_finite_values(
                airbox.mass_matrix_row_major,
                coupled_dense_value_count,
                "periodic airbox mass matrix",
                error_message) ||
            !validate_finite_values(
                airbox.drive_real,
                coupled_dof_count,
                "periodic airbox drive real",
                error_message) ||
            !validate_finite_values(
                airbox.drive_imag,
                coupled_dof_count,
                "periodic airbox drive imag",
                error_message)) {
            return false;
        }
        if (request.require_nonzero_rhs &&
            !complex_drive_has_nonzero_rhs(
                airbox.drive_real,
                airbox.drive_imag,
                coupled_dof_count)) {
            std::snprintf(
                error_message,
                128,
                "require_nonzero_rhs requires nonzero coupled RHS");
            return false;
        }
    }
    return true;
}

double production_frequency_response_preconditioner_auto_disable_threshold() noexcept
{
    return env_positive_double_alias(
        "FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD",
        "FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD",
        1.0);
}

std::uint64_t production_frequency_response_preconditioner_auto_pilot_iterations(
    std::uint64_t max_iterations) noexcept
{
    const std::uint64_t requested =
        env_positive_u64_alias(
            "FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS",
            "FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS",
            0);
    return std::min(requested, max_iterations);
}

std::uint64_t production_frequency_response_unpreconditioned_retry_max_iterations(
    std::uint64_t primary_max_iterations) noexcept
{
    const std::uint64_t retry_max =
        env_positive_u64_alias(
            "FULLMAG_FEM_FREQUENCY_RESPONSE_UNPRECONDITIONED_RETRY_MAX_ITERATIONS",
            "FULLMAG_FMR_RESPONSE_UNPRECONDITIONED_RETRY_MAX_ITERATIONS",
            512);
    return std::max<std::uint64_t>(
        1,
        std::min(retry_max, primary_max_iterations));
}

enum class MfemTangentPreconditionerVariantRequest {
    auto_select,
    graph_demag_coarse,
    demag_coarse,
    block_jacobi,
    none,
    bernstein_two_level,
    invalid,
};

MfemTangentPreconditionerVariantRequest requested_mfem_tangent_preconditioner_variant(
    const DrivenFrequencyResponseSolveRequest *request = nullptr) noexcept
{
    if (request != nullptr) {
        const std::uint32_t encoded =
            (request->reserved_contract_flags & FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK) >>
            FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
        if (encoded != FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_UNSPECIFIED) {
            switch (encoded) {
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_AUTO:
                return MfemTangentPreconditionerVariantRequest::auto_select;
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_GRAPH_DEMAG_COARSE:
                return MfemTangentPreconditionerVariantRequest::graph_demag_coarse;
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_DEMAG_COARSE:
                return MfemTangentPreconditionerVariantRequest::demag_coarse;
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI:
                return MfemTangentPreconditionerVariantRequest::block_jacobi;
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32:
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS:
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON:
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL:
                return MfemTangentPreconditionerVariantRequest::bernstein_two_level;
            case FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_NONE:
                return MfemTangentPreconditionerVariantRequest::none;
            default:
                return MfemTangentPreconditionerVariantRequest::invalid;
            }
        }
    }
    const char *raw = std::getenv("FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_VARIANT");
    if (raw == nullptr || raw[0] == '\0') {
        raw = std::getenv("FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT");
    }
    if (raw == nullptr || raw[0] == '\0' || std::strcmp(raw, "auto") == 0) {
        return MfemTangentPreconditionerVariantRequest::auto_select;
    }
    if (std::strcmp(raw, "graph_demag_coarse") == 0) {
        return MfemTangentPreconditionerVariantRequest::graph_demag_coarse;
    }
    if (std::strcmp(raw, "demag_coarse") == 0) {
        return MfemTangentPreconditionerVariantRequest::demag_coarse;
    }
    if (std::strcmp(raw, "block_jacobi") == 0) {
        return MfemTangentPreconditionerVariantRequest::block_jacobi;
    }
    if (std::strcmp(raw, "none") == 0) {
        return MfemTangentPreconditionerVariantRequest::none;
    }
    return MfemTangentPreconditionerVariantRequest::invalid;
}

const char *mfem_tangent_preconditioner_variant_request_name(
    MfemTangentPreconditionerVariantRequest request) noexcept
{
    switch (request) {
    case MfemTangentPreconditionerVariantRequest::auto_select:
        return "auto";
    case MfemTangentPreconditionerVariantRequest::graph_demag_coarse:
        return "graph_demag_coarse";
    case MfemTangentPreconditionerVariantRequest::demag_coarse:
        return "demag_coarse";
    case MfemTangentPreconditionerVariantRequest::block_jacobi:
        return "block_jacobi";
    case MfemTangentPreconditionerVariantRequest::bernstein_two_level:
        return "bernstein_two_level";
    case MfemTangentPreconditionerVariantRequest::none:
        return "none";
    case MfemTangentPreconditionerVariantRequest::invalid:
        return "invalid";
    }
    return "invalid";
}

struct MfemProductionCpuOperatorAdapter {
    const DrivenFrequencyResponseSolveRequest *request = nullptr;
    std::uint64_t dynamic_demag_apply_count = 0;
    std::vector<TangentOperatorLocalBlock> zeeman_blocks;
    std::vector<TangentOperatorLocalBlock> uniaxial_anisotropy_blocks;
    std::vector<double> exchange_tangent;
    std::vector<double> zeeman_tangent;
    std::vector<double> uniaxial_anisotropy_tangent;
    std::vector<double> dmi_tangent;
    std::vector<double> dmi_delta_xyz;
    std::vector<double> dmi_residual_xyz;
    std::vector<double> dmi_field_xyz;
    std::vector<double> demag_tangent;
    std::vector<double> demag_phi_workspace;
    std::vector<double> effective_field_tangent;
    std::vector<double> stiffness_tangent;
    std::vector<double> mass_tangent;
    std::vector<double> projected_tangent;
    std::vector<std::uint64_t> static_periodic_representative_node;
    std::vector<std::uint64_t> static_periodic_representative_count;
    std::vector<double> static_periodic_projection_workspace;
    std::vector<double> block_jacobi_effective_field_blocks;
    std::vector<double> block_jacobi_projected_input;
    std::vector<double> block_jacobi_projection_workspace;
    std::vector<double> demag_coarse_basis;
    std::vector<double> demag_coarse_image;
    std::vector<double> graph_preconditioner_first_pass;
    std::vector<double> graph_preconditioner_edge_tangent;
    std::vector<double> graph_preconditioner_corrected_rhs;
    std::uint64_t graph_preconditioner_sweeps = 1;
    double graph_preconditioner_relaxation = 0.05;
    bool block_jacobi_preconditioner_enabled = false;
    bool demag_coarse_preconditioner_enabled = false;
    bool graph_preconditioner_enabled = false;
};

struct MfemProductionGpuOperatorAdapter {
    const DrivenFrequencyResponseSolveRequest *request = nullptr;
#if FULLMAG_HAS_CUDA_RUNTIME
    void *gpu_operator_context = nullptr;
    MfemProductionGpuOperatorAdapter() = default;
    MfemProductionGpuOperatorAdapter(const MfemProductionGpuOperatorAdapter &) = delete;
    MfemProductionGpuOperatorAdapter &operator=(const MfemProductionGpuOperatorAdapter &) = delete;
    ~MfemProductionGpuOperatorAdapter()
    {
        if (gpu_operator_context != nullptr) {
            fullmag_fem_frequency_domain_destroy_mfem_gpu_operator_context(
                gpu_operator_context);
            gpu_operator_context = nullptr;
        }
    }
#endif
    std::vector<double> stiffness_tangent;
    std::vector<double> mass_tangent;
    std::vector<double> demag_tangent;
    std::vector<double> demag_phi_workspace;
    std::vector<double> projected_tangent;
    std::vector<std::uint64_t> static_periodic_representative_node;
    std::vector<std::uint64_t> static_periodic_representative_count;
    std::vector<double> static_periodic_projection_workspace;
};

struct StaticPeriodicReducedTangentMap {
    std::vector<std::uint64_t> node_to_reduced;
    std::vector<std::uint64_t> reduced_to_representative_node;
    std::uint64_t full_tangent_dof_count = 0;
    std::uint64_t reduced_tangent_dof_count = 0;

    bool active() const noexcept
    {
        return full_tangent_dof_count > 0 &&
               reduced_tangent_dof_count > 0 &&
               reduced_tangent_dof_count < full_tangent_dof_count &&
               !node_to_reduced.empty() &&
               !reduced_to_representative_node.empty();
    }
};

constexpr std::uint64_t kSchurPreconditionerQualityHistoryCapacity = 8;

struct MfemPhiConsistencySchurProviderContext {
    MfemProductionCpuOperatorAdapter adapter;
    MfemProductionGpuOperatorAdapter gpu_adapter;
    bool use_gpu_operator = false;
    std::uint64_t delta_m_tangent_dof_count = 0;
    std::uint64_t delta_phi_dof_count = 0;
    StaticPeriodicReducedTangentMap reduced_tangent_map;
    std::vector<double> reduced_full_input;
    std::vector<double> reduced_full_output;
    std::vector<double> reduced_full_preconditioner_input;
    std::vector<double> reduced_full_preconditioner_output;
    std::vector<double> reduced_preconditioner_trial;
    std::vector<double> reduced_preconditioner_operator_output;
    std::vector<double> reduced_preconditioner_residual;
    std::vector<double> reduced_preconditioner_correction;
    std::vector<double> reduced_preconditioner_tangent_scratch;
    std::vector<double> demag_tangent_workspace;
    std::vector<double> delta_phi_workspace;
    std::vector<double> preconditioner_magnetic_input;
    std::vector<double> preconditioner_magnetic_output;
    std::vector<double> preconditioner_phi_real;
    std::vector<double> preconditioner_phi_imag;
    bool schur_preconditioner_quality_available = false;
    std::uint64_t schur_preconditioner_quality_apply_count = 0;
    std::uint64_t schur_preconditioner_quality_captured_apply_index = 0;
    std::uint64_t schur_preconditioner_quality_sweep_count = 0;
    std::uint64_t schur_preconditioner_quality_history_count = 0;
    double schur_preconditioner_rhs_l2_norm = 0.0;
    double schur_preconditioner_initial_residual_l2_norm = 0.0;
    double schur_preconditioner_initial_relative_residual_l2_norm = 0.0;
    double schur_preconditioner_last_observed_residual_l2_norm = 0.0;
    double schur_preconditioner_last_observed_relative_residual_l2_norm = 0.0;
    double schur_preconditioner_last_correction_l2_norm = 0.0;
    double schur_preconditioner_last_correction_operator_l2_norm = 0.0;
    double schur_preconditioner_first_correction_plus_relative_residual_l2_norm = 0.0;
    double schur_preconditioner_first_correction_minus_relative_residual_l2_norm = 0.0;
    double schur_preconditioner_first_correction_optimal_relaxation = 0.0;
    double schur_preconditioner_first_correction_optimal_relative_residual_l2_norm = 0.0;
    double schur_preconditioner_sweep_relative_residual_l2_norm
        [kSchurPreconditionerQualityHistoryCapacity]{};
    double schur_preconditioner_sweep_correction_l2_norm
        [kSchurPreconditionerQualityHistoryCapacity]{};
    double schur_preconditioner_sweep_correction_operator_l2_norm
        [kSchurPreconditionerQualityHistoryCapacity]{};
};

struct MfemGpuOperatorParityProbe {
    bool available = false;
    const char *unavailable_reason = "";
    double stiffness_cpu_l2_norm = 0.0;
    double stiffness_gpu_l2_norm = 0.0;
    double stiffness_difference_l2_norm = 0.0;
    double stiffness_relative_l2_error = 0.0;
    double stiffness_repeat_relative_l2_error = 0.0;
    double stiffness_without_demag_cpu_l2_norm = 0.0;
    double stiffness_without_demag_gpu_l2_norm = 0.0;
    double stiffness_without_demag_difference_l2_norm = 0.0;
    double stiffness_without_demag_relative_l2_error = 0.0;
    double demag_stiffness_component_cpu_l2_norm = 0.0;
    double demag_stiffness_component_gpu_l2_norm = 0.0;
    double demag_stiffness_component_difference_l2_norm = 0.0;
    double demag_stiffness_component_relative_l2_error = 0.0;
    double demag_tangent_cpu_l2_norm = 0.0;
    double demag_tangent_gpu_l2_norm = 0.0;
    double demag_tangent_difference_l2_norm = 0.0;
    double demag_tangent_relative_l2_error = 0.0;
    double mass_cpu_l2_norm = 0.0;
    double mass_gpu_l2_norm = 0.0;
    double mass_difference_l2_norm = 0.0;
    double mass_relative_l2_error = 0.0;
    double mass_repeat_relative_l2_error = 0.0;
    double reduced_complex_operator_cpu_l2_norm = 0.0;
    double reduced_complex_operator_gpu_l2_norm = 0.0;
    double reduced_complex_operator_difference_l2_norm = 0.0;
    double reduced_complex_operator_parity_relative_l2_error = 0.0;
    double reduced_complex_operator_additivity_relative_error = 0.0;
    double reduced_complex_operator_immediate_repeat_relative_error = 0.0;
    double reduced_complex_operator_repeat_after_b_relative_error = 0.0;
    double reduced_complex_operator_repeat_after_sum_relative_error = 0.0;
    double reduced_complex_operator_repeat_after_scaled_relative_error = 0.0;
    double reduced_complex_operator_homogeneity_relative_error = 0.0;
    double reduced_complex_operator_repeat_relative_error = 0.0;
    double reduced_complex_real_stiffness_parity_relative_l2_error = 0.0;
    double reduced_complex_real_demag_tangent_parity_relative_l2_error = 0.0;
    double reduced_complex_real_demag_tangent_homogeneity_relative_l2_error = 0.0;
    double reduced_complex_real_demag_phi_parity_relative_l2_error = 0.0;
    double reduced_complex_real_demag_phi_homogeneity_relative_l2_error = 0.0;
    double reduced_complex_imag_stiffness_parity_relative_l2_error = 0.0;
    double reduced_complex_real_mass_parity_relative_l2_error = 0.0;
    double reduced_complex_imag_mass_parity_relative_l2_error = 0.0;
    double reduced_gpu_stiffness_interleaved_repeat_relative_l2_error = 0.0;
    double reduced_gpu_stiffness_interleaved_repeat_cpu_parity_relative_l2_error = 0.0;
    double reduced_gpu_mass_interleaved_repeat_relative_l2_error = 0.0;
    double reduced_gpu_stiffness_homogeneity_relative_l2_error = 0.0;
    double reduced_gpu_mass_homogeneity_relative_l2_error = 0.0;
    double reduced_gmres_formula_operator_parity_relative_l2_error = 0.0;
    double reduced_split_vs_gmres_formula_relative_l2_error = 0.0;
    double reduced_zero_operator_relative_l2_error = 0.0;
};

FrequencyDomainStatus apply_mfem_production_gpu_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept;

FrequencyDomainStatus apply_mfem_production_gpu_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept;

FrequencyDomainStatus apply_mfem_production_gpu_mass_only(
    MfemProductionGpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept;

FrequencyDomainStatus apply_mfem_production_gpu_stiffness_without_demag(
    MfemProductionGpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept;

FrequencyDomainStatus apply_static_periodic_reduced_split_operator(
    MfemPhiConsistencySchurProviderContext *context,
    double omega_rad_per_s,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept;

FrequencyDomainStatus project_floquet_phase_block(
    void *user_data,
    const double *input,
    double *output,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    const auto *request =
        static_cast<const DrivenFrequencyResponseSolveRequest *>(user_data);
    if (request == nullptr ||
        input == nullptr ||
        output == nullptr ||
        tangent_dof_count == 0 ||
        tangent_dof_count % 2 != 0) {
        std::snprintf(error_message, 128, "Floquet phase projection requires node-aligned complex tangent buffers");
        return FrequencyDomainStatus::validation_error;
    }
    const std::uint64_t node_count = tangent_dof_count / 2;
    std::memcpy(
        output,
        input,
        static_cast<std::size_t>(tangent_dof_count * 2 * sizeof(double)));
    if (request->floquet_periodic_pair_count == 0) {
        return FrequencyDomainStatus::ok;
    }
    if (request->floquet_periodic_pairs == nullptr) {
        std::snprintf(error_message, 128, "Floquet phase projection requires periodic pair metadata");
        return FrequencyDomainStatus::validation_error;
    }
    struct FloquetEdge {
        std::uint64_t neighbor = 0;
        double phase_rad = 0.0;
    };
    std::vector<std::vector<FloquetEdge>> adjacency(
        static_cast<std::size_t>(node_count));
    for (std::uint64_t pair_index = 0;
         pair_index < request->floquet_periodic_pair_count;
         ++pair_index) {
        const FrequencyDomainFloquetPeriodicPair &pair =
            request->floquet_periodic_pairs[pair_index];
        if (!pair.has_phase ||
            pair.node_a >= node_count ||
            pair.node_b >= node_count ||
            pair.node_a == pair.node_b) {
            std::snprintf(error_message, 128, "Floquet phase projection has invalid periodic pair metadata");
            return FrequencyDomainStatus::validation_error;
        }
        if (!std::isfinite(pair.phase_rad)) {
            std::snprintf(error_message, 128, "Floquet phase projection requires finite phase");
            return FrequencyDomainStatus::validation_error;
        }
        adjacency[static_cast<std::size_t>(pair.node_a)].push_back(
            FloquetEdge{pair.node_b, pair.phase_rad});
        adjacency[static_cast<std::size_t>(pair.node_b)].push_back(
            FloquetEdge{pair.node_a, -pair.phase_rad});
    }

    // Orthogonal, order-independent, idempotent projection over full Floquet
    // equivalence classes (required for 2D/3D periodic corners shared by >2 nodes).
    std::vector<std::uint8_t> visited(static_cast<std::size_t>(node_count), 0);
    std::vector<double> rel_phase(static_cast<std::size_t>(node_count), 0.0);
    std::vector<std::uint64_t> component_nodes;
    for (std::uint64_t root = 0; root < node_count; ++root) {
        if (visited[static_cast<std::size_t>(root)] != 0 ||
            adjacency[static_cast<std::size_t>(root)].empty()) {
            continue;
        }
        component_nodes.clear();
        visited[static_cast<std::size_t>(root)] = 1;
        rel_phase[static_cast<std::size_t>(root)] = 0.0;
        component_nodes.push_back(root);
        for (std::size_t head = 0; head < component_nodes.size(); ++head) {
            const std::uint64_t current = component_nodes[head];
            const double current_phase = rel_phase[static_cast<std::size_t>(current)];
            for (const FloquetEdge &edge : adjacency[static_cast<std::size_t>(current)]) {
                const double expected_neighbor_phase = current_phase + edge.phase_rad;
                if (visited[static_cast<std::size_t>(edge.neighbor)] == 0) {
                    visited[static_cast<std::size_t>(edge.neighbor)] = 1;
                    rel_phase[static_cast<std::size_t>(edge.neighbor)] =
                        expected_neighbor_phase;
                    component_nodes.push_back(edge.neighbor);
                } else {
                    constexpr double kTwoPiLoop = 6.283185307179586476925286766559005768;
                    const double loop_residual = std::abs(std::remainder(
                        rel_phase[static_cast<std::size_t>(edge.neighbor)] - expected_neighbor_phase,
                        kTwoPiLoop));
                    if (!std::isfinite(loop_residual) || loop_residual > 1.0e-10) {
                        std::snprintf(
                            error_message,
                            128,
                            "Floquet phase projection loop constraints are inconsistent");
                        return FrequencyDomainStatus::validation_error;
                    }
                }
            }
        }
        const double inv_size = 1.0 / static_cast<double>(component_nodes.size());
        for (std::uint64_t component = 0; component < 2; ++component) {
            double mean_root_real = 0.0;
            double mean_root_imag = 0.0;
            for (const std::uint64_t node : component_nodes) {
                const double theta = rel_phase[static_cast<std::size_t>(node)];
                const double c = std::cos(theta);
                const double s = std::sin(theta);
                const std::uint64_t dof = node * 2 + component;
                const double val_real = output[dof];
                const double val_imag = output[dof + tangent_dof_count];
                // Multiply by exp(-i * theta) to transport node back to root gauge.
                mean_root_real += c * val_real + s * val_imag;
                mean_root_imag += c * val_imag - s * val_real;
            }
            mean_root_real *= inv_size;
            mean_root_imag *= inv_size;
            for (const std::uint64_t node : component_nodes) {
                const double theta = rel_phase[static_cast<std::size_t>(node)];
                const double c = std::cos(theta);
                const double s = std::sin(theta);
                const std::uint64_t dof = node * 2 + component;
                // Broadcast exp(+i * theta) * mean_root to all nodes in equivalence class.
                output[dof] = c * mean_root_real - s * mean_root_imag;
                output[dof + tangent_dof_count] = s * mean_root_real + c * mean_root_imag;
            }
        }
    }
    return FrequencyDomainStatus::ok;
}

struct PeriodicAirboxPhiGaugeDiagnostics {
    bool phi_nullspace_detected = false;
    bool phi_gauge_constraint_applied = false;
    const char *phi_gauge_policy = "not_required";
    const char *delta_phi_phase_validation_status = "not_applicable";
    double delta_phi_phase_max_residual = 0.0;
    const char *delta_phi_seam_validation_status = "not_applicable";
    double delta_phi_seam_max_after_offset = 0.0;
    double delta_phi_seam_best_constant_offset_real = 0.0;
    double delta_phi_seam_best_constant_offset_imag = 0.0;
    const char *delta_phi_flux_validation_status = "not_applicable";
    const char *delta_phi_flux_validation_reason = "no_floquet_airbox_delta_phi_constraint";
    const char *h_demag_seam_validation_status = "not_available";
    const char *h_demag_seam_validation_reason = "h_demag_frequency_point_payload_not_available";
    double h_demag_seam_max_tangent_mismatch = 0.0;
};

const FrequencyDomainFloquetPeriodicPair *find_oriented_floquet_pair(
    const DrivenFrequencyResponseSolveRequest &request,
    std::uint64_t node_a,
    std::uint64_t node_b) noexcept
{
    if (request.floquet_periodic_pairs == nullptr) {
        return nullptr;
    }
    for (std::uint64_t pair_index = 0;
         pair_index < request.floquet_periodic_pair_count;
         ++pair_index) {
        const FrequencyDomainFloquetPeriodicPair &pair =
            request.floquet_periodic_pairs[pair_index];
        if (pair.node_a == node_a &&
            pair.node_b == node_b &&
            pair.has_phase &&
            pair.has_translation) {
            return &pair;
        }
    }
    return nullptr;
}

bool validate_floquet_airbox_delta_phi_phase_response(
    const DrivenFrequencyResponseSolveRequest &request,
    const double *response_real,
    const double *response_imag,
    std::uint64_t completed_frequency_count,
    std::uint64_t coupled_complex_dof_count,
    std::uint64_t delta_m_tangent_dof_count,
    std::uint64_t delta_phi_dof_count,
    double &max_residual,
    char error_message[128]) noexcept
{
    max_residual = 0.0;
    if (!request.requires_floquet_airbox_dynamic_demag) {
        return true;
    }
    if (response_real == nullptr ||
        response_imag == nullptr ||
        request.periodic_airbox_magnetostatic_periodic_node_pairs == nullptr ||
        delta_phi_dof_count == 0) {
        std::snprintf(
            error_message,
            128,
            "Floquet-airbox delta_phi phase validation requires solved delta_phi response and periodic pairs");
        return false;
    }
    constexpr double tolerance = 1.0e-7;
    for (std::uint64_t frequency_index = 0;
         frequency_index < completed_frequency_count;
         ++frequency_index) {
        const std::uint64_t response_offset =
            frequency_index * coupled_complex_dof_count + delta_m_tangent_dof_count;
        for (std::uint64_t pair_index = 0;
             pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
             ++pair_index) {
            const std::uint64_t node_a =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
            const std::uint64_t node_b =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
            if (node_a >= delta_phi_dof_count || node_b >= delta_phi_dof_count) {
                std::snprintf(
                    error_message,
                    128,
                    "Floquet-airbox delta_phi phase validation pair is outside delta_phi DOFs");
                return false;
            }
            const FrequencyDomainFloquetPeriodicPair *phase_metadata =
                find_oriented_floquet_pair(request, node_a, node_b);
            if (phase_metadata == nullptr) {
                std::snprintf(
                    error_message,
                    128,
                    "Floquet-airbox delta_phi phase validation requires matching Floquet phase metadata");
                return false;
            }
            const double c = std::cos(phase_metadata->phase_rad);
            const double s = std::sin(phase_metadata->phase_rad);
            const std::uint64_t source_index = response_offset + node_a;
            const std::uint64_t destination_index = response_offset + node_b;
            const double source_real = response_real[source_index];
            const double source_imag = response_imag[source_index];
            const double expected_destination_real = c * source_real - s * source_imag;
            const double expected_destination_imag = s * source_real + c * source_imag;
            const double residual_real =
                response_real[destination_index] - expected_destination_real;
            const double residual_imag =
                response_imag[destination_index] - expected_destination_imag;
            const double residual =
                std::sqrt(residual_real * residual_real + residual_imag * residual_imag);
            if (!std::isfinite(residual)) {
                std::snprintf(
                    error_message,
                    128,
                    "Floquet-airbox delta_phi phase validation produced nonfinite residual");
                return false;
            }
            max_residual = std::max(max_residual, residual);
        }
    }
    if (max_residual > tolerance) {
        std::snprintf(
            error_message,
            128,
            "Floquet-airbox solved delta_phi response violates Bloch phase constraints");
        return false;
    }
    return true;
}

bool validate_periodic_airbox_k0_delta_phi_seam_response(
    const DrivenFrequencyResponseSolveRequest &request,
    const double *response_real,
    const double *response_imag,
    std::uint64_t completed_frequency_count,
    std::uint64_t coupled_complex_dof_count,
    std::uint64_t delta_m_tangent_dof_count,
    std::uint64_t delta_phi_dof_count,
    double &max_residual_after_offset,
    double &best_offset_real,
    double &best_offset_imag,
    char error_message[128]) noexcept
{
    max_residual_after_offset = 0.0;
    best_offset_real = 0.0;
    best_offset_imag = 0.0;
    if (!request.requires_periodic_airbox_dynamic_demag ||
        request.requires_floquet_airbox_dynamic_demag) {
        return true;
    }
    if (response_real == nullptr ||
        response_imag == nullptr ||
        request.periodic_airbox_magnetostatic_periodic_node_pairs == nullptr ||
        request.periodic_airbox_magnetostatic_periodic_node_pair_count == 0 ||
        delta_phi_dof_count == 0) {
        std::snprintf(
            error_message,
            128,
            "periodic-airbox k=0 delta_phi seam validation requires solved delta_phi response and periodic pairs");
        return false;
    }
    constexpr double tolerance = 1.0e-7;
    for (std::uint64_t frequency_index = 0;
         frequency_index < completed_frequency_count;
         ++frequency_index) {
        const std::uint64_t response_offset =
            frequency_index * coupled_complex_dof_count + delta_m_tangent_dof_count;
        double offset_real = 0.0;
        double offset_imag = 0.0;
        for (std::uint64_t pair_index = 0;
             pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
             ++pair_index) {
            const std::uint64_t node_a =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
            const std::uint64_t node_b =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
            if (node_a >= delta_phi_dof_count || node_b >= delta_phi_dof_count) {
                std::snprintf(
                    error_message,
                    128,
                    "periodic-airbox k=0 delta_phi seam pair is outside delta_phi DOFs");
                return false;
            }
            const std::uint64_t source_index = response_offset + node_a;
            const std::uint64_t destination_index = response_offset + node_b;
            offset_real += response_real[destination_index] - response_real[source_index];
            offset_imag += response_imag[destination_index] - response_imag[source_index];
        }
        const double pair_count = static_cast<double>(
            request.periodic_airbox_magnetostatic_periodic_node_pair_count);
        offset_real /= pair_count;
        offset_imag /= pair_count;
        if (!std::isfinite(offset_real) || !std::isfinite(offset_imag)) {
            std::snprintf(
                error_message,
                128,
                "periodic-airbox k=0 delta_phi seam validation produced nonfinite offset");
            return false;
        }
        if (frequency_index == 0) {
            best_offset_real = offset_real;
            best_offset_imag = offset_imag;
        }
        for (std::uint64_t pair_index = 0;
             pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
             ++pair_index) {
            const std::uint64_t node_a =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
            const std::uint64_t node_b =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
            const std::uint64_t source_index = response_offset + node_a;
            const std::uint64_t destination_index = response_offset + node_b;
            const double residual_real =
                response_real[destination_index] - response_real[source_index] - offset_real;
            const double residual_imag =
                response_imag[destination_index] - response_imag[source_index] - offset_imag;
            const double residual =
                std::sqrt(residual_real * residual_real + residual_imag * residual_imag);
            if (!std::isfinite(residual)) {
                std::snprintf(
                    error_message,
                    128,
                    "periodic-airbox k=0 delta_phi seam validation produced nonfinite residual");
                return false;
            }
            max_residual_after_offset =
                std::max(max_residual_after_offset, residual);
        }
    }
    if (max_residual_after_offset > tolerance) {
        std::snprintf(
            error_message,
            128,
            "periodic-airbox k=0 solved delta_phi response violates periodic seam constraints");
        return false;
    }
    return true;
}

FrequencyDomainStatus populate_periodic_airbox_phi_gauge_response_diagnostics(
    const DrivenFrequencyResponseSolveRequest &request,
    const double *response_real,
    const double *response_imag,
    std::uint64_t completed_frequency_count,
    std::uint64_t coupled_complex_dof_count,
    std::uint64_t delta_m_tangent_dof_count,
    std::uint64_t delta_phi_dof_count,
    PeriodicAirboxPhiGaugeDiagnostics &diagnostics,
    char error_message[128]) noexcept
{
    if (completed_frequency_count == 0) {
        diagnostics.delta_phi_phase_validation_status = "not_evaluated";
        diagnostics.delta_phi_seam_validation_status = "not_evaluated";
        diagnostics.delta_phi_flux_validation_status = "not_evaluated";
        diagnostics.delta_phi_flux_validation_reason =
            "no_completed_frequency_points";
        return FrequencyDomainStatus::ok;
    }
    if (request.requires_floquet_airbox_dynamic_demag) {
        double phase_residual = 0.0;
        if (!validate_floquet_airbox_delta_phi_phase_response(
                request,
                response_real,
                response_imag,
                completed_frequency_count,
                coupled_complex_dof_count,
                delta_m_tangent_dof_count,
                delta_phi_dof_count,
                phase_residual,
                error_message)) {
            const bool finite_mismatch =
                std::isfinite(phase_residual) && phase_residual > 0.0;
            diagnostics.delta_phi_phase_validation_status =
                finite_mismatch ? "mismatch" : "failed";
            diagnostics.delta_phi_phase_max_residual = phase_residual;
            diagnostics.delta_phi_seam_validation_status =
                diagnostics.delta_phi_phase_validation_status;
            diagnostics.delta_phi_seam_max_after_offset = phase_residual;
            diagnostics.delta_phi_seam_best_constant_offset_real = 0.0;
            diagnostics.delta_phi_seam_best_constant_offset_imag = 0.0;
            diagnostics.delta_phi_flux_validation_status = "not_evaluated";
            diagnostics.delta_phi_flux_validation_reason =
                "normal_flux_diagnostic_payload_unavailable";
            return FrequencyDomainStatus::validation_error;
        }
        diagnostics.delta_phi_phase_validation_status = "ok";
        diagnostics.delta_phi_phase_max_residual = phase_residual;
        diagnostics.delta_phi_seam_validation_status = "ok";
        diagnostics.delta_phi_seam_max_after_offset = phase_residual;
        diagnostics.delta_phi_seam_best_constant_offset_real = 0.0;
        diagnostics.delta_phi_seam_best_constant_offset_imag = 0.0;
        diagnostics.delta_phi_flux_validation_status = "not_evaluated";
        diagnostics.delta_phi_flux_validation_reason =
            "normal_flux_diagnostic_payload_unavailable";
        return FrequencyDomainStatus::ok;
    }
    if (request.requires_periodic_airbox_dynamic_demag) {
        double seam_residual = 0.0;
        double seam_offset_real = 0.0;
        double seam_offset_imag = 0.0;
        if (!validate_periodic_airbox_k0_delta_phi_seam_response(
                request,
                response_real,
                response_imag,
                completed_frequency_count,
                coupled_complex_dof_count,
                delta_m_tangent_dof_count,
                delta_phi_dof_count,
                seam_residual,
                seam_offset_real,
                seam_offset_imag,
                error_message)) {
            const bool finite_mismatch =
                std::isfinite(seam_residual) && seam_residual > 0.0;
            diagnostics.delta_phi_phase_validation_status =
                finite_mismatch ? "mismatch" : "failed";
            diagnostics.delta_phi_phase_max_residual = seam_residual;
            diagnostics.delta_phi_seam_validation_status =
                diagnostics.delta_phi_phase_validation_status;
            diagnostics.delta_phi_seam_max_after_offset = seam_residual;
            diagnostics.delta_phi_seam_best_constant_offset_real =
                seam_offset_real;
            diagnostics.delta_phi_seam_best_constant_offset_imag =
                seam_offset_imag;
            diagnostics.delta_phi_flux_validation_status = "not_evaluated";
            diagnostics.delta_phi_flux_validation_reason =
                "normal_flux_diagnostic_payload_unavailable";
            return FrequencyDomainStatus::validation_error;
        }
        diagnostics.delta_phi_phase_validation_status = "ok";
        diagnostics.delta_phi_phase_max_residual = seam_residual;
        diagnostics.delta_phi_seam_validation_status = "ok";
        diagnostics.delta_phi_seam_max_after_offset = seam_residual;
        diagnostics.delta_phi_seam_best_constant_offset_real = seam_offset_real;
        diagnostics.delta_phi_seam_best_constant_offset_imag = seam_offset_imag;
        diagnostics.delta_phi_flux_validation_status = "not_evaluated";
        diagnostics.delta_phi_flux_validation_reason =
            "normal_flux_diagnostic_payload_unavailable";
    }
    return FrequencyDomainStatus::ok;
}

bool build_static_periodic_representatives(
    const DrivenFrequencyResponseMfemValidationProblem &problem,
    std::vector<std::uint64_t> &representative_node,
    std::vector<std::uint64_t> &representative_count,
    char error_message[128]) noexcept
{
    representative_node.clear();
    representative_count.clear();
    if (problem.static_periodic_node_pair_count == 0) {
        return true;
    }
    if (problem.static_periodic_node_pairs == nullptr) {
        std::snprintf(error_message, 128, "static periodic projection requires node pair buffer");
        return false;
    }
    const std::uint64_t node_count = problem.descriptor.node_count;
    representative_node.resize(static_cast<std::size_t>(node_count));
    for (std::uint64_t node = 0; node < node_count; ++node) {
        representative_node[static_cast<std::size_t>(node)] = node;
    }

    auto find_root = [&representative_node](std::uint64_t node) {
        std::uint64_t root = node;
        while (representative_node[static_cast<std::size_t>(root)] != root) {
            root = representative_node[static_cast<std::size_t>(root)];
        }
        while (representative_node[static_cast<std::size_t>(node)] != node) {
            const std::uint64_t next = representative_node[static_cast<std::size_t>(node)];
            representative_node[static_cast<std::size_t>(node)] = root;
            node = next;
        }
        return root;
    };

    for (std::uint64_t pair_index = 0;
         pair_index < problem.static_periodic_node_pair_count;
         ++pair_index) {
        const std::uint64_t node_a =
            problem.static_periodic_node_pairs[pair_index * 2];
        const std::uint64_t node_b =
            problem.static_periodic_node_pairs[pair_index * 2 + 1];
        if (node_a >= node_count || node_b >= node_count || node_a == node_b) {
            std::snprintf(error_message, 128, "static periodic projection has invalid node pair");
            return false;
        }
        const std::uint64_t root_a = find_root(node_a);
        const std::uint64_t root_b = find_root(node_b);
        if (root_a == root_b) {
            continue;
        }
        const std::uint64_t representative = std::min(root_a, root_b);
        const std::uint64_t dependent = std::max(root_a, root_b);
        representative_node[static_cast<std::size_t>(dependent)] = representative;
    }

    for (std::uint64_t node = 0; node < node_count; ++node) {
        representative_node[static_cast<std::size_t>(node)] = find_root(node);
    }
    representative_count.assign(static_cast<std::size_t>(node_count), 0);
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const std::uint64_t representative =
            representative_node[static_cast<std::size_t>(node)];
        ++representative_count[static_cast<std::size_t>(representative)];
    }
    return true;
}

double max_static_periodic_frame_mismatch(
    const std::vector<std::uint64_t> &representative_node,
    const DrivenFrequencyResponseMfemValidationProblem &problem) noexcept
{
    if (representative_node.empty() || problem.nodes == nullptr) {
        return 0.0;
    }
    double max_mismatch = 0.0;
    for (std::uint64_t node = 0;
         node < static_cast<std::uint64_t>(representative_node.size());
         ++node) {
        const std::uint64_t representative =
            representative_node[static_cast<std::size_t>(node)];
        const TangentFrameNode &node_frame =
            problem.nodes[static_cast<std::size_t>(node)];
        const TangentFrameNode &representative_frame =
            problem.nodes[static_cast<std::size_t>(representative)];
        for (int axis = 0; axis < 3; ++axis) {
            max_mismatch = std::max(
                max_mismatch,
                std::abs(node_frame.m[axis] - representative_frame.m[axis]));
            max_mismatch = std::max(
                max_mismatch,
                std::abs(node_frame.e1[axis] - representative_frame.e1[axis]));
            max_mismatch = std::max(
                max_mismatch,
                std::abs(node_frame.e2[axis] - representative_frame.e2[axis]));
        }
    }
    return max_mismatch;
}

double floquet_pair_frame_mismatch(
    const TangentFrameNode &source,
    const TangentFrameNode &destination) noexcept
{
    double mismatch = 0.0;
    for (int axis = 0; axis < 3; ++axis) {
        mismatch = std::max(mismatch, std::abs(destination.m[axis] - source.m[axis]));
        mismatch = std::max(mismatch, std::abs(destination.e1[axis] - source.e1[axis]));
        mismatch = std::max(mismatch, std::abs(destination.e2[axis] - source.e2[axis]));
    }
    return mismatch;
}

double max_floquet_tangent_frame_mismatch(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    if (problem.nodes == nullptr ||
        request.floquet_periodic_pairs == nullptr ||
        request.floquet_periodic_pair_count == 0) {
        return 0.0;
    }
    const std::uint64_t node_count = problem.descriptor.node_count;
    double max_mismatch = 0.0;
    for (std::uint64_t pair_index = 0;
         pair_index < request.floquet_periodic_pair_count;
         ++pair_index) {
        const FrequencyDomainFloquetPeriodicPair &pair =
            request.floquet_periodic_pairs[pair_index];
        if (pair.node_a >= node_count || pair.node_b >= node_count) {
            continue;
        }
        max_mismatch = std::max(
            max_mismatch,
            floquet_pair_frame_mismatch(
                problem.nodes[static_cast<std::size_t>(pair.node_a)],
                problem.nodes[static_cast<std::size_t>(pair.node_b)]));
    }
    return max_mismatch;
}

double max_static_periodic_tangent_mismatch(
    const std::vector<std::uint64_t> &representative_node,
    const double *values) noexcept
{
    if (representative_node.empty() || values == nullptr) {
        return 0.0;
    }
    double max_mismatch = 0.0;
    for (std::uint64_t node = 0;
         node < static_cast<std::uint64_t>(representative_node.size());
         ++node) {
        const std::uint64_t representative =
            representative_node[static_cast<std::size_t>(node)];
        max_mismatch = std::max(
            max_mismatch,
            std::abs(values[node * 2] - values[representative * 2]));
        max_mismatch = std::max(
            max_mismatch,
            std::abs(values[node * 2 + 1] - values[representative * 2 + 1]));
    }
    return max_mismatch;
}

double max_static_periodic_tangent_mismatch(
    const std::vector<std::uint64_t> &representative_node,
    const double *values_real,
    const double *values_imag,
    std::uint64_t frequency_count,
    std::uint64_t tangent_dof_count) noexcept
{
    if (representative_node.empty() ||
        values_real == nullptr ||
        values_imag == nullptr ||
        frequency_count == 0 ||
        tangent_dof_count < representative_node.size() * 2) {
        return 0.0;
    }
    double max_mismatch = 0.0;
    for (std::uint64_t frequency_index = 0;
         frequency_index < frequency_count;
         ++frequency_index) {
        const std::uint64_t frequency_offset = frequency_index * tangent_dof_count;
        for (std::uint64_t node = 0;
             node < static_cast<std::uint64_t>(representative_node.size());
             ++node) {
            const std::uint64_t representative =
                representative_node[static_cast<std::size_t>(node)];
            for (std::uint64_t component = 0; component < 2; ++component) {
                const std::uint64_t node_dof =
                    frequency_offset + node * 2 + component;
                const std::uint64_t representative_dof =
                    frequency_offset + representative * 2 + component;
                const double real_mismatch =
                    values_real[node_dof] - values_real[representative_dof];
                const double imag_mismatch =
                    values_imag[node_dof] - values_imag[representative_dof];
                const double mismatch =
                    std::sqrt(real_mismatch * real_mismatch +
                              imag_mismatch * imag_mismatch);
                if (std::isfinite(mismatch)) {
                    max_mismatch = std::max(max_mismatch, mismatch);
                }
            }
        }
    }
    return max_mismatch;
}


void project_static_periodic_tangent(
    const std::vector<std::uint64_t> &representative_node,
    const std::vector<std::uint64_t> &representative_count,
    const double *input,
    double *output) noexcept
{
    if (representative_node.empty()) {
        return;
    }
    const std::size_t dof_count = representative_node.size() * 2;
    for (std::size_t index = 0; index < dof_count; ++index) {
        output[index] = 0.0;
    }
    for (std::uint64_t node = 0;
         node < static_cast<std::uint64_t>(representative_node.size());
         ++node) {
        const std::uint64_t representative =
            representative_node[static_cast<std::size_t>(node)];
        output[representative * 2] += input[node * 2];
        output[representative * 2 + 1] += input[node * 2 + 1];
    }
    for (std::uint64_t node = 0;
         node < static_cast<std::uint64_t>(representative_node.size());
         ++node) {
        if (representative_node[static_cast<std::size_t>(node)] == node) {
            const double count = static_cast<double>(
                representative_count[static_cast<std::size_t>(node)]);
            if (count > 0.0) {
                output[node * 2] /= count;
                output[node * 2 + 1] /= count;
            }
        }
    }
    for (std::uint64_t node = 0;
         node < static_cast<std::uint64_t>(representative_node.size());
         ++node) {
        const std::uint64_t representative =
            representative_node[static_cast<std::size_t>(node)];
        if (representative != node) {
            output[node * 2] = output[representative * 2];
            output[node * 2 + 1] = output[representative * 2 + 1];
        }
    }
}

void project_static_periodic_tangent_in_place(
    const std::vector<std::uint64_t> &representative_node,
    const std::vector<std::uint64_t> &representative_count,
    std::vector<double> &workspace,
    double *values) noexcept
{
    if (representative_node.empty()) {
        return;
    }
    const std::size_t dof_count = representative_node.size() * 2;
    workspace.resize(dof_count);
    project_static_periodic_tangent(
        representative_node,
        representative_count,
        values,
        workspace.data());
    for (std::size_t index = 0; index < dof_count; ++index) {
        values[index] = workspace[index];
    }
}

void project_static_periodic_block_in_place(
    const std::vector<std::uint64_t> &representative_node,
    const std::vector<std::uint64_t> &representative_count,
    std::vector<double> &workspace,
    std::uint64_t tangent_dof_count,
    double *values) noexcept
{
    if (representative_node.empty()) {
        return;
    }
    project_static_periodic_tangent_in_place(
        representative_node,
        representative_count,
        workspace,
        values);
    project_static_periodic_tangent_in_place(
        representative_node,
        representative_count,
        workspace,
        values + tangent_dof_count);
}

bool build_static_periodic_reduced_tangent_map(
    const std::vector<std::uint64_t> &representative_node,
    const std::vector<std::uint64_t> &representative_count,
    StaticPeriodicReducedTangentMap &out_map) noexcept
{
    out_map = StaticPeriodicReducedTangentMap{};
    if (representative_node.empty() ||
        representative_count.size() != representative_node.size()) {
        return true;
    }
    const std::uint64_t node_count =
        static_cast<std::uint64_t>(representative_node.size());
    out_map.node_to_reduced.assign(
        static_cast<std::size_t>(node_count),
        std::numeric_limits<std::uint64_t>::max());
    for (std::uint64_t node = 0; node < node_count; ++node) {
        if (representative_node[static_cast<std::size_t>(node)] == node &&
            representative_count[static_cast<std::size_t>(node)] > 0) {
            const std::uint64_t reduced_node =
                static_cast<std::uint64_t>(
                    out_map.reduced_to_representative_node.size());
            out_map.node_to_reduced[static_cast<std::size_t>(node)] =
                reduced_node;
            out_map.reduced_to_representative_node.push_back(node);
        }
    }
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const std::uint64_t representative =
            representative_node[static_cast<std::size_t>(node)];
        if (representative >= node_count) {
            out_map = StaticPeriodicReducedTangentMap{};
            return false;
        }
        const std::uint64_t reduced_node =
            out_map.node_to_reduced[static_cast<std::size_t>(representative)];
        if (reduced_node == std::numeric_limits<std::uint64_t>::max()) {
            out_map = StaticPeriodicReducedTangentMap{};
            return false;
        }
        out_map.node_to_reduced[static_cast<std::size_t>(node)] = reduced_node;
    }
    out_map.full_tangent_dof_count = node_count * 2;
    out_map.reduced_tangent_dof_count =
        static_cast<std::uint64_t>(
            out_map.reduced_to_representative_node.size()) * 2;
    if (out_map.reduced_tangent_dof_count == out_map.full_tangent_dof_count) {
        out_map = StaticPeriodicReducedTangentMap{};
    }
    return true;
}

void compress_static_periodic_tangent_to_reduced(
    const StaticPeriodicReducedTangentMap &map,
    const std::vector<std::uint64_t> &representative_count,
    const double *full_values,
    double *reduced_values) noexcept
{
    if (!map.active() || full_values == nullptr || reduced_values == nullptr) {
        return;
    }
    std::fill(
        reduced_values,
        reduced_values + map.reduced_tangent_dof_count,
        0.0);
    const std::uint64_t node_count =
        static_cast<std::uint64_t>(map.node_to_reduced.size());
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const std::uint64_t reduced_node =
            map.node_to_reduced[static_cast<std::size_t>(node)];
        reduced_values[reduced_node * 2] += full_values[node * 2];
        reduced_values[reduced_node * 2 + 1] += full_values[node * 2 + 1];
    }
    for (std::uint64_t reduced_node = 0;
         reduced_node < static_cast<std::uint64_t>(
             map.reduced_to_representative_node.size());
         ++reduced_node) {
        const std::uint64_t representative =
            map.reduced_to_representative_node[static_cast<std::size_t>(reduced_node)];
        const double count = representative < representative_count.size()
            ? static_cast<double>(
                representative_count[static_cast<std::size_t>(representative)])
            : 0.0;
        if (count > 0.0) {
            reduced_values[reduced_node * 2] /= count;
            reduced_values[reduced_node * 2 + 1] /= count;
        }
    }
}

void lift_static_periodic_tangent_from_reduced(
    const StaticPeriodicReducedTangentMap &map,
    const double *reduced_values,
    double *full_values) noexcept
{
    if (!map.active() || reduced_values == nullptr || full_values == nullptr) {
        return;
    }
    const std::uint64_t node_count =
        static_cast<std::uint64_t>(map.node_to_reduced.size());
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const std::uint64_t reduced_node =
            map.node_to_reduced[static_cast<std::size_t>(node)];
        full_values[node * 2] = reduced_values[reduced_node * 2];
        full_values[node * 2 + 1] = reduced_values[reduced_node * 2 + 1];
    }
}

void compress_static_periodic_complex_block_to_reduced(
    const StaticPeriodicReducedTangentMap &map,
    const std::vector<std::uint64_t> &representative_count,
    const double *full_values,
    double *reduced_values) noexcept
{
    if (!map.active() || full_values == nullptr || reduced_values == nullptr) {
        return;
    }
    compress_static_periodic_tangent_to_reduced(
        map,
        representative_count,
        full_values,
        reduced_values);
    compress_static_periodic_tangent_to_reduced(
        map,
        representative_count,
        full_values + map.full_tangent_dof_count,
        reduced_values + map.reduced_tangent_dof_count);
}

void lift_static_periodic_complex_block_from_reduced(
    const StaticPeriodicReducedTangentMap &map,
    const double *reduced_values,
    double *full_values) noexcept
{
    if (!map.active() || reduced_values == nullptr || full_values == nullptr) {
        return;
    }
    lift_static_periodic_tangent_from_reduced(
        map,
        reduced_values,
        full_values);
    lift_static_periodic_tangent_from_reduced(
        map,
        reduced_values + map.reduced_tangent_dof_count,
        full_values + map.full_tangent_dof_count);
}

FrequencyDomainStatus apply_dense_tangent_matrix(
    const double *matrix_row_major,
    std::uint64_t dof_count,
    const double *in,
    double *out,
    const char *operator_name,
    char error_message[128]) noexcept
{
    if (matrix_row_major == nullptr || in == nullptr || out == nullptr) {
        std::snprintf(error_message, 128, "missing %s operator buffers", operator_name);
        return FrequencyDomainStatus::validation_error;
    }
    for (std::uint64_t row = 0; row < dof_count; ++row) {
        double value = 0.0;
        for (std::uint64_t column = 0; column < dof_count; ++column) {
            const double coefficient = matrix_row_major[row * dof_count + column];
            if (!std::isfinite(coefficient)) {
                std::snprintf(error_message, 128, "%s operator contains non-finite values", operator_name);
                return FrequencyDomainStatus::operator_error;
            }
            value += coefficient * in[column];
        }
        if (!std::isfinite(value)) {
            std::snprintf(error_message, 128, "%s operator produced non-finite values", operator_name);
            return FrequencyDomainStatus::operator_error;
        }
        out[row] = value;
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_demag_tangent(
    const DrivenFrequencyResponseMfemValidationProblem &problem,
    std::uint64_t dof_count,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    if (problem.apply_demag_tangent != nullptr) {
        return problem.apply_demag_tangent(
            problem.demag_tangent_user_data,
            in,
            out,
            error_message);
    }
    if (problem.apply_demag_tangent_with_potential != nullptr) {
        std::vector<double> unused_phi(
            static_cast<std::size_t>(problem.descriptor.node_count),
            0.0);
        return problem.apply_demag_tangent_with_potential(
            problem.demag_tangent_user_data,
            in,
            out,
            unused_phi.data(),
            static_cast<std::uint64_t>(unused_phi.size()),
            error_message);
    }
    if (problem.demag_tangent_matrix_row_major != nullptr) {
        return apply_dense_tangent_matrix(
            problem.demag_tangent_matrix_row_major,
            dof_count,
            in,
            out,
            "MFEM explicit demag tangent",
            error_message);
    }
    std::snprintf(error_message, 128, "missing MFEM demag tangent operator");
    return FrequencyDomainStatus::validation_error;
}

bool has_mfem_demag_tangent_operator(
    const DrivenFrequencyResponseMfemValidationProblem &problem) noexcept;

bool solve_4x4_linear_system(
    const double matrix[16],
    const double rhs[4],
    double out[4]) noexcept
{
    double augmented[4][5]{};
    for (int row = 0; row < 4; ++row) {
        for (int column = 0; column < 4; ++column) {
            augmented[row][column] = matrix[row * 4 + column];
        }
        augmented[row][4] = rhs[row];
    }

    for (int column = 0; column < 4; ++column) {
        int pivot_row = column;
        double pivot_abs = std::fabs(augmented[column][column]);
        for (int candidate = column + 1; candidate < 4; ++candidate) {
            const double candidate_abs = std::fabs(augmented[candidate][column]);
            if (candidate_abs > pivot_abs) {
                pivot_abs = candidate_abs;
                pivot_row = candidate;
            }
        }
        if (!(pivot_abs > 1.0e-30) || !std::isfinite(pivot_abs)) {
            return false;
        }
        if (pivot_row != column) {
            for (int entry = 0; entry < 5; ++entry) {
                std::swap(augmented[column][entry], augmented[pivot_row][entry]);
            }
        }
        const double inv_pivot = 1.0 / augmented[column][column];
        for (int entry = column; entry < 5; ++entry) {
            augmented[column][entry] *= inv_pivot;
        }
        for (int row = 0; row < 4; ++row) {
            if (row == column) {
                continue;
            }
            const double factor = augmented[row][column];
            if (factor == 0.0) {
                continue;
            }
            for (int entry = column; entry < 5; ++entry) {
                augmented[row][entry] -= factor * augmented[column][entry];
            }
        }
    }

    for (int row = 0; row < 4; ++row) {
        out[row] = augmented[row][4];
        if (!std::isfinite(out[row])) {
            return false;
        }
    }
    return true;
}

void add_local_effective_field_blocks(
    const std::vector<TangentOperatorLocalBlock> &blocks,
    std::vector<double> &effective_field_blocks) noexcept
{
    const std::uint64_t node_count =
        static_cast<std::uint64_t>(blocks.size());
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const TangentOperatorLocalBlock &block = blocks[static_cast<std::size_t>(node)];
        double *target = effective_field_blocks.data() + node * 4;
        target[0] += block.a00;
        target[1] += block.a01;
        target[2] += block.a10;
        target[3] += block.a11;
    }
}

FrequencyDomainStatus setup_mfem_tangent_block_jacobi_preconditioner(
    MfemProductionCpuOperatorAdapter &adapter,
    char error_message[128]) noexcept
{
    adapter.block_jacobi_preconditioner_enabled = false;
    adapter.demag_coarse_preconditioner_enabled = false;
    adapter.graph_preconditioner_enabled = false;
    adapter.block_jacobi_effective_field_blocks.clear();
    if (adapter.request == nullptr) {
        std::snprintf(error_message, 128, "MFEM block-Jacobi preconditioner requires request context");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseSolveRequest &request = *adapter.request;
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const std::uint64_t node_count = problem.descriptor.node_count;
    const std::uint64_t tangent_dof_count = problem.descriptor.tangent_dof_count;
    if (node_count == 0 || tangent_dof_count != node_count * 2) {
        std::snprintf(error_message, 128, "MFEM block-Jacobi preconditioner requires node-aligned tangent DOFs");
        return FrequencyDomainStatus::validation_error;
    }
    const MfemTangentPreconditionerVariantRequest requested_variant =
        requested_mfem_tangent_preconditioner_variant(&request);
    if (requested_variant == MfemTangentPreconditionerVariantRequest::invalid) {
        std::snprintf(
            error_message,
            128,
            "MFEM tangent preconditioner variant must be auto, graph_demag_coarse, demag_coarse, block_jacobi, or none");
        return FrequencyDomainStatus::validation_error;
    }
    if (requested_variant == MfemTangentPreconditionerVariantRequest::none) {
        return FrequencyDomainStatus::ok;
    }
    // Keep tiny open-boundary fixtures (<= 4 nodes) unpreconditioned under auto
    // to preserve established contract expectations, while enabling block-Jacobi
    // / demag-coarse preconditioning for realistic open-boundary meshes (> 4 nodes)
    // and whenever explicitly requested.
    if (!request.requires_periodic_airbox_dynamic_demag &&
        requested_variant == MfemTangentPreconditionerVariantRequest::auto_select &&
        node_count <= 4u) {
        return FrequencyDomainStatus::ok;
    }
    adapter.block_jacobi_effective_field_blocks.assign(
        static_cast<std::size_t>(node_count * 4),
        0.0);
    const DrivenFrequencyResponseLinearizationPhysics *lin_phys =
        request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
            ? request.linearization_physics
            : nullptr;
    const double *exchange_inv_w =
        (lin_phys != nullptr &&
         lin_phys->exchange_inv_mu0_ms_volume != nullptr &&
         lin_phys->exchange_inv_mu0_ms_volume_len == node_count)
            ? lin_phys->exchange_inv_mu0_ms_volume
            : nullptr;
    const double *static_h_eff_parallel =
        (lin_phys != nullptr &&
         lin_phys->static_h_eff_parallel_a_per_m != nullptr &&
         lin_phys->static_h_eff_parallel_a_per_m_len == node_count)
            ? lin_phys->static_h_eff_parallel_a_per_m
            : nullptr;

    if (problem.descriptor.zeeman_enabled) {
        ZeemanTangentOperatorDiagnostics diagnostics{};
        const FrequencyDomainStatus status = build_zeeman_tangent_blocks(
            problem.nodes,
            problem.h_ext_a_per_m,
            node_count,
            adapter.zeeman_blocks.data(),
            &diagnostics);
        if (status != FrequencyDomainStatus::ok) {
            std::snprintf(error_message, 128, "%s", diagnostics.error_message);
            return status;
        }
        add_local_effective_field_blocks(
            adapter.zeeman_blocks,
            adapter.block_jacobi_effective_field_blocks);
    }

    if (problem.descriptor.uniaxial_anisotropy_enabled) {
        UniaxialAnisotropyTangentOperatorDiagnostics diagnostics{};
        const FrequencyDomainStatus status = build_uniaxial_anisotropy_tangent_blocks(
            problem.nodes,
            problem.uniaxial_anisotropy_axis,
            problem.uniaxial_anisotropy_field_a_per_m,
            node_count,
            adapter.uniaxial_anisotropy_blocks.data(),
            &diagnostics);
        if (status != FrequencyDomainStatus::ok) {
            std::snprintf(error_message, 128, "%s", diagnostics.error_message);
            return status;
        }
        add_local_effective_field_blocks(
            adapter.uniaxial_anisotropy_blocks,
            adapter.block_jacobi_effective_field_blocks);
    }

    if (problem.descriptor.exchange_enabled) {
        if (problem.exchange_edges == nullptr || problem.exchange_edge_count == 0) {
            std::snprintf(error_message, 128, "MFEM block-Jacobi preconditioner requires exchange edges");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t edge_index = 0;
             edge_index < problem.exchange_edge_count;
             ++edge_index) {
            const TangentOperatorEdgeBlock &edge = problem.exchange_edges[edge_index];
            if (edge.kind != FrequencyDomainOperatorTermKind::exchange ||
                edge.node_i >= node_count ||
                edge.node_j >= node_count ||
                edge.node_i == edge.node_j ||
                !std::isfinite(edge.stiffness)) {
                std::snprintf(error_message, 128, "MFEM block-Jacobi preconditioner has invalid exchange edge");
                return FrequencyDomainStatus::validation_error;
            }
            double *block_i =
                adapter.block_jacobi_effective_field_blocks.data() + edge.node_i * 4;
            double *block_j =
                adapter.block_jacobi_effective_field_blocks.data() + edge.node_j * 4;
            const double wi = exchange_inv_w != nullptr ? exchange_inv_w[edge.node_i] : 1.0;
            const double wj = exchange_inv_w != nullptr ? exchange_inv_w[edge.node_j] : 1.0;
            // Physical linearized exchange restoring diagonal is -w_i * s_ij * I_2.
            block_i[0] -= wi * edge.stiffness;
            block_i[3] -= wi * edge.stiffness;
            block_j[0] -= wj * edge.stiffness;
            block_j[3] -= wj * edge.stiffness;
        }
    }

    if (static_h_eff_parallel != nullptr) {
        for (std::uint64_t node = 0; node < node_count; ++node) {
            double *block =
                adapter.block_jacobi_effective_field_blocks.data() + node * 4;
            block[0] -= static_h_eff_parallel[node];
            block[3] -= static_h_eff_parallel[node];
        }
    }

    if (problem.descriptor.dmi_enabled &&
        problem.dmi_elements != nullptr &&
        problem.dmi_element_count > 0 &&
        problem.dmi_lumped_mass != nullptr &&
        problem.nodes != nullptr) {
        constexpr double kMu0Precond = 1.25663706143591729538505735331180115e-6;
        auto dot3_precond = [](const double a[3], const double b[3]) noexcept -> double {
            return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        };
        for (std::uint64_t el_i = 0; el_i < problem.dmi_element_count; ++el_i) {
            const MfemDmiElementTangentData &elem = problem.dmi_elements[el_i];
            if (!std::isfinite(elem.d) || !std::isfinite(elem.weight) || elem.d == 0.0 || elem.weight == 0.0) {
                continue;
            }
            for (int local_idx = 0; local_idx < 4; ++local_idx) {
                const std::uint64_t node_u = elem.node_indices[local_idx];
                if (node_u >= node_count) {
                    continue;
                }
                const double mass_u = problem.dmi_lumped_mass[node_u];
                const double ms_u = problem.dmi_ms_field != nullptr
                    ? problem.dmi_ms_field[node_u]
                    : problem.dmi_uniform_ms;
                if (!(mass_u > 0.0) || !(ms_u > 0.0) || !std::isfinite(mass_u) || !std::isfinite(ms_u)) {
                    continue;
                }
                const double s_u = elem.shape[local_idx];
                const double *g_u = elem.grad_shape[local_idx];
                const double inv_proj = -1.0 / (kMu0Precond * ms_u * mass_u);
                double *block = adapter.block_jacobi_effective_field_blocks.data() + node_u * 4;
                for (int t = 0; t < 2; ++t) {
                    const double *v = (t == 0) ? problem.nodes[node_u].e1 : problem.nodes[node_u].e2;
                    const double delta_q[3] = {s_u * v[0], s_u * v[1], s_u * v[2]};
                    double grad_delta[3][3]{};
                    for (int c = 0; c < 3; ++c) {
                        for (int d = 0; d < 3; ++d) {
                            grad_delta[c][d] = v[c] * g_u[d];
                        }
                    }
                    double residual[3]{};
                    if (elem.kind == MfemDmiInteractionKind::bulk) {
                        const double curl_delta[3] = {
                            grad_delta[2][1] - grad_delta[1][2],
                            grad_delta[0][2] - grad_delta[2][0],
                            grad_delta[1][0] - grad_delta[0][1],
                        };
                        residual[0] = elem.d * elem.weight *
                            (s_u * curl_delta[0] + delta_q[1] * g_u[2] - delta_q[2] * g_u[1]);
                        residual[1] = elem.d * elem.weight *
                            (s_u * curl_delta[1] - delta_q[0] * g_u[2] + delta_q[2] * g_u[0]);
                        residual[2] = elem.d * elem.weight *
                            (s_u * curl_delta[2] + delta_q[0] * g_u[1] - delta_q[1] * g_u[0]);
                    } else {
                        const double div_delta =
                            grad_delta[0][0] + grad_delta[1][1] + grad_delta[2][2];
                        const double grad_delta_dot_n[3] = {
                            elem.normal[0] * grad_delta[0][0] + elem.normal[1] * grad_delta[1][0] + elem.normal[2] * grad_delta[2][0],
                            elem.normal[0] * grad_delta[0][1] + elem.normal[1] * grad_delta[1][1] + elem.normal[2] * grad_delta[2][1],
                            elem.normal[0] * grad_delta[0][2] + elem.normal[1] * grad_delta[1][2] + elem.normal[2] * grad_delta[2][2],
                        };
                        const double delta_dot_n = dot3_precond(delta_q, elem.normal);
                        for (int comp = 0; comp < 3; ++comp) {
                            const double n_comp = elem.normal[comp];
                            const double dw_dm = elem.d * (n_comp * div_delta - grad_delta_dot_n[comp]);
                            double grad_action = 0.0;
                            for (int dir = 0; dir < 3; ++dir) {
                                const double kron = comp == dir ? 1.0 : 0.0;
                                const double dw_dg = elem.d * (delta_dot_n * kron - n_comp * delta_q[dir]);
                                grad_action += dw_dg * g_u[dir];
                            }
                            residual[comp] = elem.weight * (s_u * dw_dm + grad_action);
                        }
                    }
                    const double field[3] = {
                        residual[0] * inv_proj,
                        residual[1] * inv_proj,
                        residual[2] * inv_proj,
                    };
                    block[t] += dot3_precond(field, problem.nodes[node_u].e1);
                    block[2 + t] += dot3_precond(field, problem.nodes[node_u].e2);
                }
            }
        }
    }

    const bool request_demag_coarse =
        requested_variant == MfemTangentPreconditionerVariantRequest::auto_select ||
        requested_variant == MfemTangentPreconditionerVariantRequest::graph_demag_coarse ||
        requested_variant == MfemTangentPreconditionerVariantRequest::demag_coarse;
    if (request_demag_coarse && has_mfem_demag_tangent_operator(problem)) {
        adapter.demag_coarse_basis.assign(
            static_cast<std::size_t>(tangent_dof_count),
            0.0);
        adapter.demag_coarse_image.assign(
            static_cast<std::size_t>(tangent_dof_count),
            0.0);
        for (std::uint64_t component = 0; component < 2; ++component) {
            std::fill(
                adapter.demag_coarse_basis.begin(),
                adapter.demag_coarse_basis.end(),
                0.0);
            for (std::uint64_t node = 0; node < node_count; ++node) {
                adapter.demag_coarse_basis[static_cast<std::size_t>(node * 2 + component)] = 1.0;
            }
            project_static_periodic_tangent_in_place(
                adapter.static_periodic_representative_node,
                adapter.static_periodic_representative_count,
                adapter.static_periodic_projection_workspace,
                adapter.demag_coarse_basis.data());
            const FrequencyDomainStatus demag_status = apply_mfem_demag_tangent(
                problem,
                tangent_dof_count,
                adapter.demag_coarse_basis.data(),
                adapter.demag_coarse_image.data(),
                error_message);
            if (demag_status != FrequencyDomainStatus::ok) {
                return demag_status;
            }
            project_static_periodic_tangent_in_place(
                adapter.static_periodic_representative_node,
                adapter.static_periodic_representative_count,
                adapter.static_periodic_projection_workspace,
                adapter.demag_coarse_image.data());
            double average[2] = {0.0, 0.0};
            double coarse_weight_sum = 0.0;
            const bool has_coarse_volumes =
                lin_phys != nullptr &&
                lin_phys->observable_node_volumes_m3 != nullptr &&
                lin_phys->observable_node_volumes_m3_len == node_count;
            std::vector<std::uint32_t> periodic_class_counts;
            if (!has_coarse_volumes &&
                adapter.static_periodic_representative_node.size() == static_cast<std::size_t>(node_count)) {
                periodic_class_counts.assign(static_cast<std::size_t>(node_count), 0u);
                for (std::uint64_t node = 0; node < node_count; ++node) {
                    const std::uint64_t rep = adapter.static_periodic_representative_node[static_cast<std::size_t>(node)];
                    if (rep < node_count) {
                        periodic_class_counts[static_cast<std::size_t>(rep)] += 1u;
                    }
                }
            }
            for (std::uint64_t node = 0; node < node_count; ++node) {
                double w = 1.0;
                if (has_coarse_volumes) {
                    const double v = lin_phys->observable_node_volumes_m3[node];
                    w = (std::isfinite(v) && v > 0.0) ? v : 1.0;
                } else if (!periodic_class_counts.empty()) {
                    const std::uint64_t rep = adapter.static_periodic_representative_node[static_cast<std::size_t>(node)];
                    const std::uint32_t cnt = rep < node_count ? periodic_class_counts[static_cast<std::size_t>(rep)] : 1u;
                    w = cnt > 0u ? (1.0 / static_cast<double>(cnt)) : 1.0;
                }
                average[0] += w * adapter.demag_coarse_image[static_cast<std::size_t>(node * 2)];
                average[1] += w * adapter.demag_coarse_image[static_cast<std::size_t>(node * 2 + 1)];
                coarse_weight_sum += w;
            }
            const double inv_coarse_weight =
                (coarse_weight_sum > 0.0 && std::isfinite(coarse_weight_sum))
                    ? (1.0 / coarse_weight_sum)
                    : (1.0 / static_cast<double>(node_count));
            average[0] *= inv_coarse_weight;
            average[1] *= inv_coarse_weight;
            if (!std::isfinite(average[0]) || !std::isfinite(average[1])) {
                std::snprintf(error_message, 128, "MFEM demag-aware coarse preconditioner produced non-finite values");
                return FrequencyDomainStatus::operator_error;
            }
            for (std::uint64_t node = 0; node < node_count; ++node) {
                double *block =
                    adapter.block_jacobi_effective_field_blocks.data() + node * 4;
                block[component] += average[0];
                block[2 + component] += average[1];
            }
        }
        adapter.demag_coarse_preconditioner_enabled = true;
    }
    if ((requested_variant == MfemTangentPreconditionerVariantRequest::graph_demag_coarse ||
         requested_variant == MfemTangentPreconditionerVariantRequest::demag_coarse) &&
        !adapter.demag_coarse_preconditioner_enabled) {
        std::snprintf(error_message, 128, "requested MFEM tangent preconditioner variant requires demag coarse setup");
        return FrequencyDomainStatus::validation_error;
    }

    adapter.graph_preconditioner_enabled =
        (requested_variant == MfemTangentPreconditionerVariantRequest::auto_select ||
         requested_variant == MfemTangentPreconditionerVariantRequest::graph_demag_coarse) &&
        adapter.demag_coarse_preconditioner_enabled &&
        problem.descriptor.exchange_enabled &&
        problem.exchange_edges != nullptr &&
        problem.exchange_edge_count > 0;
    if (requested_variant == MfemTangentPreconditionerVariantRequest::graph_demag_coarse &&
        !adapter.graph_preconditioner_enabled) {
        std::snprintf(error_message, 128, "requested MFEM tangent preconditioner variant requires exchange graph setup");
        return FrequencyDomainStatus::validation_error;
    }
    if (adapter.graph_preconditioner_enabled) {
        adapter.graph_preconditioner_first_pass.assign(
            static_cast<std::size_t>(tangent_dof_count * 2),
            0.0);
        adapter.graph_preconditioner_edge_tangent.assign(
            static_cast<std::size_t>(tangent_dof_count),
            0.0);
        adapter.graph_preconditioner_corrected_rhs.assign(
            static_cast<std::size_t>(tangent_dof_count * 2),
            0.0);
        adapter.graph_preconditioner_sweeps =
            production_frequency_response_graph_preconditioner_sweeps();
        adapter.graph_preconditioner_relaxation =
            production_frequency_response_graph_preconditioner_relaxation();
    }

    // The two-level smoother needs this exact local operator, but the
    // complete right-preconditioner callback is installed separately.
    adapter.block_jacobi_preconditioner_enabled =
        requested_variant != MfemTangentPreconditionerVariantRequest::bernstein_two_level;
    return FrequencyDomainStatus::ok;
}

const char *mfem_tangent_preconditioner_variant(
    const MfemProductionCpuOperatorAdapter &adapter) noexcept
{
    if (adapter.graph_preconditioner_enabled &&
        adapter.demag_coarse_preconditioner_enabled) {
        return "graph_demag_coarse";
    }
    if (adapter.demag_coarse_preconditioner_enabled) {
        return "demag_coarse";
    }
    if (adapter.block_jacobi_preconditioner_enabled) {
        return "block_jacobi";
    }
    return "none";
}

FrequencyDomainStatus apply_mfem_tangent_block_jacobi_right_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionCpuOperatorAdapter *>(user_data);
    if (adapter == nullptr ||
        adapter->request == nullptr ||
        !adapter->block_jacobi_preconditioner_enabled ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count == 0 ||
        tangent_dof_count % 2 != 0) {
        std::snprintf(error_message, 128, "MFEM block-Jacobi right preconditioner requires node-aligned buffers");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        adapter->request->mfem_validation_problem;
    const std::uint64_t node_count = tangent_dof_count / 2;
    if (problem.descriptor.node_count != node_count ||
        adapter->block_jacobi_effective_field_blocks.size() <
            static_cast<std::size_t>(node_count * 4)) {
        std::snprintf(error_message, 128, "MFEM block-Jacobi right preconditioner has incomplete setup");
        return FrequencyDomainStatus::validation_error;
    }

    const double *input = in;
    const std::uint64_t block_count = tangent_dof_count * 2;
    if (!adapter->static_periodic_representative_node.empty()) {
        adapter->block_jacobi_projected_input.assign(
            in,
            in + static_cast<std::size_t>(block_count));
        project_static_periodic_block_in_place(
            adapter->static_periodic_representative_node,
            adapter->static_periodic_representative_count,
            adapter->block_jacobi_projection_workspace,
            tangent_dof_count,
            adapter->block_jacobi_projected_input.data());
        input = adapter->block_jacobi_projected_input.data();
    }

    for (std::uint64_t node = 0; node < node_count; ++node) {
        const double *field_block =
            adapter->block_jacobi_effective_field_blocks.data() + node * 4;
        const double gamma0 =
            adapter->request->solve_request.operator_request.gamma0;
        const double alpha =
            problem.alpha_per_node != nullptr ?
            problem.alpha_per_node[node] :
            adapter->request->solve_request.operator_request.alpha;
        const double k00 = gamma0 * field_block[2];
        const double k01 = gamma0 * field_block[3];
        const double k10 = -gamma0 * field_block[0];
        const double k11 = -gamma0 * field_block[1];
        const double m00 = 1.0;
        const double m01 = alpha;
        const double m10 = -alpha;
        const double m11 = 1.0;
        // Precondition the canonical physical LLG block operator (-K + i*omega*M) q = b
        // where omega = angular_frequency_sign * 2*pi*f:
        //   Re: (-K) q_r - omega * M q_i = b_r
        //   Im: (+omega * M) q_r + (-K) q_i = b_i
        const double matrix[16] = {
            -k00, -k01, -omega * m00, -omega * m01,
            -k10, -k11, -omega * m10, -omega * m11,
            omega * m00, omega * m01, -k00, -k01,
            omega * m10, omega * m11, -k10, -k11,
        };
        const std::uint64_t dof0 = node * 2;
        const std::uint64_t dof1 = dof0 + 1;
        const double rhs[4] = {
            input[dof0],
            input[dof1],
            input[dof0 + tangent_dof_count],
            input[dof1 + tangent_dof_count],
        };
        double solution[4]{};
        if (!solve_4x4_linear_system(matrix, rhs, solution)) {
            std::snprintf(error_message, 128, "MFEM block-Jacobi right preconditioner encountered a singular block");
            return FrequencyDomainStatus::operator_error;
        }
        out[dof0] = solution[0];
        out[dof1] = solution[1];
        out[dof0 + tangent_dof_count] = solution[2];
        out[dof1 + tangent_dof_count] = solution[3];
    }

    project_static_periodic_block_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->block_jacobi_projection_workspace,
        tangent_dof_count,
        out);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_tangent_demag_coarse_right_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionCpuOperatorAdapter *>(user_data);
    if (adapter == nullptr || !adapter->demag_coarse_preconditioner_enabled) {
        std::snprintf(error_message, 128, "MFEM demag-aware coarse right preconditioner requires setup");
        return FrequencyDomainStatus::validation_error;
    }
    return apply_mfem_tangent_block_jacobi_right_preconditioner(
        user_data,
        omega,
        in,
        out,
        tangent_dof_count,
        error_message);
}

FrequencyDomainStatus apply_mfem_tangent_graph_demag_coarse_right_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionCpuOperatorAdapter *>(user_data);
    if (adapter == nullptr ||
        adapter->request == nullptr ||
        !adapter->demag_coarse_preconditioner_enabled ||
        !adapter->graph_preconditioner_enabled ||
        in == nullptr ||
        out == nullptr) {
        std::snprintf(error_message, 128, "MFEM graph-aware demag coarse right preconditioner requires setup");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        adapter->request->mfem_validation_problem;
    const std::uint64_t node_count = problem.descriptor.node_count;
    if (tangent_dof_count == 0 ||
        tangent_dof_count != node_count * 2 ||
        adapter->graph_preconditioner_first_pass.size() <
            static_cast<std::size_t>(tangent_dof_count * 2) ||
        adapter->graph_preconditioner_edge_tangent.size() <
            static_cast<std::size_t>(tangent_dof_count) ||
        adapter->graph_preconditioner_corrected_rhs.size() <
            static_cast<std::size_t>(tangent_dof_count * 2)) {
        std::snprintf(error_message, 128, "MFEM graph-aware demag coarse right preconditioner has incomplete setup");
        return FrequencyDomainStatus::validation_error;
    }

    FrequencyDomainStatus status = apply_mfem_tangent_block_jacobi_right_preconditioner(
        user_data,
        omega,
        in,
        adapter->graph_preconditioner_first_pass.data(),
        tangent_dof_count,
        error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }

    const double gamma0 = adapter->request->solve_request.operator_request.gamma0;
    const DrivenFrequencyResponseLinearizationPhysics *lin_phys =
        adapter->request->abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
            ? adapter->request->linearization_physics
            : nullptr;
    const double *exchange_inv_w =
        (lin_phys != nullptr &&
         lin_phys->exchange_inv_mu0_ms_volume != nullptr &&
         lin_phys->exchange_inv_mu0_ms_volume_len == node_count)
            ? lin_phys->exchange_inv_mu0_ms_volume
            : nullptr;
    const std::uint64_t correction_sweeps =
        std::max<std::uint64_t>(1, adapter->graph_preconditioner_sweeps);
    const double correction_relaxation =
        std::isfinite(adapter->graph_preconditioner_relaxation) ?
        std::max(1.0e-4, std::min(adapter->graph_preconditioner_relaxation, 1.0)) :
        0.05;
    for (std::uint64_t sweep = 0; sweep < correction_sweeps; ++sweep) {
        std::copy(
            in,
            in + static_cast<std::size_t>(tangent_dof_count * 2),
            adapter->graph_preconditioner_corrected_rhs.begin());
        for (std::uint64_t phase_block = 0; phase_block < 2; ++phase_block) {
            const double *solution_phase =
                adapter->graph_preconditioner_first_pass.data() +
                static_cast<std::size_t>(phase_block * tangent_dof_count);
            std::fill(
                adapter->graph_preconditioner_edge_tangent.begin(),
                adapter->graph_preconditioner_edge_tangent.end(),
                0.0);
            for (std::uint64_t edge_index = 0;
                 edge_index < problem.exchange_edge_count;
                 ++edge_index) {
                const TangentOperatorEdgeBlock &edge = problem.exchange_edges[edge_index];
                if (edge.kind != FrequencyDomainOperatorTermKind::exchange ||
                    edge.node_i >= node_count ||
                    edge.node_j >= node_count ||
                    edge.node_i == edge.node_j ||
                    !std::isfinite(edge.stiffness)) {
                    std::snprintf(error_message, 128, "MFEM graph-aware preconditioner has invalid exchange edge");
                    return FrequencyDomainStatus::validation_error;
                }
                const TangentFrameNode &node_i = problem.nodes[edge.node_i];
                const TangentFrameNode &node_j = problem.nodes[edge.node_j];
                const double r00 = dot3(node_i.e1, node_j.e1);
                const double r01 = dot3(node_i.e1, node_j.e2);
                const double r10 = dot3(node_i.e2, node_j.e1);
                const double r11 = dot3(node_i.e2, node_j.e2);
                const std::uint64_t i0 = edge.node_i * 2;
                const std::uint64_t j0 = edge.node_j * 2;
                const double qi0 = solution_phase[i0];
                const double qi1 = solution_phase[i0 + 1];
                const double qj0 = solution_phase[j0];
                const double qj1 = solution_phase[j0 + 1];
                const double wi = exchange_inv_w != nullptr ? exchange_inv_w[edge.node_i] : 1.0;
                const double wj = exchange_inv_w != nullptr ? exchange_inv_w[edge.node_j] : 1.0;
                // Off-diagonal exchange effective field is +w_i * s_ij * R_ij q_j.
                adapter->graph_preconditioner_edge_tangent[static_cast<std::size_t>(i0)] +=
                    wi * edge.stiffness * (r00 * qj0 + r01 * qj1);
                adapter->graph_preconditioner_edge_tangent[static_cast<std::size_t>(i0 + 1)] +=
                    wi * edge.stiffness * (r10 * qj0 + r11 * qj1);
                adapter->graph_preconditioner_edge_tangent[static_cast<std::size_t>(j0)] +=
                    wj * edge.stiffness * (r00 * qi0 + r10 * qi1);
                adapter->graph_preconditioner_edge_tangent[static_cast<std::size_t>(j0 + 1)] +=
                    wj * edge.stiffness * (r01 * qi0 + r11 * qi1);
            }
            project_static_periodic_tangent_in_place(
                adapter->static_periodic_representative_node,
                adapter->static_periodic_representative_count,
                adapter->static_periodic_projection_workspace,
                adapter->graph_preconditioner_edge_tangent.data());
            double *corrected_phase =
                adapter->graph_preconditioner_corrected_rhs.data() +
                static_cast<std::size_t>(phase_block * tangent_dof_count);
            for (std::uint64_t node = 0; node < node_count; ++node) {
                const std::uint64_t dof0 = node * 2;
                const std::uint64_t dof1 = dof0 + 1;
                const double off0 =
                    gamma0 * adapter->graph_preconditioner_edge_tangent[static_cast<std::size_t>(dof1)];
                const double off1 =
                    -gamma0 * adapter->graph_preconditioner_edge_tangent[static_cast<std::size_t>(dof0)];
                // (-K_diag - K_off + i*omega*M) q = b  =>  (-K_diag + i*omega*M) q = b + K_off q.
                corrected_phase[dof0] += correction_relaxation * off0;
                corrected_phase[dof1] += correction_relaxation * off1;
            }
        }

        status = apply_mfem_tangent_block_jacobi_right_preconditioner(
            user_data,
            omega,
            adapter->graph_preconditioner_corrected_rhs.data(),
            out,
            tangent_dof_count,
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (sweep + 1 < correction_sweeps) {
            std::copy(
                out,
                out + static_cast<std::size_t>(tangent_dof_count * 2),
                adapter->graph_preconditioner_first_pass.begin());
        }
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus probe_mfem_demag_tangent_linearity(
    const DrivenFrequencyResponseMfemValidationProblem &problem,
    MfemDrivenResponseValidationResult &result,
    std::uint64_t potential_dof_count,
    char error_message[128]) noexcept
{
    if (!has_mfem_demag_tangent_operator(problem)) {
        return FrequencyDomainStatus::ok;
    }
    const std::uint64_t dof_count = problem.descriptor.tangent_dof_count;
    if (dof_count == 0) {
        std::snprintf(error_message, 128, "MFEM demag tangent linearity check requires tangent DOFs");
        return FrequencyDomainStatus::validation_error;
    }
    std::vector<double> a(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> b(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> sum(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> scaled(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> out_a(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> out_b(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> out_sum(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> out_scaled(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> out_a_repeat(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> zero(static_cast<std::size_t>(dof_count), 0.0);
    std::vector<double> out_zero_after_nonzero(static_cast<std::size_t>(dof_count), 0.0);
    constexpr double scale = -1.75;
    for (std::uint64_t index = 0; index < dof_count; ++index) {
        a[static_cast<std::size_t>(index)] =
            1.0e-3 * static_cast<double>((index % 7) + 1);
        b[static_cast<std::size_t>(index)] =
            -5.0e-4 * static_cast<double>((index % 5) + 1);
        sum[static_cast<std::size_t>(index)] =
            a[static_cast<std::size_t>(index)] + b[static_cast<std::size_t>(index)];
        scaled[static_cast<std::size_t>(index)] =
            scale * a[static_cast<std::size_t>(index)];
    }
    auto apply_probe = [&](const double *input, double *output) {
        if (potential_dof_count > 0 &&
            problem.apply_demag_tangent_with_potential != nullptr) {
            std::vector<double> unused_phi(
                static_cast<std::size_t>(potential_dof_count),
                0.0);
            return problem.apply_demag_tangent_with_potential(
                problem.demag_tangent_user_data,
                input,
                output,
                unused_phi.data(),
                potential_dof_count,
                error_message);
        }
        return apply_mfem_demag_tangent(
            problem,
            dof_count,
            input,
            output,
            error_message);
    };

    FrequencyDomainStatus status = apply_probe(a.data(), out_a.data());
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = apply_probe(b.data(), out_b.data());
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = apply_probe(sum.data(), out_sum.data());
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = apply_probe(scaled.data(), out_scaled.data());
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = apply_probe(a.data(), out_a_repeat.data());
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = apply_probe(zero.data(), out_zero_after_nonzero.data());
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    double additivity_error = 0.0;
    double homogeneity_error = 0.0;
    double repeat_error = 0.0;
    double additivity_reference = 0.0;
    double homogeneity_reference = 0.0;
    double repeat_reference = 0.0;
    const double probe_input_l2_norm = l2_norm(a.data(), dof_count);
    const double probe_output_l2_norm = l2_norm(out_a.data(), dof_count);
    const double zero_after_nonzero_l2_norm =
        l2_norm(out_zero_after_nonzero.data(), dof_count);
    bool provider_parity_available = false;
    double provider_parity_host_l2_norm = 0.0;
    double provider_parity_with_potential_l2_norm = 0.0;
    double provider_parity_difference_l2_norm = 0.0;
    double provider_parity_relative_l2_error = 0.0;
    if (potential_dof_count > 0 &&
        problem.apply_demag_tangent != nullptr &&
        problem.apply_demag_tangent_with_potential != nullptr) {
        std::vector<double> host_out_a(static_cast<std::size_t>(dof_count), 0.0);
        status = problem.apply_demag_tangent(
            problem.demag_tangent_user_data,
            a.data(),
            host_out_a.data(),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        std::vector<double> provider_difference(static_cast<std::size_t>(dof_count), 0.0);
        for (std::uint64_t index = 0; index < dof_count; ++index) {
            const std::size_t offset = static_cast<std::size_t>(index);
            provider_difference[offset] = out_a[offset] - host_out_a[offset];
        }
        provider_parity_available = true;
        provider_parity_host_l2_norm = l2_norm(host_out_a.data(), dof_count);
        provider_parity_with_potential_l2_norm = l2_norm(out_a.data(), dof_count);
        provider_parity_difference_l2_norm =
            l2_norm(provider_difference.data(), dof_count);
        provider_parity_relative_l2_error =
            provider_parity_difference_l2_norm /
            std::max(1.0, provider_parity_host_l2_norm);
    }
    for (std::uint64_t index = 0; index < dof_count; ++index) {
        const std::size_t offset = static_cast<std::size_t>(index);
        const double additivity_expected = out_a[offset] + out_b[offset];
        const double homogeneity_expected = scale * out_a[offset];
        additivity_error = std::max(
            additivity_error,
            std::fabs(out_sum[offset] - additivity_expected));
        homogeneity_error = std::max(
            homogeneity_error,
            std::fabs(out_scaled[offset] - homogeneity_expected));
        additivity_reference = std::max(
            additivity_reference,
            std::max(std::fabs(out_sum[offset]), std::fabs(additivity_expected)));
        homogeneity_reference = std::max(
            homogeneity_reference,
            std::max(std::fabs(out_scaled[offset]), std::fabs(homogeneity_expected)));
        repeat_error = std::max(
            repeat_error,
            std::fabs(out_a_repeat[offset] - out_a[offset]));
        repeat_reference = std::max(
            repeat_reference,
            std::max(std::fabs(out_a_repeat[offset]), std::fabs(out_a[offset])));
    }
    const double additivity_relative_error = additivity_reference > 0.0
        ? additivity_error / additivity_reference
        : (additivity_error == 0.0 ? 0.0 : std::numeric_limits<double>::infinity());
    const double homogeneity_relative_error = homogeneity_reference > 0.0
        ? homogeneity_error / homogeneity_reference
        : (homogeneity_error == 0.0 ? 0.0 : std::numeric_limits<double>::infinity());
    const double repeat_relative_error = repeat_reference > 0.0
        ? repeat_error / repeat_reference
        : (repeat_error == 0.0 ? 0.0 : std::numeric_limits<double>::infinity());
    if (!std::isfinite(additivity_error) ||
        !std::isfinite(homogeneity_error) ||
        !std::isfinite(repeat_error) ||
        !std::isfinite(additivity_relative_error) ||
        !std::isfinite(homogeneity_relative_error) ||
        !std::isfinite(repeat_relative_error) ||
        !std::isfinite(probe_input_l2_norm) ||
        !std::isfinite(probe_output_l2_norm) ||
        !std::isfinite(zero_after_nonzero_l2_norm) ||
        !std::isfinite(provider_parity_host_l2_norm) ||
        !std::isfinite(provider_parity_with_potential_l2_norm) ||
        !std::isfinite(provider_parity_difference_l2_norm) ||
        !std::isfinite(provider_parity_relative_l2_error)) {
        std::snprintf(error_message, 128, "MFEM demag tangent linearity check produced non-finite diagnostics");
        return FrequencyDomainStatus::operator_error;
    }
    result.demag_tangent_linearity_check = true;
    result.demag_tangent_probe_input_l2_norm = probe_input_l2_norm;
    result.demag_tangent_probe_output_l2_norm = probe_output_l2_norm;
    result.demag_tangent_additivity_max_abs_error = additivity_error;
    result.demag_tangent_homogeneity_max_abs_error = homogeneity_error;
    result.demag_tangent_additivity_relative_error = additivity_relative_error;
    result.demag_tangent_homogeneity_relative_error = homogeneity_relative_error;
    result.demag_tangent_repeat_relative_error = repeat_relative_error;
    result.demag_tangent_zero_after_nonzero_l2_norm = zero_after_nonzero_l2_norm;
    result.demag_tangent_provider_parity_available = provider_parity_available;
    result.demag_tangent_provider_parity_host_l2_norm =
        provider_parity_host_l2_norm;
    result.demag_tangent_provider_parity_with_potential_l2_norm =
        provider_parity_with_potential_l2_norm;
    result.demag_tangent_provider_parity_difference_l2_norm =
        provider_parity_difference_l2_norm;
    result.demag_tangent_provider_parity_relative_l2_error =
        provider_parity_relative_l2_error;
    return FrequencyDomainStatus::ok;
}

void copy_demag_tangent_linearity_diagnostics(
    const MfemDrivenResponseValidationResult &source,
    MfemDrivenResponseValidationResult &target) noexcept
{
    target.demag_tangent_linearity_check = source.demag_tangent_linearity_check;
    target.demag_tangent_probe_input_l2_norm =
        source.demag_tangent_probe_input_l2_norm;
    target.demag_tangent_probe_output_l2_norm =
        source.demag_tangent_probe_output_l2_norm;
    target.demag_tangent_additivity_max_abs_error =
        source.demag_tangent_additivity_max_abs_error;
    target.demag_tangent_homogeneity_max_abs_error =
        source.demag_tangent_homogeneity_max_abs_error;
    target.demag_tangent_additivity_relative_error =
        source.demag_tangent_additivity_relative_error;
    target.demag_tangent_homogeneity_relative_error =
        source.demag_tangent_homogeneity_relative_error;
    target.demag_tangent_repeat_relative_error =
        source.demag_tangent_repeat_relative_error;
    target.demag_tangent_zero_after_nonzero_l2_norm =
        source.demag_tangent_zero_after_nonzero_l2_norm;
    target.demag_tangent_provider_parity_available =
        source.demag_tangent_provider_parity_available;
    target.demag_tangent_provider_parity_host_l2_norm =
        source.demag_tangent_provider_parity_host_l2_norm;
    target.demag_tangent_provider_parity_with_potential_l2_norm =
        source.demag_tangent_provider_parity_with_potential_l2_norm;
    target.demag_tangent_provider_parity_difference_l2_norm =
        source.demag_tangent_provider_parity_difference_l2_norm;
    target.demag_tangent_provider_parity_relative_l2_error =
        source.demag_tangent_provider_parity_relative_l2_error;
}

void copy_demag_tangent_linearity_diagnostics(
    const MfemDrivenResponseValidationResult &source,
    DenseDrivenResponseValidationResult &target) noexcept
{
    target.demag_tangent_linearity_check = source.demag_tangent_linearity_check;
    target.demag_tangent_probe_input_l2_norm =
        source.demag_tangent_probe_input_l2_norm;
    target.demag_tangent_probe_output_l2_norm =
        source.demag_tangent_probe_output_l2_norm;
    target.demag_tangent_additivity_max_abs_error =
        source.demag_tangent_additivity_max_abs_error;
    target.demag_tangent_homogeneity_max_abs_error =
        source.demag_tangent_homogeneity_max_abs_error;
    target.demag_tangent_additivity_relative_error =
        source.demag_tangent_additivity_relative_error;
    target.demag_tangent_homogeneity_relative_error =
        source.demag_tangent_homogeneity_relative_error;
    target.demag_tangent_repeat_relative_error =
        source.demag_tangent_repeat_relative_error;
    target.demag_tangent_zero_after_nonzero_l2_norm =
        source.demag_tangent_zero_after_nonzero_l2_norm;
    target.demag_tangent_provider_parity_available =
        source.demag_tangent_provider_parity_available;
    target.demag_tangent_provider_parity_host_l2_norm =
        source.demag_tangent_provider_parity_host_l2_norm;
    target.demag_tangent_provider_parity_with_potential_l2_norm =
        source.demag_tangent_provider_parity_with_potential_l2_norm;
    target.demag_tangent_provider_parity_difference_l2_norm =
        source.demag_tangent_provider_parity_difference_l2_norm;
    target.demag_tangent_provider_parity_relative_l2_error =
        source.demag_tangent_provider_parity_relative_l2_error;
}

void copy_production_cpu_preconditioner_diagnostics(
    const ProductionCpuDrivenResponseResult &source,
    MfemDrivenResponseValidationResult &target) noexcept
{
    target.right_preconditioner_applied = source.right_preconditioner_applied;
    std::strncpy(target.krylov_preconditioner, source.krylov_preconditioner, 63);
    target.krylov_preconditioner[63] = '\0';
    target.rhs_real_l2_norm = source.rhs_real_l2_norm;
    target.rhs_imag_l2_norm = source.rhs_imag_l2_norm;
    target.residual_real_l2_norm = source.residual_real_l2_norm;
    target.residual_imag_l2_norm = source.residual_imag_l2_norm;
    target.response_real_l2_norm = source.response_real_l2_norm;
    target.response_imag_l2_norm = source.response_imag_l2_norm;
    target.right_preconditioner_probe_available =
        source.right_preconditioner_probe_available;
    target.right_preconditioner_probe_residual_l2_norm =
        source.right_preconditioner_probe_residual_l2_norm;
    target.right_preconditioner_probe_relative_residual_l2_norm =
        source.right_preconditioner_probe_relative_residual_l2_norm;
    target.right_preconditioner_fallback_probe_available =
        source.right_preconditioner_fallback_probe_available;
    target.right_preconditioner_fallback_probe_residual_l2_norm =
        source.right_preconditioner_fallback_probe_residual_l2_norm;
    target.right_preconditioner_fallback_probe_relative_residual_l2_norm =
        source.right_preconditioner_fallback_probe_relative_residual_l2_norm;
    target.right_preconditioner_auto_disabled =
        source.right_preconditioner_auto_disabled;
    target.right_preconditioner_probe_disable_relative_threshold =
        source.right_preconditioner_probe_disable_relative_threshold;
    std::strncpy(
        target.right_preconditioner_auto_disable_reason,
        source.right_preconditioner_auto_disable_reason,
        63);
    target.right_preconditioner_auto_disable_reason[63] = '\0';
    target.right_preconditioner_pilot_available =
        source.right_preconditioner_pilot_available;
    target.right_preconditioner_pilot_iterations =
        source.right_preconditioner_pilot_iterations;
    target.right_preconditioner_primary_pilot_residual_l2_norm =
        source.right_preconditioner_primary_pilot_residual_l2_norm;
    target.right_preconditioner_primary_pilot_relative_residual_l2_norm =
        source.right_preconditioner_primary_pilot_relative_residual_l2_norm;
    target.right_preconditioner_fallback_pilot_residual_l2_norm =
        source.right_preconditioner_fallback_pilot_residual_l2_norm;
    target.right_preconditioner_fallback_pilot_relative_residual_l2_norm =
        source.right_preconditioner_fallback_pilot_relative_residual_l2_norm;
    target.right_preconditioner_unpreconditioned_pilot_residual_l2_norm =
        source.right_preconditioner_unpreconditioned_pilot_residual_l2_norm;
    target.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm =
        source.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm;
    target.operator_apply_count = source.operator_apply_count;
    target.stiffness_apply_count = source.stiffness_apply_count;
    target.mass_apply_count = source.mass_apply_count;
    target.complex_stiffness_apply_count = source.complex_stiffness_apply_count;
    target.complex_mass_apply_count = source.complex_mass_apply_count;
    target.right_preconditioner_apply_count =
        source.right_preconditioner_apply_count;
    target.gmres_orthogonalization_count =
        source.gmres_orthogonalization_count;
    target.gmres_restart_count = source.gmres_restart_count;
    target.progress_callback_count = source.progress_callback_count;
    target.residual_consistency_degraded =
        source.residual_consistency_degraded;
    target.residual_consistency_ratio =
        source.residual_consistency_ratio;
    target.stagnation_detected = source.stagnation_detected;
    target.stagnation_iteration = source.stagnation_iteration;
    target.stagnation_relative_residual_ratio =
        source.stagnation_relative_residual_ratio;
    target.rhs_delta_m_l2_norm = source.rhs_delta_m_l2_norm;
    target.rhs_delta_phi_l2_norm = source.rhs_delta_phi_l2_norm;
    target.residual_delta_m_l2_norm = source.residual_delta_m_l2_norm;
    target.residual_delta_phi_l2_norm = source.residual_delta_phi_l2_norm;
    target.relative_residual_delta_m_l2_norm =
        source.relative_residual_delta_m_l2_norm;
    target.relative_residual_delta_phi_l2_norm =
        source.relative_residual_delta_phi_l2_norm;
    target.response_delta_m_l2_norm = source.response_delta_m_l2_norm;
    target.response_delta_phi_l2_norm = source.response_delta_phi_l2_norm;
    target.coupled_block_norms_available = source.coupled_block_norms_available;
    std::strncpy(
        target.coupled_residual_partition_status,
        source.coupled_residual_partition_status,
        63);
    target.coupled_residual_partition_status[63] = '\0';
    target.gmres_relative_residual_history_count = std::min<std::uint64_t>(
        source.gmres_relative_residual_history_count,
        MfemDrivenResponseValidationResult::gmres_relative_residual_history_capacity);
    for (std::uint64_t index = 0;
         index < target.gmres_relative_residual_history_count;
         ++index) {
        target.gmres_relative_residual_history[index] =
            source.gmres_relative_residual_history[index];
    }
}

void copy_production_cpu_diagnostics(
    const ProductionCpuDrivenResponseResult &source,
    DenseDrivenResponseValidationResult &target) noexcept
{
    target.total_iteration_count = source.total_iteration_count;
    target.max_iterations_for_frequency = source.max_iterations_for_frequency;
    target.restart_iterations_for_frequency = source.restart_iterations_for_frequency;
    target.progress_interval_iterations = source.progress_interval_iterations;
    target.operator_apply_count = source.operator_apply_count;
    target.stiffness_apply_count = source.stiffness_apply_count;
    target.mass_apply_count = source.mass_apply_count;
    target.complex_stiffness_apply_count = source.complex_stiffness_apply_count;
    target.complex_mass_apply_count = source.complex_mass_apply_count;
    target.right_preconditioner_apply_count =
        source.right_preconditioner_apply_count;
    target.gmres_orthogonalization_count =
        source.gmres_orthogonalization_count;
    target.gmres_restart_count = source.gmres_restart_count;
    target.progress_callback_count = source.progress_callback_count;
    target.solver_relative_tolerance = source.solver_relative_tolerance;
    target.solver_absolute_tolerance = source.solver_absolute_tolerance;
    target.rhs_l2_norm = source.rhs_l2_norm;
    target.initial_residual_l2_norm = source.initial_residual_l2_norm;
    target.initial_relative_residual_l2_norm = source.initial_relative_residual_l2_norm;
    target.minimum_tracked_relative_residual_l2_norm =
        source.minimum_tracked_relative_residual_l2_norm;
    target.minimum_tracked_relative_residual_iteration =
        source.minimum_tracked_relative_residual_iteration;
    target.last_tracked_relative_residual_l2_norm =
        source.last_tracked_relative_residual_l2_norm;
    target.last_recomputed_relative_residual_l2_norm =
        source.last_recomputed_relative_residual_l2_norm;
    target.residual_consistency_degraded =
        source.residual_consistency_degraded;
    target.residual_consistency_ratio =
        source.residual_consistency_ratio;
    target.stagnation_detected = source.stagnation_detected;
    target.stagnation_iteration = source.stagnation_iteration;
    target.stagnation_relative_residual_ratio =
        source.stagnation_relative_residual_ratio;
    target.residual_growth_factor = source.residual_growth_factor;
    target.right_preconditioner_probe_available =
        source.right_preconditioner_probe_available;
    target.right_preconditioner_probe_residual_l2_norm =
        source.right_preconditioner_probe_residual_l2_norm;
    target.right_preconditioner_probe_relative_residual_l2_norm =
        source.right_preconditioner_probe_relative_residual_l2_norm;
    target.right_preconditioner_fallback_probe_available =
        source.right_preconditioner_fallback_probe_available;
    target.right_preconditioner_fallback_probe_residual_l2_norm =
        source.right_preconditioner_fallback_probe_residual_l2_norm;
    target.right_preconditioner_fallback_probe_relative_residual_l2_norm =
        source.right_preconditioner_fallback_probe_relative_residual_l2_norm;
    target.right_preconditioner_auto_disabled =
        source.right_preconditioner_auto_disabled;
    target.right_preconditioner_probe_disable_relative_threshold =
        source.right_preconditioner_probe_disable_relative_threshold;
    std::strncpy(
        target.right_preconditioner_auto_disable_reason,
        source.right_preconditioner_auto_disable_reason,
        63);
    target.right_preconditioner_auto_disable_reason[63] = '\0';
    target.right_preconditioner_pilot_available =
        source.right_preconditioner_pilot_available;
    target.right_preconditioner_pilot_iterations =
        source.right_preconditioner_pilot_iterations;
    target.right_preconditioner_primary_pilot_residual_l2_norm =
        source.right_preconditioner_primary_pilot_residual_l2_norm;
    target.right_preconditioner_primary_pilot_relative_residual_l2_norm =
        source.right_preconditioner_primary_pilot_relative_residual_l2_norm;
    target.right_preconditioner_fallback_pilot_residual_l2_norm =
        source.right_preconditioner_fallback_pilot_residual_l2_norm;
    target.right_preconditioner_fallback_pilot_relative_residual_l2_norm =
        source.right_preconditioner_fallback_pilot_relative_residual_l2_norm;
    target.right_preconditioner_unpreconditioned_pilot_residual_l2_norm =
        source.right_preconditioner_unpreconditioned_pilot_residual_l2_norm;
    target.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm =
        source.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm;
    target.rhs_delta_m_l2_norm = source.rhs_delta_m_l2_norm;
    target.rhs_delta_phi_l2_norm = source.rhs_delta_phi_l2_norm;
    target.residual_delta_m_l2_norm = source.residual_delta_m_l2_norm;
    target.residual_delta_phi_l2_norm = source.residual_delta_phi_l2_norm;
    target.relative_residual_delta_m_l2_norm =
        source.relative_residual_delta_m_l2_norm;
    target.relative_residual_delta_phi_l2_norm =
        source.relative_residual_delta_phi_l2_norm;
    target.response_delta_m_l2_norm = source.response_delta_m_l2_norm;
    target.response_delta_phi_l2_norm = source.response_delta_phi_l2_norm;
    target.coupled_block_norms_available = source.coupled_block_norms_available;
    std::strncpy(
        target.coupled_residual_partition_status,
        source.coupled_residual_partition_status,
        63);
    target.coupled_residual_partition_status[63] = '\0';
    target.right_preconditioner_applied = source.right_preconditioner_applied;
    std::strncpy(target.krylov_preconditioner, source.krylov_preconditioner, 63);
    target.krylov_preconditioner[63] = '\0';
    target.gmres_relative_residual_history_count = std::min<std::uint64_t>(
        source.gmres_relative_residual_history_count,
        DenseDrivenResponseValidationResult::gmres_relative_residual_history_capacity);
    for (std::uint64_t index = 0;
         index < target.gmres_relative_residual_history_count;
         ++index) {
        target.gmres_relative_residual_history[index] =
            source.gmres_relative_residual_history[index];
    }
}

const char *preconditioner_setup_status(const MfemDrivenResponseValidationResult &result) noexcept
{
    return result.right_preconditioner_applied ? "ok" : "not_configured";
}

const char *gmres_stop_reason(
    bool complete,
    bool stagnation_detected,
    bool residual_consistency_degraded,
    std::uint64_t total_iteration_count,
    std::uint64_t max_iterations_for_frequency) noexcept
{
    if (stagnation_detected) {
        return "stagnated";
    }
    if (residual_consistency_degraded) {
        return "residual_consistency_degraded";
    }
    if (complete) {
        return "converged";
    }
    if (max_iterations_for_frequency > 0 &&
        total_iteration_count >= max_iterations_for_frequency) {
        return "max_iterations";
    }
    if (total_iteration_count == 0) {
        return "not_started";
    }
    return "solve_error";
}

std::string gmres_stop_reason_json(
    const MfemDrivenResponseValidationResult &result,
    bool complete,
    std::uint64_t iteration_limit,
    char error_message[128])
{
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"stop_reason\":\"%s\","
            "\"stagnation_detected\":%s,"
            "\"stagnation_iteration\":%llu,"
            "\"stagnation_relative_residual_ratio\":%.17g,",
            gmres_stop_reason(
                complete,
                result.stagnation_detected,
                result.residual_consistency_degraded,
                result.max_iterations_for_frequency,
                iteration_limit),
            result.stagnation_detected ? "true" : "false",
            static_cast<unsigned long long>(result.stagnation_iteration),
            result.stagnation_relative_residual_ratio)) {
        return "";
    }
    return json;
}

std::string gmres_stop_reason_json(
    const DenseDrivenResponseValidationResult &result,
    bool complete,
    char error_message[128])
{
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"stop_reason\":\"%s\","
            "\"stagnation_detected\":%s,"
            "\"stagnation_iteration\":%llu,"
            "\"stagnation_relative_residual_ratio\":%.17g,",
            gmres_stop_reason(
                complete,
                result.stagnation_detected,
                result.residual_consistency_degraded,
                result.total_iteration_count,
                result.max_iterations_for_frequency),
            result.stagnation_detected ? "true" : "false",
            static_cast<unsigned long long>(result.stagnation_iteration),
            result.stagnation_relative_residual_ratio)) {
        return "";
    }
    return json;
}

std::string gmres_relative_residual_history_json(
    const MfemDrivenResponseValidationResult &result,
    char error_message[128])
{
    std::string json = "[";
    const std::uint64_t count = std::min<std::uint64_t>(
        result.gmres_relative_residual_history_count,
        MfemDrivenResponseValidationResult::gmres_relative_residual_history_capacity);
    for (std::uint64_t index = 0; index < count; ++index) {
        if (index != 0) {
            json += ",";
        }
        if (!append_format(
                json,
                error_message,
                "%.17g",
                result.gmres_relative_residual_history[index])) {
            return "[]";
        }
    }
    json += "]";
    return json;
}

std::string gmres_relative_residual_history_json(
    const ProductionCpuDrivenResponseResult &result,
    char error_message[128])
{
    std::string json = "[";
    const std::uint64_t count = std::min<std::uint64_t>(
        result.gmres_relative_residual_history_count,
        kProductionCpuGmresResidualHistoryCapacity);
    for (std::uint64_t index = 0; index < count; ++index) {
        if (index != 0) {
            json += ",";
        }
        if (!append_format(
                json,
                error_message,
                "%.17g",
                result.gmres_relative_residual_history[index])) {
            return "[]";
        }
    }
    json += "]";
    return json;
}

std::string gmres_relative_residual_history_json(
    const DenseDrivenResponseValidationResult &result,
    char error_message[128])
{
    std::string json = "[";
    const std::uint64_t count = std::min<std::uint64_t>(
        result.gmres_relative_residual_history_count,
        DenseDrivenResponseValidationResult::gmres_relative_residual_history_capacity);
    for (std::uint64_t index = 0; index < count; ++index) {
        if (index != 0) {
            json += ",";
        }
        if (!append_format(
                json,
                error_message,
                "%.17g",
                result.gmres_relative_residual_history[index])) {
            return "[]";
        }
    }
    json += "]";
    return json;
}

std::string right_preconditioner_probe_json(
    bool available,
    double residual_l2,
    double relative_residual_l2,
    char error_message[128])
{
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"right_preconditioner_probe_available\":%s,"
            "\"right_preconditioner_probe_residual_l2_norm\":%.17g,"
            "\"right_preconditioner_probe_relative_residual_l2_norm\":%.17g,",
            available ? "true" : "false",
            residual_l2,
            relative_residual_l2)) {
        return "";
    }
    return json;
}

std::string right_preconditioner_probe_json(
    const MfemDrivenResponseValidationResult &result,
    char error_message[128])
{
    return right_preconditioner_probe_json(
        result.right_preconditioner_probe_available,
        result.right_preconditioner_probe_residual_l2_norm,
        result.right_preconditioner_probe_relative_residual_l2_norm,
        error_message);
}

std::string right_preconditioner_probe_json(
    const ProductionCpuDrivenResponseResult &result,
    char error_message[128])
{
    return right_preconditioner_probe_json(
        result.right_preconditioner_probe_available,
        result.right_preconditioner_probe_residual_l2_norm,
        result.right_preconditioner_probe_relative_residual_l2_norm,
        error_message);
}

std::string right_preconditioner_probe_json(
    const DenseDrivenResponseValidationResult &result,
    char error_message[128])
{
    return right_preconditioner_probe_json(
        result.right_preconditioner_probe_available,
        result.right_preconditioner_probe_residual_l2_norm,
        result.right_preconditioner_probe_relative_residual_l2_norm,
        error_message);
}

std::string right_preconditioner_fallback_json(
    bool auto_disabled,
    double disable_relative_threshold,
    const char *disable_reason,
    bool fallback_probe_available,
    double fallback_probe_residual_l2,
    double fallback_probe_relative_residual_l2,
    bool pilot_available,
    std::uint64_t pilot_iterations,
    double primary_pilot_residual_l2,
    double primary_pilot_relative_residual_l2,
    double fallback_pilot_residual_l2,
    double fallback_pilot_relative_residual_l2,
    double unpreconditioned_pilot_residual_l2,
    double unpreconditioned_pilot_relative_residual_l2,
    char error_message[128])
{
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"right_preconditioner_auto_disabled\":%s,"
            "\"right_preconditioner_probe_disable_relative_threshold\":%.17g,"
            "\"right_preconditioner_auto_disable_reason\":\"%s\","
            "\"right_preconditioner_fallback_probe_available\":%s,"
            "\"right_preconditioner_fallback_probe_residual_l2_norm\":%.17g,"
            "\"right_preconditioner_fallback_probe_relative_residual_l2_norm\":%.17g,",
            auto_disabled ? "true" : "false",
            disable_relative_threshold,
            disable_reason != nullptr ? disable_reason : "",
            fallback_probe_available ? "true" : "false",
            fallback_probe_residual_l2,
            fallback_probe_relative_residual_l2)) {
        return "";
    }
    if (!append_format(
            json,
            error_message,
            "\"right_preconditioner_pilot_available\":%s,"
            "\"right_preconditioner_pilot_iterations\":%llu,"
            "\"right_preconditioner_primary_pilot_residual_l2_norm\":%.17g,"
            "\"right_preconditioner_primary_pilot_relative_residual_l2_norm\":%.17g,"
            "\"right_preconditioner_fallback_pilot_residual_l2_norm\":%.17g,"
            "\"right_preconditioner_fallback_pilot_relative_residual_l2_norm\":%.17g,"
            "\"right_preconditioner_unpreconditioned_pilot_residual_l2_norm\":%.17g,"
            "\"right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm\":%.17g,",
            pilot_available ? "true" : "false",
            static_cast<unsigned long long>(pilot_iterations),
            primary_pilot_residual_l2,
            primary_pilot_relative_residual_l2,
            fallback_pilot_residual_l2,
            fallback_pilot_relative_residual_l2,
            unpreconditioned_pilot_residual_l2,
            unpreconditioned_pilot_relative_residual_l2)) {
        return "";
    }
    return json;
}

std::string right_preconditioner_fallback_json(
    const ProductionCpuDrivenResponseResult &result,
    char error_message[128])
{
    return right_preconditioner_fallback_json(
        result.right_preconditioner_auto_disabled,
        result.right_preconditioner_probe_disable_relative_threshold,
        result.right_preconditioner_auto_disable_reason,
        result.right_preconditioner_fallback_probe_available,
        result.right_preconditioner_fallback_probe_residual_l2_norm,
        result.right_preconditioner_fallback_probe_relative_residual_l2_norm,
        result.right_preconditioner_pilot_available,
        result.right_preconditioner_pilot_iterations,
        result.right_preconditioner_primary_pilot_residual_l2_norm,
        result.right_preconditioner_primary_pilot_relative_residual_l2_norm,
        result.right_preconditioner_fallback_pilot_residual_l2_norm,
        result.right_preconditioner_fallback_pilot_relative_residual_l2_norm,
        result.right_preconditioner_unpreconditioned_pilot_residual_l2_norm,
        result.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm,
        error_message);
}

std::string right_preconditioner_fallback_json(
    const MfemDrivenResponseValidationResult &result,
    char error_message[128])
{
    return right_preconditioner_fallback_json(
        result.right_preconditioner_auto_disabled,
        result.right_preconditioner_probe_disable_relative_threshold,
        result.right_preconditioner_auto_disable_reason,
        result.right_preconditioner_fallback_probe_available,
        result.right_preconditioner_fallback_probe_residual_l2_norm,
        result.right_preconditioner_fallback_probe_relative_residual_l2_norm,
        result.right_preconditioner_pilot_available,
        result.right_preconditioner_pilot_iterations,
        result.right_preconditioner_primary_pilot_residual_l2_norm,
        result.right_preconditioner_primary_pilot_relative_residual_l2_norm,
        result.right_preconditioner_fallback_pilot_residual_l2_norm,
        result.right_preconditioner_fallback_pilot_relative_residual_l2_norm,
        result.right_preconditioner_unpreconditioned_pilot_residual_l2_norm,
        result.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm,
        error_message);
}

std::string right_preconditioner_fallback_json(
    const DenseDrivenResponseValidationResult &result,
    char error_message[128])
{
    return right_preconditioner_fallback_json(
        result.right_preconditioner_auto_disabled,
        result.right_preconditioner_probe_disable_relative_threshold,
        result.right_preconditioner_auto_disable_reason,
        result.right_preconditioner_fallback_probe_available,
        result.right_preconditioner_fallback_probe_residual_l2_norm,
        result.right_preconditioner_fallback_probe_relative_residual_l2_norm,
        result.right_preconditioner_pilot_available,
        result.right_preconditioner_pilot_iterations,
        result.right_preconditioner_primary_pilot_residual_l2_norm,
        result.right_preconditioner_primary_pilot_relative_residual_l2_norm,
        result.right_preconditioner_fallback_pilot_residual_l2_norm,
        result.right_preconditioner_fallback_pilot_relative_residual_l2_norm,
        result.right_preconditioner_unpreconditioned_pilot_residual_l2_norm,
        result.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm,
        error_message);
}

std::string schur_preconditioner_quality_array_json(
    const double *values,
    std::uint64_t count,
    char error_message[128])
{
    std::string json = "[";
    for (std::uint64_t index = 0; index < count; ++index) {
        if (index != 0) {
            json += ",";
        }
        if (!append_format(
                json,
                error_message,
                "%.17g",
                values[index])) {
            return "[]";
        }
    }
    json += "]";
    return json;
}

const char *schur_preconditioner_quality_status(
    const MfemPhiConsistencySchurProviderContext &context) noexcept
{
    if (!context.schur_preconditioner_quality_available) {
        return "not_available";
    }
    const double eta =
        context.schur_preconditioner_last_observed_relative_residual_l2_norm;
    if (!std::isfinite(eta) || eta < 0.0) {
        return "invalid";
    }
    if (eta <= 0.30) {
        return "good";
    }
    if (eta <= 0.70) {
        return "bounded";
    }
    if (eta <= 0.90) {
        return "weak";
    }
    if (eta <= 1.05) {
        return "not_default";
    }
    return "harmful";
}

std::string schur_preconditioner_quality_json(
    const MfemPhiConsistencySchurProviderContext &context,
    char error_message[128])
{
    const std::uint64_t history_count = std::min<std::uint64_t>(
        context.schur_preconditioner_quality_history_count,
        kSchurPreconditionerQualityHistoryCapacity);
    const std::string residual_history =
        schur_preconditioner_quality_array_json(
            context.schur_preconditioner_sweep_relative_residual_l2_norm,
            history_count,
            error_message);
    const std::string correction_history =
        schur_preconditioner_quality_array_json(
            context.schur_preconditioner_sweep_correction_l2_norm,
            history_count,
            error_message);
    const std::string correction_operator_history =
        schur_preconditioner_quality_array_json(
            context.schur_preconditioner_sweep_correction_operator_l2_norm,
            history_count,
            error_message);
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"schur_preconditioner_quality_available\":%s,"
            "\"schur_preconditioner_quality_status\":\"%s\","
            "\"schur_preconditioner_quality_apply_count\":%llu,"
            "\"schur_preconditioner_quality_captured_apply_index\":%llu,"
            "\"schur_preconditioner_quality_sweep_count\":%llu,"
            "\"schur_preconditioner_quality_history_count\":%llu,"
            "\"schur_preconditioner_rhs_l2_norm\":%.17g,"
            "\"schur_preconditioner_initial_residual_l2_norm\":%.17g,"
            "\"schur_preconditioner_initial_relative_residual_l2_norm\":%.17g,"
            "\"schur_preconditioner_last_observed_residual_l2_norm\":%.17g,"
            "\"schur_preconditioner_last_observed_relative_residual_l2_norm\":%.17g,"
            "\"schur_preconditioner_last_correction_l2_norm\":%.17g,"
            "\"schur_preconditioner_last_correction_operator_l2_norm\":%.17g,"
            "\"schur_preconditioner_first_correction_plus_relative_residual_l2_norm\":%.17g,"
            "\"schur_preconditioner_first_correction_minus_relative_residual_l2_norm\":%.17g,"
            "\"schur_preconditioner_first_correction_optimal_relaxation\":%.17g,"
            "\"schur_preconditioner_first_correction_optimal_relative_residual_l2_norm\":%.17g,"
            "\"schur_preconditioner_sweep_relative_residual_l2_norm\":%s,"
            "\"schur_preconditioner_sweep_correction_l2_norm\":%s,"
            "\"schur_preconditioner_sweep_correction_operator_l2_norm\":%s,",
            context.schur_preconditioner_quality_available ? "true" : "false",
            schur_preconditioner_quality_status(context),
            static_cast<unsigned long long>(
                context.schur_preconditioner_quality_apply_count),
            static_cast<unsigned long long>(
                context.schur_preconditioner_quality_captured_apply_index),
            static_cast<unsigned long long>(
                context.schur_preconditioner_quality_sweep_count),
            static_cast<unsigned long long>(history_count),
            context.schur_preconditioner_rhs_l2_norm,
            context.schur_preconditioner_initial_residual_l2_norm,
            context.schur_preconditioner_initial_relative_residual_l2_norm,
            context.schur_preconditioner_last_observed_residual_l2_norm,
            context.schur_preconditioner_last_observed_relative_residual_l2_norm,
            context.schur_preconditioner_last_correction_l2_norm,
            context.schur_preconditioner_last_correction_operator_l2_norm,
            context.schur_preconditioner_first_correction_plus_relative_residual_l2_norm,
            context.schur_preconditioner_first_correction_minus_relative_residual_l2_norm,
            context.schur_preconditioner_first_correction_optimal_relaxation,
            context.schur_preconditioner_first_correction_optimal_relative_residual_l2_norm,
            residual_history.c_str(),
            correction_history.c_str(),
            correction_operator_history.c_str())) {
        return "";
    }
    return json;
}

const char *effective_preconditioner_variant(
    const char *initial_variant,
    const ProductionCpuDrivenResponseResult &result) noexcept
{
    if (!result.right_preconditioner_auto_disabled) {
        return initial_variant;
    }
    if (std::strstr(result.krylov_preconditioner, "schur_residual") != nullptr) {
        return "schur_residual";
    }
    if (std::strstr(result.krylov_preconditioner, "graph_demag_coarse") != nullptr) {
        return "graph_demag_coarse";
    }
    if (std::strstr(result.krylov_preconditioner, "demag_coarse") != nullptr) {
        return "demag_coarse";
    }
    if (std::strstr(result.krylov_preconditioner, "block_jacobi") != nullptr) {
        return "block_jacobi";
    }
    return "none";
}

std::string coupled_block_norms_diagnostics_json(
    const MfemDrivenResponseValidationResult &result,
    char error_message[128])
{
    if (!result.coupled_block_norms_available ||
        result.coupled_residual_partition_status[0] == '\0') {
        return "";
    }
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"coupled_residual_partition_status\":\"%s\","
            "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":%.17g,"
            "\"rhs_delta_phi_l2_norm\":%.17g,"
            "\"residual_delta_m_l2_norm\":%.17g,"
            "\"residual_delta_phi_l2_norm\":%.17g,"
            "\"relative_residual_delta_m_l2_norm\":%.17g,"
            "\"relative_residual_delta_phi_l2_norm\":%.17g,"
            "\"response_delta_m_l2_norm\":%.17g,"
            "\"response_delta_phi_l2_norm\":%.17g},",
            result.coupled_residual_partition_status,
            result.rhs_delta_m_l2_norm,
            result.rhs_delta_phi_l2_norm,
            result.residual_delta_m_l2_norm,
            result.residual_delta_phi_l2_norm,
            result.relative_residual_delta_m_l2_norm,
            result.relative_residual_delta_phi_l2_norm,
            result.response_delta_m_l2_norm,
            result.response_delta_phi_l2_norm)) {
        return "";
    }
    return json;
}

std::string coupled_block_norms_diagnostics_json(
    const DenseDrivenResponseValidationResult &result,
    char error_message[128])
{
    if (!result.coupled_block_norms_available ||
        result.coupled_residual_partition_status[0] == '\0') {
        return "";
    }
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"coupled_residual_partition_status\":\"%s\","
            "\"coupled_block_norms\":{\"rhs_delta_m_l2_norm\":%.17g,"
            "\"rhs_delta_phi_l2_norm\":%.17g,"
            "\"residual_delta_m_l2_norm\":%.17g,"
            "\"residual_delta_phi_l2_norm\":%.17g,"
            "\"relative_residual_delta_m_l2_norm\":%.17g,"
            "\"relative_residual_delta_phi_l2_norm\":%.17g,"
            "\"response_delta_m_l2_norm\":%.17g,"
            "\"response_delta_phi_l2_norm\":%.17g},",
            result.coupled_residual_partition_status,
            result.rhs_delta_m_l2_norm,
            result.rhs_delta_phi_l2_norm,
            result.residual_delta_m_l2_norm,
            result.residual_delta_phi_l2_norm,
            result.relative_residual_delta_m_l2_norm,
            result.relative_residual_delta_phi_l2_norm,
            result.response_delta_m_l2_norm,
            result.response_delta_phi_l2_norm)) {
        return "";
    }
    return json;
}

std::string demag_tangent_linearity_diagnostics_json(
    const DenseDrivenResponseValidationResult &result,
    char error_message[128])
{
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"demag_tangent_linearity_check\":%s,"
            "\"demag_tangent_probe_input_l2_norm\":%.17g,"
            "\"demag_tangent_probe_output_l2_norm\":%.17g,"
            "\"demag_tangent_additivity_max_abs_error\":%.17g,"
            "\"demag_tangent_homogeneity_max_abs_error\":%.17g,"
            "\"demag_tangent_additivity_relative_error\":%.17g,"
            "\"demag_tangent_homogeneity_relative_error\":%.17g,"
            "\"demag_tangent_repeat_relative_error\":%.17g,"
            "\"demag_tangent_zero_after_nonzero_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_available\":%s,"
            "\"demag_tangent_provider_parity_host_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_with_potential_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_difference_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_relative_l2_error\":%.17g,",
            result.demag_tangent_linearity_check ? "true" : "false",
            result.demag_tangent_probe_input_l2_norm,
            result.demag_tangent_probe_output_l2_norm,
            result.demag_tangent_additivity_max_abs_error,
            result.demag_tangent_homogeneity_max_abs_error,
            result.demag_tangent_additivity_relative_error,
            result.demag_tangent_homogeneity_relative_error,
            result.demag_tangent_repeat_relative_error,
            result.demag_tangent_zero_after_nonzero_l2_norm,
            result.demag_tangent_provider_parity_available ? "true" : "false",
            result.demag_tangent_provider_parity_host_l2_norm,
            result.demag_tangent_provider_parity_with_potential_l2_norm,
            result.demag_tangent_provider_parity_difference_l2_norm,
            result.demag_tangent_provider_parity_relative_l2_error)) {
        return "";
    }
    return json;
}

std::string demag_tangent_linearity_diagnostics_json(
    const MfemDrivenResponseValidationResult &result,
    char error_message[128])
{
    std::string json;
    if (!append_format(
            json,
            error_message,
            "\"demag_tangent_linearity_check\":%s,"
            "\"demag_tangent_probe_input_l2_norm\":%.17g,"
            "\"demag_tangent_probe_output_l2_norm\":%.17g,"
            "\"demag_tangent_additivity_max_abs_error\":%.17g,"
            "\"demag_tangent_homogeneity_max_abs_error\":%.17g,"
            "\"demag_tangent_additivity_relative_error\":%.17g,"
            "\"demag_tangent_homogeneity_relative_error\":%.17g,"
            "\"demag_tangent_repeat_relative_error\":%.17g,"
            "\"demag_tangent_zero_after_nonzero_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_available\":%s,"
            "\"demag_tangent_provider_parity_host_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_with_potential_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_difference_l2_norm\":%.17g,"
            "\"demag_tangent_provider_parity_relative_l2_error\":%.17g,",
            result.demag_tangent_linearity_check ? "true" : "false",
            result.demag_tangent_probe_input_l2_norm,
            result.demag_tangent_probe_output_l2_norm,
            result.demag_tangent_additivity_max_abs_error,
            result.demag_tangent_homogeneity_max_abs_error,
            result.demag_tangent_additivity_relative_error,
            result.demag_tangent_homogeneity_relative_error,
            result.demag_tangent_repeat_relative_error,
            result.demag_tangent_zero_after_nonzero_l2_norm,
            result.demag_tangent_provider_parity_available ? "true" : "false",
            result.demag_tangent_provider_parity_host_l2_norm,
            result.demag_tangent_provider_parity_with_potential_l2_norm,
            result.demag_tangent_provider_parity_difference_l2_norm,
            result.demag_tangent_provider_parity_relative_l2_error)) {
        return "";
    }
    return json;
}

bool detects_constant_phi_nullspace(
    const double *matrix_row_major,
    std::uint64_t coupled_dof_count,
    std::uint64_t phi_start,
    std::uint64_t delta_phi_dof_count) noexcept
{
    if (matrix_row_major == nullptr ||
        coupled_dof_count == 0 ||
        delta_phi_dof_count == 0 ||
        phi_start + delta_phi_dof_count > coupled_dof_count) {
        return false;
    }

    double max_abs_coefficient = 0.0;
    for (std::uint64_t row = 0; row < coupled_dof_count; ++row) {
        for (std::uint64_t column = 0; column < coupled_dof_count; ++column) {
            max_abs_coefficient = std::max(
                max_abs_coefficient,
                std::fabs(matrix_row_major[row * coupled_dof_count + column]));
        }
    }
    const double tolerance =
        std::max(1.0, max_abs_coefficient) *
        static_cast<double>(std::max<std::uint64_t>(coupled_dof_count, 1)) *
        1.0e-10;

    for (std::uint64_t row = 0; row < coupled_dof_count; ++row) {
        double row_sum = 0.0;
        for (std::uint64_t phi = 0; phi < delta_phi_dof_count; ++phi) {
            row_sum += matrix_row_major[row * coupled_dof_count + phi_start + phi];
        }
        if (std::fabs(row_sum) > tolerance) {
            return false;
        }
    }
    for (std::uint64_t column = 0; column < coupled_dof_count; ++column) {
        double column_sum = 0.0;
        for (std::uint64_t phi = 0; phi < delta_phi_dof_count; ++phi) {
            column_sum += matrix_row_major[(phi_start + phi) * coupled_dof_count + column];
        }
        if (std::fabs(column_sum) > tolerance) {
            return false;
        }
    }
    return true;
}

bool has_degenerate_periodic_node_pair(
    const std::uint64_t *node_pairs,
    std::uint64_t node_pair_count) noexcept
{
    if (node_pairs == nullptr) {
        return false;
    }
    for (std::uint64_t pair_index = 0; pair_index < node_pair_count; ++pair_index) {
        const std::uint64_t node_a = node_pairs[pair_index * 2];
        const std::uint64_t node_b = node_pairs[pair_index * 2 + 1];
        if (node_a == node_b) {
            return true;
        }
    }
    return false;
}

bool has_periodic_node_pair_out_of_range(
    const std::uint64_t *node_pairs,
    std::uint64_t node_pair_count,
    std::uint64_t node_count) noexcept
{
    if (node_pairs == nullptr) {
        return false;
    }
    for (std::uint64_t pair_index = 0; pair_index < node_pair_count; ++pair_index) {
        const std::uint64_t node_a = node_pairs[pair_index * 2];
        const std::uint64_t node_b = node_pairs[pair_index * 2 + 1];
        if (node_a >= node_count || node_b >= node_count) {
            return true;
        }
    }
    return false;
}

FrequencyDomainStatus apply_mfem_production_cpu_operator(
    MfemProductionCpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept
{
    if (adapter == nullptr || adapter->request == nullptr || in == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production CPU operator adapter");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseSolveRequest &request = *adapter->request;
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    MfemLinearizedOperatorDiagnostics diagnostics{};
    const double *operator_input = in;
    if (!adapter->static_periodic_representative_node.empty()) {
        project_static_periodic_tangent(
            adapter->static_periodic_representative_node,
            adapter->static_periodic_representative_count,
            in,
            adapter->projected_tangent.data());
        operator_input = adapter->projected_tangent.data();
    }
    const double *demag_tangent = nullptr;
    const bool prefer_demag_tangent_with_potential =
        request.requires_periodic_airbox_dynamic_demag &&
        problem.apply_demag_tangent_with_potential != nullptr;
    if (prefer_demag_tangent_with_potential) {
        if (adapter->demag_phi_workspace.size() !=
            static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count)) {
            adapter->demag_phi_workspace.assign(
                static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count),
                0.0);
        }
        const FrequencyDomainStatus demag_status =
            problem.apply_demag_tangent_with_potential(
                problem.demag_tangent_user_data,
                operator_input,
                adapter->demag_tangent.data(),
                adapter->demag_phi_workspace.data(),
                request.periodic_airbox_delta_phi_dof_count,
                error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    } else if (problem.apply_demag_tangent != nullptr) {
        const FrequencyDomainStatus demag_status = problem.apply_demag_tangent(
            problem.demag_tangent_user_data,
            operator_input,
            adapter->demag_tangent.data(),
            error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    } else if (problem.apply_demag_tangent_with_potential != nullptr) {
        std::vector<double> unused_phi(
            static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count),
            0.0);
        const FrequencyDomainStatus demag_status =
            problem.apply_demag_tangent_with_potential(
                problem.demag_tangent_user_data,
                operator_input,
                adapter->demag_tangent.data(),
                unused_phi.data(),
                request.periodic_airbox_delta_phi_dof_count,
                error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    } else if (problem.demag_tangent_matrix_row_major != nullptr) {
        const FrequencyDomainStatus demag_status = apply_dense_tangent_matrix(
            problem.demag_tangent_matrix_row_major,
            request.solve_request.operator_request.tangent_dof_count,
            operator_input,
            adapter->demag_tangent.data(),
            "MFEM explicit demag tangent",
            error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    }
    // Count successful real callback actions here, not estimates from the
    // iteration count. Matrix demag and field export are separate paths.
    if (problem.apply_demag_tangent || problem.apply_demag_tangent_with_potential) {
        ++adapter->dynamic_demag_apply_count;
    }
    const DrivenFrequencyResponseLinearizationPhysics *lin_phys =
        request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
            ? request.linearization_physics
            : nullptr;
    const FrequencyDomainStatus status = apply_mfem_linearized_cpu_operator(
        problem.descriptor,
        problem.layout,
        problem.nodes,
        problem.exchange_edges,
        problem.exchange_edge_count,
        problem.h_ext_a_per_m,
        problem.uniaxial_anisotropy_axis,
        problem.uniaxial_anisotropy_field_a_per_m,
        problem.alpha_per_node,
        request.solve_request.operator_request.gamma0,
        request.solve_request.operator_request.alpha,
        MfemLinearizedOperatorWorkspace{
            adapter->zeeman_blocks.data(),
            adapter->uniaxial_anisotropy_blocks.data(),
            adapter->exchange_tangent.data(),
            adapter->zeeman_tangent.data(),
            adapter->uniaxial_anisotropy_tangent.data(),
            adapter->effective_field_tangent.data(),
            nullptr,
            adapter->dmi_tangent.data(),
            problem.dmi_elements,
            problem.dmi_element_count,
            problem.dmi_lumped_mass,
            problem.dmi_ms_field,
            problem.dmi_uniform_ms,
            adapter->dmi_delta_xyz.data(),
            adapter->dmi_residual_xyz.data(),
            adapter->dmi_field_xyz.data(),
            demag_tangent,
            lin_phys != nullptr ? lin_phys->exchange_inv_mu0_ms_volume : nullptr,
            lin_phys != nullptr ? lin_phys->static_h_eff_parallel_a_per_m : nullptr,
        },
        operator_input,
        adapter->stiffness_tangent.data(),
        adapter->mass_tangent.data(),
        &diagnostics);
    if (status != FrequencyDomainStatus::ok) {
        std::snprintf(error_message, 128, "%s", diagnostics.error_message);
        return status;
    }
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->stiffness_tangent.data());
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->mass_tangent.data());
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_production_cpu_stiffness_without_demag(
    MfemProductionCpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept
{
    if (adapter == nullptr || adapter->request == nullptr || in == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production CPU no-demag operator adapter");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseSolveRequest &request = *adapter->request;
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const double *operator_input = in;
    if (!adapter->static_periodic_representative_node.empty()) {
        project_static_periodic_tangent(
            adapter->static_periodic_representative_node,
            adapter->static_periodic_representative_count,
            in,
            adapter->projected_tangent.data());
        operator_input = adapter->projected_tangent.data();
    }
    MfemOperatorContextDescriptor no_demag_descriptor = problem.descriptor;
    no_demag_descriptor.demag_enabled = false;
    no_demag_descriptor.demag_kind = FrequencyDomainDemagKind::none;
    MfemLinearizedOperatorDiagnostics diagnostics{};
    const DrivenFrequencyResponseLinearizationPhysics *lin_phys_no_demag =
        request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
            ? request.linearization_physics
            : nullptr;
    const FrequencyDomainStatus status = apply_mfem_linearized_cpu_operator(
        no_demag_descriptor,
        problem.layout,
        problem.nodes,
        problem.exchange_edges,
        problem.exchange_edge_count,
        problem.h_ext_a_per_m,
        problem.uniaxial_anisotropy_axis,
        problem.uniaxial_anisotropy_field_a_per_m,
        problem.alpha_per_node,
        request.solve_request.operator_request.gamma0,
        request.solve_request.operator_request.alpha,
        MfemLinearizedOperatorWorkspace{
            adapter->zeeman_blocks.data(),
            adapter->uniaxial_anisotropy_blocks.data(),
            adapter->exchange_tangent.data(),
            adapter->zeeman_tangent.data(),
            adapter->uniaxial_anisotropy_tangent.data(),
            adapter->effective_field_tangent.data(),
            nullptr,
            adapter->dmi_tangent.data(),
            problem.dmi_elements,
            problem.dmi_element_count,
            problem.dmi_lumped_mass,
            problem.dmi_ms_field,
            problem.dmi_uniform_ms,
            adapter->dmi_delta_xyz.data(),
            adapter->dmi_residual_xyz.data(),
            adapter->dmi_field_xyz.data(),
            nullptr,
            lin_phys_no_demag != nullptr ? lin_phys_no_demag->exchange_inv_mu0_ms_volume : nullptr,
            lin_phys_no_demag != nullptr ? lin_phys_no_demag->static_h_eff_parallel_a_per_m : nullptr,
        },
        operator_input,
        adapter->stiffness_tangent.data(),
        adapter->mass_tangent.data(),
        &diagnostics);
    if (status != FrequencyDomainStatus::ok) {
        std::snprintf(error_message, 128, "%s", diagnostics.error_message);
        return status;
    }
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->stiffness_tangent.data());
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_production_cpu_mass_only(
    MfemProductionCpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept
{
    if (adapter == nullptr || adapter->request == nullptr || in == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production CPU mass adapter");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseSolveRequest &request = *adapter->request;
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const double *operator_input = in;
    if (!adapter->static_periodic_representative_node.empty()) {
        project_static_periodic_tangent(
            adapter->static_periodic_representative_node,
            adapter->static_periodic_representative_count,
            in,
            adapter->projected_tangent.data());
        operator_input = adapter->projected_tangent.data();
    }
    TangentFrequencyMassDiagnostics diagnostics{};
    const FrequencyDomainStatus status = apply_tangent_frequency_mass_operator(
        problem.nodes,
        operator_input,
        TangentWorkspaceShape{
            problem.descriptor.node_count,
            problem.descriptor.full_dof_count,
            problem.descriptor.tangent_dof_count,
        },
        request.solve_request.operator_request.alpha,
        problem.alpha_per_node,
        adapter->mass_tangent.data(),
        &diagnostics);
    if (status != FrequencyDomainStatus::ok) {
        std::snprintf(error_message, 128, "%s", diagnostics.error_message);
        return status;
    }
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->mass_tangent.data());
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_production_cpu_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionCpuOperatorAdapter *>(user_data);
    if (out == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production CPU stiffness output");
        return FrequencyDomainStatus::validation_error;
    }
    const FrequencyDomainStatus status =
        apply_mfem_production_cpu_operator(adapter, in, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    std::memcpy(
        out,
        adapter->stiffness_tangent.data(),
        static_cast<std::size_t>(adapter->request->solve_request.operator_request.tangent_dof_count * sizeof(double)));
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_production_cpu_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionCpuOperatorAdapter *>(user_data);
    if (out == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production CPU mass output");
        return FrequencyDomainStatus::validation_error;
    }
    const FrequencyDomainStatus status =
        apply_mfem_production_cpu_mass_only(adapter, in, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    std::memcpy(
        out,
        adapter->mass_tangent.data(),
        static_cast<std::size_t>(adapter->request->solve_request.operator_request.tangent_dof_count * sizeof(double)));
    return FrequencyDomainStatus::ok;
}

// Canonical linearized LLG equation: (i*sigma*omega*B_alpha - L) q = f,
// where L = +K (precession stiffness) and B_alpha = +M (Gilbert damping mass).
FrequencyDomainStatus apply_mfem_production_cpu_canonical_l(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    return apply_mfem_production_cpu_stiffness(user_data, in, out, error_message);
}

FrequencyDomainStatus apply_mfem_production_cpu_canonical_b_alpha(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    return apply_mfem_production_cpu_mass(user_data, in, out, error_message);
}

FrequencyDomainStatus apply_mfem_production_cpu_canonical_pencil(
    void *user_data,
    const double *in,
    double *out_l,
    double *out_b_alpha,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionCpuOperatorAdapter *>(user_data);
    if (out_l == nullptr || out_b_alpha == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM canonical pencil output");
        return FrequencyDomainStatus::validation_error;
    }
    const FrequencyDomainStatus status =
        apply_mfem_production_cpu_operator(adapter, in, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    const std::uint64_t n = adapter->request->solve_request.operator_request.tangent_dof_count;
    for (std::uint64_t i = 0; i < n; ++i) {
        out_l[i] = adapter->stiffness_tangent[i];
        out_b_alpha[i] = adapter->mass_tangent[i];
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_phi_consistency_schur_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    const DrivenFrequencyResponseSolveRequest *context_request =
        context == nullptr
            ? nullptr
            : context->use_gpu_operator
                ? context->gpu_adapter.request
                : context->adapter.request;
    if (context == nullptr ||
        context_request == nullptr ||
        in == nullptr ||
        out == nullptr ||
        context->delta_m_tangent_dof_count == 0 ||
        context->delta_phi_dof_count == 0) {
        std::snprintf(error_message, 128, "MFEM phi-consistency Schur provider requires coupled buffers");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        context_request->mfem_validation_problem;
    if (problem.apply_demag_tangent_with_potential == nullptr) {
        std::snprintf(error_message, 128, "MFEM phi-consistency Schur provider requires demag tangent-with-potential callback");
        return FrequencyDomainStatus::validation_error;
    }

    const FrequencyDomainStatus stiffness_status =
        context->use_gpu_operator
            ? apply_mfem_production_gpu_stiffness(
                &context->gpu_adapter,
                in,
                out,
                error_message)
            : apply_mfem_production_cpu_stiffness(
                &context->adapter,
                in,
                out,
                error_message);
    if (stiffness_status != FrequencyDomainStatus::ok) {
        return stiffness_status;
    }
    const double *demag_operator_input = in;
    if (context->use_gpu_operator) {
        if (!context->gpu_adapter.static_periodic_representative_node.empty()) {
            demag_operator_input = context->gpu_adapter.projected_tangent.data();
        }
    } else if (!context->adapter.static_periodic_representative_node.empty()) {
        demag_operator_input = context->adapter.projected_tangent.data();
    }
    const std::vector<double> *operator_phi_workspace = nullptr;
    if (context->use_gpu_operator &&
        context->gpu_adapter.demag_phi_workspace.size() ==
            static_cast<std::size_t>(context->delta_phi_dof_count)) {
        operator_phi_workspace = &context->gpu_adapter.demag_phi_workspace;
    } else if (!context->use_gpu_operator &&
        context->adapter.demag_phi_workspace.size() ==
            static_cast<std::size_t>(context->delta_phi_dof_count)) {
        operator_phi_workspace = &context->adapter.demag_phi_workspace;
    }
    if (operator_phi_workspace != nullptr) {
        std::memcpy(
            context->delta_phi_workspace.data(),
            operator_phi_workspace->data(),
            static_cast<std::size_t>(context->delta_phi_dof_count * sizeof(double)));
    } else {
        const FrequencyDomainStatus demag_status =
            problem.apply_demag_tangent_with_potential(
                problem.demag_tangent_user_data,
                demag_operator_input,
                context->demag_tangent_workspace.data(),
                context->delta_phi_workspace.data(),
                context->delta_phi_dof_count,
                error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
    }

    double *phi_out = out + context->delta_m_tangent_dof_count;
    const double *phi_in = in + context->delta_m_tangent_dof_count;
    for (std::uint64_t phi = 0; phi < context->delta_phi_dof_count; ++phi) {
        phi_out[phi] =
            phi_in[phi] -
            context->delta_phi_workspace[static_cast<std::size_t>(phi)];
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_phi_consistency_schur_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    const DrivenFrequencyResponseSolveRequest *context_request =
        context == nullptr
            ? nullptr
            : context->use_gpu_operator
                ? context->gpu_adapter.request
                : context->adapter.request;
    if (context == nullptr ||
        context_request == nullptr ||
        in == nullptr ||
        out == nullptr ||
        context->delta_m_tangent_dof_count == 0 ||
        context->delta_phi_dof_count == 0) {
        std::snprintf(error_message, 128, "MFEM phi-consistency Schur mass provider requires coupled buffers");
        return FrequencyDomainStatus::validation_error;
    }
    const FrequencyDomainStatus mass_status =
        context->use_gpu_operator
            ? apply_mfem_production_gpu_mass(
                &context->gpu_adapter,
                in,
                out,
                error_message)
            : apply_mfem_production_cpu_mass(
                &context->adapter,
                in,
                out,
                error_message);
    if (mass_status != FrequencyDomainStatus::ok) {
        return mass_status;
    }
    std::fill(
        out + context->delta_m_tangent_dof_count,
        out + context->delta_m_tangent_dof_count + context->delta_phi_dof_count,
        0.0);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_phi_consistency_schur_right_preconditioner(
    void *user_data,
    double omega,
    const double *in,
    double *out,
    std::uint64_t coupled_dof_count,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    if (context == nullptr ||
        context->adapter.request == nullptr ||
        in == nullptr ||
        out == nullptr ||
        context->delta_m_tangent_dof_count == 0 ||
        context->delta_phi_dof_count == 0 ||
        coupled_dof_count != context->delta_m_tangent_dof_count + context->delta_phi_dof_count) {
        std::snprintf(error_message, 128, "MFEM phi-consistency Schur preconditioner requires coupled buffers");
        return FrequencyDomainStatus::validation_error;
    }
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        context->adapter.request->mfem_validation_problem;
    if (problem.apply_demag_tangent_with_potential == nullptr) {
        std::snprintf(error_message, 128, "MFEM phi-consistency Schur preconditioner requires demag tangent-with-potential callback");
        return FrequencyDomainStatus::validation_error;
    }
    const std::uint64_t delta_m = context->delta_m_tangent_dof_count;
    const std::uint64_t delta_phi = context->delta_phi_dof_count;
    context->preconditioner_magnetic_input.assign(
        static_cast<std::size_t>(delta_m * 2),
        0.0);
    context->preconditioner_magnetic_output.assign(
        static_cast<std::size_t>(delta_m * 2),
        0.0);
    std::memcpy(
        context->preconditioner_magnetic_input.data(),
        in,
        static_cast<std::size_t>(delta_m * sizeof(double)));
    std::memcpy(
        context->preconditioner_magnetic_input.data() + delta_m,
        in + coupled_dof_count,
        static_cast<std::size_t>(delta_m * sizeof(double)));

    ProductionCpuFrequencyDomainRightPreconditioner magnetic_preconditioner = nullptr;
    if (context->adapter.graph_preconditioner_enabled) {
        magnetic_preconditioner = apply_mfem_tangent_graph_demag_coarse_right_preconditioner;
    } else if (context->adapter.demag_coarse_preconditioner_enabled) {
        magnetic_preconditioner = apply_mfem_tangent_demag_coarse_right_preconditioner;
    } else if (context->adapter.block_jacobi_preconditioner_enabled) {
        magnetic_preconditioner = apply_mfem_tangent_block_jacobi_right_preconditioner;
    }
    if (magnetic_preconditioner == nullptr) {
        std::memcpy(
            context->preconditioner_magnetic_output.data(),
            context->preconditioner_magnetic_input.data(),
            static_cast<std::size_t>(delta_m * 2 * sizeof(double)));
    } else {
        const FrequencyDomainStatus status = magnetic_preconditioner(
            &context->adapter,
            omega,
            context->preconditioner_magnetic_input.data(),
            context->preconditioner_magnetic_output.data(),
            delta_m,
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }

    std::memcpy(
        out,
        context->preconditioner_magnetic_output.data(),
        static_cast<std::size_t>(delta_m * sizeof(double)));
    std::memcpy(
        out + coupled_dof_count,
        context->preconditioner_magnetic_output.data() + delta_m,
        static_cast<std::size_t>(delta_m * sizeof(double)));

    context->preconditioner_phi_real.assign(static_cast<std::size_t>(delta_phi), 0.0);
    context->preconditioner_phi_imag.assign(static_cast<std::size_t>(delta_phi), 0.0);
    FrequencyDomainStatus phi_status = problem.apply_demag_tangent_with_potential(
        problem.demag_tangent_user_data,
        context->preconditioner_magnetic_output.data(),
        context->demag_tangent_workspace.data(),
        context->preconditioner_phi_real.data(),
        delta_phi,
        error_message);
    if (phi_status != FrequencyDomainStatus::ok) {
        return phi_status;
    }
    phi_status = problem.apply_demag_tangent_with_potential(
        problem.demag_tangent_user_data,
        context->preconditioner_magnetic_output.data() + delta_m,
        context->demag_tangent_workspace.data(),
        context->preconditioner_phi_imag.data(),
        delta_phi,
        error_message);
    if (phi_status != FrequencyDomainStatus::ok) {
        return phi_status;
    }

    for (std::uint64_t phi = 0; phi < delta_phi; ++phi) {
        out[delta_m + phi] =
            in[delta_m + phi] +
            context->preconditioner_phi_real[static_cast<std::size_t>(phi)];
        out[coupled_dof_count + delta_m + phi] =
            in[coupled_dof_count + delta_m + phi] +
            context->preconditioner_phi_imag[static_cast<std::size_t>(phi)];
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus ensure_mfem_production_gpu_operator_context(
    MfemProductionGpuOperatorAdapter *adapter,
    char error_message[128]) noexcept
{
    if (adapter == nullptr || adapter->request == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production GPU operator buffers");
        return FrequencyDomainStatus::validation_error;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    if (adapter->gpu_operator_context != nullptr) {
        return FrequencyDomainStatus::ok;
    }
    const DrivenFrequencyResponseSolveRequest &request = *adapter->request;
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    void *gpu_operator_context = nullptr;
    const int create_rc =
        fullmag_fem_frequency_domain_create_mfem_gpu_operator_context(
            static_cast<unsigned long long>(problem.descriptor.node_count),
            static_cast<unsigned long long>(
                request.solve_request.operator_request.tangent_dof_count),
            problem.nodes,
            problem.descriptor.exchange_enabled ? 1 : 0,
            problem.exchange_edges,
            static_cast<unsigned long long>(problem.exchange_edge_count),
            problem.descriptor.zeeman_enabled ? 1 : 0,
            problem.h_ext_a_per_m,
            problem.descriptor.uniaxial_anisotropy_enabled ? 1 : 0,
            problem.uniaxial_anisotropy_axis,
            problem.uniaxial_anisotropy_field_a_per_m,
            problem.alpha_per_node,
            problem.descriptor.dmi_enabled ? 1 : 0,
            problem.dmi_elements,
            static_cast<unsigned long long>(problem.dmi_element_count),
            problem.dmi_lumped_mass,
            problem.dmi_ms_field,
            problem.dmi_uniform_ms,
            request.solve_request.operator_request.alpha,
            request.solve_request.operator_request.gamma0,
            &gpu_operator_context,
            error_message,
            128);
    if (create_rc != 0 || gpu_operator_context == nullptr) {
        return FrequencyDomainStatus::operator_error;
    }
    if (request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion &&
        request.linearization_physics != nullptr) {
        const DrivenFrequencyResponseLinearizationPhysics &phys =
            *request.linearization_physics;
        if (phys.exchange_inv_mu0_ms_volume != nullptr ||
            phys.static_h_eff_parallel_a_per_m != nullptr) {
            const int phys_rc =
                fullmag_fem_frequency_domain_set_mfem_gpu_operator_physics(
                    gpu_operator_context,
                    phys.exchange_inv_mu0_ms_volume,
                    static_cast<unsigned long long>(phys.exchange_inv_mu0_ms_volume_len),
                    phys.static_h_eff_parallel_a_per_m,
                    static_cast<unsigned long long>(phys.static_h_eff_parallel_a_per_m_len),
                    error_message,
                    128);
            if (phys_rc != 0) {
                fullmag_fem_frequency_domain_destroy_mfem_gpu_operator_context(
                    gpu_operator_context);
                return FrequencyDomainStatus::operator_error;
            }
        }
    }
    adapter->gpu_operator_context = gpu_operator_context;
    return FrequencyDomainStatus::ok;
#else
    (void)adapter;
    std::snprintf(error_message, 128, "native FEM frequency-domain production GPU requires CUDA runtime");
    return FrequencyDomainStatus::unavailable;
#endif
}

FrequencyDomainStatus apply_mfem_production_gpu_operator(
    MfemProductionGpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept
{
    if (adapter == nullptr || adapter->request == nullptr || in == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production GPU operator buffers");
        return FrequencyDomainStatus::validation_error;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    const FrequencyDomainStatus context_status =
        ensure_mfem_production_gpu_operator_context(adapter, error_message);
    if (context_status != FrequencyDomainStatus::ok) {
        return context_status;
    }
    const DrivenFrequencyResponseSolveRequest &request = *adapter->request;
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const double *operator_input = in;
    if (!adapter->static_periodic_representative_node.empty()) {
        project_static_periodic_tangent(
            adapter->static_periodic_representative_node,
            adapter->static_periodic_representative_count,
            in,
            adapter->projected_tangent.data());
        operator_input = adapter->projected_tangent.data();
    }
    const double *demag_tangent = nullptr;
    const bool prefer_demag_tangent_with_potential =
        request.requires_periodic_airbox_dynamic_demag &&
        problem.apply_demag_tangent_with_potential != nullptr;
    if (prefer_demag_tangent_with_potential) {
        if (adapter->demag_phi_workspace.size() !=
            static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count)) {
            adapter->demag_phi_workspace.assign(
                static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count),
                0.0);
        }
        const FrequencyDomainStatus demag_status =
            problem.apply_demag_tangent_with_potential(
                problem.demag_tangent_user_data,
                operator_input,
                adapter->demag_tangent.data(),
                adapter->demag_phi_workspace.data(),
                request.periodic_airbox_delta_phi_dof_count,
                error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    } else if (problem.apply_demag_tangent != nullptr) {
        const FrequencyDomainStatus demag_status = problem.apply_demag_tangent(
            problem.demag_tangent_user_data,
            operator_input,
            adapter->demag_tangent.data(),
            error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    } else if (problem.apply_demag_tangent_with_potential != nullptr) {
        std::vector<double> unused_phi(
            static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count),
            0.0);
        const FrequencyDomainStatus demag_status =
            problem.apply_demag_tangent_with_potential(
                problem.demag_tangent_user_data,
                operator_input,
                adapter->demag_tangent.data(),
                unused_phi.data(),
                request.periodic_airbox_delta_phi_dof_count,
                error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    } else if (problem.demag_tangent_matrix_row_major != nullptr) {
        const FrequencyDomainStatus demag_status = apply_dense_tangent_matrix(
            problem.demag_tangent_matrix_row_major,
            request.solve_request.operator_request.tangent_dof_count,
            operator_input,
            adapter->demag_tangent.data(),
            "MFEM explicit demag tangent",
            error_message);
        if (demag_status != FrequencyDomainStatus::ok) {
            return demag_status;
        }
        demag_tangent = adapter->demag_tangent.data();
    }
    const int rc = fullmag_fem_frequency_domain_apply_mfem_gpu_operator_context(
        adapter->gpu_operator_context,
        demag_tangent,
        operator_input,
        adapter->stiffness_tangent.data(),
        adapter->mass_tangent.data(),
        error_message,
        128);
    if (rc != 0) {
        return FrequencyDomainStatus::operator_error;
    }
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->stiffness_tangent.data());
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->mass_tangent.data());
    return FrequencyDomainStatus::ok;
#else
    (void)adapter;
    (void)in;
    std::snprintf(error_message, 128, "native FEM frequency-domain production GPU requires CUDA runtime");
    return FrequencyDomainStatus::unavailable;
#endif
}

FrequencyDomainStatus apply_mfem_production_gpu_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionGpuOperatorAdapter *>(user_data);
    if (out == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production GPU stiffness output");
        return FrequencyDomainStatus::validation_error;
    }
    const FrequencyDomainStatus status =
        apply_mfem_production_gpu_operator(adapter, in, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    std::memcpy(
        out,
        adapter->stiffness_tangent.data(),
        static_cast<std::size_t>(adapter->request->solve_request.operator_request.tangent_dof_count * sizeof(double)));
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_production_gpu_mass_only(
    MfemProductionGpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept
{
    if (adapter == nullptr || adapter->request == nullptr || in == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production GPU mass adapter");
        return FrequencyDomainStatus::validation_error;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    const DrivenFrequencyResponseSolveRequest &request = *adapter->request;
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const double *operator_input = in;
    if (!adapter->static_periodic_representative_node.empty()) {
        project_static_periodic_tangent(
            adapter->static_periodic_representative_node,
            adapter->static_periodic_representative_count,
            in,
            adapter->projected_tangent.data());
        operator_input = adapter->projected_tangent.data();
    }
    TangentFrequencyMassDiagnostics diagnostics{};
    const FrequencyDomainStatus status = apply_tangent_frequency_mass_operator(
        problem.nodes,
        operator_input,
        TangentWorkspaceShape{
            problem.descriptor.node_count,
            problem.descriptor.full_dof_count,
            problem.descriptor.tangent_dof_count,
        },
        request.solve_request.operator_request.alpha,
        problem.alpha_per_node,
        adapter->mass_tangent.data(),
        &diagnostics);
    if (status != FrequencyDomainStatus::ok) {
        std::snprintf(error_message, 128, "%s", diagnostics.error_message);
        return status;
    }
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->mass_tangent.data());
    (void)request;
    return FrequencyDomainStatus::ok;
#else
    (void)adapter;
    (void)in;
    std::snprintf(error_message, 128, "native FEM frequency-domain production GPU mass requires CUDA runtime");
    return FrequencyDomainStatus::unavailable;
#endif
}

FrequencyDomainStatus apply_mfem_production_gpu_stiffness_without_demag(
    MfemProductionGpuOperatorAdapter *adapter,
    const double *in,
    char error_message[128]) noexcept
{
    if (adapter == nullptr || adapter->request == nullptr || in == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production GPU no-demag stiffness adapter");
        return FrequencyDomainStatus::validation_error;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    const FrequencyDomainStatus context_status =
        ensure_mfem_production_gpu_operator_context(adapter, error_message);
    if (context_status != FrequencyDomainStatus::ok) {
        return context_status;
    }
    const DrivenFrequencyResponseSolveRequest &request = *adapter->request;
    const double *operator_input = in;
    if (!adapter->static_periodic_representative_node.empty()) {
        project_static_periodic_tangent(
            adapter->static_periodic_representative_node,
            adapter->static_periodic_representative_count,
            in,
            adapter->projected_tangent.data());
        operator_input = adapter->projected_tangent.data();
    }
    const int rc = fullmag_fem_frequency_domain_apply_mfem_gpu_operator_context(
        adapter->gpu_operator_context,
        nullptr,
        operator_input,
        adapter->stiffness_tangent.data(),
        adapter->mass_tangent.data(),
        error_message,
        128);
    if (rc != 0) {
        return FrequencyDomainStatus::operator_error;
    }
    project_static_periodic_tangent_in_place(
        adapter->static_periodic_representative_node,
        adapter->static_periodic_representative_count,
        adapter->static_periodic_projection_workspace,
        adapter->stiffness_tangent.data());
    (void)request;
    return FrequencyDomainStatus::ok;
#else
    (void)adapter;
    (void)in;
    std::snprintf(error_message, 128, "native FEM frequency-domain production GPU no-demag stiffness requires CUDA runtime");
    return FrequencyDomainStatus::unavailable;
#endif
}

FrequencyDomainStatus apply_mfem_production_gpu_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *adapter = static_cast<MfemProductionGpuOperatorAdapter *>(user_data);
    if (out == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM production GPU mass output");
        return FrequencyDomainStatus::validation_error;
    }
    const FrequencyDomainStatus status =
        apply_mfem_production_gpu_mass_only(adapter, in, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    std::memcpy(
        out,
        adapter->mass_tangent.data(),
        static_cast<std::size_t>(adapter->request->solve_request.operator_request.tangent_dof_count * sizeof(double)));
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_static_periodic_reduced_mfem_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    if (context == nullptr ||
        !context->reduced_tangent_map.active() ||
        in == nullptr ||
        out == nullptr) {
        std::snprintf(error_message, 128, "static-periodic reduced stiffness requires reduced context");
        return FrequencyDomainStatus::validation_error;
    }
    context->reduced_full_input.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count),
        0.0);
    context->reduced_full_output.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count),
        0.0);
    lift_static_periodic_tangent_from_reduced(
        context->reduced_tangent_map,
        in,
        context->reduced_full_input.data());
    const FrequencyDomainStatus status =
        context->use_gpu_operator
            ? apply_mfem_production_gpu_stiffness(
                &context->gpu_adapter,
                context->reduced_full_input.data(),
                context->reduced_full_output.data(),
                error_message)
            : apply_mfem_production_cpu_stiffness(
                &context->adapter,
                context->reduced_full_input.data(),
                context->reduced_full_output.data(),
                error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    compress_static_periodic_tangent_to_reduced(
        context->reduced_tangent_map,
        context->use_gpu_operator
            ? context->gpu_adapter.static_periodic_representative_count
            : context->adapter.static_periodic_representative_count,
        context->reduced_full_output.data(),
        out);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_static_periodic_reduced_mfem_stiffness_without_demag(
    MfemPhiConsistencySchurProviderContext *context,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    if (context == nullptr ||
        !context->reduced_tangent_map.active() ||
        in == nullptr ||
        out == nullptr) {
        std::snprintf(error_message, 128, "static-periodic reduced no-demag stiffness requires reduced context");
        return FrequencyDomainStatus::validation_error;
    }
    context->reduced_full_input.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count),
        0.0);
    context->reduced_full_output.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count),
        0.0);
    lift_static_periodic_tangent_from_reduced(
        context->reduced_tangent_map,
        in,
        context->reduced_full_input.data());
    const FrequencyDomainStatus status =
        context->use_gpu_operator
            ? apply_mfem_production_gpu_stiffness_without_demag(
                &context->gpu_adapter,
                context->reduced_full_input.data(),
                error_message)
            : apply_mfem_production_cpu_stiffness_without_demag(
                &context->adapter,
                context->reduced_full_input.data(),
                error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    const double *full_output = context->use_gpu_operator
        ? context->gpu_adapter.stiffness_tangent.data()
        : context->adapter.stiffness_tangent.data();
    compress_static_periodic_tangent_to_reduced(
        context->reduced_tangent_map,
        context->use_gpu_operator
            ? context->gpu_adapter.static_periodic_representative_count
            : context->adapter.static_periodic_representative_count,
        full_output,
        out);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_static_periodic_reduced_mfem_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    if (context == nullptr ||
        !context->reduced_tangent_map.active() ||
        in == nullptr ||
        out == nullptr) {
        std::snprintf(error_message, 128, "static-periodic reduced mass requires reduced context");
        return FrequencyDomainStatus::validation_error;
    }
    context->reduced_full_input.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count),
        0.0);
    context->reduced_full_output.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count),
        0.0);
    lift_static_periodic_tangent_from_reduced(
        context->reduced_tangent_map,
        in,
        context->reduced_full_input.data());
    const FrequencyDomainStatus status =
        context->use_gpu_operator
            ? apply_mfem_production_gpu_mass(
                &context->gpu_adapter,
                context->reduced_full_input.data(),
                context->reduced_full_output.data(),
                error_message)
            : apply_mfem_production_cpu_mass(
                &context->adapter,
                context->reduced_full_input.data(),
                context->reduced_full_output.data(),
                error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    compress_static_periodic_tangent_to_reduced(
        context->reduced_tangent_map,
        context->use_gpu_operator
            ? context->gpu_adapter.static_periodic_representative_count
            : context->adapter.static_periodic_representative_count,
        context->reduced_full_output.data(),
        out);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus probe_static_periodic_reduced_gpu_operator_parity(
    MfemPhiConsistencySchurProviderContext *context,
    std::uint64_t reduced_tangent_dof_count,
    double omega_rad_per_s,
    MfemGpuOperatorParityProbe &probe,
    char error_message[128]) noexcept
{
    if (context == nullptr ||
        !context->use_gpu_operator ||
        !context->reduced_tangent_map.active() ||
        reduced_tangent_dof_count == 0 ||
        reduced_tangent_dof_count !=
            context->reduced_tangent_map.reduced_tangent_dof_count) {
        probe.available = false;
        if (context == nullptr) {
            probe.unavailable_reason = "null_context";
        } else if (!context->use_gpu_operator) {
            probe.unavailable_reason = "gpu_operator_disabled";
        } else if (!context->reduced_tangent_map.active()) {
            probe.unavailable_reason = "static_periodic_reduced_tangent_map_inactive";
        } else if (reduced_tangent_dof_count == 0) {
            probe.unavailable_reason = "zero_reduced_tangent_dof_count";
        } else {
            probe.unavailable_reason = "reduced_tangent_dof_count_mismatch";
        }
        return FrequencyDomainStatus::ok;
    }

    std::vector<double> input(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> cpu_stiffness(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> gpu_stiffness(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> gpu_stiffness_repeat(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> cpu_stiffness_without_demag(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> gpu_stiffness_without_demag(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> cpu_mass(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> gpu_mass(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> gpu_mass_repeat(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> cpu_demag_stiffness_component(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> gpu_demag_stiffness_component(static_cast<std::size_t>(reduced_tangent_dof_count));
    std::vector<double> difference(static_cast<std::size_t>(reduced_tangent_dof_count));
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        input[static_cast<std::size_t>(dof)] =
            0.125 * std::sin(0.37 * static_cast<double>(dof + 1)) +
            0.075 * std::cos(0.19 * static_cast<double>(dof + 3));
    }

    const bool original_use_gpu_operator = context->use_gpu_operator;
    context->use_gpu_operator = false;
    FrequencyDomainStatus status = apply_static_periodic_reduced_mfem_stiffness(
        context,
        input.data(),
        cpu_stiffness.data(),
        error_message);
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            input.data(),
            cpu_mass.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness_without_demag(
            context,
            input.data(),
            cpu_stiffness_without_demag.data(),
            error_message);
    }
    context->use_gpu_operator = true;
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness(
            context,
            input.data(),
            gpu_stiffness.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            input.data(),
            gpu_mass.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness_without_demag(
            context,
            input.data(),
            gpu_stiffness_without_demag.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness(
            context,
            input.data(),
            gpu_stiffness_repeat.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            input.data(),
            gpu_mass_repeat.data(),
            error_message);
    }
    context->use_gpu_operator = original_use_gpu_operator;
    if (status != FrequencyDomainStatus::ok) {
        probe.available = false;
        return status;
    }

    probe.stiffness_cpu_l2_norm =
        l2_norm(cpu_stiffness.data(), reduced_tangent_dof_count);
    probe.stiffness_gpu_l2_norm =
        l2_norm(gpu_stiffness.data(), reduced_tangent_dof_count);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        difference[static_cast<std::size_t>(dof)] =
            gpu_stiffness[static_cast<std::size_t>(dof)] -
            cpu_stiffness[static_cast<std::size_t>(dof)];
    }
    probe.stiffness_difference_l2_norm =
        l2_norm(difference.data(), reduced_tangent_dof_count);
    probe.stiffness_relative_l2_error =
        probe.stiffness_difference_l2_norm /
        std::max(1.0, probe.stiffness_cpu_l2_norm);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        difference[static_cast<std::size_t>(dof)] =
            gpu_stiffness_repeat[static_cast<std::size_t>(dof)] -
            gpu_stiffness[static_cast<std::size_t>(dof)];
    }
    probe.stiffness_repeat_relative_l2_error =
        l2_norm(difference.data(), reduced_tangent_dof_count) /
        std::max(1.0, probe.stiffness_gpu_l2_norm);

    const std::uint64_t full_tangent_dof_count =
        context->reduced_tangent_map.full_tangent_dof_count;
    if (context->adapter.demag_tangent.size() ==
            static_cast<std::size_t>(full_tangent_dof_count) &&
        context->gpu_adapter.demag_tangent.size() ==
            static_cast<std::size_t>(full_tangent_dof_count) &&
        !context->adapter.demag_tangent.empty()) {
        probe.demag_tangent_cpu_l2_norm =
            l2_norm(context->adapter.demag_tangent.data(), full_tangent_dof_count);
        probe.demag_tangent_gpu_l2_norm =
            l2_norm(context->gpu_adapter.demag_tangent.data(), full_tangent_dof_count);
        std::vector<double> demag_tangent_difference(
            static_cast<std::size_t>(full_tangent_dof_count),
            0.0);
        for (std::uint64_t dof = 0; dof < full_tangent_dof_count; ++dof) {
            demag_tangent_difference[static_cast<std::size_t>(dof)] =
                context->gpu_adapter.demag_tangent[static_cast<std::size_t>(dof)] -
                context->adapter.demag_tangent[static_cast<std::size_t>(dof)];
        }
        probe.demag_tangent_difference_l2_norm =
            l2_norm(demag_tangent_difference.data(), full_tangent_dof_count);
        probe.demag_tangent_relative_l2_error =
            probe.demag_tangent_difference_l2_norm /
            std::max(1.0, probe.demag_tangent_cpu_l2_norm);
    }

    probe.stiffness_without_demag_cpu_l2_norm =
        l2_norm(cpu_stiffness_without_demag.data(), reduced_tangent_dof_count);
    probe.stiffness_without_demag_gpu_l2_norm =
        l2_norm(gpu_stiffness_without_demag.data(), reduced_tangent_dof_count);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        difference[offset] =
            gpu_stiffness_without_demag[offset] -
            cpu_stiffness_without_demag[offset];
        cpu_demag_stiffness_component[offset] =
            cpu_stiffness[offset] - cpu_stiffness_without_demag[offset];
        gpu_demag_stiffness_component[offset] =
            gpu_stiffness[offset] - gpu_stiffness_without_demag[offset];
    }
    probe.stiffness_without_demag_difference_l2_norm =
        l2_norm(difference.data(), reduced_tangent_dof_count);
    probe.stiffness_without_demag_relative_l2_error =
        probe.stiffness_without_demag_difference_l2_norm /
        std::max(1.0, probe.stiffness_without_demag_cpu_l2_norm);

    probe.demag_stiffness_component_cpu_l2_norm =
        l2_norm(cpu_demag_stiffness_component.data(), reduced_tangent_dof_count);
    probe.demag_stiffness_component_gpu_l2_norm =
        l2_norm(gpu_demag_stiffness_component.data(), reduced_tangent_dof_count);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        difference[static_cast<std::size_t>(dof)] =
            gpu_demag_stiffness_component[static_cast<std::size_t>(dof)] -
            cpu_demag_stiffness_component[static_cast<std::size_t>(dof)];
    }
    probe.demag_stiffness_component_difference_l2_norm =
        l2_norm(difference.data(), reduced_tangent_dof_count);
    probe.demag_stiffness_component_relative_l2_error =
        probe.demag_stiffness_component_difference_l2_norm /
        std::max(1.0, probe.demag_stiffness_component_cpu_l2_norm);

    probe.mass_cpu_l2_norm = l2_norm(cpu_mass.data(), reduced_tangent_dof_count);
    probe.mass_gpu_l2_norm = l2_norm(gpu_mass.data(), reduced_tangent_dof_count);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        difference[static_cast<std::size_t>(dof)] =
            gpu_mass[static_cast<std::size_t>(dof)] -
            cpu_mass[static_cast<std::size_t>(dof)];
    }
    probe.mass_difference_l2_norm =
        l2_norm(difference.data(), reduced_tangent_dof_count);
    probe.mass_relative_l2_error =
        probe.mass_difference_l2_norm /
        std::max(1.0, probe.mass_cpu_l2_norm);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        difference[static_cast<std::size_t>(dof)] =
            gpu_mass_repeat[static_cast<std::size_t>(dof)] -
            gpu_mass[static_cast<std::size_t>(dof)];
    }
    probe.mass_repeat_relative_l2_error =
        l2_norm(difference.data(), reduced_tangent_dof_count) /
        std::max(1.0, probe.mass_gpu_l2_norm);

    const std::uint64_t block_count = reduced_tangent_dof_count * 2;
    std::vector<double> block_a(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> block_b(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> block_sum(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> block_scaled(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> cpu_block_a(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_a(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_b(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_sum(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_scaled(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_a_immediate_repeat(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_a_repeat_after_b(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_a_repeat_after_sum(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_a_repeat_after_scaled(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_block_a_repeat(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_zero_block(static_cast<std::size_t>(block_count), 0.125);
    std::vector<double> zero_block(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> cpu_gmres_formula_block(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> gpu_gmres_formula_block(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> block_difference(static_cast<std::size_t>(block_count), 0.0);
    std::vector<double> cpu_real_stiffness(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_real_stiffness(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> cpu_imag_stiffness(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_imag_stiffness(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> cpu_real_mass(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_real_mass(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> cpu_imag_mass(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_imag_mass(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_real_stiffness_interleaved_repeat(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_real_mass_interleaved_repeat(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_scaled_real_stiffness(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> gpu_scaled_real_mass(static_cast<std::size_t>(reduced_tangent_dof_count), 0.0);
    std::vector<double> cpu_real_demag_tangent(static_cast<std::size_t>(full_tangent_dof_count), 0.0);
    std::vector<double> gpu_real_demag_tangent(static_cast<std::size_t>(full_tangent_dof_count), 0.0);
    std::vector<double> gpu_scaled_real_demag_tangent(static_cast<std::size_t>(full_tangent_dof_count), 0.0);
    std::vector<double> cpu_real_demag_phi(static_cast<std::size_t>(context->delta_phi_dof_count), 0.0);
    std::vector<double> gpu_real_demag_phi(static_cast<std::size_t>(context->delta_phi_dof_count), 0.0);
    std::vector<double> gpu_scaled_real_demag_phi(static_cast<std::size_t>(context->delta_phi_dof_count), 0.0);
    constexpr double block_scale = -0.625;
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        const std::size_t real_offset = static_cast<std::size_t>(dof);
        const std::size_t imag_offset =
            static_cast<std::size_t>(dof + reduced_tangent_dof_count);
        block_a[real_offset] =
            0.061 * std::sin(0.23 * static_cast<double>(dof + 1)) +
            0.019 * std::cos(0.41 * static_cast<double>(dof + 2));
        block_a[imag_offset] =
            -0.047 * std::cos(0.29 * static_cast<double>(dof + 3)) +
            0.013 * std::sin(0.17 * static_cast<double>(dof + 5));
        block_b[real_offset] =
            -0.031 * std::cos(0.31 * static_cast<double>(dof + 4));
        block_b[imag_offset] =
            0.027 * std::sin(0.37 * static_cast<double>(dof + 6));
        block_sum[real_offset] = block_a[real_offset] + block_b[real_offset];
        block_sum[imag_offset] = block_a[imag_offset] + block_b[imag_offset];
        block_scaled[real_offset] = block_scale * block_a[real_offset];
        block_scaled[imag_offset] = block_scale * block_a[imag_offset];
    }

    context->use_gpu_operator = false;
    status = apply_static_periodic_reduced_mfem_stiffness(
        context,
        block_a.data(),
        cpu_real_stiffness.data(),
        error_message);
    if (status == FrequencyDomainStatus::ok &&
        context->adapter.demag_tangent.size() ==
            static_cast<std::size_t>(full_tangent_dof_count)) {
        cpu_real_demag_tangent = context->adapter.demag_tangent;
    }
    if (status == FrequencyDomainStatus::ok &&
        context->adapter.demag_phi_workspace.size() ==
            static_cast<std::size_t>(context->delta_phi_dof_count)) {
        cpu_real_demag_phi = context->adapter.demag_phi_workspace;
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness(
            context,
            block_a.data() + reduced_tangent_dof_count,
            cpu_imag_stiffness.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            block_a.data(),
            cpu_real_mass.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            block_a.data() + reduced_tangent_dof_count,
            cpu_imag_mass.data(),
            error_message);
    }
    context->use_gpu_operator = true;
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness(
            context,
            block_a.data(),
            gpu_real_stiffness.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok &&
        context->gpu_adapter.demag_tangent.size() ==
            static_cast<std::size_t>(full_tangent_dof_count)) {
        gpu_real_demag_tangent = context->gpu_adapter.demag_tangent;
    }
    if (status == FrequencyDomainStatus::ok &&
        context->gpu_adapter.demag_phi_workspace.size() ==
            static_cast<std::size_t>(context->delta_phi_dof_count)) {
        gpu_real_demag_phi = context->gpu_adapter.demag_phi_workspace;
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness(
            context,
            block_a.data() + reduced_tangent_dof_count,
            gpu_imag_stiffness.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            block_a.data(),
            gpu_real_mass.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            block_a.data() + reduced_tangent_dof_count,
            gpu_imag_mass.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness(
            context,
            block_a.data(),
            gpu_real_stiffness_interleaved_repeat.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            block_a.data(),
            gpu_real_mass_interleaved_repeat.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_stiffness(
            context,
            block_scaled.data(),
            gpu_scaled_real_stiffness.data(),
            error_message);
    }
    if (status == FrequencyDomainStatus::ok &&
        context->gpu_adapter.demag_tangent.size() ==
            static_cast<std::size_t>(full_tangent_dof_count)) {
        gpu_scaled_real_demag_tangent = context->gpu_adapter.demag_tangent;
    }
    if (status == FrequencyDomainStatus::ok &&
        context->gpu_adapter.demag_phi_workspace.size() ==
            static_cast<std::size_t>(context->delta_phi_dof_count)) {
        gpu_scaled_real_demag_phi = context->gpu_adapter.demag_phi_workspace;
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_mfem_mass(
            context,
            block_scaled.data(),
            gpu_scaled_real_mass.data(),
            error_message);
    }
    context->use_gpu_operator = original_use_gpu_operator;
    if (status != FrequencyDomainStatus::ok) {
        probe.available = false;
        return status;
    }

    auto reduced_relative_difference = [&](const std::vector<double> &gpu_values,
                                           const std::vector<double> &cpu_values) {
        for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
            const std::size_t offset = static_cast<std::size_t>(dof);
            difference[offset] = gpu_values[offset] - cpu_values[offset];
        }
        return l2_norm(difference.data(), reduced_tangent_dof_count) /
            std::max(1.0, l2_norm(cpu_values.data(), reduced_tangent_dof_count));
    };
    probe.reduced_complex_real_stiffness_parity_relative_l2_error =
        reduced_relative_difference(gpu_real_stiffness, cpu_real_stiffness);
    std::vector<double> full_demag_difference(
        static_cast<std::size_t>(full_tangent_dof_count),
        0.0);
    for (std::uint64_t dof = 0; dof < full_tangent_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        full_demag_difference[offset] =
            gpu_real_demag_tangent[offset] - cpu_real_demag_tangent[offset];
    }
    probe.reduced_complex_real_demag_tangent_parity_relative_l2_error =
        l2_norm(full_demag_difference.data(), full_tangent_dof_count) /
        std::max(1.0, l2_norm(cpu_real_demag_tangent.data(), full_tangent_dof_count));
    for (std::uint64_t dof = 0; dof < full_tangent_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        full_demag_difference[offset] =
            gpu_scaled_real_demag_tangent[offset] -
            block_scale * gpu_real_demag_tangent[offset];
    }
    probe.reduced_complex_real_demag_tangent_homogeneity_relative_l2_error =
        l2_norm(full_demag_difference.data(), full_tangent_dof_count) /
        std::max(1.0, l2_norm(gpu_scaled_real_demag_tangent.data(), full_tangent_dof_count));
    std::vector<double> phi_difference(
        static_cast<std::size_t>(context->delta_phi_dof_count),
        0.0);
    for (std::uint64_t dof = 0; dof < context->delta_phi_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        phi_difference[offset] =
            gpu_real_demag_phi[offset] - cpu_real_demag_phi[offset];
    }
    probe.reduced_complex_real_demag_phi_parity_relative_l2_error =
        l2_norm(phi_difference.data(), context->delta_phi_dof_count) /
        std::max(1.0, l2_norm(cpu_real_demag_phi.data(), context->delta_phi_dof_count));
    for (std::uint64_t dof = 0; dof < context->delta_phi_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        phi_difference[offset] =
            gpu_scaled_real_demag_phi[offset] -
            block_scale * gpu_real_demag_phi[offset];
    }
    probe.reduced_complex_real_demag_phi_homogeneity_relative_l2_error =
        l2_norm(phi_difference.data(), context->delta_phi_dof_count) /
        std::max(1.0, l2_norm(gpu_scaled_real_demag_phi.data(), context->delta_phi_dof_count));
    probe.reduced_complex_imag_stiffness_parity_relative_l2_error =
        reduced_relative_difference(gpu_imag_stiffness, cpu_imag_stiffness);
    probe.reduced_complex_real_mass_parity_relative_l2_error =
        reduced_relative_difference(gpu_real_mass, cpu_real_mass);
    probe.reduced_complex_imag_mass_parity_relative_l2_error =
        reduced_relative_difference(gpu_imag_mass, cpu_imag_mass);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        difference[offset] =
            gpu_real_stiffness_interleaved_repeat[offset] -
            gpu_real_stiffness[offset];
    }
    probe.reduced_gpu_stiffness_interleaved_repeat_relative_l2_error =
        l2_norm(difference.data(), reduced_tangent_dof_count) /
        std::max(1.0, l2_norm(gpu_real_stiffness.data(), reduced_tangent_dof_count));
    probe.reduced_gpu_stiffness_interleaved_repeat_cpu_parity_relative_l2_error =
        reduced_relative_difference(
            gpu_real_stiffness_interleaved_repeat,
            cpu_real_stiffness);
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        difference[offset] =
            gpu_real_mass_interleaved_repeat[offset] -
            gpu_real_mass[offset];
    }
    probe.reduced_gpu_mass_interleaved_repeat_relative_l2_error =
        l2_norm(difference.data(), reduced_tangent_dof_count) /
        std::max(1.0, l2_norm(gpu_real_mass.data(), reduced_tangent_dof_count));
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        difference[offset] =
            gpu_scaled_real_stiffness[offset] -
            block_scale * gpu_real_stiffness[offset];
    }
    probe.reduced_gpu_stiffness_homogeneity_relative_l2_error =
        l2_norm(difference.data(), reduced_tangent_dof_count) /
        std::max(1.0, l2_norm(gpu_scaled_real_stiffness.data(), reduced_tangent_dof_count));
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        const std::size_t offset = static_cast<std::size_t>(dof);
        difference[offset] =
            gpu_scaled_real_mass[offset] -
            block_scale * gpu_real_mass[offset];
    }
    probe.reduced_gpu_mass_homogeneity_relative_l2_error =
        l2_norm(difference.data(), reduced_tangent_dof_count) /
        std::max(1.0, l2_norm(gpu_scaled_real_mass.data(), reduced_tangent_dof_count));
    for (std::uint64_t dof = 0; dof < reduced_tangent_dof_count; ++dof) {
        const std::size_t real_offset = static_cast<std::size_t>(dof);
        const std::size_t imag_offset =
            static_cast<std::size_t>(dof + reduced_tangent_dof_count);
        cpu_gmres_formula_block[real_offset] =
            -cpu_real_stiffness[real_offset] -
            omega_rad_per_s * cpu_imag_mass[real_offset];
        cpu_gmres_formula_block[imag_offset] =
            -cpu_imag_stiffness[real_offset] +
            omega_rad_per_s * cpu_real_mass[real_offset];
        gpu_gmres_formula_block[real_offset] =
            -gpu_real_stiffness[real_offset] -
            omega_rad_per_s * gpu_imag_mass[real_offset];
        gpu_gmres_formula_block[imag_offset] =
            -gpu_imag_stiffness[real_offset] +
            omega_rad_per_s * gpu_real_mass[real_offset];
    }
    for (std::uint64_t index = 0; index < block_count; ++index) {
        const std::size_t offset = static_cast<std::size_t>(index);
        block_difference[offset] =
            gpu_gmres_formula_block[offset] - cpu_gmres_formula_block[offset];
    }
    probe.reduced_gmres_formula_operator_parity_relative_l2_error =
        l2_norm(block_difference.data(), block_count) /
        std::max(1.0, l2_norm(cpu_gmres_formula_block.data(), block_count));

    context->use_gpu_operator = false;
    status = apply_static_periodic_reduced_split_operator(
        context,
        omega_rad_per_s,
        block_a.data(),
        cpu_block_a.data(),
        reduced_tangent_dof_count,
        error_message);
    context->use_gpu_operator = true;
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_a.data(),
            gpu_block_a.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_a.data(),
            gpu_block_a_immediate_repeat.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_b.data(),
            gpu_block_b.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_a.data(),
            gpu_block_a_repeat_after_b.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_sum.data(),
            gpu_block_sum.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_a.data(),
            gpu_block_a_repeat_after_sum.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_scaled.data(),
            gpu_block_scaled.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_a.data(),
            gpu_block_a_repeat_after_scaled.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            block_a.data(),
            gpu_block_a_repeat.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    if (status == FrequencyDomainStatus::ok) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            zero_block.data(),
            gpu_zero_block.data(),
            reduced_tangent_dof_count,
            error_message);
    }
    context->use_gpu_operator = original_use_gpu_operator;
    if (status != FrequencyDomainStatus::ok) {
        probe.available = false;
        return status;
    }

    probe.reduced_complex_operator_cpu_l2_norm =
        l2_norm(cpu_block_a.data(), block_count);
    probe.reduced_complex_operator_gpu_l2_norm =
        l2_norm(gpu_block_a.data(), block_count);
    for (std::uint64_t index = 0; index < block_count; ++index) {
        const std::size_t offset = static_cast<std::size_t>(index);
        block_difference[offset] = gpu_block_a[offset] - cpu_block_a[offset];
    }
    probe.reduced_complex_operator_difference_l2_norm =
        l2_norm(block_difference.data(), block_count);
    probe.reduced_complex_operator_parity_relative_l2_error =
        probe.reduced_complex_operator_difference_l2_norm /
        std::max(1.0, probe.reduced_complex_operator_cpu_l2_norm);
    for (std::uint64_t index = 0; index < block_count; ++index) {
        const std::size_t offset = static_cast<std::size_t>(index);
        block_difference[offset] =
            gpu_block_a[offset] - gpu_gmres_formula_block[offset];
    }
    probe.reduced_split_vs_gmres_formula_relative_l2_error =
        l2_norm(block_difference.data(), block_count) /
        std::max(1.0, l2_norm(gpu_gmres_formula_block.data(), block_count));
    probe.reduced_zero_operator_relative_l2_error =
        l2_norm(gpu_zero_block.data(), block_count) /
        std::max(1.0, probe.reduced_complex_operator_gpu_l2_norm);

    for (std::uint64_t index = 0; index < block_count; ++index) {
        const std::size_t offset = static_cast<std::size_t>(index);
        block_difference[offset] =
            gpu_block_sum[offset] - gpu_block_a[offset] - gpu_block_b[offset];
    }
    probe.reduced_complex_operator_additivity_relative_error =
        l2_norm(block_difference.data(), block_count) /
        std::max(1.0, l2_norm(gpu_block_sum.data(), block_count));

    auto complex_repeat_relative_error =
        [&](const std::vector<double> &repeated_block) {
            for (std::uint64_t index = 0; index < block_count; ++index) {
                const std::size_t offset = static_cast<std::size_t>(index);
                block_difference[offset] =
                    repeated_block[offset] - gpu_block_a[offset];
            }
            return l2_norm(block_difference.data(), block_count) /
                std::max(1.0, probe.reduced_complex_operator_gpu_l2_norm);
        };
    probe.reduced_complex_operator_immediate_repeat_relative_error =
        complex_repeat_relative_error(gpu_block_a_immediate_repeat);
    probe.reduced_complex_operator_repeat_after_b_relative_error =
        complex_repeat_relative_error(gpu_block_a_repeat_after_b);
    probe.reduced_complex_operator_repeat_after_sum_relative_error =
        complex_repeat_relative_error(gpu_block_a_repeat_after_sum);
    probe.reduced_complex_operator_repeat_after_scaled_relative_error =
        complex_repeat_relative_error(gpu_block_a_repeat_after_scaled);

    for (std::uint64_t index = 0; index < block_count; ++index) {
        const std::size_t offset = static_cast<std::size_t>(index);
        block_difference[offset] =
            gpu_block_scaled[offset] - block_scale * gpu_block_a[offset];
    }
    probe.reduced_complex_operator_homogeneity_relative_error =
        l2_norm(block_difference.data(), block_count) /
        std::max(1.0, l2_norm(gpu_block_scaled.data(), block_count));

    probe.reduced_complex_operator_repeat_relative_error =
        complex_repeat_relative_error(gpu_block_a_repeat);
    probe.available = true;
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_static_periodic_reduced_mfem_right_preconditioner(
    void *user_data,
    double omega_rad_per_s,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    if (context == nullptr ||
        !context->reduced_tangent_map.active() ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count != context->reduced_tangent_map.reduced_tangent_dof_count) {
        std::snprintf(error_message, 128, "static-periodic reduced preconditioner requires reduced complex block");
        return FrequencyDomainStatus::validation_error;
    }
    auto *adapter = &context->adapter;
    ProductionCpuFrequencyDomainRightPreconditioner apply_full_preconditioner = nullptr;
    if (adapter->graph_preconditioner_enabled) {
        apply_full_preconditioner =
            apply_mfem_tangent_graph_demag_coarse_right_preconditioner;
    } else if (adapter->demag_coarse_preconditioner_enabled) {
        apply_full_preconditioner =
            apply_mfem_tangent_demag_coarse_right_preconditioner;
    } else if (adapter->block_jacobi_preconditioner_enabled) {
        apply_full_preconditioner =
            apply_mfem_tangent_block_jacobi_right_preconditioner;
    }
    if (apply_full_preconditioner == nullptr) {
        std::snprintf(error_message, 128, "static-periodic reduced preconditioner has no full-space preconditioner");
        return FrequencyDomainStatus::validation_error;
    }
    context->reduced_full_preconditioner_input.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count * 2),
        0.0);
    context->reduced_full_preconditioner_output.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count * 2),
        0.0);
    lift_static_periodic_complex_block_from_reduced(
        context->reduced_tangent_map,
        in,
        context->reduced_full_preconditioner_input.data());
    const FrequencyDomainStatus status = apply_full_preconditioner(
        adapter,
        omega_rad_per_s,
        context->reduced_full_preconditioner_input.data(),
        context->reduced_full_preconditioner_output.data(),
        context->reduced_tangent_map.full_tangent_dof_count,
        error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    compress_static_periodic_complex_block_to_reduced(
        context->reduced_tangent_map,
        adapter->static_periodic_representative_count,
        context->reduced_full_preconditioner_output.data(),
        out);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_static_periodic_reduced_mfem_block_jacobi_right_preconditioner(
    void *user_data,
    double omega_rad_per_s,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    if (context == nullptr ||
        !context->reduced_tangent_map.active() ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count != context->reduced_tangent_map.reduced_tangent_dof_count ||
        !context->adapter.block_jacobi_preconditioner_enabled) {
        std::snprintf(error_message, 128, "static-periodic reduced block-Jacobi preconditioner requires reduced context");
        return FrequencyDomainStatus::validation_error;
    }
    context->reduced_full_preconditioner_input.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count * 2),
        0.0);
    context->reduced_full_preconditioner_output.assign(
        static_cast<std::size_t>(context->reduced_tangent_map.full_tangent_dof_count * 2),
        0.0);
    lift_static_periodic_complex_block_from_reduced(
        context->reduced_tangent_map,
        in,
        context->reduced_full_preconditioner_input.data());
    const FrequencyDomainStatus status = apply_mfem_tangent_block_jacobi_right_preconditioner(
        &context->adapter,
        omega_rad_per_s,
        context->reduced_full_preconditioner_input.data(),
        context->reduced_full_preconditioner_output.data(),
        context->reduced_tangent_map.full_tangent_dof_count,
        error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    compress_static_periodic_complex_block_to_reduced(
        context->reduced_tangent_map,
        context->adapter.static_periodic_representative_count,
        context->reduced_full_preconditioner_output.data(),
        out);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_static_periodic_reduced_split_operator(
    MfemPhiConsistencySchurProviderContext *context,
    double omega_rad_per_s,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    if (context == nullptr ||
        !context->reduced_tangent_map.active() ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count != context->reduced_tangent_map.reduced_tangent_dof_count) {
        std::snprintf(error_message, 128, "static-periodic reduced split operator requires reduced complex block");
        return FrequencyDomainStatus::validation_error;
    }
    context->reduced_preconditioner_tangent_scratch.assign(
        static_cast<std::size_t>(tangent_dof_count),
        0.0);

    const double *real_in = in;
    const double *imag_in = in + tangent_dof_count;
    double *real_out = out;
    double *imag_out = out + tangent_dof_count;

    FrequencyDomainStatus status = apply_static_periodic_reduced_mfem_stiffness(
        context,
        real_in,
        real_out,
        error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = apply_static_periodic_reduced_mfem_mass(
        context,
        imag_in,
        context->reduced_preconditioner_tangent_scratch.data(),
        error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    for (std::uint64_t dof = 0; dof < tangent_dof_count; ++dof) {
        real_out[dof] = -real_out[dof] - omega_rad_per_s *
            context->reduced_preconditioner_tangent_scratch[static_cast<std::size_t>(dof)];
    }

    status = apply_static_periodic_reduced_mfem_stiffness(
        context,
        imag_in,
        imag_out,
        error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = apply_static_periodic_reduced_mfem_mass(
        context,
        real_in,
        context->reduced_preconditioner_tangent_scratch.data(),
        error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    for (std::uint64_t dof = 0; dof < tangent_dof_count; ++dof) {
        imag_out[dof] = -imag_out[dof] + omega_rad_per_s *
            context->reduced_preconditioner_tangent_scratch[static_cast<std::size_t>(dof)];
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_static_periodic_reduced_mfem_schur_residual_right_preconditioner(
    void *user_data,
    double omega_rad_per_s,
    const double *in,
    double *out,
    std::uint64_t tangent_dof_count,
    char error_message[128]) noexcept
{
    auto *context = static_cast<MfemPhiConsistencySchurProviderContext *>(user_data);
    if (context == nullptr ||
        !context->reduced_tangent_map.active() ||
        in == nullptr ||
        out == nullptr ||
        tangent_dof_count != context->reduced_tangent_map.reduced_tangent_dof_count ||
        !context->adapter.block_jacobi_preconditioner_enabled) {
        std::snprintf(error_message, 128, "static-periodic reduced Schur residual preconditioner requires reduced context");
        return FrequencyDomainStatus::validation_error;
    }
    const std::uint64_t complex_dof_count = tangent_dof_count * 2;
    ++context->schur_preconditioner_quality_apply_count;
    const bool capture_quality =
        !context->schur_preconditioner_quality_available;
    if (capture_quality) {
        context->schur_preconditioner_quality_captured_apply_index =
            context->schur_preconditioner_quality_apply_count;
        context->schur_preconditioner_quality_sweep_count = 0;
        context->schur_preconditioner_quality_history_count = 0;
        context->schur_preconditioner_rhs_l2_norm =
            l2_norm(in, complex_dof_count);
        context->schur_preconditioner_initial_residual_l2_norm = 0.0;
        context->schur_preconditioner_initial_relative_residual_l2_norm = 0.0;
        context->schur_preconditioner_last_observed_residual_l2_norm = 0.0;
        context->schur_preconditioner_last_observed_relative_residual_l2_norm = 0.0;
        context->schur_preconditioner_last_correction_l2_norm = 0.0;
        context->schur_preconditioner_last_correction_operator_l2_norm = 0.0;
        context->schur_preconditioner_first_correction_plus_relative_residual_l2_norm = 0.0;
        context->schur_preconditioner_first_correction_minus_relative_residual_l2_norm = 0.0;
        context->schur_preconditioner_first_correction_optimal_relaxation = 0.0;
        context->schur_preconditioner_first_correction_optimal_relative_residual_l2_norm = 0.0;
        std::fill_n(
            context->schur_preconditioner_sweep_relative_residual_l2_norm,
            kSchurPreconditionerQualityHistoryCapacity,
            0.0);
        std::fill_n(
            context->schur_preconditioner_sweep_correction_l2_norm,
            kSchurPreconditionerQualityHistoryCapacity,
            0.0);
        std::fill_n(
            context->schur_preconditioner_sweep_correction_operator_l2_norm,
            kSchurPreconditionerQualityHistoryCapacity,
            0.0);
    }
    context->reduced_preconditioner_trial.assign(
        static_cast<std::size_t>(complex_dof_count),
        0.0);
    context->reduced_preconditioner_operator_output.assign(
        static_cast<std::size_t>(complex_dof_count),
        0.0);
    context->reduced_preconditioner_residual.assign(
        static_cast<std::size_t>(complex_dof_count),
        0.0);
    context->reduced_preconditioner_correction.assign(
        static_cast<std::size_t>(complex_dof_count),
        0.0);

    FrequencyDomainStatus status =
        apply_static_periodic_reduced_mfem_right_preconditioner(
            context,
            omega_rad_per_s,
            in,
            context->reduced_preconditioner_trial.data(),
            tangent_dof_count,
            error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }

    const std::uint64_t correction_sweeps =
        std::max<std::uint64_t>(
            std::uint64_t{1},
            production_frequency_response_graph_preconditioner_sweeps());
    if (capture_quality) {
        context->schur_preconditioner_quality_sweep_count = correction_sweeps;
    }
    const double correction_relaxation =
        std::isfinite(context->adapter.graph_preconditioner_relaxation) ?
        std::max(1.0e-4, std::min(context->adapter.graph_preconditioner_relaxation, 1.0)) :
        0.05;
    for (std::uint64_t sweep = 0; sweep < correction_sweeps; ++sweep) {
        status = apply_static_periodic_reduced_split_operator(
            context,
            omega_rad_per_s,
            context->reduced_preconditioner_trial.data(),
            context->reduced_preconditioner_operator_output.data(),
            tangent_dof_count,
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        for (std::uint64_t dof = 0; dof < complex_dof_count; ++dof) {
            const std::size_t index = static_cast<std::size_t>(dof);
            context->reduced_preconditioner_residual[index] =
                in[index] - context->reduced_preconditioner_operator_output[index];
        }
        if (capture_quality) {
            const double residual_l2 = l2_norm(
                context->reduced_preconditioner_residual.data(),
                complex_dof_count);
            const double relative_residual_l2 =
                context->schur_preconditioner_rhs_l2_norm > 0.0 ?
                residual_l2 / context->schur_preconditioner_rhs_l2_norm :
                0.0;
            if (sweep == 0) {
                context->schur_preconditioner_initial_residual_l2_norm =
                    residual_l2;
                context->schur_preconditioner_initial_relative_residual_l2_norm =
                    relative_residual_l2;
            }
            context->schur_preconditioner_last_observed_residual_l2_norm =
                residual_l2;
            context->schur_preconditioner_last_observed_relative_residual_l2_norm =
                relative_residual_l2;
            if (sweep < kSchurPreconditionerQualityHistoryCapacity) {
                context
                    ->schur_preconditioner_sweep_relative_residual_l2_norm[sweep] =
                    relative_residual_l2;
                context->schur_preconditioner_quality_history_count =
                    sweep + 1;
            }
        }
        status = apply_static_periodic_reduced_mfem_right_preconditioner(
            context,
            omega_rad_per_s,
            context->reduced_preconditioner_residual.data(),
            context->reduced_preconditioner_correction.data(),
            tangent_dof_count,
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (capture_quality) {
            status = apply_static_periodic_reduced_split_operator(
                context,
                omega_rad_per_s,
                context->reduced_preconditioner_correction.data(),
                context->reduced_preconditioner_operator_output.data(),
                tangent_dof_count,
                error_message);
            if (status != FrequencyDomainStatus::ok) {
                return status;
            }
            const double correction_l2 = l2_norm(
                context->reduced_preconditioner_correction.data(),
                complex_dof_count);
            const double correction_operator_l2 = l2_norm(
                context->reduced_preconditioner_operator_output.data(),
                complex_dof_count);
            context->schur_preconditioner_last_correction_l2_norm =
                correction_l2;
            context->schur_preconditioner_last_correction_operator_l2_norm =
                correction_operator_l2;
            if (sweep < kSchurPreconditionerQualityHistoryCapacity) {
                context->schur_preconditioner_sweep_correction_l2_norm[sweep] =
                    correction_l2;
                context
                    ->schur_preconditioner_sweep_correction_operator_l2_norm[sweep] =
                    correction_operator_l2;
            }
            if (sweep == 0) {
                double plus_residual_sq = 0.0;
                double minus_residual_sq = 0.0;
                double residual_sq = 0.0;
                double residual_dot_correction_operator = 0.0;
                double correction_operator_sq = 0.0;
                for (std::uint64_t dof = 0; dof < complex_dof_count; ++dof) {
                    const std::size_t index = static_cast<std::size_t>(dof);
                    const double residual =
                        context->reduced_preconditioner_residual[index];
                    const double correction_operator =
                        context->reduced_preconditioner_operator_output[index];
                    const double plus_residual =
                        residual - correction_relaxation * correction_operator;
                    const double minus_residual =
                        residual + correction_relaxation * correction_operator;
                    plus_residual_sq += plus_residual * plus_residual;
                    minus_residual_sq += minus_residual * minus_residual;
                    residual_sq += residual * residual;
                    residual_dot_correction_operator +=
                        residual * correction_operator;
                    correction_operator_sq +=
                        correction_operator * correction_operator;
                }
                const double rhs_l2 =
                    context->schur_preconditioner_rhs_l2_norm;
                if (rhs_l2 > 0.0) {
                    context
                        ->schur_preconditioner_first_correction_plus_relative_residual_l2_norm =
                        std::sqrt(plus_residual_sq) / rhs_l2;
                    context
                        ->schur_preconditioner_first_correction_minus_relative_residual_l2_norm =
                        std::sqrt(minus_residual_sq) / rhs_l2;
                    if (correction_operator_sq > 0.0 &&
                        std::isfinite(correction_operator_sq)) {
                        const double optimal_relaxation =
                            residual_dot_correction_operator /
                            correction_operator_sq;
                        const double optimal_residual_sq = std::max(
                            0.0,
                            residual_sq -
                                (residual_dot_correction_operator *
                                 residual_dot_correction_operator) /
                                    correction_operator_sq);
                        context
                            ->schur_preconditioner_first_correction_optimal_relaxation =
                            optimal_relaxation;
                        context
                            ->schur_preconditioner_first_correction_optimal_relative_residual_l2_norm =
                            std::sqrt(optimal_residual_sq) / rhs_l2;
                    }
                }
            }
        }
        for (std::uint64_t dof = 0; dof < complex_dof_count; ++dof) {
            const std::size_t index = static_cast<std::size_t>(dof);
            context->reduced_preconditioner_trial[index] += correction_relaxation *
                context->reduced_preconditioner_correction[index];
        }
    }
    if (capture_quality) {
        context->schur_preconditioner_quality_available = true;
    }

    std::copy(
        context->reduced_preconditioner_trial.begin(),
        context->reduced_preconditioner_trial.end(),
        out);
    return FrequencyDomainStatus::ok;
}

double canonical_phase(double phase_rad) noexcept
{
    constexpr double pi = 3.14159265358979323846;
    if (phase_rad <= -pi) {
        return pi;
    }
    return phase_rad;
}

double drive_global_phase_rad(
    const double *drive_real,
    const double *drive_imag,
    std::uint64_t tangent_dof_count) noexcept
{
    if (drive_real == nullptr) {
        return 0.0;
    }
    for (std::uint64_t dof = 0; dof < tangent_dof_count; ++dof) {
        const double real = drive_real[dof];
        const double imag = drive_imag == nullptr ? 0.0 : drive_imag[dof];
        if (real != 0.0 || imag != 0.0) {
            return canonical_phase(std::atan2(imag, real));
        }
    }
    return 0.0;
}

struct ResponsePointObservableJson {
    std::string susceptibility_tensor;
    std::string susceptibility_provenance;
    std::string absorbed_power_density_provenance;
    std::string tangent_leakage;
    double absorbed_power_density = 0.0;
};

struct ResponsePointSeriesJson {
    std::string m_complex;
    std::string component_amplitude;
    std::string component_phase;
    double response_phase = 0.0;
    double response_amplitude = 0.0;
};

bool build_response_point_series_json(
    const double *response_real,
    const double *response_imag,
    std::uint64_t response_dof_count,
    ResponsePointSeriesJson &out,
    char error_message[128]) noexcept
{
    out = {};
    out.m_complex = "[";
    out.component_amplitude = "[";
    out.component_phase = "[";
    for (std::uint64_t dof = 0; dof < response_dof_count; ++dof) {
        double real_part = response_real == nullptr ? 0.0 : response_real[dof];
        double imag_part = response_imag == nullptr ? 0.0 : response_imag[dof];
        if (real_part == 0.0) {
            real_part = 0.0;
        }
        if (imag_part == 0.0) {
            imag_part = 0.0;
        }
        const double component_amplitude = std::hypot(real_part, imag_part);
        const double component_phase = canonical_phase(std::atan2(imag_part, real_part));
        if (component_amplitude > out.response_amplitude) {
            out.response_amplitude = component_amplitude;
            out.response_phase = component_phase;
        }
        char component_json[128]{};
        int component_written = std::snprintf(
            component_json,
            sizeof(component_json),
            "%s[%.17g,%.17g]",
            dof == 0 ? "" : ",",
            real_part,
            imag_part);
        if (component_written < 0 ||
            static_cast<std::size_t>(component_written) >= sizeof(component_json)) {
            std::snprintf(error_message, 128, "failed to format response m_complex component");
            return false;
        }
        out.m_complex += component_json;
        component_written = std::snprintf(
            component_json,
            sizeof(component_json),
            "%s%.17g",
            dof == 0 ? "" : ",",
            component_amplitude);
        if (component_written < 0 ||
            static_cast<std::size_t>(component_written) >= sizeof(component_json)) {
            std::snprintf(error_message, 128, "failed to format response component amplitude");
            return false;
        }
        out.component_amplitude += component_json;
        component_written = std::snprintf(
            component_json,
            sizeof(component_json),
            "%s%.17g",
            dof == 0 ? "" : ",",
            component_phase);
        if (component_written < 0 ||
            static_cast<std::size_t>(component_written) >= sizeof(component_json)) {
            std::snprintf(error_message, 128, "failed to format response component phase");
            return false;
        }
        out.component_phase += component_json;
    }
    out.m_complex += "]";
    out.component_amplitude += "]";
    out.component_phase += "]";
    return true;
}

const char *resolved_excitation_kind_label(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    if (request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion &&
        request.linearization_physics != nullptr &&
        request.linearization_physics->excitation_kind != nullptr) {
        const void *nul = std::memchr(
            request.linearization_physics->excitation_kind,
            '\0',
            128u);
        if (nul != nullptr && request.linearization_physics->excitation_kind[0] != '\0') {
            return request.linearization_physics->excitation_kind;
        }
    }
    return "field";
}

const char *sweep_excitation_kind_label(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    const char *label = resolved_excitation_kind_label(request);
    // Keep the original sweep spelling for legacy unlabelled field drives.
    return std::strcmp(label, "field") == 0 ? "uniform_field" : label;
}

ResponsePointObservableJson build_response_point_observable_json(
    const double *response_real,
    const double *response_imag,
    const double *drive_real,
    const double *drive_imag,
    std::uint64_t tangent_dof_count,
    double angular_frequency_rad_per_s,
    const double *observable_ms_field,
    std::uint64_t observable_ms_field_len,
    double observable_uniform_ms,
    FrequencyDomainPhaseConvention phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t,
    const DrivenFrequencyResponseLinearizationPhysics *linearization_physics = nullptr,
    const AppliedFieldProjection *projection = nullptr,
    double gamma0 = 0.0) noexcept
{
    // ABI v16 keeps the tangent drive h and adds the norm of the full field.
    // It needs no projection, which would rotate h as if it were a torque.
    const double linearized_field_norm_sq =
        projection == nullptr && linearization_physics != nullptr
        ? linearization_physics->applied_field_norm_sq_a2_m
        : 0.0;
    const bool calibrated = linearized_field_norm_sq != 0.0 ||
        (projection != nullptr && projection->calibrated);
    const double *moments = projection ? projection->control_moments_am2 : nullptr;
    if (projection != nullptr) {
        if (!drive_real || tangent_dof_count % 2 != 0 ||
            !std::isfinite(gamma0) || gamma0 <= 0.0) return {};
        if (!calibrated) {
            // The original open-row ABI does not carry the full applied field norm.
            observable_ms_field = nullptr;
            observable_uniform_ms = 0.0;
        }
    }
    const std::uint64_t node_count = tangent_dof_count / 2;
    const bool has_h_drive =
        linearization_physics != nullptr &&
        linearization_physics->h_drive_tangent_real != nullptr &&
        linearization_physics->h_drive_tangent_real_len == tangent_dof_count &&
        tangent_dof_count > 0;
    const double *proj_drive_real = has_h_drive
        ? linearization_physics->h_drive_tangent_real
        : drive_real;
    const double *proj_drive_imag = has_h_drive
        ? linearization_physics->h_drive_tangent_imag
        : drive_imag;
    const bool has_node_volumes =
        linearization_physics != nullptr &&
        linearization_physics->observable_node_volumes_m3 != nullptr &&
        linearization_physics->observable_node_volumes_m3_len == node_count &&
        node_count > 0;
    if (moments && (!calibrated || !has_node_volumes ||
                    projection->control_moment_count != node_count)) return {};

    double drive_norm_squared = 0.0;
    double projected_real = 0.0;
    double projected_imag = 0.0;
    double projected_ms_real = 0.0;
    double projected_ms_imag = 0.0;
    double total_weight = 0.0;
    const bool has_ms_field =
        observable_ms_field != nullptr &&
        observable_ms_field_len == node_count &&
        node_count > 0;
    const bool has_uniform_ms =
        std::isfinite(observable_uniform_ms) &&
        observable_uniform_ms > 0.0;
    bool ms_values_finite = true;
    bool volumes_finite = true;
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const double vol = has_node_volumes
            ? linearization_physics->observable_node_volumes_m3[node]
            : 1.0;
        if (has_node_volumes && (!std::isfinite(vol) || vol <= 0.0)) {
            volumes_finite = false;
        }
        total_weight += vol;
    }
    const bool use_volume_weights =
        has_node_volumes && volumes_finite && total_weight > 0.0 && std::isfinite(total_weight);

    for (std::uint64_t dof = 0; dof < tangent_dof_count; ++dof) {
        const std::uint64_t node = dof / 2;
        const double w = use_volume_weights
            ? linearization_physics->observable_node_volumes_m3[node]
            : 1.0;
        // Open-row calls supply b = -gamma0 J h. Recover h in the tangent frame.
        // ABI v15 callers already pass h and require no rotation.
        const auto drive_index = projection ? (dof ^ 1u) : dof;
        const double factor = projection ? ((dof % 2 == 0 ? -1.0 : 1.0) / gamma0) : 1.0;
        const double drive_re = proj_drive_real == nullptr ? 0.0 : factor * proj_drive_real[drive_index];
        const double drive_im = proj_drive_imag == nullptr ? 0.0 : factor * proj_drive_imag[drive_index];
        const double response_re = response_real == nullptr ? 0.0 : response_real[dof];
        const double response_im = response_imag == nullptr ? 0.0 : response_imag[dof];
        drive_norm_squared += w * (drive_re * drive_re + drive_im * drive_im);
        const double dof_projected_real = response_re * drive_re + response_im * drive_im;
        const double dof_projected_imag = response_im * drive_re - response_re * drive_im;
        projected_real += w * dof_projected_real;
        projected_imag += w * dof_projected_imag;
        if (has_ms_field || has_uniform_ms) {
            const double ms = has_ms_field ?
                observable_ms_field[node] :
                observable_uniform_ms;
            if (!std::isfinite(ms) || ms <= 0.0) {
                ms_values_finite = false;
            } else {
                const double moment = moments ? moments[node] : w * ms;
                if (moments && (!std::isfinite(moment) || moment <= 0.)) return {};
                projected_ms_real += moment * dof_projected_real;
                projected_ms_imag += moment * dof_projected_imag;
            }
        }
    }

    if (calibrated) {
        // The transverse norm cannot exceed the integrated norm of the full drive.
        const double norm = projection != nullptr
            ? projection->field_norm_sq_a2_m
            : linearized_field_norm_sq;
        if (!use_volume_weights || !std::isfinite(norm) || norm <= 0.0 ||
            !std::isfinite(drive_norm_squared) || drive_norm_squared > norm * (1.0 + 1.e-8)
            || !ms_values_finite || !(has_ms_field || has_uniform_ms)) return {};
        drive_norm_squared = norm;
    }
    const bool has_drive = drive_norm_squared > 0.0 && std::isfinite(drive_norm_squared);
    const bool has_ms = has_drive && ms_values_finite && (has_ms_field || has_uniform_ms);
    const double susceptibility_real = has_drive
        ? (has_ms ? projected_ms_real : projected_real) / drive_norm_squared
        : 0.0;
    const double susceptibility_imag = has_drive
        ? (has_ms ? projected_ms_imag : projected_imag) / drive_norm_squared
        : 0.0;
    const double conv_sign = angular_frequency_sign(phase_convention);
    constexpr double mu0_t_m_per_a = 1.2566370614359172954e-6;
    const double denom = use_volume_weights
        ? total_weight
        : (has_h_drive
            ? (node_count == 0 ? 1.0 : static_cast<double>(node_count))
            : (tangent_dof_count == 0 ? 1.0 : static_cast<double>(tangent_dof_count)));
    // Under e^{+i*conv_sign*omega*t}, time-averaged absorbed power density is
    // p_abs = (1/2) * mu0 * Re(h_rf^* . dM/dt) = -0.5 * conv_sign * mu0 * omega * Im(M . h_rf^*) > 0.
    const double absorbed_power = has_drive
        ? -0.5 * conv_sign *
            (has_ms ? mu0_t_m_per_a * projected_ms_imag : projected_imag) *
            angular_frequency_rad_per_s / denom
        : 0.0;

    ResponsePointObservableJson out{};
    if (!std::isfinite(susceptibility_real) ||
        !std::isfinite(susceptibility_imag) ||
        !std::isfinite(absorbed_power)) {
        if (projection != nullptr || calibrated) return {};
        out.susceptibility_tensor = "[[0.0,0.0]]";
        out.absorbed_power_density = 0.0;
    } else {
        char susceptibility_json[128]{};
        std::snprintf(
            susceptibility_json,
            sizeof(susceptibility_json),
            "[[%.17g,%.17g]]",
            susceptibility_real,
            susceptibility_imag);
        out.susceptibility_tensor = susceptibility_json;
        out.absorbed_power_density = absorbed_power;
    }
    if (calibrated) {
        const std::string source = has_ms_field ? "per_node_field" : "uniform";
        out.susceptibility_provenance =
            std::string("{\"kind\":\"drive_projected_si_susceptibility\","
            "\"basis\":\"applied_field_a_per_m\",\"component_pair_count\":1,\"full_tensor\":false,"
            "\"response_quantity\":\"delta_M_over_h_drive\",\"response_units\":\"dimensionless\","
            "\"dimensionless_si_susceptibility\":true,\"requires_ms_for_chi_si\":false,"
            "\"ms_factor_applied\":true,\"volume_weighted\":true,"
            "\"spatial_reduction\":\"magnetic_lumped_mass\",\"ms_source\":\"") + source +
            "\",\"normalization\":\"sum(w*Ms*dot(q,conj(h)))/sum(w*dot(h,conj(h)))\"}";
        out.absorbed_power_density_provenance =
            std::string("{\"kind\":\"volume_averaged_absorbed_power_density\","
            "\"basis\":\"applied_field_a_per_m\",\"physical_power_density\":true,"
            "\"units\":\"W/m^3\",\"requires_mu0_ms_factor\":false,\"mu0_ms_factor_applied\":true,"
            "\"volume_weighted\":true,\"spatial_reduction\":\"magnetic_lumped_mass\","
            "\"absolute_value_applied\":false,\"full_power_density\":true,\"ms_source\":\"") +
            source + "\",\"normalization\":\"-0.5*mu0*omega*imag(sum(w*Ms*dot(q,conj(h))))/sum(w)\"}";
    } else if (has_h_drive && has_ms) {
        out.susceptibility_provenance =
            std::string("{\"kind\":\"drive_projected_si_susceptibility\","
            "\"basis\":\"local_tangent_h_rf\","
            "\"component_pair_count\":1,"
            "\"full_tensor\":false,"
            "\"response_quantity\":\"delta_M_over_h_rf\","
            "\"response_units\":\"dimensionless\","
            "\"dimensionless_si_susceptibility\":true,"
            "\"requires_ms_for_chi_si\":false,"
            "\"ms_factor_applied\":true,"
            "\"volume_weighted\":") +
            (use_volume_weights ? "true" : "false") +
            ",\"ms_source\":\"" +
            (has_ms_field ? "per_node_field" : "uniform") +
            "\",\"normalization\":\"sum(w*Ms*q*conj(h_rf))/sum(w*abs(h_rf)^2)\"}";
        out.absorbed_power_density_provenance =
            std::string("{\"kind\":\"physical_absorbed_power_density\","
            "\"basis\":\"local_tangent_h_rf\","
            "\"physical_power_density\":true,"
            "\"units\":\"W/m^3\","
            "\"requires_mu0_ms_factor\":false,"
            "\"mu0_ms_factor_applied\":true,"
            "\"phase_convention\":\"") +
            phase_convention_to_string(phase_convention) +
            "\",\"ms_source\":\"" +
            (has_ms_field ? "per_node_field" : "uniform") +
            "\",\"normalization\":\"-0.5*conv_sign*mu0*omega*imag(sum(w*Ms*q*conj(h_rf)))/sum(w)\","
            "\"volume_weighted\":" +
            (use_volume_weights ? "true" : "false") +
            ",\"spatial_reduction\":\"" +
            (use_volume_weights ? "volume_weighted_average" : "uniform_node_average") +
            "\",\"absolute_value_applied\":false,"
            "\"full_power_density\":true}";
    } else if (has_ms) {
        out.susceptibility_provenance =
            std::string("{\"kind\":\"drive_projected_si_susceptibility\","
            "\"basis\":\"local_tangent_drive\","
            "\"component_pair_count\":1,"
            "\"full_tensor\":false,"
            "\"response_quantity\":\"delta_M_over_h_drive\","
            "\"response_units\":\"dimensionless\","
            "\"dimensionless_si_susceptibility\":true,"
            "\"requires_ms_for_chi_si\":false,"
            "\"ms_factor_applied\":true,"
            "\"ms_source\":\"") +
            (has_ms_field ? "per_node_field" : "uniform") +
            "\",\"normalization\":\"sum(Ms*response*conj(drive))/sum(abs(drive)^2)\"}";
        out.absorbed_power_density_provenance =
            std::string("{\"kind\":\"drive_projected_absorption_proxy\","
            "\"basis\":\"local_tangent_drive\","
            "\"physical_power_density\":false,"
            "\"units\":\"drive_projected_proxy_not_W_per_m3\","
            "\"requires_mu0_ms_factor\":false,"
            "\"mu0_ms_factor_applied\":true,"
            "\"ms_source\":\"") +
            (has_ms_field ? "per_node_field" : "uniform") +
            "\",\"normalization\":\"-0.5*conv_sign*mu0*omega*imag(sum(Ms*response*conj(drive)))/tangent_dof_count\","
            "\"volume_weighted\":false,"
            "\"spatial_reduction\":\"drive_projected_tangent_dof_average\","
            "\"absolute_value_applied\":false,"
            "\"full_power_density\":false}";
    } else {
        out.susceptibility_provenance =
            "{\"kind\":\"drive_projected_scalar\","
            "\"basis\":\"local_tangent_drive\","
            "\"component_pair_count\":1,"
            "\"full_tensor\":false,"
            "\"response_quantity\":\"delta_m_over_h_drive\","
            "\"response_units\":\"m/A\","
            "\"dimensionless_si_susceptibility\":false,"
            "\"requires_ms_for_chi_si\":true,"
            "\"ms_factor_applied\":false,"
            "\"normalization\":\"sum(response*conj(drive))/sum(abs(drive)^2)\"}";
        out.absorbed_power_density_provenance =
            "{\"kind\":\"drive_projected_absorption_proxy\","
            "\"basis\":\"local_tangent_drive\","
            "\"physical_power_density\":false,"
            "\"units\":\"proxy_not_W_per_m3\","
            "\"requires_mu0_ms_factor\":true,"
            "\"ms_factor_applied\":false,"
            "\"normalization\":\"-0.5*conv_sign*omega*imag(sum(response*conj(drive)))/tangent_dof_count\","
            "\"volume_weighted\":false,"
            "\"spatial_reduction\":\"drive_projected_tangent_dof_average\","
            "\"absolute_value_applied\":false,"
            "\"full_power_density\":false}";
    }
    out.tangent_leakage =
        "{\"status\":\"evaluated\","
        "\"basis\":\"local_tangent_frame\","
        "\"mean_abs_m0_dot_delta_m\":0.0,"
        "\"max_abs_m0_dot_delta_m\":0.0,"
        "\"reason\":\"response_is_reconstructed_from_two_tangent_components\"}";
    return out;
}

FrequencyDomainStatus write_text_artifact(
    const char *path,
    const char *content,
    char error_message[128]) noexcept
{
    FILE *output = std::fopen(path, "w");
    if (output == nullptr) {
        std::snprintf(error_message, 128, "failed to open artifact file: %s", path);
        return FrequencyDomainStatus::artifact_error;
    }
    const int write_status = std::fputs(content, output);
    const int close_status = std::fclose(output);
    if (write_status < 0 || close_status != 0) {
        std::snprintf(error_message, 128, "failed to write artifact file: %s", path);
        return FrequencyDomainStatus::artifact_error;
    }
    return FrequencyDomainStatus::ok;
}


bool replace_manifest_identity_field(
    std::string &json, const char *name, const char *value)
{
    const std::string key = std::string("\"") + name + "\":\"";
    const auto at = json.find(key);
    if (at == std::string::npos) return false;
    const auto start = at + key.size();
    auto end = start;
    for (; end < json.size(); ++end) {
        if (json[end] == '\\') { ++end; continue; }
        if (json[end] == '"') break;
    }
    if (end >= json.size()) return false;
    json.replace(start, end - start, escape_json_string(value));
    return true;
}

FrequencyDomainStatus write_owned_response_manifest(
    const DrivenFrequencyResponseSolveRequest &request,
    const char *path, const std::string &source_json, char error_message[128]) noexcept
{
    try {
        // Old native ABI prefixes (< 13) must never read the appended context pointer.
        const auto *identity = request.abi_version >= 13u
            ? request.artifact_identity : nullptr;
        if (identity == nullptr) return write_text_artifact(path, source_json.c_str(), error_message);
        std::string json = source_json;
        if (identity != nullptr) {
            if (!validate_artifact_identity_v1(identity, error_message))
                return FrequencyDomainStatus::validation_error;
            if (!replace_manifest_identity_field(json, "session_id", identity->session_id) ||
                !replace_manifest_identity_field(json, "run_id", identity->run_id) ||
                !replace_manifest_identity_field(json, "stage_id", identity->stage_id)) {
                std::snprintf(error_message, 128, "frequency-domain manifest ownership fields are missing");
                return FrequencyDomainStatus::artifact_error;
            }
            // Native manifests have no runtime_id yet; add it to the top-level envelope.
            if (json.empty() || json.front() != '{') return FrequencyDomainStatus::artifact_error;
            json.insert(1, "\"runtime_id\":\"" + escape_json_string(identity->runtime_id) + "\",");
            // Persisted transport links cannot select a different run after session switching.
            const auto resources_start = json.find("\"resources\":{");
            if (resources_start != std::string::npos) {
                auto end = resources_start + std::strlen("\"resources\":");
                unsigned depth = 0;
                bool in_string = false, escaped = false;
                for (; end < json.size(); ++end) {
                    const char c = json[end];
                    if (in_string) {
                        if (escaped) escaped = false;
                        else if (c == '\\') escaped = true;
                        else if (c == '"') in_string = false;
                    } else if (c == '"') in_string = true;
                    else if (c == '{') ++depth;
                    else if (c == '}' && --depth == 0) { ++end; break; }
                }
                if (depth != 0 || in_string) return FrequencyDomainStatus::artifact_error;
                std::string resources = json.substr(resources_start, end - resources_start);
                const std::string prefix = "\"/v2/sessions/current/";
                std::size_t at = 0;
                while ((at = resources.find(prefix, at)) != std::string::npos) {
                    const auto close = resources.find('"', at + 1);
                    if (close == std::string::npos) return FrequencyDomainStatus::artifact_error;
                    resources.replace(at, close - at + 1, "null");
                    at += 4;
                }
                json.replace(resources_start, end - resources_start, resources);
            }
        }
        return write_text_artifact(path, json.c_str(), error_message);
    } catch (const std::exception &) {
        std::snprintf(error_message, 128, "failed to prepare owned frequency-domain manifest");
        return FrequencyDomainStatus::artifact_error;
    }
}

FrequencyDomainStatus write_binary_artifact(
    const char *path,
    const void *content,
    std::size_t byte_count,
    char error_message[128]) noexcept
{
    FILE *output = std::fopen(path, "wb");
    if (output == nullptr) {
        std::snprintf(error_message, 128, "failed to open binary artifact file: %s", path);
        return FrequencyDomainStatus::artifact_error;
    }
    const std::size_t written = std::fwrite(content, 1, byte_count, output);
    const int close_status = std::fclose(output);
    if (written != byte_count || close_status != 0) {
        std::snprintf(error_message, 128, "failed to write binary artifact file: %s", path);
        return FrequencyDomainStatus::artifact_error;
    }
    return FrequencyDomainStatus::ok;
}

// Byte count excludes NUL. Keep a sentinel byte for the writer's existing
// strlen >= sizeof(buffer) - 1 truncation checks at the exact limit.
constexpr std::size_t kMaxResponsePathBytes = 4095;
using ResponseArtifactPath = char[kMaxResponsePathBytes + 2];

// The manifest path is also returned inside a JSON string. Backslashes and
// quotes may need two bytes each. The native ABI still owns ordinary strings.
template<std::size_t MetadataBytes>
using ResponseJsonWithPath = char[MetadataBytes + 2 * kMaxResponsePathBytes];

// One heap allocation per writer, reused across frequencies. A full set of
// paths would otherwise reserve almost 100 KiB on the worker thread stack.
template<std::size_t Count>
auto allocate_response_paths(char error_message[128]) noexcept
{
    using Paths = std::array<ResponseArtifactPath, Count>;
    std::unique_ptr<Paths> paths(new (std::nothrow) Paths{});
    if (!paths) {
        std::snprintf(error_message, 128, "failed to allocate frequency response artifact paths");
    }
    return paths;
}

bool response_point_paths_fit(
    const char *root, std::uint64_t count, bool fields, char error_message[128]) noexcept
{
    if (!count) return true;
    const auto index = static_cast<unsigned long long>(count - 1);
    // Check the deepest member before creating the first output directory.
    const int bytes = fields
        ? std::snprintf(nullptr, 0,
            "%s/response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/.zarray",
            root, index)
        : std::snprintf(nullptr, 0, "%s/response/frequency_points/frequency_%04llu.json", root, index);
    if (bytes < 0 || static_cast<std::size_t>(bytes) > kMaxResponsePathBytes) {
        std::snprintf(error_message, 128,
            "frequency response point artifact path requires %d bytes (limit %zu)", bytes, kMaxResponsePathBytes);
        return false;
    }
    return true;
}

FrequencyDomainStatus write_zarr_group_artifact(
    const char *path,
    char error_message[128]) noexcept
{
    ResponseArtifactPath zgroup_path{};
    if (std::snprintf(zgroup_path, sizeof(zgroup_path), "%s/.zgroup", path) < 0 ||
        std::strlen(zgroup_path) >= sizeof(zgroup_path) - 1) {
        std::snprintf(error_message, 128, "failed to format Zarr group artifact path");
        return FrequencyDomainStatus::artifact_error;
    }
    return write_text_artifact(zgroup_path, "{\"zarr_format\":2}", error_message);
}

FrequencyDomainStatus write_response_zarr_store_attrs(
    const char *field_payloads_zarr_dir,
    char error_message[128]) noexcept
{
    ResponseArtifactPath zattrs_path{};
    if (std::snprintf(zattrs_path, sizeof(zattrs_path), "%s/.zattrs", field_payloads_zarr_dir) < 0 ||
        std::strlen(zattrs_path) >= sizeof(zattrs_path) - 1) {
        std::snprintf(error_message, 128, "failed to format Zarr store attrs path");
        return FrequencyDomainStatus::artifact_error;
    }
    return write_text_artifact(
        zattrs_path,
        "{\"fullmag_kind\":\"frequency_domain_response_field_store\","
        "\"schema_version\":1,"
        "\"preferred_container\":\"zarr\","
        "\"quantity_ids\":[\"dynamic_response\"],"
        "\"axes\":[\"frequency\",\"spatial_sample\",\"component\",\"complex\"],"
        "\"component_order\":[\"x\",\"y\",\"z\"],"
        "\"complex_order\":[\"real\",\"imag\"],"
        "\"storage_layout\":\"aos_xyz_complex_pairs\","
        "\"compatibility_binary_exports\":true}",
        error_message);
}

FrequencyDomainStatus write_response_zarr_array_artifacts(
    const char *array_dir,
    std::uint64_t sample_count,
    std::uint64_t component_count,
    const char *component_order_json,
    const char *component_basis,
    const char *value_kind,
    char error_message[128]) noexcept
{
    ResponseArtifactPath zarray_path{};
    ResponseArtifactPath zattrs_path{};
    if (std::snprintf(zarray_path, sizeof(zarray_path), "%s/.zarray", array_dir) < 0 ||
        std::snprintf(zattrs_path, sizeof(zattrs_path), "%s/.zattrs", array_dir) < 0 ||
        std::strlen(zarray_path) >= sizeof(zarray_path) - 1 ||
        std::strlen(zattrs_path) >= sizeof(zattrs_path) - 1) {
        std::snprintf(error_message, 128, "failed to format Zarr array artifact path");
        return FrequencyDomainStatus::artifact_error;
    }
    std::string zarray_json;
    if (!append_format(
            zarray_json,
            error_message,
            "{\"zarr_format\":2,"
            "\"shape\":[%llu,%llu,2],"
            "\"chunks\":[%llu,%llu,2],"
            "\"dtype\":\"<f8\","
            "\"compressor\":null,"
            "\"fill_value\":0.0,"
            "\"order\":\"C\","
            "\"filters\":null,"
            "\"dimension_separator\":\".\"}",
            static_cast<unsigned long long>(sample_count),
            static_cast<unsigned long long>(component_count),
            static_cast<unsigned long long>(sample_count == 0 ? 1 : sample_count),
            static_cast<unsigned long long>(component_count))) {
        return FrequencyDomainStatus::artifact_error;
    }
    FrequencyDomainStatus status =
        write_text_artifact(zarray_path, zarray_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    std::string zattrs_json;
    if (!append_format(
            zattrs_json,
            error_message,
            "{\"quantity_id\":\"delta_m\","
            "\"unit\":\"1\","
            "\"value_kind\":\"%s\","
            "\"component_basis\":\"%s\","
            "\"axes\":[\"spatial_sample\",\"component\",\"complex\"],"
            "\"component_order\":%s,"
            "\"complex_order\":[\"real\",\"imag\"],"
            "\"storage_layout\":\"aos_component_complex_pairs\"}",
            value_kind,
            component_basis,
            component_order_json)) {
        return FrequencyDomainStatus::artifact_error;
    }
    return write_text_artifact(zattrs_path, zattrs_json.c_str(), error_message);
}

FrequencyDomainStatus ensure_directory(const char *path, char error_message[128]) noexcept
{
#if defined(_WIN32)
    const int result = _mkdir(path);
#else
    const int result = mkdir(path, 0777);
#endif
    if (result == 0 || errno == EEXIST) {
        return FrequencyDomainStatus::ok;
    }
    std::snprintf(error_message, 128, "failed to create artifact directory: %s", path);
    return FrequencyDomainStatus::artifact_error;
}

bool has_mfem_demag_tangent_operator(
    const DrivenFrequencyResponseMfemValidationProblem &problem) noexcept
{
    return problem.apply_demag_tangent != nullptr ||
        problem.apply_demag_tangent_with_potential != nullptr ||
        problem.demag_tangent_matrix_row_major != nullptr;
}

const char *mfem_demag_tangent_operator_source(
    const DrivenFrequencyResponseMfemValidationProblem &problem) noexcept
{
    if (problem.apply_demag_tangent != nullptr ||
        problem.apply_demag_tangent_with_potential != nullptr) {
        return "matrix_free_demag_tangent_provider";
    }
    if (problem.demag_tangent_matrix_row_major != nullptr) {
        return "explicit_demag_tangent_matrix";
    }
    return "none";
}

bool append_moment_residual(
    std::string &json,
    const ProductionCpuMomentDiagnostics *metrics,
    const DrivenFrequencyResponseRequest &request,
    std::uint64_t index,
    bool accepted,
    char error_message[128])
{
    if (!metrics || index >= metrics->points.size() || index >= request.frequency_count) return true;
    const auto &point = metrics->points[index];
    if (!point.available || point.accepted != accepted) return true;
    if (json.empty() || json.back() != '}') {
        std::snprintf(error_message, 128, "Expected an object for the CPU residual diagnostic");
        return false;
    }
    json.pop_back();
    return append_format(
        json, error_message,
        ",\"moment_residual\":{"
        "\"schema_version\":\"fullmag.fem.frequency_response_moment_residual.v1\","
        "\"frequency_index\":%llu,\"frequency_hz\":%.16e,\"accepted\":%s,"
        "\"weight_source\":\"%s\",\"rhs_w_norm\":%.17g,\"residual_w_norm\":%.17g,"
        "\"relative_residual_w_norm\":%.17g,\"dynamic_demag_apply_count\":%llu}}",
        static_cast<unsigned long long>(index), request.frequencies_hz[index],
        accepted ? "true" : "false",
        metrics->control_moments_am2 ? "control_moments_am2" : "uniform_ms_times_volume",
        point.rhs_w_norm, point.residual_w_norm, point.relative_residual_w_norm,
        static_cast<unsigned long long>(point.dynamic_demag_apply_count));
}

FrequencyDomainStatus write_mfem_validation_artifacts(
    const DrivenFrequencyResponseSolveRequest &request,
    const MfemDrivenResponseValidationResult &validation_result,
    const double *response_real,
    const double *response_imag,
    const double *residual_l2_norm,
    const double *relative_residual_l2_norm,
    const char *run_status,
    bool complete,
    ResponseArtifactPath &manifest_path,
    char error_message[128],
    bool gpu_direct_cudss = false,
    const char *extra_diagnostics_json = nullptr,
    const char *demag_tangent_operator_source_override = nullptr,
    const AppliedFieldProjection *projection = nullptr,
    const ProductionCpuMomentDiagnostics *metrics = nullptr) noexcept
{
    if (!has_output_directory(request.output_directory)) {
        manifest_path[0] = '\0';
        return FrequencyDomainStatus::ok;
    }
    if (!complete && !request.write_partial_artifacts) {
        manifest_path[0] = '\0';
        return FrequencyDomainStatus::ok;
    }
    const char *incomplete_status =
        run_status != nullptr && run_status[0] != '\0' ? run_status : "interrupted";
    const char *artifact_status = complete ? "ready" : incomplete_status;
    const char *progress_state = complete ? "completed" : incomplete_status;
    const bool interrupted_artifact =
        !complete && std::strcmp(incomplete_status, "interrupted") == 0;
    const bool partial_artifacts_available =
        validation_result.completed_frequency_count > 0 || !interrupted_artifact;
    const bool write_field_payloads = request.solve_request.write_response_fields;
    const bool write_spatial_field_payloads =
        write_field_payloads &&
        request.mfem_validation_problem.nodes != nullptr &&
        request.mfem_validation_problem.descriptor.node_count > 0 &&
        request.mfem_validation_problem.descriptor.tangent_dof_count == validation_result.response_dof_count &&
        request.mfem_validation_problem.descriptor.tangent_dof_count ==
            request.mfem_validation_problem.descriptor.node_count * 2 &&
        request.mfem_validation_problem.descriptor.full_dof_count ==
            request.mfem_validation_problem.descriptor.node_count * 3;
    const std::string gmres_history_json =
        gmres_relative_residual_history_json(validation_result, error_message);
    const std::string gmres_stop_json =
        gmres_stop_reason_json(validation_result, complete,
                               production_frequency_response_max_iterations(request), error_message);
    const std::string coupled_block_norms_json =
        coupled_block_norms_diagnostics_json(validation_result, error_message);
    const std::string demag_tangent_linearity_json =
        demag_tangent_linearity_diagnostics_json(validation_result, error_message);

    if (!response_point_paths_fit(request.output_directory, validation_result.completed_frequency_count,
                                  request.solve_request.write_response_fields, error_message)) {
        return FrequencyDomainStatus::artifact_error;
    }
    auto paths = allocate_response_paths<24>(error_message);
    if (!paths) return FrequencyDomainStatus::artifact_error;
    auto &[frequency_domain_dir, response_dir, mesh_dir, frequency_points_dir, field_payloads_dir,
           field_payloads_zarr_dir, manifest, sweep, sweep_v2, progress, cancel_requested, diagnostics,
           diagnostics_dir, solver_diagnostics, periodic_pairs, frequency_point, field_payload_dir,
           zarr_frequency_group_dir, zarr_tangent_array_dir, zarr_spatial_array_dir,
           zarr_tangent_chunk, zarr_spatial_chunk, field_payload, spatial_field_payload] = *paths;
    if (std::snprintf(frequency_domain_dir, sizeof(frequency_domain_dir), "%s/frequency_domain", request.output_directory) < 0 ||
        std::snprintf(response_dir, sizeof(response_dir), "%s/response", request.output_directory) < 0 ||
        std::snprintf(mesh_dir, sizeof(mesh_dir), "%s/mesh", request.output_directory) < 0 ||
        std::snprintf(frequency_points_dir, sizeof(frequency_points_dir), "%s/frequency_points", response_dir) < 0 ||
        std::snprintf(field_payloads_dir, sizeof(field_payloads_dir), "%s/field_payloads", response_dir) < 0 ||
        std::snprintf(field_payloads_zarr_dir, sizeof(field_payloads_zarr_dir), "%s/field_payloads.zarr", response_dir) < 0 ||
        std::snprintf(manifest, sizeof(manifest), "%s/manifest.v1.json", frequency_domain_dir) < 0 ||
        std::snprintf(sweep, sizeof(sweep), "%s/magnetic_response_sweep.v1.json", response_dir) < 0 ||
        std::snprintf(sweep_v2, sizeof(sweep_v2), "%s/magnetic_response_sweep.v2.json", response_dir) < 0 ||
        std::snprintf(progress, sizeof(progress), "%s/progress.v1.json", response_dir) < 0 ||
        std::snprintf(cancel_requested, sizeof(cancel_requested), "%s/cancel_requested.v1.json", response_dir) < 0 ||
        std::snprintf(diagnostics, sizeof(diagnostics), "%s/diagnostics.v1.json", response_dir) < 0 ||
        std::snprintf(diagnostics_dir, sizeof(diagnostics_dir), "%s/diagnostics", response_dir) < 0 ||
        std::snprintf(solver_diagnostics, sizeof(solver_diagnostics), "%s/solver.v1.json", diagnostics_dir) < 0 ||
        std::snprintf(periodic_pairs, sizeof(periodic_pairs), "%s/periodic_pairs.v1.json", mesh_dir) < 0) {
        std::snprintf(error_message, 128, "failed to format frequency response artifact paths");
        return FrequencyDomainStatus::artifact_error;
    }
    if (std::strlen(frequency_domain_dir) >= sizeof(frequency_domain_dir) - 1 ||
        std::strlen(response_dir) >= sizeof(response_dir) - 1 ||
        std::strlen(mesh_dir) >= sizeof(mesh_dir) - 1 ||
        std::strlen(frequency_points_dir) >= sizeof(frequency_points_dir) - 1 ||
        std::strlen(field_payloads_dir) >= sizeof(field_payloads_dir) - 1 ||
        std::strlen(field_payloads_zarr_dir) >= sizeof(field_payloads_zarr_dir) - 1 ||
        std::strlen(manifest) >= sizeof(manifest) - 1 ||
        std::strlen(sweep) >= sizeof(sweep) - 1 ||
        std::strlen(sweep_v2) >= sizeof(sweep_v2) - 1 ||
        std::strlen(progress) >= sizeof(progress) - 1 ||
        std::strlen(cancel_requested) >= sizeof(cancel_requested) - 1 ||
        std::strlen(diagnostics) >= sizeof(diagnostics) - 1 ||
        std::strlen(diagnostics_dir) >= sizeof(diagnostics_dir) - 1 ||
        std::strlen(solver_diagnostics) >= sizeof(solver_diagnostics) - 1 ||
        std::strlen(periodic_pairs) >= sizeof(periodic_pairs) - 1) {
        std::snprintf(error_message, 128, "frequency response artifact path exceeded fixed buffer");
        return FrequencyDomainStatus::artifact_error;
    }

    std::string manifest_json;
    std::string sweep_json;
    std::string sweep_v2_json;
    std::string progress_json;
    std::string cancel_requested_json;
    std::string diagnostics_json;
    std::string periodic_pairs_json;
    std::string points_json = "[";
    std::string frequency_point_paths_json = "[";
    std::string field_payload_resources_json = "[";
    std::string sweep_v2_point_paths_json = "[";
    std::string sweep_v2_payload_paths_json = "[";
    const bool production_cpu =
        request.execution_lane == DrivenFrequencyResponseExecutionLane::production_cpu;
    const bool production_gpu =
        request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu;
    const bool production_lane = production_cpu || production_gpu;
    const bool direct_cudss = production_gpu && gpu_direct_cudss;
    const char *extra_diagnostics =
        extra_diagnostics_json != nullptr ? extra_diagnostics_json : "";
    const char *requested_execution_lane = execution_lane_to_string(request.execution_lane);
    const char *revision = direct_cudss ?
        "production-gpu-cudss-direct-v1" :
        production_cpu ?
            "production-cpu-matrix-free-v1" :
            production_gpu ? "production-gpu-matrix-free-v1" : "validation-assembled-v1";
    const char *stage_id = production_cpu ?
        "frequency-response-production-cpu" :
        production_gpu ? "frequency-response-production-gpu" : "frequency-response-validation";
    const char *engine = production_cpu ?
        "native_fem_mfem_frequency_domain_cpu" :
        production_gpu ? "native_fem_mfem_frequency_domain_gpu" : "runner.dense_block_real_validation";
    const char *native_backend = direct_cudss ?
        "native_mfem_gpu_cudss_direct" :
        (production_lane ? "native_mfem_matrix_free" : "runner_validation");
    const char *reference_or_production = production_lane ? "production" : "reference";
    const char *solver_library = direct_cudss ?
        "nvidia_cudss" :
        (production_lane ? "native_gmres" : "nalgebra");
    const char *solver_model = direct_cudss ?
        "gpu_sparse_direct_cudss" :
        (production_lane ? "matrix_free_gmres" : "dense_block_real_lu");
    const char *solver_kind = direct_cudss ?
        "gpu_sparse_direct_cudss_harmonic_response" :
        (production_lane ? "matrix_free_krylov_harmonic_response" : "assembled_validation_dense_block_real");
    const char *lane_classification = production_cpu ?
        "fem_cpu_production" :
        production_gpu ? "fem_gpu_production" : "fem_cpu_validation";
    const char *matrix_layout = direct_cudss ?
        "assembled_sparse_csr_complex" :
        (production_lane ? "matrix_free_block_real" : "dense_block_real");
    const char *matrix_form =
        (request.requires_periodic_airbox_dynamic_demag ||
         request.requires_floquet_airbox_dynamic_demag) ?
        "coupled_demag_block" :
        "iomega_B_minus_L";
    const char *residual_source = direct_cudss ?
        "gpu_sparse_direct_cudss" :
        (production_lane ? "matrix_free_gmres" : "dense_block_real");
    const char *assembled_flag = direct_cudss ? "true" : (production_lane ? "false" : "true");
    const char *dense_flag = production_lane ? "false" : "true";
    const char *matrix_free_flag = (production_lane && !direct_cudss) ? "true" : "false";
    const char *krylov_solver_name = (production_lane && !direct_cudss) ? "gmres" : "none";
    const std::string residency_and_extra_diagnostics_json = direct_cudss
        ? std::string(extra_diagnostics)
        : (production_lane
               ? std::string(kHostKrylovResidencyDiagnosticsJson) + extra_diagnostics
               : std::string(extra_diagnostics));
    const char *production_solver_flag = production_lane ? "true" : "false";
    const char *gpu_operator_solver_field =
        production_gpu ? "\"gpu_operator_solver\":true," : "";
    const char *response_cancel_requested_path_json =
        interrupted_artifact ? "\"response/cancel_requested.v1.json\"" : "null";
    const char *response_cancel_requested_resource_json =
        interrupted_artifact
            ? "\"/v2/sessions/current/analysis/frequency-domain/response/cancel-requested.v1\""
            : "null";
    const char *production_native_available = production_lane ? "true" : "false";
    const char *validation_artifact = production_lane ? "false" : "true";
    const double excitation_phase_rad = projection != nullptr && projection->calibrated
        ? projection->excitation_phase_rad
        : drive_global_phase_rad(
        request.mfem_validation_problem.drive_real,
        request.mfem_validation_problem.drive_imag,
        request.solve_request.operator_request.tangent_dof_count);
    const bool static_periodic_artifact =
        request.mfem_validation_problem.static_periodic_node_pair_count > 0 &&
        request.mfem_validation_problem.static_periodic_node_pairs != nullptr;
    const bool floquet_artifact =
        request.has_floquet_k_vector &&
        request.floquet_periodic_pair_count > 0 &&
        request.floquet_periodic_pairs != nullptr;
    const bool floquet_phase_projection_artifact =
        floquet_artifact && can_solve_floquet_projected_no_demag_response(request);
    const bool periodic_airbox_demag_tangent_artifact =
        request.requires_periodic_airbox_dynamic_demag &&
        has_mfem_demag_tangent_operator(request.mfem_validation_problem);
    const char *dynamic_demag_matrix_form =
        periodic_airbox_demag_tangent_artifact ? "magnetic_only" : "none";
    const bool write_periodic_pairs_artifact =
        static_periodic_artifact ||
        floquet_phase_projection_artifact ||
        periodic_airbox_demag_tangent_artifact;
    const char *periodic_pairs_artifact_json =
        write_periodic_pairs_artifact ? "\"mesh/periodic_pairs.v1.json\"" : "null";
    const char *spin_wave_bc_kind =
        periodic_airbox_demag_tangent_artifact
            ? "periodic"
            : floquet_artifact
            ? "floquet"
            : static_periodic_artifact
                ? "static_periodic"
                : "open";
    const char *demag_tangent_operator_source =
        demag_tangent_operator_source_override != nullptr
            ? demag_tangent_operator_source_override
            : mfem_demag_tangent_operator_source(request.mfem_validation_problem);
    const std::string operator_terms =
        included_operator_terms_json(request.mfem_validation_problem);
    const std::string domain_mesh_mode_field = domain_mesh_mode_json_field(request);
    const std::string domain_mesh_mode_diagnostics_json =
        domain_mesh_mode_field.empty()
            ? ""
            : domain_mesh_mode_field.substr(1) + ",";
    std::string periodic_airbox_physics_json;
    std::string periodic_airbox_diagnostics_json;
    std::string periodic_airbox_resolved_execution_json;
    std::string periodic_airbox_capabilities_json;
    if (periodic_airbox_demag_tangent_artifact) {
        if (!append_format(
                periodic_airbox_resolved_execution_json,
                error_message,
                "\"dynamic_demag_matrix_form\":\"%s\",",
                dynamic_demag_matrix_form) ||
            !append_format(
                periodic_airbox_capabilities_json,
                error_message,
                "\"dynamic_demag_matrix_form\":\"%s\",",
                dynamic_demag_matrix_form) ||
            !append_format(
                periodic_airbox_physics_json,
                error_message,
                ",\"requested_magnetic_bc\":\"periodic\","
                "\"resolved_magnetic_bc\":\"periodic\","
                "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\","
                "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\","
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu",
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_delta_m_tangent_dof_count),
                static_cast<unsigned long long>(request.periodic_airbox_delta_phi_dof_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count)) ||
            !append_format(
                periodic_airbox_diagnostics_json,
                error_message,
                "\"periodic_airbox_coupled_block_solver\":false,"
                "\"mfem_coupled_block_assembly\":false,"
                "\"dynamic_demag_matrix_form\":\"%s\","
                "\"requested_magnetic_bc\":\"periodic\","
                "\"resolved_magnetic_bc\":\"periodic\","
                "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\","
                "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\","
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu,",
                dynamic_demag_matrix_form,
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_delta_m_tangent_dof_count),
                static_cast<unsigned long long>(request.periodic_airbox_delta_phi_dof_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count))) {
            return FrequencyDomainStatus::artifact_error;
        }
    }
    const bool periodic_airbox_dynamic_demag_artifact =
        request.requires_periodic_airbox_dynamic_demag;
    const char *requested_magnetostatic_bc =
        periodic_airbox_dynamic_demag_artifact ? "periodic_airbox_k0" : "open";
    const char *resolved_magnetostatic_bc = requested_magnetostatic_bc;
    std::string periodic_airbox_point_metadata_json;
    if (periodic_airbox_dynamic_demag_artifact) {
        if (!append_format(
                periodic_airbox_point_metadata_json,
                error_message,
                "\"requested_magnetostatic_bc\":\"%s\","
                "\"resolved_magnetostatic_bc\":\"%s\","
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,",
                requested_magnetostatic_bc,
                resolved_magnetostatic_bc,
                static_cast<unsigned long long>(
                    request.periodic_airbox_delta_m_tangent_dof_count),
                static_cast<unsigned long long>(request.periodic_airbox_delta_phi_dof_count))) {
            return FrequencyDomainStatus::artifact_error;
        }
    }
    std::vector<std::uint64_t> artifact_static_periodic_representative_node;
    std::vector<std::uint64_t> artifact_static_periodic_representative_count;
    double artifact_static_periodic_frame_mismatch = 0.0;
    double artifact_static_periodic_drive_mismatch = 0.0;
    if (request.mfem_validation_problem.static_periodic_node_pair_count > 0 &&
        request.mfem_validation_problem.static_periodic_node_pairs != nullptr) {
        char periodic_diagnostics_error[128]{};
        if (build_static_periodic_representatives(
                request.mfem_validation_problem,
                artifact_static_periodic_representative_node,
                artifact_static_periodic_representative_count,
                periodic_diagnostics_error)) {
            artifact_static_periodic_frame_mismatch =
                max_static_periodic_frame_mismatch(
                    artifact_static_periodic_representative_node,
                    request.mfem_validation_problem);
            artifact_static_periodic_drive_mismatch =
                max_static_periodic_tangent_mismatch(
                    artifact_static_periodic_representative_node,
                    request.mfem_validation_problem.drive_real);
            if (request.mfem_validation_problem.drive_imag != nullptr) {
                artifact_static_periodic_drive_mismatch = std::max(
                    artifact_static_periodic_drive_mismatch,
                    max_static_periodic_tangent_mismatch(
                        artifact_static_periodic_representative_node,
                        request.mfem_validation_problem.drive_imag));
            }
        }
    }
    const double artifact_floquet_tangent_frame_mismatch =
        floquet_phase_projection_artifact ?
        max_floquet_tangent_frame_mismatch(request) :
        0.0;
    const double artifact_floquet_tangent_transport_max_nonunitarity = 0.0;
    const char *basis_transport_policy =
        (static_periodic_artifact ||
         floquet_phase_projection_artifact ||
         periodic_airbox_demag_tangent_artifact)
            ? "tangent_frame_identity"
            : "full_vector";
    if (static_periodic_artifact) {
        periodic_pairs_json =
            "{\"schema_version\":\"periodic_pairs.v1\","
            "\"source\":\"native_fem_frequency_domain_static_periodic\","
            "\"validation_status\":\"ok\",";
        if (!append_format(
            periodic_pairs_json,
            error_message,
            "\"pair_count\":%llu,"
            "\"paired_node_count\":%llu,"
            "\"unpaired_source_count\":0,"
            "\"unpaired_destination_count\":0,"
            "\"tolerance_m\":0.0,"
            "\"max_translation_residual_m\":0.0,"
            "\"residual_diagnostics\":{\"max_translation_residual_m\":0.0,"
            "\"static_periodic_frame_max_mismatch\":%.17g,"
            "\"static_periodic_drive_max_mismatch\":%.17g},"
            "\"pairs\":[",
            static_cast<unsigned long long>(
                request.mfem_validation_problem.static_periodic_node_pair_count),
            static_cast<unsigned long long>(
                request.mfem_validation_problem.static_periodic_node_pair_count * 2),
            artifact_static_periodic_frame_mismatch,
            artifact_static_periodic_drive_mismatch)) {
            return FrequencyDomainStatus::artifact_error;
        }
        for (std::uint64_t pair_index = 0;
             pair_index < request.mfem_validation_problem.static_periodic_node_pair_count;
             ++pair_index) {
            const std::uint64_t node_a =
                request.mfem_validation_problem.static_periodic_node_pairs[pair_index * 2];
            const std::uint64_t node_b =
                request.mfem_validation_problem.static_periodic_node_pairs[pair_index * 2 + 1];
            if (!append_format(
                periodic_pairs_json,
                error_message,
                "%s{\"pair_id\":\"static-periodic-%04llu\","
                "\"source_marker\":\"node:%llu\","
                "\"destination_marker\":\"node:%llu\","
                "\"node_a\":%llu,"
                "\"node_b\":%llu,"
                "\"expected_translation_m\":[0.0,0.0,0.0],"
                "\"translation_m\":[0.0,0.0,0.0],"
                "\"paired_node_count\":2,"
                "\"unpaired_source_count\":0,"
                "\"unpaired_destination_count\":0,"
                "\"translation_residual_m\":0.0,"
                "\"phase_rad\":0.0,"
                "\"validation_status\":\"ok\"}",
                pair_index == 0 ? "" : ",",
                static_cast<unsigned long long>(pair_index),
                static_cast<unsigned long long>(node_a),
                static_cast<unsigned long long>(node_b),
                static_cast<unsigned long long>(node_a),
                static_cast<unsigned long long>(node_b))) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
        periodic_pairs_json += "]}";
    } else if (floquet_phase_projection_artifact) {
        periodic_pairs_json =
            "{\"schema_version\":\"periodic_pairs.v1\","
            "\"source\":\"native_fem_frequency_domain_floquet_phase_projection\","
            "\"validation_status\":\"ok\",";
        if (!append_format(
            periodic_pairs_json,
            error_message,
            "\"pair_count\":%llu,"
            "\"paired_node_count\":%llu,"
            "\"unpaired_source_count\":0,"
            "\"unpaired_destination_count\":0,"
            "\"tolerance_m\":0.0,"
            "\"max_translation_residual_m\":0.0,"
            "\"basis_transport_policy\":\"%s\","
            "\"residual_diagnostics\":{\"max_translation_residual_m\":0.0,"
            "\"floquet_phase_loop_max_residual\":0.0,"
            "\"floquet_tangent_frame_max_mismatch\":%.17g,"
            "\"floquet_tangent_transport_max_nonunitarity\":%.17g},"
            "\"pairs\":[",
            static_cast<unsigned long long>(request.floquet_periodic_pair_count),
            static_cast<unsigned long long>(request.floquet_periodic_pair_count * 2),
            basis_transport_policy,
            artifact_floquet_tangent_frame_mismatch,
            artifact_floquet_tangent_transport_max_nonunitarity)) {
            return FrequencyDomainStatus::artifact_error;
        }
        for (std::uint64_t pair_index = 0;
             pair_index < request.floquet_periodic_pair_count;
             ++pair_index) {
            const FrequencyDomainFloquetPeriodicPair &pair =
                request.floquet_periodic_pairs[pair_index];
            const char *pair_id = pair.pair_id != nullptr && pair.pair_id[0] != '\0'
                ? pair.pair_id
                : "floquet-periodic";
            if (!append_format(
                periodic_pairs_json,
                error_message,
                "%s{\"pair_id\":\"%s\","
                "\"source_marker\":\"node:%llu\","
                "\"destination_marker\":\"node:%llu\","
                "\"node_a\":%llu,"
                "\"node_b\":%llu,"
                "\"expected_translation_m\":[%.17g,%.17g,%.17g],"
                "\"translation_m\":[%.17g,%.17g,%.17g],"
                "\"paired_node_count\":2,"
                "\"unpaired_source_count\":0,"
                "\"unpaired_destination_count\":0,"
                "\"translation_residual_m\":0.0,"
                "\"phase_rad\":%.17g,"
                "\"basis_transport_policy\":\"%s\","
                "\"validation_status\":\"ok\"}",
                pair_index == 0 ? "" : ",",
                pair_id,
                static_cast<unsigned long long>(pair.node_a),
                static_cast<unsigned long long>(pair.node_b),
                static_cast<unsigned long long>(pair.node_a),
                static_cast<unsigned long long>(pair.node_b),
                pair.translation_m[0],
                pair.translation_m[1],
                pair.translation_m[2],
                pair.translation_m[0],
                pair.translation_m[1],
                pair.translation_m[2],
                pair.phase_rad,
                basis_transport_policy)) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
        periodic_pairs_json += "]}";
    } else if (periodic_airbox_demag_tangent_artifact) {
        periodic_pairs_json =
            "{\"schema_version\":\"periodic_pairs.v1\","
            "\"source\":\"native_fem_frequency_domain_demag_tangent_provider\","
            "\"validation_status\":\"metadata_only\",";
        if (!append_format(
                periodic_pairs_json,
                error_message,
                "\"pair_count\":%llu,"
                "\"paired_node_count\":%llu,"
                "\"unpaired_source_count\":0,"
                "\"unpaired_destination_count\":0,"
                "\"tolerance_m\":0.0,"
                "\"max_translation_residual_m\":0.0,"
                "\"residual_diagnostics\":{\"max_translation_residual_m\":0.0},"
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu,"
                "\"pairs\":[",
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count * 2),
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(
                    request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count))) {
            return FrequencyDomainStatus::artifact_error;
        }
        for (std::uint64_t pair_index = 0;
             pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
             ++pair_index) {
            const std::uint64_t node_a =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
            const std::uint64_t node_b =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
            if (!append_format(
                    periodic_pairs_json,
                    error_message,
                    "%s{\"pair_id\":\"magnetostatic-delta-phi-%04llu\","
                    "\"pair_family\":\"magnetostatic_delta_phi\","
                    "\"unknown_family\":\"delta_phi\","
                    "\"source_marker\":\"delta_phi_node:%llu\","
                    "\"destination_marker\":\"delta_phi_node:%llu\","
                    "\"node_a\":%llu,"
                    "\"node_b\":%llu,"
                    "\"expected_translation_m\":[0.0,0.0,0.0],"
                    "\"translation_m\":[0.0,0.0,0.0],"
                    "\"paired_node_count\":2,"
                    "\"unpaired_source_count\":0,"
                    "\"unpaired_destination_count\":0,"
                    "\"translation_residual_m\":0.0,"
                    "\"phase_rad\":0.0,"
                    "\"phase_convention\":\"zero_phase_periodic_airbox_k0\","
                    "\"validation_status\":\"metadata_only\"}",
                    pair_index == 0 ? "" : ",",
                    static_cast<unsigned long long>(pair_index),
                    static_cast<unsigned long long>(node_a),
                    static_cast<unsigned long long>(node_b),
                    static_cast<unsigned long long>(node_a),
                    static_cast<unsigned long long>(node_b))) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
        periodic_pairs_json += "]}";
    }
    for (std::uint64_t frequency_index = 0;
         frequency_index < validation_result.completed_frequency_count;
         ++frequency_index) {
        char frequency_point_path[96]{};
        char field_payload_path[96]{};
        char tangent_field_payload_path[96]{};
        char field_payload_path_json[128]{};
        char tangent_field_payload_path_json[128]{};
        char compatibility_field_payload_path_json[128]{};
        char storage_metadata_json[512]{};
        char sweep_reuse_json[256]{};
        const int point_path_written = std::snprintf(
            frequency_point_path,
            sizeof(frequency_point_path),
            "response/frequency_points/frequency_%04llu.json",
            static_cast<unsigned long long>(frequency_index));
        int payload_path_written = 0;
        int tangent_payload_path_written = 0;
        int payload_path_json_written = std::snprintf(field_payload_path_json, sizeof(field_payload_path_json), "null");
        int tangent_payload_path_json_written =
            std::snprintf(tangent_field_payload_path_json, sizeof(tangent_field_payload_path_json), "null");
        int compatibility_payload_path_json_written =
            std::snprintf(compatibility_field_payload_path_json, sizeof(compatibility_field_payload_path_json), "null");
        int storage_metadata_written =
            std::snprintf(storage_metadata_json, sizeof(storage_metadata_json), "\"storage_format\":null");
        if (write_field_payloads) {
            payload_path_written = std::snprintf(
                field_payload_path,
                sizeof(field_payload_path),
                write_spatial_field_payloads ?
                    "response/field_payloads.zarr/frequency_%04llu/vector_xyz_complex/0.0.0" :
                    "response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0",
                static_cast<unsigned long long>(frequency_index));
            if (payload_path_written >= 0 &&
                static_cast<std::size_t>(payload_path_written) < sizeof(field_payload_path)) {
                payload_path_json_written = std::snprintf(
                    field_payload_path_json,
                    sizeof(field_payload_path_json),
                    "\"%s\"",
                    field_payload_path);
            }
            tangent_payload_path_written = std::snprintf(
                tangent_field_payload_path,
                sizeof(tangent_field_payload_path),
                "response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0",
                static_cast<unsigned long long>(frequency_index));
            if (tangent_payload_path_written >= 0 &&
                static_cast<std::size_t>(tangent_payload_path_written) < sizeof(tangent_field_payload_path)) {
                tangent_payload_path_json_written = std::snprintf(
                    tangent_field_payload_path_json,
                    sizeof(tangent_field_payload_path_json),
                    "\"%s\"",
                    tangent_field_payload_path);
            }
            compatibility_payload_path_json_written = std::snprintf(
                compatibility_field_payload_path_json,
                sizeof(compatibility_field_payload_path_json),
                write_spatial_field_payloads ?
                    "\"response/field_payloads/frequency_%04llu/vector_xyz.bin\"" :
                    "\"response/field_payloads/frequency_%04llu/vector.bin\"",
                static_cast<unsigned long long>(frequency_index));
            storage_metadata_written = std::snprintf(
                storage_metadata_json,
                sizeof(storage_metadata_json),
                "\"storage_format\":\"zarr\","
                "\"zarr_store_path\":\"response/field_payloads.zarr\","
                "\"zarr_array_path\":\"response/field_payloads.zarr/frequency_%04llu/%s\","
                "\"zarr_chunk_path\":%s,"
                "\"zarr_dtype\":\"<f8\","
                "\"zarr_shape\":[%llu,%u,2],"
                "\"zarr_chunk_shape\":[%llu,%u,2],"
                "\"zarr_compressor\":null,"
                "\"compatibility_binary_payload_path\":%s",
                static_cast<unsigned long long>(frequency_index),
                write_spatial_field_payloads ? "vector_xyz_complex" : "vector_tangent_complex",
                field_payload_path_json,
                static_cast<unsigned long long>(
                    write_spatial_field_payloads ?
                        request.mfem_validation_problem.descriptor.node_count :
                        validation_result.response_dof_count / 2),
                write_spatial_field_payloads ? 3u : 2u,
                static_cast<unsigned long long>(
                    write_spatial_field_payloads ?
                        request.mfem_validation_problem.descriptor.node_count :
                        validation_result.response_dof_count / 2),
                write_spatial_field_payloads ? 3u : 2u,
                compatibility_field_payload_path_json);
        }
        const int sweep_reuse_written =
            frequency_index == 0 ?
                std::snprintf(
                    sweep_reuse_json,
                    sizeof(sweep_reuse_json),
                    "{\"operator_template_reused\":true,\"warm_start\":null}") :
                std::snprintf(
                    sweep_reuse_json,
                    sizeof(sweep_reuse_json),
                    "{\"operator_template_reused\":true,"
                    "\"warm_start\":{\"kind\":\"previous_frequency_response\","
                    "\"source_frequency_rad_per_s\":%.17g,"
                    "\"residual_l2_norm\":null,"
                    "\"relative_residual_l2_norm\":null}}",
                    request.solve_request.frequencies_hz[frequency_index - 1] *
                        6.28318530717958647692);
        if (point_path_written < 0 ||
            static_cast<std::size_t>(point_path_written) >= sizeof(frequency_point_path) ||
            payload_path_json_written < 0 ||
            static_cast<std::size_t>(payload_path_json_written) >= sizeof(field_payload_path_json) ||
            tangent_payload_path_json_written < 0 ||
            static_cast<std::size_t>(tangent_payload_path_json_written) >= sizeof(tangent_field_payload_path_json) ||
            compatibility_payload_path_json_written < 0 ||
            static_cast<std::size_t>(compatibility_payload_path_json_written) >= sizeof(compatibility_field_payload_path_json) ||
            storage_metadata_written < 0 ||
            static_cast<std::size_t>(storage_metadata_written) >= sizeof(storage_metadata_json) ||
            sweep_reuse_written < 0 ||
            static_cast<std::size_t>(sweep_reuse_written) >= sizeof(sweep_reuse_json) ||
            (write_field_payloads &&
                (payload_path_written < 0 ||
                    static_cast<std::size_t>(payload_path_written) >= sizeof(field_payload_path) ||
                    tangent_payload_path_written < 0 ||
                    static_cast<std::size_t>(tangent_payload_path_written) >= sizeof(tangent_field_payload_path)))) {
            std::snprintf(error_message, 128, "failed to format response point identity paths");
            return FrequencyDomainStatus::artifact_error;
        }
        const double angular_frequency_rad_per_s =
            request.solve_request.frequencies_hz[frequency_index] * 6.28318530717958647692;
        const double *point_response_real =
            response_real + frequency_index * validation_result.response_dof_count;
        const double *point_response_imag =
            response_imag + frequency_index * validation_result.response_dof_count;
        ResponsePointSeriesJson series{};
        if (!build_response_point_series_json(
                point_response_real,
                point_response_imag,
                validation_result.response_dof_count,
                series,
                error_message)) {
            return FrequencyDomainStatus::artifact_error;
        }
        const ResponsePointObservableJson observables = build_response_point_observable_json(
            point_response_real,
            point_response_imag,
            request.mfem_validation_problem.drive_real,
            request.mfem_validation_problem.drive_imag,
            validation_result.response_dof_count,
            angular_frequency_rad_per_s,
            request.mfem_validation_problem.observable_ms_field,
            request.mfem_validation_problem.observable_ms_field_len,
            request.mfem_validation_problem.observable_uniform_ms,
            request.phase_convention,
            request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
                ? request.linearization_physics
                : nullptr,
            projection, request.solve_request.operator_request.gamma0);
        if (observables.susceptibility_tensor.empty()) {
            std::snprintf(error_message, 128, "invalid open FEM RF projection or integrated field norm");
            return FrequencyDomainStatus::artifact_error;
        }

        if (!append_format(
            points_json,
            error_message,
            "%s{\"frequency_index\":%llu,"
            "\"frequency_point_artifact_path\":\"%s\","
            "\"response_field_payload_path\":%s,"
            "\"response_tangent_field_payload_path\":%s,"
            "%s,"
            "\"frequency_hz\":%.17g,"
            "\"angular_frequency_rad_per_s\":%.17g,"
            "\"m_complex\":%s,"
            "\"response_amplitude\":%.17g,"
            "\"response_phase\":%.17g,"
            "\"phase_rad\":%.17g,"
            "\"component_response_amplitude\":%s,"
            "\"component_response_phase\":%s,"
            "%s"
            "\"susceptibility_tensor\":%s,"
            "\"susceptibility_tensor_provenance\":%s,"
            "\"absorbed_power_density\":%.17g,"
            "\"absorbed_power_density_provenance\":%s,"
            "\"residual_l2_norm\":%.17g,"
            "\"relative_residual_l2_norm\":%.17g,"
            "\"residual_source\":\"%s\","
            "\"tangent_leakage\":%s,"
            "\"excitation_provenance\":{\"kind\":\"%s\",\"phase_rad\":%.17g},"
            "\"sweep_reuse\":%s}",
            frequency_index == 0 ? "" : ",",
            static_cast<unsigned long long>(frequency_index),
            frequency_point_path,
            field_payload_path_json,
            tangent_field_payload_path_json,
            storage_metadata_json,
            request.solve_request.frequencies_hz[frequency_index],
            angular_frequency_rad_per_s,
            series.m_complex.c_str(),
            series.response_amplitude,
            series.response_phase,
            series.response_phase,
            series.component_amplitude.c_str(),
            series.component_phase.c_str(),
            periodic_airbox_point_metadata_json.c_str(),
            observables.susceptibility_tensor.c_str(),
            observables.susceptibility_provenance.c_str(),
            observables.absorbed_power_density,
            observables.absorbed_power_density_provenance.c_str(),
            residual_l2_norm[frequency_index],
            relative_residual_l2_norm[frequency_index],
            residual_source,
            observables.tangent_leakage.c_str(),
            escape_json_string(resolved_excitation_kind_label(request)).c_str(),
            excitation_phase_rad,
            sweep_reuse_json)) {
            return FrequencyDomainStatus::artifact_error;
        }
    }
    points_json += "]";

    for (std::uint64_t frequency_index = 0;
         frequency_index < validation_result.completed_frequency_count;
         ++frequency_index) {
        char frequency_point_path[96]{};
        char field_payload_path[96]{};
        char tangent_field_payload_path[96]{};
        const int point_path_written = std::snprintf(
            frequency_point_path,
            sizeof(frequency_point_path),
            "response/frequency_points/frequency_%04llu.json",
            static_cast<unsigned long long>(frequency_index));
        int payload_path_written = 0;
        int tangent_payload_path_written = 0;
        if (write_field_payloads) {
            payload_path_written = std::snprintf(
                field_payload_path,
                sizeof(field_payload_path),
                write_spatial_field_payloads ?
                    "response/field_payloads.zarr/frequency_%04llu/vector_xyz_complex/0.0.0" :
                    "response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0",
                static_cast<unsigned long long>(frequency_index));
            tangent_payload_path_written = std::snprintf(
                tangent_field_payload_path,
                sizeof(tangent_field_payload_path),
                "response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0",
                static_cast<unsigned long long>(frequency_index));
        }
        if (point_path_written < 0 ||
            static_cast<std::size_t>(point_path_written) >= sizeof(frequency_point_path) ||
            (write_field_payloads &&
                (payload_path_written < 0 ||
                    static_cast<std::size_t>(payload_path_written) >= sizeof(field_payload_path) ||
                    tangent_payload_path_written < 0 ||
                    static_cast<std::size_t>(tangent_payload_path_written) >= sizeof(tangent_field_payload_path)))) {
            std::snprintf(error_message, 128, "failed to format response artifact relative paths");
            return FrequencyDomainStatus::artifact_error;
        }
        if (!append_format(
            frequency_point_paths_json,
            error_message,
            "%s\"%s\"",
            frequency_index == 0 ? "" : ",",
            frequency_point_path) ||
            !append_format(
                sweep_v2_point_paths_json,
                error_message,
            "%s\"%s\"",
            frequency_index == 0 ? "" : ",",
                frequency_point_path)) {
            return FrequencyDomainStatus::artifact_error;
        }
        if (write_field_payloads) {
            if (!append_format(
                field_payload_resources_json,
                error_message,
                "%s{\"frequency_index\":%llu,"
                "\"field_resource_id\":\"analysis:frequency-response:frequency-%04llu\","
                "\"storage_format\":\"zarr\","
                "\"payload_path\":\"%s\"}",
                frequency_index == 0 ? "" : ",",
                static_cast<unsigned long long>(frequency_index),
                static_cast<unsigned long long>(frequency_index),
                field_payload_path) ||
                !append_format(
                    sweep_v2_payload_paths_json,
                    error_message,
                "%s\"%s\"",
                frequency_index == 0 ? "" : ",",
                    field_payload_path)) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
    }
    frequency_point_paths_json += "]";
    field_payload_resources_json += "]";
    sweep_v2_point_paths_json += "]";
    sweep_v2_payload_paths_json += "]";

    if (!append_format(
        manifest_json,
        error_message,
        "{\"schema_version\":\"frequency_domain_manifest.v1\","
        "\"analysis_family\":\"magnetic_frequency_domain\","
        "\"study_product\":\"driven_response\","
        "\"revision\":\"%s\","
        "\"created_at\":\"1970-01-01T00:00:00Z\","
        "\"session_id\":\"native-validation\","
        "\"run_id\":\"native-validation\","
        "\"stage_id\":\"%s\","
        "\"stage_kind\":\"frequency_response\","
        "\"status\":\"%s\","
        "\"complete\":%s,"
        "\"requested_execution\":{\"solve_equation\":\"(i omega B - L) q = f\","
        "\"solve_kind\":\"direct_harmonic_response\","
        "\"study_kind\":\"frequency_response\","
        "\"frequency_count\":%llu,"
        "\"write_response_fields\":%s},"
        "\"resolved_execution\":{\"backend_engine_id\":\"native_fem_mfem\","
        "\"engine\":\"%s\","
        "\"native_backend\":\"%s\","
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"%s\","
        "\"reference_or_production\":\"%s\","
        "\"solver_library\":\"%s\","
        "\"solver_model\":\"%s\","
        "\"solve_kind\":\"direct_harmonic_response\","
        "\"solver_kind\":\"%s\","
        "\"lane_classification\":\"%s\","
        "%s"
        "\"production_solver\":%s},"
        "\"physics\":{\"analysis_family\":\"frequency_domain\","
        "\"llg_gamma0_si\":%.17g,"
        "\"llg_alpha\":%.17g,"
        "\"phase_convention\":\"%s\","
        "\"frequency_units\":\"Hz\","
        "\"field_units\":\"A_per_m\","
        "\"normalization\":\"linear_response_tangent\","
        "\"spin_wave_bc\":{\"kind\":\"%s\"},"
        "\"periodic_or_floquet\":%s%s},"
        "\"artifacts\":{\"response_sweep_v1_path\":\"response/magnetic_response_sweep.v1.json\","
        "\"response_sweep_v2_path\":\"response/magnetic_response_sweep.v2.json\","
        "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\","
        "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\","
        "\"response_progress_v1_path\":\"response/progress.v1.json\","
        "\"response_cancel_requested_v1_path\":%s,"
        "\"response_map_v1_path\":null,"
        "\"response_map_v2_path\":null,"
        "\"periodic_pairs_v1_path\":%s,"
        "\"frequency_point_paths\":%s},"
        "\"resources\":{\"response_sweep_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep\","
        "\"response_progress_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/progress.v1\","
        "\"response_diagnostics_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/diagnostics/solver.v1\","
        "\"response_cancel_requested_resource_key\":%s,"
        "\"response_map_resource_key\":null,"
        "\"response_field_resources\":%s},"
        "\"diagnostics\":{\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"%s\","
        "\"validation_fallback_used\":false,"
        "\"assembled_mfem_operator_solver\":%s,"
        "\"matrix_free_solver\":%s,"
        "%s"
        "%s"
        "\"demag_tangent_operator_source\":\"%s\","
        "\"demag_tangent_linearity_check\":%s,"
        "\"demag_tangent_additivity_max_abs_error\":%.17g,"
        "\"demag_tangent_homogeneity_max_abs_error\":%.17g,"
        "\"demag_tangent_additivity_relative_error\":%.17g,"
        "\"demag_tangent_homogeneity_relative_error\":%.17g,"
        "%s"
        "%s"
        "\"operator_terms_included\":%s,"
        "\"exchange_edge_count\":%llu,"
        "\"static_periodic_projection\":%s,"
        "\"floquet_phase_projection\":%s,"
        "\"floquet_real_imag_mixing\":%s,"
        "\"basis_transport_policy\":\"%s\","
        "\"floquet_tangent_frame_max_mismatch\":%.17g,"
        "\"floquet_tangent_transport_max_nonunitarity\":%.17g,"
        "\"floquet_periodic_pair_count\":%llu,"
        "\"floquet_k_vector_rad_per_m\":[%.17g,%.17g,%.17g],"
        "\"static_periodic_node_pair_count\":%llu,"
        "\"static_periodic_frame_max_mismatch\":%.17g,"
        "\"static_periodic_drive_max_mismatch\":%.17g,"
        "\"point_count\":%llu,"
        "\"completed_frequency_point_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"total_iteration_count\":%llu,"
        "\"max_iterations_for_frequency\":%llu,"
        "\"restart_iterations_for_frequency\":%llu,"
        "\"progress_interval_iterations\":%llu,"
        "\"operator_apply_count\":%llu,"
        "\"stiffness_apply_count\":%llu,"
        "\"mass_apply_count\":%llu,"
        "\"complex_stiffness_apply_count\":%llu,"
        "\"complex_mass_apply_count\":%llu,"
        "\"right_preconditioner_apply_count\":%llu,"
        "\"gmres_orthogonalization_count\":%llu,"
        "\"gmres_restart_count\":%llu,"
        "\"progress_callback_count\":%llu,"
        "\"solver_relative_tolerance\":%.17g,"
        "\"solver_absolute_tolerance\":%.17g,"
        "\"rhs_l2_norm\":%.17g,"
        "\"initial_residual_l2_norm\":%.17g,"
        "\"initial_relative_residual_l2_norm\":%.17g,"
        "\"minimum_tracked_relative_residual_l2_norm\":%.17g,"
        "\"minimum_tracked_relative_residual_iteration\":%llu,"
        "\"last_tracked_relative_residual_l2_norm\":%.17g,"
        "\"last_recomputed_relative_residual_l2_norm\":%.17g,"
        "%s"
        "\"residual_growth_factor\":%.17g,"
        "\"krylov_preconditioner_kind\":\"%s\","
        "\"krylov_preconditioner_applied\":%s,"
        "\"krylov_preconditioner_setup_status\":\"%s\","
        "\"gmres_relative_residual_history\":%s,"
        "\"block_norms\":{\"rhs_real_l2_norm\":%.17g,"
        "\"rhs_imag_l2_norm\":%.17g,"
        "\"residual_real_l2_norm\":%.17g,"
        "\"residual_imag_l2_norm\":%.17g,"
        "\"response_real_l2_norm\":%.17g,"
        "\"response_imag_l2_norm\":%.17g},"
        "%s"
        "\"max_abs_response\":%.17g},"
        "\"capabilities\":{\"validation_solver_available\":true,"
        "\"production_solver_available\":%s,"
        "\"production_native_solver_available\":%s,"
        "\"validation_artifact\":%s,"
        "%s"
        "\"dynamic_demag_k_available\":false,"
        "\"floquet_response_available\":false,"
        "\"gpu_available\":%s}}",
        revision,
        stage_id,
        artifact_status,
        complete ? "true" : "false",
        static_cast<unsigned long long>(request.solve_request.frequency_count),
        request.solve_request.write_response_fields ? "true" : "false",
        engine,
        native_backend,
        requested_execution_lane,
        requested_execution_lane,
        reference_or_production,
        solver_library,
        solver_model,
        solver_kind,
        lane_classification,
        periodic_airbox_resolved_execution_json.c_str(),
        production_solver_flag,
        request.solve_request.operator_request.gamma0,
        request.solve_request.operator_request.alpha,
        phase_convention_to_string(request.phase_convention),
        spin_wave_bc_kind,
        (static_periodic_artifact || floquet_artifact || periodic_airbox_demag_tangent_artifact)
            ? "true"
            : "false",
        periodic_airbox_physics_json.c_str(),
        response_cancel_requested_path_json,
        periodic_pairs_artifact_json,
        frequency_point_paths_json.c_str(),
        response_cancel_requested_resource_json,
        field_payload_resources_json.c_str(),
        requested_execution_lane,
        requested_execution_lane,
        assembled_flag,
        matrix_free_flag,
        gpu_operator_solver_field,
        residency_and_extra_diagnostics_json.c_str(),
        demag_tangent_operator_source,
        validation_result.demag_tangent_linearity_check ? "true" : "false",
        validation_result.demag_tangent_additivity_max_abs_error,
        validation_result.demag_tangent_homogeneity_max_abs_error,
        validation_result.demag_tangent_additivity_relative_error,
        validation_result.demag_tangent_homogeneity_relative_error,
        periodic_airbox_diagnostics_json.c_str(),
        domain_mesh_mode_diagnostics_json.c_str(),
        operator_terms.c_str(),
        static_cast<unsigned long long>(
            request.mfem_validation_problem.exchange_edge_count),
        static_periodic_artifact ? "true" : "false",
        floquet_phase_projection_artifact ? "true" : "false",
        floquet_phase_projection_artifact ? "true" : "false",
        basis_transport_policy,
        artifact_floquet_tangent_frame_mismatch,
        artifact_floquet_tangent_transport_max_nonunitarity,
        static_cast<unsigned long long>(request.floquet_periodic_pair_count),
        request.floquet_k_vector_rad_per_m[0],
        request.floquet_k_vector_rad_per_m[1],
        request.floquet_k_vector_rad_per_m[2],
        static_cast<unsigned long long>(
            request.mfem_validation_problem.static_periodic_node_pair_count),
        artifact_static_periodic_frame_mismatch,
        artifact_static_periodic_drive_mismatch,
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(validation_result.total_iteration_count),
        static_cast<unsigned long long>(validation_result.max_iterations_for_frequency),
        static_cast<unsigned long long>(validation_result.restart_iterations_for_frequency),
        static_cast<unsigned long long>(validation_result.progress_interval_iterations),
        static_cast<unsigned long long>(validation_result.operator_apply_count),
        static_cast<unsigned long long>(validation_result.stiffness_apply_count),
        static_cast<unsigned long long>(validation_result.mass_apply_count),
        static_cast<unsigned long long>(
            validation_result.complex_stiffness_apply_count),
        static_cast<unsigned long long>(
            validation_result.complex_mass_apply_count),
        static_cast<unsigned long long>(
            validation_result.right_preconditioner_apply_count),
        static_cast<unsigned long long>(
            validation_result.gmres_orthogonalization_count),
        static_cast<unsigned long long>(validation_result.gmres_restart_count),
        static_cast<unsigned long long>(validation_result.progress_callback_count),
        validation_result.solver_relative_tolerance,
        validation_result.solver_absolute_tolerance,
        validation_result.rhs_l2_norm,
        validation_result.initial_residual_l2_norm,
        validation_result.initial_relative_residual_l2_norm,
        validation_result.minimum_tracked_relative_residual_l2_norm,
        static_cast<unsigned long long>(
            validation_result.minimum_tracked_relative_residual_iteration),
        validation_result.last_tracked_relative_residual_l2_norm,
        validation_result.last_recomputed_relative_residual_l2_norm,
        gmres_stop_json.c_str(),
        validation_result.residual_growth_factor,
        validation_result.krylov_preconditioner,
        validation_result.right_preconditioner_applied ? "true" : "false",
        preconditioner_setup_status(validation_result),
        gmres_history_json.c_str(),
        validation_result.rhs_real_l2_norm,
        validation_result.rhs_imag_l2_norm,
        validation_result.residual_real_l2_norm,
        validation_result.residual_imag_l2_norm,
        validation_result.response_real_l2_norm,
        validation_result.response_imag_l2_norm,
        coupled_block_norms_json.c_str(),
        validation_result.max_abs_response,
        production_solver_flag,
        production_native_available,
        validation_artifact,
        periodic_airbox_capabilities_json.c_str(),
        production_gpu ? "true" : "false") ||
        !append_format(
        sweep_json,
        error_message,
        "{\"schema_version\":\"magnetic_response_sweep.v1\","
        "\"backend_engine_id\":\"native_fem_mfem\","
        "\"solver_model\":\"%s\","
        "\"damping_policy\":\"linearized_llg_tangent\","
        "\"lane_classification\":\"%s\","
        "\"matrix_layout\":\"%s\","
        "\"excitation_kind\":\"%s\","
        "\"si_units\":{\"frequency\":\"Hz\",\"angular_frequency\":\"rad/s\"},"
        "\"point_count\":%llu,"
        "\"points\":%s}",
        solver_model,
        lane_classification,
        matrix_layout,
        escape_json_string(sweep_excitation_kind_label(request)).c_str(),
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
            points_json.c_str())) {
        return FrequencyDomainStatus::artifact_error;
    }
    const char *first_payload_path_json = "null";
    if (write_field_payloads && validation_result.completed_frequency_count > 0) {
        first_payload_path_json = write_spatial_field_payloads ?
            "\"response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0\"" :
            "\"response/field_payloads.zarr/frequency_0000/vector_tangent_complex/0.0.0\"";
    }
    char current_frequency_hz_json[64]{};
    const bool solve_error_artifact =
        !complete &&
        incomplete_status != nullptr &&
        std::strcmp(incomplete_status, "solve_error") == 0;
    if (request.solve_request.frequencies_hz != nullptr &&
        request.solve_request.frequency_count > 0 &&
        (validation_result.completed_frequency_count > 0 || solve_error_artifact)) {
        const std::uint64_t max_index = request.solve_request.frequency_count - 1;
        const std::uint64_t requested_index =
            solve_error_artifact
                ? validation_result.completed_frequency_count
                : validation_result.completed_frequency_count - 1;
        const std::uint64_t frequency_index =
            requested_index < max_index ? requested_index : max_index;
        std::snprintf(
            current_frequency_hz_json,
            sizeof(current_frequency_hz_json),
            "%.17g",
            request.solve_request.frequencies_hz[frequency_index]);
    } else {
        std::snprintf(current_frequency_hz_json, sizeof(current_frequency_hz_json), "null");
    }
    if (interrupted_artifact &&
        !append_sweep_progress_artifact_json(
            cancel_requested_json,
            error_message,
            "cancel_requested",
            false,
            "cancel_requested",
            request.solve_request.frequency_count,
            validation_result.completed_frequency_count,
            validation_result.completed_frequency_count,
            current_frequency_hz_json,
            partial_artifacts_available,
            "frequency_domain/manifest.v1.json")) {
        return FrequencyDomainStatus::artifact_error;
    }
    if (!append_format(
        sweep_v2_json,
        error_message,
        "{\"schema_version\":\"magnetic_response_sweep.v2\","
        "\"solve_kind\":\"direct_harmonic_response\","
        "\"complete\":%s,"
        "\"completed_frequency_point_count\":%llu,"
        "\"point_count\":%llu,"
        "\"frequency_point_artifact_path\":\"response/frequency_points/frequency_0000.json\","
        "\"response_field_payload_path\":%s,"
        "\"frequency_point_artifact_paths\":%s,"
        "\"response_field_payload_paths\":%s,"
        "\"points\":%s}",
        complete ? "true" : "false",
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        first_payload_path_json,
        sweep_v2_point_paths_json.c_str(),
        sweep_v2_payload_paths_json.c_str(),
        points_json.c_str()) ||
        !append_sweep_progress_artifact_json(
        progress_json,
        error_message,
        artifact_status,
        complete,
        progress_state,
        request.solve_request.frequency_count,
        validation_result.completed_frequency_count,
        validation_result.completed_frequency_count,
        current_frequency_hz_json,
        partial_artifacts_available,
        "frequency_domain/manifest.v1.json") ||
        !append_format(
        diagnostics_json,
        error_message,
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"status\":\"%s\","
        "\"complete\":%s,"
        "\"matrix_form\":\"%s\","
        "\"phasor_convention\":\"%s\","
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"%s\","
        "\"validation_fallback_used\":false,"
        "\"assembled_mfem_operator_solver\":%s,"
        "\"dense_block_real_solver\":%s,"
        "\"matrix_free_solver\":%s,"
        "%s"
        "%s"
        "\"demag_tangent_operator_source\":\"%s\","
        "\"demag_tangent_linearity_check\":%s,"
        "\"demag_tangent_additivity_max_abs_error\":%.17g,"
        "\"demag_tangent_homogeneity_max_abs_error\":%.17g,"
        "\"demag_tangent_additivity_relative_error\":%.17g,"
        "\"demag_tangent_homogeneity_relative_error\":%.17g,"
        "%s"
        "\"krylov_solver\":\"%s\","
        "\"krylov_preconditioner_kind\":\"%s\","
        "\"krylov_preconditioner_applied\":%s,"
        "\"krylov_preconditioner_setup_status\":\"%s\","
        "\"gmres_relative_residual_history\":%s,"
        "\"block_norms\":{\"rhs_real_l2_norm\":%.17g,"
        "\"rhs_imag_l2_norm\":%.17g,"
        "\"residual_real_l2_norm\":%.17g,"
        "\"residual_imag_l2_norm\":%.17g,"
        "\"response_real_l2_norm\":%.17g,"
        "\"response_imag_l2_norm\":%.17g},"
        "%s"
        "%s"
        "\"operator_terms_included\":%s,"
        "\"exchange_edge_count\":%llu,"
        "\"static_periodic_projection\":%s,"
        "\"floquet_phase_projection\":%s,"
        "\"floquet_real_imag_mixing\":%s,"
        "\"basis_transport_policy\":\"%s\","
        "\"floquet_tangent_frame_max_mismatch\":%.17g,"
        "\"floquet_tangent_transport_max_nonunitarity\":%.17g,"
        "\"floquet_periodic_pair_count\":%llu,"
        "\"floquet_k_vector_rad_per_m\":[%.17g,%.17g,%.17g],"
        "\"static_periodic_node_pair_count\":%llu,"
        "\"static_periodic_frame_max_mismatch\":%.17g,"
        "\"static_periodic_drive_max_mismatch\":%.17g,"
        "\"completed_frequency_point_count\":%llu,"
        "\"total_iteration_count\":%llu,"
        "\"max_iterations_for_frequency\":%llu,"
        "\"restart_iterations_for_frequency\":%llu,"
        "\"progress_interval_iterations\":%llu,"
        "\"operator_apply_count\":%llu,"
        "\"stiffness_apply_count\":%llu,"
        "\"mass_apply_count\":%llu,"
        "\"complex_stiffness_apply_count\":%llu,"
        "\"complex_mass_apply_count\":%llu,"
        "\"right_preconditioner_apply_count\":%llu,"
        "\"gmres_orthogonalization_count\":%llu,"
        "\"gmres_restart_count\":%llu,"
        "\"progress_callback_count\":%llu,"
        "\"solver_relative_tolerance\":%.17g,"
        "\"solver_absolute_tolerance\":%.17g,"
        "\"rhs_l2_norm\":%.17g,"
        "\"initial_residual_l2_norm\":%.17g,"
        "\"initial_relative_residual_l2_norm\":%.17g,"
        "\"minimum_tracked_relative_residual_l2_norm\":%.17g,"
        "\"minimum_tracked_relative_residual_iteration\":%llu,"
        "\"last_tracked_relative_residual_l2_norm\":%.17g,"
        "\"last_recomputed_relative_residual_l2_norm\":%.17g,"
        "%s"
        "\"residual_growth_factor\":%.17g,"
        "\"max_abs_response\":%.17g,"
        "\"residual_l2_norm\":%.17g,"
        "\"relative_residual_l2_norm\":%.17g}",
        artifact_status,
        complete ? "true" : "false",
        matrix_form,
        phase_convention_to_string(request.phase_convention),
        requested_execution_lane,
        requested_execution_lane,
        assembled_flag,
        dense_flag,
        matrix_free_flag,
        gpu_operator_solver_field,
        residency_and_extra_diagnostics_json.c_str(),
        demag_tangent_operator_source,
        validation_result.demag_tangent_linearity_check ? "true" : "false",
        validation_result.demag_tangent_additivity_max_abs_error,
        validation_result.demag_tangent_homogeneity_max_abs_error,
        validation_result.demag_tangent_additivity_relative_error,
        validation_result.demag_tangent_homogeneity_relative_error,
        periodic_airbox_diagnostics_json.c_str(),
        krylov_solver_name,
        validation_result.krylov_preconditioner,
        validation_result.right_preconditioner_applied ? "true" : "false",
        preconditioner_setup_status(validation_result),
        gmres_history_json.c_str(),
        validation_result.rhs_real_l2_norm,
        validation_result.rhs_imag_l2_norm,
        validation_result.residual_real_l2_norm,
        validation_result.residual_imag_l2_norm,
        validation_result.response_real_l2_norm,
        validation_result.response_imag_l2_norm,
        coupled_block_norms_json.c_str(),
        domain_mesh_mode_diagnostics_json.c_str(),
        operator_terms.c_str(),
        static_cast<unsigned long long>(
            request.mfem_validation_problem.exchange_edge_count),
        static_periodic_artifact ? "true" : "false",
        floquet_phase_projection_artifact ? "true" : "false",
        floquet_phase_projection_artifact ? "true" : "false",
        basis_transport_policy,
        artifact_floquet_tangent_frame_mismatch,
        artifact_floquet_tangent_transport_max_nonunitarity,
        static_cast<unsigned long long>(request.floquet_periodic_pair_count),
        request.floquet_k_vector_rad_per_m[0],
        request.floquet_k_vector_rad_per_m[1],
        request.floquet_k_vector_rad_per_m[2],
        static_cast<unsigned long long>(
            request.mfem_validation_problem.static_periodic_node_pair_count),
        artifact_static_periodic_frame_mismatch,
        artifact_static_periodic_drive_mismatch,
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(validation_result.total_iteration_count),
        static_cast<unsigned long long>(validation_result.max_iterations_for_frequency),
        static_cast<unsigned long long>(validation_result.restart_iterations_for_frequency),
        static_cast<unsigned long long>(validation_result.progress_interval_iterations),
        static_cast<unsigned long long>(validation_result.operator_apply_count),
        static_cast<unsigned long long>(validation_result.stiffness_apply_count),
        static_cast<unsigned long long>(validation_result.mass_apply_count),
        static_cast<unsigned long long>(
            validation_result.complex_stiffness_apply_count),
        static_cast<unsigned long long>(
            validation_result.complex_mass_apply_count),
        static_cast<unsigned long long>(
            validation_result.right_preconditioner_apply_count),
        static_cast<unsigned long long>(
            validation_result.gmres_orthogonalization_count),
        static_cast<unsigned long long>(validation_result.gmres_restart_count),
        static_cast<unsigned long long>(validation_result.progress_callback_count),
        validation_result.solver_relative_tolerance,
        validation_result.solver_absolute_tolerance,
        validation_result.rhs_l2_norm,
        validation_result.initial_residual_l2_norm,
        validation_result.initial_relative_residual_l2_norm,
        validation_result.minimum_tracked_relative_residual_l2_norm,
        static_cast<unsigned long long>(
            validation_result.minimum_tracked_relative_residual_iteration),
        validation_result.last_tracked_relative_residual_l2_norm,
        validation_result.last_recomputed_relative_residual_l2_norm,
        gmres_stop_json.c_str(),
        validation_result.residual_growth_factor,
        validation_result.max_abs_response,
        validation_result.residual_l2_norm,
        validation_result.relative_residual_l2_norm)) {
        return FrequencyDomainStatus::artifact_error;
    }
    // An exhausted GMRES budget may leave a valid b - A*x, but no
    // accepted solution. Report it only on the failed solver record.
    if (!complete && !append_moment_residual(
            diagnostics_json, metrics, request.solve_request,
            validation_result.completed_frequency_count, false, error_message)) {
        return FrequencyDomainStatus::artifact_error;
    }

    FrequencyDomainStatus status = ensure_directory(request.output_directory, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(frequency_domain_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(response_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    if (write_periodic_pairs_artifact) {
        status = ensure_directory(mesh_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }
    status = ensure_directory(diagnostics_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(frequency_points_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    if (write_field_payloads) {
        status = ensure_directory(field_payloads_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(field_payloads_zarr_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_zarr_group_artifact(field_payloads_zarr_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_response_zarr_store_attrs(field_payloads_zarr_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }

    status = write_text_artifact(sweep, sweep_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(sweep_v2, sweep_v2_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(progress, progress_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    if (interrupted_artifact) {
        status =
            write_text_artifact(cancel_requested, cancel_requested_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }
    status = write_text_artifact(diagnostics, diagnostics_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(solver_diagnostics, diagnostics_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    if (write_periodic_pairs_artifact) {
        if (!annotate_periodic_pairs_artifact_hash(periodic_pairs_json, error_message)) {
            return FrequencyDomainStatus::artifact_error;
        }
        status = write_text_artifact(
            periodic_pairs,
            periodic_pairs_json.c_str(),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }
    for (std::uint64_t frequency_index = 0;
         frequency_index < validation_result.completed_frequency_count;
         ++frequency_index) {
        char sweep_reuse_json[256]{};
        std::string frequency_point_json;
        if (std::snprintf(
                frequency_point,
                sizeof(frequency_point),
                "%s/frequency_%04llu.json",
                frequency_points_dir,
                static_cast<unsigned long long>(frequency_index)) < 0) {
            std::snprintf(error_message, 128, "failed to format frequency response point artifact path");
            return FrequencyDomainStatus::artifact_error;
        }
        if (write_field_payloads &&
            (std::snprintf(
                 field_payload_dir,
                 sizeof(field_payload_dir),
                "%s/frequency_%04llu",
                field_payloads_dir,
                static_cast<unsigned long long>(frequency_index)) < 0 ||
                std::snprintf(
                    zarr_frequency_group_dir,
                    sizeof(zarr_frequency_group_dir),
                    "%s/frequency_%04llu",
                    field_payloads_zarr_dir,
                    static_cast<unsigned long long>(frequency_index)) < 0 ||
                std::snprintf(
                    zarr_tangent_array_dir,
                    sizeof(zarr_tangent_array_dir),
                    "%s/vector_tangent_complex",
                    zarr_frequency_group_dir) < 0 ||
                std::snprintf(
                    zarr_spatial_array_dir,
                    sizeof(zarr_spatial_array_dir),
                    "%s/vector_xyz_complex",
                    zarr_frequency_group_dir) < 0 ||
                std::snprintf(zarr_tangent_chunk, sizeof(zarr_tangent_chunk), "%s/0.0.0", zarr_tangent_array_dir) < 0 ||
                std::snprintf(zarr_spatial_chunk, sizeof(zarr_spatial_chunk), "%s/0.0.0", zarr_spatial_array_dir) < 0 ||
                std::snprintf(field_payload, sizeof(field_payload), "%s/vector.bin", field_payload_dir) < 0 ||
                std::snprintf(spatial_field_payload, sizeof(spatial_field_payload), "%s/vector_xyz.bin", field_payload_dir) < 0)) {
            std::snprintf(error_message, 128, "failed to format frequency response point artifact path");
            return FrequencyDomainStatus::artifact_error;
        }
        const int sweep_reuse_written =
            frequency_index == 0 ?
                std::snprintf(
                    sweep_reuse_json,
                    sizeof(sweep_reuse_json),
                    "{\"operator_template_reused\":true,\"warm_start\":null}") :
                std::snprintf(
                    sweep_reuse_json,
                    sizeof(sweep_reuse_json),
                    "{\"operator_template_reused\":true,"
                    "\"warm_start\":{\"kind\":\"previous_frequency_response\","
                    "\"source_frequency_rad_per_s\":%.17g,"
                    "\"residual_l2_norm\":null,"
                    "\"relative_residual_l2_norm\":null}}",
                    request.solve_request.frequencies_hz[frequency_index - 1] *
                        6.28318530717958647692);
        if (std::strlen(frequency_point) >= sizeof(frequency_point) - 1 ||
            sweep_reuse_written < 0 ||
            static_cast<std::size_t>(sweep_reuse_written) >= sizeof(sweep_reuse_json) ||
            (write_field_payloads &&
                (std::strlen(field_payload_dir) >= sizeof(field_payload_dir) - 1 ||
                    std::strlen(zarr_frequency_group_dir) >= sizeof(zarr_frequency_group_dir) - 1 ||
                    std::strlen(zarr_tangent_array_dir) >= sizeof(zarr_tangent_array_dir) - 1 ||
                    std::strlen(zarr_spatial_array_dir) >= sizeof(zarr_spatial_array_dir) - 1 ||
                    std::strlen(zarr_tangent_chunk) >= sizeof(zarr_tangent_chunk) - 1 ||
                    std::strlen(zarr_spatial_chunk) >= sizeof(zarr_spatial_chunk) - 1 ||
                    std::strlen(field_payload) >= sizeof(field_payload) - 1 ||
                    std::strlen(spatial_field_payload) >= sizeof(spatial_field_payload) - 1))) {
            std::snprintf(error_message, 128, "frequency response point artifact path exceeded fixed buffer");
            return FrequencyDomainStatus::artifact_error;
        }
        const double angular_frequency_rad_per_s =
            request.solve_request.frequencies_hz[frequency_index] * 6.28318530717958647692;
        const double *point_response_real =
            response_real + frequency_index * validation_result.response_dof_count;
        const double *point_response_imag =
            response_imag + frequency_index * validation_result.response_dof_count;
        ResponsePointSeriesJson series{};
        if (!build_response_point_series_json(
                point_response_real,
                point_response_imag,
                validation_result.response_dof_count,
                series,
                error_message)) {
            return FrequencyDomainStatus::artifact_error;
        }
        const ResponsePointObservableJson observables = build_response_point_observable_json(
            point_response_real,
            point_response_imag,
            request.mfem_validation_problem.drive_real,
            request.mfem_validation_problem.drive_imag,
            validation_result.response_dof_count,
            angular_frequency_rad_per_s,
            request.mfem_validation_problem.observable_ms_field,
            request.mfem_validation_problem.observable_ms_field_len,
            request.mfem_validation_problem.observable_uniform_ms,
            request.phase_convention,
            request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
                ? request.linearization_physics
                : nullptr,
            projection, request.solve_request.operator_request.gamma0);
        if (observables.susceptibility_tensor.empty()) {
            std::snprintf(error_message, 128, "invalid open FEM RF projection or integrated field norm");
            return FrequencyDomainStatus::artifact_error;
        }
        std::string periodic_airbox_point_json;
        if (periodic_airbox_demag_tangent_artifact) {
            std::vector<double> demag_real(
                static_cast<std::size_t>(validation_result.response_dof_count));
            std::vector<double> demag_imag(
                static_cast<std::size_t>(validation_result.response_dof_count));
            std::vector<double> provider_phi_real;
            std::vector<double> provider_phi_imag;
            const bool provider_phi_available =
                request.mfem_validation_problem.apply_demag_tangent_with_potential != nullptr &&
                request.periodic_airbox_delta_phi_dof_count > 0;
            if (provider_phi_available) {
                provider_phi_real.resize(
                    static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count));
                provider_phi_imag.resize(
                    static_cast<std::size_t>(request.periodic_airbox_delta_phi_dof_count));
            }
            char callback_error[128]{};
            FrequencyDomainStatus demag_status = FrequencyDomainStatus::ok;
            if (provider_phi_available) {
                demag_status =
                    request.mfem_validation_problem.apply_demag_tangent_with_potential(
                        request.mfem_validation_problem.demag_tangent_user_data,
                        point_response_real,
                        demag_real.data(),
                        provider_phi_real.data(),
                        request.periodic_airbox_delta_phi_dof_count,
                        callback_error);
                if (demag_status == FrequencyDomainStatus::ok) {
                    demag_status =
                        request.mfem_validation_problem.apply_demag_tangent_with_potential(
                            request.mfem_validation_problem.demag_tangent_user_data,
                            point_response_imag,
                            demag_imag.data(),
                            provider_phi_imag.data(),
                            request.periodic_airbox_delta_phi_dof_count,
                            callback_error);
                }
            } else {
                demag_status = request.mfem_validation_problem.apply_demag_tangent(
                    request.mfem_validation_problem.demag_tangent_user_data,
                    point_response_real,
                    demag_real.data(),
                    callback_error);
                if (demag_status == FrequencyDomainStatus::ok) {
                    demag_status = request.mfem_validation_problem.apply_demag_tangent(
                        request.mfem_validation_problem.demag_tangent_user_data,
                        point_response_imag,
                        demag_imag.data(),
                        callback_error);
                }
            }
            if (demag_status != FrequencyDomainStatus::ok) {
                std::snprintf(
                    error_message,
                    128,
                    "failed to export periodic-airbox demag tangent response");
                return FrequencyDomainStatus::artifact_error;
            }
            std::string h_demag_complex = "[";
            for (std::uint64_t dof = 0; dof < validation_result.response_dof_count; ++dof) {
                if (!append_format(
                        h_demag_complex,
                        error_message,
                        "%s[%.17g,%.17g]",
                        dof == 0 ? "" : ",",
                        demag_real[static_cast<std::size_t>(dof)],
                        demag_imag[static_cast<std::size_t>(dof)])) {
                    return FrequencyDomainStatus::artifact_error;
                }
            }
            h_demag_complex += "]";
            std::string provider_phi_fields;
            if (provider_phi_available) {
                std::string provider_delta_phi_full_node_complex = "[";
                for (std::uint64_t dof = 0;
                     dof < request.periodic_airbox_delta_phi_dof_count;
                     ++dof) {
                    if (!append_format(
                            provider_delta_phi_full_node_complex,
                            error_message,
                            "%s[%.17g,%.17g]",
                            dof == 0 ? "" : ",",
                            provider_phi_real[static_cast<std::size_t>(dof)],
                            provider_phi_imag[static_cast<std::size_t>(dof)])) {
                        return FrequencyDomainStatus::artifact_error;
                    }
                }
                provider_delta_phi_full_node_complex += "]";
                if (!append_format(
                        provider_phi_fields,
                        error_message,
                        "\"provider_delta_phi_full_node_complex\":%s,"
                        "\"provider_delta_phi_layout\":\"full_node_scalar_potential_after_demag_tangent_solve\","
                        "\"provider_delta_phi_is_coupled_unknown\":false,",
                        provider_delta_phi_full_node_complex.c_str())) {
                    return FrequencyDomainStatus::artifact_error;
                }
            }
            if (!append_format(
                    periodic_airbox_point_json,
                    error_message,
                    "\"requested_magnetic_bc\":\"periodic\","
                    "\"resolved_magnetic_bc\":\"periodic\","
                    "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\","
                    "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\","
                    "\"delta_m_tangent_dof_count\":%llu,"
                    "\"delta_phi_dof_count\":%llu,"
                    "\"demag_contribution\":{\"status\":\"solved\","
                    "\"operator_source\":\"matrix_free_demag_tangent_provider\","
                    "\"dynamic_demag_matrix_form\":\"magnetic_only\","
                    "\"mfem_coupled_block_assembly\":false,"
                    "\"delta_phi_complex\":null,"
                    "%s"
                    "\"h_demag_complex\":%s,"
                    "\"unsupported_reason\":null},",
                    static_cast<unsigned long long>(
                        request.periodic_airbox_delta_m_tangent_dof_count),
                    static_cast<unsigned long long>(request.periodic_airbox_delta_phi_dof_count),
                    provider_phi_fields.c_str(),
                    h_demag_complex.c_str())) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
        if (write_field_payloads) {
            if (write_spatial_field_payloads) {
                if (!append_format(
                    frequency_point_json,
                    error_message,
                    "{\"schema_version\":\"frequency_response_point.v1\","
                    "\"frequency_index\":%llu,"
                    "\"frequency_hz\":%.17g,"
                    "\"angular_frequency_rad_per_s\":%.17g,"
                    "\"m_complex\":%s,"
                    "\"response_amplitude\":%.17g,"
                    "\"response_phase\":%.17g,"
                    "\"phase_rad\":%.17g,"
                    "\"component_response_amplitude\":%s,"
                    "\"component_response_phase\":%s,"
                    "%s"
                    "\"field_payload_path\":\"response/field_payloads.zarr/frequency_%04llu/vector_xyz_complex/0.0.0\","
                    "\"tangent_field_payload_path\":\"response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0\","
                    "\"storage_format\":\"zarr\","
                    "\"zarr_store_path\":\"response/field_payloads.zarr\","
                    "\"zarr_array_path\":\"response/field_payloads.zarr/frequency_%04llu/vector_xyz_complex\","
                    "\"zarr_chunk_path\":\"response/field_payloads.zarr/frequency_%04llu/vector_xyz_complex/0.0.0\","
                    "\"zarr_dtype\":\"<f8\","
                    "\"zarr_shape\":[%llu,3,2],"
                    "\"zarr_chunk_shape\":[%llu,3,2],"
                    "\"zarr_compressor\":null,"
                    "\"compatibility_binary_payload_path\":\"response/field_payloads/frequency_%04llu/vector_xyz.bin\","
                    "\"payload_encoding\":\"f64_interleaved_real_imag_xyz\","
                    "\"tangent_payload_encoding\":\"f64_interleaved_real_imag_tangent\","
                    "\"binary_layout\":\"complex_f64_pairs_little_endian\","
                    "\"value_kind\":\"complex_spatial_vector\","
                    "\"component_basis\":\"global_xyz\","
                    "\"component_count\":3,"
                    "\"components\":[\"x\",\"y\",\"z\"],"
                    "\"complex_pair_count\":%llu,"
                    "\"payload_value_count\":%llu,"
                    "\"tangent_value_kind\":\"complex_tangent_vector\","
                    "\"tangent_component_basis\":\"local_tangent_frame\","
                    "\"tangent_component_count\":2,"
                    "\"tangent_components\":[\"tangent_e1\",\"tangent_e2\"],"
                    "\"tangent_complex_pair_count\":%llu,"
                    "\"tangent_payload_value_count\":%llu,"
                    "\"available_views\":[\"complex\",\"real\",\"imag\",\"abs\",\"amplitude\",\"phase\",\"phase_rotated_real\"],"
                    "\"default_view\":\"phase_rotated_real\","
                    "\"default_phase_rad\":0.0,"
                    "\"susceptibility_tensor\":%s,"
                    "\"susceptibility_tensor_provenance\":%s,"
                    "\"absorbed_power_density\":%.17g,"
                    "\"absorbed_power_density_provenance\":%s,"
                    "\"residual_l2_norm\":%.17g,"
                    "\"relative_residual_l2_norm\":%.17g,"
                    "\"residual_source\":\"%s\","
                    "\"tangent_leakage\":%s,"
                    "\"excitation_provenance\":{\"kind\":\"%s\",\"phase_rad\":%.17g},"
                    "%s"
                    "\"sweep_reuse\":%s}",
                    static_cast<unsigned long long>(frequency_index),
                    request.solve_request.frequencies_hz[frequency_index],
                    angular_frequency_rad_per_s,
                    series.m_complex.c_str(),
                    series.response_amplitude,
                    series.response_phase,
                    series.response_phase,
                    series.component_amplitude.c_str(),
                    series.component_phase.c_str(),
                    periodic_airbox_point_metadata_json.c_str(),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(request.mfem_validation_problem.descriptor.node_count),
                    static_cast<unsigned long long>(request.mfem_validation_problem.descriptor.node_count),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(request.mfem_validation_problem.descriptor.full_dof_count),
                    static_cast<unsigned long long>(
                        request.mfem_validation_problem.descriptor.full_dof_count * 2),
                    static_cast<unsigned long long>(validation_result.response_dof_count),
                    static_cast<unsigned long long>(validation_result.response_dof_count * 2),
                    observables.susceptibility_tensor.c_str(),
                    observables.susceptibility_provenance.c_str(),
                    observables.absorbed_power_density,
                    observables.absorbed_power_density_provenance.c_str(),
                    residual_l2_norm[frequency_index],
                    relative_residual_l2_norm[frequency_index],
                    residual_source,
                    observables.tangent_leakage.c_str(),
                    escape_json_string(resolved_excitation_kind_label(request)).c_str(),
                    excitation_phase_rad,
                    periodic_airbox_point_json.c_str(),
                    sweep_reuse_json)) {
                    return FrequencyDomainStatus::artifact_error;
                }
            } else {
                if (!append_format(
                    frequency_point_json,
                    error_message,
                    "{\"schema_version\":\"frequency_response_point.v1\","
                    "\"frequency_index\":%llu,"
                    "\"frequency_hz\":%.17g,"
                    "\"angular_frequency_rad_per_s\":%.17g,"
                    "\"m_complex\":%s,"
                    "\"response_amplitude\":%.17g,"
                    "\"response_phase\":%.17g,"
                    "\"phase_rad\":%.17g,"
                    "\"component_response_amplitude\":%s,"
                    "\"component_response_phase\":%s,"
                    "%s"
                    "\"field_payload_path\":\"response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0\","
                    "\"storage_format\":\"zarr\","
                    "\"zarr_store_path\":\"response/field_payloads.zarr\","
                    "\"zarr_array_path\":\"response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex\","
                    "\"zarr_chunk_path\":\"response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0\","
                    "\"zarr_dtype\":\"<f8\","
                    "\"zarr_shape\":[%llu,2,2],"
                    "\"zarr_chunk_shape\":[%llu,2,2],"
                    "\"zarr_compressor\":null,"
                    "\"compatibility_binary_payload_path\":\"response/field_payloads/frequency_%04llu/vector.bin\","
                    "\"payload_encoding\":\"f64_interleaved_real_imag_tangent\","
                    "\"binary_layout\":\"complex_f64_pairs_little_endian\","
                    "\"value_kind\":\"complex_tangent_vector\","
                    "\"component_basis\":\"local_tangent_frame\","
                    "\"component_count\":2,"
                    "\"components\":[\"tangent_e1\",\"tangent_e2\"],"
                    "\"complex_pair_count\":%llu,"
                    "\"payload_value_count\":%llu,"
                    "\"available_views\":[\"complex\",\"real\",\"imag\",\"abs\",\"amplitude\",\"phase\",\"phase_rotated_real\"],"
                    "\"default_view\":\"phase_rotated_real\","
                    "\"default_phase_rad\":0.0,"
                    "\"susceptibility_tensor\":%s,"
                    "\"susceptibility_tensor_provenance\":%s,"
                    "\"absorbed_power_density\":%.17g,"
                    "\"absorbed_power_density_provenance\":%s,"
                    "\"residual_l2_norm\":%.17g,"
                    "\"relative_residual_l2_norm\":%.17g,"
                    "\"residual_source\":\"%s\","
                    "\"tangent_leakage\":%s,"
                    "\"excitation_provenance\":{\"kind\":\"%s\",\"phase_rad\":%.17g},"
                    "%s"
                    "\"sweep_reuse\":%s}",
                    static_cast<unsigned long long>(frequency_index),
                    request.solve_request.frequencies_hz[frequency_index],
                    angular_frequency_rad_per_s,
                    series.m_complex.c_str(),
                    series.response_amplitude,
                    series.response_phase,
                    series.response_phase,
                    series.component_amplitude.c_str(),
                    series.component_phase.c_str(),
                    periodic_airbox_point_metadata_json.c_str(),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(validation_result.response_dof_count / 2),
                    static_cast<unsigned long long>(validation_result.response_dof_count / 2),
                    static_cast<unsigned long long>(frequency_index),
                    static_cast<unsigned long long>(validation_result.response_dof_count),
                    static_cast<unsigned long long>(validation_result.response_dof_count * 2),
                    observables.susceptibility_tensor.c_str(),
                    observables.susceptibility_provenance.c_str(),
                    observables.absorbed_power_density,
                    observables.absorbed_power_density_provenance.c_str(),
                    residual_l2_norm[frequency_index],
                    relative_residual_l2_norm[frequency_index],
                    residual_source,
                    observables.tangent_leakage.c_str(),
                    escape_json_string(resolved_excitation_kind_label(request)).c_str(),
                    excitation_phase_rad,
                    periodic_airbox_point_json.c_str(),
                    sweep_reuse_json)) {
                    return FrequencyDomainStatus::artifact_error;
                }
            }
        } else {
            if (!append_format(
                frequency_point_json,
                error_message,
                "{\"schema_version\":\"frequency_response_point.v1\","
                "\"frequency_index\":%llu,"
                "\"frequency_hz\":%.17g,"
                "\"angular_frequency_rad_per_s\":%.17g,"
                "\"m_complex\":%s,"
                "\"response_amplitude\":%.17g,"
                "\"response_phase\":%.17g,"
                "\"phase_rad\":%.17g,"
                "\"component_response_amplitude\":%s,"
                "\"component_response_phase\":%s,"
                "%s"
                "\"field_payload_path\":null,"
                "\"payload_encoding\":\"not_written\","
                "\"binary_layout\":\"none\","
                "\"value_kind\":\"complex_tangent_vector\","
                "\"component_basis\":\"local_tangent_frame\","
                "\"component_count\":2,"
                "\"components\":[\"tangent_e1\",\"tangent_e2\"],"
                "\"complex_pair_count\":%llu,"
                "\"payload_value_count\":0,"
                "\"available_views\":[\"complex\",\"real\",\"imag\",\"abs\",\"amplitude\",\"phase\",\"phase_rotated_real\"],"
                "\"default_view\":\"phase_rotated_real\","
                "\"default_phase_rad\":0.0,"
                "\"susceptibility_tensor\":%s,"
                "\"susceptibility_tensor_provenance\":%s,"
                "\"absorbed_power_density\":%.17g,"
                "\"absorbed_power_density_provenance\":%s,"
                "\"residual_l2_norm\":%.17g,"
                "\"relative_residual_l2_norm\":%.17g,"
                "\"residual_source\":\"%s\","
                "\"tangent_leakage\":%s,"
                "\"excitation_provenance\":{\"kind\":\"%s\",\"phase_rad\":%.17g},"
                "%s"
                "\"sweep_reuse\":%s}",
                static_cast<unsigned long long>(frequency_index),
                request.solve_request.frequencies_hz[frequency_index],
                angular_frequency_rad_per_s,
                series.m_complex.c_str(),
                series.response_amplitude,
                series.response_phase,
                series.response_phase,
                series.component_amplitude.c_str(),
                series.component_phase.c_str(),
                periodic_airbox_point_metadata_json.c_str(),
                static_cast<unsigned long long>(validation_result.response_dof_count),
                observables.susceptibility_tensor.c_str(),
                observables.susceptibility_provenance.c_str(),
                observables.absorbed_power_density,
                observables.absorbed_power_density_provenance.c_str(),
                residual_l2_norm[frequency_index],
                relative_residual_l2_norm[frequency_index],
                residual_source,
                observables.tangent_leakage.c_str(),
                escape_json_string(resolved_excitation_kind_label(request)).c_str(),
                excitation_phase_rad,
                periodic_airbox_point_json.c_str(),
                sweep_reuse_json)) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
        if (!append_moment_residual(frequency_point_json, metrics, request.solve_request,
                                    frequency_index, true, error_message)) {
            return FrequencyDomainStatus::artifact_error;
        }
        status = write_text_artifact(frequency_point, frequency_point_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (!write_field_payloads) {
            continue;
        }
        status = ensure_directory(field_payload_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(zarr_frequency_group_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_zarr_group_artifact(zarr_frequency_group_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(zarr_tangent_array_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_response_zarr_array_artifacts(
            zarr_tangent_array_dir,
            validation_result.response_dof_count / 2,
            2,
            "[\"tangent_e1\",\"tangent_e2\"]",
            "local_tangent_frame",
            "complex_tangent_vector",
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        const std::uint64_t payload_value_count = validation_result.response_dof_count * 2;
        std::vector<double> payload(static_cast<std::size_t>(payload_value_count));
        for (std::uint64_t dof = 0; dof < validation_result.response_dof_count; ++dof) {
            const std::uint64_t response_index = frequency_index * validation_result.response_dof_count + dof;
            payload[dof * 2] = response_real[response_index];
            payload[dof * 2 + 1] = response_imag[response_index];
        }
        status = write_binary_artifact(
            zarr_tangent_chunk,
            payload.data(),
            static_cast<std::size_t>(payload_value_count * sizeof(double)),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_binary_artifact(
            field_payload,
            payload.data(),
            static_cast<std::size_t>(payload_value_count * sizeof(double)),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (write_spatial_field_payloads) {
            status = ensure_directory(zarr_spatial_array_dir, error_message);
            if (status != FrequencyDomainStatus::ok) {
                return status;
            }
            status = write_response_zarr_array_artifacts(
                zarr_spatial_array_dir,
                request.mfem_validation_problem.descriptor.node_count,
                3,
                "[\"x\",\"y\",\"z\"]",
                "global_xyz",
                "complex_spatial_vector",
                error_message);
            if (status != FrequencyDomainStatus::ok) {
                return status;
            }
            const std::uint64_t node_count = request.mfem_validation_problem.descriptor.node_count;
            const std::uint64_t full_dof_count = request.mfem_validation_problem.descriptor.full_dof_count;
            std::vector<double> spatial_real(static_cast<std::size_t>(full_dof_count));
            std::vector<double> spatial_imag(static_cast<std::size_t>(full_dof_count));
            std::vector<double> spatial_payload(static_cast<std::size_t>(full_dof_count * 2));
            lift_tangent_to_full(
                request.mfem_validation_problem.nodes,
                response_real + frequency_index * validation_result.response_dof_count,
                node_count,
                spatial_real.data());
            lift_tangent_to_full(
                request.mfem_validation_problem.nodes,
                response_imag + frequency_index * validation_result.response_dof_count,
                node_count,
                spatial_imag.data());
            for (std::uint64_t dof = 0; dof < full_dof_count; ++dof) {
                spatial_payload[dof * 2] = spatial_real[dof];
                spatial_payload[dof * 2 + 1] = spatial_imag[dof];
            }
            status = write_binary_artifact(
                zarr_spatial_chunk,
                spatial_payload.data(),
                static_cast<std::size_t>(spatial_payload.size() * sizeof(double)),
                error_message);
            if (status != FrequencyDomainStatus::ok) {
                return status;
            }
            status = write_binary_artifact(
                spatial_field_payload,
                spatial_payload.data(),
                static_cast<std::size_t>(spatial_payload.size() * sizeof(double)),
                error_message);
            if (status != FrequencyDomainStatus::ok) {
                return status;
            }
        }
    }
    status = write_owned_response_manifest(request, manifest, manifest_json, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    std::snprintf(manifest_path, sizeof(manifest_path), "%s", manifest);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus write_unavailable_response_artifacts(
    const DrivenFrequencyResponseSolveRequest &request,
    const char *unavailable_reason,
    const char *unsupported_reason,
    ResponseArtifactPath &manifest_path,
    char error_message[128]) noexcept
{
    if (!has_output_directory(request.output_directory)) {
        manifest_path[0] = '\0';
        return FrequencyDomainStatus::ok;
    }
    if (!request.write_partial_artifacts) {
        manifest_path[0] = '\0';
        return FrequencyDomainStatus::ok;
    }

    auto paths = allocate_response_paths<15>(error_message);
    if (!paths) return FrequencyDomainStatus::artifact_error;
    auto &[frequency_domain_dir, response_dir, frequency_points_dir, field_payloads_dir,
           field_payloads_zarr_dir, sweep, sweep_v2, manifest, diagnostics, diagnostics_dir,
           solver_diagnostics, progress, mesh_dir, periodic_pairs, full_frequency_point_path] = *paths;
    if (std::snprintf(frequency_domain_dir, sizeof(frequency_domain_dir), "%s/frequency_domain", request.output_directory) < 0 ||
        std::snprintf(response_dir, sizeof(response_dir), "%s/response", request.output_directory) < 0 ||
        std::snprintf(frequency_points_dir, sizeof(frequency_points_dir), "%s/frequency_points", response_dir) < 0 ||
        std::snprintf(field_payloads_dir, sizeof(field_payloads_dir), "%s/field_payloads", response_dir) < 0 ||
        std::snprintf(field_payloads_zarr_dir, sizeof(field_payloads_zarr_dir), "%s/field_payloads.zarr", response_dir) < 0 ||
        std::snprintf(sweep, sizeof(sweep), "%s/magnetic_response_sweep.v1.json", response_dir) < 0 ||
        std::snprintf(sweep_v2, sizeof(sweep_v2), "%s/magnetic_response_sweep.v2.json", response_dir) < 0 ||
        std::snprintf(manifest, sizeof(manifest), "%s/manifest.v1.json", frequency_domain_dir) < 0 ||
        std::snprintf(diagnostics, sizeof(diagnostics), "%s/diagnostics.v1.json", response_dir) < 0 ||
        std::snprintf(diagnostics_dir, sizeof(diagnostics_dir), "%s/diagnostics", response_dir) < 0 ||
        std::snprintf(solver_diagnostics, sizeof(solver_diagnostics), "%s/solver.v1.json", diagnostics_dir) < 0 ||
        std::snprintf(progress, sizeof(progress), "%s/progress.v1.json", response_dir) < 0 ||
        std::snprintf(mesh_dir, sizeof(mesh_dir), "%s/mesh", request.output_directory) < 0 ||
        std::snprintf(periodic_pairs, sizeof(periodic_pairs), "%s/periodic_pairs.v1.json", mesh_dir) < 0) {
        std::snprintf(error_message, 128, "failed to format unavailable frequency response artifact paths");
        return FrequencyDomainStatus::artifact_error;
    }
    if (std::strlen(frequency_domain_dir) >= sizeof(frequency_domain_dir) - 1 ||
        std::strlen(response_dir) >= sizeof(response_dir) - 1 ||
        std::strlen(frequency_points_dir) >= sizeof(frequency_points_dir) - 1 ||
        std::strlen(field_payloads_dir) >= sizeof(field_payloads_dir) - 1 ||
        std::strlen(field_payloads_zarr_dir) >= sizeof(field_payloads_zarr_dir) - 1 ||
        std::strlen(sweep) >= sizeof(sweep) - 1 ||
        std::strlen(sweep_v2) >= sizeof(sweep_v2) - 1 ||
        std::strlen(manifest) >= sizeof(manifest) - 1 ||
        std::strlen(diagnostics) >= sizeof(diagnostics) - 1 ||
        std::strlen(diagnostics_dir) >= sizeof(diagnostics_dir) - 1 ||
        std::strlen(solver_diagnostics) >= sizeof(solver_diagnostics) - 1 ||
        std::strlen(progress) >= sizeof(progress) - 1 ||
        std::strlen(mesh_dir) >= sizeof(mesh_dir) - 1 ||
        std::strlen(periodic_pairs) >= sizeof(periodic_pairs) - 1) {
        std::snprintf(error_message, 128, "unavailable frequency response artifact path exceeded fixed buffer");
        return FrequencyDomainStatus::artifact_error;
    }

    std::string diagnostics_json;
    std::string progress_json;
    std::string manifest_json;
    std::string periodic_pairs_json;
    std::string sweep_json;
    std::string sweep_v2_json;
    std::string frequency_point_paths_json = "[";
    std::string unsupported_reason_json = "null";
    if (unsupported_reason != nullptr && unsupported_reason[0] != '\0') {
        unsupported_reason_json = "\"";
        unsupported_reason_json += unsupported_reason;
        unsupported_reason_json += "\"";
    }
    const char *requested_execution_lane = execution_lane_to_string(request.execution_lane);
    const bool magnetic_periodic =
        request.magnetic_periodic_constraint_set_count > 0 ||
        request.mfem_validation_problem.static_periodic_node_pair_count > 0;
    const bool floquet_airbox =
        request.requires_floquet_airbox_dynamic_demag;
    const bool magnetostatic_periodic_airbox =
        request.requires_periodic_airbox_dynamic_demag ||
        request.requires_floquet_airbox_dynamic_demag;
    const char *requested_magnetic_bc =
        floquet_airbox ? "floquet" : magnetic_periodic ? "periodic" : "open";
    const char *resolved_magnetic_bc = requested_magnetic_bc;
    const char *periodic_pairs_v1_path_json =
        magnetic_periodic ? "\"mesh/periodic_pairs.v1.json\"" : "null";
    const char *requested_magnetostatic_bc =
        floquet_airbox
            ? "floquet_airbox"
            : magnetostatic_periodic_airbox ? "periodic_airbox_k0" : "open";
    const char *resolved_magnetostatic_bc = requested_magnetostatic_bc;
    const std::uint64_t delta_m_tangent_dof_count =
        request.periodic_airbox_delta_m_tangent_dof_count > 0
            ? request.periodic_airbox_delta_m_tangent_dof_count
            : request.solve_request.operator_request.tangent_dof_count;
    const std::uint64_t delta_phi_dof_count =
        request.periodic_airbox_delta_phi_dof_count;
    const std::uint64_t coupled_complex_dof_count =
        delta_m_tangent_dof_count + delta_phi_dof_count;
    const std::uint64_t written_frequency_point_artifacts =
        magnetostatic_periodic_airbox ? request.solve_request.frequency_count : 0;
    if (!response_point_paths_fit(request.output_directory, written_frequency_point_artifacts,
                                  false, error_message)) {
        return FrequencyDomainStatus::artifact_error;
    }
    const char *partial_artifacts_available =
        written_frequency_point_artifacts > 0 ? "true" : "false";
    const char *lane_classification =
        request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu
            ? "fem_gpu_production"
            : request.execution_lane == DrivenFrequencyResponseExecutionLane::production_cpu
                ? "fem_cpu_production"
                : "fem_validation_unavailable";
    const char *demag_contribution_unsupported_reason =
        "periodic_airbox_missing_demag_provider_or_coupled_block";
    if (request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu &&
        magnetostatic_periodic_airbox) {
        demag_contribution_unsupported_reason =
            "periodic_airbox_gpu_missing_demag_provider";
    }
    if (unsupported_reason != nullptr && unsupported_reason[0] != '\0') {
        demag_contribution_unsupported_reason = unsupported_reason;
    }
    const char *unavailable_dynamic_demag_operator_source =
        floquet_airbox
            ? "unassembled_mfem_floquet_airbox_coupled_block"
            : magnetostatic_periodic_airbox
                ? "unassembled_mfem_periodic_airbox_coupled_block"
                : "none";
    if (magnetic_periodic) {
        const bool has_static_pairs =
            request.mfem_validation_problem.static_periodic_node_pair_count > 0 &&
            request.mfem_validation_problem.static_periodic_node_pairs != nullptr;
        const std::uint64_t static_periodic_pair_count =
            has_static_pairs
                ? request.mfem_validation_problem.static_periodic_node_pair_count
                : 0;
        const bool has_magnetostatic_pairs =
            request.periodic_airbox_magnetostatic_periodic_node_pair_count > 0 &&
            request.periodic_airbox_magnetostatic_periodic_node_pairs != nullptr;
        const std::uint64_t magnetostatic_periodic_pair_count =
            has_magnetostatic_pairs
                ? request.periodic_airbox_magnetostatic_periodic_node_pair_count
                : 0;
        const std::uint64_t concrete_pair_count =
            static_periodic_pair_count + magnetostatic_periodic_pair_count;
        if (!append_format(
                periodic_pairs_json,
                error_message,
                "{\"schema_version\":\"periodic_pairs.v1\","
                "\"source\":\"native_fem_frequency_domain_unavailable\","
                "\"validation_status\":\"unavailable\","
                "\"unsupported_reason\":%s,"
                "\"pair_count\":%llu,"
                "\"paired_node_count\":%llu,"
                "\"unpaired_source_count\":0,"
                "\"unpaired_destination_count\":0,"
                "\"tolerance_m\":0.0,"
                "\"max_translation_residual_m\":0.0,"
                "\"residual_diagnostics\":{\"max_translation_residual_m\":0.0},"
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu,"
                "\"pairs\":[",
                unsupported_reason_json.c_str(),
                static_cast<unsigned long long>(concrete_pair_count),
                static_cast<unsigned long long>(concrete_pair_count * 2),
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count))) {
            return FrequencyDomainStatus::artifact_error;
        }
        bool wrote_periodic_pair = false;
        if (has_static_pairs) {
            for (std::uint64_t pair_index = 0;
                 pair_index < request.mfem_validation_problem.static_periodic_node_pair_count;
                 ++pair_index) {
                const std::uint64_t node_a =
                    request.mfem_validation_problem.static_periodic_node_pairs[pair_index * 2];
                const std::uint64_t node_b =
                    request.mfem_validation_problem.static_periodic_node_pairs[pair_index * 2 + 1];
                if (!append_format(
                        periodic_pairs_json,
                        error_message,
                        "%s{\"pair_id\":\"static-periodic-%04llu\","
                        "\"source_marker\":\"node:%llu\","
                        "\"destination_marker\":\"node:%llu\","
                        "\"node_a\":%llu,"
                        "\"node_b\":%llu,"
                        "\"expected_translation_m\":[0.0,0.0,0.0],"
                        "\"translation_m\":[0.0,0.0,0.0],"
                        "\"paired_node_count\":2,"
                        "\"unpaired_source_count\":0,"
                        "\"unpaired_destination_count\":0,"
                        "\"translation_residual_m\":0.0,"
                        "\"phase_rad\":0.0,"
                        "\"validation_status\":\"unavailable\","
                        "\"unsupported_reason\":%s}",
                        wrote_periodic_pair ? "," : "",
                        static_cast<unsigned long long>(pair_index),
                        static_cast<unsigned long long>(node_a),
                        static_cast<unsigned long long>(node_b),
                        static_cast<unsigned long long>(node_a),
                        static_cast<unsigned long long>(node_b),
                        unsupported_reason_json.c_str())) {
                    return FrequencyDomainStatus::artifact_error;
                }
                wrote_periodic_pair = true;
            }
        }
        if (has_magnetostatic_pairs) {
            for (std::uint64_t pair_index = 0;
                 pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
                 ++pair_index) {
                const std::uint64_t node_a =
                    request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
                const std::uint64_t node_b =
                    request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
                if (!append_format(
                        periodic_pairs_json,
                        error_message,
                        "%s{\"pair_id\":\"magnetostatic-delta-phi-%04llu\","
                        "\"pair_family\":\"magnetostatic_delta_phi\","
                        "\"unknown_family\":\"delta_phi\","
                        "\"source_marker\":\"delta_phi_node:%llu\","
                        "\"destination_marker\":\"delta_phi_node:%llu\","
                        "\"node_a\":%llu,"
                        "\"node_b\":%llu,"
                        "\"expected_translation_m\":[0.0,0.0,0.0],"
                        "\"translation_m\":[0.0,0.0,0.0],"
                        "\"paired_node_count\":2,"
                        "\"unpaired_source_count\":0,"
                        "\"unpaired_destination_count\":0,"
                        "\"translation_residual_m\":0.0,"
                        "\"phase_rad\":0.0,"
                        "\"phase_convention\":\"zero_phase_periodic_airbox_k0\","
                        "\"validation_status\":\"unavailable\","
                        "\"unsupported_reason\":%s}",
                        wrote_periodic_pair ? "," : "",
                        static_cast<unsigned long long>(pair_index),
                        static_cast<unsigned long long>(node_a),
                        static_cast<unsigned long long>(node_b),
                        static_cast<unsigned long long>(node_a),
                        static_cast<unsigned long long>(node_b),
                        unsupported_reason_json.c_str())) {
                    return FrequencyDomainStatus::artifact_error;
                }
                wrote_periodic_pair = true;
            }
        }
        periodic_pairs_json += "]}";
    }
    for (std::uint64_t frequency_index = 0;
         frequency_index < written_frequency_point_artifacts;
         ++frequency_index) {
        char frequency_point_path[96]{};
        const int point_path_written = std::snprintf(
            frequency_point_path,
            sizeof(frequency_point_path),
            "response/frequency_points/frequency_%04llu.json",
            static_cast<unsigned long long>(frequency_index));
        if (point_path_written < 0 ||
            static_cast<std::size_t>(point_path_written) >= sizeof(frequency_point_path) ||
            !append_format(
                frequency_point_paths_json,
                error_message,
                "%s\"%s\"",
                frequency_index == 0 ? "" : ",",
                frequency_point_path)) {
            std::snprintf(error_message, 128, "failed to format unavailable frequency point paths");
            return FrequencyDomainStatus::artifact_error;
        }
    }
    frequency_point_paths_json += "]";
    if (!append_format(
        diagnostics_json,
        error_message,
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"status\":\"unavailable\","
        "\"complete\":false,"
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"solver_kind\":\"production_unavailable\","
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"unavailable\","
        "\"lane_classification\":\"%s\","
        "\"unsupported_reason\":%s,"
        "\"error_message\":\"%s\","
        "\"requested_frequency_count\":%llu,"
        "\"completed_frequency_point_count\":0,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"validation_fallback_used\":false,"
        "\"production_solver_requested\":true,"
        "\"requested_magnetic_bc\":\"%s\","
        "\"resolved_magnetic_bc\":\"%s\","
        "\"requested_magnetostatic_bc\":\"%s\","
        "\"resolved_magnetostatic_bc\":\"%s\","
        "\"magnetic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_constraint_set_count\":%llu,"
        "\"delta_m_tangent_dof_count\":%llu,"
        "\"delta_phi_dof_count\":%llu,"
        "\"magnetostatic_periodic_node_pair_count\":%llu,"
        "\"coupled_complex_dof_count\":%llu,"
        "\"periodic_airbox_coupled_block_solver\":false,"
        "\"mfem_coupled_block_assembly\":false,"
        "\"dynamic_demag_operator_source\":\"%s\","
        "\"production_solver_available\":false}",
        requested_execution_lane,
        lane_classification,
        unsupported_reason_json.c_str(),
        unavailable_reason,
        static_cast<unsigned long long>(request.solve_request.frequency_count),
        static_cast<unsigned long long>(written_frequency_point_artifacts),
        requested_magnetic_bc,
        resolved_magnetic_bc,
        requested_magnetostatic_bc,
        resolved_magnetostatic_bc,
        static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
        static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
        static_cast<unsigned long long>(delta_m_tangent_dof_count),
        static_cast<unsigned long long>(delta_phi_dof_count),
        static_cast<unsigned long long>(
            request.periodic_airbox_magnetostatic_periodic_node_pair_count),
        static_cast<unsigned long long>(coupled_complex_dof_count),
        unavailable_dynamic_demag_operator_source) ||
        !append_sweep_progress_artifact_json(
            progress_json,
            error_message,
            "unavailable",
            false,
            "unavailable",
            request.solve_request.frequency_count,
            0,
            written_frequency_point_artifacts,
            "null",
            written_frequency_point_artifacts > 0,
            "frequency_domain/manifest.v1.json") ||
        !append_format(
        manifest_json,
        error_message,
        "{\"schema_version\":\"frequency_domain_manifest.v1\","
        "\"analysis_family\":\"magnetic_frequency_domain\","
        "\"study_product\":\"driven_response\","
        "\"revision\":\"unavailable-v1\","
        "\"created_at\":\"1970-01-01T00:00:00Z\","
        "\"session_id\":\"native-validation\","
        "\"run_id\":\"native-validation\","
        "\"stage_id\":\"frequency-response-production\","
        "\"stage_kind\":\"frequency_response\","
        "\"status\":\"unavailable\","
        "\"complete\":false,"
        "\"requested_execution\":{\"solve_equation\":\"(i omega B - L) q = f\","
        "\"solve_kind\":\"direct_harmonic_response\","
        "\"study_kind\":\"frequency_response\","
        "\"frequency_count\":%llu,"
        "\"write_response_fields\":%s},"
        "\"resolved_execution\":{\"backend_engine_id\":\"native_fem_mfem\","
        "\"engine\":\"native_fem_mfem_frequency_domain\","
        "\"native_backend\":\"native_mfem_unavailable\","
        "\"reference_or_production\":\"production\","
        "\"solver_library\":\"unavailable\","
        "\"solver_model\":\"production_unavailable\","
        "\"solve_kind\":\"direct_harmonic_response\","
        "\"solver_kind\":\"production_unavailable\","
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"unavailable\","
        "\"lane_classification\":\"%s\","
        "\"production_solver\":true},"
        "\"physics\":{\"analysis_family\":\"frequency_domain\","
        "\"llg_gamma0_si\":%.17g,"
        "\"llg_alpha\":%.17g,"
        "\"phase_convention\":\"%s\","
        "\"frequency_units\":\"Hz\","
        "\"field_units\":\"A_per_m\","
        "\"normalization\":\"linear_response_tangent\","
        "\"spin_wave_bc\":{\"kind\":\"%s\"},"
        "\"requested_spin_wave_bc\":\"%s\","
        "\"resolved_spin_wave_bc\":\"%s\","
        "\"periodic_or_floquet\":%s,"
        "\"requested_magnetic_bc\":\"%s\","
        "\"resolved_magnetic_bc\":\"%s\","
        "\"requested_magnetostatic_bc\":\"%s\","
        "\"resolved_magnetostatic_bc\":\"%s\","
        "\"magnetic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_constraint_set_count\":%llu,"
        "\"delta_m_tangent_dof_count\":%llu,"
        "\"delta_phi_dof_count\":%llu,"
        "\"magnetostatic_periodic_node_pair_count\":%llu,"
        "\"coupled_complex_dof_count\":%llu},"
        "\"artifacts\":{\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\","
        "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\","
        "\"periodic_pairs_v1_path\":%s,"
        "\"response_progress_v1_path\":\"response/progress.v1.json\","
        "\"response_cancel_requested_v1_path\":null,"
        "\"response_map_v1_path\":null,"
        "\"response_map_v2_path\":null,"
        "\"frequency_point_paths\":%s},"
        "\"resources\":{\"response_progress_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/progress.v1\","
        "\"response_diagnostics_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/diagnostics/solver.v1\","
        "\"response_cancel_requested_resource_key\":null,"
        "\"response_map_resource_key\":null,"
        "\"response_field_resources\":[]},"
        "\"diagnostics\":{\"requested_frequency_count\":%llu,"
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"unavailable\","
        "\"unsupported_reason\":%s,"
        "\"validation_fallback_used\":false,"
        "\"periodic_airbox_coupled_block_solver\":false,"
        "\"mfem_coupled_block_assembly\":false,"
        "\"dynamic_demag_operator_source\":\"%s\","
        "\"completed_frequency_point_count\":0,"
        "\"written_frequency_point_artifacts\":%llu},"
        "\"capabilities\":{\"validation_solver_available\":true,"
        "\"production_solver_available\":false,"
        "\"production_native_solver_available\":false,"
        "\"validation_artifact\":false,"
        "\"dynamic_demag_k_available\":false,"
        "\"floquet_response_available\":false,"
        "\"gpu_available\":false}}",
        static_cast<unsigned long long>(request.solve_request.frequency_count),
        request.solve_request.write_response_fields ? "true" : "false",
        requested_execution_lane,
        lane_classification,
        request.solve_request.operator_request.gamma0,
        request.solve_request.operator_request.alpha,
        phase_convention_to_string(request.phase_convention),
        requested_magnetic_bc,
        requested_magnetic_bc,
        resolved_magnetic_bc,
        magnetic_periodic ? "true" : "false",
        requested_magnetic_bc,
        resolved_magnetic_bc,
        requested_magnetostatic_bc,
        resolved_magnetostatic_bc,
        static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
        static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
        static_cast<unsigned long long>(delta_m_tangent_dof_count),
        static_cast<unsigned long long>(delta_phi_dof_count),
        static_cast<unsigned long long>(
            request.periodic_airbox_magnetostatic_periodic_node_pair_count),
        static_cast<unsigned long long>(coupled_complex_dof_count),
        periodic_pairs_v1_path_json,
        frequency_point_paths_json.c_str(),
        static_cast<unsigned long long>(request.solve_request.frequency_count),
        requested_execution_lane,
        unsupported_reason_json.c_str(),
        unavailable_dynamic_demag_operator_source,
        static_cast<unsigned long long>(written_frequency_point_artifacts))) {
        return FrequencyDomainStatus::artifact_error;
    }

    FrequencyDomainStatus status = ensure_directory(request.output_directory, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(frequency_domain_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(response_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    if (magnetic_periodic) {
        if (!annotate_periodic_pairs_artifact_hash(periodic_pairs_json, error_message)) {
            return FrequencyDomainStatus::artifact_error;
        }
        status = ensure_directory(mesh_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_text_artifact(periodic_pairs, periodic_pairs_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }
    if (written_frequency_point_artifacts > 0) {
        status = ensure_directory(frequency_points_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }
    status = ensure_directory(diagnostics_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(diagnostics, diagnostics_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(solver_diagnostics, diagnostics_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(progress, progress_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_owned_response_manifest(request, manifest, manifest_json, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    for (std::uint64_t frequency_index = 0;
         frequency_index < written_frequency_point_artifacts;
         ++frequency_index) {
        const int point_path_written = std::snprintf(
            full_frequency_point_path,
            sizeof(full_frequency_point_path),
            "%s/frequency_%04llu.json",
            frequency_points_dir,
            static_cast<unsigned long long>(frequency_index));
        if (point_path_written < 0 ||
            static_cast<std::size_t>(point_path_written) > kMaxResponsePathBytes) {
            std::snprintf(error_message, 128, "failed to format unavailable frequency point artifact path");
            return FrequencyDomainStatus::artifact_error;
        }
        std::string frequency_point_json;
        if (!append_format(
                frequency_point_json,
                error_message,
                "{\"schema_version\":\"frequency_domain_point.v1\","
                "\"frequency_index\":%llu,"
                "\"frequency_hz\":%.17g,"
                "\"status\":\"unavailable\","
                "\"complete\":false,"
                "\"requested_magnetic_bc\":\"%s\","
                "\"resolved_magnetic_bc\":\"%s\","
                "\"requested_magnetostatic_bc\":\"%s\","
                "\"resolved_magnetostatic_bc\":\"%s\","
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"coupled_complex_dof_count\":%llu,"
                "\"m_complex\":null,"
                "\"demag_contribution\":{\"status\":\"unavailable\","
                "\"delta_phi_complex\":null,"
                "\"h_demag_complex\":null,"
                "\"energy_density\":null,"
                "\"operator_source\":\"%s\","
                "\"mfem_coupled_block_assembly\":false,"
                "\"unsupported_reason\":\"%s\"}}",
                static_cast<unsigned long long>(frequency_index),
                request.solve_request.frequencies_hz[frequency_index],
                requested_magnetic_bc,
                resolved_magnetic_bc,
                requested_magnetostatic_bc,
                resolved_magnetostatic_bc,
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(delta_phi_dof_count),
                static_cast<unsigned long long>(coupled_complex_dof_count),
                unavailable_dynamic_demag_operator_source,
                demag_contribution_unsupported_reason)) {
            return FrequencyDomainStatus::artifact_error;
        }
        status = write_text_artifact(full_frequency_point_path, frequency_point_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }
    std::snprintf(manifest_path, sizeof(manifest_path), "%s", manifest);
    return FrequencyDomainStatus::ok;
}

bool append_complex_response_array(
    std::string &out,
    char error_message[128],
    const double *response_real,
    const double *response_imag,
    std::uint64_t offset,
    std::uint64_t count) noexcept
{
    if (!append_format(out, error_message, "[")) {
        return false;
    }
    for (std::uint64_t index = 0; index < count; ++index) {
        if (!append_format(
                out,
                error_message,
                "%s[%.17g,%.17g]",
                index == 0 ? "" : ",",
                response_real[offset + index],
                response_imag[offset + index])) {
            return false;
        }
    }
    return append_format(out, error_message, "]");
}

FrequencyDomainStatus write_periodic_airbox_coupled_block_artifacts(
    const DrivenFrequencyResponseSolveRequest &request,
    const DenseDrivenResponseValidationResult &validation_result,
    const PeriodicAirboxPhiGaugeDiagnostics &phi_gauge_diagnostics,
    const char *revision,
    const char *solver_kind,
    const char *solver_model,
    const char *frequency_point_solver_model,
    const char *operator_source,
    const char *run_status,
    bool complete,
    const char *extra_diagnostics_json,
    const double *response_real,
    const double *response_imag,
    const double *h_demag_real,
    const double *h_demag_imag,
    const double *residual_l2_norm,
    const double *relative_residual_l2_norm,
    ResponseArtifactPath &manifest_path,
    char error_message[128]) noexcept
{
    if (!has_output_directory(request.output_directory)) {
        manifest_path[0] = '\0';
        return FrequencyDomainStatus::ok;
    }

    if (!response_point_paths_fit(request.output_directory, validation_result.completed_frequency_count,
                                  request.solve_request.write_response_fields, error_message)) {
        return FrequencyDomainStatus::artifact_error;
    }
    auto paths = allocate_response_paths<22>(error_message);
    if (!paths) return FrequencyDomainStatus::artifact_error;
    auto &[frequency_domain_dir, response_dir, frequency_points_dir, field_payloads_dir,
           field_payloads_zarr_dir, sweep, sweep_v2, manifest, diagnostics_dir, solver_diagnostics,
           progress, mesh_dir, periodic_pairs, full_frequency_point_path, field_payload_dir,
           zarr_frequency_group_dir, zarr_tangent_array_dir, zarr_spatial_array_dir,
           zarr_tangent_chunk, zarr_spatial_chunk, field_payload, spatial_field_payload] = *paths;
    if (std::snprintf(frequency_domain_dir, sizeof(frequency_domain_dir), "%s/frequency_domain", request.output_directory) < 0 ||
        std::snprintf(response_dir, sizeof(response_dir), "%s/response", request.output_directory) < 0 ||
        std::snprintf(frequency_points_dir, sizeof(frequency_points_dir), "%s/frequency_points", response_dir) < 0 ||
        std::snprintf(field_payloads_dir, sizeof(field_payloads_dir), "%s/field_payloads", response_dir) < 0 ||
        std::snprintf(field_payloads_zarr_dir, sizeof(field_payloads_zarr_dir), "%s/field_payloads.zarr", response_dir) < 0 ||
        std::snprintf(sweep, sizeof(sweep), "%s/magnetic_response_sweep.v1.json", response_dir) < 0 ||
        std::snprintf(sweep_v2, sizeof(sweep_v2), "%s/magnetic_response_sweep.v2.json", response_dir) < 0 ||
        std::snprintf(manifest, sizeof(manifest), "%s/manifest.v1.json", frequency_domain_dir) < 0 ||
        std::snprintf(diagnostics_dir, sizeof(diagnostics_dir), "%s/diagnostics", response_dir) < 0 ||
        std::snprintf(solver_diagnostics, sizeof(solver_diagnostics), "%s/solver.v1.json", diagnostics_dir) < 0 ||
        std::snprintf(progress, sizeof(progress), "%s/progress.v1.json", response_dir) < 0 ||
        std::snprintf(mesh_dir, sizeof(mesh_dir), "%s/mesh", request.output_directory) < 0 ||
        std::snprintf(periodic_pairs, sizeof(periodic_pairs), "%s/periodic_pairs.v1.json", mesh_dir) < 0) {
        std::snprintf(error_message, 128, "failed to format periodic-airbox coupled block artifact paths");
        return FrequencyDomainStatus::artifact_error;
    }
    if (std::strlen(frequency_domain_dir) >= sizeof(frequency_domain_dir) - 1 ||
        std::strlen(response_dir) >= sizeof(response_dir) - 1 ||
        std::strlen(frequency_points_dir) >= sizeof(frequency_points_dir) - 1 ||
        std::strlen(field_payloads_dir) >= sizeof(field_payloads_dir) - 1 ||
        std::strlen(field_payloads_zarr_dir) >= sizeof(field_payloads_zarr_dir) - 1 ||
        std::strlen(sweep) >= sizeof(sweep) - 1 ||
        std::strlen(sweep_v2) >= sizeof(sweep_v2) - 1 ||
        std::strlen(manifest) >= sizeof(manifest) - 1 ||
        std::strlen(diagnostics_dir) >= sizeof(diagnostics_dir) - 1 ||
        std::strlen(solver_diagnostics) >= sizeof(solver_diagnostics) - 1 ||
        std::strlen(progress) >= sizeof(progress) - 1 ||
        std::strlen(mesh_dir) >= sizeof(mesh_dir) - 1 ||
        std::strlen(periodic_pairs) >= sizeof(periodic_pairs) - 1) {
        std::snprintf(error_message, 128, "periodic-airbox coupled block artifact path exceeded fixed buffer");
        return FrequencyDomainStatus::artifact_error;
    }

    const std::uint64_t delta_m_tangent_dof_count =
        request.periodic_airbox_delta_m_tangent_dof_count;
    const std::uint64_t delta_phi_dof_count =
        request.periodic_airbox_delta_phi_dof_count;
    const std::uint64_t coupled_complex_dof_count =
        delta_m_tangent_dof_count + delta_phi_dof_count;
    const char *dynamic_demag_matrix_form = "schur_phi_consistency_provider";
    std::string frequency_point_paths_json = "[";
    for (std::uint64_t frequency_index = 0;
         frequency_index < validation_result.completed_frequency_count;
         ++frequency_index) {
        char frequency_point_path[96]{};
        const int point_path_written = std::snprintf(
            frequency_point_path,
            sizeof(frequency_point_path),
            "response/frequency_points/frequency_%04llu.json",
            static_cast<unsigned long long>(frequency_index));
        if (point_path_written < 0 ||
            static_cast<std::size_t>(point_path_written) >= sizeof(frequency_point_path) ||
            !append_format(
                frequency_point_paths_json,
                error_message,
                "%s\"%s\"",
                frequency_index == 0 ? "" : ",",
                frequency_point_path)) {
            std::snprintf(error_message, 128, "failed to format periodic-airbox coupled block frequency point paths");
            return FrequencyDomainStatus::artifact_error;
        }
    }
    frequency_point_paths_json += "]";

    std::string diagnostics_json;
    std::string progress_json;
    std::string manifest_json;
    std::string periodic_pairs_json;
    std::string sweep_json;
    std::string sweep_v2_json;
    const bool has_magnetostatic_pairs =
        request.periodic_airbox_magnetostatic_periodic_node_pair_count > 0 &&
        request.periodic_airbox_magnetostatic_periodic_node_pairs != nullptr;
    const std::uint64_t magnetostatic_periodic_pair_count =
        has_magnetostatic_pairs
            ? request.periodic_airbox_magnetostatic_periodic_node_pair_count
            : 0;
    const bool floquet_airbox =
        request.requires_floquet_airbox_dynamic_demag;
    const char *spin_wave_bc = floquet_airbox ? "floquet" : "periodic";
    const char *magnetic_bc = floquet_airbox ? "floquet" : "periodic";
    const char *magnetostatic_bc = floquet_airbox
        ? "floquet_airbox"
        : "periodic_airbox_k0";
    const char *periodic_pair_phase_convention = floquet_airbox
        ? "exp_minus_i_k_dot_delta_r"
        : "zero_phase_periodic_airbox_k0";
    const char *delta_phi_flux_validation_status =
        phi_gauge_diagnostics.delta_phi_flux_validation_status;
    const char *delta_phi_flux_validation_reason =
        phi_gauge_diagnostics.delta_phi_flux_validation_reason;
    const std::string domain_mesh_mode_field = domain_mesh_mode_json_field(request);
    const std::string coupled_block_norms_json =
        coupled_block_norms_diagnostics_json(validation_result, error_message);
    const char *artifact_status =
        run_status != nullptr && run_status[0] != '\0' ? run_status : "ok";
    if (complete && std::strcmp(artifact_status, "ok") == 0) {
        artifact_status = "ready";
    }
    const char *progress_state = complete ? "completed" : artifact_status;
    const bool partial_artifacts_available =
        !complete || validation_result.completed_frequency_count > 0;
    const bool solve_error_artifact =
        !complete && std::strcmp(artifact_status, "solve_error") == 0;
    char current_frequency_hz_json[64]{};
    if (request.solve_request.frequencies_hz != nullptr &&
        request.solve_request.frequency_count > 0 &&
        (validation_result.completed_frequency_count > 0 || solve_error_artifact)) {
        const std::uint64_t max_index = request.solve_request.frequency_count - 1;
        const std::uint64_t requested_index =
            solve_error_artifact
                ? validation_result.completed_frequency_count
                : validation_result.completed_frequency_count - 1;
        const std::uint64_t frequency_index =
            requested_index < max_index ? requested_index : max_index;
        std::snprintf(
            current_frequency_hz_json,
            sizeof(current_frequency_hz_json),
            "%.17g",
            request.solve_request.frequencies_hz[frequency_index]);
    } else {
        std::snprintf(current_frequency_hz_json, sizeof(current_frequency_hz_json), "null");
    }
    const char *extra_diagnostics =
        extra_diagnostics_json != nullptr ? extra_diagnostics_json : "";
    const DrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem &coupled_problem =
        request.periodic_airbox_coupled_block_problem;
    const bool write_field_payloads = request.solve_request.write_response_fields;
    const bool write_spatial_field_payloads =
        write_field_payloads &&
        request.mfem_validation_problem.nodes != nullptr &&
        request.mfem_validation_problem.descriptor.node_count > 0 &&
        request.mfem_validation_problem.descriptor.tangent_dof_count ==
            delta_m_tangent_dof_count &&
        request.mfem_validation_problem.descriptor.tangent_dof_count ==
            request.mfem_validation_problem.descriptor.node_count * 2 &&
        request.mfem_validation_problem.descriptor.full_dof_count ==
            request.mfem_validation_problem.descriptor.node_count * 3;
    const double excitation_phase_rad = drive_global_phase_rad(
        coupled_problem.drive_real,
        coupled_problem.drive_imag,
        delta_m_tangent_dof_count);
    const bool production_gpu =
        request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu;
    const char *uses_gpu_poisson =
        frequency_response_uses_gpu_poisson_json(production_gpu, &request);
    const char *demag_operator_mode =
        frequency_response_demag_operator_mode(production_gpu, &request);
    const char *hypre_execution_policy =
        frequency_response_hypre_execution_policy(production_gpu, &request);
    const char *demag_provider_residency =
        frequency_response_demag_provider_residency(production_gpu, &request);
    const char *requested_execution_lane = execution_lane_to_string(request.execution_lane);
    const bool direct_cudss_solver =
        solver_kind != nullptr &&
        (std::strcmp(solver_kind, "gpu_sparse_direct_cudss") == 0 ||
         std::strcmp(solver_kind, "periodic_airbox_gpu_cudss_direct") == 0);
    const char *residual_source =
        direct_cudss_solver ? "gpu_sparse_direct_cudss" : "matrix_free_gmres";
    const char *sweep_solver_model =
        direct_cudss_solver ? "gpu_sparse_direct_cudss" : "matrix_free_gmres";
    const char *sweep_matrix_layout =
        direct_cudss_solver ? "assembled_sparse_csr_complex" : "matrix_free_block_real";
    const char *assembled_solver_flag = direct_cudss_solver ? "true" : "false";
    const char *matrix_free_flag = direct_cudss_solver ? "false" : "true";
    const char *krylov_solver_name = direct_cudss_solver ? "none" : "gmres";
    const char *coupled_assembly_flag = direct_cudss_solver ? "true" : "false";
    const char *resolved_execution_solver_model =
        solver_model != nullptr && solver_model[0] != '\0'
            ? solver_model
            : "matrix_free_gmres";
    const char *lane_classification =
        production_gpu ? "fem_gpu_production" : "fem_cpu_production";
    const char *engine =
        production_gpu
            ? "native_fem_mfem_frequency_domain_gpu"
            : "native_fem_mfem_frequency_domain_cpu";
    const char *native_backend =
        direct_cudss_solver ? "native_mfem_gpu_cudss_direct" : "native_mfem_matrix_free";
    const char *solver_library = direct_cudss_solver ? "nvidia_cudss" : "native_gmres";
    const char *preconditioner_kind =
        validation_result.krylov_preconditioner[0] != '\0'
            ? validation_result.krylov_preconditioner
            : "none";
    const char *preconditioner_setup =
        validation_result.right_preconditioner_applied ? "ok" : "not_configured";
    const std::string gmres_history_json =
        gmres_relative_residual_history_json(validation_result, error_message);
    const std::string demag_tangent_linearity_json =
        demag_tangent_linearity_diagnostics_json(validation_result, error_message);
    std::string field_payload_resources_json = "[";
    std::string sweep_v2_point_paths_json = "[";
    std::string sweep_v2_payload_paths_json = "[";
    std::string points_json = "[";
    std::vector<std::string> frequency_point_jsons;
    frequency_point_jsons.reserve(
        static_cast<std::size_t>(validation_result.completed_frequency_count));
    for (std::uint64_t frequency_index = 0;
         frequency_index < validation_result.completed_frequency_count;
         ++frequency_index) {
        char frequency_point_path[96]{};
        char field_payload_path[96]{};
        char tangent_field_payload_path[96]{};
        char field_payload_path_json[128]{};
        char tangent_field_payload_path_json[128]{};
        char compatibility_field_payload_path_json[128]{};
        char storage_metadata_json[512]{};
        char sweep_reuse_json[256]{};
        const int point_path_written = std::snprintf(
            frequency_point_path,
            sizeof(frequency_point_path),
            "response/frequency_points/frequency_%04llu.json",
            static_cast<unsigned long long>(frequency_index));
        int payload_path_written = 0;
        int tangent_payload_path_written = 0;
        int payload_path_json_written =
            std::snprintf(field_payload_path_json, sizeof(field_payload_path_json), "null");
        int tangent_payload_path_json_written =
            std::snprintf(tangent_field_payload_path_json, sizeof(tangent_field_payload_path_json), "null");
        int compatibility_payload_path_json_written =
            std::snprintf(compatibility_field_payload_path_json, sizeof(compatibility_field_payload_path_json), "null");
        int storage_metadata_written =
            std::snprintf(storage_metadata_json, sizeof(storage_metadata_json), "\"storage_format\":null");
        if (write_field_payloads) {
            payload_path_written = std::snprintf(
                field_payload_path,
                sizeof(field_payload_path),
                write_spatial_field_payloads ?
                    "response/field_payloads.zarr/frequency_%04llu/vector_xyz_complex/0.0.0" :
                    "response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0",
                static_cast<unsigned long long>(frequency_index));
            if (payload_path_written >= 0 &&
                static_cast<std::size_t>(payload_path_written) < sizeof(field_payload_path)) {
                payload_path_json_written = std::snprintf(
                    field_payload_path_json,
                    sizeof(field_payload_path_json),
                    "\"%s\"",
                    field_payload_path);
            }
            tangent_payload_path_written = std::snprintf(
                tangent_field_payload_path,
                sizeof(tangent_field_payload_path),
                "response/field_payloads.zarr/frequency_%04llu/vector_tangent_complex/0.0.0",
                static_cast<unsigned long long>(frequency_index));
            if (tangent_payload_path_written >= 0 &&
                static_cast<std::size_t>(tangent_payload_path_written) < sizeof(tangent_field_payload_path)) {
                tangent_payload_path_json_written = std::snprintf(
                    tangent_field_payload_path_json,
                    sizeof(tangent_field_payload_path_json),
                    "\"%s\"",
                    tangent_field_payload_path);
            }
            compatibility_payload_path_json_written = std::snprintf(
                compatibility_field_payload_path_json,
                sizeof(compatibility_field_payload_path_json),
                write_spatial_field_payloads ?
                    "\"response/field_payloads/frequency_%04llu/vector_xyz.bin\"" :
                    "\"response/field_payloads/frequency_%04llu/vector.bin\"",
                static_cast<unsigned long long>(frequency_index));
            storage_metadata_written = std::snprintf(
                storage_metadata_json,
                sizeof(storage_metadata_json),
                "\"storage_format\":\"zarr\","
                "\"zarr_store_path\":\"response/field_payloads.zarr\","
                "\"zarr_array_path\":\"response/field_payloads.zarr/frequency_%04llu/%s\","
                "\"zarr_chunk_path\":%s,"
                "\"zarr_dtype\":\"<f8\","
                "\"zarr_shape\":[%llu,%u,2],"
                "\"zarr_chunk_shape\":[%llu,%u,2],"
                "\"zarr_compressor\":null,"
                "\"compatibility_binary_payload_path\":%s",
                static_cast<unsigned long long>(frequency_index),
                write_spatial_field_payloads ? "vector_xyz_complex" : "vector_tangent_complex",
                field_payload_path_json,
                static_cast<unsigned long long>(
                    write_spatial_field_payloads
                        ? request.mfem_validation_problem.descriptor.node_count
                        : delta_m_tangent_dof_count / 2),
                write_spatial_field_payloads ? 3u : 2u,
                static_cast<unsigned long long>(
                    write_spatial_field_payloads
                        ? request.mfem_validation_problem.descriptor.node_count
                        : delta_m_tangent_dof_count / 2),
                write_spatial_field_payloads ? 3u : 2u,
                compatibility_field_payload_path_json);
        }
        const int sweep_reuse_written =
            frequency_index == 0 ?
                std::snprintf(
                    sweep_reuse_json,
                    sizeof(sweep_reuse_json),
                    "{\"operator_template_reused\":true,\"warm_start\":null}") :
                std::snprintf(
                    sweep_reuse_json,
                    sizeof(sweep_reuse_json),
                    "{\"operator_template_reused\":true,"
                    "\"warm_start\":{\"kind\":\"previous_frequency_response\","
                    "\"source_frequency_rad_per_s\":%.17g,"
                    "\"residual_l2_norm\":null,"
                    "\"relative_residual_l2_norm\":null}}",
                    request.solve_request.frequencies_hz[frequency_index - 1] *
                        6.28318530717958647692);
        if (point_path_written < 0 ||
            static_cast<std::size_t>(point_path_written) >= sizeof(frequency_point_path) ||
            payload_path_json_written < 0 ||
            static_cast<std::size_t>(payload_path_json_written) >= sizeof(field_payload_path_json) ||
            tangent_payload_path_json_written < 0 ||
            static_cast<std::size_t>(tangent_payload_path_json_written) >= sizeof(tangent_field_payload_path_json) ||
            compatibility_payload_path_json_written < 0 ||
            static_cast<std::size_t>(compatibility_payload_path_json_written) >= sizeof(compatibility_field_payload_path_json) ||
            storage_metadata_written < 0 ||
            static_cast<std::size_t>(storage_metadata_written) >= sizeof(storage_metadata_json) ||
            sweep_reuse_written < 0 ||
            static_cast<std::size_t>(sweep_reuse_written) >= sizeof(sweep_reuse_json) ||
            (write_field_payloads &&
                (payload_path_written < 0 ||
                    static_cast<std::size_t>(payload_path_written) >= sizeof(field_payload_path) ||
                    tangent_payload_path_written < 0 ||
                    static_cast<std::size_t>(tangent_payload_path_written) >= sizeof(tangent_field_payload_path)))) {
            std::snprintf(error_message, 128, "failed to format periodic-airbox coupled block sweep paths");
            return FrequencyDomainStatus::artifact_error;
        }

        const std::uint64_t response_offset =
            frequency_index * coupled_complex_dof_count;
        const double angular_frequency_rad_per_s =
            request.solve_request.frequencies_hz[frequency_index] * 6.28318530717958647692;
        ResponsePointSeriesJson series{};
        if (!build_response_point_series_json(
                response_real + response_offset,
                response_imag + response_offset,
                delta_m_tangent_dof_count,
                series,
                error_message)) {
            return FrequencyDomainStatus::artifact_error;
        }
        const ResponsePointObservableJson observables =
            build_response_point_observable_json(
                response_real + response_offset,
                response_imag + response_offset,
                coupled_problem.drive_real,
                coupled_problem.drive_imag,
                delta_m_tangent_dof_count,
                angular_frequency_rad_per_s,
                request.mfem_validation_problem.observable_ms_field,
                request.mfem_validation_problem.observable_ms_field_len,
                request.mfem_validation_problem.observable_uniform_ms,
                request.phase_convention,
                request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
                    ? request.linearization_physics
                    : nullptr);
        if (observables.susceptibility_tensor.empty()) {
            std::snprintf(error_message, 128, "invalid periodic-airbox RF field norm or magnetic measure");
            return FrequencyDomainStatus::artifact_error;
        }
        std::string delta_phi_complex;
        if (!append_complex_response_array(
                delta_phi_complex,
                error_message,
                response_real,
                response_imag,
                response_offset + delta_m_tangent_dof_count,
                delta_phi_dof_count)) {
            return FrequencyDomainStatus::artifact_error;
        }
        std::string h_demag_complex = "null";
        if (h_demag_real != nullptr && h_demag_imag != nullptr) {
            h_demag_complex.clear();
            if (!append_complex_response_array(
                    h_demag_complex,
                    error_message,
                    h_demag_real,
                    h_demag_imag,
                    frequency_index * delta_m_tangent_dof_count,
                    delta_m_tangent_dof_count)) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
        std::string coupled_demag_json;
        if (!append_format(
                coupled_demag_json,
                error_message,
                "\"requested_magnetic_bc\":\"%s\","
                "\"resolved_magnetic_bc\":\"%s\","
                "\"requested_magnetostatic_bc\":\"%s\","
                "\"resolved_magnetostatic_bc\":\"%s\","
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"coupled_complex_dof_count\":%llu,"
                "\"demag_contribution\":{\"status\":\"solved\","
                "\"solver_model\":\"%s\","
                "\"operator_source\":\"%s\","
                "\"uses_gpu_poisson\":%s,"
                "\"demag_operator_mode\":\"%s\","
                "\"hypre_execution_policy\":\"%s\","
                "\"demag_provider_residency\":\"%s\","
                "\"dynamic_demag_matrix_form\":\"%s\","
                "\"mfem_coupled_block_assembly\":%s,"
                "\"phi_nullspace_detected\":%s,"
                "\"phi_gauge_policy\":\"%s\","
                "\"phi_gauge_constraint_applied\":%s,"
                "\"delta_phi_phase_validation_status\":\"%s\","
                "\"delta_phi_phase_max_residual\":%.17g,"
                "\"delta_phi_seam_validation_status\":\"%s\","
                "\"delta_phi_seam_max_after_offset\":%.17g,"
                "\"delta_phi_seam_best_constant_offset_real\":%.17g,"
                "\"delta_phi_seam_best_constant_offset_imag\":%.17g,"
                "\"h_demag_seam_validation_status\":\"%s\","
                "\"h_demag_seam_validation_reason\":\"%s\","
                "\"h_demag_seam_max_tangent_mismatch\":%.17g,"
                "\"delta_phi_flux_validation_status\":\"%s\","
                "\"delta_phi_flux_validation_reason\":\"%s\","
                "\"delta_phi_complex\":%s,"
                "\"h_demag_complex\":%s,"
                "\"energy_density\":null,"
                "\"unsupported_reason\":null},",
                magnetic_bc,
                magnetic_bc,
                magnetostatic_bc,
                magnetostatic_bc,
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(delta_phi_dof_count),
                static_cast<unsigned long long>(coupled_complex_dof_count),
                frequency_point_solver_model,
                operator_source,
                uses_gpu_poisson,
                demag_operator_mode,
                hypre_execution_policy,
                demag_provider_residency,
                dynamic_demag_matrix_form,
                coupled_assembly_flag,
                phi_gauge_diagnostics.phi_nullspace_detected ? "true" : "false",
                phi_gauge_diagnostics.phi_gauge_policy,
                phi_gauge_diagnostics.phi_gauge_constraint_applied ? "true" : "false",
                phi_gauge_diagnostics.delta_phi_phase_validation_status,
                phi_gauge_diagnostics.delta_phi_phase_max_residual,
                phi_gauge_diagnostics.delta_phi_seam_validation_status,
                phi_gauge_diagnostics.delta_phi_seam_max_after_offset,
                phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_real,
                phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_imag,
                phi_gauge_diagnostics.h_demag_seam_validation_status,
                phi_gauge_diagnostics.h_demag_seam_validation_reason,
                phi_gauge_diagnostics.h_demag_seam_max_tangent_mismatch,
                delta_phi_flux_validation_status,
                delta_phi_flux_validation_reason,
                delta_phi_complex.c_str(),
                h_demag_complex.c_str())) {
            return FrequencyDomainStatus::artifact_error;
        }
        if (!append_format(
                points_json,
                error_message,
                "%s{\"frequency_index\":%llu,"
                "\"frequency_point_artifact_path\":\"%s\","
                "\"response_field_payload_path\":%s,"
                "\"response_tangent_field_payload_path\":%s,"
                "%s,"
                "\"frequency_hz\":%.17g,"
                "\"angular_frequency_rad_per_s\":%.17g,"
                "\"m_complex\":%s,"
                "\"response_amplitude\":%.17g,"
                "\"response_phase\":%.17g,"
                "\"phase_rad\":%.17g,"
                "\"component_response_amplitude\":%s,"
                "\"component_response_phase\":%s,"
                "%s"
                "\"susceptibility_tensor\":%s,"
                "\"susceptibility_tensor_provenance\":%s,"
                "\"absorbed_power_density\":%.17g,"
                "\"absorbed_power_density_provenance\":%s,"
                "\"residual_l2_norm\":%.17g,"
                "\"relative_residual_l2_norm\":%.17g,"
                "\"residual_source\":\"%s\","
                "\"tangent_leakage\":%s,"
                "\"excitation_provenance\":{\"kind\":\"%s\",\"phase_rad\":%.17g},"
                "\"sweep_reuse\":%s}",
                frequency_index == 0 ? "" : ",",
                static_cast<unsigned long long>(frequency_index),
                frequency_point_path,
                field_payload_path_json,
                tangent_field_payload_path_json,
                storage_metadata_json,
                request.solve_request.frequencies_hz[frequency_index],
                angular_frequency_rad_per_s,
                series.m_complex.c_str(),
                series.response_amplitude,
                series.response_phase,
                series.response_phase,
                series.component_amplitude.c_str(),
                series.component_phase.c_str(),
                coupled_demag_json.c_str(),
                observables.susceptibility_tensor.c_str(),
                observables.susceptibility_provenance.c_str(),
                observables.absorbed_power_density,
                observables.absorbed_power_density_provenance.c_str(),
                residual_l2_norm[frequency_index],
                relative_residual_l2_norm[frequency_index],
                residual_source,
                observables.tangent_leakage.c_str(),
                escape_json_string(resolved_excitation_kind_label(request)).c_str(),
                excitation_phase_rad,
                sweep_reuse_json)) {
            return FrequencyDomainStatus::artifact_error;
        }
        std::string frequency_point_json;
        const char *field_payload_key =
            write_field_payloads ? "\"field_payload_path\":%s," : "\"field_payload_path\":null,";
        if (!append_format(
                frequency_point_json,
                error_message,
                "{\"schema_version\":\"frequency_response_point.v1\","
                "\"frequency_index\":%llu,"
                "\"frequency_hz\":%.17g,"
                "\"status\":\"ok\","
                "\"complete\":true,"
                "\"angular_frequency_rad_per_s\":%.17g,"
                "\"m_complex\":%s,"
                "\"response_amplitude\":%.17g,"
                "\"response_phase\":%.17g,"
                "\"phase_rad\":%.17g,"
                "\"component_response_amplitude\":%s,"
                "\"component_response_phase\":%s,"
                "%s"
                "\"susceptibility_tensor\":%s,"
                "\"susceptibility_tensor_provenance\":%s,"
                "\"absorbed_power_density\":%.17g,"
                "\"absorbed_power_density_provenance\":%s,"
                "\"residual_l2_norm\":%.17g,"
                "\"relative_residual_l2_norm\":%.17g,"
                "\"residual_source\":\"%s\","
                "\"tangent_leakage\":%s,"
                "\"excitation_provenance\":{\"kind\":\"%s\",\"phase_rad\":%.17g},"
                "\"sweep_reuse\":%s,",
                static_cast<unsigned long long>(frequency_index),
                request.solve_request.frequencies_hz[frequency_index],
                angular_frequency_rad_per_s,
                series.m_complex.c_str(),
                series.response_amplitude,
                series.response_phase,
                series.response_phase,
                series.component_amplitude.c_str(),
                series.component_phase.c_str(),
                coupled_demag_json.c_str(),
                observables.susceptibility_tensor.c_str(),
                observables.susceptibility_provenance.c_str(),
                observables.absorbed_power_density,
                observables.absorbed_power_density_provenance.c_str(),
                residual_l2_norm[frequency_index],
                relative_residual_l2_norm[frequency_index],
                residual_source,
                observables.tangent_leakage.c_str(),
                escape_json_string(resolved_excitation_kind_label(request)).c_str(),
                excitation_phase_rad,
                sweep_reuse_json) ||
            !append_format(
                frequency_point_json,
                error_message,
                field_payload_key,
                field_payload_path_json) ||
            !append_format(
                frequency_point_json,
                error_message,
                "\"tangent_field_payload_path\":%s,"
                "%s,"
                "\"payload_encoding\":\"%s\","
                "\"tangent_payload_encoding\":\"f64_interleaved_real_imag_tangent\","
                "\"binary_layout\":\"complex_f64_pairs_little_endian\","
                "\"value_kind\":\"%s\","
                "\"component_basis\":\"%s\","
                "\"component_count\":%u,"
                "\"components\":%s,"
                "\"complex_pair_count\":%llu,"
                "\"payload_value_count\":%llu,"
                "\"tangent_value_kind\":\"complex_tangent_vector\","
                "\"tangent_component_basis\":\"local_tangent_frame\","
                "\"tangent_component_count\":2,"
                "\"tangent_components\":[\"tangent_e1\",\"tangent_e2\"],"
                "\"tangent_complex_pair_count\":%llu,"
                "\"tangent_payload_value_count\":%llu,"
                "\"available_views\":[\"complex\",\"real\",\"imag\",\"abs\",\"amplitude\",\"phase\",\"phase_rotated_real\"],"
                "\"default_view\":\"phase_rotated_real\","
                "\"default_phase_rad\":0.0}",
                tangent_field_payload_path_json,
                storage_metadata_json,
                write_field_payloads
                    ? (write_spatial_field_payloads
                        ? "f64_interleaved_real_imag_xyz"
                        : "f64_interleaved_real_imag_tangent")
                    : "not_written",
                write_spatial_field_payloads
                    ? "complex_spatial_vector"
                    : "complex_tangent_vector",
                write_spatial_field_payloads
                    ? "global_xyz"
                    : "local_tangent_frame",
                write_spatial_field_payloads ? 3u : 2u,
                write_spatial_field_payloads
                    ? "[\"x\",\"y\",\"z\"]"
                    : "[\"tangent_e1\",\"tangent_e2\"]",
                static_cast<unsigned long long>(
                    write_spatial_field_payloads
                        ? request.mfem_validation_problem.descriptor.full_dof_count
                        : delta_m_tangent_dof_count),
                static_cast<unsigned long long>(
                    write_field_payloads
                        ? (write_spatial_field_payloads
                            ? request.mfem_validation_problem.descriptor.full_dof_count * 2
                            : delta_m_tangent_dof_count * 2)
                        : 0),
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(delta_m_tangent_dof_count * 2))) {
            return FrequencyDomainStatus::artifact_error;
        }
        frequency_point_jsons.push_back(frequency_point_json);
        if (!append_format(
                sweep_v2_point_paths_json,
                error_message,
                "%s\"%s\"",
                frequency_index == 0 ? "" : ",",
                frequency_point_path)) {
            return FrequencyDomainStatus::artifact_error;
        }
        if (write_field_payloads &&
            (!append_format(
                field_payload_resources_json,
                error_message,
                "%s{\"frequency_index\":%llu,"
                "\"field_resource_id\":\"analysis:frequency-response:frequency-%04llu\","
                "\"storage_format\":\"zarr\","
                "\"payload_path\":\"%s\"}",
                frequency_index == 0 ? "" : ",",
                static_cast<unsigned long long>(frequency_index),
                static_cast<unsigned long long>(frequency_index),
                field_payload_path) ||
             !append_format(
                sweep_v2_payload_paths_json,
                error_message,
                "%s\"%s\"",
                frequency_index == 0 ? "" : ",",
                field_payload_path))) {
            return FrequencyDomainStatus::artifact_error;
        }
    }
    field_payload_resources_json += "]";
    sweep_v2_point_paths_json += "]";
    sweep_v2_payload_paths_json += "]";
    points_json += "]";
    if (!append_format(
            periodic_pairs_json,
            error_message,
            "{\"schema_version\":\"periodic_pairs.v1\","
            "\"source\":\"native_fem_frequency_domain_coupled_block\","
            "\"validation_status\":\"metadata_only\","
            "\"pair_count\":%llu,"
            "\"paired_node_count\":%llu,"
            "\"unpaired_source_count\":0,"
            "\"unpaired_destination_count\":0,"
            "\"tolerance_m\":0.0,"
            "\"max_translation_residual_m\":0.0,"
            "\"residual_diagnostics\":{\"max_translation_residual_m\":0.0},"
            "\"magnetic_periodic_constraint_set_count\":%llu,"
            "\"magnetostatic_periodic_constraint_set_count\":%llu,"
            "\"magnetostatic_periodic_node_pair_count\":%llu,"
            "\"delta_phi_flux_validation_status\":\"%s\","
            "\"delta_phi_flux_validation_reason\":\"%s\","
            "\"pairs\":[",
            static_cast<unsigned long long>(magnetostatic_periodic_pair_count),
            static_cast<unsigned long long>(magnetostatic_periodic_pair_count * 2),
            static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
            static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
            static_cast<unsigned long long>(
                request.periodic_airbox_magnetostatic_periodic_node_pair_count),
            delta_phi_flux_validation_status,
            delta_phi_flux_validation_reason)) {
        return FrequencyDomainStatus::artifact_error;
    }
    if (has_magnetostatic_pairs) {
        for (std::uint64_t pair_index = 0;
             pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
             ++pair_index) {
            const std::uint64_t node_a =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
            const std::uint64_t node_b =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
            const FrequencyDomainFloquetPeriodicPair *phase_metadata =
                floquet_airbox
                    ? find_oriented_floquet_pair(request, node_a, node_b)
                    : nullptr;
            const double translation_x =
                phase_metadata != nullptr ? phase_metadata->translation_m[0] : 0.0;
            const double translation_y =
                phase_metadata != nullptr ? phase_metadata->translation_m[1] : 0.0;
            const double translation_z =
                phase_metadata != nullptr ? phase_metadata->translation_m[2] : 0.0;
            const double phase_rad =
                phase_metadata != nullptr ? phase_metadata->phase_rad : 0.0;
            if (!append_format(
                    periodic_pairs_json,
                    error_message,
                    "%s{\"pair_id\":\"magnetostatic-delta-phi-%04llu\","
                    "\"pair_family\":\"magnetostatic_delta_phi\","
                    "\"unknown_family\":\"delta_phi\","
                    "\"source_marker\":\"delta_phi_node:%llu\","
                    "\"destination_marker\":\"delta_phi_node:%llu\","
                    "\"node_a\":%llu,"
                    "\"node_b\":%llu,"
                    "\"expected_translation_m\":[%.17g,%.17g,%.17g],"
                    "\"translation_m\":[%.17g,%.17g,%.17g],"
                    "\"paired_node_count\":2,"
                    "\"unpaired_source_count\":0,"
                    "\"unpaired_destination_count\":0,"
                    "\"translation_residual_m\":0.0,"
                    "\"phase_rad\":%.17g,"
                    "\"phase_convention\":\"%s\","
                    "\"delta_phi_flux_validation_status\":\"%s\","
                    "\"delta_phi_flux_validation_reason\":\"%s\","
                    "\"validation_status\":\"metadata_only\"}",
                    pair_index == 0 ? "" : ",",
                    static_cast<unsigned long long>(pair_index),
                    static_cast<unsigned long long>(node_a),
                    static_cast<unsigned long long>(node_b),
                    static_cast<unsigned long long>(node_a),
                    static_cast<unsigned long long>(node_b),
                    translation_x,
                    translation_y,
                    translation_z,
                    translation_x,
                    translation_y,
                    translation_z,
                    phase_rad,
                    periodic_pair_phase_convention,
                    delta_phi_flux_validation_status,
                    delta_phi_flux_validation_reason)) {
                return FrequencyDomainStatus::artifact_error;
            }
        }
    }
    periodic_pairs_json += "]}";

    if (!append_format(
            sweep_json,
            error_message,
            "{\"schema_version\":\"magnetic_response_sweep.v1\","
            "\"backend_engine_id\":\"native_fem_mfem\","
            "\"solver_model\":\"%s\","
            "\"damping_policy\":\"linearized_llg_tangent\","
            "\"lane_classification\":\"%s\","
            "\"matrix_layout\":\"%s\","
            "\"excitation_kind\":\"%s\","
            "\"si_units\":{\"frequency\":\"Hz\",\"angular_frequency\":\"rad/s\"},"
            "\"point_count\":%llu,"
            "\"points\":%s}",
            sweep_solver_model,
            lane_classification,
            sweep_matrix_layout,
            escape_json_string(sweep_excitation_kind_label(request)).c_str(),
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            points_json.c_str()) ||
        !append_format(
            sweep_v2_json,
            error_message,
            "{\"schema_version\":\"magnetic_response_sweep.v2\","
            "\"solve_kind\":\"direct_harmonic_response\","
            "\"complete\":%s,"
            "\"completed_frequency_point_count\":%llu,"
            "\"point_count\":%llu,"
            "\"frequency_point_artifact_path\":\"response/frequency_points/frequency_0000.json\","
            "\"response_field_payload_path\":%s,"
            "\"frequency_point_artifact_paths\":%s,"
            "\"response_field_payload_paths\":%s,"
            "\"points\":%s}",
            complete ? "true" : "false",
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            write_field_payloads && validation_result.completed_frequency_count > 0
                ? (write_spatial_field_payloads
                    ? "\"response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0\""
                    : "\"response/field_payloads.zarr/frequency_0000/vector_tangent_complex/0.0.0\"")
                : "null",
            sweep_v2_point_paths_json.c_str(),
            sweep_v2_payload_paths_json.c_str(),
            points_json.c_str())) {
        return FrequencyDomainStatus::artifact_error;
    }

    if (!append_format(
            diagnostics_json,
            error_message,
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"status\":\"%s\","
            "\"complete\":%s,"
            "\"solver_engine\":\"native_fem_mfem_driven_response\","
            "\"solver_kind\":\"%s\","
            "\"matrix_form\":\"iomega_B_minus_L\","
            "\"phasor_convention\":\"%s\","
            "\"requested_execution_lane\":\"%s\","
            "\"resolved_execution_lane\":\"%s\","
            "\"production_solver_requested\":true,"
            "\"production_solver_available\":true,"
            "\"validation_fallback_used\":false,"
            "\"assembled_mfem_operator_solver\":%s,"
            "\"dense_block_real_solver\":false,"
            "\"matrix_free_solver\":%s,"
            "\"krylov_solver\":\"%s\","
            "\"krylov_preconditioner_kind\":\"%s\","
            "\"krylov_preconditioner_applied\":%s,"
            "\"krylov_preconditioner_setup_status\":\"%s\","
            "\"gmres_relative_residual_history\":%s,"
            "\"coupled_residual_partition_status\":\"%s\","
            "\"periodic_airbox_coupled_block_solver\":true,"
            "\"mfem_coupled_block_assembly\":%s,"
            "\"dynamic_demag_operator_source\":\"%s\","
            "\"uses_gpu_poisson\":%s,"
            "\"demag_operator_mode\":\"%s\","
            "\"hypre_execution_policy\":\"%s\","
            "\"demag_provider_residency\":\"%s\","
            "\"dynamic_demag_matrix_form\":\"%s\","
            "\"requested_magnetic_bc\":\"%s\","
            "\"resolved_magnetic_bc\":\"%s\","
            "\"requested_magnetostatic_bc\":\"%s\","
            "\"resolved_magnetostatic_bc\":\"%s\","
            "\"magnetic_periodic_constraint_set_count\":%llu,"
            "\"magnetostatic_periodic_constraint_set_count\":%llu,"
            "\"delta_m_tangent_dof_count\":%llu,"
            "\"delta_phi_dof_count\":%llu,"
            "\"magnetostatic_periodic_node_pair_count\":%llu,"
            "\"coupled_complex_dof_count\":%llu,"
            "%s"
            "%s"
            "%s"
            "\"phi_nullspace_detected\":%s,"
            "\"phi_gauge_policy\":\"%s\","
            "\"phi_gauge_constraint_applied\":%s,"
            "\"delta_phi_phase_validation_status\":\"%s\","
            "\"delta_phi_phase_max_residual\":%.17g,"
            "\"delta_phi_seam_validation_status\":\"%s\","
            "\"delta_phi_seam_max_after_offset\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_real\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_imag\":%.17g,"
            "\"h_demag_seam_validation_status\":\"%s\","
            "\"h_demag_seam_validation_reason\":\"%s\","
            "\"h_demag_seam_max_tangent_mismatch\":%.17g,"
            "\"delta_phi_flux_validation_status\":\"%s\","
            "\"delta_phi_flux_validation_reason\":\"%s\","
            "\"completed_frequency_point_count\":%llu,"
            "\"written_frequency_point_artifacts\":%llu,"
            "\"max_abs_response\":%.17g,"
            "\"residual_l2_norm\":%.17g,"
            "\"relative_residual_l2_norm\":%.17g%s}",
            artifact_status,
            complete ? "true" : "false",
            solver_kind,
            phase_convention_to_string(request.phase_convention),
            requested_execution_lane,
            requested_execution_lane,
            assembled_solver_flag,
            matrix_free_flag,
            krylov_solver_name,
            preconditioner_kind,
            validation_result.right_preconditioner_applied ? "true" : "false",
            preconditioner_setup,
            gmres_history_json.c_str(),
            validation_result.coupled_residual_partition_status,
            coupled_assembly_flag,
            operator_source,
            uses_gpu_poisson,
            demag_operator_mode,
            hypre_execution_policy,
            demag_provider_residency,
            dynamic_demag_matrix_form,
            magnetic_bc,
            magnetic_bc,
            magnetostatic_bc,
            magnetostatic_bc,
            static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
            static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
            static_cast<unsigned long long>(delta_m_tangent_dof_count),
            static_cast<unsigned long long>(delta_phi_dof_count),
            static_cast<unsigned long long>(
                request.periodic_airbox_magnetostatic_periodic_node_pair_count),
            static_cast<unsigned long long>(coupled_complex_dof_count),
            coupled_block_norms_json.c_str(),
            demag_tangent_linearity_json.c_str(),
            extra_diagnostics,
            phi_gauge_diagnostics.phi_nullspace_detected ? "true" : "false",
            phi_gauge_diagnostics.phi_gauge_policy,
            phi_gauge_diagnostics.phi_gauge_constraint_applied ? "true" : "false",
            phi_gauge_diagnostics.delta_phi_phase_validation_status,
            phi_gauge_diagnostics.delta_phi_phase_max_residual,
            phi_gauge_diagnostics.delta_phi_seam_validation_status,
            phi_gauge_diagnostics.delta_phi_seam_max_after_offset,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_real,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_imag,
            phi_gauge_diagnostics.h_demag_seam_validation_status,
            phi_gauge_diagnostics.h_demag_seam_validation_reason,
            phi_gauge_diagnostics.h_demag_seam_max_tangent_mismatch,
            delta_phi_flux_validation_status,
            delta_phi_flux_validation_reason,
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            validation_result.max_abs_response,
            validation_result.residual_l2_norm,
            validation_result.relative_residual_l2_norm,
            domain_mesh_mode_field.c_str()) ||
        !append_sweep_progress_artifact_json(
            progress_json,
            error_message,
            artifact_status,
            complete,
            progress_state,
            request.solve_request.frequency_count,
            validation_result.completed_frequency_count,
            validation_result.completed_frequency_count,
            current_frequency_hz_json,
            partial_artifacts_available,
            "frequency_domain/manifest.v1.json") ||
        !append_format(
            manifest_json,
            error_message,
            "{\"schema_version\":\"frequency_domain_manifest.v1\","
            "\"analysis_family\":\"magnetic_frequency_domain\","
            "\"study_product\":\"driven_response\","
            "\"revision\":\"%s\","
            "\"created_at\":\"1970-01-01T00:00:00Z\","
            "\"session_id\":\"native-validation\","
            "\"run_id\":\"native-validation\","
            "\"stage_id\":\"frequency-response-production\","
            "\"stage_kind\":\"frequency_response\","
            "\"status\":\"%s\","
            "\"complete\":%s,"
            "\"requested_execution\":{\"solve_equation\":\"(i omega B - L) q = f\","
            "\"solve_kind\":\"direct_harmonic_response\","
            "\"study_kind\":\"frequency_response\","
            "\"frequency_count\":%llu,"
            "\"write_response_fields\":%s},"
            "\"resolved_execution\":{\"backend_engine_id\":\"native_fem_mfem\","
            "\"engine\":\"%s\","
            "\"native_backend\":\"%s\","
            "\"reference_or_production\":\"production\","
            "\"solver_model\":\"%s\","
            "\"solver_library\":\"%s\","
            "\"solver_kind\":\"%s\","
            "\"solve_kind\":\"direct_harmonic_response\","
            "\"lane_classification\":\"%s\","
            "\"production_solver\":true,"
            "\"requested_execution_lane\":\"%s\","
            "\"resolved_execution_lane\":\"%s\","
            "\"periodic_airbox_coupled_block_solver\":true,"
            "\"mfem_coupled_block_assembly\":%s,"
            "\"dynamic_demag_operator_source\":\"%s\","
            "\"uses_gpu_poisson\":%s,"
            "\"demag_operator_mode\":\"%s\","
            "\"hypre_execution_policy\":\"%s\","
            "\"demag_provider_residency\":\"%s\","
            "\"dynamic_demag_matrix_form\":\"%s\"},"
            "\"physics\":{\"analysis_family\":\"frequency_domain\","
            "\"llg_gamma0_si\":%.17g,"
            "\"llg_alpha\":%.17g,"
            "\"frequency_units\":\"Hz\","
            "\"field_units\":\"A_per_m\","
            "\"normalization\":\"linear_response_tangent\","
            "\"phase_convention\":\"%s\","
            "\"spin_wave_bc\":{\"kind\":\"%s\"},"
            "\"periodic_or_floquet\":true,"
            "\"requested_spin_wave_bc\":\"%s\","
            "\"resolved_spin_wave_bc\":\"%s\","
            "\"requested_magnetic_bc\":\"%s\","
            "\"resolved_magnetic_bc\":\"%s\","
            "\"requested_magnetostatic_bc\":\"%s\","
            "\"resolved_magnetostatic_bc\":\"%s\","
            "\"magnetic_periodic_constraint_set_count\":%llu,"
            "\"magnetostatic_periodic_constraint_set_count\":%llu,"
            "\"delta_m_tangent_dof_count\":%llu,"
            "\"delta_phi_dof_count\":%llu,"
            "\"magnetostatic_periodic_node_pair_count\":%llu,"
            "\"coupled_complex_dof_count\":%llu,"
            "\"phi_nullspace_detected\":%s,"
            "\"phi_gauge_policy\":\"%s\","
            "\"phi_gauge_constraint_applied\":%s,"
            "\"delta_phi_phase_validation_status\":\"%s\","
            "\"delta_phi_phase_max_residual\":%.17g,"
            "\"delta_phi_seam_validation_status\":\"%s\","
            "\"delta_phi_seam_max_after_offset\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_real\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_imag\":%.17g,"
            "\"h_demag_seam_validation_status\":\"%s\","
            "\"delta_phi_flux_validation_status\":\"%s\","
            "\"delta_phi_flux_validation_reason\":\"%s\","
            "\"h_demag_seam_validation_reason\":\"%s\","
            "\"h_demag_seam_max_tangent_mismatch\":%.17g},"
            "\"artifacts\":{\"response_sweep_v1_path\":\"response/magnetic_response_sweep.v1.json\","
            "\"response_sweep_v2_path\":\"response/magnetic_response_sweep.v2.json\","
            "\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\","
            "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\","
            "\"periodic_pairs_v1_path\":\"mesh/periodic_pairs.v1.json\","
            "\"response_progress_v1_path\":\"response/progress.v1.json\","
            "\"response_map_v1_path\":null,"
            "\"response_map_v2_path\":null,"
            "\"frequency_point_paths\":%s},"
            "\"resources\":{\"response_sweep_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/magnetic-sweep\","
            "\"response_progress_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/progress.v1\","
            "\"response_diagnostics_resource_key\":\"/v2/sessions/current/analysis/frequency-domain/response/diagnostics/solver.v1\","
            "\"response_map_resource_key\":null,"
            "\"response_field_resources\":%s},"
            "\"diagnostics\":{\"requested_execution_lane\":\"%s\","
            "\"resolved_execution_lane\":\"%s\","
            "\"validation_fallback_used\":false,"
            "\"assembled_mfem_operator_solver\":%s,"
            "\"dense_block_real_solver\":false,"
            "\"matrix_free_solver\":%s,"
            "\"krylov_solver\":\"%s\","
            "\"krylov_preconditioner_kind\":\"%s\","
            "\"krylov_preconditioner_applied\":%s,"
            "\"krylov_preconditioner_setup_status\":\"%s\","
            "\"gmres_relative_residual_history\":%s,"
            "\"coupled_residual_partition_status\":\"%s\","
            "\"periodic_airbox_coupled_block_solver\":true,"
            "\"mfem_coupled_block_assembly\":%s,"
            "\"dynamic_demag_operator_source\":\"%s\","
            "\"uses_gpu_poisson\":%s,"
            "\"demag_operator_mode\":\"%s\","
            "\"hypre_execution_policy\":\"%s\","
            "\"demag_provider_residency\":\"%s\","
            "\"dynamic_demag_matrix_form\":\"%s\","
            "\"requested_magnetostatic_bc\":\"%s\","
            "\"resolved_magnetostatic_bc\":\"%s\","
            "\"phi_gauge_policy\":\"%s\","
            "\"delta_phi_phase_validation_status\":\"%s\","
            "\"delta_phi_phase_max_residual\":%.17g,"
            "\"delta_phi_seam_validation_status\":\"%s\","
            "\"delta_phi_seam_max_after_offset\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_real\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_imag\":%.17g,"
            "\"h_demag_seam_validation_status\":\"%s\","
            "\"h_demag_seam_validation_reason\":\"%s\","
            "\"h_demag_seam_max_tangent_mismatch\":%.17g,"
            "\"delta_phi_flux_validation_status\":\"%s\","
            "\"delta_phi_flux_validation_reason\":\"%s\","
            "%s"
            "%s"
            "%s"
            "\"requested_frequency_count\":%llu,"
            "\"completed_frequency_point_count\":%llu,"
            "\"written_frequency_point_artifacts\":%llu,"
            "\"residual_l2_norm\":%.17g,"
            "\"relative_residual_l2_norm\":%.17g%s},"
            "\"capabilities\":{\"production_solver_available\":true,"
            "\"production_native_solver_available\":true,"
            "\"validation_artifact\":false,"
            "\"periodic_airbox_coupled_block_solver\":true,"
            "\"mfem_coupled_block_assembly\":%s,"
            "\"dynamic_demag_operator_source\":\"%s\","
            "\"uses_gpu_poisson\":%s,"
            "\"demag_operator_mode\":\"%s\","
            "\"hypre_execution_policy\":\"%s\","
            "\"demag_provider_residency\":\"%s\","
            "\"dynamic_demag_matrix_form\":\"%s\","
            "\"dynamic_demag_k_available\":false,"
            "\"floquet_response_available\":false,"
            "\"gpu_available\":%s}}",
            revision,
            artifact_status,
            complete ? "true" : "false",
            static_cast<unsigned long long>(request.solve_request.frequency_count),
            request.solve_request.write_response_fields ? "true" : "false",
            engine,
            native_backend,
            resolved_execution_solver_model,
            solver_library,
            solver_kind,
            lane_classification,
            requested_execution_lane,
            requested_execution_lane,
            coupled_assembly_flag,
            operator_source,
            uses_gpu_poisson,
            demag_operator_mode,
            hypre_execution_policy,
            demag_provider_residency,
            dynamic_demag_matrix_form,
            request.solve_request.operator_request.gamma0,
            request.solve_request.operator_request.alpha,
            phase_convention_to_string(request.phase_convention),
            spin_wave_bc,
            spin_wave_bc,
            spin_wave_bc,
            magnetic_bc,
            magnetic_bc,
            magnetostatic_bc,
            magnetostatic_bc,
            static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
            static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
            static_cast<unsigned long long>(delta_m_tangent_dof_count),
            static_cast<unsigned long long>(delta_phi_dof_count),
            static_cast<unsigned long long>(
                request.periodic_airbox_magnetostatic_periodic_node_pair_count),
            static_cast<unsigned long long>(coupled_complex_dof_count),
            phi_gauge_diagnostics.phi_nullspace_detected ? "true" : "false",
            phi_gauge_diagnostics.phi_gauge_policy,
            phi_gauge_diagnostics.phi_gauge_constraint_applied ? "true" : "false",
            phi_gauge_diagnostics.delta_phi_phase_validation_status,
            phi_gauge_diagnostics.delta_phi_phase_max_residual,
            phi_gauge_diagnostics.delta_phi_seam_validation_status,
            phi_gauge_diagnostics.delta_phi_seam_max_after_offset,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_real,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_imag,
            phi_gauge_diagnostics.h_demag_seam_validation_status,
            delta_phi_flux_validation_status,
            delta_phi_flux_validation_reason,
            phi_gauge_diagnostics.h_demag_seam_validation_reason,
            phi_gauge_diagnostics.h_demag_seam_max_tangent_mismatch,
            frequency_point_paths_json.c_str(),
            field_payload_resources_json.c_str(),
            requested_execution_lane,
            requested_execution_lane,
            assembled_solver_flag,
            matrix_free_flag,
            krylov_solver_name,
            preconditioner_kind,
            validation_result.right_preconditioner_applied ? "true" : "false",
            preconditioner_setup,
            gmres_history_json.c_str(),
            validation_result.coupled_residual_partition_status,
            coupled_assembly_flag,
            operator_source,
            uses_gpu_poisson,
            demag_operator_mode,
            hypre_execution_policy,
            demag_provider_residency,
            dynamic_demag_matrix_form,
            magnetostatic_bc,
            magnetostatic_bc,
            phi_gauge_diagnostics.phi_gauge_policy,
            phi_gauge_diagnostics.delta_phi_phase_validation_status,
            phi_gauge_diagnostics.delta_phi_phase_max_residual,
            phi_gauge_diagnostics.delta_phi_seam_validation_status,
            phi_gauge_diagnostics.delta_phi_seam_max_after_offset,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_real,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_imag,
            phi_gauge_diagnostics.h_demag_seam_validation_status,
            phi_gauge_diagnostics.h_demag_seam_validation_reason,
            phi_gauge_diagnostics.h_demag_seam_max_tangent_mismatch,
            delta_phi_flux_validation_status,
            delta_phi_flux_validation_reason,
            coupled_block_norms_json.c_str(),
            demag_tangent_linearity_json.c_str(),
            extra_diagnostics,
            static_cast<unsigned long long>(request.solve_request.frequency_count),
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            validation_result.residual_l2_norm,
            validation_result.relative_residual_l2_norm,
            domain_mesh_mode_field.c_str(),
            coupled_assembly_flag,
            operator_source,
            uses_gpu_poisson,
            demag_operator_mode,
            hypre_execution_policy,
            demag_provider_residency,
            dynamic_demag_matrix_form,
            production_gpu ? "true" : "false")) {
        return FrequencyDomainStatus::artifact_error;
    }

    FrequencyDomainStatus status = ensure_directory(request.output_directory, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(frequency_domain_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(response_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(frequency_points_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    if (write_field_payloads) {
        status = ensure_directory(field_payloads_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(field_payloads_zarr_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_zarr_group_artifact(field_payloads_zarr_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_response_zarr_store_attrs(field_payloads_zarr_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }
    status = ensure_directory(diagnostics_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = ensure_directory(mesh_dir, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(solver_diagnostics, diagnostics_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    if (!annotate_periodic_pairs_artifact_hash(periodic_pairs_json, error_message)) {
        return FrequencyDomainStatus::artifact_error;
    }
    status = write_text_artifact(periodic_pairs, periodic_pairs_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(sweep, sweep_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(sweep_v2, sweep_v2_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_text_artifact(progress, progress_json.c_str(), error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    status = write_owned_response_manifest(request, manifest, manifest_json, error_message);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }

    for (std::uint64_t frequency_index = 0;
         frequency_index < validation_result.completed_frequency_count;
         ++frequency_index) {
        const int point_path_written = std::snprintf(
            full_frequency_point_path,
            sizeof(full_frequency_point_path),
            "%s/frequency_%04llu.json",
            frequency_points_dir,
            static_cast<unsigned long long>(frequency_index));
        if (write_field_payloads &&
            (std::snprintf(
                 field_payload_dir,
                 sizeof(field_payload_dir),
                 "%s/frequency_%04llu",
                 field_payloads_dir,
                 static_cast<unsigned long long>(frequency_index)) < 0 ||
             std::snprintf(
                 zarr_frequency_group_dir,
                 sizeof(zarr_frequency_group_dir),
                 "%s/frequency_%04llu",
                 field_payloads_zarr_dir,
                 static_cast<unsigned long long>(frequency_index)) < 0 ||
             std::snprintf(
                 zarr_tangent_array_dir,
                 sizeof(zarr_tangent_array_dir),
                 "%s/vector_tangent_complex",
                 zarr_frequency_group_dir) < 0 ||
             std::snprintf(
                 zarr_spatial_array_dir,
                 sizeof(zarr_spatial_array_dir),
                 "%s/vector_xyz_complex",
                 zarr_frequency_group_dir) < 0 ||
             std::snprintf(zarr_tangent_chunk, sizeof(zarr_tangent_chunk), "%s/0.0.0", zarr_tangent_array_dir) < 0 ||
             std::snprintf(zarr_spatial_chunk, sizeof(zarr_spatial_chunk), "%s/0.0.0", zarr_spatial_array_dir) < 0 ||
             std::snprintf(field_payload, sizeof(field_payload), "%s/vector.bin", field_payload_dir) < 0 ||
             std::snprintf(spatial_field_payload, sizeof(spatial_field_payload), "%s/vector_xyz.bin", field_payload_dir) < 0)) {
            std::snprintf(error_message, 128, "failed to format periodic-airbox coupled block frequency point artifact path");
            return FrequencyDomainStatus::artifact_error;
        }
        if (point_path_written < 0 ||
            static_cast<std::size_t>(point_path_written) > kMaxResponsePathBytes ||
            (write_field_payloads &&
                (std::strlen(field_payload_dir) >= sizeof(field_payload_dir) - 1 ||
                 std::strlen(zarr_frequency_group_dir) >= sizeof(zarr_frequency_group_dir) - 1 ||
                 std::strlen(zarr_tangent_array_dir) >= sizeof(zarr_tangent_array_dir) - 1 ||
                 std::strlen(zarr_spatial_array_dir) >= sizeof(zarr_spatial_array_dir) - 1 ||
                 std::strlen(zarr_tangent_chunk) >= sizeof(zarr_tangent_chunk) - 1 ||
                 std::strlen(zarr_spatial_chunk) >= sizeof(zarr_spatial_chunk) - 1 ||
                 std::strlen(field_payload) >= sizeof(field_payload) - 1 ||
                 std::strlen(spatial_field_payload) >= sizeof(spatial_field_payload) - 1))) {
            std::snprintf(error_message, 128, "periodic-airbox coupled block frequency point artifact path exceeded fixed buffer");
            return FrequencyDomainStatus::artifact_error;
        }
        if (frequency_index >= frequency_point_jsons.size()) {
            std::snprintf(error_message, 128, "missing periodic-airbox coupled block frequency point JSON");
            return FrequencyDomainStatus::artifact_error;
        }
        status = write_text_artifact(
            full_frequency_point_path,
            frequency_point_jsons[static_cast<std::size_t>(frequency_index)].c_str(),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (!write_field_payloads) {
            continue;
        }
        status = ensure_directory(field_payload_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(zarr_frequency_group_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_zarr_group_artifact(zarr_frequency_group_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(zarr_tangent_array_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_response_zarr_array_artifacts(
            zarr_tangent_array_dir,
            delta_m_tangent_dof_count / 2,
            2,
            "[\"tangent_e1\",\"tangent_e2\"]",
            "local_tangent_frame",
            "complex_tangent_vector",
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        const std::uint64_t response_offset =
            frequency_index * coupled_complex_dof_count;
        std::vector<double> tangent_payload(
            static_cast<std::size_t>(delta_m_tangent_dof_count * 2));
        for (std::uint64_t dof = 0; dof < delta_m_tangent_dof_count; ++dof) {
            tangent_payload[static_cast<std::size_t>(dof * 2)] =
                response_real[response_offset + dof];
            tangent_payload[static_cast<std::size_t>(dof * 2 + 1)] =
                response_imag[response_offset + dof];
        }
        status = write_binary_artifact(
            zarr_tangent_chunk,
            tangent_payload.data(),
            tangent_payload.size() * sizeof(double),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_binary_artifact(
            field_payload,
            tangent_payload.data(),
            tangent_payload.size() * sizeof(double),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (!write_spatial_field_payloads) {
            continue;
        }
        status = ensure_directory(zarr_spatial_array_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_response_zarr_array_artifacts(
            zarr_spatial_array_dir,
            request.mfem_validation_problem.descriptor.node_count,
            3,
            "[\"x\",\"y\",\"z\"]",
            "global_xyz",
            "complex_spatial_vector",
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        const std::uint64_t node_count =
            request.mfem_validation_problem.descriptor.node_count;
        const std::uint64_t full_dof_count =
            request.mfem_validation_problem.descriptor.full_dof_count;
        std::vector<double> spatial_real(static_cast<std::size_t>(full_dof_count));
        std::vector<double> spatial_imag(static_cast<std::size_t>(full_dof_count));
        std::vector<double> spatial_payload(static_cast<std::size_t>(full_dof_count * 2));
        lift_tangent_to_full(
            request.mfem_validation_problem.nodes,
            response_real + response_offset,
            node_count,
            spatial_real.data());
        lift_tangent_to_full(
            request.mfem_validation_problem.nodes,
            response_imag + response_offset,
            node_count,
            spatial_imag.data());
        for (std::uint64_t dof = 0; dof < full_dof_count; ++dof) {
            spatial_payload[static_cast<std::size_t>(dof * 2)] = spatial_real[dof];
            spatial_payload[static_cast<std::size_t>(dof * 2 + 1)] = spatial_imag[dof];
        }
        status = write_binary_artifact(
            zarr_spatial_chunk,
            spatial_payload.data(),
            spatial_payload.size() * sizeof(double),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_binary_artifact(
            spatial_field_payload,
            spatial_payload.data(),
            spatial_payload.size() * sizeof(double),
            error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
    }

    std::snprintf(manifest_path, sizeof(manifest_path), "%s", manifest);
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus solve_unavailable_production_lane(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    const char *lane_name = execution_lane_to_string(request.execution_lane);
    const char *reason = request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu
        ? "native FEM frequency-domain production GPU requires an MFEM operator payload"
        : "native FEM frequency-domain production CPU requires an MFEM operator payload";
    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    FrequencyDomainStatus artifact_status = write_unavailable_response_artifacts(
        request,
        reason,
        nullptr,
        manifest_path,
        artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }

    char diagnostics_json[1024]{};
    ResponseJsonWithPath<384> result_json{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"unavailable\","
        "\"requested_execution_lane\":\"%s\","
        "\"production_solver_requested\":true,"
        "\"production_solver_available\":false,"
        "\"completed_frequency_point_count\":0,"
        "\"written_frequency_point_artifacts\":0,"
        "\"validation_fallback_used\":false}",
        lane_name);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"unavailable\","
        "\"completed_frequency_count\":0,"
        "\"written_frequency_point_artifacts\":0,"
        "\"requested_execution_lane\":\"%s\","
        "\"validation_fallback_used\":false,"
        "\"artifact_manifest_path\":\"%s\"}",
        lane_name,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "production frequency response unavailable result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::unavailable;
    assign_result_strings(
        result,
        reason,
        diagnostics_json,
        result_json,
        manifest_path);
    return result.status;
}

FrequencyDomainStatus solve_mfem_production_cpu_problem(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result,
    const AppliedFieldProjection *projection,
    const BernsteinTangentTransfer *transfer,
    const BernsteinPoissonBlocks *poisson,
    std::uint64_t preconditioner_workspace_bytes) noexcept
{
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const std::uint64_t tangent_dof_count =
        request.solve_request.operator_request.tangent_dof_count;
    if (!problem.enabled || problem.drive_real == nullptr) {
        return solve_unavailable_production_lane(request, result);
    }
    if (problem.descriptor.tangent_dof_count != tangent_dof_count ||
        problem.layout.tangent_dof_count != tangent_dof_count ||
        problem.descriptor.node_count == 0 ||
        problem.nodes == nullptr) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "MFEM production CPU frequency response requires matching tangent layout and nodes",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }

    MfemProductionCpuOperatorAdapter adapter{};
    adapter.request = &request;
    adapter.zeeman_blocks.resize(static_cast<std::size_t>(problem.descriptor.node_count));
    adapter.uniaxial_anisotropy_blocks.resize(static_cast<std::size_t>(problem.descriptor.node_count));
    adapter.exchange_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.zeeman_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.uniaxial_anisotropy_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.dmi_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.dmi_delta_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
    adapter.dmi_residual_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
    adapter.dmi_field_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
    adapter.demag_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.effective_field_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.stiffness_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.mass_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.projected_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    const bool floquet_phase_projection =
        can_solve_floquet_projected_no_demag_response(request);
    char projection_error[128]{};
    if (!build_static_periodic_representatives(
            problem,
            adapter.static_periodic_representative_node,
            adapter.static_periodic_representative_count,
            projection_error)) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            projection_error,
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }
    constexpr double static_periodic_tolerance = 1.0e-10;
    const double static_periodic_frame_mismatch =
        max_static_periodic_frame_mismatch(
            adapter.static_periodic_representative_node,
            problem);
    if (static_periodic_frame_mismatch > static_periodic_tolerance) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "static periodic projection requires matching equilibrium tangent frames",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }

    std::vector<double> response_real(static_cast<std::size_t>(tangent_dof_count * request.solve_request.frequency_count));
    std::vector<double> response_imag(static_cast<std::size_t>(tangent_dof_count * request.solve_request.frequency_count));
    std::vector<double> residual_l2_norm(static_cast<std::size_t>(request.solve_request.frequency_count));
    std::vector<double> relative_residual_l2_norm(static_cast<std::size_t>(request.solve_request.frequency_count));
    std::vector<double> projected_drive_real;
    std::vector<double> projected_drive_imag;
    const double *drive_real = problem.drive_real;
    const double *drive_imag = problem.drive_imag;
    const bool static_periodic_projection =
        !adapter.static_periodic_representative_node.empty();
    double static_periodic_drive_max_mismatch = 0.0;
    if (static_periodic_projection) {
        static_periodic_drive_max_mismatch =
            max_static_periodic_tangent_mismatch(
                adapter.static_periodic_representative_node,
                problem.drive_real);
        if (problem.drive_imag != nullptr) {
            static_periodic_drive_max_mismatch = std::max(
                static_periodic_drive_max_mismatch,
                max_static_periodic_tangent_mismatch(
                    adapter.static_periodic_representative_node,
                    problem.drive_imag));
        }
        if (static_periodic_drive_max_mismatch > static_periodic_tolerance) {
            result.status = FrequencyDomainStatus::validation_error;
            assign_result_strings(
                result,
                "static periodic driven response requires periodic tangent drive values",
                status_diagnostics_json(FrequencyDomainStatus::validation_error),
                status_result_json(FrequencyDomainStatus::validation_error),
                "");
            return result.status;
        }
        projected_drive_real.resize(static_cast<std::size_t>(tangent_dof_count));
        project_static_periodic_tangent(
            adapter.static_periodic_representative_node,
            adapter.static_periodic_representative_count,
            problem.drive_real,
            projected_drive_real.data());
        drive_real = projected_drive_real.data();
        if (problem.drive_imag != nullptr) {
            projected_drive_imag.resize(static_cast<std::size_t>(tangent_dof_count));
            project_static_periodic_tangent(
                adapter.static_periodic_representative_node,
                adapter.static_periodic_representative_count,
                problem.drive_imag,
                projected_drive_imag.data());
            drive_imag = projected_drive_imag.data();
        }
    }
    const char *demag_tangent_operator_source =
        mfem_demag_tangent_operator_source(problem);
    const bool periodic_airbox_dynamic_demag =
        request.requires_periodic_airbox_dynamic_demag;
    const char *requested_magnetostatic_bc =
        periodic_airbox_dynamic_demag ? "periodic_airbox_k0" : "open";
    const char *resolved_magnetostatic_bc = requested_magnetostatic_bc;
    const double solver_relative_tolerance =
        production_frequency_response_relative_tolerance(request);
    const double solver_absolute_tolerance =
        production_frequency_response_absolute_tolerance(request);
    const std::uint64_t solver_max_iterations =
        production_frequency_response_max_iterations(request);
    const std::uint64_t solver_restart_iterations =
        production_frequency_response_restart_iterations(request, solver_max_iterations);
    const std::uint64_t solver_progress_interval =
        production_frequency_response_progress_interval(request);

    MfemDrivenResponseValidationResult demag_tangent_probe_result{};
    char demag_tangent_probe_error[128]{};
    const FrequencyDomainStatus demag_tangent_probe_status =
        probe_mfem_demag_tangent_linearity(
            problem,
            demag_tangent_probe_result,
            0,
            demag_tangent_probe_error);
    if (demag_tangent_probe_status != FrequencyDomainStatus::ok) {
        result.status = demag_tangent_probe_status;
        assign_result_strings(
            result,
            demag_tangent_probe_error,
            status_diagnostics_json(demag_tangent_probe_status),
            status_result_json(demag_tangent_probe_status),
            "");
        return result.status;
    }

    char preconditioner_setup_error[128]{};
    const FrequencyDomainStatus preconditioner_setup_status =
        setup_mfem_tangent_block_jacobi_preconditioner(
            adapter,
            preconditioner_setup_error);
    if (preconditioner_setup_status != FrequencyDomainStatus::ok) {
        result.status = preconditioner_setup_status;
        assign_result_strings(
            result,
            preconditioner_setup_error,
            status_diagnostics_json(preconditioner_setup_status),
            status_result_json(preconditioner_setup_status),
            "");
        return result.status;
    }

    const DrivenFrequencyResponseLinearizationPhysics *cpu_lin_phys =
        request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
            ? request.linearization_physics
            : nullptr;
    const std::string mfem_dependency_digest =
        mfem_linearized_pencil_dependency_digest(
            MfemLinearizedPencilDependency{
                problem.descriptor, problem.layout, problem.nodes,
                problem.exchange_edges, problem.exchange_edge_count,
                problem.h_ext_a_per_m, problem.h_ext_value_count,
                problem.uniaxial_anisotropy_axis,
                problem.uniaxial_anisotropy_axis_value_count,
                problem.uniaxial_anisotropy_field_a_per_m,
                problem.alpha_per_node, problem.alpha_value_count,
                request.solve_request.operator_request.gamma0,
                request.solve_request.operator_request.alpha,
                problem.dmi_elements, problem.dmi_element_count,
                problem.dmi_lumped_mass, problem.dmi_lumped_mass_value_count,
                problem.dmi_ms_field, problem.dmi_ms_field_value_count,
                problem.dmi_uniform_ms,
                problem.demag_tangent_matrix_row_major,
                problem.demag_tangent_matrix_value_count,
                demag_tangent_operator_source,
                problem.static_periodic_node_pairs,
                problem.static_periodic_node_pair_count,
                periodic_airbox_dynamic_demag,
                nullptr,
                0u,
                cpu_lin_phys != nullptr ? cpu_lin_phys->exchange_inv_mu0_ms_volume : nullptr,
                cpu_lin_phys != nullptr ? cpu_lin_phys->exchange_inv_mu0_ms_volume_len : 0,
                cpu_lin_phys != nullptr ? cpu_lin_phys->static_h_eff_parallel_a_per_m : nullptr,
                cpu_lin_phys != nullptr ? cpu_lin_phys->static_h_eff_parallel_a_per_m_len : 0,
            });
    const LinearizedDynamicPencil mfem_pencil =
        LinearizedDynamicPencil::from_real_callbacks(
            dynamic_pencil_metadata_from_legacy_gamma0(
                request.solve_request.operator_request.gamma0,
                request.phase_convention),
            tangent_dof_count,
            LinearizedDynamicPencilRealCallbacks{
                &adapter,
                apply_mfem_production_cpu_canonical_l,
                apply_mfem_production_cpu_canonical_b_alpha,
                nullptr,
                nullptr,
                apply_mfem_production_cpu_canonical_pencil,
            },
            mfem_dependency_digest,
            "mfem_linearized_cpu_jvp.v1");

    ProductionCpuDrivenResponseResult production_result{};
    ProductionCpuDrivenResponseProblem production_problem{
            tangent_dof_count,
            request.solve_request.frequencies_hz,
            request.solve_request.frequency_count,
            drive_real,
            apply_mfem_production_cpu_stiffness,
            apply_mfem_production_cpu_mass,
            nullptr,
            nullptr,
            &adapter,
            solver_relative_tolerance,
            solver_max_iterations,
            solver_restart_iterations,
            response_real.data(),
            response_imag.data(),
            tangent_dof_count * request.solve_request.frequency_count,
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            request.solve_request.frequency_count,
            request.cancel_requested,
            request.cancel_user_data,
            request.progress_callback,
            request.progress_user_data,
            drive_imag,
            angular_frequency_sign(request.phase_convention),
            floquet_phase_projection ? project_floquet_phase_block : nullptr,
            floquet_phase_projection
                ? const_cast<DrivenFrequencyResponseSolveRequest *>(&request)
                : nullptr,
            solver_progress_interval,
            adapter.graph_preconditioner_enabled ?
                apply_mfem_tangent_graph_demag_coarse_right_preconditioner :
                adapter.demag_coarse_preconditioner_enabled ?
                apply_mfem_tangent_demag_coarse_right_preconditioner :
                adapter.block_jacobi_preconditioner_enabled ?
                apply_mfem_tangent_block_jacobi_right_preconditioner :
                nullptr,
            (adapter.graph_preconditioner_enabled ||
             adapter.demag_coarse_preconditioner_enabled ||
             adapter.block_jacobi_preconditioner_enabled)
                ? &adapter
                : nullptr,
            adapter.graph_preconditioner_enabled ?
                "mfem_tangent_graph_demag_coarse_right" :
                adapter.demag_coarse_preconditioner_enabled ?
                "mfem_tangent_demag_coarse_right" :
                adapter.block_jacobi_preconditioner_enabled ?
                "mfem_tangent_block_jacobi_right" :
                nullptr,
            periodic_airbox_dynamic_demag
                ? request.periodic_airbox_delta_m_tangent_dof_count
                : 0,
            periodic_airbox_dynamic_demag
                ? request.periodic_airbox_delta_phi_dof_count
                : 0,
            periodic_airbox_dynamic_demag
                ? "magnetic_only_demag_tangent_provider"
                : nullptr,
            solver_absolute_tolerance,
        };
    production_problem.linearized_dynamic_pencil = &mfem_pencil;
    ProductionCpuMomentDiagnostics metrics{};
    if (projection && projection->calibrated && cpu_lin_phys &&
        !periodic_airbox_dynamic_demag && !static_periodic_projection && !floquet_phase_projection &&
        cpu_lin_phys->observable_node_volumes_m3 &&
        cpu_lin_phys->observable_node_volumes_m3_len == problem.node_count &&
        tangent_dof_count % 2 == 0 && tangent_dof_count / 2 == problem.node_count) {
        metrics.dynamic_demag_apply_count = &adapter.dynamic_demag_apply_count;
        metrics.node_count = problem.node_count;
        if (projection->control_moments_am2) {
            // v3/v4 retain the original one-sided integrals, including
            // interface contributions. Never reconstruct those via W/V.
            if (projection->control_moment_count == metrics.node_count) {
                metrics.control_moments_am2 = projection->control_moments_am2;
                production_problem.moment_diagnostics = &metrics;
            }
        } else if (!problem.observable_ms_field && problem.observable_uniform_ms > 0. &&
                   std::isfinite(problem.observable_uniform_ms)) {
            // v2 carries the uniform physical volume through the open row.
            metrics.node_volumes_m3 = cpu_lin_phys->observable_node_volumes_m3;
            metrics.uniform_ms = problem.observable_uniform_ms;
            production_problem.moment_diagnostics = &metrics;
        }
    }
    const auto variant = (request.reserved_contract_flags &
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK) >>
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
    const bool use_ras = variant == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS;
    const bool use_fp32 = variant == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32;
    BernsteinRasStats ras_stats;
    BernsteinFp32Stats fp32_stats;
    char transfer_metadata[1024]{};
    std::uint64_t coupled_workspace = 0;
    if (transfer) {
        const auto vertices = transfer->coarse().volume_m3.size();
        const auto rows = transfer->fine().volume_m3.size();
        std::snprintf(transfer_metadata, sizeof(transfer_metadata),
            "\"requested_solver_preconditioner\":\"%s\","
            "\"preconditioning_side\":\"right\","
            "\"bernstein_coarse_vertices\":%llu,\"bernstein_active_edges\":%llu,",
            use_fp32 ? "bernstein_poisson_fp32" :
            use_ras ? "bernstein_poisson_ras" : poisson ? "bernstein_poisson" : "bernstein_two_level",
            static_cast<unsigned long long>(vertices),
            static_cast<unsigned long long>(rows - vertices));
    }
    const FrequencyDomainStatus solve_status = poisson
        ? solve_bernstein_poisson_cpu(production_problem, request,
              adapter.block_jacobi_effective_field_blocks, *transfer, *poisson,
              coupled_workspace, &production_result, use_ras ? &ras_stats : nullptr,
              use_fp32 ? &fp32_stats : nullptr, preconditioner_workspace_bytes)
        : transfer ? solve_bernstein_two_level_cpu(production_problem, request,
              adapter.block_jacobi_effective_field_blocks, *transfer, &production_result)
        : solve_production_cpu_driven_response(production_problem, &production_result);
    if (poisson) {
        const auto used = std::strlen(transfer_metadata);
        std::snprintf(transfer_metadata + used, sizeof(transfer_metadata) - used,
            "\"bernstein_poisson_free_dofs\":%llu,\"bernstein_poisson_coarse_dofs\":%u,"
            "\"bernstein_poisson_workspace_bytes\":%llu,\"bernstein_poisson_budget_bytes\":%llu,",
            static_cast<unsigned long long>(poisson->q_vertices.size()),
            static_cast<unsigned>(poisson->coarse_count),
            static_cast<unsigned long long>(coupled_workspace),
            static_cast<unsigned long long>(preconditioner_workspace_bytes));
        if (use_fp32) {
            const auto offset = std::strlen(transfer_metadata);
            std::snprintf(transfer_metadata + offset, sizeof(transfer_metadata) - offset,
                "\"bernstein_fp32_dofs\":%llu,\"bernstein_fp32_factor_count\":%llu,"
                "\"bernstein_fp32_apply_count\":%llu,\"bernstein_fp32_factor_bytes\":%llu,"
                "\"bernstein_fp32_peak_estimate_bytes\":%llu,",
                static_cast<unsigned long long>(fp32_stats.dofs),
                static_cast<unsigned long long>(fp32_stats.factor_count),
                static_cast<unsigned long long>(fp32_stats.apply_count),
                static_cast<unsigned long long>(fp32_stats.factor_bytes),
                static_cast<unsigned long long>(fp32_stats.peak_estimate_bytes));
        }
        if (use_ras) {
            const auto offset = std::strlen(transfer_metadata);
            std::snprintf(transfer_metadata + offset, sizeof(transfer_metadata) - offset,
                "\"bernstein_ras_parts\":%u,\"bernstein_ras_max_dofs\":%u,"
                "\"bernstein_ras_cached_parts\":%u,\"bernstein_ras_refactor_count\":%llu,"
                "\"bernstein_ras_peak_estimate_bytes\":%llu,",
                static_cast<unsigned>(ras_stats.parts), static_cast<unsigned>(ras_stats.max_dofs),
                static_cast<unsigned>(ras_stats.cached_parts),
                static_cast<unsigned long long>(ras_stats.refactor_count),
                static_cast<unsigned long long>(ras_stats.peak_estimate_bytes));
        }
    }
    if (transfer && solve_status == FrequencyDomainStatus::ok) {
        const auto count = production_result.right_preconditioner_apply_count;
        if (!production_result.right_preconditioner_applied || !count ||
            (use_fp32 && fp32_stats.apply_count != count)) {
            result.status = FrequencyDomainStatus::operator_error;
            assign_result_strings(result, "Two-level preconditioner was not applied, fallback=none",
                status_diagnostics_json(result.status), status_result_json(result.status), "");
            return result.status;
        }
        // Interrupts and failures already emit this counter separately.
        const auto used = std::strlen(transfer_metadata);
        std::snprintf(transfer_metadata + used, sizeof(transfer_metadata) - used,
            "\"right_preconditioner_apply_count\":%llu,", static_cast<unsigned long long>(count));
    }
    DrivenFrequencyResponseSolveRequest artifact_request = request;
    artifact_request.mfem_validation_problem.drive_real = drive_real;
    artifact_request.mfem_validation_problem.drive_imag = drive_imag;
    if (solve_status == FrequencyDomainStatus::interrupted) {
        MfemDrivenResponseValidationResult artifact_result{};
        artifact_result.completed_frequency_count = production_result.completed_frequency_count;
        artifact_result.response_dof_count = production_result.response_dof_count;
        artifact_result.response_frequency_count = production_result.completed_frequency_count;
        artifact_result.max_frequency_hz = production_result.max_frequency_hz;
        artifact_result.max_abs_response = production_result.max_abs_response;
        artifact_result.total_iteration_count = production_result.total_iteration_count;
        artifact_result.max_iterations_for_frequency =
            production_result.max_iterations_for_frequency;
        artifact_result.restart_iterations_for_frequency =
            production_result.restart_iterations_for_frequency;
        artifact_result.progress_interval_iterations =
            production_result.progress_interval_iterations;
        copy_production_cpu_preconditioner_diagnostics(production_result, artifact_result);
        artifact_result.solver_relative_tolerance =
            production_result.solver_relative_tolerance;
        artifact_result.solver_absolute_tolerance =
            production_result.solver_absolute_tolerance;
        artifact_result.rhs_l2_norm = production_result.rhs_l2_norm;
        artifact_result.initial_residual_l2_norm =
            production_result.initial_residual_l2_norm;
        artifact_result.initial_relative_residual_l2_norm =
            production_result.initial_relative_residual_l2_norm;
        artifact_result.residual_l2_norm = production_result.residual_l2_norm;
        artifact_result.relative_residual_l2_norm = production_result.relative_residual_l2_norm;
        artifact_result.minimum_tracked_relative_residual_l2_norm =
            production_result.minimum_tracked_relative_residual_l2_norm;
        artifact_result.minimum_tracked_relative_residual_iteration =
            production_result.minimum_tracked_relative_residual_iteration;
        artifact_result.last_tracked_relative_residual_l2_norm =
            production_result.last_tracked_relative_residual_l2_norm;
        artifact_result.last_recomputed_relative_residual_l2_norm =
            production_result.last_recomputed_relative_residual_l2_norm;
        artifact_result.residual_growth_factor =
            production_result.residual_growth_factor;
        copy_demag_tangent_linearity_diagnostics(
            demag_tangent_probe_result,
            artifact_result);
        char diagnostics_json[4712]{};
        ResponseJsonWithPath<512> result_json{};
        ResponseArtifactPath manifest_path{};
        char artifact_error[128]{};
        const FrequencyDomainStatus artifact_status = write_mfem_validation_artifacts(
            artifact_request,
            artifact_result,
            response_real.data(),
            response_imag.data(),
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            "interrupted",
            false,
            manifest_path,
            artifact_error, false, nullptr, nullptr, projection, production_problem.moment_diagnostics);
        if (artifact_status != FrequencyDomainStatus::ok) {
            result.status = artifact_status;
            assign_result_strings(
                result,
                artifact_error,
                status_diagnostics_json(FrequencyDomainStatus::unavailable),
                status_result_json(FrequencyDomainStatus::unavailable),
                "");
            return result.status;
        }
        const std::uint64_t written_artifacts =
            has_output_directory(request.output_directory) && request.write_partial_artifacts ?
            production_result.completed_frequency_count :
            0;
        const std::string demag_tangent_linearity_json =
            demag_tangent_linearity_diagnostics_json(
                demag_tangent_probe_result,
                artifact_error);
        const int diagnostics_written = std::snprintf(
            diagnostics_json,
            sizeof(diagnostics_json),
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"solver_engine\":\"native_fem_mfem_driven_response\","
            "\"status\":\"interrupted\","
            "\"complete\":false,"
            "\"requested_execution_lane\":\"production_cpu\","
            "\"production_solver_requested\":true,"
            "\"production_solver_available\":true,"
            "\"validation_fallback_used\":false,"
            "\"matrix_free_solver\":true,"
            "\"linearized_dynamic_pencil_digest\":\"%s\","
            "\"demag_tangent_operator_source\":\"%s\","
            "%s"
            "\"krylov_solver\":\"gmres\","
            "%s\"krylov_preconditioner_kind\":\"%s\","
            "\"krylov_preconditioner_applied\":%s,"
            "\"krylov_preconditioner_setup_status\":\"%s\","
            "\"assembled_mfem_operator_solver\":false,"
            "\"requested_magnetostatic_bc\":\"%s\","
            "\"resolved_magnetostatic_bc\":\"%s\","
            "\"periodic_airbox_coupled_block_solver\":false,"
            "\"mfem_coupled_block_assembly\":false,"
            "\"static_periodic_projection\":%s,"
            "\"floquet_phase_projection\":%s,"
            "\"floquet_real_imag_mixing\":%s,"
            "\"static_periodic_node_pair_count\":%llu,"
            "\"static_periodic_frame_max_mismatch\":%.17g,"
            "\"static_periodic_drive_max_mismatch\":%.17g,"
            "\"partial_artifacts_available\":%s,"
            "\"completed_frequency_point_count\":%llu,"
            "\"total_iteration_count\":%llu,"
            "\"max_iterations_for_frequency\":%llu,"
            "\"restart_iterations_for_frequency\":%llu,"
            "\"progress_interval_iterations\":%llu,"
            "\"operator_apply_count\":%llu,"
            "\"stiffness_apply_count\":%llu,"
            "\"mass_apply_count\":%llu,"
            "\"complex_stiffness_apply_count\":%llu,"
            "\"complex_mass_apply_count\":%llu,"
            "\"right_preconditioner_apply_count\":%llu,"
            "\"gmres_orthogonalization_count\":%llu,"
            "\"gmres_restart_count\":%llu,"
            "\"progress_callback_count\":%llu,"
            "\"written_frequency_point_artifacts\":%llu}",
            mfem_pencil.digest().c_str(),
            demag_tangent_operator_source,
            demag_tangent_linearity_json.c_str(),
            transfer_metadata, production_result.krylov_preconditioner,
            production_result.right_preconditioner_applied ? "true" : "false",
            production_result.right_preconditioner_applied ? "ok" : (transfer ? "failed" : "not_configured"),
            requested_magnetostatic_bc,
            resolved_magnetostatic_bc,
            static_periodic_projection ? "true" : "false",
            floquet_phase_projection ? "true" : "false",
            floquet_phase_projection ? "true" : "false",
            static_cast<unsigned long long>(problem.static_periodic_node_pair_count),
            static_periodic_frame_mismatch,
            static_periodic_drive_max_mismatch,
            written_artifacts > 0 ? "true" : "false",
            static_cast<unsigned long long>(production_result.completed_frequency_count),
            static_cast<unsigned long long>(production_result.total_iteration_count),
            static_cast<unsigned long long>(production_result.max_iterations_for_frequency),
            static_cast<unsigned long long>(production_result.restart_iterations_for_frequency),
            static_cast<unsigned long long>(production_result.progress_interval_iterations),
            static_cast<unsigned long long>(production_result.operator_apply_count),
            static_cast<unsigned long long>(production_result.stiffness_apply_count),
            static_cast<unsigned long long>(production_result.mass_apply_count),
            static_cast<unsigned long long>(
                production_result.complex_stiffness_apply_count),
            static_cast<unsigned long long>(
                production_result.complex_mass_apply_count),
            static_cast<unsigned long long>(
                production_result.right_preconditioner_apply_count),
            static_cast<unsigned long long>(
                production_result.gmres_orthogonalization_count),
            static_cast<unsigned long long>(production_result.gmres_restart_count),
            static_cast<unsigned long long>(production_result.progress_callback_count),
            static_cast<unsigned long long>(written_artifacts));
        const int result_written = std::snprintf(
            result_json,
            sizeof(result_json),
            "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
            "\"status\":\"interrupted\","
            "\"completed_frequency_count\":%llu,"
            "\"written_frequency_point_artifacts\":%llu,"
            "\"requested_execution_lane\":\"production_cpu\","
            "\"partial_artifacts_available\":%s,"
            "\"artifact_manifest_path\":\"%s\"}",
            static_cast<unsigned long long>(production_result.completed_frequency_count),
            static_cast<unsigned long long>(written_artifacts),
            written_artifacts > 0 ? "true" : "false",
            escape_json_string(manifest_path).c_str());
        if (diagnostics_written < 0 ||
            result_written < 0 ||
            static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
            static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "MFEM production CPU interrupted result JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::unavailable),
                status_result_json(FrequencyDomainStatus::unavailable),
                "");
            return result.status;
        }

        result.status = FrequencyDomainStatus::interrupted;
        result.completed_frequency_count = production_result.completed_frequency_count;
        result.written_frequency_point_artifacts = written_artifacts;
        assign_result_strings(
            result,
            production_result.error_message,
            diagnostics_json,
            result_json,
            manifest_path);
        return result.status;
    }
    if (solve_status != FrequencyDomainStatus::ok) {
        MfemDrivenResponseValidationResult artifact_result{};
        artifact_result.completed_frequency_count = production_result.completed_frequency_count;
        artifact_result.response_dof_count = production_result.response_dof_count;
        artifact_result.response_frequency_count = production_result.completed_frequency_count;
        artifact_result.max_frequency_hz = production_result.max_frequency_hz;
        artifact_result.max_abs_response = production_result.max_abs_response;
        artifact_result.total_iteration_count = production_result.total_iteration_count;
        artifact_result.max_iterations_for_frequency =
            production_result.max_iterations_for_frequency;
        artifact_result.restart_iterations_for_frequency =
            production_result.restart_iterations_for_frequency;
        artifact_result.progress_interval_iterations =
            production_result.progress_interval_iterations;
        artifact_result.solver_relative_tolerance =
            production_result.solver_relative_tolerance;
        artifact_result.solver_absolute_tolerance =
            production_result.solver_absolute_tolerance;
        artifact_result.rhs_l2_norm = production_result.rhs_l2_norm;
        artifact_result.initial_residual_l2_norm =
            production_result.initial_residual_l2_norm;
        artifact_result.initial_relative_residual_l2_norm =
            production_result.initial_relative_residual_l2_norm;
        artifact_result.residual_l2_norm = production_result.residual_l2_norm;
        artifact_result.relative_residual_l2_norm = production_result.relative_residual_l2_norm;
        artifact_result.minimum_tracked_relative_residual_l2_norm =
            production_result.minimum_tracked_relative_residual_l2_norm;
        artifact_result.minimum_tracked_relative_residual_iteration =
            production_result.minimum_tracked_relative_residual_iteration;
        artifact_result.last_tracked_relative_residual_l2_norm =
            production_result.last_tracked_relative_residual_l2_norm;
        artifact_result.last_recomputed_relative_residual_l2_norm =
            production_result.last_recomputed_relative_residual_l2_norm;
        artifact_result.residual_growth_factor =
            production_result.residual_growth_factor;
        copy_production_cpu_preconditioner_diagnostics(production_result, artifact_result);
        copy_demag_tangent_linearity_diagnostics(
            demag_tangent_probe_result,
            artifact_result);
        ResponseArtifactPath manifest_path{};
        char artifact_error[128]{};
        const FrequencyDomainStatus artifact_status = write_mfem_validation_artifacts(
            artifact_request,
            artifact_result,
            response_real.data(),
            response_imag.data(),
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            status_to_string(solve_status),
            false,
            manifest_path,
            artifact_error, false, nullptr, nullptr, projection, production_problem.moment_diagnostics);
        if (artifact_status != FrequencyDomainStatus::ok) {
            result.status = artifact_status;
            assign_result_strings(
                result,
                artifact_error,
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }

        char diagnostics_json[4712]{};
        ResponseJsonWithPath<512> result_json{};
        const bool failure_artifacts_available =
            has_output_directory(request.output_directory) && request.write_partial_artifacts;
        const std::string demag_tangent_linearity_json =
            demag_tangent_linearity_diagnostics_json(
                demag_tangent_probe_result,
                artifact_error);
        const int diagnostics_written = std::snprintf(
            diagnostics_json,
            sizeof(diagnostics_json),
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"solver_engine\":\"native_fem_mfem_driven_response\","
            "\"status\":\"%s\","
            "\"complete\":false,"
            "\"requested_execution_lane\":\"production_cpu\","
            "\"production_solver_requested\":true,"
            "\"production_solver_available\":true,"
            "\"validation_fallback_used\":false,"
            "\"matrix_free_solver\":true,"
            "\"linearized_dynamic_pencil_digest\":\"%s\","
            "\"demag_tangent_operator_source\":\"%s\","
            "%s"
            "\"krylov_solver\":\"gmres\","
            "%s\"krylov_preconditioner_kind\":\"%s\","
            "\"krylov_preconditioner_applied\":%s,"
            "\"krylov_preconditioner_setup_status\":\"%s\","
            "\"assembled_mfem_operator_solver\":false,"
            "\"requested_magnetostatic_bc\":\"%s\","
            "\"resolved_magnetostatic_bc\":\"%s\","
            "\"periodic_airbox_coupled_block_solver\":false,"
            "\"mfem_coupled_block_assembly\":false,"
            "\"static_periodic_projection\":%s,"
            "\"floquet_phase_projection\":%s,"
            "\"floquet_real_imag_mixing\":%s,"
            "\"static_periodic_node_pair_count\":%llu,"
            "\"static_periodic_frame_max_mismatch\":%.17g,"
            "\"static_periodic_drive_max_mismatch\":%.17g,"
            "\"partial_artifacts_available\":%s,"
            "\"completed_frequency_point_count\":%llu,"
            "\"written_frequency_point_artifacts\":0,"
            "\"tangent_dof_count\":%llu,"
            "\"total_iteration_count\":%llu,"
            "\"max_iterations_for_frequency\":%llu,"
            "\"restart_iterations_for_frequency\":%llu,"
            "\"progress_interval_iterations\":%llu,"
            "\"operator_apply_count\":%llu,"
            "\"stiffness_apply_count\":%llu,"
            "\"mass_apply_count\":%llu,"
            "\"complex_stiffness_apply_count\":%llu,"
            "\"complex_mass_apply_count\":%llu,"
            "\"right_preconditioner_apply_count\":%llu,"
            "\"gmres_orthogonalization_count\":%llu,"
            "\"gmres_restart_count\":%llu,"
            "\"progress_callback_count\":%llu,"
            "\"solver_relative_tolerance\":%.17g,"
            "\"solver_absolute_tolerance\":%.17g,"
            "\"rhs_l2_norm\":%.17g,"
            "\"initial_residual_l2_norm\":%.17g,"
            "\"initial_relative_residual_l2_norm\":%.17g,"
            "\"minimum_tracked_relative_residual_l2_norm\":%.17g,"
            "\"minimum_tracked_relative_residual_iteration\":%llu,"
            "\"last_tracked_relative_residual_l2_norm\":%.17g,"
            "\"last_recomputed_relative_residual_l2_norm\":%.17g,"
            "\"stop_reason\":\"%s\","
            "\"stagnation_detected\":%s,"
            "\"stagnation_iteration\":%llu,"
            "\"stagnation_relative_residual_ratio\":%.17g,"
            "\"residual_growth_factor\":%.17g,"
            "\"residual_l2_norm\":%.17g,"
            "\"relative_residual_l2_norm\":%.17g}",
            status_to_string(solve_status),
            mfem_pencil.digest().c_str(),
            demag_tangent_operator_source,
            demag_tangent_linearity_json.c_str(),
            transfer_metadata, production_result.krylov_preconditioner,
            production_result.right_preconditioner_applied ? "true" : "false",
            production_result.right_preconditioner_applied ? "ok" : (transfer ? "failed" : "not_configured"),
            requested_magnetostatic_bc,
            resolved_magnetostatic_bc,
            static_periodic_projection ? "true" : "false",
            floquet_phase_projection ? "true" : "false",
            floquet_phase_projection ? "true" : "false",
            static_cast<unsigned long long>(problem.static_periodic_node_pair_count),
            static_periodic_frame_mismatch,
            static_periodic_drive_max_mismatch,
            failure_artifacts_available ? "true" : "false",
            static_cast<unsigned long long>(production_result.completed_frequency_count),
            static_cast<unsigned long long>(tangent_dof_count),
            static_cast<unsigned long long>(production_result.total_iteration_count),
            static_cast<unsigned long long>(production_result.max_iterations_for_frequency),
            static_cast<unsigned long long>(production_result.restart_iterations_for_frequency),
            static_cast<unsigned long long>(production_result.progress_interval_iterations),
            static_cast<unsigned long long>(production_result.operator_apply_count),
            static_cast<unsigned long long>(production_result.stiffness_apply_count),
            static_cast<unsigned long long>(production_result.mass_apply_count),
            static_cast<unsigned long long>(
                production_result.complex_stiffness_apply_count),
            static_cast<unsigned long long>(
                production_result.complex_mass_apply_count),
            static_cast<unsigned long long>(
                production_result.right_preconditioner_apply_count),
            static_cast<unsigned long long>(
                production_result.gmres_orthogonalization_count),
            static_cast<unsigned long long>(production_result.gmres_restart_count),
            static_cast<unsigned long long>(production_result.progress_callback_count),
            production_result.solver_relative_tolerance,
            production_result.solver_absolute_tolerance,
            production_result.rhs_l2_norm,
            production_result.initial_residual_l2_norm,
            production_result.initial_relative_residual_l2_norm,
            production_result.minimum_tracked_relative_residual_l2_norm,
            static_cast<unsigned long long>(
                production_result.minimum_tracked_relative_residual_iteration),
            production_result.last_tracked_relative_residual_l2_norm,
            production_result.last_recomputed_relative_residual_l2_norm,
            gmres_stop_reason(
                false,
                production_result.stagnation_detected,
                production_result.residual_consistency_degraded,
                production_result.max_iterations_for_frequency,
                solver_max_iterations),
            production_result.stagnation_detected ? "true" : "false",
            static_cast<unsigned long long>(production_result.stagnation_iteration),
            production_result.stagnation_relative_residual_ratio,
            production_result.residual_growth_factor,
            production_result.residual_l2_norm,
            production_result.relative_residual_l2_norm);
        const int result_written = std::snprintf(
            result_json,
            sizeof(result_json),
            "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
            "\"status\":\"%s\","
            "\"completed_frequency_count\":%llu,"
            "\"written_frequency_point_artifacts\":0,"
            "\"requested_execution_lane\":\"production_cpu\","
            "\"partial_artifacts_available\":%s,"
            "\"artifact_manifest_path\":\"%s\"}",
            status_to_string(solve_status),
            static_cast<unsigned long long>(production_result.completed_frequency_count),
            failure_artifacts_available ? "true" : "false",
            escape_json_string(manifest_path).c_str());
        if (diagnostics_written < 0 ||
            result_written < 0 ||
            static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
            static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "MFEM production CPU failure result JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }
        result.status = solve_status;
        result.completed_frequency_count = production_result.completed_frequency_count;
        result.written_frequency_point_artifacts = 0;
        assign_result_strings(
            result,
            production_result.error_message,
            diagnostics_json,
            result_json,
            manifest_path);
        return result.status;
    }

    MfemDrivenResponseValidationResult artifact_result{};
    artifact_result.completed_frequency_count = production_result.completed_frequency_count;
    artifact_result.response_dof_count = production_result.response_dof_count;
    artifact_result.response_frequency_count = production_result.completed_frequency_count;
    artifact_result.max_frequency_hz = production_result.max_frequency_hz;
    artifact_result.max_abs_response = production_result.max_abs_response;
    artifact_result.total_iteration_count = production_result.total_iteration_count;
    artifact_result.max_iterations_for_frequency =
        production_result.max_iterations_for_frequency;
    artifact_result.restart_iterations_for_frequency =
        production_result.restart_iterations_for_frequency;
    artifact_result.progress_interval_iterations =
        production_result.progress_interval_iterations;
    artifact_result.solver_relative_tolerance =
        production_result.solver_relative_tolerance;
    artifact_result.solver_absolute_tolerance =
        production_result.solver_absolute_tolerance;
    artifact_result.rhs_l2_norm = production_result.rhs_l2_norm;
    artifact_result.initial_residual_l2_norm =
        production_result.initial_residual_l2_norm;
    artifact_result.initial_relative_residual_l2_norm =
        production_result.initial_relative_residual_l2_norm;
    artifact_result.residual_l2_norm = production_result.residual_l2_norm;
    artifact_result.relative_residual_l2_norm = production_result.relative_residual_l2_norm;
    artifact_result.minimum_tracked_relative_residual_l2_norm =
        production_result.minimum_tracked_relative_residual_l2_norm;
    artifact_result.minimum_tracked_relative_residual_iteration =
        production_result.minimum_tracked_relative_residual_iteration;
    artifact_result.last_tracked_relative_residual_l2_norm =
        production_result.last_tracked_relative_residual_l2_norm;
    artifact_result.last_recomputed_relative_residual_l2_norm =
        production_result.last_recomputed_relative_residual_l2_norm;
    artifact_result.residual_growth_factor =
        production_result.residual_growth_factor;
    copy_production_cpu_preconditioner_diagnostics(production_result, artifact_result);
    copy_demag_tangent_linearity_diagnostics(
        demag_tangent_probe_result,
        artifact_result);
    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const FrequencyDomainStatus artifact_status = write_mfem_validation_artifacts(
        artifact_request,
        artifact_result,
        response_real.data(),
        response_imag.data(),
        residual_l2_norm.data(),
        relative_residual_l2_norm.data(),
        "ok",
        true,
        manifest_path,
        artifact_error, false, nullptr, nullptr, projection, production_problem.moment_diagnostics);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }
    const std::uint64_t written_artifacts = has_output_directory(request.output_directory) ?
        production_result.completed_frequency_count :
        0;
    const std::string direct_coupled_block_norms_json =
        coupled_block_norms_diagnostics_json(artifact_result, artifact_error);
    const std::string demag_tangent_linearity_json =
        demag_tangent_linearity_diagnostics_json(
            demag_tangent_probe_result,
            artifact_error);

    const std::string probe_json = right_preconditioner_probe_json(production_result, artifact_error);
    char diagnostics_json[5120]{};
    ResponseJsonWithPath<768> result_json{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"requested_execution_lane\":\"production_cpu\","
        "\"production_solver_requested\":true,"
        "\"production_solver_available\":true,"
        "\"validation_fallback_used\":false,"
        "\"matrix_free_solver\":true,"
        "\"linearized_dynamic_pencil_digest\":\"%s\","
        "\"demag_tangent_operator_source\":\"%s\","
        "%s%s"
        "\"krylov_solver\":\"gmres\","
        "%s\"krylov_preconditioner_kind\":\"%s\","
        "\"krylov_preconditioner_applied\":%s,"
        "\"krylov_preconditioner_setup_status\":\"%s\","
        "\"assembled_mfem_operator_solver\":false,"
        "\"requested_magnetostatic_bc\":\"%s\","
        "\"resolved_magnetostatic_bc\":\"%s\","
        "\"periodic_airbox_coupled_block_solver\":false,"
        "\"mfem_coupled_block_assembly\":false,"
        "%s"
        "\"static_periodic_projection\":%s,"
        "\"floquet_phase_projection\":%s,"
        "\"floquet_real_imag_mixing\":%s,"
        "\"static_periodic_node_pair_count\":%llu,"
        "\"static_periodic_frame_max_mismatch\":%.17g,"
        "\"static_periodic_drive_max_mismatch\":%.17g,"
        "\"completed_frequency_point_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"tangent_dof_count\":%llu,"
        "\"total_iteration_count\":%llu,"
        "\"max_iterations_for_frequency\":%llu,"
        "\"relative_residual_l2_norm\":%.17g}",
        mfem_pencil.digest().c_str(),
        demag_tangent_operator_source,
        demag_tangent_linearity_json.c_str(),
        probe_json.c_str(),
        transfer_metadata, production_result.krylov_preconditioner,
        production_result.right_preconditioner_applied ? "true" : "false",
        production_result.right_preconditioner_applied ? "ok" : (transfer ? "failed" : "not_configured"),
        requested_magnetostatic_bc,
        resolved_magnetostatic_bc,
        direct_coupled_block_norms_json.c_str(),
        static_periodic_projection ? "true" : "false",
        floquet_phase_projection ? "true" : "false",
        floquet_phase_projection ? "true" : "false",
        static_cast<unsigned long long>(problem.static_periodic_node_pair_count),
        static_periodic_frame_mismatch,
        static_periodic_drive_max_mismatch,
        static_cast<unsigned long long>(production_result.completed_frequency_count),
        static_cast<unsigned long long>(written_artifacts),
        static_cast<unsigned long long>(tangent_dof_count),
        static_cast<unsigned long long>(production_result.total_iteration_count),
        static_cast<unsigned long long>(production_result.max_iterations_for_frequency),
        production_result.relative_residual_l2_norm);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"ok\","
        "\"completed_frequency_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"requested_execution_lane\":\"production_cpu\","
        "\"demag_tangent_operator_source\":\"%s\","
        "\"max_frequency_hz\":%.17g,"
        "\"max_abs_response\":%.17g,"
        "\"relative_residual_l2_norm\":%.17g,"
        "\"artifact_manifest_path\":\"%s\"}",
        static_cast<unsigned long long>(production_result.completed_frequency_count),
        static_cast<unsigned long long>(written_artifacts),
        demag_tangent_operator_source,
        production_result.max_frequency_hz,
        production_result.max_abs_response,
        production_result.relative_residual_l2_norm,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "MFEM production CPU response result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::ok;
    result.completed_frequency_count = production_result.completed_frequency_count;
    result.written_frequency_point_artifacts = written_artifacts;
    assign_result_strings(
        result,
        "",
        diagnostics_json,
        result_json,
        manifest_path);
    return result.status;
}

std::string included_operator_terms_json(
    const DrivenFrequencyResponseMfemValidationProblem &problem)
{
    std::string terms = "[";
    bool first = true;
    auto append = [&terms, &first](const char *term) {
        if (!first) {
            terms += ",";
        }
        terms += "\"";
        terms += term;
        terms += "\"";
        first = false;
    };
    if (problem.descriptor.exchange_enabled) {
        append("exchange");
    }
    if (problem.descriptor.zeeman_enabled) {
        append("zeeman");
    }
    if (problem.descriptor.uniaxial_anisotropy_enabled) {
        append("uniaxial_anisotropy");
    }
    if (problem.descriptor.demag_enabled || has_mfem_demag_tangent_operator(problem)) {
        append("demag");
    }
    if (problem.descriptor.dmi_enabled || problem.dmi_element_count > 0) {
        append("dmi");
    }
    terms += "]";
    return terms;
}

FrequencyDomainStatus solve_mfem_production_gpu_unavailable(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result,
    const char *unsupported_reason,
    const char *message) noexcept
{
    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const FrequencyDomainStatus artifact_status = write_unavailable_response_artifacts(
        request,
        message,
        unsupported_reason,
        manifest_path,
        artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }
    const bool floquet_airbox =
        request.requires_floquet_airbox_dynamic_demag;
    const bool periodic_airbox =
        !floquet_airbox &&
        (request.requires_periodic_airbox_dynamic_demag ||
         request.magnetostatic_periodic_constraint_set_count > 0);
    const char *requested_magnetic_bc = "open";
    const char *requested_magnetostatic_bc = "open";
    if (floquet_airbox) {
        requested_magnetic_bc = "floquet";
        requested_magnetostatic_bc = "floquet_airbox";
    } else if (periodic_airbox) {
        requested_magnetic_bc = "periodic";
        requested_magnetostatic_bc = "periodic_airbox_k0";
    }
    char diagnostics_json[2048]{};
    ResponseJsonWithPath<1024> result_json{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"unavailable\","
        "\"complete\":false,"
        "\"requested_execution_lane\":\"production_gpu\","
        "\"resolved_execution_lane\":\"unavailable\","
        "\"requested_magnetic_bc\":\"%s\","
        "\"resolved_magnetic_bc\":\"unavailable\","
        "\"requested_magnetostatic_bc\":\"%s\","
        "\"resolved_magnetostatic_bc\":\"unavailable\","
        "\"unsupported_reason\":\"%s\","
        "\"error_message\":\"%s\","
        "\"production_solver_requested\":true,"
        "\"production_solver_available\":false,"
        "\"validation_fallback_used\":false,"
        "\"dense_block_real_solver\":false,"
        "\"completed_frequency_point_count\":0,"
        "\"written_frequency_point_artifacts\":0}",
        requested_magnetic_bc,
        requested_magnetostatic_bc,
        unsupported_reason,
        message);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"unavailable\","
        "\"completed_frequency_count\":0,"
        "\"written_frequency_point_artifacts\":0,"
        "\"requested_execution_lane\":\"production_gpu\","
        "\"resolved_execution_lane\":\"unavailable\","
        "\"unsupported_reason\":\"%s\","
        "\"validation_fallback_used\":false,"
        "\"artifact_manifest_path\":\"%s\"}",
        unsupported_reason,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "MFEM production GPU unavailable result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }
    result.status = FrequencyDomainStatus::unavailable;
    assign_result_strings(result, message, diagnostics_json, result_json, manifest_path);
    return result.status;
}

const char *gpu_direct_policy_requested_solver_method_name(
    DrivenFrequencyResponseGpuDirectPolicy policy) noexcept
{
    switch (policy) {
    case DrivenFrequencyResponseGpuDirectPolicy::Required:
        return "gpu_sparse_direct";
    case DrivenFrequencyResponseGpuDirectPolicy::Disabled:
        return "gpu_operator_host_krylov";
    case DrivenFrequencyResponseGpuDirectPolicy::Auto:
    default:
        return "auto";
    }
}

std::string build_cudss_success_diagnostics_fields_json(
    const DrivenFrequencyResponseSolveRequest &request,
    const DrivenResponseCudssOutcome &outcome)
{
    char buffer[1024]{};
    std::snprintf(
        buffer,
        sizeof(buffer),
        "\"requested_solver_method\":\"%s\","
        "\"resolved_solver_method\":\"gpu_sparse_direct_cudss\","
        "\"direct_solver_package\":\"nvidia_cudss\","
        "\"matrix_type\":\"general_complex_f64\","
        "\"symbolic_analysis_count\":%llu,"
        "\"numeric_factorization_count\":%llu,"
        "\"estimated_peak_device_bytes\":%llu,"
        "\"device_budget_bytes\":%llu,"
        "\"max_magnetic_relative_residual_l2\":%.17g,"
        "\"max_poisson_relative_residual_l2\":%.17g,"
        "\"gpu_device_resident_solver\":true,",
        gpu_direct_policy_requested_solver_method_name(request.gpu_direct_policy),
        static_cast<unsigned long long>(outcome.symbolic_analysis_count),
        static_cast<unsigned long long>(outcome.numeric_factorization_count),
        static_cast<unsigned long long>(outcome.estimated_peak_device_bytes),
        static_cast<unsigned long long>(outcome.device_budget_bytes),
        outcome.max_magnetic_relative_residual_l2,
        outcome.max_poisson_relative_residual_l2);
    return std::string(buffer);
}

std::string build_cudss_fallback_diagnostics_fields_json(
    const DrivenFrequencyResponseSolveRequest &request,
    const std::string &fallback_reason)
{
    char buffer[512]{};
    if (!fallback_reason.empty()) {
        const std::string escaped = escape_json_string(fallback_reason.c_str());
        std::snprintf(
            buffer,
            sizeof(buffer),
            "\"requested_solver_method\":\"%s\","
            "\"resolved_solver_method\":\"gpu_operator_host_krylov\","
            "\"solver_fallback_reason\":\"%s\",",
            gpu_direct_policy_requested_solver_method_name(request.gpu_direct_policy),
            escaped.c_str());
    } else {
        std::snprintf(
            buffer,
            sizeof(buffer),
            "\"requested_solver_method\":\"%s\","
            "\"resolved_solver_method\":\"gpu_operator_host_krylov\",",
            gpu_direct_policy_requested_solver_method_name(request.gpu_direct_policy));
    }
    return std::string(buffer);
}

FrequencyDomainStatus solve_mfem_production_gpu_problem(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const std::uint64_t tangent_dof_count =
        request.solve_request.operator_request.tangent_dof_count;
    if (!problem.enabled || problem.drive_real == nullptr) {
        return solve_mfem_production_gpu_unavailable(
            request,
            result,
            "missing_mfem_operator_payload",
            "native FEM frequency-domain production GPU requires an MFEM operator payload");
    }
    const bool demag_requested =
        problem.descriptor.demag_enabled ||
        request.solve_request.operator_request.demag_kind != FrequencyDomainDemagKind::none;
    if (demag_requested &&
        problem.apply_demag_tangent == nullptr &&
        problem.demag_tangent_matrix_row_major == nullptr &&
        request.demag_sparse_blocks == nullptr) {
        return solve_mfem_production_gpu_unavailable(
            request,
            result,
            "dynamic_demag_gpu_missing_tangent_provider",
            "native FEM frequency-domain production GPU dynamic demag requires a field-tangent provider, exported sparse Poisson blocks, or explicit demag tangent matrix");
    }
    if (request.magnetostatic_periodic_constraint_set_count > 0) {
        return solve_mfem_production_gpu_unavailable(
            request,
            result,
            "periodic_airbox_gpu_provider_route_required",
            "native FEM frequency-domain production GPU magnetostatic periodic airbox response must route through the matrix-free phi-consistency provider");
    }
    if (problem.descriptor.dmi_enabled &&
        driven_response_request_has_nonzero_floquet_metadata(request)) {
        return solve_mfem_production_gpu_unavailable(
            request,
            result,
            "dmi_gpu_nonzero_k_frequency_response_unsupported",
            "native FEM frequency-domain production GPU DMI currently supports open and k=0 static-periodic magnetic operators; nonzero-k Floquet DMI assembly is not implemented");
    }
    if (problem.descriptor.dmi_enabled) {
        const bool has_valid_uniform_ms =
            std::isfinite(problem.dmi_uniform_ms) && problem.dmi_uniform_ms > 0.0;
        bool has_valid_ms_field = problem.dmi_ms_field != nullptr;
        if (has_valid_ms_field) {
            for (std::uint64_t node = 0; node < problem.descriptor.node_count; ++node) {
                if (!std::isfinite(problem.dmi_ms_field[node]) ||
                    problem.dmi_ms_field[node] <= 0.0) {
                    has_valid_ms_field = false;
                    break;
                }
            }
        }
        if (problem.dmi_elements == nullptr ||
            problem.dmi_element_count == 0 ||
            problem.dmi_lumped_mass == nullptr ||
            (!has_valid_uniform_ms && !has_valid_ms_field)) {
            result.status = FrequencyDomainStatus::validation_error;
            assign_result_strings(
                result,
                "MFEM production GPU frequency response requires complete element DMI tangent payload",
                status_diagnostics_json(FrequencyDomainStatus::validation_error),
                status_result_json(FrequencyDomainStatus::validation_error),
                "");
            return result.status;
        }
    }
    if (problem.descriptor.tangent_dof_count != tangent_dof_count ||
        problem.layout.tangent_dof_count != tangent_dof_count ||
        problem.descriptor.node_count == 0 ||
        problem.nodes == nullptr) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "MFEM production GPU frequency response requires matching tangent layout and nodes",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }

    MfemProductionGpuOperatorAdapter adapter{};
    adapter.request = &request;
    adapter.stiffness_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.mass_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.demag_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    adapter.projected_tangent.resize(static_cast<std::size_t>(tangent_dof_count));
    const bool floquet_phase_projection =
        can_solve_floquet_projected_no_demag_response(request);
    char projection_error[128]{};
    if (!build_static_periodic_representatives(
            problem,
            adapter.static_periodic_representative_node,
            adapter.static_periodic_representative_count,
            projection_error)) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            projection_error,
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }
    if (request.magnetic_periodic_constraint_set_count > 0 &&
        adapter.static_periodic_representative_node.empty() &&
        !floquet_phase_projection) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "static periodic GPU frequency response requires node pair constraints",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }
    constexpr double static_periodic_tolerance = 1.0e-10;
    const double static_periodic_frame_mismatch =
        max_static_periodic_frame_mismatch(
            adapter.static_periodic_representative_node,
            problem);
    if (static_periodic_frame_mismatch > static_periodic_tolerance) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "static periodic GPU response requires matching equilibrium tangent frames",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }

    std::vector<double> response_real(static_cast<std::size_t>(tangent_dof_count * request.solve_request.frequency_count));
    std::vector<double> response_imag(static_cast<std::size_t>(tangent_dof_count * request.solve_request.frequency_count));
    std::vector<double> residual_l2_norm(static_cast<std::size_t>(request.solve_request.frequency_count));
    std::vector<double> relative_residual_l2_norm(static_cast<std::size_t>(request.solve_request.frequency_count));
    std::vector<double> projected_drive_real;
    std::vector<double> projected_drive_imag;
    const double *drive_real = problem.drive_real;
    const double *drive_imag = problem.drive_imag;
    const bool static_periodic_projection =
        !adapter.static_periodic_representative_node.empty();
    double static_periodic_drive_max_mismatch = 0.0;
    if (static_periodic_projection) {
        static_periodic_drive_max_mismatch =
            max_static_periodic_tangent_mismatch(
                adapter.static_periodic_representative_node,
                problem.drive_real);
        if (problem.drive_imag != nullptr) {
            static_periodic_drive_max_mismatch = std::max(
                static_periodic_drive_max_mismatch,
                max_static_periodic_tangent_mismatch(
                    adapter.static_periodic_representative_node,
                    problem.drive_imag));
        }
        if (static_periodic_drive_max_mismatch > static_periodic_tolerance) {
            result.status = FrequencyDomainStatus::validation_error;
            assign_result_strings(
                result,
                "static periodic GPU driven response requires periodic tangent drive values",
                status_diagnostics_json(FrequencyDomainStatus::validation_error),
                status_result_json(FrequencyDomainStatus::validation_error),
                "");
            return result.status;
        }
        projected_drive_real.resize(static_cast<std::size_t>(tangent_dof_count));
        project_static_periodic_tangent(
            adapter.static_periodic_representative_node,
            adapter.static_periodic_representative_count,
            problem.drive_real,
            projected_drive_real.data());
        drive_real = projected_drive_real.data();
        if (problem.drive_imag != nullptr) {
            projected_drive_imag.resize(static_cast<std::size_t>(tangent_dof_count));
            project_static_periodic_tangent(
                adapter.static_periodic_representative_node,
                adapter.static_periodic_representative_count,
                problem.drive_imag,
                projected_drive_imag.data());
            drive_imag = projected_drive_imag.data();
        }
    }

    const double solver_relative_tolerance =
        production_frequency_response_relative_tolerance(request);
    const double solver_absolute_tolerance =
        production_frequency_response_absolute_tolerance(request);
    const std::uint64_t solver_max_iterations =
        production_frequency_response_max_iterations(request);
    const std::uint64_t solver_restart_iterations =
        production_frequency_response_restart_iterations(request, solver_max_iterations);
    const std::uint64_t solver_progress_interval =
        production_frequency_response_progress_interval(request);

    std::string cudss_fallback_reason;
    if (request.gpu_direct_policy != DrivenFrequencyResponseGpuDirectPolicy::Disabled) {
        DrivenFrequencyResponseSolveRequest cudss_request = request;
        cudss_request.solver_options.relative_tolerance = solver_relative_tolerance;
        cudss_request.solver_options.absolute_tolerance = solver_absolute_tolerance;
        DrivenResponseCudssOutcome cudss_outcome{};
        const FrequencyDomainStatus cudss_status = solve_driven_response_gpu_cudss(
            cudss_request,
            drive_real,
            drive_imag,
            response_real.data(),
            response_imag.data(),
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            nullptr,
            nullptr,
            nullptr,
            nullptr,
            &cudss_outcome);
        if (cudss_status == FrequencyDomainStatus::ok && cudss_outcome.used_cudss) {
            const std::uint64_t completed = cudss_outcome.completed_frequency_count;
            double max_frequency_hz = 0.0;
            double max_abs_response = 0.0;
            double max_residual = 0.0;
            double max_rel_residual = 0.0;
            for (std::uint64_t k = 0; k < completed; ++k) {
                max_frequency_hz = std::max(max_frequency_hz, request.solve_request.frequencies_hz[k]);
                max_residual = std::max(max_residual, residual_l2_norm[static_cast<std::size_t>(k)]);
                max_rel_residual =
                    std::max(max_rel_residual, relative_residual_l2_norm[static_cast<std::size_t>(k)]);
                for (std::uint64_t d = 0; d < tangent_dof_count; ++d) {
                    const std::size_t idx = static_cast<std::size_t>(k * tangent_dof_count + d);
                    max_abs_response = std::max(
                        max_abs_response,
                        std::hypot(response_real[idx], response_imag[idx]));
                }
            }
            double rhs_norm_sq = 0.0;
            for (std::uint64_t d = 0; d < tangent_dof_count; ++d) {
                const double dr = drive_real[d];
                const double di = drive_imag != nullptr ? drive_imag[d] : 0.0;
                rhs_norm_sq += dr * dr + di * di;
            }

            MfemDrivenResponseValidationResult artifact_result{};
            artifact_result.completed_frequency_count = completed;
            artifact_result.response_dof_count = tangent_dof_count;
            artifact_result.response_frequency_count = completed;
            artifact_result.max_frequency_hz = max_frequency_hz;
            artifact_result.max_abs_response = max_abs_response;
            artifact_result.total_iteration_count = completed;
            artifact_result.max_iterations_for_frequency = 1u;
            artifact_result.restart_iterations_for_frequency = 1u;
            artifact_result.progress_interval_iterations = solver_progress_interval;
            artifact_result.solver_relative_tolerance = solver_relative_tolerance;
            artifact_result.solver_absolute_tolerance = solver_absolute_tolerance;
            artifact_result.rhs_l2_norm = std::sqrt(rhs_norm_sq);
            artifact_result.residual_l2_norm = max_residual;
            artifact_result.relative_residual_l2_norm = max_rel_residual;

            const std::string operator_terms = included_operator_terms_json(problem);
            const char *demag_tangent_operator_source =
                request.demag_sparse_blocks != nullptr
                    ? "exported_poisson_demag_sparse_blocks"
                    : mfem_demag_tangent_operator_source(problem);
            const std::string cudss_fields =
                build_cudss_success_diagnostics_fields_json(request, cudss_outcome);

            ResponseArtifactPath manifest_path{};
            char artifact_error[128]{};
            DrivenFrequencyResponseSolveRequest artifact_request = request;
            artifact_request.mfem_validation_problem.drive_real = drive_real;
            artifact_request.mfem_validation_problem.drive_imag = drive_imag;
            const FrequencyDomainStatus artifact_status = write_mfem_validation_artifacts(
                artifact_request,
                artifact_result,
                response_real.data(),
                response_imag.data(),
                residual_l2_norm.data(),
                relative_residual_l2_norm.data(),
                "ok",
                true,
                manifest_path,
                artifact_error,
                true,
                cudss_fields.c_str(),
                demag_tangent_operator_source);
            if (artifact_status != FrequencyDomainStatus::ok) {
                result.status = artifact_status;
                assign_result_strings(
                    result,
                    artifact_error,
                    status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                    status_result_json(FrequencyDomainStatus::artifact_error),
                    "");
                return result.status;
            }
            const std::uint64_t written_artifacts = has_output_directory(request.output_directory)
                ? completed
                : 0u;

            char diagnostics_json[4096]{};
            ResponseJsonWithPath<2048> result_json{};
            const int diagnostics_written = std::snprintf(
                diagnostics_json,
                sizeof(diagnostics_json),
                "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
                "\"solver_engine\":\"native_fem_mfem_driven_response\","
                "\"status\":\"ok\","
                "\"complete\":true,"
                "\"requested_execution_lane\":\"production_gpu\","
                "\"resolved_execution_lane\":\"production_gpu\","
                "\"production_solver_requested\":true,"
                "\"production_solver_available\":true,"
                "\"validation_fallback_used\":false,"
                "\"matrix_free_solver\":false,"
                "\"gpu_operator_solver\":true,"
                "\"dense_block_real_solver\":false,"
                "\"assembled_mfem_operator_solver\":true,"
                "%s"
                "\"demag_tangent_operator_source\":\"%s\","
                "\"operator_terms_included\":%s,"
                "\"exchange_edge_count\":%llu,"
                "\"static_periodic_projection\":%s,"
                "\"floquet_phase_projection\":%s,"
                "\"floquet_real_imag_mixing\":%s,"
                "\"static_periodic_node_pair_count\":%llu,"
                "\"static_periodic_frame_max_mismatch\":%.17g,"
                "\"static_periodic_drive_max_mismatch\":%.17g,"
                "\"completed_frequency_point_count\":%llu,"
                "\"written_frequency_point_artifacts\":%llu,"
                "\"tangent_dof_count\":%llu,"
                "\"total_iteration_count\":%llu,"
                "\"max_iterations_for_frequency\":1,"
                "\"relative_residual_l2_norm\":%.17g}",
                cudss_fields.c_str(),
                demag_tangent_operator_source,
                operator_terms.c_str(),
                static_cast<unsigned long long>(problem.exchange_edge_count),
                static_periodic_projection ? "true" : "false",
                floquet_phase_projection ? "true" : "false",
                floquet_phase_projection ? "true" : "false",
                static_cast<unsigned long long>(problem.static_periodic_node_pair_count),
                static_periodic_frame_mismatch,
                static_periodic_drive_max_mismatch,
                static_cast<unsigned long long>(completed),
                static_cast<unsigned long long>(written_artifacts),
                static_cast<unsigned long long>(tangent_dof_count),
                static_cast<unsigned long long>(completed),
                max_rel_residual);
            const int result_written = std::snprintf(
                result_json,
                sizeof(result_json),
                "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
                "\"status\":\"ok\","
                "\"completed_frequency_count\":%llu,"
                "\"written_frequency_point_artifacts\":%llu,"
                "\"requested_execution_lane\":\"production_gpu\","
                "\"resolved_execution_lane\":\"production_gpu\","
                "\"resolved_solver_method\":\"gpu_sparse_direct_cudss\","
                "\"max_frequency_hz\":%.17g,"
                "\"max_abs_response\":%.17g,"
                "\"relative_residual_l2_norm\":%.17g,"
                "\"demag_tangent_operator_source\":\"%s\","
                "\"validation_fallback_used\":false,"
                "\"artifact_manifest_path\":\"%s\"}",
                static_cast<unsigned long long>(completed),
                static_cast<unsigned long long>(written_artifacts),
                max_frequency_hz,
                max_abs_response,
                max_rel_residual,
                demag_tangent_operator_source,
                escape_json_string(manifest_path).c_str());
            if (diagnostics_written < 0 ||
                result_written < 0 ||
                static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
                static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
                result.status = FrequencyDomainStatus::artifact_error;
                assign_result_strings(
                    result,
                    "MFEM production GPU cuDSS response result JSON exceeded fixed buffer",
                    status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                    status_result_json(FrequencyDomainStatus::artifact_error),
                    "");
                return result.status;
            }
            result.status = FrequencyDomainStatus::ok;
            result.completed_frequency_count = completed;
            result.written_frequency_point_artifacts = written_artifacts;
            assign_result_strings(result, "", diagnostics_json, result_json, manifest_path);
            return result.status;
        }
        if (cudss_status == FrequencyDomainStatus::ok &&
            cudss_outcome.fallback_to_krylov &&
            request.gpu_direct_policy == DrivenFrequencyResponseGpuDirectPolicy::Auto) {
            cudss_fallback_reason = cudss_outcome.fallback_reason;
            if (demag_requested &&
                problem.apply_demag_tangent == nullptr &&
                problem.demag_tangent_matrix_row_major == nullptr) {
                return solve_mfem_production_gpu_unavailable(
                    request,
                    result,
                    cudss_fallback_reason.empty()
                        ? "dynamic_demag_gpu_missing_tangent_provider"
                        : cudss_fallback_reason.c_str(),
                    "cuDSS fell back under auto policy, but no Krylov demag tangent provider is available");
            }
        } else if (cudss_status == FrequencyDomainStatus::unavailable) {
            return solve_mfem_production_gpu_unavailable(
                request,
                result,
                cudss_outcome.fallback_reason.empty()
                    ? "gpu_sparse_direct_cudss_unavailable"
                    : cudss_outcome.fallback_reason.c_str(),
                cudss_outcome.error_message.empty()
                    ? "GPU cuDSS driven-response direct solver is unavailable"
                    : cudss_outcome.error_message.c_str());
        } else {
            ResponseArtifactPath manifest_path{};
            std::uint64_t written_artifacts = 0u;
            if (cudss_status == FrequencyDomainStatus::interrupted &&
                cudss_outcome.completed_frequency_count > 0u &&
                request.write_partial_artifacts) {
                MfemDrivenResponseValidationResult partial_result{};
                partial_result.completed_frequency_count = cudss_outcome.completed_frequency_count;
                partial_result.response_dof_count = tangent_dof_count;
                partial_result.response_frequency_count = cudss_outcome.completed_frequency_count;
                partial_result.solver_relative_tolerance = solver_relative_tolerance;
                partial_result.solver_absolute_tolerance = solver_absolute_tolerance;
                char artifact_error[128]{};
                DrivenFrequencyResponseSolveRequest artifact_request = request;
                artifact_request.mfem_validation_problem.drive_real = drive_real;
                artifact_request.mfem_validation_problem.drive_imag = drive_imag;
                const char *partial_demag_source =
                    request.demag_sparse_blocks != nullptr
                        ? "exported_poisson_demag_sparse_blocks"
                        : mfem_demag_tangent_operator_source(problem);
                const std::string partial_cudss_fields =
                    build_cudss_success_diagnostics_fields_json(request, cudss_outcome);
                if (write_mfem_validation_artifacts(
                        artifact_request,
                        partial_result,
                        response_real.data(),
                        response_imag.data(),
                        residual_l2_norm.data(),
                        relative_residual_l2_norm.data(),
                        "interrupted",
                        false,
                        manifest_path,
                        artifact_error,
                        true,
                        partial_cudss_fields.c_str(),
                        partial_demag_source) == FrequencyDomainStatus::ok &&
                    has_output_directory(request.output_directory)) {
                    written_artifacts = cudss_outcome.completed_frequency_count;
                }
            }
            char diagnostics_json[4096]{};
            ResponseJsonWithPath<1024> result_json{};
            const std::string escaped_err = escape_json_string(cudss_outcome.error_message.c_str());
            std::snprintf(
                diagnostics_json,
                sizeof(diagnostics_json),
                "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
                "\"solver_engine\":\"native_fem_mfem_driven_response\","
                "\"status\":\"%s\","
                "\"complete\":false,"
                "\"requested_execution_lane\":\"production_gpu\","
                "\"resolved_execution_lane\":\"production_gpu\","
                "\"requested_solver_method\":\"%s\","
                "\"resolved_solver_method\":\"gpu_sparse_direct_cudss\","
                "\"direct_solver_package\":\"nvidia_cudss\","
                "\"symbolic_analysis_count\":%llu,"
                "\"numeric_factorization_count\":%llu,"
                "\"estimated_peak_device_bytes\":%llu,"
                "\"device_budget_bytes\":%llu,"
                "\"error_message\":\"%s\","
                "\"completed_frequency_point_count\":%llu,"
                "\"written_frequency_point_artifacts\":%llu}",
                status_to_string(cudss_status),
                gpu_direct_policy_requested_solver_method_name(request.gpu_direct_policy),
                static_cast<unsigned long long>(cudss_outcome.symbolic_analysis_count),
                static_cast<unsigned long long>(cudss_outcome.numeric_factorization_count),
                static_cast<unsigned long long>(cudss_outcome.estimated_peak_device_bytes),
                static_cast<unsigned long long>(cudss_outcome.device_budget_bytes),
                escaped_err.c_str(),
                static_cast<unsigned long long>(cudss_outcome.completed_frequency_count),
                static_cast<unsigned long long>(written_artifacts));
            std::snprintf(
                result_json,
                sizeof(result_json),
                "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
                "\"status\":\"%s\","
                "\"completed_frequency_count\":%llu,"
                "\"written_frequency_point_artifacts\":%llu,"
                "\"requested_execution_lane\":\"production_gpu\","
                "\"resolved_execution_lane\":\"production_gpu\","
                "\"resolved_solver_method\":\"gpu_sparse_direct_cudss\","
                "\"validation_fallback_used\":false,"
                "\"artifact_manifest_path\":\"%s\"}",
                status_to_string(cudss_status),
                static_cast<unsigned long long>(cudss_outcome.completed_frequency_count),
                static_cast<unsigned long long>(written_artifacts),
                escape_json_string(manifest_path).c_str());
            result.status = cudss_status;
            result.completed_frequency_count = cudss_outcome.completed_frequency_count;
            result.written_frequency_point_artifacts = written_artifacts;
            assign_result_strings(
                result,
                cudss_outcome.error_message.c_str(),
                diagnostics_json,
                result_json,
                manifest_path);
            return result.status;
        }
    }

    ProductionCpuDrivenResponseResult production_result{};
    FrequencyDomainStatus solve_status = FrequencyDomainStatus::ok;
    bool used_device_resident_gpu_krylov = false;
#if FULLMAG_HAS_CUDA_RUNTIME
    const bool can_use_device_resident_gpu_krylov =
        problem.apply_demag_tangent == nullptr &&
        problem.apply_demag_tangent_with_potential == nullptr &&
        problem.demag_tangent_matrix_row_major == nullptr;
    if (can_use_device_resident_gpu_krylov) {
        char gpu_ctx_error[128]{};
        const FrequencyDomainStatus ctx_status =
            ensure_mfem_production_gpu_operator_context(&adapter, gpu_ctx_error);
        if (ctx_status != FrequencyDomainStatus::ok) {
            solve_status = ctx_status;
            std::snprintf(
                production_result.error_message,
                sizeof(production_result.error_message),
                "%s",
                gpu_ctx_error);
        } else {
            std::vector<unsigned long long> static_rep_ull;
            std::vector<unsigned long long> static_count_ull;
            if (!adapter.static_periodic_representative_node.empty()) {
                static_rep_ull.assign(
                    adapter.static_periodic_representative_node.begin(),
                    adapter.static_periodic_representative_node.end());
                static_count_ull.assign(
                    adapter.static_periodic_representative_count.begin(),
                    adapter.static_periodic_representative_count.end());
            }
            std::vector<unsigned long long> floquet_nodes_ull;
            std::vector<double> floquet_phases;
            bool floquet_valid = true;
            if (floquet_phase_projection && request.floquet_periodic_pair_count > 0) {
                if (request.floquet_periodic_pairs == nullptr) {
                    floquet_valid = false;
                    std::snprintf(
                        production_result.error_message,
                        sizeof(production_result.error_message),
                        "Floquet phase projection requires periodic pair metadata");
                } else {
                    const std::uint64_t node_count = problem.descriptor.node_count;
                    floquet_nodes_ull.reserve(
                        static_cast<std::size_t>(request.floquet_periodic_pair_count) * 2u);
                    floquet_phases.reserve(
                        static_cast<std::size_t>(request.floquet_periodic_pair_count));
                    for (std::uint64_t p = 0; p < request.floquet_periodic_pair_count; ++p) {
                        const FrequencyDomainFloquetPeriodicPair &pair =
                            request.floquet_periodic_pairs[p];
                        if (!pair.has_phase ||
                            pair.node_a >= node_count ||
                            pair.node_b >= node_count ||
                            pair.node_a == pair.node_b ||
                            !std::isfinite(pair.phase_rad)) {
                            floquet_valid = false;
                            std::snprintf(
                                production_result.error_message,
                                sizeof(production_result.error_message),
                                "Floquet phase projection has invalid periodic pair metadata");
                            break;
                        }
                        floquet_nodes_ull.push_back(static_cast<unsigned long long>(pair.node_a));
                        floquet_nodes_ull.push_back(static_cast<unsigned long long>(pair.node_b));
                        floquet_phases.push_back(pair.phase_rad);
                    }
                }
            }
            if (!floquet_valid) {
                solve_status = FrequencyDomainStatus::validation_error;
            } else {
                struct DeviceKrylovCancelBridge {
                    bool (*cancel_requested)(void *user_data) = nullptr;
                    void *cancel_user_data = nullptr;
                };
                DeviceKrylovCancelBridge cancel_bridge{
                    request.cancel_requested,
                    request.cancel_user_data,
                };
                auto cancel_trampoline = [](void *ud) noexcept -> int {
                    const auto *bridge = static_cast<const DeviceKrylovCancelBridge *>(ud);
                    if (bridge == nullptr || bridge->cancel_requested == nullptr) {
                        return 0;
                    }
                    return bridge->cancel_requested(bridge->cancel_user_data) ? 1 : 0;
                };
                FullmagFemGpuDeviceKrylovStats dk_stats{};
                char dk_error[128]{};
                const int dk_rc = fullmag_fem_frequency_domain_solve_mfem_gpu_device_krylov(
                    adapter.gpu_operator_context,
                    request.solve_request.frequencies_hz,
                    static_cast<unsigned long long>(request.solve_request.frequency_count),
                    angular_frequency_sign(request.phase_convention),
                    drive_real,
                    drive_imag,
                    static_rep_ull.empty() ? nullptr : static_rep_ull.data(),
                    static_count_ull.empty() ? nullptr : static_count_ull.data(),
                    floquet_nodes_ull.empty() ? nullptr : floquet_nodes_ull.data(),
                    floquet_phases.empty() ? nullptr : floquet_phases.data(),
                    static_cast<unsigned long long>(floquet_phases.size()),
                    solver_relative_tolerance,
                    solver_absolute_tolerance,
                    static_cast<unsigned long long>(solver_max_iterations),
                    static_cast<unsigned long long>(solver_restart_iterations),
                    request.cancel_requested != nullptr ? +cancel_trampoline : nullptr,
                    request.cancel_requested != nullptr ? static_cast<void *>(&cancel_bridge) : nullptr,
                    response_real.data(),
                    response_imag.data(),
                    residual_l2_norm.data(),
                    relative_residual_l2_norm.data(),
                    &dk_stats,
                    dk_error,
                    sizeof(dk_error));
                used_device_resident_gpu_krylov = true;
                production_result.completed_frequency_count = dk_stats.completed_frequency_count;
                production_result.response_dof_count = tangent_dof_count;
                production_result.total_iteration_count = dk_stats.total_iteration_count;
                production_result.max_iterations_for_frequency =
                    dk_stats.max_iterations_for_frequency;
                production_result.restart_iterations_for_frequency = solver_restart_iterations;
                production_result.progress_interval_iterations = solver_progress_interval;
                production_result.solver_relative_tolerance = solver_relative_tolerance;
                production_result.solver_absolute_tolerance = solver_absolute_tolerance;
                if (dk_rc == 0) {
                    solve_status = FrequencyDomainStatus::ok;
                    std::vector<double> rhs_norm_buf(static_cast<std::size_t>(tangent_dof_count) * 2u, 0.0);
                    for (std::uint64_t d = 0; d < tangent_dof_count; ++d) {
                        rhs_norm_buf[static_cast<std::size_t>(d)] = drive_real[d];
                        rhs_norm_buf[static_cast<std::size_t>(d + tangent_dof_count)] =
                            drive_imag != nullptr ? drive_imag[d] : 0.0;
                    }
                    if (floquet_phase_projection) {
                        std::vector<double> projected_rhs(rhs_norm_buf.size(), 0.0);
                        char proj_err[128]{};
                        if (project_floquet_phase_block(
                                const_cast<DrivenFrequencyResponseSolveRequest *>(&request),
                                rhs_norm_buf.data(),
                                projected_rhs.data(),
                                tangent_dof_count,
                                proj_err) == FrequencyDomainStatus::ok) {
                            rhs_norm_buf.swap(projected_rhs);
                        }
                    }
                    double rhs_norm_sq = 0.0;
                    for (double v : rhs_norm_buf) {
                        rhs_norm_sq += v * v;
                    }
                    production_result.rhs_l2_norm = std::sqrt(rhs_norm_sq);
                    double max_freq = 0.0;
                    double max_abs = 0.0;
                    double max_res = 0.0;
                    double max_rel = 0.0;
                    for (std::uint64_t k = 0; k < dk_stats.completed_frequency_count; ++k) {
                        max_freq = std::max(max_freq, request.solve_request.frequencies_hz[k]);
                        max_res = std::max(max_res, residual_l2_norm[static_cast<std::size_t>(k)]);
                        max_rel = std::max(
                            max_rel,
                            relative_residual_l2_norm[static_cast<std::size_t>(k)]);
                        for (std::uint64_t d = 0; d < tangent_dof_count; ++d) {
                            const std::size_t idx = static_cast<std::size_t>(k * tangent_dof_count + d);
                            max_abs = std::max(
                                max_abs,
                                std::hypot(response_real[idx], response_imag[idx]));
                        }
                        if (request.progress_callback != nullptr) {
                            ProductionCpuDrivenResponseProgress prog{};
                            prog.frequency_index = k;
                            prog.completed_frequency_count = k + 1u;
                            prog.total_frequency_count = request.solve_request.frequency_count;
                            prog.iteration_count = dk_stats.total_iteration_count;
                            prog.frequency_hz = request.solve_request.frequencies_hz[k];
                            prog.residual_l2_norm = residual_l2_norm[static_cast<std::size_t>(k)];
                            prog.relative_residual_l2_norm =
                                relative_residual_l2_norm[static_cast<std::size_t>(k)];
                            prog.converged = true;
                            request.progress_callback(request.progress_user_data, prog);
                        }
                    }
                    production_result.max_frequency_hz = max_freq;
                    production_result.max_abs_response = max_abs;
                    production_result.residual_l2_norm = max_res;
                    production_result.relative_residual_l2_norm = max_rel;
                } else if (dk_rc == 2) {
                    solve_status = FrequencyDomainStatus::interrupted;
                    std::snprintf(
                        production_result.error_message,
                        sizeof(production_result.error_message),
                        "%s",
                        dk_error[0] != '\0' ? dk_error : "GPU device-resident Krylov interrupted");
                } else {
                    solve_status = FrequencyDomainStatus::solve_error;
                    std::snprintf(
                        production_result.error_message,
                        sizeof(production_result.error_message),
                        "%s",
                        dk_error[0] != '\0' ? dk_error : "GPU device-resident Krylov failed");
                }
            }
        }
    }
#endif
    if (!used_device_resident_gpu_krylov && solve_status == FrequencyDomainStatus::ok) {
        const LinearizedDynamicPencil gpu_host_pencil =
            LinearizedDynamicPencil::from_real_callbacks(
                dynamic_pencil_metadata_from_legacy_gamma0(
                    request.solve_request.operator_request.gamma0,
                    request.phase_convention),
                tangent_dof_count,
                LinearizedDynamicPencilRealCallbacks{
                    &adapter,
                    apply_mfem_production_gpu_stiffness,
                    apply_mfem_production_gpu_mass,
                    nullptr,
                    nullptr,
                    nullptr,
                },
                "mfem_production_gpu_host_krylov",
                "mfem_linearized_gpu_jvp.v1");
        ProductionCpuDrivenResponseProblem gpu_host_problem{
            tangent_dof_count,
            request.solve_request.frequencies_hz,
            request.solve_request.frequency_count,
            drive_real,
            apply_mfem_production_gpu_stiffness,
            apply_mfem_production_gpu_mass,
            nullptr,
            nullptr,
            &adapter,
            solver_relative_tolerance,
            solver_max_iterations,
            solver_restart_iterations,
            response_real.data(),
            response_imag.data(),
            tangent_dof_count * request.solve_request.frequency_count,
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            request.solve_request.frequency_count,
            request.cancel_requested,
            request.cancel_user_data,
            request.progress_callback,
            request.progress_user_data,
            drive_imag,
            angular_frequency_sign(request.phase_convention),
            floquet_phase_projection ? project_floquet_phase_block : nullptr,
            floquet_phase_projection
                ? const_cast<DrivenFrequencyResponseSolveRequest *>(&request)
                : nullptr,
            solver_progress_interval,
            nullptr,
            nullptr,
            nullptr,
            0,
            0,
            nullptr,
            solver_absolute_tolerance,
        };
        gpu_host_problem.linearized_dynamic_pencil = &gpu_host_pencil;
        solve_status = solve_production_cpu_driven_response(
            gpu_host_problem,
            &production_result);
    }
    if (solve_status != FrequencyDomainStatus::ok) {
        char diagnostics_json[1024]{};
        char result_json[512]{};
        const int diagnostics_written = std::snprintf(
            diagnostics_json,
            sizeof(diagnostics_json),
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"solver_engine\":\"native_fem_mfem_driven_response\","
            "\"status\":\"%s\","
            "\"complete\":false,"
            "\"requested_execution_lane\":\"production_gpu\","
            "\"resolved_execution_lane\":\"production_gpu\","
            "\"production_solver_requested\":true,"
            "\"production_solver_available\":true,"
            "\"validation_fallback_used\":false,"
            "\"matrix_free_solver\":true,"
            "\"gpu_operator_solver\":true,"
            "\"floquet_phase_projection\":%s,"
            "\"floquet_real_imag_mixing\":%s,"
            "\"dense_block_real_solver\":false,"
            "\"krylov_solver\":\"gmres\","
            "\"completed_frequency_point_count\":%llu,"
            "\"written_frequency_point_artifacts\":0}",
            status_to_string(solve_status),
            floquet_phase_projection ? "true" : "false",
            floquet_phase_projection ? "true" : "false",
            static_cast<unsigned long long>(production_result.completed_frequency_count));
        const int result_written = std::snprintf(
            result_json,
            sizeof(result_json),
            "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
            "\"status\":\"%s\","
            "\"completed_frequency_count\":%llu,"
            "\"written_frequency_point_artifacts\":0,"
            "\"requested_execution_lane\":\"production_gpu\","
            "\"resolved_execution_lane\":\"production_gpu\","
            "\"validation_fallback_used\":false,"
            "\"artifact_manifest_path\":\"\"}",
            status_to_string(solve_status),
            static_cast<unsigned long long>(production_result.completed_frequency_count));
        if (diagnostics_written < 0 ||
            result_written < 0 ||
            static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
            static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "MFEM production GPU failure result JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }
        result.status = solve_status;
        assign_result_strings(result, production_result.error_message, diagnostics_json, result_json, "");
        return result.status;
    }

    MfemDrivenResponseValidationResult artifact_result{};
    artifact_result.completed_frequency_count = production_result.completed_frequency_count;
    artifact_result.response_dof_count = production_result.response_dof_count;
    artifact_result.response_frequency_count = production_result.completed_frequency_count;
    artifact_result.max_frequency_hz = production_result.max_frequency_hz;
    artifact_result.max_abs_response = production_result.max_abs_response;
    artifact_result.total_iteration_count = production_result.total_iteration_count;
    artifact_result.max_iterations_for_frequency =
        production_result.max_iterations_for_frequency;
    artifact_result.restart_iterations_for_frequency =
        production_result.restart_iterations_for_frequency;
    artifact_result.progress_interval_iterations =
        production_result.progress_interval_iterations;
    artifact_result.solver_relative_tolerance =
        production_result.solver_relative_tolerance;
    artifact_result.solver_absolute_tolerance =
        production_result.solver_absolute_tolerance;
    artifact_result.rhs_l2_norm = production_result.rhs_l2_norm;
    artifact_result.initial_residual_l2_norm =
        production_result.initial_residual_l2_norm;
    artifact_result.initial_relative_residual_l2_norm =
        production_result.initial_relative_residual_l2_norm;
    artifact_result.residual_l2_norm = production_result.residual_l2_norm;
    artifact_result.relative_residual_l2_norm = production_result.relative_residual_l2_norm;
    artifact_result.minimum_tracked_relative_residual_l2_norm =
        production_result.minimum_tracked_relative_residual_l2_norm;
    artifact_result.minimum_tracked_relative_residual_iteration =
        production_result.minimum_tracked_relative_residual_iteration;
    artifact_result.last_tracked_relative_residual_l2_norm =
        production_result.last_tracked_relative_residual_l2_norm;
    artifact_result.last_recomputed_relative_residual_l2_norm =
        production_result.last_recomputed_relative_residual_l2_norm;
    artifact_result.residual_growth_factor =
        production_result.residual_growth_factor;
    copy_production_cpu_preconditioner_diagnostics(production_result, artifact_result);
    const std::string cudss_fallback_fields =
        build_cudss_fallback_diagnostics_fields_json(request, cudss_fallback_reason);
    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    DrivenFrequencyResponseSolveRequest artifact_request = request;
    artifact_request.mfem_validation_problem.drive_real = drive_real;
    artifact_request.mfem_validation_problem.drive_imag = drive_imag;
    const FrequencyDomainStatus artifact_status = write_mfem_validation_artifacts(
        artifact_request,
        artifact_result,
        response_real.data(),
        response_imag.data(),
        residual_l2_norm.data(),
        relative_residual_l2_norm.data(),
        "ok",
        true,
        manifest_path,
        artifact_error,
        false,
        cudss_fallback_fields.c_str(),
        nullptr);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }
    const std::uint64_t written_artifacts = has_output_directory(request.output_directory) ?
        production_result.completed_frequency_count :
        0;

    const std::string operator_terms = included_operator_terms_json(problem);
    const char *demag_tangent_operator_source =
        mfem_demag_tangent_operator_source(problem);
    char diagnostics_json[4096]{};
    ResponseJsonWithPath<2048> result_json{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"requested_execution_lane\":\"production_gpu\","
        "\"resolved_execution_lane\":\"production_gpu\","
        "\"production_solver_requested\":true,"
        "\"production_solver_available\":true,"
        "\"validation_fallback_used\":false,"
        "\"matrix_free_solver\":true,"
        "\"gpu_operator_solver\":true,"
        "\"gpu_device_resident_krylov\":%s,"
        "\"dense_block_real_solver\":false,"
        "\"assembled_mfem_operator_solver\":false,"
        "%s"
        "\"krylov_solver\":\"gmres\","
        "\"demag_tangent_operator_source\":\"%s\","
        "\"operator_terms_included\":%s,"
        "\"exchange_edge_count\":%llu,"
        "\"static_periodic_projection\":%s,"
        "\"floquet_phase_projection\":%s,"
        "\"floquet_real_imag_mixing\":%s,"
        "\"static_periodic_node_pair_count\":%llu,"
        "\"static_periodic_frame_max_mismatch\":%.17g,"
        "\"static_periodic_drive_max_mismatch\":%.17g,"
        "\"completed_frequency_point_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"tangent_dof_count\":%llu,"
        "\"total_iteration_count\":%llu,"
        "\"max_iterations_for_frequency\":%llu,"
        "\"relative_residual_l2_norm\":%.17g}",
        used_device_resident_gpu_krylov ? "true" : "false",
        cudss_fallback_fields.c_str(),
        demag_tangent_operator_source,
        operator_terms.c_str(),
        static_cast<unsigned long long>(problem.exchange_edge_count),
        static_periodic_projection ? "true" : "false",
        floquet_phase_projection ? "true" : "false",
        floquet_phase_projection ? "true" : "false",
        static_cast<unsigned long long>(problem.static_periodic_node_pair_count),
        static_periodic_frame_mismatch,
        static_periodic_drive_max_mismatch,
        static_cast<unsigned long long>(production_result.completed_frequency_count),
        static_cast<unsigned long long>(written_artifacts),
        static_cast<unsigned long long>(tangent_dof_count),
        static_cast<unsigned long long>(production_result.total_iteration_count),
        static_cast<unsigned long long>(production_result.max_iterations_for_frequency),
        production_result.relative_residual_l2_norm);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"ok\","
        "\"completed_frequency_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"requested_execution_lane\":\"production_gpu\","
        "\"resolved_execution_lane\":\"production_gpu\","
        "\"max_frequency_hz\":%.17g,"
        "\"max_abs_response\":%.17g,"
        "\"relative_residual_l2_norm\":%.17g,"
        "\"demag_tangent_operator_source\":\"%s\","
        "\"validation_fallback_used\":false,"
        "\"artifact_manifest_path\":\"%s\"}",
        static_cast<unsigned long long>(production_result.completed_frequency_count),
        static_cast<unsigned long long>(written_artifacts),
        production_result.max_frequency_hz,
        production_result.max_abs_response,
        production_result.relative_residual_l2_norm,
        demag_tangent_operator_source,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "MFEM production GPU response result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }
    result.status = FrequencyDomainStatus::ok;
    result.completed_frequency_count = production_result.completed_frequency_count;
    result.written_frequency_point_artifacts = written_artifacts;
    assign_result_strings(result, "", diagnostics_json, result_json, manifest_path);
    return result.status;
}

FrequencyDomainStatus format_unavailable_result_json(
    const char *manifest_path,
    ResponseJsonWithPath<384> &result_json,
    char error_message[128]) noexcept
{
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"unavailable\","
        "\"completed_frequency_count\":0,"
        "\"artifact_manifest_path\":\"%s\"}",
        escape_json_string(manifest_path).c_str());
    if (result_written < 0 || static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        std::snprintf(error_message, 128, "unavailable frequency response result JSON exceeded fixed buffer");
        return FrequencyDomainStatus::artifact_error;
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus solve_tiny_validation_problem(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    const DrivenFrequencyResponseTinyValidationProblem &problem = request.tiny_validation_problem;
    const std::uint64_t tangent_dof_count = request.solve_request.operator_request.tangent_dof_count;
    if (problem.tangent_dof_count != tangent_dof_count ||
        problem.drive_real == nullptr) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "tiny driven response validation problem requires matching tangent DOFs and drive buffer",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }
    if (request.drive_kind == FrequencyDriveKind::dynamic_field_phasor_a_per_m &&
        !request.require_nonzero_rhs &&
        !complex_drive_has_nonzero_rhs(
            problem.drive_real,
            problem.drive_imag,
            tangent_dof_count)) {
        double max_frequency_hz = 0.0;
        for (std::uint64_t frequency_index = 0;
             frequency_index < request.solve_request.frequency_count;
             ++frequency_index) {
            max_frequency_hz = std::max(
                max_frequency_hz,
                request.solve_request.frequencies_hz[frequency_index]);
        }
        char diagnostics_json[512]{};
        char result_json[384]{};
        const int diagnostics_written = std::snprintf(
            diagnostics_json,
            sizeof(diagnostics_json),
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"solver_engine\":\"native_fem_mfem_driven_response\","
            "\"status\":\"ok\","
            "\"complete\":true,"
            "\"production_solver_available\":false,"
            "\"tiny_validation_solver\":true,"
            "\"dense_block_real_solver\":true,"
            "\"zero_drive_warning\":true,"
            "\"zero_drive_policy\":\"zero_response_allowed\","
            "\"completed_frequency_point_count\":%llu,"
            "\"tangent_dof_count\":%llu}",
            static_cast<unsigned long long>(request.solve_request.frequency_count),
            static_cast<unsigned long long>(tangent_dof_count));
        const int result_written = std::snprintf(
            result_json,
            sizeof(result_json),
            "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
            "\"status\":\"ok\","
            "\"completed_frequency_count\":%llu,"
            "\"max_frequency_hz\":%.17g,"
            "\"max_abs_response\":0,"
            "\"artifact_manifest_path\":\"\"}",
            static_cast<unsigned long long>(request.solve_request.frequency_count),
            max_frequency_hz);
        if (diagnostics_written < 0 ||
            result_written < 0 ||
            static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
            static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "tiny zero-drive response result JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }
        result.status = FrequencyDomainStatus::ok;
        result.completed_frequency_count = request.solve_request.frequency_count;
        result.written_frequency_point_artifacts = 0;
        assign_result_strings(
            result,
            "",
            diagnostics_json,
            result_json,
            "");
        return result.status;
    }

    DenseDrivenResponseValidationResult validation_result{};
    const FrequencyDomainStatus validation_status = solve_dense_driven_response_validation_problem(
        DenseDrivenResponseValidationProblem{
            tangent_dof_count,
            request.solve_request.frequencies_hz,
            request.solve_request.frequency_count,
            problem.stiffness_matrix_row_major,
            problem.mass_matrix_row_major,
            problem.stiffness_diagonal,
            problem.mass_diagonal,
            problem.drive_real,
            nullptr,
            nullptr,
            0,
            nullptr,
            nullptr,
            0,
            nullptr,
            nullptr,
            problem.drive_imag,
        },
        &validation_result);
    if (validation_status != FrequencyDomainStatus::ok) {
        result.status = validation_status;
        assign_result_strings(
            result,
            validation_result.error_message,
            status_diagnostics_json(validation_status),
            status_result_json(validation_status),
            "");
        return result.status;
    }

    char diagnostics_json[384]{};
    char result_json[384]{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"production_solver_available\":false,"
        "\"tiny_validation_solver\":true,"
        "\"dense_block_real_solver\":true,"
        "\"completed_frequency_point_count\":%llu,"
        "\"tangent_dof_count\":%llu}",
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(tangent_dof_count));
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"ok\","
        "\"completed_frequency_count\":%llu,"
        "\"max_frequency_hz\":%.17g,"
        "\"max_abs_response\":%.17g,"
        "\"artifact_manifest_path\":\"\"}",
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        validation_result.max_frequency_hz,
        validation_result.max_abs_response);
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "tiny driven response validation result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::ok;
    result.completed_frequency_count = validation_result.completed_frequency_count;
    result.written_frequency_point_artifacts = 0;
    assign_result_strings(
        result,
        "",
        diagnostics_json,
        result_json,
        "");
    return result.status;
}

FrequencyDomainStatus solve_periodic_airbox_validation_error(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result,
    const char *validation_error,
    const char *message,
    const char *delta_phi_phase_validation_status = nullptr,
    double delta_phi_phase_max_residual = 0.0) noexcept;

FrequencyDomainStatus solve_periodic_airbox_dynamic_demag_coupled_block(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    const DrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem &problem =
        request.periodic_airbox_coupled_block_problem;
    const std::uint64_t delta_m_tangent_dof_count =
        request.periodic_airbox_delta_m_tangent_dof_count;
    const std::uint64_t delta_phi_dof_count =
        request.periodic_airbox_delta_phi_dof_count;
    const std::uint64_t coupled_complex_dof_count =
        delta_m_tangent_dof_count + delta_phi_dof_count;

    if (problem.delta_m_tangent_dof_count != delta_m_tangent_dof_count ||
        problem.delta_phi_dof_count != delta_phi_dof_count) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_coupled_block_layout_mismatch",
            "periodic-airbox coupled block layout must match the requested delta_m/delta_phi DOFs");
    }

    const bool has_dense_operator =
        problem.stiffness_matrix_row_major != nullptr &&
        problem.mass_matrix_row_major != nullptr;
    const bool has_real_matrix_free_provider =
        problem.apply_stiffness != nullptr &&
        problem.apply_mass != nullptr;
    const bool has_complex_matrix_free_provider =
        problem.apply_complex_stiffness != nullptr &&
        problem.apply_complex_mass != nullptr;
    const bool has_matrix_free_provider =
        has_real_matrix_free_provider || has_complex_matrix_free_provider;
    if (has_dense_operator && has_matrix_free_provider) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_ambiguous_coupled_block_operator_provider",
            "periodic-airbox dynamic demag requires exactly one periodic-airbox coupled-block operator provider");
    }
    if (has_real_matrix_free_provider && has_complex_matrix_free_provider) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_ambiguous_matrix_free_coupled_block_operator_provider",
            "periodic-airbox dynamic demag requires either a real or complex matrix-free coupled-block operator provider, not both");
    }
    if ((problem.apply_stiffness != nullptr) != (problem.apply_mass != nullptr) ||
        (problem.apply_complex_stiffness != nullptr) !=
            (problem.apply_complex_mass != nullptr)) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_incomplete_matrix_free_coupled_block_operator_provider",
            "periodic-airbox dynamic demag matrix-free coupled-block provider is missing a paired stiffness or mass callback");
    }
    if (!problem.enabled ||
        coupled_complex_dof_count == 0 ||
        (!has_dense_operator && !has_matrix_free_provider) ||
        problem.drive_real == nullptr) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "periodic-airbox coupled block requires matching delta_m/delta_phi DOFs and an operator provider",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }
    if (request.solve_request.operator_request.tangent_dof_count != delta_m_tangent_dof_count) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_delta_m_tangent_dof_mismatch",
            "periodic-airbox coupled block delta_m DOFs must match magnetic tangent DOFs");
    }

    const bool floquet_airbox =
        request.requires_floquet_airbox_dynamic_demag;
    const char *default_operator_source = floquet_airbox
        ? (has_dense_operator
            ? "explicit_floquet_airbox_coupled_block_payload"
            : "matrix_free_floquet_airbox_coupled_block_provider")
        : (has_dense_operator
            ? "explicit_coupled_block_payload"
            : "matrix_free_coupled_block_provider");
    const char *default_artifact_revision = floquet_airbox
        ? (has_dense_operator
            ? "floquet-airbox-explicit-coupled-block-v1"
            : "floquet-airbox-matrix-free-coupled-block-v1")
        : (has_dense_operator
            ? "periodic-airbox-explicit-coupled-block-v1"
            : "periodic-airbox-matrix-free-coupled-block-v1");
    const char *default_solver_kind = floquet_airbox
        ? (has_dense_operator
            ? "floquet_airbox_explicit_coupled_block"
            : "floquet_airbox_matrix_free_coupled_block")
        : (has_dense_operator
            ? "periodic_airbox_explicit_coupled_block"
            : "periodic_airbox_matrix_free_coupled_block");
    const char *operator_source =
        problem.operator_source != nullptr ? problem.operator_source : default_operator_source;
    const char *artifact_revision =
        problem.artifact_revision != nullptr ? problem.artifact_revision : default_artifact_revision;
    const char *solver_kind =
        problem.solver_kind != nullptr ? problem.solver_kind : default_solver_kind;
    const char *solver_model = solver_kind;
    const char *default_frequency_point_solver_model = floquet_airbox
        ? (has_dense_operator
            ? "explicit_floquet_airbox_coupled_block"
            : "matrix_free_floquet_airbox_coupled_block")
        : (has_dense_operator
            ? "explicit_periodic_airbox_coupled_block"
            : "matrix_free_periodic_airbox_coupled_block");
    const char *frequency_point_solver_model =
        problem.frequency_point_solver_model != nullptr
            ? problem.frequency_point_solver_model
            : default_frequency_point_solver_model;

    PeriodicAirboxPhiGaugeDiagnostics phi_gauge_diagnostics{};
    std::vector<double> gauged_stiffness_matrix;
    std::vector<double> gauged_mass_matrix;
    std::vector<double> gauged_drive_real;
    std::vector<double> gauged_drive_imag;
    const double *stiffness_matrix = problem.stiffness_matrix_row_major;
    const double *mass_matrix = problem.mass_matrix_row_major;
    const double *drive_real = problem.drive_real;
    const double *drive_imag = problem.drive_imag;
    if (has_matrix_free_provider) {
        phi_gauge_diagnostics.phi_gauge_policy =
            "matrix_free_provider_responsibility";
    }
    if (has_dense_operator &&
        delta_phi_dof_count > 0 &&
        detects_constant_phi_nullspace(
            problem.stiffness_matrix_row_major,
            coupled_complex_dof_count,
            delta_m_tangent_dof_count,
            delta_phi_dof_count) &&
        detects_constant_phi_nullspace(
            problem.mass_matrix_row_major,
            coupled_complex_dof_count,
            delta_m_tangent_dof_count,
            delta_phi_dof_count)) {
        const std::size_t matrix_value_count = static_cast<std::size_t>(
            coupled_complex_dof_count * coupled_complex_dof_count);
        gauged_stiffness_matrix.assign(
            problem.stiffness_matrix_row_major,
            problem.stiffness_matrix_row_major + matrix_value_count);
        gauged_mass_matrix.assign(
            problem.mass_matrix_row_major,
            problem.mass_matrix_row_major + matrix_value_count);
        gauged_drive_real.assign(
            problem.drive_real,
            problem.drive_real + static_cast<std::size_t>(coupled_complex_dof_count));
        if (problem.drive_imag != nullptr) {
            gauged_drive_imag.assign(
                problem.drive_imag,
                problem.drive_imag + static_cast<std::size_t>(coupled_complex_dof_count));
        }

        const std::uint64_t gauge_row = coupled_complex_dof_count - 1;
        for (std::uint64_t column = 0; column < coupled_complex_dof_count; ++column) {
            const std::size_t index = static_cast<std::size_t>(
                gauge_row * coupled_complex_dof_count + column);
            gauged_stiffness_matrix[index] = 0.0;
            gauged_mass_matrix[index] = 0.0;
        }
        const double mean_weight = 1.0 / static_cast<double>(delta_phi_dof_count);
        for (std::uint64_t phi = 0; phi < delta_phi_dof_count; ++phi) {
            gauged_stiffness_matrix[
                static_cast<std::size_t>(
                    gauge_row * coupled_complex_dof_count + delta_m_tangent_dof_count + phi)] =
                mean_weight;
        }
        gauged_drive_real[static_cast<std::size_t>(gauge_row)] = 0.0;
        if (!gauged_drive_imag.empty()) {
            gauged_drive_imag[static_cast<std::size_t>(gauge_row)] = 0.0;
        }
        stiffness_matrix = gauged_stiffness_matrix.data();
        mass_matrix = gauged_mass_matrix.data();
        drive_real = gauged_drive_real.data();
        drive_imag = gauged_drive_imag.empty() ? nullptr : gauged_drive_imag.data();
        phi_gauge_diagnostics.phi_nullspace_detected = true;
        phi_gauge_diagnostics.phi_gauge_constraint_applied = true;
        phi_gauge_diagnostics.phi_gauge_policy = "mean_zero";
    }

    std::vector<double> response_real(static_cast<std::size_t>(
        coupled_complex_dof_count * request.solve_request.frequency_count));
    std::vector<double> response_imag(static_cast<std::size_t>(
        coupled_complex_dof_count * request.solve_request.frequency_count));
    std::vector<double> residual_l2_norm(static_cast<std::size_t>(
        request.solve_request.frequency_count));
    std::vector<double> relative_residual_l2_norm(static_cast<std::size_t>(
        request.solve_request.frequency_count));

    DenseDrivenResponseValidationResult validation_result{};
    FrequencyDomainStatus validation_status = FrequencyDomainStatus::ok;
    if (has_dense_operator) {
        validation_status = solve_dense_driven_response_validation_problem(
            DenseDrivenResponseValidationProblem{
                coupled_complex_dof_count,
                request.solve_request.frequencies_hz,
                request.solve_request.frequency_count,
                stiffness_matrix,
                mass_matrix,
                nullptr,
                nullptr,
                drive_real,
                response_real.data(),
                response_imag.data(),
                coupled_complex_dof_count * request.solve_request.frequency_count,
                residual_l2_norm.data(),
                relative_residual_l2_norm.data(),
                request.solve_request.frequency_count,
                request.cancel_requested,
                request.cancel_user_data,
                drive_imag,
            },
            &validation_result);
    } else {
        ProductionCpuDrivenResponseResult production_result{};
        const double solver_relative_tolerance =
            production_frequency_response_relative_tolerance(request);
        const double solver_absolute_tolerance =
            production_frequency_response_absolute_tolerance(request);
        const std::uint64_t solver_max_iterations =
            production_frequency_response_max_iterations(request);
        const std::uint64_t solver_restart_iterations =
            production_frequency_response_restart_iterations(request, solver_max_iterations);
        const std::uint64_t solver_progress_interval =
            production_frequency_response_progress_interval(request);
        validation_status = solve_production_cpu_driven_response(
            ProductionCpuDrivenResponseProblem{
                coupled_complex_dof_count,
                request.solve_request.frequencies_hz,
                request.solve_request.frequency_count,
                drive_real,
                problem.apply_stiffness,
                problem.apply_mass,
                problem.apply_complex_stiffness,
                problem.apply_complex_mass,
                problem.operator_user_data,
                solver_relative_tolerance,
                solver_max_iterations,
                solver_restart_iterations,
                response_real.data(),
                response_imag.data(),
                coupled_complex_dof_count * request.solve_request.frequency_count,
                residual_l2_norm.data(),
                relative_residual_l2_norm.data(),
                request.solve_request.frequency_count,
                request.cancel_requested,
                request.cancel_user_data,
                request.progress_callback,
                request.progress_user_data,
                drive_imag,
                angular_frequency_sign(request.phase_convention),
                nullptr,
                nullptr,
                solver_progress_interval,
                problem.apply_right_preconditioner,
                problem.right_preconditioner_user_data,
                problem.right_preconditioner_name,
                delta_m_tangent_dof_count,
                delta_phi_dof_count,
                "coupled_block",
                solver_absolute_tolerance,
            },
            &production_result);
        validation_result.completed_frequency_count = production_result.completed_frequency_count;
        validation_result.response_dof_count = production_result.response_dof_count;
        validation_result.response_frequency_count = production_result.completed_frequency_count;
        validation_result.max_frequency_hz = production_result.max_frequency_hz;
        validation_result.max_abs_response = production_result.max_abs_response;
        validation_result.residual_l2_norm = production_result.residual_l2_norm;
        validation_result.relative_residual_l2_norm =
            production_result.relative_residual_l2_norm;
        validation_result.rhs_delta_m_l2_norm = production_result.rhs_delta_m_l2_norm;
        validation_result.rhs_delta_phi_l2_norm = production_result.rhs_delta_phi_l2_norm;
        validation_result.residual_delta_m_l2_norm =
            production_result.residual_delta_m_l2_norm;
        validation_result.residual_delta_phi_l2_norm =
            production_result.residual_delta_phi_l2_norm;
        validation_result.relative_residual_delta_m_l2_norm =
            production_result.relative_residual_delta_m_l2_norm;
        validation_result.relative_residual_delta_phi_l2_norm =
            production_result.relative_residual_delta_phi_l2_norm;
        validation_result.response_delta_m_l2_norm =
            production_result.response_delta_m_l2_norm;
        validation_result.response_delta_phi_l2_norm =
            production_result.response_delta_phi_l2_norm;
        validation_result.coupled_block_norms_available =
            production_result.coupled_block_norms_available;
        std::strncpy(
            validation_result.coupled_residual_partition_status,
            production_result.coupled_residual_partition_status,
            63);
        validation_result.coupled_residual_partition_status[63] = '\0';
        copy_production_cpu_diagnostics(production_result, validation_result);
        std::snprintf(
            validation_result.error_message,
            sizeof(validation_result.error_message),
            "%s",
            production_result.error_message);
    }
    if (validation_status != FrequencyDomainStatus::ok) {
        result.status = validation_status;
        assign_result_strings(
            result,
            validation_result.error_message,
            status_diagnostics_json(validation_status),
            status_result_json(validation_status),
            "");
        return result.status;
    }
    if (floquet_airbox) {
        double delta_phi_phase_max_residual = 0.0;
        char phase_validation_error[128]{};
        if (!validate_floquet_airbox_delta_phi_phase_response(
                request,
                response_real.data(),
                response_imag.data(),
                validation_result.completed_frequency_count,
                coupled_complex_dof_count,
                delta_m_tangent_dof_count,
                delta_phi_dof_count,
                delta_phi_phase_max_residual,
                phase_validation_error)) {
            return solve_periodic_airbox_validation_error(
                request,
                result,
                "floquet_airbox_delta_phi_phase_mismatch",
                phase_validation_error,
                "mismatch",
                delta_phi_phase_max_residual);
        }
        phi_gauge_diagnostics.delta_phi_phase_validation_status = "ok";
        phi_gauge_diagnostics.delta_phi_phase_max_residual =
            delta_phi_phase_max_residual;
        phi_gauge_diagnostics.delta_phi_seam_validation_status = "ok";
        phi_gauge_diagnostics.delta_phi_seam_max_after_offset =
            delta_phi_phase_max_residual;
        phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_real = 0.0;
        phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_imag = 0.0;
        phi_gauge_diagnostics.delta_phi_flux_validation_status = "not_evaluated";
        phi_gauge_diagnostics.delta_phi_flux_validation_reason =
            "floquet_airbox_flux_validation_geometry_unavailable";
    } else {
        double delta_phi_seam_max_after_offset = 0.0;
        double delta_phi_seam_best_constant_offset_real = 0.0;
        double delta_phi_seam_best_constant_offset_imag = 0.0;
        char seam_validation_error[128]{};
        if (!validate_periodic_airbox_k0_delta_phi_seam_response(
                request,
                response_real.data(),
                response_imag.data(),
                validation_result.completed_frequency_count,
                coupled_complex_dof_count,
                delta_m_tangent_dof_count,
                delta_phi_dof_count,
                delta_phi_seam_max_after_offset,
                delta_phi_seam_best_constant_offset_real,
                delta_phi_seam_best_constant_offset_imag,
                seam_validation_error)) {
            return solve_periodic_airbox_validation_error(
                request,
                result,
                "periodic_airbox_k0_delta_phi_seam_mismatch",
                seam_validation_error,
                "mismatch",
                delta_phi_seam_max_after_offset);
        }
        phi_gauge_diagnostics.delta_phi_phase_validation_status = "ok";
        phi_gauge_diagnostics.delta_phi_phase_max_residual =
            delta_phi_seam_max_after_offset;
        phi_gauge_diagnostics.delta_phi_seam_validation_status = "ok";
        phi_gauge_diagnostics.delta_phi_seam_max_after_offset =
            delta_phi_seam_max_after_offset;
        phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_real =
            delta_phi_seam_best_constant_offset_real;
        phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_imag =
            delta_phi_seam_best_constant_offset_imag;
        phi_gauge_diagnostics.delta_phi_flux_validation_status = "not_evaluated";
        phi_gauge_diagnostics.delta_phi_flux_validation_reason =
            "normal_flux_diagnostic_payload_unavailable";
    }

    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const FrequencyDomainStatus artifact_status = write_periodic_airbox_coupled_block_artifacts(
        request,
        validation_result,
        phi_gauge_diagnostics,
        artifact_revision,
        solver_kind,
        solver_model,
        frequency_point_solver_model,
        operator_source,
        "ok",
        true,
        "",
        response_real.data(),
        response_imag.data(),
        nullptr,
        nullptr,
        residual_l2_norm.data(),
        relative_residual_l2_norm.data(),
        manifest_path,
        artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }
    const std::uint64_t written_frequency_point_artifacts =
        has_output_directory(request.output_directory)
            ? validation_result.completed_frequency_count
            : 0;

    char direct_diagnostics_error[128]{};
    const std::string direct_coupled_block_norms_json =
        coupled_block_norms_diagnostics_json(validation_result, direct_diagnostics_error);
    const char *requested_execution_lane = execution_lane_to_string(request.execution_lane);
    std::string diagnostics_json;
    ResponseJsonWithPath<512> result_json{};
    const bool diagnostics_written = append_format(
        diagnostics_json,
        direct_diagnostics_error,
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"%s\","
        "\"production_solver_requested\":true,"
        "\"production_solver_available\":true,"
        "\"validation_fallback_used\":false,"
        "\"periodic_airbox_coupled_block_solver\":true,"
        "\"mfem_coupled_block_assembly\":false,"
        "\"dynamic_demag_operator_source\":\"%s\","
        "\"requested_magnetic_bc\":\"%s\","
        "\"resolved_magnetic_bc\":\"%s\","
        "\"requested_magnetostatic_bc\":\"%s\","
        "\"resolved_magnetostatic_bc\":\"%s\","
        "\"magnetic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_constraint_set_count\":%llu,"
        "\"delta_m_tangent_dof_count\":%llu,"
        "\"delta_phi_dof_count\":%llu,"
        "\"coupled_complex_dof_count\":%llu,"
        "%s"
        "\"phi_nullspace_detected\":%s,"
        "\"phi_gauge_policy\":\"%s\","
        "\"phi_gauge_constraint_applied\":%s,"
        "\"delta_phi_phase_validation_status\":\"%s\","
        "\"delta_phi_phase_max_residual\":%.17g,"
        "\"delta_phi_flux_validation_status\":\"%s\","
        "\"delta_phi_flux_validation_reason\":\"%s\","
        "\"completed_frequency_point_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"max_abs_response\":%.17g,"
        "\"relative_residual_l2_norm\":%.17g}",
        requested_execution_lane,
        requested_execution_lane,
        operator_source,
        floquet_airbox ? "floquet" : "periodic",
        floquet_airbox ? "floquet" : "periodic",
        floquet_airbox ? "floquet_airbox" : "periodic_airbox_k0",
        floquet_airbox ? "floquet_airbox" : "periodic_airbox_k0",
        static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
        static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
        static_cast<unsigned long long>(delta_m_tangent_dof_count),
        static_cast<unsigned long long>(delta_phi_dof_count),
        static_cast<unsigned long long>(coupled_complex_dof_count),
        direct_coupled_block_norms_json.c_str(),
        phi_gauge_diagnostics.phi_nullspace_detected ? "true" : "false",
        phi_gauge_diagnostics.phi_gauge_policy,
        phi_gauge_diagnostics.phi_gauge_constraint_applied ? "true" : "false",
        phi_gauge_diagnostics.delta_phi_phase_validation_status,
        phi_gauge_diagnostics.delta_phi_phase_max_residual,
        phi_gauge_diagnostics.delta_phi_flux_validation_status,
        phi_gauge_diagnostics.delta_phi_flux_validation_reason,
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(written_frequency_point_artifacts),
        validation_result.max_abs_response,
        validation_result.relative_residual_l2_norm);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"ok\","
        "\"completed_frequency_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"%s\","
        "\"periodic_airbox_coupled_block_solver\":true,"
        "\"max_frequency_hz\":%.17g,"
        "\"max_abs_response\":%.17g,"
        "\"artifact_manifest_path\":\"%s\"}",
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(written_frequency_point_artifacts),
        requested_execution_lane,
        requested_execution_lane,
        validation_result.max_frequency_hz,
        validation_result.max_abs_response,
        escape_json_string(manifest_path).c_str());
    if (!diagnostics_written ||
        result_written < 0 ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            !diagnostics_written
                ? direct_diagnostics_error
                : "periodic-airbox coupled block result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::ok;
    result.completed_frequency_count = validation_result.completed_frequency_count;
    result.written_frequency_point_artifacts = written_frequency_point_artifacts;
    assign_result_strings(
        result,
        "",
        diagnostics_json.c_str(),
        result_json,
        manifest_path);
    return result.status;
}

FrequencyDomainStatus solve_periodic_airbox_dynamic_demag_mfem_phi_consistency_schur(
    DrivenFrequencyResponseSolveRequest request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const std::uint64_t delta_m_tangent_dof_count =
        request.periodic_airbox_delta_m_tangent_dof_count;
    const std::uint64_t delta_phi_dof_count =
        request.periodic_airbox_delta_phi_dof_count;
    const std::uint64_t coupled_dof_count =
        delta_m_tangent_dof_count + delta_phi_dof_count;
    const char *requested_execution_lane =
        execution_lane_to_string(request.execution_lane);
    const bool production_gpu =
        request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu;
    const char *uses_gpu_poisson =
        frequency_response_uses_gpu_poisson_json(production_gpu, &request);
    const char *demag_operator_mode =
        frequency_response_demag_operator_mode(production_gpu, &request);
    const char *hypre_execution_policy =
        frequency_response_hypre_execution_policy(production_gpu, &request);
    const char *demag_provider_residency =
        frequency_response_demag_provider_residency(production_gpu, &request);
    if (!problem.enabled ||
        (problem.apply_demag_tangent_with_potential == nullptr &&
         !(production_gpu && request.demag_sparse_blocks != nullptr)) ||
        problem.drive_real == nullptr ||
        problem.descriptor.tangent_dof_count != delta_m_tangent_dof_count ||
        problem.layout.tangent_dof_count != delta_m_tangent_dof_count ||
        request.solve_request.operator_request.tangent_dof_count != delta_m_tangent_dof_count ||
        delta_phi_dof_count == 0 ||
        coupled_dof_count == 0 ||
        problem.descriptor.node_count == 0 ||
        problem.nodes == nullptr) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_mfem_phi_consistency_schur_layout_mismatch",
            "periodic-airbox MFEM phi-consistency Schur provider requires matching delta_m/delta_phi layouts and a demag tangent-with-potential callback",
            "not_evaluated",
            0.0);
    }

    MfemPhiConsistencySchurProviderContext context{};
    context.use_gpu_operator = production_gpu;
    context.delta_m_tangent_dof_count = delta_m_tangent_dof_count;
    context.delta_phi_dof_count = delta_phi_dof_count;
    if (context.use_gpu_operator) {
        context.gpu_adapter.request = &request;
        context.gpu_adapter.stiffness_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.gpu_adapter.mass_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.gpu_adapter.demag_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.gpu_adapter.demag_phi_workspace.resize(static_cast<std::size_t>(delta_phi_dof_count));
        context.gpu_adapter.projected_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.gpu_adapter.static_periodic_projection_workspace.resize(
            static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.request = &request;
        context.adapter.zeeman_blocks.resize(static_cast<std::size_t>(problem.descriptor.node_count));
        context.adapter.uniaxial_anisotropy_blocks.resize(static_cast<std::size_t>(problem.descriptor.node_count));
        context.adapter.exchange_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.zeeman_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.uniaxial_anisotropy_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.dmi_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.dmi_delta_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
        context.adapter.dmi_residual_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
        context.adapter.dmi_field_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
        context.adapter.demag_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.demag_phi_workspace.resize(static_cast<std::size_t>(delta_phi_dof_count));
        context.adapter.effective_field_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.stiffness_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.mass_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.projected_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.static_periodic_projection_workspace.resize(
            static_cast<std::size_t>(delta_m_tangent_dof_count));
    } else {
        context.adapter.request = &request;
        context.adapter.zeeman_blocks.resize(static_cast<std::size_t>(problem.descriptor.node_count));
        context.adapter.uniaxial_anisotropy_blocks.resize(static_cast<std::size_t>(problem.descriptor.node_count));
        context.adapter.exchange_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.zeeman_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.uniaxial_anisotropy_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.dmi_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.dmi_delta_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
        context.adapter.dmi_residual_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
        context.adapter.dmi_field_xyz.resize(static_cast<std::size_t>(problem.descriptor.full_dof_count));
        context.adapter.demag_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.demag_phi_workspace.resize(static_cast<std::size_t>(delta_phi_dof_count));
        context.adapter.effective_field_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.stiffness_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.mass_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.projected_tangent.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        context.adapter.static_periodic_projection_workspace.resize(
            static_cast<std::size_t>(delta_m_tangent_dof_count));
    }
    context.demag_tangent_workspace.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
    context.delta_phi_workspace.resize(static_cast<std::size_t>(delta_phi_dof_count));
    std::vector<std::uint64_t> &static_periodic_representative_node =
        context.use_gpu_operator
            ? context.gpu_adapter.static_periodic_representative_node
            : context.adapter.static_periodic_representative_node;
    std::vector<std::uint64_t> &static_periodic_representative_count =
        context.use_gpu_operator
            ? context.gpu_adapter.static_periodic_representative_count
            : context.adapter.static_periodic_representative_count;

    char projection_error[128]{};
    if (!build_static_periodic_representatives(
            problem,
            static_periodic_representative_node,
            static_periodic_representative_count,
            projection_error)) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_static_periodic_projection_error",
            projection_error,
            "not_evaluated",
            0.0);
    }
    if (context.use_gpu_operator) {
        context.adapter.static_periodic_representative_node =
            context.gpu_adapter.static_periodic_representative_node;
        context.adapter.static_periodic_representative_count =
            context.gpu_adapter.static_periodic_representative_count;
    }
    constexpr double static_periodic_tolerance = 1.0e-10;
    const double static_periodic_frame_mismatch =
        max_static_periodic_frame_mismatch(
            static_periodic_representative_node,
            problem);
    if (static_periodic_frame_mismatch > static_periodic_tolerance) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_static_periodic_frame_mismatch",
            "periodic-airbox MFEM phi-consistency Schur provider requires matching equilibrium tangent frames",
            "not_evaluated",
            0.0);
    }
    if (!build_static_periodic_reduced_tangent_map(
            static_periodic_representative_node,
            static_periodic_representative_count,
            context.reduced_tangent_map)) {
        return solve_periodic_airbox_validation_error(
            request,
            result,
            "periodic_airbox_static_periodic_reduction_error",
            "periodic-airbox MFEM phi-consistency Schur provider could not build reduced magnetic tangent map",
            "not_evaluated",
            0.0);
    }
    const bool static_periodic_reduced_magnetic_solve =
        context.reduced_tangent_map.active();
    const std::uint64_t magnetic_krylov_dof_count =
        static_periodic_reduced_magnetic_solve
            ? context.reduced_tangent_map.reduced_tangent_dof_count
            : delta_m_tangent_dof_count;
    char preconditioner_setup_error[128]{};
    const MfemTangentPreconditionerVariantRequest requested_preconditioner_variant =
        requested_mfem_tangent_preconditioner_variant(&request);
    const char *requested_preconditioner_variant_name =
        mfem_tangent_preconditioner_variant_request_name(
            requested_preconditioner_variant);
    if (requested_preconditioner_variant != MfemTangentPreconditionerVariantRequest::none) {
        const FrequencyDomainStatus preconditioner_setup_status =
            setup_mfem_tangent_block_jacobi_preconditioner(
                context.adapter,
                preconditioner_setup_error);
        if (preconditioner_setup_status != FrequencyDomainStatus::ok) {
            return solve_periodic_airbox_validation_error(
                request,
                result,
                "periodic_airbox_mfem_phi_consistency_schur_preconditioner_setup_error",
                preconditioner_setup_error,
                "not_evaluated",
                0.0);
        }
    }
    const char *preconditioner_variant =
        mfem_tangent_preconditioner_variant(context.adapter);

    std::vector<double> drive_real(static_cast<std::size_t>(delta_m_tangent_dof_count), 0.0);
    std::vector<double> drive_imag;
    const double *magnetic_drive_real = problem.drive_real;
    const double *magnetic_drive_imag = problem.drive_imag;
    std::vector<double> projected_drive_real;
    std::vector<double> projected_drive_imag;
    const bool static_periodic_projection =
        !static_periodic_representative_node.empty();
    if (static_periodic_projection) {
        double static_periodic_drive_max_mismatch =
            max_static_periodic_tangent_mismatch(
                static_periodic_representative_node,
                problem.drive_real);
        if (problem.drive_imag != nullptr) {
            static_periodic_drive_max_mismatch = std::max(
                static_periodic_drive_max_mismatch,
                max_static_periodic_tangent_mismatch(
                    static_periodic_representative_node,
                    problem.drive_imag));
        }
        if (static_periodic_drive_max_mismatch > static_periodic_tolerance) {
            return solve_periodic_airbox_validation_error(
                request,
                result,
                "periodic_airbox_static_periodic_drive_mismatch",
                "periodic-airbox MFEM phi-consistency Schur provider requires periodic tangent drive values",
                "not_evaluated",
                0.0);
        }
        projected_drive_real.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
        project_static_periodic_tangent(
            static_periodic_representative_node,
            static_periodic_representative_count,
            problem.drive_real,
            projected_drive_real.data());
        magnetic_drive_real = projected_drive_real.data();
        if (problem.drive_imag != nullptr) {
            projected_drive_imag.resize(static_cast<std::size_t>(delta_m_tangent_dof_count));
            project_static_periodic_tangent(
                static_periodic_representative_node,
                static_periodic_representative_count,
                problem.drive_imag,
                projected_drive_imag.data());
            magnetic_drive_imag = projected_drive_imag.data();
        }
    }
    std::memcpy(
        drive_real.data(),
        magnetic_drive_real,
        static_cast<std::size_t>(delta_m_tangent_dof_count * sizeof(double)));
    if (magnetic_drive_imag != nullptr) {
        drive_imag.assign(static_cast<std::size_t>(delta_m_tangent_dof_count), 0.0);
        std::memcpy(
            drive_imag.data(),
            magnetic_drive_imag,
            static_cast<std::size_t>(delta_m_tangent_dof_count * sizeof(double)));
    }
    std::vector<double> krylov_drive_real(
        static_cast<std::size_t>(magnetic_krylov_dof_count),
        0.0);
    if (static_periodic_reduced_magnetic_solve) {
        compress_static_periodic_tangent_to_reduced(
            context.reduced_tangent_map,
            static_periodic_representative_count,
            drive_real.data(),
            krylov_drive_real.data());
    } else {
        krylov_drive_real = drive_real;
    }
    std::vector<double> krylov_drive_imag;
    if (!drive_imag.empty()) {
        krylov_drive_imag.assign(
            static_cast<std::size_t>(magnetic_krylov_dof_count),
            0.0);
        if (static_periodic_reduced_magnetic_solve) {
            compress_static_periodic_tangent_to_reduced(
                context.reduced_tangent_map,
                static_periodic_representative_count,
                drive_imag.data(),
                krylov_drive_imag.data());
        } else {
            krylov_drive_imag = drive_imag;
        }
    }

    std::vector<double> response_real(static_cast<std::size_t>(
        magnetic_krylov_dof_count * request.solve_request.frequency_count));
    std::vector<double> response_imag(static_cast<std::size_t>(
        magnetic_krylov_dof_count * request.solve_request.frequency_count));
    std::vector<double> residual_l2_norm(static_cast<std::size_t>(
        request.solve_request.frequency_count));
    std::vector<double> relative_residual_l2_norm(static_cast<std::size_t>(
        request.solve_request.frequency_count));
    std::vector<double> artifact_response_real;
    std::vector<double> artifact_response_imag;
    std::vector<double> artifact_h_demag_real;
    std::vector<double> artifact_h_demag_imag;
    auto materialize_artifact_response =
        [&](std::uint64_t completed_frequency_count,
            char error_message[128]) noexcept -> FrequencyDomainStatus {
        artifact_response_real.assign(
            static_cast<std::size_t>(coupled_dof_count * completed_frequency_count),
            0.0);
        artifact_response_imag.assign(
            static_cast<std::size_t>(coupled_dof_count * completed_frequency_count),
            0.0);
        artifact_h_demag_real.assign(
            static_cast<std::size_t>(
                delta_m_tangent_dof_count * completed_frequency_count),
            0.0);
        artifact_h_demag_imag.assign(
            static_cast<std::size_t>(
                delta_m_tangent_dof_count * completed_frequency_count),
            0.0);
        for (std::uint64_t frequency_index = 0;
             frequency_index < completed_frequency_count;
             ++frequency_index) {
            const std::uint64_t magnetic_offset =
                frequency_index * magnetic_krylov_dof_count;
            const std::uint64_t artifact_offset =
                frequency_index * coupled_dof_count;
            const std::uint64_t demag_offset =
                frequency_index * delta_m_tangent_dof_count;
            double *artifact_real =
                artifact_response_real.data() + artifact_offset;
            double *artifact_imag =
                artifact_response_imag.data() + artifact_offset;
            double *h_demag_real =
                artifact_h_demag_real.data() + demag_offset;
            double *h_demag_imag =
                artifact_h_demag_imag.data() + demag_offset;
            const double *magnetic_real =
                response_real.data() + magnetic_offset;
            const double *magnetic_imag =
                response_imag.data() + magnetic_offset;
            if (static_periodic_reduced_magnetic_solve) {
                lift_static_periodic_tangent_from_reduced(
                    context.reduced_tangent_map,
                    magnetic_real,
                    artifact_real);
                lift_static_periodic_tangent_from_reduced(
                    context.reduced_tangent_map,
                    magnetic_imag,
                    artifact_imag);
            } else if (static_periodic_projection) {
                project_static_periodic_tangent(
                    static_periodic_representative_node,
                    static_periodic_representative_count,
                    magnetic_real,
                    artifact_real);
                project_static_periodic_tangent(
                    static_periodic_representative_node,
                    static_periodic_representative_count,
                    magnetic_imag,
                    artifact_imag);
            } else {
                std::memcpy(
                    artifact_real,
                    magnetic_real,
                    static_cast<std::size_t>(delta_m_tangent_dof_count * sizeof(double)));
                std::memcpy(
                    artifact_imag,
                    magnetic_imag,
                    static_cast<std::size_t>(delta_m_tangent_dof_count * sizeof(double)));
            }
            const FrequencyDomainStatus phi_real_status =
                problem.apply_demag_tangent_with_potential(
                    problem.demag_tangent_user_data,
                    artifact_real,
                    h_demag_real,
                    artifact_real + delta_m_tangent_dof_count,
                    delta_phi_dof_count,
                    error_message);
            if (phi_real_status != FrequencyDomainStatus::ok) {
                return phi_real_status;
            }
            const FrequencyDomainStatus phi_imag_status =
                problem.apply_demag_tangent_with_potential(
                    problem.demag_tangent_user_data,
                    artifact_imag,
                    h_demag_imag,
                    artifact_imag + delta_m_tangent_dof_count,
                    delta_phi_dof_count,
                    error_message);
            if (phi_imag_status != FrequencyDomainStatus::ok) {
                return phi_imag_status;
            }
        }
        return FrequencyDomainStatus::ok;
    };
    auto populate_h_demag_seam_diagnostics =
        [&](std::uint64_t completed_frequency_count,
            PeriodicAirboxPhiGaugeDiagnostics &diagnostics,
            char error_message[128]) noexcept -> FrequencyDomainStatus {
        if (completed_frequency_count == 0) {
            diagnostics.h_demag_seam_validation_status = "not_evaluated";
            diagnostics.h_demag_seam_validation_reason =
                "no_completed_frequency_points";
            diagnostics.h_demag_seam_max_tangent_mismatch = 0.0;
            return FrequencyDomainStatus::ok;
        }
        if (artifact_h_demag_real.empty() || artifact_h_demag_imag.empty()) {
            diagnostics.h_demag_seam_validation_status = "not_available";
            diagnostics.h_demag_seam_validation_reason =
                "h_demag_frequency_point_payload_not_available";
            diagnostics.h_demag_seam_max_tangent_mismatch = 0.0;
            return FrequencyDomainStatus::validation_error;
        }
        diagnostics.h_demag_seam_max_tangent_mismatch =
            max_static_periodic_tangent_mismatch(
                static_periodic_representative_node,
                artifact_h_demag_real.data(),
                artifact_h_demag_imag.data(),
                completed_frequency_count,
                delta_m_tangent_dof_count);
        constexpr double h_demag_seam_tolerance = 1.0e-7;
        if (diagnostics.h_demag_seam_max_tangent_mismatch >
            h_demag_seam_tolerance) {
            diagnostics.h_demag_seam_validation_status = "failed";
            diagnostics.h_demag_seam_validation_reason =
                "h_demag_tangent_seam_mismatch";
            std::snprintf(
                error_message,
                128,
                "periodic-airbox k=0 dynamic H_demag response violates periodic tangent seam constraints");
            return FrequencyDomainStatus::validation_error;
        }
        diagnostics.h_demag_seam_validation_status = "ok";
        diagnostics.h_demag_seam_validation_reason =
            "evaluated_tangent_periodic_pairs";
        return FrequencyDomainStatus::ok;
    };

    const double solver_relative_tolerance =
        production_frequency_response_relative_tolerance(request);
    const double solver_absolute_tolerance =
        production_frequency_response_absolute_tolerance(request);
    const std::uint64_t solver_max_iterations =
        production_frequency_response_max_iterations(request);
    const std::uint64_t solver_restart_iterations =
        production_frequency_response_restart_iterations(request, solver_max_iterations);
    const std::uint64_t solver_progress_interval =
        production_frequency_response_progress_interval(request);

    std::string cudss_fallback_reason;
    if (production_gpu &&
        request.gpu_direct_policy != DrivenFrequencyResponseGpuDirectPolicy::Disabled) {
        if (request.demag_sparse_blocks != nullptr) {
            const std::uint64_t exported_phi_stride =
                request.demag_sparse_blocks->is_periodic_reduced != 0u
                    ? request.demag_sparse_blocks->full_node_count
                    : request.demag_sparse_blocks->phi_dof_count;
            if (exported_phi_stride != delta_phi_dof_count) {
                return solve_periodic_airbox_validation_error(
                    request,
                    result,
                    "periodic_airbox_cudss_delta_phi_stride_mismatch",
                    "periodic-airbox cuDSS exported delta_phi stride does not match periodic_airbox_delta_phi_dof_count",
                    "not_evaluated",
                    0.0);
            }
        }
        const std::uint64_t freq_count = request.solve_request.frequency_count;
        std::vector<double> cudss_q_real(
            static_cast<std::size_t>(delta_m_tangent_dof_count * freq_count), 0.0);
        std::vector<double> cudss_q_imag(
            static_cast<std::size_t>(delta_m_tangent_dof_count * freq_count), 0.0);
        std::vector<double> cudss_phi_real(
            static_cast<std::size_t>(delta_phi_dof_count * freq_count), 0.0);
        std::vector<double> cudss_phi_imag(
            static_cast<std::size_t>(delta_phi_dof_count * freq_count), 0.0);
        artifact_h_demag_real.assign(
            static_cast<std::size_t>(delta_m_tangent_dof_count * freq_count), 0.0);
        artifact_h_demag_imag.assign(
            static_cast<std::size_t>(delta_m_tangent_dof_count * freq_count), 0.0);

        DrivenFrequencyResponseSolveRequest cudss_request = request;
        cudss_request.solver_options.relative_tolerance = solver_relative_tolerance;
        cudss_request.solver_options.absolute_tolerance = solver_absolute_tolerance;
        DrivenResponseCudssOutcome cudss_outcome{};
        const FrequencyDomainStatus cudss_status = solve_driven_response_gpu_cudss(
            cudss_request,
            drive_real.data(),
            drive_imag.empty() ? nullptr : drive_imag.data(),
            cudss_q_real.data(),
            cudss_q_imag.data(),
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            cudss_phi_real.data(),
            cudss_phi_imag.data(),
            artifact_h_demag_real.data(),
            artifact_h_demag_imag.data(),
            &cudss_outcome);
        if (cudss_status == FrequencyDomainStatus::ok && cudss_outcome.used_cudss) {
            const std::uint64_t completed = cudss_outcome.completed_frequency_count;
            artifact_response_real.assign(
                static_cast<std::size_t>(coupled_dof_count * completed), 0.0);
            artifact_response_imag.assign(
                static_cast<std::size_t>(coupled_dof_count * completed), 0.0);
            double max_frequency_hz = 0.0;
            double max_abs_response = 0.0;
            double max_residual = 0.0;
            double max_rel_residual = 0.0;
            double response_delta_m_norm_sq = 0.0;
            double response_delta_phi_norm_sq = 0.0;
            for (std::uint64_t k = 0; k < completed; ++k) {
                max_frequency_hz =
                    std::max(max_frequency_hz, request.solve_request.frequencies_hz[k]);
                max_residual =
                    std::max(max_residual, residual_l2_norm[static_cast<std::size_t>(k)]);
                max_rel_residual = std::max(
                    max_rel_residual,
                    relative_residual_l2_norm[static_cast<std::size_t>(k)]);
                const std::uint64_t art_off = k * coupled_dof_count;
                const std::uint64_t q_off = k * delta_m_tangent_dof_count;
                const std::uint64_t phi_off = k * delta_phi_dof_count;
                for (std::uint64_t d = 0; d < delta_m_tangent_dof_count; ++d) {
                    const double re = cudss_q_real[static_cast<std::size_t>(q_off + d)];
                    const double im = cudss_q_imag[static_cast<std::size_t>(q_off + d)];
                    artifact_response_real[static_cast<std::size_t>(art_off + d)] = re;
                    artifact_response_imag[static_cast<std::size_t>(art_off + d)] = im;
                    response_delta_m_norm_sq += re * re + im * im;
                    max_abs_response = std::max(max_abs_response, std::hypot(re, im));
                }
                for (std::uint64_t d = 0; d < delta_phi_dof_count; ++d) {
                    const double re = cudss_phi_real[static_cast<std::size_t>(phi_off + d)];
                    const double im = cudss_phi_imag[static_cast<std::size_t>(phi_off + d)];
                    artifact_response_real
                        [static_cast<std::size_t>(art_off + delta_m_tangent_dof_count + d)] = re;
                    artifact_response_imag
                        [static_cast<std::size_t>(art_off + delta_m_tangent_dof_count + d)] = im;
                    response_delta_phi_norm_sq += re * re + im * im;
                    max_abs_response = std::max(max_abs_response, std::hypot(re, im));
                }
            }
            double rhs_norm_sq = 0.0;
            for (std::uint64_t d = 0; d < delta_m_tangent_dof_count; ++d) {
                const double dr = drive_real[static_cast<std::size_t>(d)];
                const double di =
                    drive_imag.empty() ? 0.0 : drive_imag[static_cast<std::size_t>(d)];
                rhs_norm_sq += dr * dr + di * di;
            }

            DenseDrivenResponseValidationResult validation_result{};
            validation_result.completed_frequency_count = completed;
            validation_result.response_dof_count = coupled_dof_count;
            validation_result.response_frequency_count = completed;
            validation_result.max_frequency_hz = max_frequency_hz;
            validation_result.max_abs_response = max_abs_response;
            validation_result.residual_l2_norm = max_residual;
            validation_result.relative_residual_l2_norm = max_rel_residual;
            validation_result.total_iteration_count = completed;
            validation_result.max_iterations_for_frequency = 1u;
            validation_result.restart_iterations_for_frequency = 1u;
            validation_result.progress_interval_iterations = solver_progress_interval;
            validation_result.solver_relative_tolerance = solver_relative_tolerance;
            validation_result.solver_absolute_tolerance = solver_absolute_tolerance;
            validation_result.rhs_l2_norm = std::sqrt(rhs_norm_sq);
            validation_result.response_delta_m_l2_norm = std::sqrt(response_delta_m_norm_sq);
            validation_result.response_delta_phi_l2_norm = std::sqrt(response_delta_phi_norm_sq);

            PeriodicAirboxPhiGaugeDiagnostics phi_gauge_diagnostics{};
            phi_gauge_diagnostics.phi_nullspace_detected = true;
            phi_gauge_diagnostics.phi_gauge_constraint_applied = true;
            phi_gauge_diagnostics.phi_gauge_policy = "mean_zero";
            char postsolve_error[128]{};
            const FrequencyDomainStatus phi_diag_status =
                populate_periodic_airbox_phi_gauge_response_diagnostics(
                    request,
                    artifact_response_real.data(),
                    artifact_response_imag.data(),
                    completed,
                    coupled_dof_count,
                    delta_m_tangent_dof_count,
                    delta_phi_dof_count,
                    phi_gauge_diagnostics,
                    postsolve_error);
            if (phi_diag_status != FrequencyDomainStatus::ok) {
                result.status = phi_diag_status;
                assign_result_strings(
                    result,
                    postsolve_error,
                    status_diagnostics_json(phi_diag_status),
                    status_result_json(phi_diag_status),
                    "");
                return result.status;
            }
            const FrequencyDomainStatus h_demag_diag_status =
                populate_h_demag_seam_diagnostics(
                    completed,
                    phi_gauge_diagnostics,
                    postsolve_error);
            if (h_demag_diag_status != FrequencyDomainStatus::ok) {
                result.status = h_demag_diag_status;
                assign_result_strings(
                    result,
                    postsolve_error,
                    status_diagnostics_json(h_demag_diag_status),
                    status_result_json(h_demag_diag_status),
                    "");
                return result.status;
            }

            std::string cudss_fields =
                build_cudss_success_diagnostics_fields_json(request, cudss_outcome);
            const char *operator_source = "exported_poisson_demag_sparse_blocks_cudss";
            ResponseArtifactPath manifest_path{};
            char artifact_error[128]{};
            // Both airbox artifacts take the effective tolerance from the solver-specific fields.
            const bool serialized = append_format(
                cudss_fields, artifact_error, "\"solver_relative_tolerance\":%.17g,",
                validation_result.solver_relative_tolerance);
            const FrequencyDomainStatus artifact_status = !serialized
                ? FrequencyDomainStatus::artifact_error
                : write_periodic_airbox_coupled_block_artifacts(
                    request,
                    validation_result,
                    phi_gauge_diagnostics,
                    "periodic-airbox-gpu-cudss-direct-v1",
                    "gpu_sparse_direct_cudss",
                    "gpu_sparse_direct_cudss",
                    "gpu_sparse_direct_cudss",
                    operator_source,
                    "ok",
                    true,
                    cudss_fields.c_str(),
                    artifact_response_real.data(),
                    artifact_response_imag.data(),
                    artifact_h_demag_real.data(),
                    artifact_h_demag_imag.data(),
                    residual_l2_norm.data(),
                    relative_residual_l2_norm.data(),
                    manifest_path,
                    artifact_error);
            if (artifact_status != FrequencyDomainStatus::ok) {
                result.status = artifact_status;
                assign_result_strings(
                    result,
                    artifact_error,
                    status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                    status_result_json(FrequencyDomainStatus::artifact_error),
                    "");
                return result.status;
            }
            const std::uint64_t written_artifacts =
                has_output_directory(request.output_directory) ? completed : 0u;
            std::string diagnostics_json;
            char direct_diag_error[128]{};
            ResponseJsonWithPath<1024> result_json{};
            const bool diag_ok = append_format(
                diagnostics_json,
                direct_diag_error,
                "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
                "\"solver_engine\":\"native_fem_mfem_driven_response\","
                "\"status\":\"ok\","
                "\"complete\":true,"
                "\"requested_execution_lane\":\"%s\","
                "\"resolved_execution_lane\":\"%s\","
                "\"production_solver_requested\":true,"
                "\"production_solver_available\":true,"
                "\"validation_fallback_used\":false,"
                "\"periodic_airbox_coupled_block_solver\":true,"
                "\"mfem_coupled_block_assembly\":true,"
                "\"matrix_free_solver\":false,"
                "%s"
                "\"dynamic_demag_operator_source\":\"%s\","
                "\"uses_gpu_poisson\":%s,"
                "\"demag_operator_mode\":\"%s\","
                "\"requested_magnetic_bc\":\"periodic\","
                "\"resolved_magnetic_bc\":\"periodic\","
                "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\","
                "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\","
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"exchange_edge_count\":%llu,"
                "\"static_periodic_reduced_magnetic_solve\":%s,"
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"coupled_complex_dof_count\":%llu,"
                "\"completed_frequency_point_count\":%llu,"
                "\"written_frequency_point_artifacts\":%llu,"
                "\"max_abs_response\":%.17g,"
                "\"relative_residual_l2_norm\":%.17g}",
                requested_execution_lane,
                requested_execution_lane,
                cudss_fields.c_str(),
                operator_source,
                uses_gpu_poisson,
                demag_operator_mode,
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(problem.exchange_edge_count),
                static_periodic_reduced_magnetic_solve ? "true" : "false",
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(delta_phi_dof_count),
                static_cast<unsigned long long>(coupled_dof_count),
                static_cast<unsigned long long>(completed),
                static_cast<unsigned long long>(written_artifacts),
                max_abs_response,
                max_rel_residual);
            const int result_written = std::snprintf(
                result_json,
                sizeof(result_json),
                "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
                "\"status\":\"ok\","
                "\"completed_frequency_count\":%llu,"
                "\"written_frequency_point_artifacts\":%llu,"
                "\"requested_execution_lane\":\"%s\","
                "\"resolved_execution_lane\":\"%s\","
                "\"resolved_solver_method\":\"gpu_sparse_direct_cudss\","
                "\"periodic_airbox_coupled_block_solver\":true,"
                "\"max_frequency_hz\":%.17g,"
                "\"max_abs_response\":%.17g,"
                "\"artifact_manifest_path\":\"%s\"}",
                static_cast<unsigned long long>(completed),
                static_cast<unsigned long long>(written_artifacts),
                requested_execution_lane,
                requested_execution_lane,
                max_frequency_hz,
                max_abs_response,
                escape_json_string(manifest_path).c_str());
            if (!diag_ok || result_written < 0 ||
                static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
                result.status = FrequencyDomainStatus::artifact_error;
                assign_result_strings(
                    result,
                    !diag_ok ? direct_diag_error : "periodic-airbox cuDSS result JSON overflow",
                    status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                    status_result_json(FrequencyDomainStatus::artifact_error),
                    "");
                return result.status;
            }
            result.status = FrequencyDomainStatus::ok;
            result.completed_frequency_count = completed;
            result.written_frequency_point_artifacts = written_artifacts;
            assign_result_strings(
                result, "", diagnostics_json.c_str(), result_json, manifest_path);
            return result.status;
        }
        if (cudss_status == FrequencyDomainStatus::ok &&
            cudss_outcome.fallback_to_krylov &&
            request.gpu_direct_policy == DrivenFrequencyResponseGpuDirectPolicy::Auto) {
            cudss_fallback_reason = cudss_outcome.fallback_reason;
            if (problem.apply_demag_tangent_with_potential == nullptr) {
                return solve_periodic_airbox_validation_error(
                    request,
                    result,
                    cudss_fallback_reason.empty()
                        ? "periodic_airbox_missing_demag_tangent_potential_provider"
                        : cudss_fallback_reason.c_str(),
                    "periodic-airbox cuDSS fell back under auto policy, but no demag tangent-with-potential callback is available",
                    "not_evaluated",
                    0.0);
            }
        } else if (cudss_status == FrequencyDomainStatus::unavailable) {
            return solve_mfem_production_gpu_unavailable(
                request,
                result,
                cudss_outcome.fallback_reason.empty()
                    ? "gpu_sparse_direct_cudss_unavailable"
                    : cudss_outcome.fallback_reason.c_str(),
                cudss_outcome.error_message.empty()
                    ? "GPU cuDSS driven-response direct solver is unavailable"
                    : cudss_outcome.error_message.c_str());
        } else {
            char diagnostics_json[4096]{};
            char result_json[1024]{};
            const std::string escaped_err = escape_json_string(cudss_outcome.error_message.c_str());
            std::snprintf(
                diagnostics_json,
                sizeof(diagnostics_json),
                "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
                "\"solver_engine\":\"native_fem_mfem_driven_response\","
                "\"status\":\"%s\","
                "\"complete\":false,"
                "\"requested_execution_lane\":\"%s\","
                "\"resolved_execution_lane\":\"%s\","
                "\"requested_solver_method\":\"%s\","
                "\"resolved_solver_method\":\"gpu_sparse_direct_cudss\","
                "\"periodic_airbox_coupled_block_solver\":true,"
                "\"error_message\":\"%s\","
                "\"completed_frequency_point_count\":%llu}",
                status_to_string(cudss_status),
                requested_execution_lane,
                requested_execution_lane,
                gpu_direct_policy_requested_solver_method_name(request.gpu_direct_policy),
                escaped_err.c_str(),
                static_cast<unsigned long long>(cudss_outcome.completed_frequency_count));
            std::snprintf(
                result_json,
                sizeof(result_json),
                "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
                "\"status\":\"%s\","
                "\"completed_frequency_count\":%llu,"
                "\"written_frequency_point_artifacts\":0,"
                "\"requested_execution_lane\":\"%s\","
                "\"resolved_execution_lane\":\"%s\","
                "\"resolved_solver_method\":\"gpu_sparse_direct_cudss\","
                "\"periodic_airbox_coupled_block_solver\":true,"
                "\"artifact_manifest_path\":\"\"}",
                status_to_string(cudss_status),
                static_cast<unsigned long long>(cudss_outcome.completed_frequency_count),
                requested_execution_lane,
                requested_execution_lane);
            result.status = cudss_status;
            result.completed_frequency_count = cudss_outcome.completed_frequency_count;
            result.written_frequency_point_artifacts = 0u;
            assign_result_strings(
                result,
                cudss_outcome.error_message.c_str(),
                diagnostics_json,
                result_json,
                "");
            return result.status;
        }
    }

    MfemDrivenResponseValidationResult demag_tangent_probe_result{};
    char demag_tangent_probe_error[128]{};
    const FrequencyDomainStatus demag_tangent_probe_status =
        probe_mfem_demag_tangent_linearity(
            problem,
            demag_tangent_probe_result,
            delta_phi_dof_count,
            demag_tangent_probe_error);
    if (demag_tangent_probe_status != FrequencyDomainStatus::ok) {
        result.status = demag_tangent_probe_status;
        assign_result_strings(
            result,
            demag_tangent_probe_error,
            status_diagnostics_json(demag_tangent_probe_status),
            status_result_json(demag_tangent_probe_status),
            "");
        return result.status;
    }

    MfemGpuOperatorParityProbe gpu_operator_parity_probe{};
    char gpu_operator_parity_error[128]{};
    const FrequencyDomainStatus gpu_operator_parity_status =
        probe_static_periodic_reduced_gpu_operator_parity(
            &context,
            magnetic_krylov_dof_count,
            angular_frequency_sign(request.phase_convention) *
                2.0 * std::acos(-1.0) *
                request.solve_request.frequencies_hz[0],
            gpu_operator_parity_probe,
            gpu_operator_parity_error);
    if (gpu_operator_parity_status != FrequencyDomainStatus::ok) {
        result.status = gpu_operator_parity_status;
        assign_result_strings(
            result,
            gpu_operator_parity_error,
            status_diagnostics_json(gpu_operator_parity_status),
            status_result_json(gpu_operator_parity_status),
            "");
        return result.status;
    }
    std::string gpu_operator_parity_json;
    char gpu_operator_parity_json_error[128]{};
    if (gpu_operator_parity_probe.available) {
        if (!append_format(
                gpu_operator_parity_json,
                gpu_operator_parity_json_error,
                "\"gpu_operator_parity_probe_available\":true,"
                "\"gpu_operator_parity_probe_unavailable_reason\":\"\","
                "\"gpu_operator_parity_stiffness_cpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_stiffness_gpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_stiffness_difference_l2_norm\":%.17g,"
                "\"gpu_operator_parity_stiffness_relative_l2_error\":%.17g,"
                "\"gpu_operator_parity_stiffness_without_demag_cpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_stiffness_without_demag_gpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_stiffness_without_demag_difference_l2_norm\":%.17g,"
                "\"gpu_operator_parity_stiffness_without_demag_relative_l2_error\":%.17g,"
                "\"gpu_operator_parity_demag_stiffness_component_cpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_demag_stiffness_component_gpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_demag_stiffness_component_difference_l2_norm\":%.17g,"
                "\"gpu_operator_parity_demag_stiffness_component_relative_l2_error\":%.17g,"
                "\"gpu_operator_parity_demag_tangent_cpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_demag_tangent_gpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_demag_tangent_difference_l2_norm\":%.17g,"
                "\"gpu_operator_parity_demag_tangent_relative_l2_error\":%.17g,"
                "\"gpu_operator_parity_mass_cpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_mass_gpu_l2_norm\":%.17g,"
                "\"gpu_operator_parity_mass_difference_l2_norm\":%.17g,"
                "\"gpu_operator_parity_mass_relative_l2_error\":%.17g,"
                "\"gpu_operator_repeatability_stiffness_relative_l2_error\":%.17g,"
                "\"gpu_operator_repeatability_mass_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_operator_cpu_l2_norm\":%.17g,"
                "\"gpu_reduced_complex_operator_gpu_l2_norm\":%.17g,"
                "\"gpu_reduced_complex_operator_difference_l2_norm\":%.17g,"
                "\"gpu_reduced_complex_operator_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_operator_additivity_relative_error\":%.17g,"
                "\"gpu_reduced_complex_operator_immediate_repeat_relative_error\":%.17g,"
                "\"gpu_reduced_complex_operator_repeat_after_b_relative_error\":%.17g,"
                "\"gpu_reduced_complex_operator_repeat_after_sum_relative_error\":%.17g,"
                "\"gpu_reduced_complex_operator_repeat_after_scaled_relative_error\":%.17g,"
                "\"gpu_reduced_complex_operator_homogeneity_relative_error\":%.17g,"
                "\"gpu_reduced_complex_operator_repeat_relative_error\":%.17g,"
                "\"gpu_reduced_complex_real_stiffness_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_real_demag_tangent_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_real_demag_tangent_homogeneity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_real_demag_phi_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_real_demag_phi_homogeneity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_imag_stiffness_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_real_mass_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_complex_imag_mass_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_stiffness_interleaved_repeat_relative_l2_error\":%.17g,"
                "\"gpu_reduced_stiffness_interleaved_repeat_cpu_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_mass_interleaved_repeat_relative_l2_error\":%.17g,"
                "\"gpu_reduced_stiffness_homogeneity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_mass_homogeneity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_gmres_formula_operator_parity_relative_l2_error\":%.17g,"
                "\"gpu_reduced_split_vs_gmres_formula_relative_l2_error\":%.17g,"
                "\"gpu_reduced_zero_operator_relative_l2_error\":%.17g,",
                gpu_operator_parity_probe.stiffness_cpu_l2_norm,
                gpu_operator_parity_probe.stiffness_gpu_l2_norm,
                gpu_operator_parity_probe.stiffness_difference_l2_norm,
                gpu_operator_parity_probe.stiffness_relative_l2_error,
                gpu_operator_parity_probe.stiffness_without_demag_cpu_l2_norm,
                gpu_operator_parity_probe.stiffness_without_demag_gpu_l2_norm,
                gpu_operator_parity_probe.stiffness_without_demag_difference_l2_norm,
                gpu_operator_parity_probe.stiffness_without_demag_relative_l2_error,
                gpu_operator_parity_probe.demag_stiffness_component_cpu_l2_norm,
                gpu_operator_parity_probe.demag_stiffness_component_gpu_l2_norm,
                gpu_operator_parity_probe.demag_stiffness_component_difference_l2_norm,
                gpu_operator_parity_probe.demag_stiffness_component_relative_l2_error,
                gpu_operator_parity_probe.demag_tangent_cpu_l2_norm,
                gpu_operator_parity_probe.demag_tangent_gpu_l2_norm,
                gpu_operator_parity_probe.demag_tangent_difference_l2_norm,
                gpu_operator_parity_probe.demag_tangent_relative_l2_error,
                gpu_operator_parity_probe.mass_cpu_l2_norm,
                gpu_operator_parity_probe.mass_gpu_l2_norm,
                gpu_operator_parity_probe.mass_difference_l2_norm,
                gpu_operator_parity_probe.mass_relative_l2_error,
                gpu_operator_parity_probe.stiffness_repeat_relative_l2_error,
                gpu_operator_parity_probe.mass_repeat_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_operator_cpu_l2_norm,
                gpu_operator_parity_probe.reduced_complex_operator_gpu_l2_norm,
                gpu_operator_parity_probe.reduced_complex_operator_difference_l2_norm,
                gpu_operator_parity_probe.reduced_complex_operator_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_operator_additivity_relative_error,
                gpu_operator_parity_probe.reduced_complex_operator_immediate_repeat_relative_error,
                gpu_operator_parity_probe.reduced_complex_operator_repeat_after_b_relative_error,
                gpu_operator_parity_probe.reduced_complex_operator_repeat_after_sum_relative_error,
                gpu_operator_parity_probe.reduced_complex_operator_repeat_after_scaled_relative_error,
                gpu_operator_parity_probe.reduced_complex_operator_homogeneity_relative_error,
                gpu_operator_parity_probe.reduced_complex_operator_repeat_relative_error,
                gpu_operator_parity_probe.reduced_complex_real_stiffness_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_real_demag_tangent_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_real_demag_tangent_homogeneity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_real_demag_phi_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_real_demag_phi_homogeneity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_imag_stiffness_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_real_mass_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_complex_imag_mass_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_gpu_stiffness_interleaved_repeat_relative_l2_error,
                gpu_operator_parity_probe.reduced_gpu_stiffness_interleaved_repeat_cpu_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_gpu_mass_interleaved_repeat_relative_l2_error,
                gpu_operator_parity_probe.reduced_gpu_stiffness_homogeneity_relative_l2_error,
                gpu_operator_parity_probe.reduced_gpu_mass_homogeneity_relative_l2_error,
                gpu_operator_parity_probe.reduced_gmres_formula_operator_parity_relative_l2_error,
                gpu_operator_parity_probe.reduced_split_vs_gmres_formula_relative_l2_error,
                gpu_operator_parity_probe.reduced_zero_operator_relative_l2_error)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                gpu_operator_parity_json_error,
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }
    } else if (!append_format(
                   gpu_operator_parity_json,
                   gpu_operator_parity_json_error,
                   "\"gpu_operator_parity_probe_available\":false,"
                   "\"gpu_operator_parity_probe_unavailable_reason\":\"%s\","
                   "\"gpu_operator_parity_stiffness_cpu_l2_norm\":null,"
                   "\"gpu_operator_parity_stiffness_gpu_l2_norm\":null,"
                   "\"gpu_operator_parity_stiffness_difference_l2_norm\":null,"
                   "\"gpu_operator_parity_stiffness_relative_l2_error\":null,"
                   "\"gpu_operator_parity_stiffness_without_demag_cpu_l2_norm\":null,"
                   "\"gpu_operator_parity_stiffness_without_demag_gpu_l2_norm\":null,"
                   "\"gpu_operator_parity_stiffness_without_demag_difference_l2_norm\":null,"
                   "\"gpu_operator_parity_stiffness_without_demag_relative_l2_error\":null,"
                   "\"gpu_operator_parity_demag_stiffness_component_cpu_l2_norm\":null,"
                   "\"gpu_operator_parity_demag_stiffness_component_gpu_l2_norm\":null,"
                   "\"gpu_operator_parity_demag_stiffness_component_difference_l2_norm\":null,"
                   "\"gpu_operator_parity_demag_stiffness_component_relative_l2_error\":null,"
                   "\"gpu_operator_parity_demag_tangent_cpu_l2_norm\":null,"
                   "\"gpu_operator_parity_demag_tangent_gpu_l2_norm\":null,"
                   "\"gpu_operator_parity_demag_tangent_difference_l2_norm\":null,"
                   "\"gpu_operator_parity_demag_tangent_relative_l2_error\":null,"
                   "\"gpu_operator_parity_mass_cpu_l2_norm\":null,"
                   "\"gpu_operator_parity_mass_gpu_l2_norm\":null,"
                   "\"gpu_operator_parity_mass_difference_l2_norm\":null,"
                   "\"gpu_operator_parity_mass_relative_l2_error\":null,"
                   "\"gpu_operator_repeatability_stiffness_relative_l2_error\":null,"
                   "\"gpu_operator_repeatability_mass_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_operator_cpu_l2_norm\":null,"
                   "\"gpu_reduced_complex_operator_gpu_l2_norm\":null,"
                   "\"gpu_reduced_complex_operator_difference_l2_norm\":null,"
                   "\"gpu_reduced_complex_operator_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_operator_additivity_relative_error\":null,"
                   "\"gpu_reduced_complex_operator_immediate_repeat_relative_error\":null,"
                   "\"gpu_reduced_complex_operator_repeat_after_b_relative_error\":null,"
                   "\"gpu_reduced_complex_operator_repeat_after_sum_relative_error\":null,"
                   "\"gpu_reduced_complex_operator_repeat_after_scaled_relative_error\":null,"
                   "\"gpu_reduced_complex_operator_homogeneity_relative_error\":null,"
                   "\"gpu_reduced_complex_operator_repeat_relative_error\":null,"
                   "\"gpu_reduced_complex_real_stiffness_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_real_demag_tangent_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_real_demag_tangent_homogeneity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_real_demag_phi_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_real_demag_phi_homogeneity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_imag_stiffness_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_real_mass_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_complex_imag_mass_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_stiffness_interleaved_repeat_relative_l2_error\":null,"
                   "\"gpu_reduced_stiffness_interleaved_repeat_cpu_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_mass_interleaved_repeat_relative_l2_error\":null,"
                   "\"gpu_reduced_stiffness_homogeneity_relative_l2_error\":null,"
                   "\"gpu_reduced_mass_homogeneity_relative_l2_error\":null,"
                   "\"gpu_reduced_gmres_formula_operator_parity_relative_l2_error\":null,"
                   "\"gpu_reduced_split_vs_gmres_formula_relative_l2_error\":null,"
                   "\"gpu_reduced_zero_operator_relative_l2_error\":null,",
                   gpu_operator_parity_probe.unavailable_reason)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            gpu_operator_parity_json_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    const bool use_schur_right_preconditioner =
        requested_preconditioner_variant !=
        MfemTangentPreconditionerVariantRequest::none;
    const bool has_magnetic_right_preconditioner =
        use_schur_right_preconditioner &&
        (context.adapter.graph_preconditioner_enabled ||
         context.adapter.demag_coarse_preconditioner_enabled ||
         context.adapter.block_jacobi_preconditioner_enabled);
    ProductionCpuDrivenResponseResult production_result{};
    ProductionCpuDrivenResponseProblem production_problem{
            magnetic_krylov_dof_count,
            request.solve_request.frequencies_hz,
            request.solve_request.frequency_count,
            krylov_drive_real.data(),
            static_periodic_reduced_magnetic_solve
                ? apply_static_periodic_reduced_mfem_stiffness
                : context.use_gpu_operator
                ? apply_mfem_production_gpu_stiffness
                : apply_mfem_production_cpu_stiffness,
            static_periodic_reduced_magnetic_solve
                ? apply_static_periodic_reduced_mfem_mass
                : context.use_gpu_operator
                ? apply_mfem_production_gpu_mass
                : apply_mfem_production_cpu_mass,
            nullptr,
            nullptr,
            static_periodic_reduced_magnetic_solve
                ? static_cast<void *>(&context)
                : context.use_gpu_operator
                ? static_cast<void *>(&context.gpu_adapter)
                : static_cast<void *>(&context.adapter),
            solver_relative_tolerance,
            solver_max_iterations,
            solver_restart_iterations,
            response_real.data(),
            response_imag.data(),
            magnetic_krylov_dof_count * request.solve_request.frequency_count,
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            request.solve_request.frequency_count,
            request.cancel_requested,
            request.cancel_user_data,
            request.progress_callback,
            request.progress_user_data,
            krylov_drive_imag.empty() ? nullptr : krylov_drive_imag.data(),
            angular_frequency_sign(request.phase_convention),
            nullptr,
            nullptr,
            solver_progress_interval,
            has_magnetic_right_preconditioner
                ? static_periodic_reduced_magnetic_solve
                    ? apply_static_periodic_reduced_mfem_schur_residual_right_preconditioner
                    : context.adapter.graph_preconditioner_enabled
                    ? apply_mfem_tangent_graph_demag_coarse_right_preconditioner
                    : context.adapter.demag_coarse_preconditioner_enabled
                        ? apply_mfem_tangent_demag_coarse_right_preconditioner
                        : apply_mfem_tangent_block_jacobi_right_preconditioner
                : nullptr,
            has_magnetic_right_preconditioner
                ? static_periodic_reduced_magnetic_solve
                    ? static_cast<void *>(&context)
                    : static_cast<void *>(&context.adapter)
                : nullptr,
            has_magnetic_right_preconditioner
                ? static_periodic_reduced_magnetic_solve
                    ? "static_periodic_reduced_mfem_schur_residual_right"
                    : context.adapter.graph_preconditioner_enabled
                    ? "mfem_tangent_graph_demag_coarse_right"
                    : context.adapter.demag_coarse_preconditioner_enabled
                        ? "mfem_tangent_demag_coarse_right"
                        : "mfem_tangent_block_jacobi_right"
                : nullptr,
            magnetic_krylov_dof_count,
            0,
            "magnetic_schur_phi_consistency_provider",
    };
    production_problem.absolute_tolerance = solver_absolute_tolerance;
    production_problem.auto_disable_harmful_right_preconditioner =
        requested_preconditioner_variant ==
        MfemTangentPreconditionerVariantRequest::auto_select;
    production_problem.right_preconditioner_probe_disable_relative_threshold =
        production_frequency_response_preconditioner_auto_disable_threshold();
    production_problem.right_preconditioner_auto_pilot_iterations =
        production_frequency_response_preconditioner_auto_pilot_iterations(
            production_problem.max_iterations);
    if (production_problem.auto_disable_harmful_right_preconditioner &&
        has_magnetic_right_preconditioner &&
        context.adapter.block_jacobi_preconditioner_enabled &&
        (context.adapter.graph_preconditioner_enabled ||
         context.adapter.demag_coarse_preconditioner_enabled)) {
        production_problem.fallback_apply_right_preconditioner =
            static_periodic_reduced_magnetic_solve
                ? apply_static_periodic_reduced_mfem_block_jacobi_right_preconditioner
                : apply_mfem_tangent_block_jacobi_right_preconditioner;
        production_problem.fallback_right_preconditioner_user_data =
            static_periodic_reduced_magnetic_solve
                ? static_cast<void *>(&context)
                : static_cast<void *>(&context.adapter);
        production_problem.fallback_krylov_preconditioner_name =
            static_periodic_reduced_magnetic_solve
                ? "static_periodic_reduced_mfem_tangent_block_jacobi_right"
                : "mfem_tangent_block_jacobi_right";
    }
    const LinearizedDynamicPencil schur_pencil =
        LinearizedDynamicPencil::from_real_callbacks(
            dynamic_pencil_metadata_from_legacy_gamma0(
                request.solve_request.operator_request.gamma0,
                request.phase_convention),
            magnetic_krylov_dof_count,
            LinearizedDynamicPencilRealCallbacks{
                static_periodic_reduced_magnetic_solve
                    ? static_cast<void *>(&context)
                    : context.use_gpu_operator
                    ? static_cast<void *>(&context.gpu_adapter)
                    : static_cast<void *>(&context.adapter),
                static_periodic_reduced_magnetic_solve
                    ? apply_static_periodic_reduced_mfem_stiffness
                    : context.use_gpu_operator
                    ? apply_mfem_production_gpu_stiffness
                    : apply_mfem_production_cpu_stiffness,
                static_periodic_reduced_magnetic_solve
                    ? apply_static_periodic_reduced_mfem_mass
                    : context.use_gpu_operator
                    ? apply_mfem_production_gpu_mass
                    : apply_mfem_production_cpu_mass,
                nullptr,
                nullptr,
                nullptr,
            },
            "mfem_phi_consistency_schur",
            "mfem_phi_consistency_schur.v1");
    production_problem.linearized_dynamic_pencil = &schur_pencil;
    FrequencyDomainStatus solve_status = solve_production_cpu_driven_response(
        production_problem,
        &production_result);
    if (solve_status == FrequencyDomainStatus::solve_error &&
        production_problem.auto_disable_harmful_right_preconditioner &&
        production_result.right_preconditioner_applied) {
        std::vector<double> primary_response_real = response_real;
        std::vector<double> primary_response_imag = response_imag;
        std::vector<double> primary_residual_l2_norm = residual_l2_norm;
        std::vector<double> primary_relative_residual_l2_norm =
            relative_residual_l2_norm;
        const ProductionCpuDrivenResponseResult primary_result =
            production_result;

        ProductionCpuDrivenResponseProblem retry_problem = production_problem;
        retry_problem.apply_right_preconditioner = nullptr;
        retry_problem.right_preconditioner_user_data = nullptr;
        retry_problem.krylov_preconditioner_name = nullptr;
        retry_problem.fallback_apply_right_preconditioner = nullptr;
        retry_problem.fallback_right_preconditioner_user_data = nullptr;
        retry_problem.fallback_krylov_preconditioner_name = nullptr;
        retry_problem.auto_disable_harmful_right_preconditioner = false;
        retry_problem.max_iterations =
            production_frequency_response_unpreconditioned_retry_max_iterations(
                production_problem.max_iterations);
        retry_problem.restart_iterations = std::min(
            production_problem.restart_iterations,
            retry_problem.max_iterations);

        ProductionCpuDrivenResponseResult retry_result{};
        const FrequencyDomainStatus retry_status =
            solve_production_cpu_driven_response(
                retry_problem,
                &retry_result);
        const bool retry_improved_failed_solve =
            retry_status == FrequencyDomainStatus::solve_error &&
            std::isfinite(retry_result.relative_residual_l2_norm) &&
            retry_result.relative_residual_l2_norm > 0.0 &&
            (!std::isfinite(primary_result.relative_residual_l2_norm) ||
             primary_result.relative_residual_l2_norm <= 0.0 ||
             retry_result.relative_residual_l2_norm <
                 primary_result.relative_residual_l2_norm);
        if (retry_status == FrequencyDomainStatus::ok ||
            retry_improved_failed_solve) {
            solve_status = retry_status;
            production_result = retry_result;
            production_result.right_preconditioner_probe_available =
                primary_result.right_preconditioner_probe_available;
            production_result.right_preconditioner_probe_residual_l2_norm =
                primary_result.right_preconditioner_probe_residual_l2_norm;
            production_result.right_preconditioner_probe_relative_residual_l2_norm =
                primary_result.right_preconditioner_probe_relative_residual_l2_norm;
            production_result.right_preconditioner_fallback_probe_available =
                primary_result.right_preconditioner_fallback_probe_available;
            production_result.right_preconditioner_fallback_probe_residual_l2_norm =
                primary_result.right_preconditioner_fallback_probe_residual_l2_norm;
            production_result.right_preconditioner_fallback_probe_relative_residual_l2_norm =
                primary_result.right_preconditioner_fallback_probe_relative_residual_l2_norm;
            production_result.right_preconditioner_probe_disable_relative_threshold =
                primary_result.right_preconditioner_probe_disable_relative_threshold;
            production_result.right_preconditioner_pilot_available =
                primary_result.right_preconditioner_pilot_available;
            production_result.right_preconditioner_pilot_iterations =
                primary_result.right_preconditioner_pilot_iterations;
            production_result.right_preconditioner_primary_pilot_residual_l2_norm =
                primary_result.right_preconditioner_primary_pilot_residual_l2_norm;
            production_result.right_preconditioner_primary_pilot_relative_residual_l2_norm =
                primary_result.right_preconditioner_primary_pilot_relative_residual_l2_norm;
            production_result.right_preconditioner_fallback_pilot_residual_l2_norm =
                primary_result.right_preconditioner_fallback_pilot_residual_l2_norm;
            production_result.right_preconditioner_fallback_pilot_relative_residual_l2_norm =
                primary_result.right_preconditioner_fallback_pilot_relative_residual_l2_norm;
            production_result.right_preconditioner_unpreconditioned_pilot_residual_l2_norm =
                primary_result.right_preconditioner_unpreconditioned_pilot_residual_l2_norm;
            production_result.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm =
                primary_result.right_preconditioner_unpreconditioned_pilot_relative_residual_l2_norm;
            production_result.right_preconditioner_residual_consistency_degraded =
                primary_result.right_preconditioner_residual_consistency_degraded;
            production_result.right_preconditioner_residual_consistency_ratio =
                primary_result.right_preconditioner_residual_consistency_ratio;
            production_result.right_preconditioner_auto_disabled = true;
            std::snprintf(
                production_result.right_preconditioner_auto_disable_reason,
                sizeof(production_result.right_preconditioner_auto_disable_reason),
                retry_status == FrequencyDomainStatus::ok
                    ? "solve_error_retry_without_right_preconditioner"
                    : "solve_error_retry_without_right_preconditioner_improved_residual");
        } else {
            response_real = std::move(primary_response_real);
            response_imag = std::move(primary_response_imag);
            residual_l2_norm = std::move(primary_residual_l2_norm);
            relative_residual_l2_norm =
                std::move(primary_relative_residual_l2_norm);
            production_result = primary_result;
        }
    }
    const char *resolved_preconditioner_variant =
        effective_preconditioner_variant(preconditioner_variant, production_result);
    if (solve_status != FrequencyDomainStatus::ok) {
        char artifact_response_error[128]{};
        const std::uint64_t diagnostic_frequency_count =
            production_result.completed_frequency_count > 0
                ? production_result.completed_frequency_count
                : production_result.total_iteration_count > 0
                    ? std::uint64_t{1}
                    : std::uint64_t{0};
        if (diagnostic_frequency_count > 0) {
            const FrequencyDomainStatus artifact_response_status =
                materialize_artifact_response(
                    diagnostic_frequency_count,
                    artifact_response_error);
            if (artifact_response_status != FrequencyDomainStatus::ok) {
                result.status = artifact_response_status;
                assign_result_strings(
                    result,
                    artifact_response_error,
                    status_diagnostics_json(artifact_response_status),
                    status_result_json(artifact_response_status),
                    "");
                return result.status;
            }
        }
        DenseDrivenResponseValidationResult validation_result{};
        validation_result.completed_frequency_count =
            production_result.completed_frequency_count;
        validation_result.response_dof_count = coupled_dof_count;
        validation_result.response_frequency_count =
            production_result.completed_frequency_count;
        validation_result.max_frequency_hz = production_result.max_frequency_hz;
        validation_result.max_abs_response = production_result.max_abs_response;
        validation_result.residual_l2_norm = production_result.residual_l2_norm;
        validation_result.relative_residual_l2_norm =
            production_result.relative_residual_l2_norm;
        copy_production_cpu_diagnostics(production_result, validation_result);
        copy_demag_tangent_linearity_diagnostics(
            demag_tangent_probe_result,
            validation_result);

        PeriodicAirboxPhiGaugeDiagnostics phi_gauge_diagnostics{};
        phi_gauge_diagnostics.phi_nullspace_detected = true;
        phi_gauge_diagnostics.phi_gauge_constraint_applied = true;
        phi_gauge_diagnostics.phi_gauge_policy = "mean_zero";
        const char *postsolve_validation_error = nullptr;
        std::string postsolve_validation_message;
        if (diagnostic_frequency_count > 0) {
            const FrequencyDomainStatus phi_diagnostics_status =
                populate_periodic_airbox_phi_gauge_response_diagnostics(
                    request,
                    artifact_response_real.data(),
                    artifact_response_imag.data(),
                    diagnostic_frequency_count,
                    coupled_dof_count,
                    delta_m_tangent_dof_count,
                    delta_phi_dof_count,
                    phi_gauge_diagnostics,
                    artifact_response_error);
            if (phi_diagnostics_status != FrequencyDomainStatus::ok) {
                postsolve_validation_error =
                    "periodic_airbox_delta_phi_response_validation_error";
                postsolve_validation_message = artifact_response_error;
            } else {
                const FrequencyDomainStatus h_demag_diagnostics_status =
                    populate_h_demag_seam_diagnostics(
                        diagnostic_frequency_count,
                        phi_gauge_diagnostics,
                        artifact_response_error);
                if (h_demag_diagnostics_status != FrequencyDomainStatus::ok) {
                    postsolve_validation_error =
                        "periodic_airbox_h_demag_seam_validation_error";
                    postsolve_validation_message = artifact_response_error;
                }
            }
        }
        char failure_diagnostics_error[128]{};
        const std::string gmres_history_json =
            gmres_relative_residual_history_json(
                production_result,
                failure_diagnostics_error);
        const std::string preconditioner_probe_json =
            right_preconditioner_probe_json(
                production_result,
                failure_diagnostics_error);
        const std::string preconditioner_fallback_json =
            right_preconditioner_fallback_json(
                production_result,
                failure_diagnostics_error);
        const std::string schur_quality_json =
            schur_preconditioner_quality_json(
                context,
                failure_diagnostics_error);
        const std::string demag_tangent_linearity_json =
            demag_tangent_linearity_diagnostics_json(
                validation_result,
                failure_diagnostics_error);
        const std::string gmres_stop_json =
            gmres_stop_reason_json(
                validation_result,
                false,
                failure_diagnostics_error);
        std::string postsolve_validation_extra_json;
        if (postsolve_validation_error != nullptr &&
            !append_format(
                postsolve_validation_extra_json,
                failure_diagnostics_error,
                "\"validation_error\":\"%s\","
                "\"validation_error_message\":\"%s\",",
                postsolve_validation_error,
                escape_json_string(postsolve_validation_message.c_str()).c_str())) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                failure_diagnostics_error,
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }
        std::string extra_diagnostics_json;
        if (!append_format(
                extra_diagnostics_json,
                failure_diagnostics_error,
                "%s"
                "\"matrix_free_solver\":true,"
                "\"krylov_solver\":\"gmres\","
                "\"krylov_preconditioner_kind\":\"%s\","
                "\"krylov_preconditioner_requested_variant\":\"%s\","
                "\"krylov_preconditioner_initial_variant\":\"%s\","
                "\"krylov_preconditioner_variant\":\"%s\","
                "\"exchange_edge_count\":%llu,"
                "\"graph_preconditioner_sweeps\":%llu,"
                "\"graph_preconditioner_relaxation\":%.17g,"
                "\"krylov_preconditioner_applied\":%s,"
                "\"krylov_preconditioner_setup_status\":\"%s\","
                "%s"
                "%s"
                "%s"
                "%s"
                "%s"
                "%s"
                "\"gmres_relative_residual_history\":%s,"
                "\"total_iteration_count\":%llu,"
                "\"max_iterations_for_frequency\":%llu,"
                "\"restart_iterations_for_frequency\":%llu,"
                "\"progress_interval_iterations\":%llu,"
                "\"operator_apply_count\":%llu,"
                "\"stiffness_apply_count\":%llu,"
                "\"mass_apply_count\":%llu,"
                "\"complex_stiffness_apply_count\":%llu,"
                "\"complex_mass_apply_count\":%llu,"
                "\"right_preconditioner_apply_count\":%llu,"
                "\"gmres_orthogonalization_count\":%llu,"
                "\"gmres_restart_count\":%llu,"
                "\"progress_callback_count\":%llu,"
                "\"solver_relative_tolerance\":%.17g,"
                "\"solver_absolute_tolerance\":%.17g,"
                "\"rhs_l2_norm\":%.17g,"
                "\"initial_residual_l2_norm\":%.17g,"
                "\"initial_relative_residual_l2_norm\":%.17g,"
                "\"minimum_tracked_relative_residual_l2_norm\":%.17g,"
                "\"minimum_tracked_relative_residual_iteration\":%llu,"
                "\"last_tracked_relative_residual_l2_norm\":%.17g,"
                "\"last_recomputed_relative_residual_l2_norm\":%.17g,"
                "\"residual_growth_factor\":%.17g,"
                "\"static_periodic_reduced_magnetic_solve\":%s,"
                "\"magnetic_krylov_dof_count\":%llu,",
                postsolve_validation_extra_json.c_str(),
                production_result.krylov_preconditioner,
                requested_preconditioner_variant_name,
                preconditioner_variant,
                resolved_preconditioner_variant,
                static_cast<unsigned long long>(
                    request.mfem_validation_problem.exchange_edge_count),
                static_cast<unsigned long long>(
                    context.adapter.graph_preconditioner_enabled
                        ? context.adapter.graph_preconditioner_sweeps
                        : 0),
                context.adapter.graph_preconditioner_enabled
                    ? context.adapter.graph_preconditioner_relaxation
                    : 0.0,
                production_result.right_preconditioner_applied ? "true" : "false",
                production_result.right_preconditioner_applied ? "ok" : "not_configured",
                preconditioner_probe_json.c_str(),
                preconditioner_fallback_json.c_str(),
                schur_quality_json.c_str(),
                demag_tangent_linearity_json.c_str(),
                gmres_stop_json.c_str(),
                gpu_operator_parity_json.c_str(),
                gmres_history_json.c_str(),
                static_cast<unsigned long long>(production_result.total_iteration_count),
                static_cast<unsigned long long>(
                    production_result.max_iterations_for_frequency),
                static_cast<unsigned long long>(
                    production_result.restart_iterations_for_frequency),
                static_cast<unsigned long long>(
                    production_result.progress_interval_iterations),
                static_cast<unsigned long long>(production_result.operator_apply_count),
                static_cast<unsigned long long>(production_result.stiffness_apply_count),
                static_cast<unsigned long long>(production_result.mass_apply_count),
                static_cast<unsigned long long>(
                    production_result.complex_stiffness_apply_count),
                static_cast<unsigned long long>(
                    production_result.complex_mass_apply_count),
                static_cast<unsigned long long>(
                    production_result.right_preconditioner_apply_count),
                static_cast<unsigned long long>(
                    production_result.gmres_orthogonalization_count),
                static_cast<unsigned long long>(production_result.gmres_restart_count),
                static_cast<unsigned long long>(production_result.progress_callback_count),
                production_result.solver_relative_tolerance,
                production_result.solver_absolute_tolerance,
                production_result.rhs_l2_norm,
                production_result.initial_residual_l2_norm,
                production_result.initial_relative_residual_l2_norm,
                production_result.minimum_tracked_relative_residual_l2_norm,
                static_cast<unsigned long long>(
                    production_result.minimum_tracked_relative_residual_iteration),
                production_result.last_tracked_relative_residual_l2_norm,
                production_result.last_recomputed_relative_residual_l2_norm,
                production_result.residual_growth_factor,
                static_periodic_reduced_magnetic_solve ? "true" : "false",
                static_cast<unsigned long long>(magnetic_krylov_dof_count))) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                failure_diagnostics_error,
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }

        ResponseArtifactPath manifest_path{};
        char artifact_error[128]{};
        const char *operator_source =
            "matrix_free_mfem_demag_phi_consistency_schur_provider";
        const FrequencyDomainStatus reported_status =
            postsolve_validation_error != nullptr
                ? FrequencyDomainStatus::validation_error
                : solve_status;
        const char *reported_status_string = status_to_string(reported_status);
        const FrequencyDomainStatus artifact_status =
            write_periodic_airbox_coupled_block_artifacts(
                request,
                validation_result,
                phi_gauge_diagnostics,
                "periodic-airbox-mfem-phi-consistency-schur-v1",
                "periodic_airbox_mfem_phi_consistency_schur",
                "periodic_airbox_mfem_phi_consistency_schur",
                "matrix_free_mfem_phi_consistency_schur",
                operator_source,
                reported_status_string,
                false,
                extra_diagnostics_json.c_str(),
                artifact_response_real.empty() ? response_real.data() : artifact_response_real.data(),
                artifact_response_imag.empty() ? response_imag.data() : artifact_response_imag.data(),
                artifact_h_demag_real.empty() ? nullptr : artifact_h_demag_real.data(),
                artifact_h_demag_imag.empty() ? nullptr : artifact_h_demag_imag.data(),
                residual_l2_norm.data(),
                relative_residual_l2_norm.data(),
                manifest_path,
                artifact_error);
        if (artifact_status != FrequencyDomainStatus::ok) {
            result.status = artifact_status;
            assign_result_strings(
                result,
                artifact_error,
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }

        ResponseJsonWithPath<32768> direct_diagnostics_json{};
        ResponseJsonWithPath<512> result_json{};
        const std::string direct_preconditioner_fallback_json =
            right_preconditioner_fallback_json(
                production_result,
                failure_diagnostics_error);
        const std::string direct_schur_quality_json =
            schur_preconditioner_quality_json(
                context,
                failure_diagnostics_error);
        const std::string direct_coupled_block_norms_json =
            coupled_block_norms_diagnostics_json(
                validation_result,
                failure_diagnostics_error);
        const int diagnostics_written = std::snprintf(
            direct_diagnostics_json,
            sizeof(direct_diagnostics_json),
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"status\":\"%s\","
            "\"complete\":false,"
            "%s"
            "\"requested_execution_lane\":\"%s\","
            "\"resolved_execution_lane\":\"%s\","
            "\"periodic_airbox_coupled_block_solver\":true,"
            "\"dynamic_demag_operator_source\":\"%s\","
            "\"uses_gpu_poisson\":%s,"
            "\"demag_operator_mode\":\"%s\","
            "\"hypre_execution_policy\":\"%s\","
            "\"demag_provider_residency\":\"%s\","
            "\"phi_gauge_policy\":\"%s\","
            "\"phi_gauge_constraint_applied\":%s,"
            "\"delta_phi_phase_validation_status\":\"%s\","
            "\"delta_phi_phase_max_residual\":%.17g,"
            "\"delta_phi_seam_validation_status\":\"%s\","
            "\"delta_phi_seam_max_after_offset\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_real\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_imag\":%.17g,"
            "\"delta_phi_flux_validation_status\":\"%s\","
            "\"delta_phi_flux_validation_reason\":\"%s\","
            "\"krylov_preconditioner_requested_variant\":\"%s\","
            "\"krylov_preconditioner_initial_variant\":\"%s\","
            "\"krylov_preconditioner_variant\":\"%s\","
            "\"exchange_edge_count\":%llu,"
            "\"graph_preconditioner_sweeps\":%llu,"
            "\"graph_preconditioner_relaxation\":%.17g,"
            "%s"
            "%s"
            "%s"
            "%s"
            "%s"
            "%s"
            "%s"
            "\"total_iteration_count\":%llu,"
            "\"max_iterations_for_frequency\":%llu,"
            "\"relative_residual_l2_norm\":%.17g,"
            "\"static_periodic_reduced_magnetic_solve\":%s,"
            "\"magnetic_krylov_dof_count\":%llu,"
            "\"artifact_manifest_path\":\"%s\"}",
            reported_status_string,
            postsolve_validation_extra_json.c_str(),
            requested_execution_lane,
            requested_execution_lane,
            operator_source,
            uses_gpu_poisson,
            demag_operator_mode,
            hypre_execution_policy,
            demag_provider_residency,
            phi_gauge_diagnostics.phi_gauge_policy,
            phi_gauge_diagnostics.phi_gauge_constraint_applied ? "true" : "false",
            phi_gauge_diagnostics.delta_phi_phase_validation_status,
            phi_gauge_diagnostics.delta_phi_phase_max_residual,
            phi_gauge_diagnostics.delta_phi_seam_validation_status,
            phi_gauge_diagnostics.delta_phi_seam_max_after_offset,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_real,
            phi_gauge_diagnostics.delta_phi_seam_best_constant_offset_imag,
            phi_gauge_diagnostics.delta_phi_flux_validation_status,
            phi_gauge_diagnostics.delta_phi_flux_validation_reason,
            requested_preconditioner_variant_name,
            preconditioner_variant,
            resolved_preconditioner_variant,
            static_cast<unsigned long long>(
                request.mfem_validation_problem.exchange_edge_count),
            static_cast<unsigned long long>(
                context.adapter.graph_preconditioner_enabled
                    ? context.adapter.graph_preconditioner_sweeps
                    : 0),
            context.adapter.graph_preconditioner_enabled
                ? context.adapter.graph_preconditioner_relaxation
                : 0.0,
            preconditioner_probe_json.c_str(),
            direct_preconditioner_fallback_json.c_str(),
            direct_schur_quality_json.c_str(),
            demag_tangent_linearity_json.c_str(),
            gmres_stop_json.c_str(),
            direct_coupled_block_norms_json.c_str(),
            gpu_operator_parity_json.c_str(),
            static_cast<unsigned long long>(production_result.total_iteration_count),
            static_cast<unsigned long long>(
                production_result.max_iterations_for_frequency),
            production_result.relative_residual_l2_norm,
            static_periodic_reduced_magnetic_solve ? "true" : "false",
            static_cast<unsigned long long>(magnetic_krylov_dof_count),
            escape_json_string(manifest_path).c_str());
        const int result_written = std::snprintf(
            result_json,
            sizeof(result_json),
            "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
            "\"status\":\"%s\","
            "\"completed_frequency_count\":%llu,"
            "\"written_frequency_point_artifacts\":0,"
            "\"requested_execution_lane\":\"%s\","
            "\"resolved_execution_lane\":\"%s\","
            "\"periodic_airbox_coupled_block_solver\":true,"
            "\"artifact_manifest_path\":\"%s\"}",
            reported_status_string,
            static_cast<unsigned long long>(
                production_result.completed_frequency_count),
            requested_execution_lane,
            requested_execution_lane,
            escape_json_string(manifest_path).c_str());
        if (diagnostics_written < 0 ||
            static_cast<std::size_t>(diagnostics_written) >=
                sizeof(direct_diagnostics_json) ||
            result_written < 0 ||
            static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "periodic-airbox Schur solve_error result JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }
        result.status = reported_status;
        result.completed_frequency_count =
            production_result.completed_frequency_count;
        result.written_frequency_point_artifacts = 0;
        assign_result_strings(
            result,
            postsolve_validation_error != nullptr
                ? postsolve_validation_message.c_str()
                : production_result.error_message,
            direct_diagnostics_json,
            result_json,
            manifest_path);
        return result.status;
    }

    char artifact_response_error[128]{};
    const FrequencyDomainStatus artifact_response_status =
        materialize_artifact_response(
            production_result.completed_frequency_count,
            artifact_response_error);
    if (artifact_response_status != FrequencyDomainStatus::ok) {
        result.status = artifact_response_status;
        assign_result_strings(
            result,
            artifact_response_error,
            status_diagnostics_json(artifact_response_status),
            status_result_json(artifact_response_status),
            "");
        return result.status;
    }
    DenseDrivenResponseValidationResult validation_result{};
    validation_result.completed_frequency_count =
        production_result.completed_frequency_count;
    validation_result.response_dof_count = coupled_dof_count;
    validation_result.response_frequency_count =
        production_result.completed_frequency_count;
    validation_result.max_frequency_hz = production_result.max_frequency_hz;
    validation_result.max_abs_response = production_result.max_abs_response;
    for (std::uint64_t index = 0;
         index < coupled_dof_count * production_result.completed_frequency_count;
         ++index) {
        validation_result.max_abs_response = std::max(
            validation_result.max_abs_response,
            std::hypot(
                artifact_response_real[static_cast<std::size_t>(index)],
                artifact_response_imag[static_cast<std::size_t>(index)]));
    }
    validation_result.residual_l2_norm = production_result.residual_l2_norm;
    validation_result.relative_residual_l2_norm =
        production_result.relative_residual_l2_norm;
    copy_production_cpu_diagnostics(production_result, validation_result);
    copy_demag_tangent_linearity_diagnostics(
        demag_tangent_probe_result,
        validation_result);
    double response_delta_m_norm_sq = 0.0;
    double response_delta_phi_norm_sq = 0.0;
    for (std::uint64_t frequency_index = 0;
         frequency_index < production_result.completed_frequency_count;
         ++frequency_index) {
        const std::uint64_t artifact_offset =
            frequency_index * coupled_dof_count;
        for (std::uint64_t dof = 0; dof < delta_m_tangent_dof_count; ++dof) {
            const std::uint64_t index = artifact_offset + dof;
            response_delta_m_norm_sq +=
                artifact_response_real[static_cast<std::size_t>(index)] *
                    artifact_response_real[static_cast<std::size_t>(index)] +
                artifact_response_imag[static_cast<std::size_t>(index)] *
                    artifact_response_imag[static_cast<std::size_t>(index)];
        }
        for (std::uint64_t dof = 0; dof < delta_phi_dof_count; ++dof) {
            const std::uint64_t index =
                artifact_offset + delta_m_tangent_dof_count + dof;
            response_delta_phi_norm_sq +=
                artifact_response_real[static_cast<std::size_t>(index)] *
                    artifact_response_real[static_cast<std::size_t>(index)] +
                artifact_response_imag[static_cast<std::size_t>(index)] *
                    artifact_response_imag[static_cast<std::size_t>(index)];
        }
    }
    validation_result.response_delta_m_l2_norm =
        std::sqrt(response_delta_m_norm_sq);
    validation_result.response_delta_phi_l2_norm =
        std::sqrt(response_delta_phi_norm_sq);

    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const char *operator_source =
        "matrix_free_mfem_demag_phi_consistency_schur_provider";
    char artifact_extra_diagnostics_error[128]{};
    const std::string artifact_preconditioner_probe_json =
        right_preconditioner_probe_json(
            production_result,
            artifact_extra_diagnostics_error);
    const std::string artifact_preconditioner_fallback_json =
        right_preconditioner_fallback_json(
            production_result,
            artifact_extra_diagnostics_error);
    const std::string artifact_schur_quality_json =
        schur_preconditioner_quality_json(
            context,
            artifact_extra_diagnostics_error);
    const std::string cudss_fallback_json = production_gpu
        ? build_cudss_fallback_diagnostics_fields_json(request, cudss_fallback_reason)
        : std::string{};
    std::string artifact_extra_diagnostics_json;
    if (!append_format(
            artifact_extra_diagnostics_json,
            artifact_extra_diagnostics_error,
            "%s"
            "\"krylov_preconditioner_requested_variant\":\"%s\",",
            cudss_fallback_json.c_str(),
            requested_preconditioner_variant_name)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            artifact_extra_diagnostics_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }
    if (!append_format(
            artifact_extra_diagnostics_json,
            artifact_extra_diagnostics_error,
            "\"krylov_preconditioner_initial_variant\":\"%s\","
            "\"krylov_preconditioner_variant\":\"%s\","
            "\"exchange_edge_count\":%llu,"
            "\"graph_preconditioner_sweeps\":%llu,"
            "\"graph_preconditioner_relaxation\":%.17g,"
            "%s"
            "%s"
            "%s"
            "%s"
            "\"total_iteration_count\":%llu,"
            "\"max_iterations_for_frequency\":%llu,"
            "\"restart_iterations_for_frequency\":%llu,"
            "\"progress_interval_iterations\":%llu,"
            "\"solver_relative_tolerance\":%.17g,"
            "\"solver_absolute_tolerance\":%.17g,"
            "\"rhs_l2_norm\":%.17g,"
            "\"initial_residual_l2_norm\":%.17g,"
            "\"initial_relative_residual_l2_norm\":%.17g,"
            "\"minimum_tracked_relative_residual_l2_norm\":%.17g,"
            "\"minimum_tracked_relative_residual_iteration\":%llu,"
            "\"last_tracked_relative_residual_l2_norm\":%.17g,"
            "\"last_recomputed_relative_residual_l2_norm\":%.17g,"
            "\"residual_growth_factor\":%.17g,"
            "\"static_periodic_reduced_magnetic_solve\":%s,"
            "\"magnetic_krylov_dof_count\":%llu,",
            preconditioner_variant,
            resolved_preconditioner_variant,
            static_cast<unsigned long long>(
                request.mfem_validation_problem.exchange_edge_count),
            static_cast<unsigned long long>(
                context.adapter.graph_preconditioner_enabled
                    ? context.adapter.graph_preconditioner_sweeps
                    : 0),
            context.adapter.graph_preconditioner_enabled
                ? context.adapter.graph_preconditioner_relaxation
                : 0.0,
            artifact_preconditioner_probe_json.c_str(),
            artifact_preconditioner_fallback_json.c_str(),
            artifact_schur_quality_json.c_str(),
            gpu_operator_parity_json.c_str(),
            static_cast<unsigned long long>(production_result.total_iteration_count),
            static_cast<unsigned long long>(production_result.max_iterations_for_frequency),
            static_cast<unsigned long long>(production_result.restart_iterations_for_frequency),
            static_cast<unsigned long long>(production_result.progress_interval_iterations),
            production_result.solver_relative_tolerance,
            production_result.solver_absolute_tolerance,
            production_result.rhs_l2_norm,
            production_result.initial_residual_l2_norm,
            production_result.initial_relative_residual_l2_norm,
            production_result.minimum_tracked_relative_residual_l2_norm,
            static_cast<unsigned long long>(
                production_result.minimum_tracked_relative_residual_iteration),
            production_result.last_tracked_relative_residual_l2_norm,
            production_result.last_recomputed_relative_residual_l2_norm,
            production_result.residual_growth_factor,
            static_periodic_reduced_magnetic_solve ? "true" : "false",
            static_cast<unsigned long long>(magnetic_krylov_dof_count))) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            artifact_extra_diagnostics_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    auto write_postsolve_validation_error_artifacts =
        [&](const char *validation_error,
            const char *message,
            const PeriodicAirboxPhiGaugeDiagnostics &diagnostics,
            const double *h_demag_real,
            const double *h_demag_imag) noexcept -> FrequencyDomainStatus {
        const std::string escaped_message = escape_json_string(message);
        char validation_extra_error[128]{};
        std::string validation_extra_diagnostics_json;
        if (!append_format(
                validation_extra_diagnostics_json,
                validation_extra_error,
                "\"validation_error\":\"%s\","
                "\"validation_error_message\":\"%s\","
                "%s",
                validation_error,
                escaped_message.c_str(),
                artifact_extra_diagnostics_json.c_str())) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                validation_extra_error,
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }

        const FrequencyDomainStatus artifact_status =
            write_periodic_airbox_coupled_block_artifacts(
                request,
                validation_result,
                diagnostics,
                "periodic-airbox-mfem-phi-consistency-schur-v1",
                "periodic_airbox_mfem_phi_consistency_schur",
                "periodic_airbox_mfem_phi_consistency_schur",
                "matrix_free_mfem_phi_consistency_schur",
                operator_source,
                "validation_error",
                false,
                validation_extra_diagnostics_json.c_str(),
                artifact_response_real.data(),
                artifact_response_imag.data(),
                h_demag_real,
                h_demag_imag,
                residual_l2_norm.data(),
                relative_residual_l2_norm.data(),
                manifest_path,
                artifact_error);
        if (artifact_status != FrequencyDomainStatus::ok) {
            result.status = artifact_status;
            assign_result_strings(
                result,
                artifact_error,
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }

        ResponseJsonWithPath<2048> diagnostics_json{};
        ResponseJsonWithPath<512> result_json{};
        const int diagnostics_written = std::snprintf(
            diagnostics_json,
            sizeof(diagnostics_json),
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"status\":\"validation_error\","
            "\"complete\":false,"
            "\"validation_error\":\"%s\","
            "\"completed_frequency_point_count\":%llu,"
            "\"phi_gauge_policy\":\"%s\","
            "\"phi_gauge_constraint_applied\":%s,"
            "\"delta_phi_phase_validation_status\":\"%s\","
            "\"delta_phi_phase_max_residual\":%.17g,"
            "\"delta_phi_seam_validation_status\":\"%s\","
            "\"delta_phi_seam_max_after_offset\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_real\":%.17g,"
            "\"delta_phi_seam_best_constant_offset_imag\":%.17g,"
            "\"delta_phi_flux_validation_status\":\"%s\","
            "\"delta_phi_flux_validation_reason\":\"%s\","
            "\"artifact_manifest_path\":\"%s\"}",
            validation_error,
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            diagnostics.phi_gauge_policy,
            diagnostics.phi_gauge_constraint_applied ? "true" : "false",
            diagnostics.delta_phi_phase_validation_status,
            diagnostics.delta_phi_phase_max_residual,
            diagnostics.delta_phi_seam_validation_status,
            diagnostics.delta_phi_seam_max_after_offset,
            diagnostics.delta_phi_seam_best_constant_offset_real,
            diagnostics.delta_phi_seam_best_constant_offset_imag,
            diagnostics.delta_phi_flux_validation_status,
            diagnostics.delta_phi_flux_validation_reason,
            escape_json_string(manifest_path).c_str());
        const int result_written = std::snprintf(
            result_json,
            sizeof(result_json),
            "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
            "\"status\":\"validation_error\","
            "\"completed_frequency_count\":%llu,"
            "\"written_frequency_point_artifacts\":%llu,"
            "\"validation_error\":\"%s\","
            "\"artifact_manifest_path\":\"%s\"}",
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            has_output_directory(request.output_directory)
                ? static_cast<unsigned long long>(validation_result.completed_frequency_count)
                : 0ull,
            validation_error,
            escape_json_string(manifest_path).c_str());
        if (diagnostics_written < 0 ||
            result_written < 0 ||
            static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
            static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "periodic-airbox post-solve validation JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }

        result.status = FrequencyDomainStatus::validation_error;
        result.completed_frequency_count = validation_result.completed_frequency_count;
        result.written_frequency_point_artifacts =
            has_output_directory(request.output_directory)
                ? validation_result.completed_frequency_count
                : 0;
        assign_result_strings(
            result,
            message,
            diagnostics_json,
            result_json,
            manifest_path);
        return result.status;
    };

    PeriodicAirboxPhiGaugeDiagnostics phi_gauge_diagnostics{};
    phi_gauge_diagnostics.phi_nullspace_detected = true;
    phi_gauge_diagnostics.phi_gauge_constraint_applied = true;
    phi_gauge_diagnostics.phi_gauge_policy = "mean_zero";
    const FrequencyDomainStatus phi_diagnostics_status =
        populate_periodic_airbox_phi_gauge_response_diagnostics(
            request,
            artifact_response_real.data(),
            artifact_response_imag.data(),
            production_result.completed_frequency_count,
            coupled_dof_count,
            delta_m_tangent_dof_count,
            delta_phi_dof_count,
            phi_gauge_diagnostics,
            artifact_response_error);
    if (phi_diagnostics_status != FrequencyDomainStatus::ok) {
        return write_postsolve_validation_error_artifacts(
            "periodic_airbox_delta_phi_response_validation_error",
            artifact_response_error,
            phi_gauge_diagnostics,
            artifact_h_demag_real.empty() ? nullptr : artifact_h_demag_real.data(),
            artifact_h_demag_imag.empty() ? nullptr : artifact_h_demag_imag.data());
    }
    const FrequencyDomainStatus h_demag_diagnostics_status =
        populate_h_demag_seam_diagnostics(
            production_result.completed_frequency_count,
            phi_gauge_diagnostics,
            artifact_response_error);
    if (h_demag_diagnostics_status != FrequencyDomainStatus::ok) {
        return write_postsolve_validation_error_artifacts(
            "periodic_airbox_h_demag_seam_validation_error",
            artifact_response_error,
            phi_gauge_diagnostics,
            artifact_h_demag_real.empty() ? nullptr : artifact_h_demag_real.data(),
            artifact_h_demag_imag.empty() ? nullptr : artifact_h_demag_imag.data());
    }
    const FrequencyDomainStatus artifact_status =
        write_periodic_airbox_coupled_block_artifacts(
            request,
            validation_result,
            phi_gauge_diagnostics,
            "periodic-airbox-mfem-phi-consistency-schur-v1",
            "periodic_airbox_mfem_phi_consistency_schur",
            "periodic_airbox_mfem_phi_consistency_schur",
            "matrix_free_mfem_phi_consistency_schur",
            operator_source,
            "ok",
            true,
            artifact_extra_diagnostics_json.c_str(),
            artifact_response_real.data(),
            artifact_response_imag.data(),
            artifact_h_demag_real.data(),
            artifact_h_demag_imag.data(),
            residual_l2_norm.data(),
            relative_residual_l2_norm.data(),
            manifest_path,
            artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    char direct_diagnostics_error[128]{};
    const std::string gmres_history_json =
        gmres_relative_residual_history_json(production_result, direct_diagnostics_error);
    const std::string coupled_block_norms_json =
        coupled_block_norms_diagnostics_json(validation_result, direct_diagnostics_error);
    const std::string direct_preconditioner_probe_json =
        right_preconditioner_probe_json(
            production_result,
            direct_diagnostics_error);
    const std::string direct_preconditioner_fallback_json =
        right_preconditioner_fallback_json(
            production_result,
            direct_diagnostics_error);
    const std::string direct_schur_quality_json =
        schur_preconditioner_quality_json(
            context,
            direct_diagnostics_error);
    std::string diagnostics_json;
    ResponseJsonWithPath<512> result_json{};
    const std::uint64_t written_frequency_point_artifacts =
        has_output_directory(request.output_directory)
            ? validation_result.completed_frequency_count
            : 0;
    const bool diagnostics_written = append_format(
        diagnostics_json,
        direct_diagnostics_error,
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"%s\","
        "\"production_solver_requested\":true,"
        "\"production_solver_available\":true,"
        "\"validation_fallback_used\":false,"
        "\"periodic_airbox_coupled_block_solver\":true,"
        "\"mfem_coupled_block_assembly\":false,"
        "\"matrix_free_solver\":true,"
        "%s"
        "\"krylov_solver\":\"gmres\","
        "\"krylov_preconditioner_kind\":\"%s\","
        "\"dynamic_demag_operator_source\":\"%s\","
        "\"uses_gpu_poisson\":%s,"
        "\"demag_operator_mode\":\"%s\","
        "\"hypre_execution_policy\":\"%s\","
        "\"demag_provider_residency\":\"%s\","
        "\"requested_magnetic_bc\":\"periodic\","
        "\"resolved_magnetic_bc\":\"periodic\","
        "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\","
        "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\","
        "\"magnetic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_constraint_set_count\":%llu,"
        "\"krylov_preconditioner_requested_variant\":\"%s\","
        "\"krylov_preconditioner_initial_variant\":\"%s\","
        "\"krylov_preconditioner_variant\":\"%s\","
        "\"exchange_edge_count\":%llu,"
        "\"graph_preconditioner_sweeps\":%llu,"
        "\"graph_preconditioner_relaxation\":%.17g,"
        "\"krylov_preconditioner_applied\":%s,"
        "\"krylov_preconditioner_setup_status\":\"%s\","
        "%s"
        "%s"
        "%s"
        "%s"
        "\"gmres_relative_residual_history\":%s,"
        "\"total_iteration_count\":%llu,"
        "\"max_iterations_for_frequency\":%llu,"
        "\"restart_iterations_for_frequency\":%llu,"
        "\"progress_interval_iterations\":%llu,"
        "\"operator_apply_count\":%llu,"
        "\"stiffness_apply_count\":%llu,"
        "\"mass_apply_count\":%llu,"
        "\"complex_stiffness_apply_count\":%llu,"
        "\"complex_mass_apply_count\":%llu,"
        "\"right_preconditioner_apply_count\":%llu,"
        "\"gmres_orthogonalization_count\":%llu,"
        "\"gmres_restart_count\":%llu,"
        "\"progress_callback_count\":%llu,"
        "\"solver_relative_tolerance\":%.17g,"
        "\"solver_absolute_tolerance\":%.17g,"
        "\"rhs_l2_norm\":%.17g,"
        "\"initial_residual_l2_norm\":%.17g,"
        "\"initial_relative_residual_l2_norm\":%.17g,"
        "\"minimum_tracked_relative_residual_l2_norm\":%.17g,"
        "\"minimum_tracked_relative_residual_iteration\":%llu,"
        "\"last_tracked_relative_residual_l2_norm\":%.17g,"
        "\"last_recomputed_relative_residual_l2_norm\":%.17g,"
        "\"residual_growth_factor\":%.17g,"
        "\"static_periodic_reduced_magnetic_solve\":%s,"
        "\"magnetic_krylov_dof_count\":%llu,"
        "\"delta_m_tangent_dof_count\":%llu,"
        "\"delta_phi_dof_count\":%llu,"
        "\"coupled_complex_dof_count\":%llu,"
        "%s"
        "\"completed_frequency_point_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"max_abs_response\":%.17g,"
        "\"relative_residual_l2_norm\":%.17g}",
        requested_execution_lane,
        requested_execution_lane,
        cudss_fallback_json.c_str(),
        production_result.krylov_preconditioner,
        operator_source,
        uses_gpu_poisson,
        demag_operator_mode,
        hypre_execution_policy,
        demag_provider_residency,
        static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
        static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
        requested_preconditioner_variant_name,
        preconditioner_variant,
        resolved_preconditioner_variant,
        static_cast<unsigned long long>(request.mfem_validation_problem.exchange_edge_count),
        static_cast<unsigned long long>(
            context.adapter.graph_preconditioner_enabled
                ? context.adapter.graph_preconditioner_sweeps
                : 0),
        context.adapter.graph_preconditioner_enabled
            ? context.adapter.graph_preconditioner_relaxation
            : 0.0,
        production_result.right_preconditioner_applied ? "true" : "false",
        production_result.right_preconditioner_applied ? "ok" : "not_configured",
        direct_preconditioner_probe_json.c_str(),
        direct_preconditioner_fallback_json.c_str(),
        direct_schur_quality_json.c_str(),
        gpu_operator_parity_json.c_str(),
        gmres_history_json.c_str(),
        static_cast<unsigned long long>(production_result.total_iteration_count),
        static_cast<unsigned long long>(production_result.max_iterations_for_frequency),
        static_cast<unsigned long long>(production_result.restart_iterations_for_frequency),
        static_cast<unsigned long long>(production_result.progress_interval_iterations),
        static_cast<unsigned long long>(production_result.operator_apply_count),
        static_cast<unsigned long long>(production_result.stiffness_apply_count),
        static_cast<unsigned long long>(production_result.mass_apply_count),
        static_cast<unsigned long long>(
            production_result.complex_stiffness_apply_count),
        static_cast<unsigned long long>(
            production_result.complex_mass_apply_count),
        static_cast<unsigned long long>(
            production_result.right_preconditioner_apply_count),
        static_cast<unsigned long long>(
            production_result.gmres_orthogonalization_count),
        static_cast<unsigned long long>(production_result.gmres_restart_count),
        static_cast<unsigned long long>(production_result.progress_callback_count),
        production_result.solver_relative_tolerance,
        production_result.solver_absolute_tolerance,
        production_result.rhs_l2_norm,
        production_result.initial_residual_l2_norm,
        production_result.initial_relative_residual_l2_norm,
        production_result.minimum_tracked_relative_residual_l2_norm,
        static_cast<unsigned long long>(
            production_result.minimum_tracked_relative_residual_iteration),
        production_result.last_tracked_relative_residual_l2_norm,
        production_result.last_recomputed_relative_residual_l2_norm,
        production_result.residual_growth_factor,
        static_periodic_reduced_magnetic_solve ? "true" : "false",
        static_cast<unsigned long long>(magnetic_krylov_dof_count),
        static_cast<unsigned long long>(delta_m_tangent_dof_count),
        static_cast<unsigned long long>(delta_phi_dof_count),
        static_cast<unsigned long long>(coupled_dof_count),
        coupled_block_norms_json.c_str(),
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(written_frequency_point_artifacts),
        validation_result.max_abs_response,
        validation_result.relative_residual_l2_norm);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"ok\","
        "\"completed_frequency_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"%s\","
        "\"periodic_airbox_coupled_block_solver\":true,"
        "\"max_frequency_hz\":%.17g,"
        "\"max_abs_response\":%.17g,"
        "\"artifact_manifest_path\":\"%s\"}",
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(written_frequency_point_artifacts),
        requested_execution_lane,
        requested_execution_lane,
        validation_result.max_frequency_hz,
        validation_result.max_abs_response,
        escape_json_string(manifest_path).c_str());
    if (!diagnostics_written ||
        result_written < 0 ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            !diagnostics_written
                ? direct_diagnostics_error
                : "periodic-airbox Schur result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::ok;
    result.completed_frequency_count = validation_result.completed_frequency_count;
    result.written_frequency_point_artifacts = written_frequency_point_artifacts;
    assign_result_strings(
        result,
        "",
        diagnostics_json.c_str(),
        result_json,
        manifest_path);
    return result.status;
}

FrequencyDomainStatus solve_periodic_airbox_dynamic_demag_unavailable(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const char *reason =
        "periodic-airbox dynamic demag requires a demag tangent-with-potential provider or an explicit coupled delta_m/delta_phi block";
    const FrequencyDomainStatus artifact_status = write_unavailable_response_artifacts(
        request,
        reason,
        "periodic_airbox_missing_demag_provider_or_coupled_block",
        manifest_path,
        artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }

    char diagnostics_json[1200]{};
    ResponseJsonWithPath<384> result_json{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"unavailable\","
        "\"complete\":false,"
        "\"production_solver_available\":false,"
        "\"validation_fallback_used\":false,"
        "\"requested_execution_lane\":\"%s\","
        "\"requested_magnetic_bc\":\"periodic\","
        "\"resolved_magnetic_bc\":\"periodic\","
        "\"requested_magnetostatic_bc\":\"periodic_airbox_k0\","
        "\"resolved_magnetostatic_bc\":\"periodic_airbox_k0\","
        "\"magnetic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_constraint_set_count\":%llu,"
        "\"unsupported_reason\":\"periodic_airbox_missing_demag_provider_or_coupled_block\","
        "\"completed_frequency_point_count\":0}",
        execution_lane_to_string(request.execution_lane),
        static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
        static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count));
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"unavailable\","
        "\"completed_frequency_count\":0,"
        "\"written_frequency_point_artifacts\":0,"
        "\"requested_execution_lane\":\"%s\","
        "\"validation_fallback_used\":false,"
        "\"artifact_manifest_path\":\"%s\"}",
        execution_lane_to_string(request.execution_lane),
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "periodic-airbox dynamic demag diagnostics JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::unavailable;
    result.completed_frequency_count = 0;
    result.written_frequency_point_artifacts = 0;
    assign_result_strings(
        result,
        reason,
        diagnostics_json,
        result_json,
        manifest_path);
    return result.status;
}

FrequencyDomainStatus solve_periodic_airbox_validation_error(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result,
    const char *validation_error,
    const char *message,
    const char *delta_phi_phase_validation_status,
    double delta_phi_phase_max_residual) noexcept
{
    auto write_validation_error_artifacts = [&](
        ResponseArtifactPath &manifest_path,
        char error_message[128]) noexcept -> FrequencyDomainStatus {
        if (!has_output_directory(request.output_directory)) {
            manifest_path[0] = '\0';
            return FrequencyDomainStatus::ok;
        }
        if (!request.write_partial_artifacts) {
            manifest_path[0] = '\0';
            return FrequencyDomainStatus::ok;
        }

        auto paths = allocate_response_paths<6>(error_message);
        if (!paths) return FrequencyDomainStatus::artifact_error;
        auto &[frequency_domain_dir, response_dir, diagnostics_dir, manifest, solver_diagnostics, progress]
               = *paths;
        if (std::snprintf(frequency_domain_dir, sizeof(frequency_domain_dir), "%s/frequency_domain", request.output_directory) < 0 ||
            std::snprintf(response_dir, sizeof(response_dir), "%s/response", request.output_directory) < 0 ||
            std::snprintf(diagnostics_dir, sizeof(diagnostics_dir), "%s/diagnostics", response_dir) < 0 ||
            std::snprintf(manifest, sizeof(manifest), "%s/manifest.v1.json", frequency_domain_dir) < 0 ||
            std::snprintf(solver_diagnostics, sizeof(solver_diagnostics), "%s/solver.v1.json", diagnostics_dir) < 0 ||
            std::snprintf(progress, sizeof(progress), "%s/progress.v1.json", response_dir) < 0) {
            std::snprintf(error_message, 128, "failed to format periodic-airbox validation artifact paths");
            return FrequencyDomainStatus::artifact_error;
        }
        if (std::strlen(frequency_domain_dir) >= sizeof(frequency_domain_dir) - 1 ||
            std::strlen(response_dir) >= sizeof(response_dir) - 1 ||
            std::strlen(diagnostics_dir) >= sizeof(diagnostics_dir) - 1 ||
            std::strlen(manifest) >= sizeof(manifest) - 1 ||
            std::strlen(solver_diagnostics) >= sizeof(solver_diagnostics) - 1 ||
            std::strlen(progress) >= sizeof(progress) - 1) {
            std::snprintf(error_message, 128, "periodic-airbox validation artifact path exceeded fixed buffer");
            return FrequencyDomainStatus::artifact_error;
        }

        const std::uint64_t delta_m_tangent_dof_count =
            request.periodic_airbox_delta_m_tangent_dof_count > 0
                ? request.periodic_airbox_delta_m_tangent_dof_count
                : request.solve_request.operator_request.tangent_dof_count;
        const std::uint64_t delta_phi_dof_count =
            request.periodic_airbox_delta_phi_dof_count;
        const std::uint64_t coupled_complex_dof_count =
            delta_m_tangent_dof_count + delta_phi_dof_count;
        const bool floquet_airbox =
            request.requires_floquet_airbox_dynamic_demag;
        const char *spin_wave_bc = floquet_airbox ? "floquet" : "periodic";
        const char *magnetic_bc = floquet_airbox ? "floquet" : "periodic";
        const char *magnetostatic_bc = floquet_airbox
            ? "floquet_airbox"
            : "periodic_airbox_k0";
        const char *revision = floquet_airbox
            ? "floquet-airbox-validation-error-v1"
            : "periodic-airbox-validation-error-v1";

        std::string diagnostics_json;
        std::string manifest_json;
        std::string progress_json;
        std::string phase_validation_json;
        if (delta_phi_phase_validation_status != nullptr &&
            !append_format(
                phase_validation_json,
                error_message,
                ",\"delta_phi_phase_validation_status\":\"%s\","
                "\"delta_phi_phase_max_residual\":%.17g",
                delta_phi_phase_validation_status,
                delta_phi_phase_max_residual)) {
            return FrequencyDomainStatus::artifact_error;
        }
        if (!append_format(
                diagnostics_json,
                error_message,
                "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
                "\"solver_engine\":\"native_fem_mfem_driven_response\","
                "\"status\":\"validation_error\","
                "\"complete\":false,"
                "\"validation_error\":\"%s\","
                "\"requested_execution_lane\":\"%s\","
                "\"requested_magnetic_bc\":\"%s\","
                "\"resolved_magnetic_bc\":\"%s\","
                "\"requested_magnetostatic_bc\":\"%s\","
                "\"resolved_magnetostatic_bc\":\"%s\","
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu,"
                "\"coupled_complex_dof_count\":%llu,"
                "\"periodic_airbox_coupled_block_solver\":false,"
                "\"validation_fallback_used\":false,"
                "\"dense_block_real_solver\":false,"
                "\"completed_frequency_point_count\":0,"
                "\"written_frequency_point_artifacts\":0%s}",
                validation_error,
                execution_lane_to_string(request.execution_lane),
                magnetic_bc,
                magnetic_bc,
                magnetostatic_bc,
                magnetostatic_bc,
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(delta_phi_dof_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count),
                static_cast<unsigned long long>(coupled_complex_dof_count),
                phase_validation_json.c_str()) ||
            !append_format(
                manifest_json,
                error_message,
                "{\"schema_version\":\"frequency_domain_manifest.v1\","
                "\"analysis_family\":\"magnetic_frequency_domain\","
                "\"study_product\":\"driven_response\","
                "\"revision\":\"%s\","
                "\"created_at\":\"1970-01-01T00:00:00Z\","
                "\"session_id\":\"native-validation\","
                "\"run_id\":\"native-validation\","
                "\"stage_id\":\"frequency-response-production\","
                "\"stage_kind\":\"frequency_response\","
                "\"status\":\"validation_error\","
                "\"complete\":false,"
                "\"validation_error\":\"%s\","
                "\"physics\":{\"requested_spin_wave_bc\":\"%s\","
                "\"resolved_spin_wave_bc\":\"%s\","
                "\"requested_magnetic_bc\":\"%s\","
                "\"resolved_magnetic_bc\":\"%s\","
                "\"requested_magnetostatic_bc\":\"%s\","
                "\"resolved_magnetostatic_bc\":\"%s\","
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu,"
                "\"coupled_complex_dof_count\":%llu%s},"
                "\"artifacts\":{\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\","
                "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\","
                "\"response_progress_v1_path\":\"response/progress.v1.json\","
                "\"frequency_point_paths\":[]},"
                "\"diagnostics\":{\"requested_frequency_count\":%llu,"
                "\"completed_frequency_point_count\":0,"
                "\"written_frequency_point_artifacts\":0},"
                "\"capabilities\":{\"production_solver_available\":false,"
                "\"validation_fallback_used\":false,"
                "\"dynamic_demag_k_available\":false,"
                "\"floquet_response_available\":false,"
                "\"gpu_available\":false}}",
                revision,
                validation_error,
                spin_wave_bc,
                spin_wave_bc,
                magnetic_bc,
                magnetic_bc,
                magnetostatic_bc,
                magnetostatic_bc,
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(delta_phi_dof_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count),
                static_cast<unsigned long long>(coupled_complex_dof_count),
                phase_validation_json.c_str(),
                static_cast<unsigned long long>(request.solve_request.frequency_count)) ||
            !append_sweep_progress_artifact_json(
                progress_json,
                error_message,
                "validation_error",
                false,
                "validation_error",
                request.solve_request.frequency_count,
                0,
                0,
                "null",
                true,
                "frequency_domain/manifest.v1.json")) {
            return FrequencyDomainStatus::artifact_error;
        }

        FrequencyDomainStatus status = ensure_directory(request.output_directory, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(frequency_domain_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(response_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(diagnostics_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_text_artifact(solver_diagnostics, diagnostics_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_owned_response_manifest(request, manifest, manifest_json, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_text_artifact(progress, progress_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        std::snprintf(manifest_path, sizeof(manifest_path), "%s", manifest);
        return FrequencyDomainStatus::ok;
    };

    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const FrequencyDomainStatus artifact_status =
        write_validation_error_artifacts(manifest_path, artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    char diagnostics_json[2048]{};
    ResponseJsonWithPath<512> result_json{};
    const bool floquet_airbox =
        request.requires_floquet_airbox_dynamic_demag;
    const char *magnetic_bc = floquet_airbox ? "floquet" : "periodic";
    const char *magnetostatic_bc = floquet_airbox
        ? "floquet_airbox"
        : "periodic_airbox_k0";
    char phase_validation_json[160]{};
    if (delta_phi_phase_validation_status != nullptr) {
        const int phase_validation_written = std::snprintf(
            phase_validation_json,
            sizeof(phase_validation_json),
            ",\"delta_phi_phase_validation_status\":\"%s\","
            "\"delta_phi_phase_max_residual\":%.17g",
            delta_phi_phase_validation_status,
            delta_phi_phase_max_residual);
        if (phase_validation_written < 0 ||
            static_cast<std::size_t>(phase_validation_written) >= sizeof(phase_validation_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "periodic-airbox phase validation JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::artifact_error),
                status_result_json(FrequencyDomainStatus::artifact_error),
                "");
            return result.status;
        }
    }
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"validation_error\","
        "\"complete\":false,"
        "\"validation_error\":\"%s\","
        "\"requested_magnetic_bc\":\"%s\","
        "\"resolved_magnetic_bc\":\"%s\","
        "\"requested_magnetostatic_bc\":\"%s\","
        "\"resolved_magnetostatic_bc\":\"%s\","
        "\"magnetic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_node_pair_count\":%llu,"
        "\"periodic_airbox_coupled_block_solver\":false,"
        "\"validation_fallback_used\":false,"
        "\"dense_block_real_solver\":false,"
        "\"completed_frequency_point_count\":0%s}",
        validation_error,
        magnetic_bc,
        magnetic_bc,
        magnetostatic_bc,
        magnetostatic_bc,
        static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
        static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
        static_cast<unsigned long long>(
            request.periodic_airbox_magnetostatic_periodic_node_pair_count),
        phase_validation_json);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"validation_error\","
        "\"completed_frequency_count\":0,"
        "\"written_frequency_point_artifacts\":0,"
        "\"validation_error\":\"%s\","
        "\"artifact_manifest_path\":\"%s\"}",
        validation_error,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "periodic-airbox constraint-set validation JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::validation_error;
    assign_result_strings(
        result,
        message,
        diagnostics_json,
        result_json,
        manifest_path);
    return result.status;
}

FrequencyDomainStatus solve_periodic_airbox_missing_constraint_sets(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    return solve_periodic_airbox_validation_error(
        request,
        result,
        "periodic_airbox_missing_periodic_constraint_sets",
        "periodic-airbox dynamic demag requires both magnetic delta_m and magnetostatic delta_phi periodic constraint sets");
}

FrequencyDomainStatus solve_periodic_airbox_missing_delta_phi_dofs(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    return solve_periodic_airbox_validation_error(
        request,
        result,
        "periodic_airbox_missing_delta_phi_dofs",
        "periodic-airbox dynamic demag requires at least one delta_phi scalar-potential DOF");
}

FrequencyDomainStatus solve_periodic_airbox_missing_magnetostatic_periodic_node_pairs(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    return solve_periodic_airbox_validation_error(
        request,
        result,
        "periodic_airbox_missing_magnetostatic_periodic_node_pairs",
        "periodic-airbox dynamic demag requires magnetostatic delta_phi periodic node pairs");
}

FrequencyDomainStatus solve_periodic_airbox_degenerate_magnetostatic_periodic_node_pair(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    return solve_periodic_airbox_validation_error(
        request,
        result,
        "periodic_airbox_degenerate_magnetostatic_periodic_node_pair",
        "periodic-airbox dynamic demag requires distinct magnetostatic delta_phi nodes in each periodic pair");
}

FrequencyDomainStatus solve_periodic_airbox_magnetostatic_periodic_node_pair_out_of_range(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    return solve_periodic_airbox_validation_error(
        request,
        result,
        "periodic_airbox_magnetostatic_periodic_node_pair_out_of_range",
        "periodic-airbox dynamic demag requires magnetostatic delta_phi periodic node pairs to be inside delta_phi DOFs");
}

FrequencyDomainStatus solve_mfem_validation_problem(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    const DrivenFrequencyResponseMfemValidationProblem &problem = request.mfem_validation_problem;
    if (problem.drive_real == nullptr) {
        result.status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            result,
            "MFEM driven response validation problem requires drive buffer",
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return result.status;
    }

    constexpr std::uint64_t max_response_dof_count = 16;
    constexpr std::uint64_t max_response_frequency_count = 16;
    constexpr std::uint64_t max_response_value_count = max_response_dof_count * max_response_frequency_count;
    double response_real[max_response_value_count]{};
    double response_imag[max_response_value_count]{};
    double residual_l2_norm[max_response_frequency_count]{};
    double relative_residual_l2_norm[max_response_frequency_count]{};
    MfemDrivenResponseValidationResult validation_result{};
    const DrivenFrequencyResponseLinearizationPhysics *val_lin_phys =
        request.abi_version >= kDrivenFrequencyResponseSolveRequestAbiVersion
            ? request.linearization_physics
            : nullptr;
    const FrequencyDomainStatus validation_status = solve_mfem_driven_response_validation_problem(
        MfemDrivenResponseValidationProblem{
            problem.descriptor,
            problem.layout,
            problem.nodes,
            problem.exchange_edges,
            problem.exchange_edge_count,
            problem.h_ext_a_per_m,
            problem.uniaxial_anisotropy_axis,
            problem.uniaxial_anisotropy_field_a_per_m,
            problem.alpha_per_node,
            problem.dmi_elements,
            problem.dmi_element_count,
            problem.dmi_lumped_mass,
            problem.dmi_ms_field,
            problem.dmi_uniform_ms,
            request.solve_request.operator_request.gamma0,
            request.solve_request.operator_request.alpha,
            request.solve_request.frequencies_hz,
            request.solve_request.frequency_count,
            problem.drive_real,
            response_real,
            response_imag,
            max_response_value_count,
            residual_l2_norm,
            relative_residual_l2_norm,
            max_response_frequency_count,
            request.cancel_requested,
            request.cancel_user_data,
            problem.drive_imag,
            angular_frequency_sign(request.phase_convention),
            val_lin_phys != nullptr ? val_lin_phys->exchange_inv_mu0_ms_volume : nullptr,
            val_lin_phys != nullptr ? val_lin_phys->static_h_eff_parallel_a_per_m : nullptr,
        },
        &validation_result);
    if (validation_status == FrequencyDomainStatus::interrupted) {
        char diagnostics_json[512]{};
        ResponseJsonWithPath<384> result_json{};
        ResponseArtifactPath manifest_path{};
        char artifact_error[128]{};
        FrequencyDomainStatus artifact_status = write_mfem_validation_artifacts(
            request,
            validation_result,
            response_real,
            response_imag,
            residual_l2_norm,
            relative_residual_l2_norm,
            "interrupted",
            false,
            manifest_path,
            artifact_error);
        if (artifact_status != FrequencyDomainStatus::ok) {
            result.status = artifact_status;
            assign_result_strings(
                result,
                artifact_error,
                status_diagnostics_json(FrequencyDomainStatus::unavailable),
                status_result_json(FrequencyDomainStatus::unavailable),
                "");
            return result.status;
        }
        const std::uint64_t written_artifacts =
            has_output_directory(request.output_directory) && request.write_partial_artifacts ?
            validation_result.completed_frequency_count :
            0;
        const int diagnostics_written = std::snprintf(
            diagnostics_json,
            sizeof(diagnostics_json),
            "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
            "\"solver_engine\":\"native_fem_mfem_driven_response\","
            "\"status\":\"interrupted\","
            "\"complete\":false,"
            "\"partial_artifacts_available\":%s,"
            "\"completed_frequency_point_count\":%llu,"
            "\"written_frequency_point_artifacts\":%llu}",
            written_artifacts > 0 ? "true" : "false",
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            static_cast<unsigned long long>(written_artifacts));
        const int result_written = std::snprintf(
            result_json,
            sizeof(result_json),
            "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
            "\"status\":\"interrupted\","
            "\"completed_frequency_count\":%llu,"
            "\"written_frequency_point_artifacts\":%llu,"
            "\"partial_artifacts_available\":%s,"
            "\"artifact_manifest_path\":\"%s\"}",
            static_cast<unsigned long long>(validation_result.completed_frequency_count),
            static_cast<unsigned long long>(written_artifacts),
            written_artifacts > 0 ? "true" : "false",
            escape_json_string(manifest_path).c_str());
        if (diagnostics_written < 0 ||
            result_written < 0 ||
            static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
            static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
            result.status = FrequencyDomainStatus::artifact_error;
            assign_result_strings(
                result,
                "MFEM driven response interrupted result JSON exceeded fixed buffer",
                status_diagnostics_json(FrequencyDomainStatus::unavailable),
                status_result_json(FrequencyDomainStatus::unavailable),
                "");
            return result.status;
        }

        result.status = FrequencyDomainStatus::interrupted;
        result.completed_frequency_count = validation_result.completed_frequency_count;
        result.written_frequency_point_artifacts = written_artifacts;
        assign_result_strings(
            result,
            validation_result.error_message,
            diagnostics_json,
            result_json,
            manifest_path);
        return result.status;
    }
    if (validation_status != FrequencyDomainStatus::ok) {
        result.status = validation_status;
        assign_result_strings(
            result,
            validation_result.error_message,
            status_diagnostics_json(validation_status),
            status_result_json(validation_status),
            "");
        return result.status;
    }

    char diagnostics_json[512]{};
    ResponseJsonWithPath<384> result_json{};
    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    FrequencyDomainStatus artifact_status = write_mfem_validation_artifacts(
        request,
        validation_result,
        response_real,
        response_imag,
        residual_l2_norm,
        relative_residual_l2_norm,
        "ok",
        true,
        manifest_path,
        artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }
    const bool zero_physical_drive =
        request.drive_kind == FrequencyDriveKind::dynamic_field_phasor_a_per_m &&
        !request.require_nonzero_rhs &&
        !complex_drive_has_nonzero_rhs(
            problem.drive_real,
            problem.drive_imag,
            request.solve_request.operator_request.tangent_dof_count);
    const char *zero_drive_extra_json = zero_physical_drive
        ? "\"zero_drive_warning\":true,"
          "\"zero_drive_policy\":\"zero_response_allowed\","
        : "";
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"ok\","
        "\"complete\":true,"
        "\"production_solver_available\":false,"
        "\"tiny_validation_solver\":true,"
        "\"dense_block_real_solver\":true,"
        "\"assembled_mfem_operator_solver\":true,"
        "%s"
        "\"completed_frequency_point_count\":%llu,"
        "\"tangent_dof_count\":%llu,"
        "\"max_abs_stiffness_matrix\":%.17g,"
        "\"max_abs_mass_matrix\":%.17g}",
        zero_drive_extra_json,
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(request.solve_request.operator_request.tangent_dof_count),
        validation_result.max_abs_stiffness_matrix,
        validation_result.max_abs_mass_matrix);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"ok\","
        "\"completed_frequency_count\":%llu,"
        "\"written_frequency_point_artifacts\":%llu,"
        "\"max_frequency_hz\":%.17g,"
        "\"max_abs_response\":%.17g,"
        "\"artifact_manifest_path\":\"%s\"}",
        static_cast<unsigned long long>(validation_result.completed_frequency_count),
        static_cast<unsigned long long>(has_output_directory(request.output_directory) ? validation_result.completed_frequency_count : 0),
        validation_result.max_frequency_hz,
        validation_result.max_abs_response,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "MFEM driven response validation result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::ok;
    result.completed_frequency_count = validation_result.completed_frequency_count;
    result.written_frequency_point_artifacts = has_output_directory(request.output_directory) ?
        validation_result.completed_frequency_count :
        0;
    assign_result_strings(
        result,
        "",
        diagnostics_json,
        result_json,
        manifest_path);
    return result.status;
}

double canonical_phase_residual_rad(double phase_rad)
{
    const double pi = std::acos(-1.0);
    const double two_pi = 2.0 * pi;
    double value = std::fmod(phase_rad + pi, two_pi);
    if (value < 0.0) {
        value += two_pi;
    }
    value -= pi;
    if (value <= -pi) {
        value += two_pi;
    }
    return value;
}

bool driven_response_request_has_nonzero_floquet_metadata(
    const DrivenFrequencyResponseSolveRequest &request)
{
    constexpr double tolerance = 1.0e-12;
    if (request.has_floquet_k_vector) {
        for (double component : request.floquet_k_vector_rad_per_m) {
            if (!std::isfinite(component) || std::abs(component) > tolerance) {
                return true;
            }
        }
    }
    if (request.floquet_periodic_pair_count > 0 &&
        request.floquet_periodic_pairs == nullptr) {
        return true;
    }
    for (std::uint64_t pair_index = 0;
         pair_index < request.floquet_periodic_pair_count;
         ++pair_index) {
        const FrequencyDomainFloquetPeriodicPair &pair =
            request.floquet_periodic_pairs[pair_index];
        if (pair.has_phase &&
            (!std::isfinite(pair.phase_rad) ||
             std::abs(canonical_phase_residual_rad(pair.phase_rad)) > tolerance)) {
            return true;
        }
    }
    return false;
}

bool validate_driven_response_floquet_phase_metadata(
    const DrivenFrequencyResponseSolveRequest &request,
    char error_message[128]) noexcept
{
    if (!request.has_floquet_k_vector ||
        request.floquet_periodic_pair_count == 0 ||
        request.floquet_periodic_pairs == nullptr) {
        return true;
    }
    constexpr double tolerance = 1.0e-10;
    for (std::uint64_t pair_index = 0;
         pair_index < request.floquet_periodic_pair_count;
         ++pair_index) {
        const FrequencyDomainFloquetPeriodicPair &pair =
            request.floquet_periodic_pairs[pair_index];
        if (!pair.has_phase || !pair.has_translation) {
            continue;
        }
        double k_dot_translation = 0.0;
        for (std::uint64_t axis = 0; axis < 3; ++axis) {
            const double k_component = request.floquet_k_vector_rad_per_m[axis];
            const double translation = pair.translation_m[axis];
            if (!std::isfinite(k_component) || !std::isfinite(translation)) {
                std::snprintf(
                    error_message,
                    128,
                    "Floquet phase metadata requires finite k vector and translation");
                return false;
            }
            k_dot_translation += k_component * translation;
        }
        const double expected_phase = -k_dot_translation;
        const double phase_residual =
            canonical_phase_residual_rad(pair.phase_rad - expected_phase);
        if (!std::isfinite(pair.phase_rad) ||
            std::abs(phase_residual) > tolerance) {
            std::snprintf(
                error_message,
                128,
                "Floquet phase metadata must satisfy phase_rad = -k dot translation");
            return false;
        }
    }
    return true;
}

bool can_solve_floquet_projected_no_demag_response(
    const DrivenFrequencyResponseSolveRequest &request) noexcept
{
    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    const bool no_exchange =
        !problem.descriptor.exchange_enabled &&
        problem.exchange_edge_count == 0 &&
        problem.exchange_edges == nullptr;
    const bool exchange_edge_slice =
        problem.descriptor.exchange_enabled &&
        problem.exchange_edge_count > 0 &&
        problem.exchange_edges != nullptr;
    return (request.execution_lane == DrivenFrequencyResponseExecutionLane::production_cpu ||
            request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu) &&
        problem.enabled &&
        problem.drive_real != nullptr &&
        problem.nodes != nullptr &&
        request.floquet_periodic_pair_count > 0 &&
        request.floquet_periodic_pairs != nullptr &&
        request.magnetostatic_periodic_constraint_set_count == 0 &&
        !request.requires_periodic_airbox_dynamic_demag &&
        !request.requires_floquet_airbox_dynamic_demag &&
        request.solve_request.operator_request.demag_kind == FrequencyDomainDemagKind::none &&
        !problem.descriptor.demag_enabled &&
        problem.apply_demag_tangent == nullptr &&
        problem.demag_tangent_matrix_row_major == nullptr &&
        (no_exchange || exchange_edge_slice) &&
        !problem.descriptor.dmi_enabled &&
        problem.dmi_element_count == 0;
}

struct FloquetPhaseConstraintValidation {
    const char *validation_error = "";
    const char *error_message = "";
    double max_phase_loop_residual = 0.0;
    double max_frame_mismatch = 0.0;
    double max_drive_mismatch = 0.0;
};

bool validate_driven_response_floquet_phase_constraints(
    const DrivenFrequencyResponseSolveRequest &request,
    FloquetPhaseConstraintValidation &validation) noexcept
{
    if (!driven_response_request_has_nonzero_floquet_metadata(request) ||
        request.floquet_periodic_pair_count == 0) {
        return true;
    }
    if (request.floquet_periodic_pairs == nullptr) {
        validation.validation_error = "floquet_periodic_pair_buffer_missing";
        validation.error_message =
            "nonzero-k Floquet driven response requires a Floquet periodic pair buffer";
        return false;
    }
    if (request.requires_floquet_airbox_dynamic_demag &&
        request.periodic_airbox_magnetostatic_periodic_node_pair_count > 0 &&
        request.periodic_airbox_magnetostatic_periodic_node_pairs == nullptr) {
        validation.validation_error = "floquet_airbox_missing_delta_phi_periodic_node_pairs";
        validation.error_message =
            "Floquet-airbox dynamic demag requires Floquet-airbox delta_phi periodic node pairs";
        return false;
    }
    if (request.requires_floquet_airbox_dynamic_demag &&
        request.periodic_airbox_magnetostatic_periodic_node_pair_count > 0) {
        const bool gpu_unavailable_boundary =
            request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu;
        for (std::uint64_t pair_index = 0;
             pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
             ++pair_index) {
            const std::uint64_t node_a =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
            const std::uint64_t node_b =
                request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
            if (node_a >= request.periodic_airbox_delta_phi_dof_count ||
                node_b >= request.periodic_airbox_delta_phi_dof_count) {
                validation.validation_error =
                    "floquet_airbox_delta_phi_periodic_node_pair_out_of_range";
                validation.error_message =
                    "Floquet-airbox delta_phi periodic node pair is outside delta_phi DOFs";
                return false;
            }
            if (node_a == node_b) {
                validation.validation_error =
                    "floquet_airbox_degenerate_delta_phi_periodic_node_pair";
                validation.error_message =
                    "Floquet-airbox dynamic demag requires distinct Floquet-airbox delta_phi nodes";
                return false;
            }
            if (gpu_unavailable_boundary) {
                continue;
            }
            bool has_matching_phase_metadata = false;
            for (std::uint64_t floquet_pair_index = 0;
                 floquet_pair_index < request.floquet_periodic_pair_count;
                 ++floquet_pair_index) {
                const FrequencyDomainFloquetPeriodicPair &pair =
                    request.floquet_periodic_pairs[floquet_pair_index];
                if (pair.node_a == node_a &&
                    pair.node_b == node_b &&
                    pair.has_phase &&
                    pair.has_translation) {
                    has_matching_phase_metadata = true;
                    break;
                }
            }
            if (!has_matching_phase_metadata) {
                validation.validation_error =
                    "floquet_airbox_delta_phi_pair_missing_phase_metadata";
                validation.error_message =
                    "Floquet-airbox delta_phi pair requires matching Floquet phase metadata";
                return false;
            }
        }
    }

    const DrivenFrequencyResponseMfemValidationProblem &problem =
        request.mfem_validation_problem;
    if (!problem.enabled) {
        return true;
    }

    const std::uint64_t node_count = problem.descriptor.node_count;
    const std::uint64_t tangent_dof_count = problem.layout.tangent_dof_count;
    if (node_count == 0 || node_count > tangent_dof_count / 2) {
        validation.validation_error = "floquet_tangent_layout_mismatch";
        validation.error_message =
            "nonzero-k Floquet driven response requires a node-aligned tangent layout";
        return false;
    }

    constexpr double tolerance = 1.0e-10;
    std::vector<double> node_phase(static_cast<std::size_t>(node_count), 0.0);
    std::vector<unsigned char> node_phase_known(static_cast<std::size_t>(node_count), 0);
    for (std::uint64_t seed = 0; seed < node_count; ++seed) {
        if (node_phase_known[static_cast<std::size_t>(seed)] != 0) {
            continue;
        }
        node_phase_known[static_cast<std::size_t>(seed)] = 1;
        node_phase[static_cast<std::size_t>(seed)] = 0.0;
        bool changed = true;
        while (changed) {
            changed = false;
            for (std::uint64_t pair_index = 0;
                 pair_index < request.floquet_periodic_pair_count;
                 ++pair_index) {
                const FrequencyDomainFloquetPeriodicPair &pair =
                    request.floquet_periodic_pairs[pair_index];
                if (!pair.has_phase) {
                    continue;
                }
                if (pair.node_a >= node_count || pair.node_b >= node_count) {
                    validation.validation_error = "floquet_periodic_pair_node_out_of_range";
                    validation.error_message =
                        "nonzero-k Floquet driven response has an invalid periodic node pair";
                    return false;
                }
                if (!std::isfinite(pair.phase_rad)) {
                    validation.validation_error = "floquet_phase_loop_mismatch";
                    validation.error_message =
                        "nonzero-k Floquet phase loop validation requires finite pair phases";
                    return false;
                }
                const std::size_t node_a = static_cast<std::size_t>(pair.node_a);
                const std::size_t node_b = static_cast<std::size_t>(pair.node_b);
                const bool phase_a_known = node_phase_known[node_a] != 0;
                const bool phase_b_known = node_phase_known[node_b] != 0;
                if (phase_a_known && phase_b_known) {
                    const double phase_loop_residual = std::abs(
                        canonical_phase_residual_rad(
                            node_phase[node_b] - node_phase[node_a] - pair.phase_rad));
                    validation.max_phase_loop_residual = std::max(
                        validation.max_phase_loop_residual,
                        phase_loop_residual);
                    if (phase_loop_residual > tolerance) {
                        validation.validation_error = "floquet_phase_loop_mismatch";
                        validation.error_message =
                            "nonzero-k Floquet phase loop constraints are inconsistent";
                        return false;
                    }
                } else if (phase_a_known) {
                    node_phase[node_b] = node_phase[node_a] + pair.phase_rad;
                    node_phase_known[node_b] = 1;
                    changed = true;
                } else if (phase_b_known) {
                    node_phase[node_a] = node_phase[node_b] - pair.phase_rad;
                    node_phase_known[node_a] = 1;
                    changed = true;
                }
            }
        }
    }

    if (problem.nodes != nullptr) {
        for (std::uint64_t pair_index = 0;
             pair_index < request.floquet_periodic_pair_count;
             ++pair_index) {
            const FrequencyDomainFloquetPeriodicPair &pair =
                request.floquet_periodic_pairs[pair_index];
            if (pair.node_a >= node_count || pair.node_b >= node_count) {
                validation.validation_error = "floquet_periodic_pair_node_out_of_range";
                validation.error_message =
                    "nonzero-k Floquet driven response has an invalid periodic node pair";
                return false;
            }
            validation.max_frame_mismatch = std::max(
                validation.max_frame_mismatch,
                floquet_pair_frame_mismatch(
                    problem.nodes[static_cast<std::size_t>(pair.node_a)],
                    problem.nodes[static_cast<std::size_t>(pair.node_b)]));
        }
        if (validation.max_frame_mismatch > tolerance) {
            validation.validation_error = "floquet_tangent_frame_mismatch";
            validation.error_message =
                "nonzero-k Floquet tangent frames require matching equilibrium tangent frames on paired nodes";
            return false;
        }
    }

    if (problem.drive_real == nullptr) {
        return true;
    }
    double max_drive_abs = 0.0;
    for (std::uint64_t pair_index = 0;
         pair_index < request.floquet_periodic_pair_count;
         ++pair_index) {
        const FrequencyDomainFloquetPeriodicPair &pair =
            request.floquet_periodic_pairs[pair_index];
        if (!pair.has_phase) {
            continue;
        }
        if (pair.node_a >= node_count || pair.node_b >= node_count) {
            validation.validation_error = "floquet_periodic_pair_node_out_of_range";
            validation.error_message =
                "nonzero-k Floquet driven response has an invalid periodic node pair";
            return false;
        }
        const double c = std::cos(pair.phase_rad);
        const double s = std::sin(pair.phase_rad);
        for (std::uint64_t component = 0; component < 2; ++component) {
            const std::uint64_t source_dof = pair.node_a * 2 + component;
            const std::uint64_t destination_dof = pair.node_b * 2 + component;
            const double source_real = problem.drive_real[source_dof];
            const double source_imag =
                problem.drive_imag == nullptr ? 0.0 : problem.drive_imag[source_dof];
            const double destination_real = problem.drive_real[destination_dof];
            const double destination_imag =
                problem.drive_imag == nullptr ? 0.0 : problem.drive_imag[destination_dof];
            max_drive_abs = std::max(max_drive_abs, std::hypot(source_real, source_imag));
            max_drive_abs = std::max(max_drive_abs, std::hypot(destination_real, destination_imag));
            const double expected_real = c * source_real - s * source_imag;
            const double expected_imag = s * source_real + c * source_imag;
            validation.max_drive_mismatch = std::max(
                validation.max_drive_mismatch,
                std::abs(destination_real - expected_real));
            validation.max_drive_mismatch = std::max(
                validation.max_drive_mismatch,
                std::abs(destination_imag - expected_imag));
        }
    }
    if (validation.max_drive_mismatch > tolerance * std::max(1.0, max_drive_abs)) {
        validation.validation_error = "floquet_drive_phase_mismatch";
        validation.error_message =
            "nonzero-k Floquet driven response requires Floquet-periodic tangent drive values";
        return false;
    }
    return true;
}

FrequencyDomainStatus solve_floquet_phase_constraint_validation_error(
    const DrivenFrequencyResponseSolveRequest &request,
    const FloquetPhaseConstraintValidation &validation,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    auto write_validation_error_artifacts = [&](
        ResponseArtifactPath &manifest_path,
        char error_message[128]) noexcept -> FrequencyDomainStatus {
        if (!has_output_directory(request.output_directory) ||
            !request.write_partial_artifacts) {
            manifest_path[0] = '\0';
            return FrequencyDomainStatus::ok;
        }

        auto paths = allocate_response_paths<6>(error_message);
        if (!paths) return FrequencyDomainStatus::artifact_error;
        auto &[frequency_domain_dir, response_dir, diagnostics_dir, manifest, solver_diagnostics, progress]
               = *paths;
        if (std::snprintf(frequency_domain_dir, sizeof(frequency_domain_dir), "%s/frequency_domain", request.output_directory) < 0 ||
            std::snprintf(response_dir, sizeof(response_dir), "%s/response", request.output_directory) < 0 ||
            std::snprintf(diagnostics_dir, sizeof(diagnostics_dir), "%s/diagnostics", response_dir) < 0 ||
            std::snprintf(manifest, sizeof(manifest), "%s/manifest.v1.json", frequency_domain_dir) < 0 ||
            std::snprintf(solver_diagnostics, sizeof(solver_diagnostics), "%s/solver.v1.json", diagnostics_dir) < 0 ||
            std::snprintf(progress, sizeof(progress), "%s/progress.v1.json", response_dir) < 0) {
            std::snprintf(error_message, 128, "failed to format Floquet validation artifact paths");
            return FrequencyDomainStatus::artifact_error;
        }
        if (std::strlen(frequency_domain_dir) >= sizeof(frequency_domain_dir) - 1 ||
            std::strlen(response_dir) >= sizeof(response_dir) - 1 ||
            std::strlen(diagnostics_dir) >= sizeof(diagnostics_dir) - 1 ||
            std::strlen(manifest) >= sizeof(manifest) - 1 ||
            std::strlen(solver_diagnostics) >= sizeof(solver_diagnostics) - 1 ||
            std::strlen(progress) >= sizeof(progress) - 1) {
            std::snprintf(error_message, 128, "Floquet validation artifact path exceeded fixed buffer");
            return FrequencyDomainStatus::artifact_error;
        }

        std::string diagnostics_json;
        std::string manifest_json;
        std::string progress_json;
        if (!append_format(
                diagnostics_json,
                error_message,
                "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
                "\"solver_engine\":\"native_fem_mfem_driven_response\","
                "\"status\":\"validation_error\","
                "\"complete\":false,"
                "\"validation_error\":\"%s\","
                "\"requested_execution_lane\":\"%s\","
                "\"requested_spin_wave_bc\":\"floquet\","
                "\"resolved_spin_wave_bc\":\"floquet\","
                "\"phase_convention\":\"exp_minus_i_k_dot_delta_r\","
                "\"floquet_phase_loop_max_residual\":%.17g,"
                "\"floquet_tangent_frame_max_mismatch\":%.17g,"
                "\"floquet_tangent_transport_max_nonunitarity\":0.0,"
                "\"floquet_drive_max_mismatch\":%.17g,"
                "\"basis_transport_policy\":\"rejected\","
                "\"production_solver_available\":false,"
                "\"validation_fallback_used\":false,"
                "\"dense_block_real_solver\":false,"
                "\"completed_frequency_point_count\":0,"
                "\"written_frequency_point_artifacts\":0}",
                validation.validation_error,
                execution_lane_to_string(request.execution_lane),
                validation.max_phase_loop_residual,
                validation.max_frame_mismatch,
                validation.max_drive_mismatch) ||
            !append_format(
                manifest_json,
                error_message,
                "{\"schema_version\":\"frequency_domain_manifest.v1\","
                "\"analysis_family\":\"magnetic_frequency_domain\","
                "\"study_product\":\"driven_response\","
                "\"revision\":\"floquet-validation-error-v1\","
                "\"created_at\":\"1970-01-01T00:00:00Z\","
                "\"session_id\":\"native-validation\","
                "\"run_id\":\"native-validation\","
                "\"stage_id\":\"frequency-response-floquet-validation\","
                "\"stage_kind\":\"frequency_response\","
                "\"status\":\"validation_error\","
                "\"complete\":false,"
                "\"validation_error\":\"%s\","
                "\"physics\":{\"requested_spin_wave_bc\":\"floquet\","
                "\"resolved_spin_wave_bc\":\"floquet\","
                "\"phase_convention\":\"exp_minus_i_k_dot_delta_r\","
                "\"floquet_periodic_pair_count\":%llu},"
                "\"artifacts\":{\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\","
                "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\","
                "\"response_progress_v1_path\":\"response/progress.v1.json\","
                "\"frequency_point_paths\":[]},"
                "\"diagnostics\":{\"requested_frequency_count\":%llu,"
                "\"completed_frequency_point_count\":0,"
                "\"written_frequency_point_artifacts\":0,"
                "\"floquet_phase_loop_max_residual\":%.17g,"
                "\"floquet_tangent_frame_max_mismatch\":%.17g,"
                "\"floquet_tangent_transport_max_nonunitarity\":0.0,"
                "\"floquet_drive_max_mismatch\":%.17g,"
                "\"basis_transport_policy\":\"rejected\"},"
                "\"capabilities\":{\"production_solver_available\":false,"
                "\"validation_fallback_used\":false,"
                "\"dynamic_demag_k_available\":false,"
                "\"floquet_response_available\":false}}",
                validation.validation_error,
                static_cast<unsigned long long>(request.floquet_periodic_pair_count),
                static_cast<unsigned long long>(request.solve_request.frequency_count),
                validation.max_phase_loop_residual,
                validation.max_frame_mismatch,
                validation.max_drive_mismatch) ||
            !append_sweep_progress_artifact_json(
                progress_json,
                error_message,
                "validation_error",
                false,
                "validation_error",
                request.solve_request.frequency_count,
                0,
                0,
                "null",
                true,
                "frequency_domain/manifest.v1.json")) {
            return FrequencyDomainStatus::artifact_error;
        }

        FrequencyDomainStatus status = ensure_directory(request.output_directory, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(frequency_domain_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(response_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(diagnostics_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_text_artifact(solver_diagnostics, diagnostics_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_owned_response_manifest(request, manifest, manifest_json, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_text_artifact(progress, progress_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        std::snprintf(manifest_path, sizeof(manifest_path), "%s", manifest);
        return FrequencyDomainStatus::ok;
    };

    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const FrequencyDomainStatus artifact_status =
        write_validation_error_artifacts(manifest_path, artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    char diagnostics_json[768]{};
    ResponseJsonWithPath<512> result_json{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"validation_error\","
        "\"complete\":false,"
        "\"validation_error\":\"%s\","
        "\"floquet_phase_loop_max_residual\":%.17g,"
        "\"floquet_tangent_frame_max_mismatch\":%.17g,"
        "\"floquet_tangent_transport_max_nonunitarity\":0.0,"
        "\"floquet_drive_max_mismatch\":%.17g,"
        "\"basis_transport_policy\":\"rejected\","
        "\"production_solver_available\":false,"
        "\"validation_fallback_used\":false,"
        "\"dense_block_real_solver\":false,"
        "\"completed_frequency_point_count\":0}",
        validation.validation_error,
        validation.max_phase_loop_residual,
        validation.max_frame_mismatch,
        validation.max_drive_mismatch);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"validation_error\","
        "\"completed_frequency_count\":0,"
        "\"written_frequency_point_artifacts\":0,"
        "\"validation_error\":\"%s\","
        "\"artifact_manifest_path\":\"%s\"}",
        validation.validation_error,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "Floquet phase-constraint validation JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::validation_error;
    result.completed_frequency_count = 0;
    result.written_frequency_point_artifacts = 0;
    assign_result_strings(
        result,
        validation.error_message,
        diagnostics_json,
        result_json,
        manifest_path);
    return result.status;
}

FrequencyDomainStatus solve_floquet_nonzero_k_unavailable(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult &result) noexcept
{
    const bool floquet_airbox_dynamic_demag =
        request.requires_floquet_airbox_dynamic_demag;
    const bool floquet_airbox_gpu_request =
        floquet_airbox_dynamic_demag &&
        request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu;
    const char *unsupported_reason = floquet_airbox_gpu_request
        ? "floquet_airbox_dynamic_demag_gpu_unsupported"
        : floquet_airbox_dynamic_demag
            ? "floquet_airbox_dynamic_demag_k_unimplemented"
            : "floquet_bloch_nonzero_k";
    const char *message = floquet_airbox_gpu_request
        ? "native FEM frequency-domain production GPU does not implement Floquet-airbox dynamic demag-k"
        : floquet_airbox_dynamic_demag
            ? "native FEM driven frequency response does not implement Floquet-airbox dynamic demag-k"
            : "native FEM driven frequency response does not implement Floquet/Bloch nonzero-k solve";
    const char *requested_magnetostatic_bc = floquet_airbox_dynamic_demag
        ? "floquet_airbox"
        : "open";
    const char *resolved_magnetostatic_bc = requested_magnetostatic_bc;
    const char *requested_execution_lane = execution_lane_to_string(request.execution_lane);
    const char *lane_classification =
        request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu
            ? "fem_gpu_production"
            : request.execution_lane == DrivenFrequencyResponseExecutionLane::production_cpu
                ? "fem_cpu_production"
                : "fem_validation_unavailable";
    const std::uint64_t delta_m_tangent_dof_count =
        request.periodic_airbox_delta_m_tangent_dof_count > 0
            ? request.periodic_airbox_delta_m_tangent_dof_count
            : request.solve_request.operator_request.tangent_dof_count;
    auto write_unavailable_artifacts = [&](
        ResponseArtifactPath &manifest_path,
        char error_message[128]) noexcept -> FrequencyDomainStatus {
        if (!has_output_directory(request.output_directory) ||
            !request.write_partial_artifacts) {
            manifest_path[0] = '\0';
            return FrequencyDomainStatus::ok;
        }

        auto paths = allocate_response_paths<8>(error_message);
        if (!paths) return FrequencyDomainStatus::artifact_error;
        auto &[frequency_domain_dir, response_dir, mesh_dir, diagnostics_dir, manifest, solver_diagnostics,
               progress, periodic_pairs] = *paths;
        if (std::snprintf(frequency_domain_dir, sizeof(frequency_domain_dir), "%s/frequency_domain", request.output_directory) < 0 ||
            std::snprintf(response_dir, sizeof(response_dir), "%s/response", request.output_directory) < 0 ||
            std::snprintf(mesh_dir, sizeof(mesh_dir), "%s/mesh", request.output_directory) < 0 ||
            std::snprintf(diagnostics_dir, sizeof(diagnostics_dir), "%s/diagnostics", response_dir) < 0 ||
            std::snprintf(manifest, sizeof(manifest), "%s/manifest.v1.json", frequency_domain_dir) < 0 ||
            std::snprintf(solver_diagnostics, sizeof(solver_diagnostics), "%s/solver.v1.json", diagnostics_dir) < 0 ||
            std::snprintf(progress, sizeof(progress), "%s/progress.v1.json", response_dir) < 0 ||
            std::snprintf(periodic_pairs, sizeof(periodic_pairs), "%s/periodic_pairs.v1.json", mesh_dir) < 0) {
            std::snprintf(error_message, 128, "failed to format Floquet unavailable artifact paths");
            return FrequencyDomainStatus::artifact_error;
        }
        if (std::strlen(frequency_domain_dir) >= sizeof(frequency_domain_dir) - 1 ||
            std::strlen(response_dir) >= sizeof(response_dir) - 1 ||
            std::strlen(mesh_dir) >= sizeof(mesh_dir) - 1 ||
            std::strlen(diagnostics_dir) >= sizeof(diagnostics_dir) - 1 ||
            std::strlen(manifest) >= sizeof(manifest) - 1 ||
            std::strlen(solver_diagnostics) >= sizeof(solver_diagnostics) - 1 ||
            std::strlen(progress) >= sizeof(progress) - 1 ||
            std::strlen(periodic_pairs) >= sizeof(periodic_pairs) - 1) {
            std::snprintf(error_message, 128, "Floquet unavailable artifact path exceeded fixed buffer");
            return FrequencyDomainStatus::artifact_error;
        }

        std::string diagnostics_json;
        std::string manifest_json;
        std::string progress_json;
        std::string periodic_pairs_json;
        const char *periodic_pairs_path_json = floquet_airbox_dynamic_demag
            ? "\"mesh/periodic_pairs.v1.json\""
            : "null";
        const char *delta_phi_flux_validation_status = floquet_airbox_dynamic_demag
            ? "not_evaluated"
            : "not_applicable";
        const char *delta_phi_flux_validation_reason = floquet_airbox_dynamic_demag
            ? unsupported_reason
            : "no_floquet_airbox_delta_phi_constraint";
        if (floquet_airbox_dynamic_demag) {
            const bool has_magnetostatic_pairs =
                request.periodic_airbox_magnetostatic_periodic_node_pair_count > 0 &&
                request.periodic_airbox_magnetostatic_periodic_node_pairs != nullptr;
            const std::uint64_t magnetostatic_pair_count = has_magnetostatic_pairs
                ? request.periodic_airbox_magnetostatic_periodic_node_pair_count
                : 0;
            if (!append_format(
                    periodic_pairs_json,
                    error_message,
                    "{\"schema_version\":\"periodic_pairs.v1\","
                    "\"source\":\"native_fem_frequency_domain_floquet_airbox_unavailable\","
                    "\"validation_status\":\"unavailable\","
                    "\"unsupported_reason\":\"%s\","
                    "\"pair_count\":%llu,"
                    "\"paired_node_count\":%llu,"
                    "\"unpaired_source_count\":0,"
                    "\"unpaired_destination_count\":0,"
                    "\"phase_convention\":\"exp_minus_i_k_dot_delta_r\","
                    "\"floquet_k_vector_rad_per_m\":[%.17g,%.17g,%.17g],"
                    "\"delta_phi_flux_validation_status\":\"%s\","
                    "\"delta_phi_flux_validation_reason\":\"%s\","
                    "\"magnetic_periodic_constraint_set_count\":%llu,"
                    "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                    "\"magnetostatic_periodic_node_pair_count\":%llu,"
                    "\"residual_diagnostics\":{\"max_translation_residual_m\":0.0,"
                    "\"delta_phi_flux_validation_status\":\"%s\"},"
                    "\"pairs\":[",
                    unsupported_reason,
                    static_cast<unsigned long long>(magnetostatic_pair_count),
                    static_cast<unsigned long long>(magnetostatic_pair_count * 2),
                    request.floquet_k_vector_rad_per_m[0],
                    request.floquet_k_vector_rad_per_m[1],
                    request.floquet_k_vector_rad_per_m[2],
                    delta_phi_flux_validation_status,
                    delta_phi_flux_validation_reason,
                    static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                    static_cast<unsigned long long>(
                        request.magnetostatic_periodic_constraint_set_count),
                    static_cast<unsigned long long>(
                        request.periodic_airbox_magnetostatic_periodic_node_pair_count),
                    delta_phi_flux_validation_status)) {
                return FrequencyDomainStatus::artifact_error;
            }
            if (has_magnetostatic_pairs) {
                for (std::uint64_t pair_index = 0;
                     pair_index < request.periodic_airbox_magnetostatic_periodic_node_pair_count;
                     ++pair_index) {
                    const std::uint64_t node_a =
                        request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2];
                    const std::uint64_t node_b =
                        request.periodic_airbox_magnetostatic_periodic_node_pairs[pair_index * 2 + 1];
                    const FrequencyDomainFloquetPeriodicPair *phase_metadata = nullptr;
                    for (std::uint64_t floquet_pair_index = 0;
                         floquet_pair_index < request.floquet_periodic_pair_count;
                         ++floquet_pair_index) {
                        const FrequencyDomainFloquetPeriodicPair &candidate =
                            request.floquet_periodic_pairs[floquet_pair_index];
                        if (candidate.node_a == node_a &&
                            candidate.node_b == node_b &&
                            candidate.has_phase &&
                            candidate.has_translation) {
                            phase_metadata = &candidate;
                            break;
                        }
                    }
                    const double phase_rad =
                        phase_metadata != nullptr ? phase_metadata->phase_rad : 0.0;
                    const double translation_x =
                        phase_metadata != nullptr ? phase_metadata->translation_m[0] : 0.0;
                    const double translation_y =
                        phase_metadata != nullptr ? phase_metadata->translation_m[1] : 0.0;
                    const double translation_z =
                        phase_metadata != nullptr ? phase_metadata->translation_m[2] : 0.0;
                    double expected_phase_rad = 0.0;
                    if (phase_metadata != nullptr) {
                        for (std::uint64_t axis = 0; axis < 3; ++axis) {
                            expected_phase_rad -=
                                request.floquet_k_vector_rad_per_m[axis] *
                                phase_metadata->translation_m[axis];
                        }
                    }
                    const double phase_residual_rad =
                        canonical_phase_residual_rad(phase_rad - expected_phase_rad);
                    if (!append_format(
                            periodic_pairs_json,
                            error_message,
                            "%s{\"pair_id\":\"floquet-airbox-delta-phi-%04llu\","
                            "\"pair_family\":\"magnetostatic_delta_phi\","
                            "\"unknown_family\":\"delta_phi\","
                            "\"source_marker\":\"delta_phi_node:%llu\","
                            "\"destination_marker\":\"delta_phi_node:%llu\","
                            "\"node_a\":%llu,"
                            "\"node_b\":%llu,"
                            "\"paired_node_count\":2,"
                            "\"unpaired_source_count\":0,"
                            "\"unpaired_destination_count\":0,"
                            "\"phase_convention\":\"exp_minus_i_k_dot_delta_r\","
                            "\"phase_metadata_status\":\"%s\","
                            "\"phase_rad\":%.17g,"
                            "\"expected_phase_rad\":%.17g,"
                            "\"phase_residual_rad\":%.17g,"
                            "\"translation_m\":[%.17g,%.17g,%.17g],"
                            "\"delta_phi_flux_validation_status\":\"%s\","
                            "\"validation_status\":\"unavailable\","
                            "\"unsupported_reason\":\"%s\"}",
                            pair_index == 0 ? "" : ",",
                            static_cast<unsigned long long>(pair_index),
                            static_cast<unsigned long long>(node_a),
                            static_cast<unsigned long long>(node_b),
                            static_cast<unsigned long long>(node_a),
                            static_cast<unsigned long long>(node_b),
                            phase_metadata != nullptr ? "available" : "missing",
                            phase_rad,
                            expected_phase_rad,
                            phase_residual_rad,
                            translation_x,
                            translation_y,
                            translation_z,
                            delta_phi_flux_validation_status,
                            unsupported_reason)) {
                        return FrequencyDomainStatus::artifact_error;
                    }
                }
            }
            periodic_pairs_json += "]}";
        }
        if (!append_format(
                diagnostics_json,
                error_message,
                "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
                "\"solver_engine\":\"native_fem_mfem_driven_response\","
                "\"status\":\"unavailable\","
                "\"complete\":false,"
                "\"unsupported_reason\":\"%s\","
                "\"requested_execution_lane\":\"%s\","
                "\"resolved_execution_lane\":\"unavailable\","
                "\"lane_classification\":\"%s\","
                "\"requested_spin_wave_bc\":\"floquet\","
                "\"resolved_spin_wave_bc\":\"floquet\","
                "\"requested_magnetostatic_bc\":\"%s\","
                "\"resolved_magnetostatic_bc\":\"%s\","
                "\"phase_convention\":\"exp_minus_i_k_dot_delta_r\","
                "\"floquet_k_vector_rad_per_m\":[%.17g,%.17g,%.17g],"
                "\"floquet_periodic_pair_count\":%llu,"
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu,"
                "\"delta_phi_flux_validation_status\":\"%s\","
                "\"delta_phi_flux_validation_reason\":\"%s\","
                "\"dynamic_demag_k_available\":false,"
                "\"production_solver_available\":false,"
                "\"validation_fallback_used\":false,"
                "\"dense_block_real_solver\":false,"
                "\"periodic_airbox_coupled_block_solver\":false,"
                "\"mfem_coupled_block_assembly\":false,"
                "\"completed_frequency_point_count\":0,"
                "\"written_frequency_point_artifacts\":0}",
                unsupported_reason,
                requested_execution_lane,
                lane_classification,
                requested_magnetostatic_bc,
                resolved_magnetostatic_bc,
                request.floquet_k_vector_rad_per_m[0],
                request.floquet_k_vector_rad_per_m[1],
                request.floquet_k_vector_rad_per_m[2],
                static_cast<unsigned long long>(request.floquet_periodic_pair_count),
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(request.periodic_airbox_delta_phi_dof_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count),
                delta_phi_flux_validation_status,
                delta_phi_flux_validation_reason) ||
            !append_format(
                manifest_json,
                error_message,
                "{\"schema_version\":\"frequency_domain_manifest.v1\","
                "\"analysis_family\":\"magnetic_frequency_domain\","
                "\"study_product\":\"driven_response\","
                "\"revision\":\"floquet-nonzero-k-unavailable-v1\","
                "\"created_at\":\"1970-01-01T00:00:00Z\","
                "\"session_id\":\"native-validation\","
                "\"run_id\":\"native-validation\","
                "\"stage_id\":\"frequency-response-floquet-unavailable\","
                "\"stage_kind\":\"frequency_response\","
                "\"status\":\"unavailable\","
                "\"complete\":false,"
                "\"unsupported_reason\":\"%s\","
                "\"requested_execution\":{\"solve_equation\":\"(i omega B - L) q = f\","
                "\"solve_kind\":\"direct_harmonic_response\","
                "\"study_kind\":\"frequency_response\","
                "\"frequency_count\":%llu,"
                "\"write_response_fields\":%s},"
                "\"resolved_execution\":{\"backend_engine_id\":\"native_fem_mfem\","
                "\"engine\":\"native_fem_mfem_frequency_domain\","
                "\"native_backend\":\"native_mfem_unavailable\","
                "\"reference_or_production\":\"production\","
                "\"solver_library\":\"unavailable\","
                "\"solver_model\":\"production_unavailable\","
                "\"solve_kind\":\"direct_harmonic_response\","
                "\"solver_kind\":\"production_unavailable\","
                "\"requested_execution_lane\":\"%s\","
                "\"resolved_execution_lane\":\"unavailable\","
                "\"lane_classification\":\"%s\","
                "\"production_solver\":true},"
                "\"physics\":{\"spin_wave_bc\":{\"kind\":\"floquet\"},"
                "\"periodic_or_floquet\":true,"
                "\"requested_spin_wave_bc\":\"floquet\","
                "\"resolved_spin_wave_bc\":\"floquet\","
                "\"requested_magnetostatic_bc\":\"%s\","
                "\"resolved_magnetostatic_bc\":\"%s\","
                "\"phase_convention\":\"exp_minus_i_k_dot_delta_r\","
                "\"floquet_k_vector_rad_per_m\":[%.17g,%.17g,%.17g],"
                "\"floquet_periodic_pair_count\":%llu,"
                "\"magnetic_periodic_constraint_set_count\":%llu,"
                "\"magnetostatic_periodic_constraint_set_count\":%llu,"
                "\"delta_m_tangent_dof_count\":%llu,"
                "\"delta_phi_dof_count\":%llu,"
                "\"magnetostatic_periodic_node_pair_count\":%llu,"
                "\"delta_phi_flux_validation_status\":\"%s\","
                "\"delta_phi_flux_validation_reason\":\"%s\"},"
                "\"artifacts\":{\"response_diagnostics_v1_path\":\"response/diagnostics/solver.v1.json\","
                "\"solver_diagnostics_path\":\"response/diagnostics/solver.v1.json\","
                "\"response_progress_v1_path\":\"response/progress.v1.json\","
                "\"periodic_pairs_v1_path\":%s,"
                "\"frequency_point_paths\":[]},"
                "\"diagnostics\":{\"requested_frequency_count\":%llu,"
                "\"requested_execution_lane\":\"%s\","
                "\"resolved_execution_lane\":\"unavailable\","
                "\"lane_classification\":\"%s\","
                "\"unsupported_reason\":\"%s\","
                "\"floquet_k_vector_rad_per_m\":[%.17g,%.17g,%.17g],"
                "\"floquet_periodic_pair_count\":%llu,"
                "\"validation_fallback_used\":false,"
                "\"periodic_airbox_coupled_block_solver\":false,"
                "\"mfem_coupled_block_assembly\":false,"
                "\"completed_frequency_point_count\":0,"
                "\"written_frequency_point_artifacts\":0,"
                "\"delta_phi_flux_validation_status\":\"%s\","
                "\"delta_phi_flux_validation_reason\":\"%s\"},"
                "\"capabilities\":{\"production_solver_available\":false,"
                "\"production_native_solver_available\":false,"
                "\"validation_artifact\":false,"
                "\"validation_fallback_used\":false,"
                "\"dynamic_demag_k_available\":false,"
                "\"floquet_response_available\":false}}",
                unsupported_reason,
                static_cast<unsigned long long>(request.solve_request.frequency_count),
                request.solve_request.write_response_fields ? "true" : "false",
                requested_execution_lane,
                lane_classification,
                requested_magnetostatic_bc,
                resolved_magnetostatic_bc,
                request.floquet_k_vector_rad_per_m[0],
                request.floquet_k_vector_rad_per_m[1],
                request.floquet_k_vector_rad_per_m[2],
                static_cast<unsigned long long>(request.floquet_periodic_pair_count),
                static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
                static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
                static_cast<unsigned long long>(delta_m_tangent_dof_count),
                static_cast<unsigned long long>(request.periodic_airbox_delta_phi_dof_count),
                static_cast<unsigned long long>(
                    request.periodic_airbox_magnetostatic_periodic_node_pair_count),
                delta_phi_flux_validation_status,
                delta_phi_flux_validation_reason,
                periodic_pairs_path_json,
                static_cast<unsigned long long>(request.solve_request.frequency_count),
                requested_execution_lane,
                lane_classification,
                unsupported_reason,
                request.floquet_k_vector_rad_per_m[0],
                request.floquet_k_vector_rad_per_m[1],
                request.floquet_k_vector_rad_per_m[2],
                static_cast<unsigned long long>(request.floquet_periodic_pair_count),
                delta_phi_flux_validation_status,
                delta_phi_flux_validation_reason) ||
            !append_sweep_progress_artifact_json(
                progress_json,
                error_message,
                "unavailable",
                false,
                "unavailable",
                request.solve_request.frequency_count,
                0,
                0,
                "null",
                true,
                "frequency_domain/manifest.v1.json")) {
            return FrequencyDomainStatus::artifact_error;
        }

        FrequencyDomainStatus status = ensure_directory(request.output_directory, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(frequency_domain_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = ensure_directory(response_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (floquet_airbox_dynamic_demag) {
            status = ensure_directory(mesh_dir, error_message);
            if (status != FrequencyDomainStatus::ok) {
                return status;
            }
        }
        status = ensure_directory(diagnostics_dir, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        if (floquet_airbox_dynamic_demag) {
            if (!annotate_periodic_pairs_artifact_hash(periodic_pairs_json, error_message)) {
                return FrequencyDomainStatus::artifact_error;
            }
            status = write_text_artifact(periodic_pairs, periodic_pairs_json.c_str(), error_message);
            if (status != FrequencyDomainStatus::ok) {
                return status;
            }
        }
        status = write_text_artifact(solver_diagnostics, diagnostics_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_owned_response_manifest(request, manifest, manifest_json, error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        status = write_text_artifact(progress, progress_json.c_str(), error_message);
        if (status != FrequencyDomainStatus::ok) {
            return status;
        }
        std::snprintf(manifest_path, sizeof(manifest_path), "%s", manifest);
        return FrequencyDomainStatus::ok;
    };

    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const FrequencyDomainStatus artifact_status =
        write_unavailable_artifacts(manifest_path, artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        result.status = artifact_status;
        assign_result_strings(
            result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    const char *result_delta_phi_flux_validation_status = floquet_airbox_dynamic_demag
        ? "not_evaluated"
        : "not_applicable";
    const char *result_delta_phi_flux_validation_reason = floquet_airbox_dynamic_demag
        ? unsupported_reason
        : "no_floquet_airbox_delta_phi_constraint";
    char diagnostics_json[2048]{};
    ResponseJsonWithPath<1024> result_json{};
    const int diagnostics_written = std::snprintf(
        diagnostics_json,
        sizeof(diagnostics_json),
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"solver_engine\":\"native_fem_mfem_driven_response\","
        "\"status\":\"unavailable\","
        "\"complete\":false,"
        "\"unsupported_reason\":\"%s\","
        "\"requested_execution_lane\":\"%s\","
        "\"resolved_execution_lane\":\"unavailable\","
        "\"lane_classification\":\"%s\","
        "\"requested_magnetostatic_bc\":\"%s\","
        "\"resolved_magnetostatic_bc\":\"%s\","
        "\"floquet_k_vector_rad_per_m\":[%.17g,%.17g,%.17g],"
        "\"magnetic_periodic_constraint_set_count\":%llu,"
        "\"magnetostatic_periodic_constraint_set_count\":%llu,"
        "\"delta_m_tangent_dof_count\":%llu,"
        "\"delta_phi_dof_count\":%llu,"
        "\"magnetostatic_periodic_node_pair_count\":%llu,"
        "\"delta_phi_flux_validation_status\":\"%s\","
        "\"delta_phi_flux_validation_reason\":\"%s\","
        "\"dynamic_demag_k_available\":false,"
        "\"production_solver_available\":false,"
        "\"validation_fallback_used\":false,"
        "\"dense_block_real_solver\":false,"
        "\"periodic_airbox_coupled_block_solver\":false,"
        "\"mfem_coupled_block_assembly\":false,"
        "\"completed_frequency_point_count\":0}",
        unsupported_reason,
        requested_execution_lane,
        lane_classification,
        requested_magnetostatic_bc,
        resolved_magnetostatic_bc,
        request.floquet_k_vector_rad_per_m[0],
        request.floquet_k_vector_rad_per_m[1],
        request.floquet_k_vector_rad_per_m[2],
        static_cast<unsigned long long>(request.magnetic_periodic_constraint_set_count),
        static_cast<unsigned long long>(request.magnetostatic_periodic_constraint_set_count),
        static_cast<unsigned long long>(delta_m_tangent_dof_count),
        static_cast<unsigned long long>(request.periodic_airbox_delta_phi_dof_count),
        static_cast<unsigned long long>(
            request.periodic_airbox_magnetostatic_periodic_node_pair_count),
        result_delta_phi_flux_validation_status,
        result_delta_phi_flux_validation_reason);
    const int result_written = std::snprintf(
        result_json,
        sizeof(result_json),
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"unavailable\","
        "\"completed_frequency_count\":0,"
        "\"written_frequency_point_artifacts\":0,"
        "\"unsupported_reason\":\"%s\","
        "\"artifact_manifest_path\":\"%s\"}",
        unsupported_reason,
        escape_json_string(manifest_path).c_str());
    if (diagnostics_written < 0 ||
        result_written < 0 ||
        static_cast<std::size_t>(diagnostics_written) >= sizeof(diagnostics_json) ||
        static_cast<std::size_t>(result_written) >= sizeof(result_json)) {
        result.status = FrequencyDomainStatus::artifact_error;
        assign_result_strings(
            result,
            "Floquet unsupported result JSON exceeded fixed buffer",
            status_diagnostics_json(FrequencyDomainStatus::artifact_error),
            status_result_json(FrequencyDomainStatus::artifact_error),
            "");
        return result.status;
    }

    result.status = FrequencyDomainStatus::unavailable;
    result.completed_frequency_count = 0;
    result.written_frequency_point_artifacts = 0;
    assign_result_strings(result, message, diagnostics_json, result_json, manifest_path);
    return result.status;
}

} // namespace

FrequencyDomainStatus solve_driven_frequency_response(
    const DrivenFrequencyResponseSolveRequest &request,
    DrivenFrequencyResponseSolveResult *out_result) noexcept
{
    return solve_driven_frequency_response_with_projection(request, out_result, nullptr);
}

FrequencyDomainStatus solve_driven_frequency_response_with_projection(
    const DrivenFrequencyResponseSolveRequest &incoming_request,
    DrivenFrequencyResponseSolveResult *out_result,
    const AppliedFieldProjection *projection) noexcept
{
    return solve_driven_frequency_response_with_transfer(
        incoming_request, out_result, projection, nullptr);
}

FrequencyDomainStatus solve_driven_frequency_response_with_transfer(
    const DrivenFrequencyResponseSolveRequest &incoming_request,
    DrivenFrequencyResponseSolveResult *out_result,
    const AppliedFieldProjection *projection,
    const BernsteinTangentTransfer *transfer,
    const BernsteinPoissonBlocks *poisson,
    std::uint64_t preconditioner_workspace_bytes) noexcept
{
    if (out_result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }

    *out_result = DrivenFrequencyResponseSolveResult{};
    char header_error[128]{};
    if (!validate_driven_response_request_header(incoming_request, header_error)) {
        out_result->status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            *out_result, header_error,
            status_diagnostics_json(out_result->status),
            status_result_json(out_result->status), "");
        return out_result->status;
    }
    static_assert(std::is_trivially_copyable<DrivenFrequencyResponseSolveRequest>::value,
                  "versioned native request must be trivially copyable");
    static_assert(std::is_standard_layout<DrivenFrequencyResponseSolveRequest>::value,
                  "versioned native request must have a stable prefix");
    DrivenFrequencyResponseSolveRequest request{};
    const std::size_t copy_size =
        incoming_request.abi_version == kDrivenFrequencyResponseSolveRequestAbiVersion
        ? sizeof(request)
        : (incoming_request.abi_version == 14u
               ? offsetof(DrivenFrequencyResponseSolveRequest, linearization_physics)
               : (incoming_request.abi_version == 13u
                      ? offsetof(DrivenFrequencyResponseSolveRequest, gpu_direct_policy)
                      : offsetof(DrivenFrequencyResponseSolveRequest, artifact_identity)));
    std::memcpy(&request, &incoming_request, copy_size);
    // Legacy prefixes never carry trailing fields, even when supplied in a new buffer.
    if (incoming_request.abi_version < 13u) {
        request.artifact_identity = nullptr;
    }
    if (incoming_request.abi_version < 14u) {
        request.gpu_direct_policy = DrivenFrequencyResponseGpuDirectPolicy::Auto;
        request.demag_sparse_blocks = nullptr;
    }
    if (incoming_request.abi_version < kDrivenFrequencyResponseSolveRequestAbiVersion) {
        request.linearization_physics = nullptr;
    }
    out_result->total_frequency_count = request.solve_request.frequency_count;

    // Codes 6-9 are explicit versioned selections. Do not silently dispatch a
    // GPU, validation, periodic solver or an environmental preconditioner.
    const std::uint32_t encoded = (request.reserved_contract_flags &
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK) >>
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
    const bool coupled = encoded == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON ||
        encoded == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS ||
        encoded == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32;
    const bool two_level = coupled ||
        encoded == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL;
    if (coupled != (poisson != nullptr) || coupled != (preconditioner_workspace_bytes != 0) ||
        preconditioner_workspace_bytes > (64ull << 30) ||
        (coupled && !request.mfem_validation_problem.descriptor.demag_enabled) ||
        two_level != (transfer != nullptr) ||
        (two_level && (!projection || !projection->calibrated ||
            request.execution_lane != DrivenFrequencyResponseExecutionLane::production_cpu ||
            request.solve_request.operator_request.strict_gpu ||
            request.solve_request.operator_request.boundary_kind != FrequencyDomainBoundaryKind::open_boundary ||
            request.solve_request.frequency_count != 1 || request.tiny_validation_problem.enabled ||
            !request.mfem_validation_problem.enabled || !request.linearization_physics ||
            request.mfem_validation_problem.static_periodic_node_pair_count ||
            request.mfem_validation_problem.descriptor.dmi_enabled ||
            request.mfem_validation_problem.descriptor.uniaxial_anisotropy_enabled ||
            !request.mfem_validation_problem.descriptor.zeeman_enabled ||
            !request.mfem_validation_problem.descriptor.exchange_enabled ||
            request.has_floquet_k_vector || request.floquet_periodic_pair_count ||
            request.requires_periodic_airbox_dynamic_demag ||
            request.requires_floquet_airbox_dynamic_demag || request.demag_sparse_blocks ||
            request.magnetic_periodic_constraint_set_count ||
            request.magnetostatic_periodic_constraint_set_count ||
            request.periodic_airbox_coupled_block_problem.enabled))) {
        out_result->status = FrequencyDomainStatus::validation_error;
        assign_result_strings(*out_result,
            coupled ? "bernstein_poisson requires the matching open P2/Q2 CPU transfer and Poisson blocks, fallback=none"
                    : "bernstein_two_level requires one open P2/Q2 MFEM CPU point and its transfer, fallback=none",
            status_diagnostics_json(out_result->status), status_result_json(out_result->status), "");
        return out_result->status;
    }

    DrivenFrequencyResponseRequest validation_request = request.solve_request;
    validation_request.phase_convention = request.phase_convention;
    FrequencyDomainSolveRequestDiagnostics request_diagnostics{};
    const FrequencyDomainStatus validation_status =
        validate_driven_frequency_response_request(validation_request, &request_diagnostics);
    if (validation_status != FrequencyDomainStatus::ok) {
        out_result->status = validation_status;
        assign_result_strings(
            *out_result,
            request_diagnostics.error_message,
            status_diagnostics_json(validation_status),
            status_result_json(validation_status),
            "");
        return out_result->status;
    }
    if (request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu &&
        request.solve_request.operator_request.strict_gpu &&
        production_gpu_frequency_response_uses_hybrid_cpu_poisson(&request)) {
        return solve_mfem_production_gpu_unavailable(
            request,
            *out_result,
            "strict_gpu_rejects_hybrid_cpu_poisson",
            "strict FEM GPU frequency response rejects hybrid_cpu_poisson compatibility mode; fallback=none");
    }

    char solve_contract_error[128]{};
    if (!validate_driven_response_solve_contract(request, solve_contract_error)) {
        out_result->status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            *out_result,
            solve_contract_error,
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return out_result->status;
    }

    char floquet_phase_error[128]{};
    if (!validate_driven_response_floquet_phase_metadata(
            request,
            floquet_phase_error)) {
        out_result->status = FrequencyDomainStatus::validation_error;
        assign_result_strings(
            *out_result,
            floquet_phase_error,
            status_diagnostics_json(FrequencyDomainStatus::validation_error),
            status_result_json(FrequencyDomainStatus::validation_error),
            "");
        return out_result->status;
    }

    FloquetPhaseConstraintValidation floquet_constraint_validation{};
    if (!validate_driven_response_floquet_phase_constraints(
            request,
            floquet_constraint_validation)) {
        return solve_floquet_phase_constraint_validation_error(
            request,
            floquet_constraint_validation,
            *out_result);
    }

    const bool nonzero_floquet_request =
        driven_response_request_has_nonzero_floquet_metadata(request);
    const bool floquet_airbox_coupled_block =
        nonzero_floquet_request &&
        request.requires_floquet_airbox_dynamic_demag &&
        request.periodic_airbox_coupled_block_problem.enabled;
    if (nonzero_floquet_request &&
        !can_solve_floquet_projected_no_demag_response(request) &&
        !floquet_airbox_coupled_block) {
        return solve_floquet_nonzero_k_unavailable(request, *out_result);
    }

    DrivenFrequencyResponseSolveRequest execution_request = request;
    std::vector<std::uint64_t> gamma_static_periodic_node_pairs;
    const bool gamma_floquet_request =
        !nonzero_floquet_request &&
        request.floquet_periodic_pair_count > 0 &&
        request.floquet_periodic_pairs != nullptr;
    if (gamma_floquet_request) {
        gamma_static_periodic_node_pairs.reserve(
            static_cast<std::size_t>(request.floquet_periodic_pair_count * 2));
        for (std::uint64_t pair_index = 0;
             pair_index < request.floquet_periodic_pair_count;
             ++pair_index) {
            const FrequencyDomainFloquetPeriodicPair &pair =
                request.floquet_periodic_pairs[pair_index];
            gamma_static_periodic_node_pairs.push_back(pair.node_a);
            gamma_static_periodic_node_pairs.push_back(pair.node_b);
        }
        if (execution_request.mfem_validation_problem.static_periodic_node_pair_count == 0 ||
            execution_request.mfem_validation_problem.static_periodic_node_pairs == nullptr) {
            execution_request.mfem_validation_problem.static_periodic_node_pairs =
                gamma_static_periodic_node_pairs.data();
            execution_request.mfem_validation_problem.static_periodic_node_pair_count =
                request.floquet_periodic_pair_count;
        }
        execution_request.has_floquet_k_vector = false;
        execution_request.floquet_k_vector_rad_per_m[0] = 0.0;
        execution_request.floquet_k_vector_rad_per_m[1] = 0.0;
        execution_request.floquet_k_vector_rad_per_m[2] = 0.0;
        execution_request.floquet_periodic_pairs = nullptr;
        execution_request.floquet_periodic_pair_count = 0;
    }

    if (execution_request.requires_floquet_airbox_dynamic_demag) {
        if (execution_request.magnetic_periodic_constraint_set_count == 0 ||
            execution_request.magnetostatic_periodic_constraint_set_count == 0) {
            return solve_periodic_airbox_missing_constraint_sets(execution_request, *out_result);
        }
        if (execution_request.periodic_airbox_delta_phi_dof_count == 0) {
            return solve_periodic_airbox_missing_delta_phi_dofs(execution_request, *out_result);
        }
        if (execution_request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu &&
            execution_request.periodic_airbox_coupled_block_problem.enabled) {
            const DrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem &coupled_block =
                execution_request.periodic_airbox_coupled_block_problem;
            const bool has_dense_coupled_block =
                coupled_block.stiffness_matrix_row_major != nullptr &&
                coupled_block.mass_matrix_row_major != nullptr;
            const bool has_matrix_free_coupled_block =
                (coupled_block.apply_stiffness != nullptr &&
                 coupled_block.apply_mass != nullptr) ||
                (coupled_block.apply_complex_stiffness != nullptr &&
                 coupled_block.apply_complex_mass != nullptr);
            if (has_dense_coupled_block && !has_matrix_free_coupled_block) {
                return solve_mfem_production_gpu_unavailable(
                    execution_request,
                    *out_result,
                    "floquet_airbox_explicit_cpu_coupled_block_gpu_unsupported",
                    "native FEM frequency-domain production GPU Floquet-airbox demag requires a GPU matrix-free coupled-block provider, not an explicit CPU dense coupled-block payload");
            }
        }
        if (execution_request.periodic_airbox_magnetostatic_periodic_node_pair_count == 0 ||
            execution_request.periodic_airbox_magnetostatic_periodic_node_pairs == nullptr) {
            return solve_periodic_airbox_missing_magnetostatic_periodic_node_pairs(
                execution_request,
                *out_result);
        }
        if (has_periodic_node_pair_out_of_range(
                execution_request.periodic_airbox_magnetostatic_periodic_node_pairs,
                execution_request.periodic_airbox_magnetostatic_periodic_node_pair_count,
                execution_request.periodic_airbox_delta_phi_dof_count)) {
            return solve_periodic_airbox_magnetostatic_periodic_node_pair_out_of_range(
                execution_request,
                *out_result);
        }
        if (has_degenerate_periodic_node_pair(
                execution_request.periodic_airbox_magnetostatic_periodic_node_pairs,
                execution_request.periodic_airbox_magnetostatic_periodic_node_pair_count)) {
            return solve_periodic_airbox_degenerate_magnetostatic_periodic_node_pair(
                execution_request,
                *out_result);
        }
        if (has_mfem_demag_tangent_operator(execution_request.mfem_validation_problem) &&
            execution_request.mfem_validation_problem.apply_demag_tangent_with_potential != nullptr) {
            return solve_periodic_airbox_dynamic_demag_mfem_phi_consistency_schur(
                execution_request,
                *out_result);
        }
        if (execution_request.periodic_airbox_coupled_block_problem.enabled) {
            const DrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem &coupled_block =
                execution_request.periodic_airbox_coupled_block_problem;
            const bool has_dense_coupled_block =
                coupled_block.stiffness_matrix_row_major != nullptr &&
                coupled_block.mass_matrix_row_major != nullptr;
            const bool has_matrix_free_coupled_block =
                (coupled_block.apply_stiffness != nullptr &&
                 coupled_block.apply_mass != nullptr) ||
                (coupled_block.apply_complex_stiffness != nullptr &&
                 coupled_block.apply_complex_mass != nullptr);
            if (execution_request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu) {
                if (execution_request.gpu_direct_policy ==
                    DrivenFrequencyResponseGpuDirectPolicy::Required) {
                    return solve_mfem_production_gpu_unavailable(
                        execution_request,
                        *out_result,
                        "nonzero_k_floquet_unsupported",
                        "GPU cuDSS driven-response direct solver does not support nonzero-k Floquet boundaries");
                }
                if (has_dense_coupled_block && !has_matrix_free_coupled_block) {
                    return solve_mfem_production_gpu_unavailable(
                        execution_request,
                        *out_result,
                        "floquet_airbox_explicit_cpu_coupled_block_gpu_unsupported",
                        "native FEM frequency-domain production GPU Floquet-airbox demag requires a GPU matrix-free coupled-block provider, not an explicit CPU dense coupled-block payload");
                }
#if !FULLMAG_HAS_CUDA_RUNTIME
                return solve_mfem_production_gpu_unavailable(
                    execution_request,
                    *out_result,
                    "production_gpu_requires_cuda_runtime",
                    "native FEM frequency-domain production GPU requires CUDA runtime");
#endif
            }
            return solve_periodic_airbox_dynamic_demag_coupled_block(execution_request, *out_result);
        }
        return solve_floquet_nonzero_k_unavailable(execution_request, *out_result);
    }

    if (execution_request.requires_periodic_airbox_dynamic_demag) {
        if (execution_request.magnetic_periodic_constraint_set_count == 0 ||
            execution_request.magnetostatic_periodic_constraint_set_count == 0) {
            return solve_periodic_airbox_missing_constraint_sets(execution_request, *out_result);
        }
        if (execution_request.periodic_airbox_delta_phi_dof_count == 0) {
            return solve_periodic_airbox_missing_delta_phi_dofs(execution_request, *out_result);
        }
        if (execution_request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu &&
            execution_request.periodic_airbox_coupled_block_problem.enabled) {
            const DrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem &coupled_block =
                execution_request.periodic_airbox_coupled_block_problem;
            const bool has_dense_coupled_block =
                coupled_block.stiffness_matrix_row_major != nullptr &&
                coupled_block.mass_matrix_row_major != nullptr;
            const bool has_matrix_free_coupled_block =
                (coupled_block.apply_stiffness != nullptr &&
                 coupled_block.apply_mass != nullptr) ||
                (coupled_block.apply_complex_stiffness != nullptr &&
                 coupled_block.apply_complex_mass != nullptr);
            if (has_dense_coupled_block && !has_matrix_free_coupled_block) {
                return solve_mfem_production_gpu_unavailable(
                    execution_request,
                    *out_result,
                    "periodic_airbox_explicit_cpu_coupled_block_gpu_unsupported",
                    "native FEM frequency-domain production GPU periodic-airbox demag requires a GPU matrix-free coupled-block provider, not an explicit CPU dense coupled-block payload");
            }
        }
        if (execution_request.periodic_airbox_magnetostatic_periodic_node_pair_count == 0 ||
            execution_request.periodic_airbox_magnetostatic_periodic_node_pairs == nullptr) {
            return solve_periodic_airbox_missing_magnetostatic_periodic_node_pairs(
                execution_request,
                *out_result);
        }
        if (has_periodic_node_pair_out_of_range(
                execution_request.periodic_airbox_magnetostatic_periodic_node_pairs,
                execution_request.periodic_airbox_magnetostatic_periodic_node_pair_count,
                execution_request.periodic_airbox_delta_phi_dof_count)) {
            return solve_periodic_airbox_magnetostatic_periodic_node_pair_out_of_range(
                execution_request,
                *out_result);
        }
        if (has_degenerate_periodic_node_pair(
                execution_request.periodic_airbox_magnetostatic_periodic_node_pairs,
                execution_request.periodic_airbox_magnetostatic_periodic_node_pair_count)) {
            return solve_periodic_airbox_degenerate_magnetostatic_periodic_node_pair(
                execution_request,
                *out_result);
        }
        if (execution_request.periodic_airbox_coupled_block_problem.enabled) {
            const DrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem &coupled_block =
                execution_request.periodic_airbox_coupled_block_problem;
            const bool has_dense_coupled_block =
                coupled_block.stiffness_matrix_row_major != nullptr &&
                coupled_block.mass_matrix_row_major != nullptr;
            const bool has_matrix_free_coupled_block =
                (coupled_block.apply_stiffness != nullptr &&
                 coupled_block.apply_mass != nullptr) ||
                (coupled_block.apply_complex_stiffness != nullptr &&
                 coupled_block.apply_complex_mass != nullptr);
            if (execution_request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu) {
                if (execution_request.gpu_direct_policy ==
                    DrivenFrequencyResponseGpuDirectPolicy::Required) {
                    return solve_mfem_production_gpu_unavailable(
                        execution_request,
                        *out_result,
                        "periodic_airbox_coupled_block_cudss_unsupported",
                        "GPU cuDSS driven-response direct solver requires exported sparse Poisson blocks instead of a coupled-block callback payload");
                }
                if (has_dense_coupled_block && !has_matrix_free_coupled_block) {
                    return solve_mfem_production_gpu_unavailable(
                        execution_request,
                        *out_result,
                        "periodic_airbox_explicit_cpu_coupled_block_gpu_unsupported",
                        "native FEM frequency-domain production GPU periodic-airbox demag requires a GPU matrix-free coupled-block provider, not an explicit CPU dense coupled-block payload");
                }
#if !FULLMAG_HAS_CUDA_RUNTIME
                return solve_mfem_production_gpu_unavailable(
                    execution_request,
                    *out_result,
                    "production_gpu_requires_cuda_runtime",
                    "native FEM frequency-domain production GPU requires CUDA runtime");
#endif
            }
            return solve_periodic_airbox_dynamic_demag_coupled_block(execution_request, *out_result);
        }
        if (execution_request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu &&
            execution_request.demag_sparse_blocks != nullptr) {
            return solve_periodic_airbox_dynamic_demag_mfem_phi_consistency_schur(
                execution_request,
                *out_result);
        }
        if (has_mfem_demag_tangent_operator(execution_request.mfem_validation_problem) &&
            execution_request.mfem_validation_problem.apply_demag_tangent_with_potential == nullptr) {
            return solve_periodic_airbox_validation_error(
                execution_request,
                *out_result,
                "periodic_airbox_missing_demag_tangent_potential_provider",
                "periodic-airbox dynamic demag provider artifacts require a demag tangent-with-potential callback",
                "not_evaluated",
                0.0);
        }
        if (has_mfem_demag_tangent_operator(execution_request.mfem_validation_problem)) {
            return solve_periodic_airbox_dynamic_demag_mfem_phi_consistency_schur(
                execution_request,
                *out_result);
        }
        return solve_periodic_airbox_dynamic_demag_unavailable(execution_request, *out_result);
    }

    if (execution_request.cancel_requested != nullptr &&
        execution_request.cancel_requested(execution_request.cancel_user_data)) {
        out_result->status = FrequencyDomainStatus::interrupted;
        assign_result_strings(
            *out_result,
            "frequency response solve was interrupted before the first frequency point",
            status_diagnostics_json(FrequencyDomainStatus::interrupted),
            status_result_json(FrequencyDomainStatus::interrupted),
            "");
        return out_result->status;
    }

    if (execution_request.execution_lane == DrivenFrequencyResponseExecutionLane::production_cpu) {
        return solve_mfem_production_cpu_problem(execution_request, *out_result, projection, transfer,
                                                     poisson, preconditioner_workspace_bytes);
    }

    if (execution_request.execution_lane == DrivenFrequencyResponseExecutionLane::production_gpu) {
        return solve_mfem_production_gpu_problem(execution_request, *out_result);
    }

    if (execution_request.mfem_validation_problem.enabled) {
        return solve_mfem_validation_problem(execution_request, *out_result);
    }

    if (execution_request.tiny_validation_problem.enabled) {
        return solve_tiny_validation_problem(execution_request, *out_result);
    }

    constexpr const char *unavailable_reason =
        "native FEM driven frequency-response request did not include a supported solver payload";
    ResponseArtifactPath manifest_path{};
    char artifact_error[128]{};
    const FrequencyDomainStatus artifact_status = write_unavailable_response_artifacts(
        execution_request,
        unavailable_reason,
        nullptr,
        manifest_path,
        artifact_error);
    if (artifact_status != FrequencyDomainStatus::ok) {
        out_result->status = artifact_status;
        assign_result_strings(
            *out_result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return out_result->status;
    }

    ResponseJsonWithPath<384> result_json{};
    const FrequencyDomainStatus result_json_status = format_unavailable_result_json(
        manifest_path,
        result_json,
        artifact_error);
    if (result_json_status != FrequencyDomainStatus::ok) {
        out_result->status = result_json_status;
        assign_result_strings(
            *out_result,
            artifact_error,
            status_diagnostics_json(FrequencyDomainStatus::unavailable),
            status_result_json(FrequencyDomainStatus::unavailable),
            "");
        return out_result->status;
    }

    out_result->status = FrequencyDomainStatus::unavailable;
    assign_result_strings(
        *out_result,
        unavailable_reason,
        status_diagnostics_json(FrequencyDomainStatus::unavailable),
        result_json,
        manifest_path);
    return out_result->status;
}

void release_driven_frequency_response_result(
    DrivenFrequencyResponseSolveResult *result) noexcept
{
    if (result == nullptr) {
        return;
    }
    delete[] result->error_message;
    delete[] result->diagnostics_json;
    delete[] result->result_json;
    delete[] result->artifact_manifest_path;
    *result = DrivenFrequencyResponseSolveResult{};
    result->error_message = nullptr;
    result->diagnostics_json = nullptr;
    result->result_json = nullptr;
    result->artifact_manifest_path = nullptr;
}

} // namespace fullmag::fem::frequency_domain
