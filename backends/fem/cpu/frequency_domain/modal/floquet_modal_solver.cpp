#include "cpu/frequency_domain/modal/floquet_modal_solver.hpp"
#include "cpu/frequency_domain/modal/bdmm_continuation.hpp"
#include "cpu/frequency_domain/floquet_k_classification.hpp"
#include "core/petsc_slepc_runtime.hpp"
#include "cpu/frequency_domain/modal_krylov_tuning.hpp"
#include "cpu/frequency_domain/mode_deduplication.hpp"
#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <new>
#include <type_traits>
#include <vector>

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

#if FULLMAG_FEM_WITH_SLEPC
#include <petscksp.h>
#include <slepceps.h>
#include "cpu/frequency_domain/modal_augmented_shift_solver.hpp"
#include "cpu/frequency_domain/modal_poisson_lu.hpp"
#include "cpu/frequency_domain/modal/shifted_ksp_true_convergence.hpp"
#include "cpu/frequency_domain/modal/shifted_ksp_certified_recovery.hpp"
#endif

namespace fullmag::fem::frequency_domain {
namespace {
thread_local FloquetPhiBackingStorageTestHarness *active_phi_backing_storage_test_harness = nullptr;

#if FULLMAG_FEM_WITH_SLEPC
// Public PETSc v3.24.6 getters only; no row/array leases or factor setup.
// This opt-in observes input matrices, not LU factors or scientific invariance.
bool floquet_factor_matrix_snapshot_requested() noexcept
{
    const char *enabled = std::getenv("FULLMAG_FLOQUET_FACTOR_MATRIX_SNAPSHOT");
    const char *dense = std::getenv("FULLMAG_FLOQUET_DENSE_ORACLE");
    const char *action = std::getenv("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC");
    return enabled != nullptr && std::strcmp(enabled, "1") == 0 &&
        ((dense != nullptr && std::strcmp(dense, "1") == 0) ||
         (action != nullptr && std::strcmp(action, "1") == 0));
}

bool emit_floquet_factor_matrix_snapshot(
    const char *phase, Mat matrix, std::uint64_t attempt_scope_id,
    std::int64_t callback_ordinal = 0, PetscObjectId copy_origin_id = 0,
    PetscErrorCode copy_origin_error = PETSC_ERR_ARG_WRONGSTATE,
    bool copy_origin_attempted = false, PC observed_pc = nullptr) noexcept
{
    if (!floquet_factor_matrix_snapshot_requested()) {

        return false;
    }
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return false; // Never query the quarantined graph.
    }
    PetscObjectId object_id = 0;
    const PetscErrorCode object_id_error = matrix != nullptr
        ? PetscObjectGetId(reinterpret_cast<PetscObject>(matrix), &object_id) : PETSC_ERR_ARG_NULL;
    PetscInt rows = -1, columns = -1, row_begin = -1, row_end = -1;
    MatType matrix_type = nullptr;
    const PetscErrorCode size_error = matrix != nullptr
        ? MatGetSize(matrix, &rows, &columns) : PETSC_ERR_ARG_NULL;
    const PetscErrorCode type_error = matrix != nullptr
        ? MatGetType(matrix, &matrix_type) : PETSC_ERR_ARG_NULL;
    char type_copy[64] = {};
    bool type_available = type_error == PETSC_SUCCESS && matrix_type != nullptr;
    if (type_available) {
        const std::size_t length = std::strlen(matrix_type);
        type_available = length < sizeof(type_copy);
        for (std::size_t i = 0; type_available && i < length; ++i) {
            const char c = matrix_type[i];
            if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                  (c >= '0' && c <= '9') || c == '_')) {
                type_available = false;
            }
        }
        if (type_available) {
            std::memcpy(type_copy, matrix_type, length + 1);
        }
    }
    const bool applicable = size_error == PETSC_SUCCESS && rows == 4 && columns == 4;
    PetscErrorCode ownership_error = PETSC_ERR_ARG_WRONGSTATE;
    PetscErrorCode values_error = PETSC_ERR_ARG_WRONGSTATE;
    PetscErrorCode diagonal_error = PETSC_ERR_ARG_WRONGSTATE;
    PetscErrorCode state_error = PETSC_ERR_ARG_WRONGSTATE;
    PetscBool missing_diagonal = PETSC_FALSE;
    PetscInt first_missing_diagonal = -1;
    PetscObjectState nonzero_state = 0;
    PetscScalar values[16] = {};
    bool getters_attempted = false;
    bool values_attempted = false;
    if (applicable) {
        getters_attempted = true;
        ownership_error = MatGetOwnershipRange(matrix, &row_begin, &row_end);
        diagonal_error = MatMissingDiagonal(matrix, &missing_diagonal, &first_missing_diagonal);
        state_error = MatGetNonzeroState(matrix, &nonzero_state);
        if (ownership_error == PETSC_SUCCESS && row_begin == 0 && row_end == 4) {
            values_attempted = true;
            const PetscInt indices[4] = {0, 1, 2, 3};
            values_error = MatGetValues(matrix, 4, indices, 4, indices, values);
        }
    }
    // Public pinned-3.24.6 getters. The inode getter exposes size_csr;
    // copy bounded offsets immediately, never retain its borrowed pointer.
    PetscInt inode_count = -1, inode_limit = -1;
    PetscInt *inode_csr = nullptr;
    PetscInt inode_offsets[5] = {};
    PetscErrorCode inode_error = PETSC_ERR_ARG_WRONGSTATE;
    bool inode_attempted = false, inode_metadata_available = false, inode_csr_available = false;
    if (applicable && type_available && std::strcmp(type_copy, MATSEQAIJ) == 0) {
        inode_attempted = true;
        inode_error = MatInodeGetInodeSizes(matrix, &inode_count, &inode_csr, &inode_limit);
        inode_metadata_available = inode_error == PETSC_SUCCESS && inode_count >= 0 && inode_count <= 4 && inode_limit > 0;
        if (inode_metadata_available && inode_count > 0 && inode_csr != nullptr) {
            inode_csr_available = true;
            for (PetscInt index = 0; index <= inode_count; ++index) {
                inode_offsets[index] = inode_csr[index];
                if (inode_offsets[index] < 0 || inode_offsets[index] > 4 ||
                    (index > 0 && inode_offsets[index] <= inode_offsets[index - 1])) {
                    inode_csr_available = false;
                }
            }
            inode_csr_available = inode_csr_available && inode_offsets[0] == 0 && inode_offsets[inode_count] == 4;
        }
    }
    PetscObjectId pc_object_id = 0;
    PetscErrorCode pc_id_error = PETSC_ERR_ARG_NULL;
    PetscErrorCode pc_type_error = PETSC_ERR_ARG_NULL;
    PetscErrorCode zero_pivot_error = PETSC_ERR_ARG_WRONGSTATE;
    PCType pc_type = nullptr;
    PetscReal zero_pivot = 0;
    bool zero_pivot_attempted = false;
    if (observed_pc != nullptr) {
        pc_id_error = PetscObjectGetId(reinterpret_cast<PetscObject>(observed_pc), &pc_object_id);
        pc_type_error = PCGetType(observed_pc, &pc_type);
        if (pc_type_error == PETSC_SUCCESS && pc_type != nullptr && std::strcmp(pc_type, PCLU) == 0) {
            zero_pivot_attempted = true;
            zero_pivot_error = PCFactorGetZeroPivot(observed_pc, &zero_pivot);
        }
    }
    const bool zero_pivot_available = zero_pivot_attempted && zero_pivot_error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(zero_pivot)) && zero_pivot >= 0;
    const bool values_available = getters_attempted && values_error == PETSC_SUCCESS;
    const bool measured = applicable && type_available && values_available &&
        object_id_error == PETSC_SUCCESS && object_id > 0 && attempt_scope_id > 0 &&
        diagonal_error == PETSC_SUCCESS && state_error == PETSC_SUCCESS;
    char json[8192] = {};
    std::size_t used = 0;
    bool overflow = false;
    const auto append = [&](const char *format, auto... arguments) {
        if (overflow) {
            return;
        }
        const int written = std::snprintf(json + used, sizeof(json) - used, format, arguments...);
        if (written < 0 || static_cast<std::size_t>(written) >= sizeof(json) - used) {
            overflow = true;
            return;
        }
        used += static_cast<std::size_t>(written);
    };
    append("{\"schema\":\"fullmag.floquet-factor-matrix-snapshot.v2\",\"phase\":\"%s\","
           "\"status\":\"%s\",\"applicable_n4\":%s,\"size_available\":%s,\"rows\":%lld,\"columns\":%lld,"
           "\"type_available\":%s,\"type\":", phase,
           measured ? "measured" : (size_error == PETSC_SUCCESS && !applicable ? "not_applicable" : "unavailable"),
           applicable ? "true" : "false", size_error == PETSC_SUCCESS ? "true" : "false",
           static_cast<long long>(rows), static_cast<long long>(columns), type_available ? "true" : "false");
    const bool setup_phase = std::strcmp(phase, "A_shifted_pmat_before_live_setup") == 0;
    if (type_available) {
        append("\"%s\"", type_copy);
    } else {
        append("null");
    }
    append(",\"attempt_scope_id\":%llu,\"attempt_scope_semantics\":\"process_local_eps_setup_sequence\","
           "\"capture_scope\":\"%s\",\"callback_ordinal_available\":%s,\"callback_ordinal\":",
           static_cast<unsigned long long>(attempt_scope_id), setup_phase ? "before_eps_setup" : "first_live_pc_capture",
           setup_phase ? "false" : "true");
    if (setup_phase) append("null"); else append("%lld", static_cast<long long>(callback_ordinal));
    append(",\"object_id_available\":%s,\"object_id_error_available\":%s,\"object_id_error\":%d,\"object_id\":",
           object_id_error == PETSC_SUCCESS && object_id > 0 ? "true" : "false",
           matrix != nullptr ? "true" : "false", static_cast<int>(object_id_error));
    if (object_id_error == PETSC_SUCCESS && object_id > 0) append("%lld", static_cast<long long>(object_id)); else append("null");
    const bool origin_available = copy_origin_attempted && copy_origin_error == PETSC_SUCCESS && copy_origin_id > 0;
    append(",\"copy_origin_id_available\":%s,\"copy_origin_error_available\":%s,\"copy_origin_error\":",
           origin_available ? "true" : "false", copy_origin_attempted ? "true" : "false");
    if (copy_origin_attempted) append("%d", static_cast<int>(copy_origin_error)); else append("null");
    append(",\"copy_origin_id\":");
    if (origin_available) append("%lld", static_cast<long long>(copy_origin_id)); else append("null");
    append(",\"pc_object_id_available\":%s,\"pc_object_id_error_available\":%s,\"pc_object_id_error\":%d,\"pc_object_id\":",
           pc_id_error == PETSC_SUCCESS && pc_object_id > 0 ? "true" : "false",
           observed_pc != nullptr ? "true" : "false", static_cast<int>(pc_id_error));
    if (pc_id_error == PETSC_SUCCESS && pc_object_id > 0) append("%lld", static_cast<long long>(pc_object_id)); else append("null");
    append(",\"pc_type_error_available\":%s,\"pc_type_error\":%d,\"pc_is_lu_available\":%s,\"pc_is_lu\":",
           observed_pc != nullptr ? "true" : "false", static_cast<int>(pc_type_error),
           pc_type_error == PETSC_SUCCESS && pc_type != nullptr ? "true" : "false");
    if (pc_type_error == PETSC_SUCCESS && pc_type != nullptr) append("%s", std::strcmp(pc_type, PCLU) == 0 ? "true" : "false"); else append("null");
    append(",\"zero_pivot_attempted\":%s,\"zero_pivot_error_available\":%s,\"zero_pivot_error\":",
           zero_pivot_attempted ? "true" : "false", zero_pivot_attempted ? "true" : "false");
    if (zero_pivot_attempted) append("%d", static_cast<int>(zero_pivot_error)); else append("null");
    append(",\"zero_pivot_available\":%s,\"zero_pivot\":", zero_pivot_available ? "true" : "false");
    if (zero_pivot_available) append("%.17g", static_cast<double>(zero_pivot)); else append("null");
    append(",\"inode_metadata_scope\":\"pinned_3_24_6_input_matrix_size_csr_not_factor_or_use_flag\","
           "\"inode_query_attempted\":%s,\"inode_error_available\":%s,\"inode_error\":",
           inode_attempted ? "true" : "false", inode_attempted ? "true" : "false");
    if (inode_attempted) append("%d", static_cast<int>(inode_error)); else append("null");
    append(",\"inode_metadata_available\":%s,\"inode_count\":", inode_metadata_available ? "true" : "false");
    if (inode_metadata_available) append("%lld", static_cast<long long>(inode_count)); else append("null");
    append(",\"inode_limit\":");
    if (inode_metadata_available) append("%lld", static_cast<long long>(inode_limit)); else append("null");
    append(",\"inode_csr_offsets_available\":%s,\"inode_csr_offsets\":", inode_csr_available ? "true" : "false");
    if (inode_csr_available) {
        append("[");
        for (PetscInt index = 0; index <= inode_count; ++index) append("%s%lld", index == 0 ? "" : ",", static_cast<long long>(inode_offsets[index]));
        append("]");
    } else append("null");
    append(",\"size_error_available\":%s,\"type_error_available\":%s,"
           "\"ownership_error_available\":%s,\"values_error_available\":%s,"
           "\"diagonal_error_available\":%s,\"nonzero_state_error_available\":%s,"
           "\"values_attempted\":%s,\"sample_scope\":\"first_capture_per_workspace\"",
           matrix != nullptr ? "true" : "false", matrix != nullptr ? "true" : "false",
           getters_attempted ? "true" : "false", values_attempted ? "true" : "false",
           getters_attempted ? "true" : "false", getters_attempted ? "true" : "false",
           values_attempted ? "true" : "false");
    append(",\"getters_attempted\":%s,\"size_error\":%d,\"type_error\":%d,"
           "\"ownership_error\":%d,\"values_error\":%d,\"diagonal_error\":%d,\"nonzero_state_error\":%d,"
           "\"values_available\":%s,\"missing_diagonal_available\":%s,\"missing_diagonal\":",
           getters_attempted ? "true" : "false", static_cast<int>(size_error), static_cast<int>(type_error),
           static_cast<int>(ownership_error), static_cast<int>(values_error), static_cast<int>(diagonal_error),
           static_cast<int>(state_error), values_available ? "true" : "false",
           getters_attempted && diagonal_error == PETSC_SUCCESS ? "true" : "false");
    if (getters_attempted && diagonal_error == PETSC_SUCCESS) {
        append("%s,\"first_missing_diagonal\":", missing_diagonal == PETSC_TRUE ? "true" : "false");
        if (missing_diagonal == PETSC_TRUE) {
            append("%lld", static_cast<long long>(first_missing_diagonal));
        } else {
            append("null");
        }
    } else {
        append("null,\"first_missing_diagonal\":null");
    }
    append(",\"nonzero_state_available\":%s,\"nonzero_state\":",
           getters_attempted && state_error == PETSC_SUCCESS ? "true" : "false");
    if (getters_attempted && state_error == PETSC_SUCCESS) {
        append("%lld", static_cast<long long>(nonzero_state));
    } else {
        append("null");
    }
    append(",\"nonzero_state_scope\":\"same_matrix_only\",\"real_byte_count\":%zu,"
           "\"raw_encoding\":\"native_memory_order_hex\",\"ordering_available\":false,\"ordering\":null,\"entries\":[",
           sizeof(PetscReal));
    if (values_available) {
        for (int index = 0; index < 16; ++index) {
            const PetscReal real = PetscRealPart(values[index]);
            const PetscReal imaginary = PetscImaginaryPart(values[index]);
            char real_hex[2 * sizeof(PetscReal) + 1] = {};
            char imaginary_hex[2 * sizeof(PetscReal) + 1] = {};
            unsigned char real_bytes[sizeof(PetscReal)] = {};
            unsigned char imaginary_bytes[sizeof(PetscReal)] = {};
            std::memcpy(real_bytes, &real, sizeof(real));
            std::memcpy(imaginary_bytes, &imaginary, sizeof(imaginary));
            for (std::size_t byte = 0; byte < sizeof(PetscReal); ++byte) {
                std::snprintf(real_hex + 2 * byte, 3, "%02x", static_cast<unsigned int>(real_bytes[byte]));
                std::snprintf(imaginary_hex + 2 * byte, 3, "%02x", static_cast<unsigned int>(imaginary_bytes[byte]));
            }
            const bool real_finite = std::isfinite(static_cast<double>(real));
            const bool imaginary_finite = std::isfinite(static_cast<double>(imaginary));
            append("%s{\"row\":%d,\"column\":%d,\"diagonal\":%s,\"real_finite\":%s,\"imaginary_finite\":%s,\"real\":",
                   index == 0 ? "" : ",", index / 4, index % 4, index / 4 == index % 4 ? "true" : "false",
                   real_finite ? "true" : "false", imaginary_finite ? "true" : "false");
            if (real_finite) append("%.17g", static_cast<double>(real)); else append("null");
            append(",\"imaginary\":");
            if (imaginary_finite) append("%.17g", static_cast<double>(imaginary)); else append("null");
            append(",\"real_raw_hex\":\"%s\",\"imaginary_raw_hex\":\"%s\"}", real_hex, imaginary_hex);
        }
    }
    append("],\"truncated\":false}");
    if (overflow) {
        std::fprintf(stderr, "FULLMAG_FLOQUET_FACTOR_MATRIX_SNAPSHOT {\"phase\":\"%s\",\"status\":\"unavailable\",\"reason\":\"bounded_json_overflow\",\"truncated\":true}\n", phase);
    } else {
        std::fprintf(stderr, "FULLMAG_FLOQUET_FACTOR_MATRIX_SNAPSHOT %s\n", json);
    }
    std::fflush(stderr);
    return true;
}
void emit_floquet_factor_phase_marker(const char *phase) noexcept
{
    const char *enabled = std::getenv("FULLMAG_FLOQUET_FACTOR_PHASE_LOG");
    if (enabled != nullptr && std::strcmp(enabled, "1") == 0) {
        std::fprintf(stderr, "FULLMAG_FLOQUET_FACTOR_PHASE phase=%s\n", phase);
        std::fflush(stderr);
    }
}
#endif

// Shared by always-available diagnostics and the optional PETSc implementation.
constexpr double kFloquetShiftedGmresBreakdownTolerance = 2.0;
constexpr double kFloquetDedupFrequencyRelativeTolerance = 1.0e-8;
constexpr double kFloquetDedupFrequencyAbsoluteToleranceHz = 1.0e-12;
constexpr double kFloquetDedupOverlapThreshold = 0.90;

bool floquet_schur_action_diagnostic_requested() noexcept
{
    const char *value = std::getenv("FULLMAG_FLOQUET_SCHUR_ACTION_DIAGNOSTIC");
    return value != nullptr && std::strcmp(value, "1") == 0;
}

bool floquet_candidate_operator_diagnostic_requested() noexcept;

void initialize_floquet_schur_action_diagnostic(
    SLEPcTinyGyrotropicModalEigenResult *result) noexcept
{
    if (result == nullptr || !floquet_schur_action_diagnostic_requested()) {
        return;
    }
    auto &diagnostic = result->floquet_schur_action_diagnostic;
    diagnostic.requested = true;
    diagnostic.available = false;
    diagnostic.status = "unavailable";
    diagnostic.reason = "diagnostic_not_reached_before_solver_setup_failure";
    // These scales are not known until the production pencil and shifted
    // preconditioner have been built. Keep them non-finite so the JSON
    // serializer emits null instead of a fabricated default scale on an
    // early validation/setup return.
    diagnostic.operator_normalization_scale =
        std::numeric_limits<double>::quiet_NaN();
    diagnostic.preconditioner_normalization_scale =
        std::numeric_limits<double>::quiet_NaN();
}

floquet_k::Classification request_floquet_k_classification(
    const ModalEigenRequest &request) noexcept
{
    const double *values = request.operator_request.k_vector_rad_m;
    int length = request.operator_request.k_vector_len;
    const bool use_embedded_vector =
        (values == nullptr || length <= 0) && request.has_floquet_k_vector;
    if (use_embedded_vector) {
        values = request.floquet_k_vector_rad_per_m;
        length = 3;
    }
    if (length == 0 && !request.has_floquet_k_vector) {
        // Rust empty slices may carry a non-null dangling pointer.  The zero
        // count makes that raw view omitted; do not inspect its storage.
        return floquet_k::Classification::gamma;
    }
    return floquet_k::classify_components(values, length);
}

bool floquet_k_payload_is_consistent(const ModalEigenRequest &request) noexcept
{
    if (!request.has_floquet_k_vector) {
        return true;
    }
    const double *operator_values = request.operator_request.k_vector_rad_m;
    const int operator_length = request.operator_request.k_vector_len;
    // The fixed-size vector is a fallback, not a second copy that must match
    // a selected raw vector. Match modal_request_floquet_k_vector(): a raw
    // vector is selected only when it has both a pointer and a positive
    // length. If selected, a malformed positive-length shape remains an
    // error instead of being hidden by the fallback.
    if (operator_values == nullptr || operator_length <= 0) {
        return true;
    }
    return operator_length == 3;
}

bool has_floquet_payload_marker(const ModalEigenRequest &request) noexcept
{
    const char *diagnostics = request.operator_request.operator_diagnostics_json;
    if (diagnostics == nullptr) {
        return false;
    }
    if (request.floquet_shared_domain_operator != nullptr) {
        return std::strstr(
                   diagnostics,
                   "\"payload_kind\":\"certified_shared_domain\"") != nullptr;
    }
    return std::strstr(
               diagnostics,
               "\"payload_kind\":\"bloch_floquet_tangent_operator\"") != nullptr;
}

SLEPcTinyGyrotropicModalEigenResult validation_failure(const char *reason) noexcept
{
    SLEPcTinyGyrotropicModalEigenResult result{};
    result.status = "validation_error";
    result.unsupported_reason = reason != nullptr ? reason : "invalid_floquet_modal_request";
    return result;
}

bool sparse_view_is_valid(const CsrMatrixView &view) noexcept
{
    if (view.row_count == 0 || view.column_count == 0 ||
        view.row_count != view.column_count || view.row_count ==
            std::numeric_limits<std::uint64_t>::max() ||
        view.row_offsets == nullptr ||
        view.row_offsets_len != view.row_count + 1u ||
        view.column_indices == nullptr || view.values == nullptr ||
        view.column_indices_len != view.values_len ||
        view.row_offsets[0] != 0u ||
        view.row_offsets[view.row_count] != view.values_len) {
        return false;
    }
    for (std::uint64_t row = 0; row < view.row_count; ++row) {
        if (view.row_offsets[row] > view.row_offsets[row + 1u]) {
            return false;
        }
    }
    for (std::uint64_t entry = 0; entry < view.values_len; ++entry) {
        if (view.column_indices[entry] >= view.column_count ||
            !std::isfinite(view.values[entry])) {
            return false;
        }
    }
    return true;
}

bool complex_sparse_view_is_valid(
    const PoissonAirboxSharedDomainComplexCsrMatrix *view) noexcept
{
    if (view == nullptr || view->row_count == 0u || view->column_count == 0u ||
        view->row_count == std::numeric_limits<std::uint64_t>::max() ||
        view->row_count > std::numeric_limits<std::size_t>::max() ||
        view->row_offsets.size() !=
            static_cast<std::size_t>(view->row_count + 1u) ||
        view->column_indices.size() != view->values.size() ||
        view->row_offsets.empty() || view->row_offsets.front() != 0u ||
        view->row_offsets.back() != view->values.size()) {
        return false;
    }
    for (std::uint64_t row = 0u; row < view->row_count; ++row) {
        if (view->row_offsets[static_cast<std::size_t>(row)] >
            view->row_offsets[static_cast<std::size_t>(row + 1u)]) {
            return false;
        }
    }
    for (std::size_t index = 0u; index < view->values.size(); ++index) {
        const auto value = view->values[index];
        if (view->column_indices[index] >= view->column_count ||
            !std::isfinite(value.real()) || !std::isfinite(value.imag())) {
            return false;
        }
    }
    return true;
}

bool complex_sparse_view_is_hermitian(
    const PoissonAirboxSharedDomainComplexCsrMatrix *view) noexcept
{
    if (!complex_sparse_view_is_valid(view) ||
        view->row_count != view->column_count ||
        view->row_count > std::numeric_limits<std::uint32_t>::max()) {
        return false;
    }

    // The owned complex CSR producer emits each row through an ordered map.
    // Require canonical ordering before binary-searching conjugate entries.
    for (std::uint64_t row = 0u; row < view->row_count; ++row) {
        const std::size_t begin = static_cast<std::size_t>(
            view->row_offsets[static_cast<std::size_t>(row)]);
        const std::size_t end = static_cast<std::size_t>(
            view->row_offsets[static_cast<std::size_t>(row + 1u)]);
        for (std::size_t entry = begin + 1u; entry < end; ++entry) {
            if (view->column_indices[entry - 1u] >= view->column_indices[entry]) {
                return false;
            }
        }
    }

    constexpr double kHermitianRoundoffUlps = 64.0;
    const double roundoff =
        kHermitianRoundoffUlps * std::numeric_limits<double>::epsilon();
    for (std::uint64_t row = 0u; row < view->row_count; ++row) {
        const std::size_t begin = static_cast<std::size_t>(
            view->row_offsets[static_cast<std::size_t>(row)]);
        const std::size_t end = static_cast<std::size_t>(
            view->row_offsets[static_cast<std::size_t>(row + 1u)]);
        for (std::size_t entry = begin; entry < end; ++entry) {
            const std::uint32_t column = view->column_indices[entry];
            const std::size_t mirror_begin = static_cast<std::size_t>(
                view->row_offsets[static_cast<std::size_t>(column)]);
            const std::size_t mirror_end = static_cast<std::size_t>(
                view->row_offsets[static_cast<std::size_t>(column + 1u)]);
            const auto mirror = std::lower_bound(
                view->column_indices.begin() + static_cast<std::ptrdiff_t>(mirror_begin),
                view->column_indices.begin() + static_cast<std::ptrdiff_t>(mirror_end),
                static_cast<std::uint32_t>(row));
            if (mirror ==
                    view->column_indices.begin() + static_cast<std::ptrdiff_t>(mirror_end) ||
                *mirror != row) {
                return false;
            }
            const std::size_t mirror_entry = static_cast<std::size_t>(
                mirror - view->column_indices.begin());
            const std::complex<double> value = view->values[entry];
            const std::complex<double> conjugate_mirror =
                std::conj(view->values[mirror_entry]);
            const double scale = std::max(
                std::abs(value), std::abs(conjugate_mirror));
            const double defect = std::abs(value - conjugate_mirror);
            if (!std::isfinite(scale) || !std::isfinite(defect) ||
                defect > roundoff * scale) {
                return false;
            }
        }
    }
    return true;
}

const char *floquet_shared_operator_invalid_reason(
    const FloquetSharedDomainSparseModalOperator *operator_view,
    int spectral_dimension) noexcept
{
    if (operator_view == nullptr) {
        return "floquet_shared_domain_operator_missing";
    }
    const bool has_probe_y = operator_view->uniform_transverse_probe_q_y != nullptr;
    const bool has_probe_z = operator_view->uniform_transverse_probe_q_z != nullptr;
    if (operator_view->q_complex_dof_count == 0u) {
        return "floquet_shared_domain_magnetic_dof_count_is_zero";
    }
    if (operator_view->phi_dof_count == 0u) {
        return "floquet_shared_domain_scalar_dof_count_is_zero";
    }
    if (has_probe_y != has_probe_z) {
        return "floquet_shared_domain_demag_probe_pair_is_incomplete";
    }
    if (has_probe_y &&
        (operator_view->uniform_transverse_probe_q_y->size() !=
             operator_view->q_complex_dof_count ||
         operator_view->uniform_transverse_probe_q_z->size() !=
             operator_view->q_complex_dof_count)) {
        return "floquet_shared_domain_demag_probe_shape_mismatch";
    }
    if (has_probe_y &&
        (!std::all_of(
             operator_view->uniform_transverse_probe_q_y->begin(),
             operator_view->uniform_transverse_probe_q_y->end(),
             [](double value) { return std::isfinite(value); }) ||
         !std::all_of(
             operator_view->uniform_transverse_probe_q_z->begin(),
             operator_view->uniform_transverse_probe_q_z->end(),
             [](double value) { return std::isfinite(value); }))) {
        return "floquet_shared_domain_demag_probe_contains_nonfinite_values";
    }
    if (has_probe_y &&
        (!std::isfinite(operator_view->mu0_T_m_A) ||
         operator_view->mu0_T_m_A <= 0.0)) {
        return "floquet_shared_domain_demag_probe_requires_positive_mu0";
    }
    if (operator_view->q_complex_dof_count >
            static_cast<std::uint64_t>(std::numeric_limits<int>::max() / 2) ||
        operator_view->phi_dof_count >
            static_cast<std::uint64_t>(std::numeric_limits<int>::max() / 2)) {
        return "floquet_shared_domain_dof_count_exceeds_slepc_limit";
    }
    if (spectral_dimension !=
            static_cast<int>(operator_view->q_complex_dof_count) &&
        spectral_dimension !=
            static_cast<int>(2u * operator_view->q_complex_dof_count)) {
        return "floquet_shared_domain_spectral_dimension_mismatch";
    }
    if (!complex_sparse_view_is_valid(operator_view->a_qq)) {
        return "floquet_shared_domain_a_qq_csr_is_invalid";
    }
    if (!complex_sparse_view_is_valid(operator_view->b_qq)) {
        return "floquet_shared_domain_b_qq_csr_is_invalid";
    }
    if (!complex_sparse_view_is_valid(operator_view->p)) {
        return "floquet_shared_domain_p_csr_is_invalid";
    }
    if (!complex_sparse_view_is_valid(operator_view->a_qphi)) {
        return "floquet_shared_domain_a_qphi_csr_is_invalid";
    }
    if (!complex_sparse_view_is_valid(operator_view->a_phiq)) {
        return "floquet_shared_domain_a_phiq_csr_is_invalid";
    }
    if (operator_view->positive_tangent_mass == nullptr) {
        return "floquet_shared_domain_positive_tangent_mass_missing";
    }
    if (!complex_sparse_view_is_valid(operator_view->positive_tangent_mass) ||
        operator_view->positive_tangent_mass->values.empty()) {
        return "floquet_shared_domain_positive_tangent_mass_csr_is_invalid";
    }
    const std::uint64_t q = operator_view->q_complex_dof_count;
    const std::uint64_t phi = operator_view->phi_dof_count;
    if (operator_view->a_qq->row_count != q ||
        operator_view->a_qq->column_count != q) {
        return "floquet_shared_domain_a_qq_dimension_mismatch";
    }
    if (operator_view->b_qq->row_count != q ||
        operator_view->b_qq->column_count != q) {
        return "floquet_shared_domain_b_qq_dimension_mismatch";
    }
    if (operator_view->p->row_count != phi ||
        operator_view->p->column_count != phi) {
        return "floquet_shared_domain_p_dimension_mismatch";
    }
    if (operator_view->a_qphi->row_count != q ||
        operator_view->a_qphi->column_count != phi) {
        return "floquet_shared_domain_a_qphi_dimension_mismatch";
    }
    if (operator_view->a_phiq->row_count != phi ||
        operator_view->a_phiq->column_count != q) {
        return "floquet_shared_domain_a_phiq_dimension_mismatch";
    }
    if (operator_view->positive_tangent_mass->row_count != q ||
        operator_view->positive_tangent_mass->column_count != q) {
        return "floquet_shared_domain_positive_tangent_mass_dimension_mismatch";
    }
    if (!complex_sparse_view_is_hermitian(operator_view->positive_tangent_mass)) {
        return "floquet_shared_domain_positive_tangent_mass_not_hermitian";
    }
#if FULLMAG_HAS_MFEM_STACK
    // R-7: Guard against pure-Neumann P(k) singularity when k.T == 0 (mod 2*pi)
    // on every periodic translation pair (e.g., k perpendicular to 2D slab or
    // reciprocal lattice vector).
    if (operator_view->boundary_kind != nullptr &&
        std::strcmp(operator_view->boundary_kind, "pure_neumann") == 0 &&
        operator_view->gauge_policy != nullptr &&
        std::strcmp(operator_view->gauge_policy, "require_invertible") == 0 &&
        operator_view->full_descriptor_assembly != nullptr &&
        !operator_view->full_descriptor_assembly->floquet_periodic_pairs.empty()) {
        constexpr double kTwoPi = 6.283185307179586476925286766559;
        bool has_nontrivial_bloch_phase = false;
        for (const auto &pair :
             operator_view->full_descriptor_assembly->floquet_periodic_pairs) {
            const double phase =
                operator_view->k_rad_per_m[0] * pair.translation_m[0] +
                operator_view->k_rad_per_m[1] * pair.translation_m[1] +
                operator_view->k_rad_per_m[2] * pair.translation_m[2];
            const double wrapped = phase - kTwoPi * std::round(phase / kTwoPi);
            if (std::abs(wrapped) > 1.0e-8) {
                has_nontrivial_bloch_phase = true;
                break;
            }
        }
        if (!has_nontrivial_bloch_phase) {
            return "floquet_pure_neumann_trivial_bloch_phase_singular";
        }
    }
#endif
    return nullptr;
}

bool dense_matrix_payload_is_valid(
    const double *values,
    std::uint64_t value_count,
    int dimension) noexcept
{
    if (values == nullptr || dimension <= 0) {
        return false;
    }
    const std::uint64_t n = static_cast<std::uint64_t>(dimension);
    if (n > std::numeric_limits<std::uint64_t>::max() / n ||
        value_count != n * n) {
        return false;
    }
    for (std::uint64_t index = 0; index < value_count; ++index) {
        if (!std::isfinite(values[index])) {
            return false;
        }
    }
    return true;
}

bool frequency_window_is_valid(
    const SLEPcTinyGyrotropicModalEigenRequest &request,
    bool *out_has_window) noexcept
{
    if (out_has_window == nullptr ||
        !std::isfinite(request.frequency_min_hz) ||
        !std::isfinite(request.frequency_max_hz) ||
        !std::isfinite(request.target_frequency_hz) ||
        request.frequency_min_hz < 0.0 ||
        request.frequency_max_hz < 0.0 ||
        request.target_frequency_hz < 0.0) {
        return false;
    }
    const bool no_window = request.frequency_min_hz == 0.0 &&
        request.frequency_max_hz == 0.0;
    if (!no_window &&
        !(request.frequency_max_hz > request.frequency_min_hz)) {
        return false;
    }
    *out_has_window = !no_window;
    return true;
}

bool frequency_window_is_valid(
    const SLEPcSparseGyrotropicModalEigenRequest &request,
    bool *out_has_window) noexcept
{
    if (out_has_window == nullptr ||
        !std::isfinite(request.frequency_min_hz) ||
        !std::isfinite(request.frequency_max_hz) ||
        !std::isfinite(request.target_frequency_hz) ||
        request.frequency_min_hz < 0.0 ||
        request.frequency_max_hz < 0.0 ||
        request.target_frequency_hz < 0.0) {
        return false;
    }
    const bool no_window = request.frequency_min_hz == 0.0 &&
        request.frequency_max_hz == 0.0;
    if (!no_window &&
        !(request.frequency_max_hz > request.frequency_min_hz)) {
        return false;
    }
    *out_has_window = !no_window;
    return true;
}

using Complex = std::complex<double>;

// The DE minimal-validation plan uses 1e-8 as the original-equation
// acceptance threshold for both the potential solve and the physical Schur
// energy checks. Keep this separate from EPS's transformed-pencil tolerance.
constexpr double kFloquetDemagProbeRelativeTolerance = 1.0e-8;
constexpr double kFloquetEpsTrueResidualSafetyFactor = 1.0e-3;

std::vector<Complex> complex_csr_matvec(
    const PoissonAirboxSharedDomainComplexCsrMatrix &matrix,
    const std::vector<Complex> &x)
{
    std::vector<Complex> result(static_cast<std::size_t>(matrix.row_count), Complex{});
    if (matrix.column_count != x.size()) {
        return {};
    }
    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        Complex value{};
        for (std::uint32_t entry = matrix.row_offsets[static_cast<std::size_t>(row)];
             entry < matrix.row_offsets[static_cast<std::size_t>(row + 1u)];
             ++entry) {
            value += matrix.values[entry] *
                x[static_cast<std::size_t>(matrix.column_indices[entry])];
        }
        result[static_cast<std::size_t>(row)] = value;
    }
    return result;
}

bool apply_positive_tangent_mass_action(
    const void *context,
    const std::complex<double> *input,
    std::complex<double> *output,
    std::size_t dof_count) noexcept
{
    const auto *matrix = static_cast<
        const PoissonAirboxSharedDomainComplexCsrMatrix *>(context);
    if (matrix == nullptr || input == nullptr || output == nullptr ||
        matrix->row_count != dof_count || matrix->column_count != dof_count) {
        return false;
    }

    for (std::uint64_t row = 0u; row < matrix->row_count; ++row) {
        std::complex<double> value{};
        const std::uint32_t begin =
            matrix->row_offsets[static_cast<std::size_t>(row)];
        const std::uint32_t end =
            matrix->row_offsets[static_cast<std::size_t>(row + 1u)];
        for (std::uint32_t entry = begin; entry < end; ++entry) {
            const std::complex<double> term = matrix->values[entry] *
                input[static_cast<std::size_t>(matrix->column_indices[entry])];
            if (!std::isfinite(term.real()) || !std::isfinite(term.imag())) {
                return false;
            }
            value += term;
            if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
                return false;
            }
        }
        output[static_cast<std::size_t>(row)] = value;
    }
    return true;
}

const char *floquet_mass_deduplication_failure_reason(
    ModalDeduplicationStatus status) noexcept
{
    switch (status) {
    case ModalDeduplicationStatus::success:
        return "";
    case ModalDeduplicationStatus::invalid_metric:
        return "floquet_positive_tangent_mass_metric_invalid";
    case ModalDeduplicationStatus::mass_action_failed:
        return "floquet_positive_tangent_mass_action_failed";
    case ModalDeduplicationStatus::invalid_candidate:
        return "floquet_mass_overlap_candidate_invalid";
    case ModalDeduplicationStatus::invalid_parameters:
        return "floquet_mass_overlap_parameters_invalid";
    }
    return "floquet_mass_overlap_failed";
}

double complex_vector_norm(const std::vector<Complex> &values) noexcept
{
    long double sum = 0.0L;
    for (const Complex value : values) {
        sum += static_cast<long double>(std::norm(value));
    }
    const double norm = std::sqrt(static_cast<double>(sum));
    return std::isfinite(norm) ? norm : std::numeric_limits<double>::infinity();
}

std::vector<Complex> physical_complex_vector_from_split(
    const std::vector<Complex> &split,
    std::uint64_t physical_count)
{
    if (physical_count == 0u ||
        split.size() != static_cast<std::size_t>(2u * physical_count)) {
        return {};
    }
    std::vector<Complex> result(static_cast<std::size_t>(physical_count), Complex{});
    for (std::uint64_t index = 0u; index < physical_count; ++index) {
        result[static_cast<std::size_t>(index)] =
            split[static_cast<std::size_t>(index)] +
            Complex(0.0, 1.0) *
                split[static_cast<std::size_t>(physical_count + index)];
    }
    return result;
}

double floquet_magnetic_residual(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const std::vector<Complex> &q,
    const std::vector<Complex> &phi,
    Complex lambda) noexcept
{
    const std::vector<Complex> a_qq_q = complex_csr_matvec(*operator_view.a_qq, q);
    const std::vector<Complex> a_qphi_phi =
        complex_csr_matvec(*operator_view.a_qphi, phi);
    const std::vector<Complex> b_q = complex_csr_matvec(*operator_view.b_qq, q);
    if (a_qq_q.size() != q.size() || a_qphi_phi.size() != q.size() ||
        b_q.size() != q.size()) {
        return std::numeric_limits<double>::infinity();
    }
    std::vector<Complex> residual(q.size(), Complex{});
    double denominator = 0.0;
    for (std::size_t index = 0u; index < q.size(); ++index) {
        residual[index] = a_qq_q[index] + a_qphi_phi[index] - lambda * b_q[index];
    }
    denominator = complex_vector_norm(a_qq_q) + complex_vector_norm(a_qphi_phi) +
        std::abs(lambda) * complex_vector_norm(b_q);
    return complex_vector_norm(residual) /
        (denominator + std::numeric_limits<double>::min());
}

double floquet_potential_residual(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const std::vector<Complex> &q,
    const std::vector<Complex> &phi) noexcept
{
    const std::vector<Complex> p_phi = complex_csr_matvec(*operator_view.p, phi);
    const std::vector<Complex> a_phiq_q = complex_csr_matvec(*operator_view.a_phiq, q);
    if (p_phi.size() != phi.size() || a_phiq_q.size() != phi.size()) {
        return std::numeric_limits<double>::infinity();
    }
    std::vector<Complex> residual(phi.size(), Complex{});
    for (std::size_t index = 0u; index < phi.size(); ++index) {
        residual[index] = p_phi[index] + a_phiq_q[index];
    }
    return complex_vector_norm(residual) /
        (complex_vector_norm(p_phi) + complex_vector_norm(a_phiq_q) +
         std::numeric_limits<double>::min());
}

#if FULLMAG_HAS_MFEM_STACK

std::vector<Complex> real_csr_matvec(
    const PoissonAirboxSharedDomainCsrMatrix &matrix,
    const std::vector<Complex> &x)
{
    if (matrix.row_count == 0u || matrix.column_count != x.size() ||
        matrix.row_offsets.size() != static_cast<std::size_t>(matrix.row_count + 1u) ||
        matrix.column_indices.size() != matrix.values.size() ||
        matrix.row_offsets.empty() || matrix.row_offsets.front() != 0u ||
        matrix.row_offsets.back() != matrix.values.size()) {
        return {};
    }
    std::vector<Complex> result(static_cast<std::size_t>(matrix.row_count), Complex{});
    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        const std::uint32_t begin = matrix.row_offsets[static_cast<std::size_t>(row)];
        const std::uint32_t end = matrix.row_offsets[static_cast<std::size_t>(row + 1u)];
        if (begin > end || end > matrix.values.size()) {
            return {};
        }
        Complex value{};
        for (std::uint32_t entry = begin; entry < end; ++entry) {
            const std::uint32_t column = matrix.column_indices[entry];
            if (column >= matrix.column_count || !std::isfinite(matrix.values[entry])) {
                return {};
            }
            value += matrix.values[entry] * x[static_cast<std::size_t>(column)];
        }
        result[static_cast<std::size_t>(row)] = value;
    }
    return result;
}

std::vector<Complex> mfem_complex_matvec(
    const mfem::ComplexSparseMatrix &matrix,
    const std::vector<Complex> &x)
{
    const mfem::SparseMatrix &real = matrix.real();
    const mfem::SparseMatrix &imaginary = matrix.imag();
    if (real.Width() <= 0 || real.Height() <= 0 ||
        real.Width() != imaginary.Width() || real.Height() != imaginary.Height() ||
        static_cast<std::size_t>(real.Width()) != x.size()) {
        return {};
    }
    std::vector<Complex> result(static_cast<std::size_t>(real.Height()), Complex{});
    mfem::Array<int> columns;
    mfem::Vector values;
    for (int row = 0; row < real.Height(); ++row) {
        Complex value{};
        real.GetRow(row, columns, values);
        if (columns.Size() != values.Size()) {
            return {};
        }
        for (int entry = 0; entry < columns.Size(); ++entry) {
            if (columns[entry] < 0 || columns[entry] >= real.Width() ||
                !std::isfinite(values[entry])) {
                return {};
            }
            value += values[entry] * x[static_cast<std::size_t>(columns[entry])];
        }
        imaginary.GetRow(row, columns, values);
        if (columns.Size() != values.Size()) {
            return {};
        }
        for (int entry = 0; entry < columns.Size(); ++entry) {
            if (columns[entry] < 0 || columns[entry] >= real.Width() ||
                !std::isfinite(values[entry])) {
                return {};
            }
            value += Complex(0.0, values[entry]) *
                x[static_cast<std::size_t>(columns[entry])];
        }
        result[static_cast<std::size_t>(row)] = value;
    }
    return result;
}

std::vector<Complex> mfem_complex_adjoint_matvec(
    const mfem::ComplexSparseMatrix &matrix,
    const std::vector<Complex> &x)
{
    const mfem::SparseMatrix &real = matrix.real();
    const mfem::SparseMatrix &imaginary = matrix.imag();
    if (real.Width() <= 0 || real.Height() <= 0 ||
        real.Width() != imaginary.Width() || real.Height() != imaginary.Height() ||
        static_cast<std::size_t>(real.Height()) != x.size()) {
        return {};
    }
    std::vector<Complex> result(static_cast<std::size_t>(real.Width()), Complex{});
    mfem::Array<int> columns;
    mfem::Vector values;
    for (int row = 0; row < real.Height(); ++row) {
        real.GetRow(row, columns, values);
        if (columns.Size() != values.Size()) {
            return {};
        }
        for (int entry = 0; entry < columns.Size(); ++entry) {
            if (columns[entry] < 0 || columns[entry] >= real.Width() ||
                !std::isfinite(values[entry])) {
                return {};
            }
            result[static_cast<std::size_t>(columns[entry])] +=
                values[entry] * x[static_cast<std::size_t>(row)];
        }
        imaginary.GetRow(row, columns, values);
        if (columns.Size() != values.Size()) {
            return {};
        }
        for (int entry = 0; entry < columns.Size(); ++entry) {
            if (columns[entry] < 0 || columns[entry] >= real.Width() ||
                !std::isfinite(values[entry])) {
                return {};
            }
            result[static_cast<std::size_t>(columns[entry])] +=
                Complex(0.0, -values[entry]) * x[static_cast<std::size_t>(row)];
        }
    }
    return result;
}

double relative_residual(
    const std::vector<Complex> &residual,
    const std::vector<Complex> &term_a,
    const std::vector<Complex> &term_b,
    const std::vector<Complex> *term_c = nullptr,
    double term_c_scale = 1.0) noexcept
{
    if (residual.empty() || residual.size() != term_a.size() ||
        residual.size() != term_b.size() ||
        (term_c != nullptr && residual.size() != term_c->size())) {
        return std::numeric_limits<double>::infinity();
    }
    const double norm_a = complex_vector_norm(term_a);
    const double norm_b = complex_vector_norm(term_b);
    const double norm_c = term_c != nullptr
        ? std::abs(term_c_scale) * complex_vector_norm(*term_c)
        : 0.0;
    const double denominator = norm_a + norm_b + norm_c;
    if (!std::isfinite(denominator) || !(denominator > 0.0)) {
        return std::numeric_limits<double>::infinity();
    }
    return complex_vector_norm(residual) / denominator;
}

struct FloquetFullDescriptorDiagnostics {
    bool available = false;
    bool full_descriptor_certified = false;
    bool seam_frame_certified = false;
    bool gauge_policy_satisfied = false;
    double magnetic_relative_residual = std::numeric_limits<double>::quiet_NaN();
    double potential_relative_residual = std::numeric_limits<double>::quiet_NaN();
    double scalar_phase_seam_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    double tangent_frame_seam_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    double cartesian_magnetic_seam_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    double equilibrium_pair_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
};

FloquetFullDescriptorDiagnostics certify_floquet_full_descriptor(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const std::vector<Complex> &q_reduced,
    const std::vector<Complex> &phi_reduced,
    Complex lambda,
    double tolerance,
    std::vector<Complex> *cartesian_delta_m = nullptr)
{
    FloquetFullDescriptorDiagnostics diagnostics{};
    const PoissonAirboxSharedDomainAssemblyResult *assembly =
        operator_view.full_descriptor_assembly;
    const floquet_k::Classification k_classification =
        floquet_k::classify(operator_view.k_rad_per_m);
    const bool nonzero_k =
        k_classification == floquet_k::Classification::nonzero;
    const bool poisson_policy_matches =
        operator_view.boundary_kind != nullptr &&
        operator_view.gauge_policy != nullptr &&
        ((std::strcmp(operator_view.boundary_kind, "pure_neumann") == 0 &&
          std::strcmp(operator_view.gauge_policy, "require_invertible") == 0) ||
         ((std::strcmp(operator_view.boundary_kind, "poisson_robin") == 0 ||
           std::strcmp(operator_view.boundary_kind, "poisson_robin_local") == 0 ||
           std::strcmp(operator_view.boundary_kind, "poisson_dtn_robin") == 0 ||
           std::strcmp(operator_view.boundary_kind, "poisson_dirichlet") == 0) &&
          std::strcmp(operator_view.gauge_policy, "none") == 0));
    if (assembly == nullptr || !assembly->floquet_sparse_operator_ready ||
        !nonzero_k || !poisson_policy_matches ||
        assembly->floquet_tangent_frames.empty() ||
        assembly->floquet_periodic_pairs.empty() ||
        assembly->floquet_full_field_blocks.scalar_operator == nullptr ||
        assembly->floquet_full_field_blocks.scalar_constraint == nullptr ||
        assembly->floquet_full_field_blocks.tangent_source == nullptr ||
        assembly->floquet_full_field_blocks.tangent_constraint == nullptr ||
        !(std::isfinite(tolerance) && tolerance > 0.0)) {
        return diagnostics;
    }

    const std::uint64_t node_count = assembly->floquet_tangent_frames.size();
    const std::uint64_t full_q_count = 2u * node_count;
    const auto &blocks = assembly->floquet_full_field_blocks;
    const mfem::SparseMatrix &p_real = blocks.scalar_operator->real();
    const mfem::SparseMatrix &p_imag = blocks.scalar_operator->imag();
    const mfem::SparseMatrix &phi_c_real = blocks.scalar_constraint->real();
    const mfem::SparseMatrix &phi_c_imag = blocks.scalar_constraint->imag();
    const mfem::SparseMatrix &q_c_real = blocks.tangent_constraint->real();
    const mfem::SparseMatrix &q_c_imag = blocks.tangent_constraint->imag();
    const mfem::SparseMatrix &source_real = blocks.tangent_source->real();
    const mfem::SparseMatrix &source_imag = blocks.tangent_source->imag();
    const std::uint64_t full_phi_count =
        p_real.Height() > 0 ? static_cast<std::uint64_t>(p_real.Height()) : 0u;
    if (assembly->floquet_full_a_qq.row_count != full_q_count ||
        assembly->floquet_full_a_qq.column_count != full_q_count ||
        assembly->floquet_full_b_qq.row_count != full_q_count ||
        assembly->floquet_full_b_qq.column_count != full_q_count ||
        full_phi_count < node_count ||
        p_real.Height() != p_imag.Height() || p_real.Width() != p_imag.Width() ||
        p_real.Width() != static_cast<int>(full_phi_count) ||
        phi_c_real.Height() != phi_c_imag.Height() ||
        phi_c_real.Width() != phi_c_imag.Width() ||
        phi_c_real.Height() != static_cast<int>(full_phi_count) ||
        phi_c_real.Width() != static_cast<int>(phi_reduced.size()) ||
        q_c_real.Height() != q_c_imag.Height() || q_c_real.Width() != q_c_imag.Width() ||
        q_c_real.Height() != static_cast<int>(full_q_count) ||
        q_c_real.Width() != static_cast<int>(q_reduced.size()) ||
        source_real.Height() != source_imag.Height() ||
        source_real.Width() != source_imag.Width() ||
        source_real.Height() != static_cast<int>(full_phi_count) ||
        source_real.Width() != static_cast<int>(full_q_count) ||
        q_reduced.size() != operator_view.q_complex_dof_count ||
        phi_reduced.size() != operator_view.phi_dof_count ||
        assembly->floquet_periodic_pairs.empty()) {
        return diagnostics;
    }
    for (const FloquetDescriptorPeriodicPair &pair : assembly->floquet_periodic_pairs) {
        if (pair.node_a >= node_count || pair.node_b >= node_count ||
            pair.node_a == pair.node_b) {
            return diagnostics;
        }
    }
    diagnostics.available = true;
    diagnostics.gauge_policy_satisfied = true;

    const std::vector<Complex> q_full = mfem_complex_matvec(
        *blocks.tangent_constraint,
        q_reduced);
    const std::vector<Complex> phi_full = mfem_complex_matvec(
        *blocks.scalar_constraint,
        phi_reduced);
    const std::vector<Complex> a_qq_q = real_csr_matvec(
        assembly->floquet_full_a_qq,
        q_full);
    const std::vector<Complex> b_q = real_csr_matvec(
        assembly->floquet_full_b_qq,
        q_full);
    const std::vector<Complex> p_phi = mfem_complex_matvec(
        *blocks.scalar_operator,
        phi_full);
    const std::vector<Complex> source_q = mfem_complex_matvec(
        *blocks.tangent_source,
        q_full);
    const std::vector<Complex> source_adjoint_phi = mfem_complex_adjoint_matvec(
        *blocks.tangent_source,
        phi_full);
    if (q_full.size() != full_q_count || phi_full.size() != full_phi_count ||
        a_qq_q.size() != full_q_count || b_q.size() != full_q_count ||
        p_phi.size() != full_phi_count || source_q.size() != full_phi_count ||
        source_adjoint_phi.size() != full_q_count) {
        diagnostics.magnetic_relative_residual = std::numeric_limits<double>::infinity();
        diagnostics.potential_relative_residual = std::numeric_limits<double>::infinity();
        return diagnostics;
    }

    std::vector<Complex> magnetic_feedback(source_adjoint_phi.size(), Complex{});
    for (std::size_t index = 0u; index < magnetic_feedback.size(); ++index) {
        magnetic_feedback[index] = operator_view.mu0_T_m_A * source_adjoint_phi[index];
    }
    std::vector<Complex> magnetic_residual_full(full_q_count, Complex{});
    for (std::size_t index = 0u; index < magnetic_residual_full.size(); ++index) {
        magnetic_residual_full[index] =
            a_qq_q[index] + magnetic_feedback[index] - lambda * b_q[index];
    }
    std::vector<Complex> potential_residual_full(full_phi_count, Complex{});
    for (std::size_t index = 0u; index < potential_residual_full.size(); ++index) {
        potential_residual_full[index] = p_phi[index] - source_q[index];
    }

    const std::vector<Complex> projected_magnetic_residual = mfem_complex_adjoint_matvec(
        *blocks.tangent_constraint,
        magnetic_residual_full);
    const std::vector<Complex> projected_a_qq = mfem_complex_adjoint_matvec(
        *blocks.tangent_constraint,
        a_qq_q);
    const std::vector<Complex> projected_feedback = mfem_complex_adjoint_matvec(
        *blocks.tangent_constraint,
        magnetic_feedback);
    const std::vector<Complex> projected_b = mfem_complex_adjoint_matvec(
        *blocks.tangent_constraint,
        b_q);
    const std::vector<Complex> projected_potential_residual = mfem_complex_adjoint_matvec(
        *blocks.scalar_constraint,
        potential_residual_full);
    const std::vector<Complex> projected_p_phi = mfem_complex_adjoint_matvec(
        *blocks.scalar_constraint,
        p_phi);
    const std::vector<Complex> projected_source = mfem_complex_adjoint_matvec(
        *blocks.scalar_constraint,
        source_q);
    std::vector<Complex> projected_lambda_b(projected_b.size(), Complex{});
    for (std::size_t index = 0u; index < projected_lambda_b.size(); ++index) {
        projected_lambda_b[index] = lambda * projected_b[index];
    }
    diagnostics.magnetic_relative_residual = relative_residual(
        projected_magnetic_residual,
        projected_a_qq,
        projected_feedback,
        &projected_lambda_b);
    diagnostics.potential_relative_residual = relative_residual(
        projected_potential_residual,
        projected_p_phi,
        projected_source);

    long double scalar_difference_squared = 0.0L;
    long double scalar_scale_squared = 0.0L;
    long double tangent_difference_squared = 0.0L;
    long double tangent_scale_squared = 0.0L;
    long double cartesian_difference_squared = 0.0L;
    long double cartesian_scale_squared = 0.0L;
    double equilibrium_pair_residual = 0.0;
    std::size_t active_magnetic_pair_count = 0u;
    constexpr double min_scale = std::numeric_limits<double>::min();
    const auto phase_for_pair = [&assembly](const FloquetDescriptorPeriodicPair &pair) {
        const double argument =
            assembly->floquet_k_rad_per_m[0] * pair.translation_m[0] +
            assembly->floquet_k_rad_per_m[1] * pair.translation_m[1] +
            assembly->floquet_k_rad_per_m[2] * pair.translation_m[2];
        return std::polar(1.0, -argument);
    };
    for (const FloquetDescriptorPeriodicPair &pair : assembly->floquet_periodic_pairs) {
        const Complex phase = phase_for_pair(pair);
        const Complex phi_a = phi_full[static_cast<std::size_t>(pair.node_a)];
        const Complex phi_b = phi_full[static_cast<std::size_t>(pair.node_b)];
        const Complex phi_expected = phase * phi_a;
        scalar_difference_squared += static_cast<long double>(std::norm(phi_b - phi_expected));
        scalar_scale_squared += static_cast<long double>(std::norm(phi_b) + std::norm(phi_expected));
        if (!pair.magnetic_active) {
            continue;
        }
        ++active_magnetic_pair_count;
        const TangentFrameNode &frame_a =
            assembly->floquet_tangent_frames[static_cast<std::size_t>(pair.node_a)];
        const TangentFrameNode &frame_b =
            assembly->floquet_tangent_frames[static_cast<std::size_t>(pair.node_b)];
        const Complex qa[2] = {
            q_full[static_cast<std::size_t>(2u * pair.node_a)],
            q_full[static_cast<std::size_t>(2u * pair.node_a + 1u)]};
        const Complex qb[2] = {
            q_full[static_cast<std::size_t>(2u * pair.node_b)],
            q_full[static_cast<std::size_t>(2u * pair.node_b + 1u)]};
        double equilibrium_difference_squared = 0.0;
        double equilibrium_scale_squared = 0.0;
        for (int axis = 0; axis < 3; ++axis) {
            const double difference = frame_b.m[axis] - frame_a.m[axis];
            equilibrium_difference_squared += difference * difference;
            equilibrium_scale_squared +=
                frame_a.m[axis] * frame_a.m[axis] + frame_b.m[axis] * frame_b.m[axis];
        }
        const double pair_equilibrium_residual =
            std::sqrt(equilibrium_difference_squared) /
            std::max(std::sqrt(equilibrium_scale_squared), min_scale);
        equilibrium_pair_residual = std::max(
            equilibrium_pair_residual,
            pair_equilibrium_residual);
        Complex cartesian_a[3] = {Complex{}, Complex{}, Complex{}};
        Complex cartesian_b[3] = {Complex{}, Complex{}, Complex{}};
        for (int axis = 0; axis < 3; ++axis) {
            cartesian_a[axis] = frame_a.e1[axis] * qa[0] + frame_a.e2[axis] * qa[1];
            cartesian_b[axis] = frame_b.e1[axis] * qb[0] + frame_b.e2[axis] * qb[1];
        }
        for (int row = 0; row < 2; ++row) {
            Complex expected = Complex{};
            const double *basis_b = row == 0 ? frame_b.e1 : frame_b.e2;
            for (int column = 0; column < 2; ++column) {
                const double *basis_a = column == 0 ? frame_a.e1 : frame_a.e2;
                const double rotation =
                    basis_b[0] * basis_a[0] + basis_b[1] * basis_a[1] +
                    basis_b[2] * basis_a[2];
                expected += phase * rotation * qa[column];
            }
            tangent_difference_squared += static_cast<long double>(std::norm(qb[row] - expected));
            tangent_scale_squared +=
                static_cast<long double>(std::norm(qb[row]) + std::norm(expected));
        }
        for (int axis = 0; axis < 3; ++axis) {
            const Complex expected = phase * cartesian_a[axis];
            cartesian_difference_squared +=
                static_cast<long double>(std::norm(cartesian_b[axis] - expected));
            cartesian_scale_squared += static_cast<long double>(
                std::norm(cartesian_b[axis]) + std::norm(expected));
        }
    }
    const auto normalized_pair_residual = [](long double difference, long double scale) {
        if (!std::isfinite(static_cast<double>(difference)) ||
            !std::isfinite(static_cast<double>(scale))) {
            return std::numeric_limits<double>::infinity();
        }
        if (!(scale > 0.0L)) {
            return difference == 0.0L
                ? 0.0
                : std::numeric_limits<double>::infinity();
        }
        return std::sqrt(static_cast<double>(difference / scale));
    };
    diagnostics.scalar_phase_seam_relative_residual = normalized_pair_residual(
        scalar_difference_squared,
        scalar_scale_squared);
    diagnostics.tangent_frame_seam_relative_residual = normalized_pair_residual(
        tangent_difference_squared,
        tangent_scale_squared);
    diagnostics.cartesian_magnetic_seam_relative_residual = normalized_pair_residual(
        cartesian_difference_squared,
        cartesian_scale_squared);
    diagnostics.equilibrium_pair_relative_residual = equilibrium_pair_residual;
    const auto below_tolerance = [tolerance](double value) {
        return std::isfinite(value) && value >= 0.0 && value <= tolerance;
    };
    diagnostics.seam_frame_certified =
        active_magnetic_pair_count > 0u &&
        below_tolerance(diagnostics.scalar_phase_seam_relative_residual) &&
        below_tolerance(diagnostics.tangent_frame_seam_relative_residual) &&
        below_tolerance(diagnostics.cartesian_magnetic_seam_relative_residual) &&
        below_tolerance(diagnostics.equilibrium_pair_relative_residual);
    diagnostics.full_descriptor_certified =
        diagnostics.gauge_policy_satisfied &&
        below_tolerance(diagnostics.magnetic_relative_residual) &&
        below_tolerance(diagnostics.potential_relative_residual) &&
        diagnostics.seam_frame_certified;
    if (diagnostics.full_descriptor_certified && cartesian_delta_m != nullptr) {
        cartesian_delta_m->resize(3u * node_count);
        for (std::size_t node = 0; node < node_count; ++node) {
            const auto &frame = assembly->floquet_tangent_frames[node];
            for (int component = 0; component < 3; ++component) {
                (*cartesian_delta_m)[3u * node + component] =
                    frame.e1[component] * q_full[2u * node] +
                    frame.e2[component] * q_full[2u * node + 1u];
            }
        }
    }
    return diagnostics;
}

#endif // FULLMAG_HAS_MFEM_STACK

#if FULLMAG_FEM_WITH_SLEPC

// PETSc compares the explicitly rebuilt residual at a restart against the
// residual at the beginning of the preceding cycle.  The real-split Schur
// action can reach roundoff with a bounded transient increase in that rebuilt
// residual.  The signed-path pilots observed discrepancy ratios of 1.045 and
// 1.362 relative to the complete cycle-start residual.  Permit at most twice
// that residual, then restart from the explicitly rebuilt vector.  This does
// not relax convergence: KSP remains error-if-not-converged and independent
// shifted-system and original-descriptor residuals remain mandatory below.
constexpr PetscInt kFloquetShiftedGmresDefaultRestart = 8;
// Materializing the exact Schur action is bounded to the small validation
// systems for which it is inexpensive.  It gives shift-invert an LU
// preconditioner containing the dynamic-demag feedback that the sparse
// magnetic-only approximation omits.  Larger production systems retain the
// sparse approximation until a scalable block preconditioner is available.
constexpr PetscInt kFloquetExactSchurPreconditionerMaxDimension = 512;

#if defined(PETSC_USE_COMPLEX)
// The modal production contract uses a real PETSc build and performs the
// complex Floquet algebra in a real split.  A complex PETSc build would make
// the pair-vector interpretation ambiguous, so fail explicitly.
#endif

// Retain one bounded diagnostic sample; estimates are not accepted modes.
PetscErrorCode monitor_native_floquet_eps(
    EPS, PetscInt iteration, PetscInt converged,
    PetscScalar[], PetscScalar[], PetscReal estimates[], PetscInt count,
    void *raw_result)
{
    if (raw_result == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    auto *result = static_cast<SLEPcTinyGyrotropicModalEigenResult *>(raw_result);
    result->eps_monitor_iteration = static_cast<int>(iteration);
    result->eps_first_unconverged_error_estimate =
        estimates != nullptr && converged >= 0 && converged < count
            ? static_cast<double>(estimates[converged])
            : std::numeric_limits<double>::quiet_NaN();
    return 0;
}

struct NativeFloquetEpsCancellationContext {
    void *user_data = nullptr;
    int (*cancel_requested)(void *user_data) = nullptr;
    bool observed = false;
};

PetscErrorCode stop_native_floquet_eps(
    EPS eps,
    PetscInt iteration,
    PetscInt max_iterations,
    PetscInt converged,
    PetscInt requested,
    EPSConvergedReason *reason,
    void *raw_context)
{
    if (reason == nullptr || raw_context == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    PetscErrorCode error = EPSStoppingBasic(
        eps,
        iteration,
        max_iterations,
        converged,
        requested,
        reason,
        nullptr);
    // Preserve solver failures, but observe cancellation on the final
    // successful iteration too. Completion must not skip a one-shot request
    // that becomes visible in this stopping callback.
    if (error != 0 || *reason < 0) {
        return error;
    }
    auto *context =
        static_cast<NativeFloquetEpsCancellationContext *>(raw_context);
    if (context->cancel_requested != nullptr &&
        context->cancel_requested(context->user_data) != 0) {
        context->observed = true;
        *reason = EPS_CONVERGED_USER;
    }
    return 0;
}

struct NativeFloquetMatShellContext {
    std::shared_ptr<FloquetPhiBackingStorageTestBuffers> phi_test_storage;
    std::uint64_t factor_snapshot_attempt_scope_id = 0;
    Mat a_qq = nullptr;
    Mat rotated_a_qq = nullptr;
    Mat a_qphi = nullptr;
    Mat a_phiq = nullptr;
    Mat p = nullptr;
    KSP p_ksp = nullptr;
    Vec phi_rhs = nullptr;
    Vec phi_solution = nullptr;
    Vec feedback = nullptr;
    Vec q_physical_real = nullptr;
    Vec q_physical_imag = nullptr;
    PetscInt q_split_count = 0;
    PetscInt q_complex_count = 0;
    PetscInt phi_split_count = 0;
    int phase_sign = 1;
    char error_message[256]{};
};

bool create_floquet_phi_vectors(NativeFloquetMatShellContext *context) noexcept
{
    auto *harness = active_phi_backing_storage_test_harness;
    if (harness == nullptr) {
        // Preserve the existing production ownership path exactly.
        return VecCreateSeq(PETSC_COMM_SELF, context->phi_split_count, &context->phi_rhs) == 0 &&
            VecCreateSeq(PETSC_COMM_SELF, context->phi_split_count, &context->phi_solution) == 0;
    }
    harness->factory_bound = false;
    harness->before_snapshot_available = false;
    harness->reason = "production_phi_host_factory_failed";
    if (!std::is_same<PetscScalar, double>::value || context->phi_split_count <= 0 ||
        context->phi_split_count > 512) {
        harness->reason = "production_phi_host_factory_requires_bounded_real_double";
        return false;
    }
    try {
        auto storage = std::make_shared<FloquetPhiBackingStorageTestBuffers>();
        storage->rhs.resize(static_cast<std::size_t>(context->phi_split_count), 0.0);
        storage->solution.resize(static_cast<std::size_t>(context->phi_split_count), 0.0);
        // Bind owner BEFORE creating Vec so partial setup/retained graph always
        // owns the backing allocation. The fixture also receives shared ownership.
        context->phi_test_storage = storage;
        harness->storage = storage;
        harness->scalar_bytes = sizeof(PetscScalar);
        if (VecCreateSeqWithArray(PETSC_COMM_SELF, 1, context->phi_split_count,
                reinterpret_cast<const PetscScalar *>(storage->rhs.data()), &context->phi_rhs) != 0 ||
            VecCreateSeqWithArray(PETSC_COMM_SELF, 1, context->phi_split_count,
                reinterpret_cast<const PetscScalar *>(storage->solution.data()), &context->phi_solution) != 0) {
            return false;
        }
        harness->factory_bound = true;
        harness->reason = "production_phi_external_host_buffers_bound";
        return true;
    } catch (...) {
        harness->reason = "production_phi_host_factory_allocation_failed";
        return false;
    }
}

void snapshot_floquet_phi_backing_bytes_before_observation(
    const NativeFloquetMatShellContext *context) noexcept
{
    auto *harness = active_phi_backing_storage_test_harness;
    if (harness == nullptr) {
        return;
    }
    harness->before_snapshot_available = false;
    if (context == nullptr || !harness->factory_bound || !harness->storage ||
        context->phi_test_storage != harness->storage ||
        harness->scalar_bytes != sizeof(double) ||
        harness->storage->rhs.size() != static_cast<std::size_t>(context->phi_split_count) ||
        harness->storage->solution.size() != harness->storage->rhs.size()) {
        harness->reason = "production_phi_before_snapshot_binding_unavailable";
        return;
    }
    try {
        const std::size_t bytes = harness->storage->rhs.size() * sizeof(double);
        harness->rhs_before.resize(bytes);
        harness->solution_before.resize(bytes);
        // Read the externally owned production backing arrays directly: no Vec
        // getter/array lease and no pointer retained from a PETSc read operation.
        std::memcpy(harness->rhs_before.data(), harness->storage->rhs.data(), bytes);
        std::memcpy(harness->solution_before.data(), harness->storage->solution.data(), bytes);
        harness->before_snapshot_available = true;
        harness->reason = "production_phi_whole_backing_bytes_snapshotted";
    } catch (...) {
        harness->reason = "production_phi_before_snapshot_allocation_failed";
    }
}
LivePcluShiftConfiguration query_live_pclu_shift_configuration(
    PC live_pc) noexcept;

struct LastFloquetShiftedSolveSnapshot {
    KSP inner_ksp = nullptr; // Borrowed from the certified recovery owner.
    detail::FloquetShiftedKspCertifiedRecoveryContext *certified_recovery = nullptr;
    Mat shifted_operator = nullptr; // Owns one PETSc reference.
    Vec rhs = nullptr;
    Vec solution = nullptr;
    Vec true_residual = nullptr;
    bool available = false;
    bool monitor_registered = false;
    std::uint64_t monitor_observation_count = 0;
    bool monitor_last_iteration_available = false;
    std::int64_t monitor_last_iteration = 0;
    bool monitor_recursive_residual_available = false;
    double monitor_recursive_residual_norm =
        std::numeric_limits<double>::quiet_NaN();
    bool monitor_last_reason_available = false;
    int monitor_last_observed_reason = 0;
    LivePcluMonitorObservation live_pclu_configuration_during_ksp_monitor{};
    int true_residual_sample_count = 0;
    int true_residual_measurement_failure_count = 0;
    double maximum_true_relative_residual = 0.0;
    std::uint64_t criterion_solve_count = 0;
    std::uint64_t criterion_measured_count = 0;
    std::uint64_t criterion_violation_count = 0;
    std::uint64_t criterion_unavailable_count = 0;
    double criterion_maximum_tolerance_ratio = 0.0;
    bool transport_reason_available = false;
    int transport_reason = 0;
    PetscReal expected_rtol = 0.0;
    PetscReal expected_atol = 0.0;
};

PetscErrorCode capture_last_floquet_shifted_solve(
    KSP ksp, Vec rhs, Vec solution, void *raw_snapshot)
{
    auto *snapshot = static_cast<LastFloquetShiftedSolveSnapshot *>(raw_snapshot);
    if (snapshot == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    const auto *owner_state =
        detail::floquet_shifted_ksp_certified_recovery_snapshot(
            snapshot->certified_recovery);
    if (owner_state != nullptr && owner_state->unsafe) {
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    ++snapshot->criterion_solve_count;
    snapshot->available = false;
    Mat shifted_operator = nullptr;
    if (rhs == nullptr || solution == nullptr ||
        KSPGetOperators(ksp, &shifted_operator, nullptr) != 0 ||
        shifted_operator == nullptr ||
        (snapshot->rhs == nullptr && VecDuplicate(rhs, &snapshot->rhs) != 0) ||
        (snapshot->solution == nullptr &&
         VecDuplicate(solution, &snapshot->solution) != 0) ||
        VecCopy(rhs, snapshot->rhs) != 0 ||
        VecCopy(solution, snapshot->solution) != 0) {
        ++snapshot->true_residual_measurement_failure_count;
        ++snapshot->criterion_unavailable_count;
        return 0; // A diagnostic failure must not alter the eigensolve.
    }
    if (snapshot->shifted_operator != shifted_operator) {
        if (PetscObjectReference(
                reinterpret_cast<PetscObject>(shifted_operator)) != 0) {
            ++snapshot->true_residual_measurement_failure_count;
            ++snapshot->criterion_unavailable_count;
            return 0;
        }
        Mat previous = snapshot->shifted_operator;
        snapshot->shifted_operator = shifted_operator;
        if (previous != nullptr) {
            MatDestroy(&previous);
        }
    }
    snapshot->available = true;
    PetscReal rhs_norm = 0.0;
    PetscReal residual_norm = 0.0;
    const bool measured =
        (snapshot->true_residual != nullptr ||
         VecDuplicate(rhs, &snapshot->true_residual) == 0) &&
        MatMult(shifted_operator, solution, snapshot->true_residual) == 0 &&
        VecAYPX(snapshot->true_residual, -1.0, rhs) == 0 &&
        VecNorm(rhs, NORM_2, &rhs_norm) == 0 &&
        VecNorm(snapshot->true_residual, NORM_2, &residual_norm) == 0 &&
        std::isfinite(static_cast<double>(rhs_norm)) &&
        std::isfinite(static_cast<double>(residual_norm));
    if (measured) {
        const double relative_residual =
            static_cast<double>(residual_norm) /
            std::max(static_cast<double>(rhs_norm),
                     std::numeric_limits<double>::min());
        snapshot->maximum_true_relative_residual = std::max(
            snapshot->maximum_true_relative_residual, relative_residual);
        ++snapshot->true_residual_sample_count;
    } else {
        ++snapshot->true_residual_measurement_failure_count;
    }
    // Observe the true criterion for EACH solve, not just the last RHS.
    // This is diagnostic-only: it does not change KSP convergence or EPS.
    PetscBool initial_guess_nonzero = PETSC_TRUE;
    PetscReal actual_rtol = 0.0;
    PetscReal actual_atol = 0.0;
    PCSide actual_side = PC_SIDE_DEFAULT;
    KSPNormType actual_norm = KSP_NORM_DEFAULT;
    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    const auto *certificate =
        detail::floquet_shifted_ksp_certified_recovery_snapshot(
            snapshot->certified_recovery);
    const bool certified_transport = certificate != nullptr;
    KSP configuration_ksp = certified_transport ? snapshot->inner_ksp : ksp;
    // Count only completed ST actions. Failed inner attempts and their negative
    // reasons belong to recovery provenance, not the final returned certificate.
    const bool criterion_available = measured &&
        configuration_ksp != nullptr &&
        KSPGetInitialGuessNonzero(ksp, &initial_guess_nonzero) == 0 &&
        initial_guess_nonzero == PETSC_FALSE &&
        KSPGetTolerances(configuration_ksp, &actual_rtol, &actual_atol, nullptr, nullptr) == 0 &&
        std::isfinite(static_cast<double>(actual_rtol)) && actual_rtol > 0.0 &&
        std::isfinite(static_cast<double>(actual_atol)) && actual_atol >= 0.0 &&
        actual_rtol == snapshot->expected_rtol &&
        actual_atol == snapshot->expected_atol &&
        KSPGetPCSide(configuration_ksp, &actual_side) == 0 && actual_side == PC_RIGHT &&
        KSPGetNormType(configuration_ksp, &actual_norm) == 0 &&
        actual_norm == KSP_NORM_UNPRECONDITIONED &&
        KSPGetConvergedReason(ksp, &reason) == 0 &&
        (!certified_transport || (certificate->last_certified && !certificate->unsafe));
    const double relative_threshold =
        static_cast<double>(actual_rtol) * static_cast<double>(rhs_norm);
    const double threshold = std::max(static_cast<double>(actual_atol),
                                      relative_threshold);
    if (!criterion_available || !std::isfinite(relative_threshold) ||
        !std::isfinite(threshold)) {
        ++snapshot->criterion_unavailable_count;
        return 0;
    }
    ++snapshot->criterion_measured_count;
    if (certified_transport) {
        snapshot->transport_reason_available = true;
        snapshot->transport_reason = static_cast<int>(reason);
    }
    if (reason <= 0 || static_cast<double>(residual_norm) > threshold) {
        ++snapshot->criterion_violation_count;
    }
    // A zero RHS/zero threshold requires an EXACT zero absolute residual.
    const double ratio = threshold > 0.0
        ? static_cast<double>(residual_norm) / threshold
        : (residual_norm == 0.0 ? 0.0
                               : std::numeric_limits<double>::infinity());
    snapshot->criterion_maximum_tolerance_ratio = std::max(
        snapshot->criterion_maximum_tolerance_ratio, ratio);
    return 0;
}

PetscErrorCode capture_floquet_shifted_ksp_progress(
    KSP ksp, PetscInt iteration, PetscReal recursive_residual_norm,
    void *raw_snapshot)
{
    auto *snapshot = static_cast<LastFloquetShiftedSolveSnapshot *>(raw_snapshot);
    if (snapshot == nullptr) {
        return 0; // A diagnostic callback must never alter KSP behavior.
    }

    ++snapshot->monitor_observation_count;
    snapshot->monitor_last_iteration_available = iteration >= 0;
    snapshot->monitor_last_iteration = snapshot->monitor_last_iteration_available
        ? static_cast<std::int64_t>(iteration)
        : 0;
    snapshot->monitor_recursive_residual_available =
        std::isfinite(static_cast<double>(recursive_residual_norm)) &&
        recursive_residual_norm >= 0.0;
    snapshot->monitor_recursive_residual_norm =
        snapshot->monitor_recursive_residual_available
            ? static_cast<double>(recursive_residual_norm)
            : std::numeric_limits<double>::quiet_NaN();

    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    snapshot->monitor_last_reason_available =
        ksp != nullptr && KSPGetConvergedReason(ksp, &reason) == 0;
    snapshot->monitor_last_observed_reason =
        snapshot->monitor_last_reason_available
            ? static_cast<int>(reason)
            : 0;

    auto &live_pclu_observation =
        snapshot->live_pclu_configuration_during_ksp_monitor;
    if (live_pclu_observation.requested) {
        ++live_pclu_observation.query_count;
        live_pclu_observation.callback_ordinal_available =
            snapshot->monitor_observation_count > 0u;
        live_pclu_observation.callback_ordinal =
            snapshot->monitor_observation_count;
        live_pclu_observation.iteration_available = iteration >= 0;
        live_pclu_observation.iteration = iteration >= 0
            ? static_cast<std::int64_t>(iteration)
            : -1;
        PC live_pc = nullptr;
        const PetscErrorCode ksp_get_pc_error = ksp != nullptr
            ? KSPGetPC(ksp, &live_pc)
            : PETSC_ERR_ARG_NULL;
        live_pclu_observation.ksp_get_pc_error_code_available = true;
        live_pclu_observation.ksp_get_pc_error_code =
            static_cast<int>(ksp_get_pc_error);
        if (ksp_get_pc_error == PETSC_SUCCESS) {
            live_pclu_observation.configuration =
                query_live_pclu_shift_configuration(live_pc);
        } else {
            LivePcluShiftConfiguration configuration{};
            configuration.status = "unavailable";
            configuration.reason = "live_ksp_pc_query_failed";
            live_pclu_observation.configuration = configuration;
        }
    }
    return 0;
}

void copy_native_floquet_error(
    NativeFloquetMatShellContext *context,
    const char *message) noexcept
{
    if (context == nullptr) {
        return;
    }
    std::strncpy(
        context->error_message,
        message != nullptr ? message : "",
        sizeof(context->error_message) - 1u);
    context->error_message[sizeof(context->error_message) - 1u] = '\0';
}

bool create_real_split_matrix(
    const PoissonAirboxSharedDomainComplexCsrMatrix &source,
    Mat *out_matrix,
    int rotation_sign = 0)
{
    if (out_matrix == nullptr || source.row_count == 0u || source.column_count == 0u ||
        (rotation_sign != -1 && rotation_sign != 0 && rotation_sign != 1) ||
        source.row_count > static_cast<std::uint64_t>(
            std::numeric_limits<PetscInt>::max() / 2) ||
        source.column_count > static_cast<std::uint64_t>(
            std::numeric_limits<PetscInt>::max() / 2) ||
        source.row_offsets.size() != static_cast<std::size_t>(source.row_count + 1u)) {
        return false;
    }
    const PetscInt rows = static_cast<PetscInt>(2u * source.row_count);
    const PetscInt columns = static_cast<PetscInt>(2u * source.column_count);
    std::vector<PetscInt> row_nonzeros(static_cast<std::size_t>(rows), 0);
    for (std::uint64_t row = 0u; row < source.row_count; ++row) {
        const std::uint64_t nnz =
            source.row_offsets[static_cast<std::size_t>(row + 1u)] -
            source.row_offsets[static_cast<std::size_t>(row)];
        if (nnz > static_cast<std::uint64_t>(
                std::numeric_limits<PetscInt>::max() / 2)) {
            return false;
        }
        row_nonzeros[static_cast<std::size_t>(row)] = static_cast<PetscInt>(2u * nnz);
        row_nonzeros[static_cast<std::size_t>(source.row_count + row)] =
            static_cast<PetscInt>(2u * nnz);
    }
    if (MatCreateSeqAIJ(
            PETSC_COMM_SELF,
            rows,
            columns,
            0,
            row_nonzeros.data(),
            out_matrix) != 0) {
        return false;
    }
    if (MatSetOption(*out_matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != 0) {
        MatDestroy(out_matrix);
        return false;
    }
    const PetscInt column_base = static_cast<PetscInt>(source.column_count);
    const PetscInt row_base = static_cast<PetscInt>(source.row_count);
    for (std::uint64_t row = 0u; row < source.row_count; ++row) {
        for (std::uint32_t entry = source.row_offsets[static_cast<std::size_t>(row)];
             entry < source.row_offsets[static_cast<std::size_t>(row + 1u)];
             ++entry) {
            const auto value = source.values[entry];
            const double block_real = rotation_sign == 0
                ? value.real()
                : static_cast<double>(rotation_sign) * value.imag();
            const double block_imag = rotation_sign == 0
                ? value.imag()
                : -static_cast<double>(rotation_sign) * value.real();
            const PetscInt petsc_row = static_cast<PetscInt>(row);
            const PetscInt petsc_column =
                static_cast<PetscInt>(source.column_indices[entry]);
            if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
                MatDestroy(out_matrix);
                return false;
            }
            if (block_real != 0.0 &&
                (MatSetValue(
                     *out_matrix,
                     petsc_row,
                     petsc_column,
                     static_cast<PetscScalar>(block_real),
                     ADD_VALUES) != 0 ||
                 MatSetValue(
                     *out_matrix,
                     petsc_row + row_base,
                     petsc_column + column_base,
                     static_cast<PetscScalar>(block_real),
                     ADD_VALUES) != 0)) {
                MatDestroy(out_matrix);
                return false;
            }
            if (block_imag != 0.0 &&
                (MatSetValue(
                     *out_matrix,
                     petsc_row,
                     petsc_column + column_base,
                     static_cast<PetscScalar>(-block_imag),
                     ADD_VALUES) != 0 ||
                 MatSetValue(
                     *out_matrix,
                     petsc_row + row_base,
                     petsc_column,
                     static_cast<PetscScalar>(block_imag),
                     ADD_VALUES) != 0)) {
                MatDestroy(out_matrix);
                return false;
            }
        }
    }
    if (MatAssemblyBegin(*out_matrix, MAT_FINAL_ASSEMBLY) != 0 ||
        MatAssemblyEnd(*out_matrix, MAT_FINAL_ASSEMBLY) != 0) {
        MatDestroy(out_matrix);
        return false;
    }
    return true;
}

// Build the shifted right preconditioner without replacing the matrix-free
// eigensolver operator. Small validation systems materialize the exact Schur
// action (cached across NEV-refill retries at the same scale); larger systems
// retain the sparse magnetic-only approximation.
bool create_native_floquet_shifted_preconditioner(
    Mat schur_shell,
    Mat rotated_a_qq,
    Mat gyrotropic,
    PetscScalar shift,
    Mat *cached_exact_schur,
    double current_normalization_scale,
    double *cached_exact_schur_scale,
    Mat *out_matrix,
    double *normalization_scale,
    bool *exact_schur_materialized)
{
    if (schur_shell == nullptr || rotated_a_qq == nullptr || gyrotropic == nullptr ||
        out_matrix == nullptr || normalization_scale == nullptr ||
        exact_schur_materialized == nullptr) {
        return false;
    }
    *out_matrix = nullptr;
    *normalization_scale = 1.0;
    *exact_schur_materialized = false;
    PetscInt row_count = 0;
    PetscInt column_count = 0;
    if (MatGetSize(schur_shell, &row_count, &column_count) != 0 ||
        row_count <= 0 || row_count != column_count) {
        return false;
    }
    if (row_count <= kFloquetExactSchurPreconditionerMaxDimension) {
        if (cached_exact_schur != nullptr && cached_exact_schur_scale != nullptr) {
            if (*cached_exact_schur == nullptr ||
                *cached_exact_schur_scale != current_normalization_scale) {
                if (*cached_exact_schur != nullptr) {
                    MatDestroy(cached_exact_schur);
                }
                if (MatComputeOperator(schur_shell, MATAIJ, cached_exact_schur) != 0) {
                    return false;
                }
                *cached_exact_schur_scale = current_normalization_scale;
            }
            if (MatDuplicate(*cached_exact_schur, MAT_COPY_VALUES, out_matrix) != 0) {
                return false;
            }
        } else if (MatComputeOperator(schur_shell, MATAIJ, out_matrix) != 0) {
            return false;
        }
        *exact_schur_materialized = true;
    } else if (MatDuplicate(rotated_a_qq, MAT_COPY_VALUES, out_matrix) != 0) {
        return false;
    }
    if (
        MatAXPY(
            *out_matrix,
            static_cast<PetscScalar>(-shift),
            gyrotropic,
            DIFFERENT_NONZERO_PATTERN) != 0 ||
        // The real-frequency rotation can leave a zero diagonal in the
        // magnetic block.  PETSc's sparse LU requires every row to have a
        // diagonal slot, even when its value is zero.  Insert zero-valued
        // structural entries without changing the preconditioner values.
        MatSetOption(*out_matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != 0 ||
        MatSetOption(*out_matrix, MAT_IGNORE_ZERO_ENTRIES, PETSC_FALSE) != 0) {
        if (*out_matrix != nullptr) {
            MatDestroy(out_matrix);
        }
        return false;
    }
    PetscInt row_begin = 0;
    PetscInt row_end = 0;
    if (MatGetOwnershipRange(*out_matrix, &row_begin, &row_end) != 0) {
        MatDestroy(out_matrix);
        return false;
    }
    for (PetscInt row = row_begin; row < row_end; ++row) {
        if (MatSetValue(*out_matrix, row, row, static_cast<PetscScalar>(0.0), ADD_VALUES) != 0) {
            MatDestroy(out_matrix);
            return false;
        }
    }
    if (MatAssemblyBegin(*out_matrix, MAT_FINAL_ASSEMBLY) != 0 ||
        MatAssemblyEnd(*out_matrix, MAT_FINAL_ASSEMBLY) != 0) {
        if (*out_matrix != nullptr) {
            MatDestroy(out_matrix);
        }
        return false;
    }
    PetscReal matrix_norm = 0.0;
    if (MatNorm(*out_matrix, NORM_INFINITY, &matrix_norm) != 0 ||
        !std::isfinite(static_cast<double>(matrix_norm)) || matrix_norm <= 0.0) {
        MatDestroy(out_matrix);
        return false;
    }
    const double scale = 1.0 / static_cast<double>(matrix_norm);
    if (!std::isfinite(scale) || MatScale(*out_matrix, static_cast<PetscScalar>(scale)) != 0) {
        MatDestroy(out_matrix);
        return false;
    }
    // Scaling a right preconditioner by a nonzero scalar leaves the shifted
    // eigensolver operator and its eigenfrequencies unchanged.  It prevents
    // PETSc's absolute LU zero-pivot threshold from rejecting SI-sized FEM
    // coefficients before GMRES can apply the actual Schur complement.
    *normalization_scale = scale;
    return true;
}

// Exact augmented shift-invert factorization for the Floquet Schur pencil
// (note 0830, eq-poisson-airbox-augmented-shift):
// Left-multiplying the top block row of [[R A_qq - tau G, R A_qphi], [A_phiq, P]]
// by R^T (R^T R = I) yields the real-symmetric system:
//   K_sym = [[A_qq - tau R^T G, A_qphi], [-scale*mu0 A_phiq, -scale*mu0 P]]
// with RHS [R^T b; 0], unlocking MUMPS symmetric indefinite LDL^T with
// diagonal congruence equilibration (O-1/R-7).
AugmentedShiftSolver *create_native_floquet_augmented_shift_solver(
    const NativeFloquetMatShellContext &context,
    Mat gyrotropic,
    PetscScalar shift,
    double normalization_scale,
    double mu0_t_m_a,
    std::vector<std::unique_ptr<AugmentedShiftSolver, AugmentedShiftSolverDeleter>> *owners)
{
    if (owners == nullptr || gyrotropic == nullptr || context.a_qq == nullptr ||
        context.a_qphi == nullptr || context.a_phiq == nullptr || context.p == nullptr ||
        context.q_complex_count <= 0 ||
        context.q_split_count != 2 * context.q_complex_count ||
        (context.phase_sign != 1 && context.phase_sign != -1)) {
        return nullptr;
    }
    const PetscInt complex_count = context.q_complex_count;
    const PetscScalar sign = static_cast<PetscScalar>(context.phase_sign);
    Mat rotation_t = nullptr;
    Mat rotated_gyrotropic = nullptr;
    Mat shifted_block = nullptr;
    // (R^T y)_re = -s * y_im and (R^T y)_im = +s * y_re.
    bool built = MatCreateSeqAIJ(
        PETSC_COMM_SELF, context.q_split_count, context.q_split_count,
        1, nullptr, &rotation_t) == 0;
    for (PetscInt index = 0; built && index < complex_count; ++index) {
        built = MatSetValue(rotation_t, index, complex_count + index, -sign,
                            INSERT_VALUES) == 0 &&
            MatSetValue(rotation_t, complex_count + index, index, sign,
                        INSERT_VALUES) == 0;
    }
    built = built &&
        MatAssemblyBegin(rotation_t, MAT_FINAL_ASSEMBLY) == 0 &&
        MatAssemblyEnd(rotation_t, MAT_FINAL_ASSEMBLY) == 0 &&
        MatMatMult(rotation_t, gyrotropic, MAT_INITIAL_MATRIX, PETSC_DEFAULT,
                   &rotated_gyrotropic) == 0 &&
        MatDuplicate(context.a_qq, MAT_COPY_VALUES, &shifted_block) == 0 &&
        MatAXPY(shifted_block, -shift, rotated_gyrotropic, DIFFERENT_NONZERO_PATTERN) == 0;
    const double pot_row_scale =
        (std::isfinite(normalization_scale) && normalization_scale > 0.0 &&
         std::isfinite(mu0_t_m_a) && mu0_t_m_a > 0.0)
            ? (-normalization_scale * mu0_t_m_a)
            : 0.0;
    std::unique_ptr<AugmentedShiftSolver, AugmentedShiftSolverDeleter> solver;
    if (built) {
        solver.reset(new (std::nothrow) AugmentedShiftSolver{});
        built = solver != nullptr &&
            create_augmented_shift_solver_from_blocks(
                shifted_block,
                context.a_qphi,
                context.a_phiq,
                context.p,
                solver.get(),
                pot_row_scale,
                context.phase_sign);
    }
    if (shifted_block != nullptr) {
        MatDestroy(&shifted_block);
    }
    if (rotated_gyrotropic != nullptr) {
        MatDestroy(&rotated_gyrotropic);
    }
    if (rotation_t != nullptr) {
        MatDestroy(&rotation_t);
    }
    if (!built) {
        std::fprintf(
            stderr,
            "Floquet modal: augmented exact shift factorization unavailable; "
            "using the magnetic-only preconditioner\n");
        return nullptr;
    }
    owners->push_back(std::move(solver));
    return owners->back().get();
}

// R-7: Rescale freshly from unscaled raw matrices when available so repeated
// window shifts in ReusableFloquetWindowState never accumulate in-place
// floating-point drift.
bool normalize_native_floquet_pencil(
    NativeFloquetMatShellContext *context,
    Mat gyrotropic,
    Mat raw_a_qq,
    Mat raw_rotated_a_qq,
    Mat raw_a_qphi,
    Mat raw_gyrotropic,
    PetscReal target_shift,
    double *normalization_scale)
{
    if (context == nullptr || gyrotropic == nullptr || normalization_scale == nullptr ||
        raw_a_qq == nullptr || raw_rotated_a_qq == nullptr ||
        raw_a_qphi == nullptr || raw_gyrotropic == nullptr ||
        !std::isfinite(static_cast<double>(target_shift))) {
        return false;
    }
    PetscReal magnetic_norm = 0.0;
    PetscReal gyrotropic_norm = 0.0;
    if (MatNorm(raw_a_qq, NORM_INFINITY, &magnetic_norm) != 0 ||
        MatNorm(raw_gyrotropic, NORM_INFINITY, &gyrotropic_norm) != 0) {
        return false;
    }
    const double scale_reference = std::max({
        static_cast<double>(magnetic_norm),
        static_cast<double>(gyrotropic_norm),
        std::abs(static_cast<double>(target_shift)) *
            static_cast<double>(gyrotropic_norm)});
    if (!std::isfinite(scale_reference) || scale_reference <= 0.0) {
        return false;
    }
    const double scale = 1.0 / scale_reference;
    if (!std::isfinite(scale) || scale <= 0.0) {
        return false;
    }
    if (MatCopy(raw_a_qq, context->a_qq, SAME_NONZERO_PATTERN) != 0 ||
        MatCopy(raw_rotated_a_qq, context->rotated_a_qq, SAME_NONZERO_PATTERN) != 0 ||
        MatCopy(raw_a_qphi, context->a_qphi, SAME_NONZERO_PATTERN) != 0 ||
        MatCopy(raw_gyrotropic, gyrotropic, SAME_NONZERO_PATTERN) != 0 ||
        MatScale(context->a_qq, static_cast<PetscScalar>(scale)) != 0 ||
        MatScale(context->rotated_a_qq, static_cast<PetscScalar>(scale)) != 0 ||
        MatScale(context->a_qphi, static_cast<PetscScalar>(scale)) != 0 ||
        MatScale(gyrotropic, static_cast<PetscScalar>(scale)) != 0) {
        return false;
    }
    // The Schur action is A_qq - A_qphi P^-1 A_phiq. Scaling A_qq and
    // A_qphi together with B_qq multiplies both sides of its generalized
    // eigenproblem by the same factor. P and A_phiq remain in physical units
    // for potential reconstruction and original-pencil residual checks.
    *normalization_scale = scale;
    return true;
}

PetscErrorCode apply_native_floquet_schur_components(
    NativeFloquetMatShellContext *context,
    Vec x,
    Vec magnetic_output,
    Vec feedback_output,
    Vec phi_rhs,
    Vec phi_solution,
    Vec potential_rhs)
{
    if (context == nullptr || x == nullptr || magnetic_output == nullptr ||
        feedback_output == nullptr || phi_rhs == nullptr || phi_solution == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    PetscInt size = 0;
    if (VecGetSize(x, &size) != 0 || size != context->q_split_count ||
        VecGetSize(magnetic_output, &size) != 0 || size != context->q_split_count ||
        VecGetSize(feedback_output, &size) != 0 || size != context->q_split_count ||
        VecGetSize(phi_rhs, &size) != 0 || size != context->phi_split_count ||
        VecGetSize(phi_solution, &size) != 0 || size != context->phi_split_count ||
        (potential_rhs != nullptr &&
         (VecGetSize(potential_rhs, &size) != 0 || size != context->phi_split_count))) {
        return PETSC_ERR_ARG_SIZ;
    }
    Vec positive_potential_rhs = potential_rhs != nullptr ? potential_rhs : phi_rhs;
    if (MatMult(context->a_phiq, x, positive_potential_rhs) != 0 ||
        (potential_rhs != nullptr && VecCopy(positive_potential_rhs, phi_rhs) != 0) ||
        VecScale(phi_rhs, static_cast<PetscScalar>(-1.0)) != 0 ||
        KSPSolve(context->p_ksp, phi_rhs, phi_solution) != 0) {
        return PETSC_ERR_NOT_CONVERGED;
    }
    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    if (KSPGetConvergedReason(context->p_ksp, &reason) != 0 || reason < 0) {
        return PETSC_ERR_NOT_CONVERGED;
    }
    if (MatMult(context->a_qq, x, magnetic_output) != 0 ||
        MatMult(context->a_qphi, phi_solution, feedback_output) != 0) {
        return PETSC_ERR_LIB;
    }
    return 0;
}

PetscErrorCode rotate_native_floquet_vector_in_place(
    const NativeFloquetMatShellContext *context,
    Vec values)
{
    if (context == nullptr || values == nullptr || context->q_complex_count <= 0 ||
        context->q_split_count != 2 * context->q_complex_count) {
        return PETSC_ERR_ARG_SIZ;
    }
    PetscInt size = 0;
    if (VecGetSize(values, &size) != 0 || size != context->q_split_count) {
        return PETSC_ERR_ARG_SIZ;
    }
    PetscScalar *raw_values = nullptr;
    if (VecGetArray(values, &raw_values) != 0 || raw_values == nullptr) {
        return PETSC_ERR_LIB;
    }
    for (PetscInt index = 0; index < context->q_complex_count; ++index) {
        const PetscScalar real_part = raw_values[index];
        const PetscScalar imaginary_part =
            raw_values[context->q_complex_count + index];
        raw_values[index] = static_cast<PetscScalar>(context->phase_sign) *
            imaginary_part;
        raw_values[context->q_complex_count + index] =
            -static_cast<PetscScalar>(context->phase_sign) * real_part;
    }
    return VecRestoreArray(values, &raw_values);
}

PetscErrorCode native_floquet_matmult(Mat matrix, Vec x, Vec y)
{
    void *raw_context = nullptr;
    if (MatShellGetContext(matrix, &raw_context) != 0 || raw_context == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    auto *context = static_cast<NativeFloquetMatShellContext *>(raw_context);
    PetscInt size = 0;
    if (VecGetSize(x, &size) != 0 || size != context->q_split_count) {
        copy_native_floquet_error(context, "Floquet MatShell q dimensions do not match");
        return PETSC_ERR_ARG_SIZ;
    }
    const PetscErrorCode component_error = apply_native_floquet_schur_components(
        context,
        x,
        y,
        context->feedback,
        context->phi_rhs,
        context->phi_solution,
        nullptr);
    if (component_error == PETSC_ERR_NOT_CONVERGED) {
        copy_native_floquet_error(context, "Floquet MatShell scalar Schur solve failed");
        return component_error;
    }
    if (component_error != 0 ||
        VecAXPY(y, static_cast<PetscScalar>(1.0), context->feedback) != 0 ||
        VecCopy(y, context->feedback) != 0) {
        copy_native_floquet_error(context, "Floquet MatShell magnetic Schur action failed");
        return PETSC_ERR_LIB;
    }
    if (rotate_native_floquet_vector_in_place(context, y) != 0) {
        copy_native_floquet_error(context, "Floquet MatShell rotation workspace failed");
        return PETSC_ERR_LIB;
    }
    return 0;
}

using FloquetCandidateOperatorDiagnostic =
    FloquetShiftedKspFailureProbe::CandidateOperatorDiagnostic;

struct FloquetCandidateOperatorDiagnosticWorkspace {
    FloquetCandidateOperatorDiagnostic summary{};
    NativeFloquetMatShellContext isolated_context{};
    const NativeFloquetMatShellContext *production_context = nullptr;
    Mat exact_shifted_matrix = nullptr;
    Mat expected_shifted_pmat = nullptr; // Borrowed from the production graph.
    Mat mat_shift_nonzero_matrix = nullptr;
    Mat mat_shift_none_matrix = nullptr;
    KSP mat_shift_nonzero_ksp = nullptr;
    KSP mat_shift_none_ksp = nullptr;
    Mat gyrotropic = nullptr; // Borrowed from the reusable production graph.
    PetscScalar shift = 0.0;
    bool exact_shifted_matrix_available = false;
    bool shifted_lu_vectors_available = false;
    bool cleanup_failed = false;
    PetscErrorCode cleanup_error = PETSC_SUCCESS;
    FloquetCandidateOperatorDiagnostic::ShiftedLuPolicyComparison
        shifted_lu_setup_summary{};
    Vec q_template_input = nullptr;
    Vec q_template_output = nullptr;
    Vec candidate_input = nullptr;
    Vec secondary_input = nullptr;
    Vec sum_input = nullptr;
    Vec production_action = nullptr;
    Vec isolated_action = nullptr;
    Vec isolated_repeat_action = nullptr;
    Vec isolated_secondary_action = nullptr;
    Vec isolated_sum_action = nullptr;
    Vec isolated_gyrotropic_action = nullptr;
    Vec exact_matrix_action = nullptr;
    Vec difference = nullptr;
    Vec production_phi_rhs = nullptr;
    Vec production_phi_solution = nullptr;
    Vec production_poisson_residual = nullptr;
    Vec shifted_lu_solution_template = nullptr;
    Vec shifted_lu_rhs = nullptr;
    Vec shifted_lu_nonzero_solution = nullptr;
    Vec shifted_lu_nonzero_repeat_solution = nullptr;
    Vec shifted_lu_none_solution = nullptr;
    Vec shifted_lu_none_repeat_solution = nullptr;
    Vec shifted_lu_operator_solution = nullptr;
    Vec shifted_lu_operator_repeat_solution = nullptr;
    Vec shifted_lu_preconditioner_action = nullptr;
    Vec shifted_lu_operator_action = nullptr;
    Vec shifted_lu_residual = nullptr;
    Vec shifted_lu_difference = nullptr;
    Vec live_pc_rhs = nullptr;
    Vec live_pc_solution = nullptr;
    Vec live_pc_repeat_solution = nullptr;
    Vec live_pc_candidate_snapshot = nullptr;
    Vec live_pc_pmat_action = nullptr;
    Vec live_pc_expected_pmat_action = nullptr;
    Vec live_pc_operator_solution = nullptr;
    Vec live_pc_operator_action = nullptr;
    Vec live_pc_residual = nullptr;
    Mat borrowed_pmat_pattern_fixture_copied = nullptr;
    Mat borrowed_pmat_pattern_fixture_reference = nullptr;
    Mat live_pc_owned_pmat_copy = nullptr;
    bool pmat_before_duplicate_snapshot_emitted = false;
    PetscObjectId pmat_snapshot_copy_origin_id = 0;
    PetscErrorCode pmat_snapshot_copy_origin_error = PETSC_ERR_ARG_WRONGSTATE;
    std::int64_t pmat_snapshot_callback_ordinal = 0;
    bool first_pmat_capture_callback_ordinal_available = false;
    std::int64_t first_pmat_capture_callback_ordinal = 0;
    bool pmat_before_fresh_setup_snapshot_emitted = false;
    bool factor_action_probe_marker_emitted = false;
    KSP live_pc_owned_pmat_ksp = nullptr;
    Vec live_pc_owned_pmat_solution = nullptr;
};

bool emit_floquet_factor_action_probe_marker(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace) noexcept
{
    if (workspace == nullptr || !floquet_factor_matrix_snapshot_requested() ||
        workspace->factor_action_probe_marker_emitted ||
        !workspace->pmat_before_duplicate_snapshot_emitted ||
        !workspace->pmat_before_fresh_setup_snapshot_emitted ||
        !workspace->first_pmat_capture_callback_ordinal_available ||
        workspace->first_pmat_capture_callback_ordinal <= 0 ||
        workspace->summary.callback_ordinal !=
            static_cast<std::uint64_t>(workspace->first_pmat_capture_callback_ordinal) ||
        workspace->production_context == nullptr ||
        workspace->production_context->factor_snapshot_attempt_scope_id == 0 ||
        fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return false;
    }
    const auto &fresh = workspace->summary.live_pc_observation.borrowed_pmat_copy;
    if (!fresh.cleanup_attempted || !fresh.cleanup_succeeded) {
        return false;
    }

    // This marker serializes only values already measured by the private
    // diagnostic. It deliberately makes no PETSc calls and makes no solver
    // causality claim.
    workspace->factor_action_probe_marker_emitted = true;
    const auto &live = workspace->summary.live_pc_observation;
    char json[4096] = {};
    std::size_t used = 0;
    bool overflow = false;
    const auto append = [&](const char *format, auto... arguments) {
        if (overflow) {
            return;
        }
        const int written = std::snprintf(
            json + used, sizeof(json) - used, format, arguments...);
        if (written < 0 || static_cast<std::size_t>(written) >= sizeof(json) - used) {
            overflow = true;
            return;
        }
        used += static_cast<std::size_t>(written);
    };
    const auto append_measurement = [&append](
        const char *name, bool available, double value) {
        const bool finite_available = available && std::isfinite(value);
        append(",\"%s_available\":%s,\"%s\":", name,
            finite_available ? "true" : "false", name);
        if (finite_available) {
            append("%.17g", value);
        } else {
            append("null");
        }
    };
    const char *live_shift_type = fresh.actual_factorization_shift_type_available
        ? fresh.actual_factorization_shift_type : nullptr;
    const bool live_shift_type_available = live_shift_type != nullptr;
    const bool live_shift_amount_available =
        fresh.actual_factorization_shift_amount_available &&
        std::isfinite(fresh.actual_factorization_shift_amount);
    const bool fresh_shift_type_available = fresh.fresh_shift_type_configured;
    const bool fresh_shift_amount_available =
        fresh.fresh_shift_amount_configured_available &&
        std::isfinite(fresh.fresh_shift_amount_configured);

    append("{\"schema\":\"fullmag.floquet-factor-action-probe.v1\","
           "\"status\":\"captured\",\"truncated\":false,"
           "\"attempt_scope_id\":%llu,\"attempt_scope_semantics\":"
           "\"process_local_eps_setup_sequence\",\"capture_scope\":"
           "\"first_b_c_snapshot_pair\",\"callback_ordinal\":%lld,"
           "\"live_shift_measurement_scope\":"
           "\"queried_live_PCLU_configuration_not_actual_factor_perturbation\","
           "\"fresh_shift_measurement_scope\":"
           "\"fresh_copy_configuration_inputs_only\","
           "\"same_private_rhs_source\":\"live_pc_rhs_snapshot\","
           "\"live_pmat_residual_l2_norm_available\":%s,"
           "\"live_pmat_residual_l2_norm\":",
        static_cast<unsigned long long>(
            workspace->production_context->factor_snapshot_attempt_scope_id),
        static_cast<long long>(workspace->first_pmat_capture_callback_ordinal),
        live.pmat_residual_l2_norm_available &&
                std::isfinite(live.pmat_residual_l2_norm) ? "true" : "false");
    if (live.pmat_residual_l2_norm_available && std::isfinite(live.pmat_residual_l2_norm)) {
        append("%.17g", live.pmat_residual_l2_norm);
    } else {
        append("null");
    }
    append_measurement("live_pmat_relative_residual",
        live.pmat_relative_residual_available, live.pmat_relative_residual);
    append_measurement("live_shifted_operator_residual_l2_norm",
        live.shifted_operator_residual_l2_norm_available,
        live.shifted_operator_residual_l2_norm);
    append_measurement("live_shifted_operator_relative_residual",
        live.shifted_operator_relative_residual_available,
        live.shifted_operator_relative_residual);
    append(",\"live_actual_shift_type_available\":%s,"
           "\"live_actual_shift_type\":",
        live_shift_type_available ? "true" : "false");
    if (live_shift_type_available) {
        append("\"%s\"", live_shift_type);
    } else {
        append("null");
    }
    append(",\"live_actual_shift_type_enum_available\":%s,"
           "\"live_actual_shift_type_enum\":",
        fresh.actual_factorization_shift_type_enum_value_available ? "true" : "false");
    if (fresh.actual_factorization_shift_type_enum_value_available) {
        append("%d", fresh.actual_factorization_shift_type_enum_value);
    } else {
        append("null");
    }
    append(",\"live_actual_shift_amount_available\":%s,"
           "\"live_actual_shift_amount\":",
        live_shift_amount_available ? "true" : "false");
    if (live_shift_amount_available) {
        append("%.17g", fresh.actual_factorization_shift_amount);
    } else {
        append("null");
    }
    append(",\"fresh_configured_shift_type_available\":%s,"
           "\"fresh_configured_shift_type\":",
        fresh_shift_type_available ? "true" : "false");
    if (fresh_shift_type_available) {
        append("\"MAT_SHIFT_NONZERO\"");
    } else {
        append("null");
    }
    append(",\"fresh_configured_shift_amount_available\":%s,"
           "\"fresh_configured_shift_amount\":",
        fresh_shift_amount_available ? "true" : "false");
    if (fresh_shift_amount_available) {
        append("%.17g", fresh.fresh_shift_amount_configured);
    } else {
        append("null");
    }
    append_measurement("same_private_rhs_l2_norm",
        fresh.same_private_rhs_available, fresh.same_private_rhs_l2_norm);
    append_measurement("fresh_pmat_residual_l2_norm",
        fresh.fresh_pmat_residual_l2_norm_available,
        fresh.fresh_pmat_residual_l2_norm);
    append_measurement("fresh_pmat_relative_residual",
        fresh.fresh_pmat_relative_residual_available,
        fresh.fresh_pmat_relative_residual);
    append_measurement("fresh_shifted_operator_residual_l2_norm",
        fresh.fresh_shifted_operator_residual_l2_norm_available,
        fresh.fresh_shifted_operator_residual_l2_norm);
    append_measurement("fresh_shifted_operator_relative_residual",
        fresh.fresh_shifted_operator_relative_residual_available,
        fresh.fresh_shifted_operator_relative_residual);
    append(",\"entry_comparison_available\":%s,"
           "\"values_equal_available\":%s,\"values_equal\":",
        fresh.full_explicit_entry_comparison_available ? "true" : "false",
        fresh.values_equal_available ? "true" : "false");
    if (fresh.values_equal_available) {
        append("%s", fresh.values_equal ? "true" : "false");
    } else {
        append("null");
    }
    append("}");
    if (overflow) {
        std::fprintf(stderr,
            "FULLMAG_FLOQUET_FACTOR_ACTION_PROBE {\"schema\":"
            "\"fullmag.floquet-factor-action-probe.v1\",\"status\":"
            "\"unavailable\",\"truncated\":true,\"attempt_scope_id\":%llu,"
            "\"callback_ordinal\":%lld}\n",
            static_cast<unsigned long long>(
                workspace->production_context->factor_snapshot_attempt_scope_id),
            static_cast<long long>(workspace->first_pmat_capture_callback_ordinal));
    } else {
        std::fprintf(stderr, "FULLMAG_FLOQUET_FACTOR_ACTION_PROBE %s\n", json);
    }
    std::fflush(stderr);
    return true;
}

PetscErrorCode floquet_candidate_relative_vector_defect(
    Vec lhs,
    Vec rhs,
    Vec difference,
    double *out);

PetscErrorCode apply_isolated_candidate_shifted_action(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    Vec input,
    Vec output);

bool copy_bounded_petsc_type_name(
    const char *source,
    char *destination,
    std::size_t destination_capacity,
    bool *overflow) noexcept
{
    if (overflow != nullptr) {
        *overflow = false;
    }
    if (destination == nullptr || destination_capacity == 0u) {
        if (overflow != nullptr) {
            *overflow = true;
        }
        return false;
    }
    destination[0] = '\0';
    if (source == nullptr) {
        return false;
    }
    std::size_t length = 0u;
    while (length < destination_capacity && source[length] != '\0') {
        ++length;
    }
    if (length == destination_capacity) {
        if (overflow != nullptr) {
            *overflow = true;
        }
        return false;
    }
    std::memcpy(destination, source, length + 1u);
    return true;
}

using FloquetBorrowedPmatCopyObservation =
    FloquetCandidateOperatorDiagnostic::BorrowedPmatCopyObservation;
constexpr PetscInt kFloquetBorrowedPmatFullCompareMaxDimension = 512;

void record_borrowed_pmat_error(
    FloquetBorrowedPmatCopyObservation *observation,
    PetscErrorCode error,
    const char *reason) noexcept
{
    if (observation == nullptr || error == PETSC_SUCCESS) {
        return;
    }
    if (!observation->first_error_code_available) {
        observation->first_error_code_available = true;
        observation->first_error_code = static_cast<int>(error);
    }
    observation->status = "partial";
    observation->reason = reason;
}

void record_borrowed_pmat_row_restore_failure(
    FloquetBorrowedPmatCopyObservation *observation,
    PetscErrorCode error,
    const char *reason) noexcept
{
    if (observation == nullptr || error == PETSC_SUCCESS) {
        return;
    }
    observation->cleanup_attempted = true;
    observation->cleanup_succeeded = false;
    observation->cleanup_error_code_available = true;
    observation->cleanup_error_code = static_cast<int>(error);
    observation->comparison_status = "error";
    observation->comparison_reason = reason;
    record_borrowed_pmat_error(observation, error, reason);
}

PetscErrorCode compare_borrowed_pmat_full_explicit_entries(
    Mat copied_matrix,
    Mat reference_matrix,
    FloquetBorrowedPmatCopyObservation *observation) noexcept
{
    if (copied_matrix == nullptr || reference_matrix == nullptr ||
        observation == nullptr) {
        if (observation != nullptr) {
            observation->comparison_status = "unavailable";
            observation->comparison_reason = "matrix_or_observation_unavailable";
        }
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    MatType copied_type = nullptr;
    PetscErrorCode error = MatGetType(copied_matrix, &copied_type);
    if (error != PETSC_SUCCESS || copied_type == nullptr) {
        observation->comparison_status = "error";
        observation->comparison_reason = "copied_matrix_type_unavailable";
        return error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_WRONGSTATE;
    }
    observation->copied_matrix_type_available = copy_bounded_petsc_type_name(
        copied_type, observation->copied_matrix_type,
        sizeof(observation->copied_matrix_type),
        &observation->copied_matrix_type_overflow);
    MatType reference_type = nullptr;
    error = MatGetType(reference_matrix, &reference_type);
    if (error != PETSC_SUCCESS || reference_type == nullptr) {
        observation->comparison_status = "error";
        observation->comparison_reason = "reference_matrix_type_unavailable";
        return error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_WRONGSTATE;
    }
    observation->reference_matrix_type_available = copy_bounded_petsc_type_name(
        reference_type, observation->reference_matrix_type,
        sizeof(observation->reference_matrix_type),
        &observation->reference_matrix_type_overflow);
    if (std::strcmp(copied_type, MATSEQAIJ) != 0 ||
        std::strcmp(reference_type, MATSEQAIJ) != 0) {
        observation->comparison_status = "unavailable";
        observation->comparison_reason =
            "full_entry_comparison_supports_sequential_aij_only";
        return PETSC_ERR_SUP;
    }

    PetscInt rows = 0, columns = 0, reference_rows = 0, reference_columns = 0;
    error = MatGetSize(copied_matrix, &rows, &columns);
    if (error == PETSC_SUCCESS) {
        error = MatGetSize(reference_matrix, &reference_rows, &reference_columns);
    }
    if (error != PETSC_SUCCESS) {
        observation->comparison_status = "error";
        observation->comparison_reason = "matrix_dimensions_unavailable";
        return error;
    }
    observation->matrix_dimensions_available = true;
    observation->matrix_rows = rows;
    observation->matrix_columns = columns;
    observation->reference_dimensions_available = true;
    observation->reference_rows = reference_rows;
    observation->reference_columns = reference_columns;
    observation->matrix_dimensions_match_available = true;
    observation->matrix_dimensions_match =
        rows == reference_rows && columns == reference_columns;
    if (!observation->matrix_dimensions_match) {
        observation->comparison_status = "unavailable";
        observation->comparison_reason = "matrix_dimensions_mismatch";
        return PETSC_ERR_ARG_SIZ;
    }
    if (rows < 0 || columns < 0 ||
        rows > kFloquetBorrowedPmatFullCompareMaxDimension ||
        columns > kFloquetBorrowedPmatFullCompareMaxDimension) {
        observation->comparison_status = "unavailable";
        observation->comparison_reason = "matrix_dimension_exceeds_512";
        return PETSC_ERR_SUP;
    }

    PetscInt copied_nnz = 0, reference_nnz = 0;
    bool structure_match = true, values_equal = true;
    double max_defect = 0.0, reference_norm_squared = 0.0;
    double difference_norm_squared = 0.0;
    for (PetscInt row = 0; row < rows; ++row) {
        PetscInt copied_count = 0, reference_count = 0;
        const PetscInt *copied_columns = nullptr, *reference_columns = nullptr;
        const PetscScalar *copied_values = nullptr, *reference_values = nullptr;
        error = MatGetRow(copied_matrix, row, &copied_count,
                          &copied_columns, &copied_values);
        if (error != PETSC_SUCCESS) {
            observation->comparison_status = "error";
            observation->comparison_reason = "copied_matrix_row_unavailable";
            return error;
        }
        const char *row_fault =
            std::getenv("FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT");
        const bool inject_reference_row_get_failure =
            row == 0 && row_fault != nullptr &&
            std::strcmp(row_fault, "reference_row_get_copy_restore") == 0;
        error = inject_reference_row_get_failure
            ? PETSC_ERR_ARG_WRONGSTATE
            : MatGetRow(reference_matrix, row, &reference_count,
                        &reference_columns, &reference_values);
        if (error != PETSC_SUCCESS) {
            observation->comparison_status = "error";
            observation->comparison_reason = "reference_matrix_row_unavailable";
            record_borrowed_pmat_error(
                observation, error, "reference_matrix_row_unavailable");
            observation->row_restore_attempts_available = true;
            observation->copied_row_restore_attempted = true;
            const bool inject_copied_row_restore_failure =
                row_fault != nullptr &&
                std::strcmp(row_fault, "reference_row_get_copy_restore") == 0;
            const PetscErrorCode restore = inject_copied_row_restore_failure
                ? PETSC_ERR_LIB
                : MatRestoreRow(
                      copied_matrix, row, &copied_count,
                      &copied_columns, &copied_values);
            if (restore != PETSC_SUCCESS) {
                record_borrowed_pmat_row_restore_failure(
                    observation,
                    restore,
                    "copied_matrix_row_restore_failed_after_reference_row_unavailable");
            }
            return error;
        }
        bool valid = copied_count >= 0 && reference_count >= 0 &&
            (copied_count == 0 || (copied_columns != nullptr && copied_values != nullptr)) &&
            (reference_count == 0 ||
             (reference_columns != nullptr && reference_values != nullptr));
        bool finite = true;
        PetscScalar copied_row[kFloquetBorrowedPmatFullCompareMaxDimension]{};
        PetscScalar reference_row[kFloquetBorrowedPmatFullCompareMaxDimension]{};
        unsigned char copied_pattern[kFloquetBorrowedPmatFullCompareMaxDimension]{};
        unsigned char reference_pattern[kFloquetBorrowedPmatFullCompareMaxDimension]{};
        for (PetscInt entry = 0; valid && entry < copied_count; ++entry) {
            const PetscInt column = copied_columns[entry];
            if (column < 0 || column >= columns || copied_pattern[column] != 0u) {
                valid = false;
                break;
            }
            if (!std::isfinite(static_cast<double>(PetscAbsScalar(copied_values[entry])))) {
                finite = false;
                valid = false;
                break;
            }
            copied_pattern[column] = 1u;
            copied_row[column] = copied_values[entry];
        }
        for (PetscInt entry = 0; valid && entry < reference_count; ++entry) {
            const PetscInt column = reference_columns[entry];
            if (column < 0 || column >= columns || reference_pattern[column] != 0u) {
                valid = false;
                break;
            }
            if (!std::isfinite(static_cast<double>(PetscAbsScalar(reference_values[entry])))) {
                finite = false;
                valid = false;
                break;
            }
            reference_pattern[column] = 1u;
            reference_row[column] = reference_values[entry];
        }
        const PetscInt copied_row_nnz = copied_count;
        const PetscInt reference_row_nnz = reference_count;
        observation->row_restore_attempts_available = true;
        const bool inject_reference_restore_failure =
            row == 0 && row_fault != nullptr &&
            std::strcmp(row_fault, "reference_row_restore") == 0;
        observation->reference_row_restore_attempted = true;
        const PetscErrorCode reference_restore = inject_reference_restore_failure
            ? PETSC_ERR_LIB
            : MatRestoreRow(
                  reference_matrix, row, &reference_count,
                  &reference_columns, &reference_values);
        if (reference_restore != PETSC_SUCCESS) {
            record_borrowed_pmat_row_restore_failure(
                observation, reference_restore, "reference_matrix_row_restore_failed");
            return reference_restore;
        }
        observation->copied_row_restore_attempted = true;
        const PetscErrorCode copied_restore = MatRestoreRow(
            copied_matrix, row, &copied_count, &copied_columns, &copied_values);
        if (copied_restore != PETSC_SUCCESS) {
            record_borrowed_pmat_row_restore_failure(
                observation, copied_restore, "copied_matrix_row_restore_failed");
            return copied_restore;
        }
        if (!valid) {
            observation->comparison_status = "error";
            observation->comparison_reason = finite
                ? "explicit_matrix_row_structure_invalid" : "explicit_matrix_row_value_non_finite";
            return finite ? PETSC_ERR_ARG_WRONGSTATE : PETSC_ERR_FP;
        }
        copied_nnz += copied_row_nnz;
        reference_nnz += reference_row_nnz;
        for (PetscInt column = 0; column < columns; ++column) {
            structure_match = structure_match &&
                copied_pattern[column] == reference_pattern[column];
            const PetscScalar delta = copied_row[column] - reference_row[column];
            const double difference = static_cast<double>(PetscAbsScalar(delta));
            const double reference = static_cast<double>(PetscAbsScalar(reference_row[column]));
            if (!std::isfinite(difference) || !std::isfinite(reference)) {
                observation->comparison_status = "error";
                observation->comparison_reason = "matrix_entry_defect_non_finite";
                return PETSC_ERR_FP;
            }
            max_defect = std::max(max_defect, difference);
            difference_norm_squared += difference * difference;
            reference_norm_squared += reference * reference;
            values_equal = values_equal && difference == 0.0;
        }
    }
    observation->copied_nnz_available = true;
    observation->copied_nnz = copied_nnz;
    observation->reference_nnz_available = true;
    observation->reference_nnz = reference_nnz;
    observation->nnz_match_available = true;
    observation->nnz_match = copied_nnz == reference_nnz;
    observation->structural_pattern_match_available = true;
    observation->structural_pattern_match = structure_match;
    observation->values_equal_available = true;
    observation->values_equal = values_equal;
    observation->max_absolute_entry_defect_available = true;
    observation->max_absolute_entry_defect = max_defect;
    const double reference_norm = std::sqrt(reference_norm_squared);
    const double difference_norm = std::sqrt(difference_norm_squared);
    if (!std::isfinite(reference_norm) || !std::isfinite(difference_norm)) {
        observation->comparison_status = "error";
        observation->comparison_reason = "matrix_frobenius_norm_non_finite";
        return PETSC_ERR_FP;
    }
    observation->reference_frobenius_norm_available = true;
    observation->reference_frobenius_norm = reference_norm;
    if (reference_norm > 0.0) {
        observation->relative_frobenius_defect_available = true;
        observation->relative_frobenius_defect = difference_norm / reference_norm;
    }
    observation->full_explicit_entry_comparison_available = true;
    observation->comparison_status = "measured";
    observation->comparison_reason = reference_norm > 0.0
        ? "all_explicit_seq_aij_entries_compared"
        : "all_entries_compared_reference_frobenius_norm_zero_relative_unavailable";
    return PETSC_SUCCESS;
}

void measure_bounded_pattern_mismatch_fixture(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace) noexcept
{
    if (workspace == nullptr) {
        return;
    }
    auto &observation = workspace->summary.live_pc_observation.borrowed_pmat_copy;
    observation.bounded_pattern_fixture_requested = true;
    observation.bounded_pattern_fixture_attempted = true;
    observation.bounded_pattern_fixture_status = "partial";
    observation.bounded_pattern_fixture_reason = "bounded_pattern_fixture_setup_started";

    PetscErrorCode error = PETSC_SUCCESS;
    do {
        error = MatCreateSeqAIJ(
            PETSC_COMM_SELF, 2, 2, 2, nullptr,
            &workspace->borrowed_pmat_pattern_fixture_copied);
        if (error != PETSC_SUCCESS) {
            observation.bounded_pattern_fixture_reason =
                "bounded_pattern_fixture_copied_matrix_create_failed";
            break;
        }
        error = MatCreateSeqAIJ(
            PETSC_COMM_SELF, 2, 2, 2, nullptr,
            &workspace->borrowed_pmat_pattern_fixture_reference);
        if (error != PETSC_SUCCESS) {
            observation.bounded_pattern_fixture_reason =
                "bounded_pattern_fixture_reference_matrix_create_failed";
            break;
        }

        Mat copied = workspace->borrowed_pmat_pattern_fixture_copied;
        Mat reference = workspace->borrowed_pmat_pattern_fixture_reference;
        error = MatSetValue(copied, 0, 0, static_cast<PetscScalar>(1.0), INSERT_VALUES);
        if (error == PETSC_SUCCESS) {
            error = MatSetValue(copied, 0, 1, static_cast<PetscScalar>(2.0), INSERT_VALUES);
        }
        if (error == PETSC_SUCCESS) {
            error = MatSetValue(copied, 1, 1, static_cast<PetscScalar>(3.0), INSERT_VALUES);
        }
        if (error == PETSC_SUCCESS) {
            error = MatSetValue(reference, 0, 0, static_cast<PetscScalar>(1.0), INSERT_VALUES);
        }
        if (error == PETSC_SUCCESS) {
            error = MatSetValue(reference, 0, 1, static_cast<PetscScalar>(2.0), INSERT_VALUES);
        }
        if (error == PETSC_SUCCESS) {
            error = MatSetValue(reference, 1, 0, static_cast<PetscScalar>(4.0), INSERT_VALUES);
        }
        if (error == PETSC_SUCCESS) {
            error = MatSetValue(reference, 1, 1, static_cast<PetscScalar>(3.0), INSERT_VALUES);
        }
        if (error == PETSC_SUCCESS) {
            error = MatAssemblyBegin(copied, MAT_FINAL_ASSEMBLY);
        }
        if (error == PETSC_SUCCESS) {
            error = MatAssemblyEnd(copied, MAT_FINAL_ASSEMBLY);
        }
        if (error == PETSC_SUCCESS) {
            error = MatAssemblyBegin(reference, MAT_FINAL_ASSEMBLY);
        }
        if (error == PETSC_SUCCESS) {
            error = MatAssemblyEnd(reference, MAT_FINAL_ASSEMBLY);
        }
        if (error != PETSC_SUCCESS) {
            observation.bounded_pattern_fixture_reason =
                "bounded_pattern_fixture_matrix_assembly_failed";
            break;
        }

        FloquetBorrowedPmatCopyObservation comparison{};
        error = compare_borrowed_pmat_full_explicit_entries(
            copied, reference, &comparison);
        observation.bounded_pattern_fixture_copied_nnz_available =
            comparison.copied_nnz_available;
        observation.bounded_pattern_fixture_copied_nnz =
            comparison.copied_nnz;
        observation.bounded_pattern_fixture_reference_nnz_available =
            comparison.reference_nnz_available;
        observation.bounded_pattern_fixture_reference_nnz =
            comparison.reference_nnz;
        observation.bounded_pattern_fixture_nnz_match_available =
            comparison.nnz_match_available;
        observation.bounded_pattern_fixture_nnz_match =
            comparison.nnz_match;
        observation.bounded_pattern_fixture_structural_pattern_match_available =
            comparison.structural_pattern_match_available;
        observation.bounded_pattern_fixture_structural_pattern_match =
            comparison.structural_pattern_match;
        if (error != PETSC_SUCCESS) {
            observation.bounded_pattern_fixture_reason =
                "bounded_pattern_fixture_comparison_failed";
            if (std::strstr(comparison.comparison_reason, "restore_failed") != nullptr) {
                const PetscErrorCode cleanup_error =
                    comparison.cleanup_error_code_available
                    ? static_cast<PetscErrorCode>(comparison.cleanup_error_code)
                    : error;
                observation.cleanup_attempted = true;
                observation.cleanup_succeeded = false;
                observation.cleanup_error_code_available = true;
                observation.cleanup_error_code = static_cast<int>(cleanup_error);
                record_borrowed_pmat_error(
                    &observation, cleanup_error,
                    "bounded_pattern_fixture_row_restore_failed_graph_quarantined");
                observation.status = "error";
                observation.reason =
                    "bounded_pattern_fixture_row_restore_failed_graph_quarantined";
                workspace->cleanup_failed = true;
                workspace->cleanup_error = cleanup_error;
            }
            break;
        }

        observation.bounded_pattern_fixture_available =
            comparison.copied_nnz_available &&
            comparison.reference_nnz_available &&
            comparison.nnz_match_available &&
            comparison.structural_pattern_match_available;
        observation.bounded_pattern_fixture_status =
            observation.bounded_pattern_fixture_available ? "measured" : "partial";
        observation.bounded_pattern_fixture_reason =
            "owned_seq_aij_2x2_3_entry_vs_4_entry_fixture_compared";
    } while (false);

    if (error != PETSC_SUCCESS && !workspace->cleanup_failed) {
        record_borrowed_pmat_error(
            &observation, error, observation.bounded_pattern_fixture_reason);
    }
}

PetscErrorCode destroy_candidate_live_pmat_copy_resources(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace) noexcept
{
    if (workspace == nullptr) {
        return PETSC_SUCCESS;
    }
    auto &observation = workspace->summary.live_pc_observation.borrowed_pmat_copy;
    if (workspace->cleanup_failed) {
        return workspace->cleanup_error != PETSC_SUCCESS
            ? workspace->cleanup_error
            : PETSC_ERR_LIB;
    }
    observation.cleanup_attempted = true;
    const auto fail_cleanup = [&workspace, &observation](PetscErrorCode error) {
        const PetscErrorCode cleanup_error =
            error != PETSC_SUCCESS ? error : PETSC_ERR_LIB;
        observation.cleanup_succeeded = false;
        observation.cleanup_error_code_available = true;
        observation.cleanup_error_code = static_cast<int>(cleanup_error);
        observation.status = "error";
        observation.reason = "borrowed_pmat_owned_resource_cleanup_failed";
        workspace->cleanup_failed = true;
        workspace->cleanup_error = cleanup_error;
        return cleanup_error;
    };
    if (workspace->live_pc_owned_pmat_ksp != nullptr) {
        KSP owned = workspace->live_pc_owned_pmat_ksp;
        const PetscErrorCode error = KSPDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        workspace->live_pc_owned_pmat_ksp = nullptr;
    }
    if (workspace->live_pc_owned_pmat_solution != nullptr) {
        Vec owned = workspace->live_pc_owned_pmat_solution;
        const PetscErrorCode error = VecDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        workspace->live_pc_owned_pmat_solution = nullptr;
    }
    if (workspace->borrowed_pmat_pattern_fixture_copied != nullptr) {
        Mat owned = workspace->borrowed_pmat_pattern_fixture_copied;
        const PetscErrorCode error = MatDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        workspace->borrowed_pmat_pattern_fixture_copied = nullptr;
    }
    if (workspace->borrowed_pmat_pattern_fixture_reference != nullptr) {
        Mat owned = workspace->borrowed_pmat_pattern_fixture_reference;
        const PetscErrorCode error = MatDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        workspace->borrowed_pmat_pattern_fixture_reference = nullptr;
    }
    if (workspace->live_pc_owned_pmat_copy != nullptr) {
        Mat owned = workspace->live_pc_owned_pmat_copy;
        const PetscErrorCode error = MatDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        workspace->live_pc_owned_pmat_copy = nullptr;
    }
    observation.cleanup_succeeded = true;
    return PETSC_SUCCESS;
}

const char *petsc_factor_shift_type_name(MatFactorShiftType shift_type) noexcept
{
    switch (shift_type) {
    case MAT_SHIFT_NONE:
        return "MAT_SHIFT_NONE";
    case MAT_SHIFT_NONZERO:
        return "MAT_SHIFT_NONZERO";
    case MAT_SHIFT_POSITIVE_DEFINITE:
        return "MAT_SHIFT_POSITIVE_DEFINITE";
    case MAT_SHIFT_INBLOCKS:
        return "MAT_SHIFT_INBLOCKS";
    default:
        return nullptr;
    }
}

LivePcluShiftConfiguration query_live_pclu_shift_configuration(
    PC live_pc) noexcept
{
    LivePcluShiftConfiguration configuration{};
    if (live_pc == nullptr) {
        configuration.status = "unavailable";
        configuration.reason = "live_pc_unavailable";
        return configuration;
    }

    PCType live_pc_type = nullptr;
    const PetscErrorCode pc_type_error = PCGetType(live_pc, &live_pc_type);
    configuration.pc_type_query_error_code_available = true;
    configuration.pc_type_query_error_code = static_cast<int>(pc_type_error);
    if (pc_type_error != PETSC_SUCCESS) {
        configuration.status = "unavailable";
        configuration.reason = "live_pc_type_query_failed";
        return configuration;
    }
    if (live_pc_type == nullptr) {
        configuration.status = "unavailable";
        configuration.reason = "live_pc_type_unavailable";
        return configuration;
    }
    configuration.pc_type_available = true;
    configuration.pc_type_is_exact_pclu = std::strcmp(live_pc_type, PCLU) == 0;
    if (!configuration.pc_type_is_exact_pclu) {
        configuration.status = "unavailable";
        configuration.reason = "live_pc_is_not_exact_pclu";
        return configuration;
    }

    configuration.factor_getters_attempted = true;
    MatFactorShiftType shift_type = MAT_SHIFT_NONE;
    const PetscErrorCode shift_type_error =
        PCFactorGetShiftType(live_pc, &shift_type);
    configuration.shift_type_query_error_code_available = true;
    configuration.shift_type_query_error_code =
        static_cast<int>(shift_type_error);
    if (shift_type_error == PETSC_SUCCESS) {
        configuration.shift_type_enum_value_available = true;
        configuration.shift_type_enum_value = static_cast<int>(shift_type);
        configuration.shift_type_name = petsc_factor_shift_type_name(shift_type);
        configuration.shift_type_name_available =
            configuration.shift_type_name != nullptr;
    }

    PetscReal shift_amount = static_cast<PetscReal>(0.0);
    const PetscErrorCode shift_amount_error =
        PCFactorGetShiftAmount(live_pc, &shift_amount);
    configuration.shift_amount_query_error_code_available = true;
    configuration.shift_amount_query_error_code =
        static_cast<int>(shift_amount_error);
    if (shift_amount_error == PETSC_SUCCESS) {
        const double amount = static_cast<double>(shift_amount);
        configuration.shift_amount_nonfinite_available = true;
        configuration.shift_amount_nonfinite = !std::isfinite(amount);
        if (!configuration.shift_amount_nonfinite) {
            configuration.shift_amount_available = true;
            configuration.shift_amount = amount;
        }
    }

    if (shift_type_error != PETSC_SUCCESS ||
        shift_amount_error != PETSC_SUCCESS) {
        configuration.status = "partial";
        configuration.reason =
            "one_or_more_live_factor_shift_getters_failed";
    } else if (!configuration.shift_type_name_available) {
        configuration.status = "partial";
        configuration.reason = "live_factor_shift_type_unrecognized";
    } else if (!configuration.shift_amount_available) {
        configuration.status = "partial";
        configuration.reason = "live_factor_shift_amount_nonfinite";
    } else {
        configuration.status = "measured";
        configuration.reason = "live_pclu_shift_configuration_observed";
    }
    return configuration;
}

PetscErrorCode prepare_candidate_owned_pmat_copy_and_lu(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    PC live_pc,
    Mat borrowed_pmat) noexcept
{
    auto &observation = workspace->summary.live_pc_observation.borrowed_pmat_copy;
    const LivePcluShiftConfiguration configuration =
        query_live_pclu_shift_configuration(live_pc);
    observation.live_shift_query_status = configuration.status;
    observation.live_shift_query_reason = live_pc == nullptr
        ? "borrowed_live_pc_unavailable"
        : configuration.reason;
    observation.live_shift_query_attempted =
        configuration.factor_getters_attempted;
    observation.live_pc_type_query_error_code_available =
        configuration.pc_type_query_error_code_available;
    observation.live_pc_type_query_error_code =
        configuration.pc_type_query_error_code;
    observation.actual_factorization_shift_type_available =
        configuration.shift_type_name_available;
    observation.actual_factorization_shift_type =
        configuration.shift_type_name;
    observation.actual_factorization_shift_type_enum_value_available =
        configuration.shift_type_enum_value_available;
    observation.actual_factorization_shift_type_enum_value =
        configuration.shift_type_enum_value;
    observation.actual_factorization_shift_type_query_error_code_available =
        configuration.shift_type_query_error_code_available;
    observation.actual_factorization_shift_type_query_error_code =
        configuration.shift_type_query_error_code;
    observation.actual_factorization_shift_amount_available =
        configuration.shift_amount_available;
    observation.actual_factorization_shift_amount =
        configuration.shift_amount;
    observation.actual_factorization_shift_amount_query_error_code_available =
        configuration.shift_amount_query_error_code_available;
    observation.actual_factorization_shift_amount_query_error_code =
        configuration.shift_amount_query_error_code;
    observation.actual_factorization_shift_amount_nonfinite_available =
        configuration.shift_amount_nonfinite_available;
    observation.actual_factorization_shift_amount_nonfinite =
        configuration.shift_amount_nonfinite;
    do {
        if (borrowed_pmat == nullptr) {
            observation.reason = "borrowed_live_pmat_unavailable";
            break;
        }
        MatType source_type = nullptr;
        PetscErrorCode error = MatGetType(borrowed_pmat, &source_type);
        if (error != PETSC_SUCCESS || source_type == nullptr) {
            record_borrowed_pmat_error(
                &observation,
                error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_WRONGSTATE,
                "borrowed_live_pmat_type_unavailable");
            break;
        }
        observation.source_matrix_type_available = copy_bounded_petsc_type_name(
            source_type,
            observation.source_matrix_type,
            sizeof(observation.source_matrix_type),
            &observation.source_matrix_type_overflow);
        const char *fault = std::getenv("FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT");
        observation.matrix_copy_attempted = true;
        if (fault != nullptr && std::strcmp(fault, "pmat_copy") == 0) {
            observation.matrix_copy_error_code_available = true;
            observation.matrix_copy_error_code = static_cast<int>(PETSC_ERR_LIB);
            record_borrowed_pmat_error(
                &observation, PETSC_ERR_LIB, "injected_borrowed_pmat_copy_failure");
            break;
        }
        if (floquet_factor_matrix_snapshot_requested() &&
            !fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
            // Refresh origin on EACH actual copy, not merely the first B.
            workspace->pmat_snapshot_copy_origin_error = PetscObjectGetId(
                reinterpret_cast<PetscObject>(borrowed_pmat), &workspace->pmat_snapshot_copy_origin_id);
            workspace->pmat_snapshot_callback_ordinal = workspace->summary.callback_ordinal;
            if (!workspace->pmat_before_duplicate_snapshot_emitted) {
                workspace->pmat_before_duplicate_snapshot_emitted = emit_floquet_factor_matrix_snapshot(
                    "B_live_pc_pmat_before_duplicate", borrowed_pmat,
                    workspace->production_context->factor_snapshot_attempt_scope_id,
                    workspace->pmat_snapshot_callback_ordinal, 0, PETSC_ERR_ARG_WRONGSTATE, false, live_pc);
                if (workspace->pmat_before_duplicate_snapshot_emitted) {
                    workspace->first_pmat_capture_callback_ordinal_available = true;
                    workspace->first_pmat_capture_callback_ordinal =
                        workspace->pmat_snapshot_callback_ordinal;
                }
            }
        }
        error = MatDuplicate(
            borrowed_pmat, MAT_COPY_VALUES, &workspace->live_pc_owned_pmat_copy);
        if (error != PETSC_SUCCESS) {
            observation.matrix_copy_error_code_available = true;
            observation.matrix_copy_error_code = static_cast<int>(error);
            record_borrowed_pmat_error(
                &observation, error, "borrowed_live_pmat_copy_failed");
            break;
        }
        observation.matrix_copy_available = true;
        MatType copied_type = nullptr;
        error = MatGetType(workspace->live_pc_owned_pmat_copy, &copied_type);
        if (error != PETSC_SUCCESS || copied_type == nullptr) {
            record_borrowed_pmat_error(
                &observation,
                error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_WRONGSTATE,
                "owned_pmat_copy_type_unavailable");
            break;
        }
        observation.copied_matrix_type_available = copy_bounded_petsc_type_name(
            copied_type,
            observation.copied_matrix_type,
            sizeof(observation.copied_matrix_type),
            &observation.copied_matrix_type_overflow);
        if (workspace->exact_shifted_matrix_available &&
            workspace->exact_shifted_matrix != nullptr) {
            error = compare_borrowed_pmat_full_explicit_entries(
                workspace->live_pc_owned_pmat_copy,
                workspace->exact_shifted_matrix,
                &observation);
            if (error != PETSC_SUCCESS) {
                if (std::strstr(observation.comparison_reason, "restore_failed") != nullptr) {
                    observation.cleanup_attempted = true;
                    observation.cleanup_succeeded = false;
                    if (!observation.cleanup_error_code_available) {
                        observation.cleanup_error_code_available = true;
                        observation.cleanup_error_code = static_cast<int>(error);
                    }
                    const PetscErrorCode cleanup_error =
                        static_cast<PetscErrorCode>(observation.cleanup_error_code);
                    observation.reason = "matrix_row_restore_failed_diagnostic_graph_quarantined";
                    workspace->cleanup_failed = true;
                    workspace->cleanup_error = cleanup_error;
                    break;
                }
                record_borrowed_pmat_error(
                    &observation, error, "full_explicit_pmat_comparison_unavailable");
                if (std::strcmp(observation.comparison_status, "error") == 0) {
                    break;
                }
            }
        } else {
            observation.comparison_status = "unavailable";
            observation.comparison_reason = "exact_reference_snapshot_unavailable";
        }
        if (fault != nullptr && std::strcmp(fault, "pattern_mismatch_fixture") == 0) {
            measure_bounded_pattern_mismatch_fixture(workspace);
            if (workspace->cleanup_failed) {
                break;
            }
        }
        if (std::strcmp(copied_type, MATSEQAIJ) != 0) {
            observation.fresh_solver_reason =
                "fresh_lu_requires_explicit_sequential_aij_pmat";
            break;
        }
        PetscInt rows = 0, columns = 0, rhs_size = 0;
        error = MatGetSize(workspace->live_pc_owned_pmat_copy, &rows, &columns);
        if (error == PETSC_SUCCESS) {
            error = VecGetSize(workspace->live_pc_rhs, &rhs_size);
        }
        if (error != PETSC_SUCCESS) {
            observation.fresh_solver_reason = "fresh_pmat_dimension_query_failed";
            record_borrowed_pmat_error(
                &observation, error, "fresh_pmat_dimension_query_failed");
            break;
        }
        if (rows <= 0 || rows != columns || rows != rhs_size) {
            observation.fresh_solver_reason = "fresh_pmat_rhs_dimension_mismatch";
            record_borrowed_pmat_error(
                &observation, PETSC_ERR_ARG_SIZ, "fresh_pmat_rhs_dimension_mismatch");
            break;
        }
        if (live_pc == nullptr ||
            !workspace->summary.live_pc_observation.pc_type_available ||
            std::strcmp(workspace->summary.live_pc_observation.pc_type, PCLU) != 0) {
            observation.fresh_solver_reason = "borrowed_live_pc_is_not_lu";
            break;
        }
        MatSolverType actual_package = nullptr;
        error = PCFactorGetMatSolverType(live_pc, &actual_package);
        if (error != PETSC_SUCCESS || actual_package == nullptr) {
            observation.fresh_solver_reason = "actual_live_lu_package_unavailable";
            record_borrowed_pmat_error(
                &observation,
                error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_WRONGSTATE,
                "actual_live_lu_package_unavailable");
            break;
        }
        observation.actual_solver_package_available = copy_bounded_petsc_type_name(
            actual_package,
            observation.actual_solver_package,
            sizeof(observation.actual_solver_package),
            &observation.actual_solver_package_overflow);
        if (fault != nullptr && std::strcmp(fault, "fresh_setup") == 0) {
            observation.fresh_ksp_setup_error_code_available = true;
            observation.fresh_ksp_setup_error_code = static_cast<int>(PETSC_ERR_LIB);
            observation.fresh_solver_status = "partial";
            observation.fresh_solver_reason = "injected_fresh_lu_setup_failure";
            record_borrowed_pmat_error(
                &observation, PETSC_ERR_LIB, "injected_fresh_lu_setup_failure");
            break;
        }
        error = VecDuplicate(
            workspace->live_pc_rhs,
            &workspace->live_pc_owned_pmat_solution);
        if (error == PETSC_SUCCESS) {
            error = KSPCreate(PETSC_COMM_SELF, &workspace->live_pc_owned_pmat_ksp);
        }
        if (error == PETSC_SUCCESS) {
            error = KSPSetOperators(
                workspace->live_pc_owned_pmat_ksp,
                workspace->live_pc_owned_pmat_copy,
                workspace->live_pc_owned_pmat_copy);
        }
        if (error == PETSC_SUCCESS) {
            error = KSPSetType(workspace->live_pc_owned_pmat_ksp, KSPPREONLY);
        }
        PC fresh_pc = nullptr;
        if (error == PETSC_SUCCESS) {
            error = KSPGetPC(workspace->live_pc_owned_pmat_ksp, &fresh_pc);
        }
        if (error == PETSC_SUCCESS && fresh_pc == nullptr) {
            error = PETSC_ERR_ARG_WRONGSTATE;
        }
        if (error == PETSC_SUCCESS) {
            error = PCSetType(fresh_pc, PCLU);
            observation.fresh_pc_type_configured = error == PETSC_SUCCESS;
        }
        if (error == PETSC_SUCCESS) {
            error = PCFactorSetMatSolverType(fresh_pc, actual_package);
            observation.fresh_solver_package_configured = error == PETSC_SUCCESS;
            if (error == PETSC_SUCCESS) {
                copy_bounded_petsc_type_name(
                    actual_package,
                    observation.fresh_solver_package,
                    sizeof(observation.fresh_solver_package),
                    &observation.fresh_solver_package_overflow);
            }
        }
        if (error == PETSC_SUCCESS) {
            error = PCFactorReorderForNonzeroDiagonal(fresh_pc, 1.0e-12);
            observation.fresh_reorder_threshold_configured = error == PETSC_SUCCESS;
        }
        if (error == PETSC_SUCCESS) {
            error = PCFactorSetShiftType(fresh_pc, MAT_SHIFT_NONZERO);
            observation.fresh_shift_type_configured = error == PETSC_SUCCESS;
        }
        const double shift_amount = workspace->summary.shifted_lu_policy_comparison
            .requested_factorization_shift_amount;
        if (error == PETSC_SUCCESS &&
            (!std::isfinite(shift_amount) || shift_amount <= 0.0)) {
            error = PETSC_ERR_ARG_WRONGSTATE;
        }
        if (error == PETSC_SUCCESS) {
            error = PCFactorSetShiftAmount(fresh_pc, static_cast<PetscReal>(shift_amount));
            if (error == PETSC_SUCCESS) {
                observation.fresh_shift_amount_configured_available = true;
                observation.fresh_shift_amount_configured = shift_amount;
            }
        }
        if (error == PETSC_SUCCESS) {
            error = KSPSetErrorIfNotConverged(
                workspace->live_pc_owned_pmat_ksp, PETSC_FALSE);
        }
        if (error == PETSC_SUCCESS) {
            error = KSPSetInitialGuessNonzero(
                workspace->live_pc_owned_pmat_ksp, PETSC_FALSE);
        }
        if (error == PETSC_SUCCESS) {
            const bool first_b_callback_matches =
                workspace->pmat_before_duplicate_snapshot_emitted &&
                workspace->first_pmat_capture_callback_ordinal_available &&
                workspace->summary.callback_ordinal == static_cast<std::uint64_t>(
                    workspace->first_pmat_capture_callback_ordinal);
            if (!workspace->pmat_before_fresh_setup_snapshot_emitted &&
                first_b_callback_matches) {
                workspace->pmat_before_fresh_setup_snapshot_emitted = emit_floquet_factor_matrix_snapshot(
                    "C_owned_copy_before_fresh_setup", workspace->live_pc_owned_pmat_copy,
                    workspace->production_context->factor_snapshot_attempt_scope_id,
                    workspace->first_pmat_capture_callback_ordinal,
                    workspace->pmat_snapshot_copy_origin_id, workspace->pmat_snapshot_copy_origin_error,
                    workspace->pmat_before_duplicate_snapshot_emitted, fresh_pc);
            }
            (void)emit_floquet_factor_phase_marker("fresh_setup_begin");
            error = KSPSetUp(workspace->live_pc_owned_pmat_ksp);
            (void)emit_floquet_factor_phase_marker("fresh_setup_end");
        }
        if (error != PETSC_SUCCESS) {
            observation.fresh_ksp_setup_error_code_available = true;
            observation.fresh_ksp_setup_error_code = static_cast<int>(error);
            observation.fresh_solver_status = "partial";
            observation.fresh_solver_reason = "fresh_owned_lu_setup_failed";
            record_borrowed_pmat_error(
                &observation, error, "fresh_owned_lu_setup_failed");
            break;
        }
        observation.fresh_ksp_setup_available = true;
        observation.fresh_solver_status = "ready";
        observation.fresh_solver_reason = "fresh_owned_lu_ready";
    } while (false);
    return PETSC_SUCCESS;
}

void measure_candidate_owned_pmat_fresh_solution(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    double rhs_norm) noexcept
{
    auto &observation = workspace->summary.live_pc_observation.borrowed_pmat_copy;
    if (!observation.fresh_ksp_setup_available ||
        workspace->live_pc_owned_pmat_ksp == nullptr ||
        workspace->live_pc_owned_pmat_solution == nullptr ||
        workspace->live_pc_rhs == nullptr || workspace->live_pc_solution == nullptr) {
        return;
    }
    observation.same_private_rhs_available =
        std::isfinite(rhs_norm) && rhs_norm >= 0.0;
    if (!observation.same_private_rhs_available) {
        observation.fresh_solver_status = "partial";
        observation.fresh_solver_reason = "same_private_rhs_norm_unavailable";
        record_borrowed_pmat_error(
            &observation, PETSC_ERR_FP, "same_private_rhs_norm_unavailable");
        return;
    }
    observation.same_private_rhs_l2_norm = rhs_norm;
    observation.fresh_solve_attempted = true;
    const char *fault = std::getenv("FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT");
    if (fault != nullptr && std::strcmp(fault, "fresh_solve") == 0) {
        observation.fresh_solve_fault_injected = true;
        observation.fresh_solve_error_code_available = true;
        observation.fresh_solve_error_code = static_cast<int>(PETSC_ERR_LIB);
        observation.fresh_solver_status = "partial";
        observation.fresh_solver_reason = "injected_fresh_lu_solve_failure";
        record_borrowed_pmat_error(
            &observation, PETSC_ERR_LIB, "injected_fresh_lu_solve_failure");
        return;
    }
    PetscErrorCode error = VecSet(
        workspace->live_pc_owned_pmat_solution,
        static_cast<PetscScalar>(0.0));
    if (error == PETSC_SUCCESS) {
        error = KSPSolve(
            workspace->live_pc_owned_pmat_ksp,
            workspace->live_pc_rhs,
            workspace->live_pc_owned_pmat_solution);
    }
    if (error != PETSC_SUCCESS) {
        observation.fresh_solve_error_code_available = true;
        observation.fresh_solve_error_code = static_cast<int>(error);
        observation.fresh_solver_status = "partial";
        observation.fresh_solver_reason = "fresh_owned_lu_solve_failed";
        record_borrowed_pmat_error(
            &observation, error, "fresh_owned_lu_solve_failed");
        return;
    }
    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    error = KSPGetConvergedReason(workspace->live_pc_owned_pmat_ksp, &reason);
    if (error != PETSC_SUCCESS) {
        observation.fresh_solve_error_code_available = true;
        observation.fresh_solve_error_code = static_cast<int>(error);
        observation.fresh_solver_status = "partial";
        observation.fresh_solver_reason = "fresh_owned_lu_reason_unavailable";
        record_borrowed_pmat_error(
            &observation, error, "fresh_owned_lu_reason_unavailable");
        return;
    }
    observation.fresh_converged_reason_available = true;
    observation.fresh_converged_reason = static_cast<int>(reason);
    if (reason <= 0) {
        observation.fresh_solver_status = "partial";
        observation.fresh_solver_reason = "fresh_owned_lu_did_not_converge";
        record_borrowed_pmat_error(
            &observation, PETSC_ERR_NOT_CONVERGED, "fresh_owned_lu_did_not_converge");
        return;
    }
    observation.fresh_solve_available = true;

    error = MatMult(
        workspace->live_pc_owned_pmat_copy,
        workspace->live_pc_owned_pmat_solution,
        workspace->live_pc_pmat_action);
    if (error == PETSC_SUCCESS) {
        error = VecAXPY(
            workspace->live_pc_pmat_action,
            static_cast<PetscScalar>(-1.0),
            workspace->live_pc_rhs);
    }
    PetscReal pmat_residual = std::numeric_limits<PetscReal>::quiet_NaN();
    if (error == PETSC_SUCCESS) {
        error = VecNorm(workspace->live_pc_pmat_action, NORM_2, &pmat_residual);
    }
    if (error != PETSC_SUCCESS || !std::isfinite(static_cast<double>(pmat_residual)) ||
        pmat_residual < 0.0) {
        record_borrowed_pmat_error(
            &observation,
            error != PETSC_SUCCESS ? error : PETSC_ERR_FP,
            "fresh_owned_pmat_residual_unavailable");
        return;
    }
    observation.fresh_pmat_residual_l2_norm_available = true;
    observation.fresh_pmat_residual_l2_norm = static_cast<double>(pmat_residual);
    PetscReal pmat_relative = std::numeric_limits<PetscReal>::quiet_NaN();
    error = detail::calculate_floquet_relative_residual(
        pmat_residual, static_cast<PetscReal>(rhs_norm), &pmat_relative);
    if (error != PETSC_SUCCESS) {
        record_borrowed_pmat_error(
            &observation, error, "fresh_owned_pmat_relative_residual_unavailable");
        return;
    }
    observation.fresh_pmat_relative_residual_available = true;
    observation.fresh_pmat_relative_residual = static_cast<double>(pmat_relative);

    const double scale = workspace->summary.preconditioner_normalization_scale;
    if (!std::isfinite(scale) || scale <= 0.0) {
        record_borrowed_pmat_error(
            &observation, PETSC_ERR_FP, "fresh_solution_scale_unavailable");
        return;
    }
    error = VecCopy(
        workspace->live_pc_owned_pmat_solution,
        workspace->live_pc_operator_solution);
    if (error == PETSC_SUCCESS) {
        error = VecScale(
            workspace->live_pc_operator_solution,
            static_cast<PetscScalar>(scale));
    }
    if (error == PETSC_SUCCESS) {
        error = apply_isolated_candidate_shifted_action(
            workspace,
            workspace->live_pc_operator_solution,
            workspace->live_pc_operator_action);
    }
    if (error == PETSC_SUCCESS) {
        error = VecAXPY(
            workspace->live_pc_operator_action,
            static_cast<PetscScalar>(-1.0),
            workspace->live_pc_rhs);
    }
    PetscReal shifted_residual = std::numeric_limits<PetscReal>::quiet_NaN();
    if (error == PETSC_SUCCESS) {
        error = VecNorm(workspace->live_pc_operator_action, NORM_2, &shifted_residual);
    }
    if (error != PETSC_SUCCESS || !std::isfinite(static_cast<double>(shifted_residual)) ||
        shifted_residual < 0.0) {
        record_borrowed_pmat_error(
            &observation,
            error != PETSC_SUCCESS ? error : PETSC_ERR_FP,
            "fresh_isolated_shifted_residual_unavailable");
        return;
    }
    observation.fresh_shifted_operator_residual_l2_norm_available = true;
    observation.fresh_shifted_operator_residual_l2_norm =
        static_cast<double>(shifted_residual);
    PetscReal shifted_relative = std::numeric_limits<PetscReal>::quiet_NaN();
    error = detail::calculate_floquet_relative_residual(
        shifted_residual, static_cast<PetscReal>(rhs_norm), &shifted_relative);
    if (error != PETSC_SUCCESS) {
        record_borrowed_pmat_error(
            &observation, error, "fresh_isolated_shifted_relative_residual_unavailable");
        return;
    }
    observation.fresh_shifted_operator_relative_residual_available = true;
    observation.fresh_shifted_operator_relative_residual =
        static_cast<double>(shifted_relative);
    error = floquet_candidate_relative_vector_defect(
        workspace->live_pc_solution,
        workspace->live_pc_owned_pmat_solution,
        workspace->difference,
        &observation.live_vs_fresh_solution_relative_defect);
    if (error != PETSC_SUCCESS) {
        record_borrowed_pmat_error(
            &observation, error, "live_vs_fresh_solution_defect_unavailable");
        return;
    }
    observation.live_vs_fresh_solution_relative_defect_available = true;
    observation.fresh_solver_status = "measured";
    observation.fresh_solver_reason = "fresh_owned_lu_residuals_measured";
}

PetscErrorCode capture_candidate_borrowed_pmat_copy(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    PC live_pc,
    Mat borrowed_pmat,
    double rhs_norm) noexcept
{
    if (workspace == nullptr) {
        return PETSC_SUCCESS;
    }
    auto &observation = workspace->summary.live_pc_observation.borrowed_pmat_copy;
    observation = {};
    observation.requested = true;
    observation.status = "unavailable";
    observation.reason = "borrowed_pmat_copy_not_started";
    observation.comparison_status = "unavailable";
    observation.comparison_reason = "comparison_not_started";
    observation.fresh_solver_status = "unavailable";
    observation.fresh_solver_reason = "fresh_solver_not_started";
    observation.fresh_reorder_threshold = 1.0e-12;
    prepare_candidate_owned_pmat_copy_and_lu(workspace, live_pc, borrowed_pmat);
    measure_candidate_owned_pmat_fresh_solution(workspace, rhs_norm);
    const PetscErrorCode cleanup_error =
        destroy_candidate_live_pmat_copy_resources(workspace);
    if (cleanup_error != PETSC_SUCCESS) {
        return cleanup_error;
    }
    observation.available =
        observation.full_explicit_entry_comparison_available &&
        observation.fresh_ksp_setup_available &&
        observation.fresh_solve_available &&
        observation.same_private_rhs_available &&
        observation.fresh_pmat_residual_l2_norm_available &&
        observation.fresh_pmat_relative_residual_available &&
        observation.fresh_shifted_operator_residual_l2_norm_available &&
        observation.fresh_shifted_operator_relative_residual_available &&
        observation.live_vs_fresh_solution_relative_defect_available &&
        observation.cleanup_succeeded;
    if (observation.available) {
        observation.status = "measured";
        observation.reason = "owned_pmat_copy_compared_and_fresh_lu_measured";
    } else if (observation.status == "unavailable" && observation.matrix_copy_attempted) {
        observation.status = "partial";
        observation.reason = "owned_pmat_copy_measurement_incomplete";
    }
    return PETSC_SUCCESS;
}

PetscErrorCode capture_candidate_live_pc_observation(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    KSP live_ksp,
    Mat shifted_operator,
    Vec shifted_rhs,
    Vec candidate_solution) noexcept
{
    if (workspace == nullptr) {
        return PETSC_SUCCESS;
    }
    snapshot_floquet_phi_backing_bytes_before_observation(workspace->production_context);
    auto &observation = workspace->summary.live_pc_observation;
    observation = {};
    observation.requested = true;
    observation.available = false;
    observation.status = "unavailable";
    observation.reason = "live_pc_observation_not_started";
    observation.borrowed_pmat_copy.requested = true;
    observation.borrowed_pmat_copy.reason = "awaiting_live_pc_apply_and_owned_copy";
    const double preconditioner_scale =
        workspace->summary.preconditioner_normalization_scale;
    if (std::isfinite(preconditioner_scale) && preconditioner_scale > 0.0) {
        observation.preconditioner_normalization_scale_available = true;
        observation.preconditioner_normalization_scale = preconditioner_scale;
    }

    const auto record_first_error = [&observation](PetscErrorCode error) {
        if (error != PETSC_SUCCESS && !observation.first_error_code_available) {
            observation.first_error_code_available = true;
            observation.first_error_code = static_cast<int>(error);
        }
    };
    const auto mark_partial =
        [&observation, &record_first_error](PetscErrorCode error, const char *reason) {
            record_first_error(error);
            observation.status = "partial";
            observation.reason = reason;
            return PETSC_SUCCESS;
        };

    const auto transaction =
        detail::run_floquet_candidate_diagnostic_capture_transaction(
            []() {
                return PetscPushErrorHandler(PetscReturnErrorHandler, nullptr);
            },
            [&]() -> PetscErrorCode {
                if (live_ksp == nullptr) {
                    observation.reason = "live_ksp_unavailable";
                    return PETSC_SUCCESS;
                }

                PC live_pc = nullptr;
                PetscErrorCode error = KSPGetPC(live_ksp, &live_pc);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(error, "live_pc_query_failed");
                }
                if (live_pc == nullptr) {
                    observation.reason = "live_pc_unavailable";
                    return PETSC_SUCCESS;
                }
                observation.pc_available = true;

                const char *pc_type = nullptr;
                error = PCGetType(live_pc, &pc_type);
                if (error == PETSC_SUCCESS) {
                    observation.pc_type_available = copy_bounded_petsc_type_name(
                        pc_type,
                        observation.pc_type,
                        sizeof(observation.pc_type),
                        &observation.pc_type_overflow);
                    if (!observation.pc_type_available && pc_type == nullptr) {
                        record_first_error(PETSC_ERR_ARG_WRONGSTATE);
                    }
                } else {
                    record_first_error(error);
                }

                PCSide pc_side = PC_SIDE_DEFAULT;
                error = KSPGetPCSide(live_ksp, &pc_side);
                if (error == PETSC_SUCCESS) {
                    observation.pc_side_available = true;
                    observation.pc_side = static_cast<int>(pc_side);
                } else {
                    record_first_error(error);
                }

                PetscBool diagonal_scaling = PETSC_FALSE;
                error = KSPGetDiagonalScale(live_ksp, &diagonal_scaling);
                if (error == PETSC_SUCCESS) {
                    observation.ksp_diagonal_scaling_available = true;
                    observation.ksp_diagonal_scaling_enabled =
                        diagonal_scaling == PETSC_TRUE;
                } else {
                    record_first_error(error);
                }

                Mat ksp_operator = nullptr;
                Mat ksp_pmat = nullptr;
                error = KSPGetOperators(live_ksp, &ksp_operator, &ksp_pmat);
                if (error == PETSC_SUCCESS) {
                    observation.ksp_pmat_available = ksp_pmat != nullptr;
                } else {
                    record_first_error(error);
                }

                Mat pc_operator = nullptr;
                Mat pc_pmat = nullptr;
                error = PCGetOperators(live_pc, &pc_operator, &pc_pmat);
                if (error == PETSC_SUCCESS) {
                    observation.pc_pmat_available = pc_pmat != nullptr;
                } else {
                    record_first_error(error);
                }
                if (observation.pc_pmat_available) {
                    const char *pmat_type = nullptr;
                    error = MatGetType(pc_pmat, &pmat_type);
                    if (error == PETSC_SUCCESS) {
                        observation.pmat_type_available =
                            copy_bounded_petsc_type_name(
                                pmat_type,
                                observation.pmat_type,
                                sizeof(observation.pmat_type),
                                &observation.pmat_type_overflow);
                        if (!observation.pmat_type_available &&
                            pmat_type == nullptr) {
                            record_first_error(PETSC_ERR_ARG_WRONGSTATE);
                        }
                    } else {
                        record_first_error(error);
                    }
                }
                if (observation.pc_pmat_available &&
                    observation.ksp_pmat_available) {
                    observation.pc_and_ksp_pmat_identity_available = true;
                    observation.pc_and_ksp_pmat_identical =
                        pc_pmat == ksp_pmat;
                }
                if (observation.pc_pmat_available &&
                    workspace->exact_shifted_matrix_available &&
                    workspace->exact_shifted_matrix != nullptr) {
                    observation.pc_pmat_matches_expected_available = true;
                    observation.pc_pmat_matches_expected =
                        pc_pmat == workspace->expected_shifted_pmat;
                }
                (void)pc_operator;
                (void)ksp_operator;

                const bool vector_workspace_available =
                    workspace->live_pc_rhs != nullptr &&
                    workspace->live_pc_solution != nullptr &&
                    workspace->live_pc_repeat_solution != nullptr &&
                    workspace->live_pc_candidate_snapshot != nullptr &&
                    workspace->live_pc_pmat_action != nullptr &&
                    workspace->live_pc_expected_pmat_action != nullptr &&
                    workspace->live_pc_operator_solution != nullptr &&
                    workspace->live_pc_operator_action != nullptr &&
                    workspace->live_pc_residual != nullptr &&
                    workspace->difference != nullptr;
                if (workspace->live_pc_candidate_snapshot == nullptr ||
                    candidate_solution == nullptr) {
                    observation.reason = "candidate_snapshot_workspace_unavailable";
                    return PETSC_SUCCESS;
                }
                error = VecCopy(
                    candidate_solution,
                    workspace->live_pc_candidate_snapshot);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(error, "candidate_snapshot_unavailable");
                }
                observation.candidate_snapshot_available = true;
                if (!detail::floquet_live_pc_observation_inputs_available(
                        observation.pc_available,
                        observation.pc_pmat_available,
                        shifted_rhs != nullptr,
                        observation.candidate_snapshot_available,
                        vector_workspace_available)) {
                    observation.reason = !observation.pc_pmat_available
                        ? "live_pc_pmat_unavailable"
                        : "live_pc_observation_workspace_unavailable";
                    return PETSC_SUCCESS;
                }
                if (shifted_operator == nullptr) {
                    observation.reason = "live_shifted_operator_unavailable";
                    return PETSC_SUCCESS;
                }

                PetscReal rhs_norm = std::numeric_limits<PetscReal>::quiet_NaN();
                error = VecCopy(shifted_rhs, workspace->live_pc_rhs);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(error, "live_rhs_snapshot_unavailable");
                }
                error = VecNorm(workspace->live_pc_rhs, NORM_2, &rhs_norm);
                if (error != PETSC_SUCCESS ||
                    !std::isfinite(static_cast<double>(rhs_norm)) ||
                    rhs_norm < 0.0) {
                    return mark_partial(
                        error != PETSC_SUCCESS ? error : PETSC_ERR_FP,
                        "live_rhs_norm_unavailable");
                }
                observation.rhs_l2_norm_available = true;
                observation.rhs_l2_norm = static_cast<double>(rhs_norm);

                ++observation.pc_apply_attempt_count;
                // Private fault injection is reachable only inside the opt-in diagnostic.
                const char *fault =
                    std::getenv("FULLMAG_FLOQUET_LIVE_PC_DIAGNOSTIC_FAULT");
                if (fault != nullptr && std::strcmp(fault, "pc_apply") == 0) {
                    observation.pc_apply_fault_injected = true;
                    observation.pc_apply_error_code_available = true;
                    observation.pc_apply_error_code = static_cast<int>(PETSC_ERR_LIB);
                    record_first_error(PETSC_ERR_LIB);
                    observation.status = "error";
                    observation.reason = "live_pc_apply_failed";
                    return PETSC_ERR_LIB;
                }
                error = PCApply(
                    live_pc,
                    workspace->live_pc_rhs,
                    workspace->live_pc_solution);
                if (error != PETSC_SUCCESS) {
                    observation.pc_apply_error_code_available = true;
                    observation.pc_apply_error_code = static_cast<int>(error);
                    record_first_error(error);
                    observation.status = "error";
                    observation.reason = "live_pc_apply_failed";
                    return error;
                }
                ++observation.pc_apply_success_count;

                PetscBool candidate_unchanged = PETSC_FALSE;
                error = VecEqual(
                    workspace->live_pc_candidate_snapshot,
                    candidate_solution,
                    &candidate_unchanged);
                if (error != PETSC_SUCCESS) {
                    record_first_error(error);
                    observation.status = "error";
                    observation.reason = "candidate_snapshot_check_failed";
                    return error;
                }
                observation.candidate_unchanged_after_first_apply_available = true;
                observation.candidate_unchanged_after_first_apply =
                    candidate_unchanged == PETSC_TRUE;
                if (!observation.candidate_unchanged_after_first_apply) {
                    record_first_error(PETSC_ERR_ARG_WRONGSTATE);
                    observation.status = "error";
                    observation.reason = "candidate_changed_during_live_pc_apply";
                    return PETSC_ERR_ARG_WRONGSTATE;
                }

                error = capture_candidate_borrowed_pmat_copy(
                    workspace, live_pc, pc_pmat, static_cast<double>(rhs_norm));
                if (error != PETSC_SUCCESS) {
                    return error;
                }

                ++observation.pmat_action_attempt_count;
                error = MatMult(
                    pc_pmat,
                    workspace->live_pc_solution,
                    workspace->live_pc_pmat_action);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(error, "live_pmat_action_unavailable");
                }
                if (workspace->exact_shifted_matrix_available &&
                    workspace->exact_shifted_matrix != nullptr) {
                    error = MatMult(
                        workspace->exact_shifted_matrix,
                        workspace->live_pc_solution,
                        workspace->live_pc_expected_pmat_action);
                    if (error == PETSC_SUCCESS) {
                        error = floquet_candidate_relative_vector_defect(
                            workspace->live_pc_pmat_action,
                            workspace->live_pc_expected_pmat_action,
                            workspace->difference,
                            &observation.expected_pmat_action_relative_defect);
                    }
                    if (error == PETSC_SUCCESS) {
                        observation.expected_pmat_action_defect_available = true;
                    } else {
                        return mark_partial(
                            error,
                            "expected_normalized_pmat_action_unavailable");
                    }
                }

                error = VecCopy(
                    workspace->live_pc_pmat_action,
                    workspace->live_pc_residual);
                if (error == PETSC_SUCCESS) {
                    error = VecAXPY(
                        workspace->live_pc_residual,
                        static_cast<PetscScalar>(-1.0),
                        workspace->live_pc_rhs);
                }
                PetscReal pmat_residual_norm =
                    std::numeric_limits<PetscReal>::quiet_NaN();
                if (error == PETSC_SUCCESS) {
                    error = VecNorm(
                        workspace->live_pc_residual,
                        NORM_2,
                        &pmat_residual_norm);
                }
                if (error != PETSC_SUCCESS ||
                    !std::isfinite(static_cast<double>(pmat_residual_norm)) ||
                    pmat_residual_norm < 0.0) {
                    return mark_partial(
                        error != PETSC_SUCCESS ? error : PETSC_ERR_FP,
                        "live_pmat_residual_unavailable");
                }
                observation.pmat_residual_l2_norm_available = true;
                observation.pmat_residual_l2_norm =
                    static_cast<double>(pmat_residual_norm);
                PetscReal pmat_relative_residual =
                    std::numeric_limits<PetscReal>::quiet_NaN();
                error = detail::calculate_floquet_relative_residual(
                    pmat_residual_norm,
                    rhs_norm,
                    &pmat_relative_residual);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(error, "live_pmat_relative_residual_unavailable");
                }
                observation.pmat_relative_residual_available = true;
                observation.pmat_relative_residual =
                    static_cast<double>(pmat_relative_residual);

                error = VecCopy(
                    workspace->live_pc_solution,
                    workspace->live_pc_operator_solution);
                if (error == PETSC_SUCCESS) {
                    error = VecScale(
                        workspace->live_pc_operator_solution,
                        static_cast<PetscScalar>(
                            workspace->summary.preconditioner_normalization_scale));
                }
                if (error == PETSC_SUCCESS) {
                    ++observation.shifted_operator_action_attempt_count;
                    error = apply_isolated_candidate_shifted_action(
                        workspace,
                        workspace->live_pc_operator_solution,
                        workspace->live_pc_operator_action);
                }
                if (error == PETSC_SUCCESS) {
                    error = VecAXPY(
                        workspace->live_pc_operator_action,
                        static_cast<PetscScalar>(-1.0),
                        workspace->live_pc_rhs);
                }
                PetscReal shifted_residual_norm =
                    std::numeric_limits<PetscReal>::quiet_NaN();
                if (error == PETSC_SUCCESS) {
                    error = VecNorm(
                        workspace->live_pc_operator_action,
                        NORM_2,
                        &shifted_residual_norm);
                }
                if (error != PETSC_SUCCESS ||
                    !std::isfinite(static_cast<double>(shifted_residual_norm)) ||
                    shifted_residual_norm < 0.0) {
                    return mark_partial(
                        error != PETSC_SUCCESS ? error : PETSC_ERR_FP,
                        "isolated_shifted_operator_residual_unavailable");
                }
                observation.shifted_operator_residual_l2_norm_available = true;
                observation.shifted_operator_residual_l2_norm =
                    static_cast<double>(shifted_residual_norm);
                PetscReal shifted_relative_residual =
                    std::numeric_limits<PetscReal>::quiet_NaN();
                error = detail::calculate_floquet_relative_residual(
                    shifted_residual_norm,
                    rhs_norm,
                    &shifted_relative_residual);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(
                        error,
                        "isolated_shifted_operator_relative_residual_unavailable");
                }
                observation.shifted_operator_relative_residual_available = true;
                observation.shifted_operator_relative_residual =
                    static_cast<double>(shifted_relative_residual);

                ++observation.repeat_pc_apply_attempt_count;
                error = PCApply(
                    live_pc,
                    workspace->live_pc_rhs,
                    workspace->live_pc_repeat_solution);
                if (error != PETSC_SUCCESS) {
                    observation.repeat_pc_apply_error_code_available = true;
                    observation.repeat_pc_apply_error_code =
                        static_cast<int>(error);
                    record_first_error(error);
                    observation.status = "error";
                    observation.reason = "live_pc_repeat_apply_failed";
                    return error;
                }
                ++observation.repeat_pc_apply_success_count;

                candidate_unchanged = PETSC_FALSE;
                error = VecEqual(
                    workspace->live_pc_candidate_snapshot,
                    candidate_solution,
                    &candidate_unchanged);
                if (error != PETSC_SUCCESS) {
                    record_first_error(error);
                    observation.status = "error";
                    observation.reason = "candidate_snapshot_check_failed";
                    return error;
                }
                observation.candidate_unchanged_after_repeat_apply_available = true;
                observation.candidate_unchanged_after_repeat_apply =
                    candidate_unchanged == PETSC_TRUE;
                if (!observation.candidate_unchanged_after_repeat_apply) {
                    record_first_error(PETSC_ERR_ARG_WRONGSTATE);
                    observation.status = "error";
                    observation.reason = "candidate_changed_during_live_pc_repeat_apply";
                    return PETSC_ERR_ARG_WRONGSTATE;
                }

                error = floquet_candidate_relative_vector_defect(
                    workspace->live_pc_solution,
                    workspace->live_pc_repeat_solution,
                    workspace->difference,
                    &observation.repeatability_relative_defect);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(
                        error,
                        "live_pc_repeatability_unavailable");
                }
                observation.repeatability_relative_defect_available = true;

                PetscBool production_phi_rhs_unchanged = PETSC_FALSE;
                error = VecEqual(
                    workspace->production_phi_rhs,
                    workspace->production_context->phi_rhs,
                    &production_phi_rhs_unchanged);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(
                        error,
                        "production_phi_rhs_invariance_unavailable");
                }
                observation.
                    production_phi_rhs_unchanged_after_observation_available =
                        true;
                observation.production_phi_rhs_unchanged_after_observation =
                    production_phi_rhs_unchanged == PETSC_TRUE;
                PetscBool production_phi_solution_unchanged = PETSC_FALSE;
                error = VecEqual(
                    workspace->production_phi_solution,
                    workspace->production_context->phi_solution,
                    &production_phi_solution_unchanged);
                if (error != PETSC_SUCCESS) {
                    return mark_partial(
                        error,
                        "production_phi_solution_invariance_unavailable");
                }
                observation.
                    production_phi_solution_unchanged_after_observation_available =
                        true;
                observation.
                    production_phi_solution_unchanged_after_observation =
                        production_phi_solution_unchanged == PETSC_TRUE;
                if (!observation.production_phi_rhs_unchanged_after_observation ||
                    !observation.
                        production_phi_solution_unchanged_after_observation) {
                    record_first_error(PETSC_ERR_ARG_WRONGSTATE);
                    observation.status = "error";
                    observation.reason =
                        "production_phi_workspace_mutated_during_live_pc_observation";
                    return PETSC_ERR_ARG_WRONGSTATE;
                }

                const bool core_available =
                    observation.pc_apply_success_count == 1u &&
                    observation.repeat_pc_apply_success_count == 1u &&
                    observation.pmat_residual_l2_norm_available &&
                    observation.pmat_relative_residual_available &&
                    observation.shifted_operator_residual_l2_norm_available &&
                    observation.shifted_operator_relative_residual_available &&
                    observation.repeatability_relative_defect_available &&
                    observation.candidate_unchanged_after_first_apply_available &&
                    observation.candidate_unchanged_after_first_apply &&
                    observation.candidate_unchanged_after_repeat_apply_available &&
                    observation.candidate_unchanged_after_repeat_apply &&
                    observation.
                        production_phi_rhs_unchanged_after_observation_available &&
                    observation.production_phi_rhs_unchanged_after_observation &&
                    observation.
                        production_phi_solution_unchanged_after_observation_available &&
                    observation.production_phi_solution_unchanged_after_observation;
                observation.available = core_available;
                observation.status = core_available &&
                        !observation.first_error_code_available
                    ? "measured"
                    : "partial";
                observation.reason = core_available &&
                        !observation.first_error_code_available
                    ? "live_pc_action_observed"
                    : "live_pc_observation_partial";
                return PETSC_SUCCESS;
            },
            []() { return PetscPopErrorHandler(); });

    if (transaction.push_error != PETSC_SUCCESS) {
        record_first_error(transaction.push_error);
        observation.status = "unavailable";
        observation.reason = "petsc_return_error_handler_push_failed";
    }
    if (transaction.capture_error != PETSC_SUCCESS) {
        record_first_error(transaction.capture_error);
    }
    if (transaction.pop_error != PETSC_SUCCESS) {
        workspace->cleanup_failed = true;
        workspace->cleanup_error = transaction.pop_error;
        record_first_error(transaction.pop_error);
        if (transaction.capture_error == PETSC_SUCCESS) {
            observation.status = "unavailable";
            observation.reason = "petsc_return_error_handler_restore_failed";
        }
    }
    return detail::floquet_live_pc_capture_fatal_error(transaction);
}

void begin_candidate_operator_diagnostic_sample(
    void *raw_workspace,
    PetscInt iteration,
    std::uint64_t callback_ordinal) noexcept;
PetscErrorCode capture_candidate_operator_diagnostic_sample(
    void *raw_workspace,
    PetscInt iteration,
    std::uint64_t callback_ordinal,
    KSP live_ksp,
    Mat shifted_operator,
    Vec shifted_rhs,
    Vec candidate_solution,
    Vec shifted_operator_action) noexcept;

void record_candidate_diagnostic_error(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    PetscErrorCode error) noexcept
{
    if (workspace == nullptr) {
        return;
    }
    ++workspace->summary.measurement_failure_count;
    workspace->summary.last_error_code = static_cast<int>(
        error != PETSC_SUCCESS ? error : PETSC_ERR_LIB);
    workspace->summary.status = "partial";
    workspace->summary.reason = "one_or_more_measurements_unavailable";
}

void initialize_candidate_shifted_lu_policy(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    Mat *matrix_slot,
    KSP *ksp_slot,
    FloquetCandidateOperatorDiagnostic::ShiftedLuPolicyOutcome *outcome,
    decltype(MAT_SHIFT_NONE) shift_type,
    PetscReal factorization_shift_amount)
{
    if (workspace == nullptr || matrix_slot == nullptr || ksp_slot == nullptr ||
        outcome == nullptr || workspace->exact_shifted_matrix == nullptr) {
        if (workspace != nullptr && outcome != nullptr) {
            outcome->factorization_setup_error_code = PETSC_ERR_ARG_WRONGSTATE;
            record_candidate_diagnostic_error(workspace, PETSC_ERR_ARG_WRONGSTATE);
        }
        return;
    }

    PetscErrorCode error = MatDuplicate(
        workspace->exact_shifted_matrix,
        MAT_COPY_VALUES,
        matrix_slot);
    if (error == PETSC_SUCCESS) {
        error = KSPCreate(PETSC_COMM_SELF, ksp_slot);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetOperators(*ksp_slot, *matrix_slot, *matrix_slot);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetType(*ksp_slot, KSPPREONLY);
    }
    PC pc = nullptr;
    if (error == PETSC_SUCCESS) {
        error = KSPGetPC(*ksp_slot, &pc);
        if (error == PETSC_SUCCESS && pc == nullptr) {
            error = PETSC_ERR_ARG_WRONGSTATE;
        }
    }
    if (error == PETSC_SUCCESS) {
        error = PCSetType(pc, PCLU);
    }
    if (error == PETSC_SUCCESS) {
        error = PCFactorReorderForNonzeroDiagonal(pc, 1.0e-12);
    }
    if (error == PETSC_SUCCESS) {
        error = PCFactorSetShiftType(pc, shift_type);
    }
    if (error == PETSC_SUCCESS && shift_type == MAT_SHIFT_NONZERO) {
        error = PCFactorSetShiftAmount(pc, factorization_shift_amount);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetErrorIfNotConverged(*ksp_slot, PETSC_FALSE);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetUp(*ksp_slot);
    }
    if (error != PETSC_SUCCESS) {
        outcome->factorization_setup_error_code = static_cast<int>(error);
        record_candidate_diagnostic_error(workspace, error);
        return;
    }
    outcome->factorization_setup_available = true;
}

PetscErrorCode destroy_candidate_operator_diagnostic_workspace(
    void **raw_workspace)
{
    if (raw_workspace == nullptr || *raw_workspace == nullptr) {
        return PETSC_SUCCESS;
    }
    auto *workspace =
        static_cast<FloquetCandidateOperatorDiagnosticWorkspace *>(*raw_workspace);
    if (workspace->cleanup_failed) {
        return workspace->cleanup_error != PETSC_SUCCESS
            ? workspace->cleanup_error
            : PETSC_ERR_LIB;
    }
    const auto fail_cleanup = [workspace](PetscErrorCode error) {
        workspace->cleanup_failed = true;
        workspace->cleanup_error = error != PETSC_SUCCESS ? error : PETSC_ERR_LIB;
        return workspace->cleanup_error;
    };
    if (workspace->isolated_context.p_ksp != nullptr) {
        KSP owned = workspace->isolated_context.p_ksp;
        const PetscErrorCode error = KSPDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        workspace->isolated_context.p_ksp = nullptr;
    }
    const auto destroy_vec = [&](Vec *slot) {
        if (slot == nullptr || *slot == nullptr) {
            return PETSC_SUCCESS;
        }
        Vec owned = *slot;
        const PetscErrorCode error = VecDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        *slot = nullptr;
        return PETSC_SUCCESS;
    };
    const auto destroy_mat = [&](Mat *slot) {
        if (slot == nullptr || *slot == nullptr) {
            return PETSC_SUCCESS;
        }
        Mat owned = *slot;
        const PetscErrorCode error = MatDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        *slot = nullptr;
        return PETSC_SUCCESS;
    };
    const auto destroy_ksp = [&](KSP *slot) {
        if (slot == nullptr || *slot == nullptr) {
            return PETSC_SUCCESS;
        }
        KSP owned = *slot;
        const PetscErrorCode error = KSPDestroy(&owned);
        if (error != PETSC_SUCCESS || owned != nullptr) {
            return fail_cleanup(error);
        }
        *slot = nullptr;
        return PETSC_SUCCESS;
    };
    PetscErrorCode error = destroy_candidate_live_pmat_copy_resources(workspace);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = destroy_ksp(&workspace->mat_shift_nonzero_ksp);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = destroy_ksp(&workspace->mat_shift_none_ksp);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    Vec *vectors[] = {
        &workspace->isolated_context.phi_rhs,
        &workspace->isolated_context.phi_solution,
        &workspace->isolated_context.feedback,
        &workspace->q_template_input,
        &workspace->q_template_output,
        &workspace->candidate_input,
        &workspace->secondary_input,
        &workspace->sum_input,
        &workspace->production_action,
        &workspace->isolated_action,
        &workspace->isolated_repeat_action,
        &workspace->isolated_secondary_action,
        &workspace->isolated_sum_action,
        &workspace->isolated_gyrotropic_action,
        &workspace->exact_matrix_action,
        &workspace->difference,
        &workspace->production_phi_rhs,
        &workspace->production_phi_solution,
        &workspace->production_poisson_residual,
        &workspace->shifted_lu_solution_template,
        &workspace->shifted_lu_rhs,
        &workspace->shifted_lu_nonzero_solution,
        &workspace->shifted_lu_nonzero_repeat_solution,
        &workspace->shifted_lu_none_solution,
        &workspace->shifted_lu_none_repeat_solution,
        &workspace->shifted_lu_operator_solution,
        &workspace->shifted_lu_operator_repeat_solution,
        &workspace->shifted_lu_preconditioner_action,
        &workspace->shifted_lu_operator_action,
        &workspace->shifted_lu_residual,
        &workspace->shifted_lu_difference,
        &workspace->live_pc_rhs,
        &workspace->live_pc_solution,
        &workspace->live_pc_repeat_solution,
        &workspace->live_pc_candidate_snapshot,
        &workspace->live_pc_pmat_action,
        &workspace->live_pc_expected_pmat_action,
        &workspace->live_pc_operator_solution,
        &workspace->live_pc_operator_action,
        &workspace->live_pc_residual};
    for (Vec *vector : vectors) {
        const PetscErrorCode error = destroy_vec(vector);
        if (error != PETSC_SUCCESS) {
            return error;
        }
    }
    error = destroy_mat(&workspace->mat_shift_nonzero_matrix);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = destroy_mat(&workspace->mat_shift_none_matrix);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = destroy_mat(&workspace->exact_shifted_matrix);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = destroy_mat(&workspace->isolated_context.p);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    delete workspace;
    *raw_workspace = nullptr;
    return PETSC_SUCCESS;
}

PetscErrorCode initialize_candidate_operator_diagnostic_workspace(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    const NativeFloquetMatShellContext *production_context,
    Mat exact_shifted_matrix,
    bool exact_shifted_matrix_available,
    Mat gyrotropic,
    PetscScalar shift,
    double operator_normalization_scale,
    double preconditioner_normalization_scale,
    double shifted_preconditioner_matrix_norm_inf,
    double factorization_shift_amount,
    PetscReal shifted_ksp_rtol,
    PetscReal shifted_ksp_atol)
{
    if (workspace == nullptr || production_context == nullptr ||
        production_context->a_qq == nullptr || production_context->a_qphi == nullptr ||
        production_context->a_phiq == nullptr || production_context->p == nullptr ||
        production_context->p_ksp == nullptr || gyrotropic == nullptr ||
        production_context->q_split_count <= 0 ||
        production_context->phi_split_count <= 0 ||
        production_context->q_split_count > 512 ||
        production_context->phi_split_count > 512 ||
        (exact_shifted_matrix_available && exact_shifted_matrix == nullptr) ||
        !std::isfinite(operator_normalization_scale) ||
        operator_normalization_scale <= 0.0 ||
        !std::isfinite(preconditioner_normalization_scale) ||
        preconditioner_normalization_scale <= 0.0 ||
        !std::isfinite(shifted_preconditioner_matrix_norm_inf) ||
        shifted_preconditioner_matrix_norm_inf <= 0.0 ||
        !std::isfinite(factorization_shift_amount) ||
        factorization_shift_amount <= 0.0 ||
        !std::isfinite(static_cast<double>(shifted_ksp_rtol)) ||
        shifted_ksp_rtol < 0.0 ||
        !std::isfinite(static_cast<double>(shifted_ksp_atol)) ||
        shifted_ksp_atol < 0.0) {
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    workspace->summary.requested = true;
    workspace->summary.status = "unavailable";
    workspace->summary.reason = "workspace_setup_incomplete";
    workspace->summary.preconditioner_normalization_scale =
        preconditioner_normalization_scale;
    auto &shifted_lu = workspace->summary.shifted_lu_policy_comparison;
    shifted_lu.requested = true;
    shifted_lu.exact_shifted_matrix_available = false;
    shifted_lu.status = "unavailable";
    shifted_lu.reason = exact_shifted_matrix_available
        ? "exact_shifted_matrix_copy_pending"
        : "exact_materialized_shifted_schur_matrix_unavailable";
    shifted_lu.target_shift_rad_s = static_cast<double>(PetscRealPart(shift));
    shifted_lu.operator_normalization_scale = operator_normalization_scale;
    shifted_lu.preconditioner_normalization_scale =
        preconditioner_normalization_scale;
    shifted_lu.shifted_preconditioner_matrix_infinity_norm_after_normalization =
        shifted_preconditioner_matrix_norm_inf;
    shifted_lu.requested_factorization_shift_amount =
        factorization_shift_amount;
    shifted_lu.shifted_ksp_rtol = static_cast<double>(shifted_ksp_rtol);
    shifted_lu.shifted_ksp_atol = static_cast<double>(shifted_ksp_atol);
    workspace->isolated_context = *production_context;
    workspace->production_context = production_context;
    workspace->expected_shifted_pmat = exact_shifted_matrix;
    workspace->isolated_context.p = nullptr;
    workspace->isolated_context.p_ksp = nullptr;
    workspace->isolated_context.phi_rhs = nullptr;
    workspace->isolated_context.phi_solution = nullptr;
    workspace->isolated_context.feedback = nullptr;
    workspace->isolated_context.q_physical_real = nullptr;
    workspace->isolated_context.q_physical_imag = nullptr;
    workspace->isolated_context.error_message[0] = '\0';
    workspace->gyrotropic = gyrotropic;
    workspace->shift = shift;

    PetscErrorCode error = MatDuplicate(
        production_context->p,
        MAT_COPY_VALUES,
        &workspace->isolated_context.p);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = KSPCreate(PETSC_COMM_SELF, &workspace->isolated_context.p_ksp);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = KSPSetOperators(
        workspace->isolated_context.p_ksp,
        workspace->isolated_context.p,
        workspace->isolated_context.p);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = KSPSetType(workspace->isolated_context.p_ksp, KSPPREONLY);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    PC poisson_pc = nullptr;
    error = KSPGetPC(workspace->isolated_context.p_ksp, &poisson_pc);
    if (error != PETSC_SUCCESS || poisson_pc == nullptr) {
        return error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_WRONGSTATE;
    }
    // Same exact P(k) LU realization as the production context.
    error = configure_modal_poisson_lu(poisson_pc, MAT_SHIFT_NONE);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    PetscReal rtol = 0.0;
    PetscReal atol = 0.0;
    PetscReal dtol = 0.0;
    PetscInt max_iterations = 0;
    error = KSPGetTolerances(
        production_context->p_ksp,
        &rtol,
        &atol,
        &dtol,
        &max_iterations);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = KSPSetTolerances(
        workspace->isolated_context.p_ksp,
        rtol,
        atol,
        dtol,
        max_iterations);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    // This changes only how an isolated measurement reports a failed linear
    // solve. Production keeps its ErrorIfNotConverged policy unchanged.
    error = KSPSetErrorIfNotConverged(
        workspace->isolated_context.p_ksp,
        PETSC_FALSE);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = KSPSetUp(workspace->isolated_context.p_ksp);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = MatCreateVecs(
        workspace->isolated_context.p,
        &workspace->isolated_context.phi_solution,
        &workspace->isolated_context.phi_rhs);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = MatCreateVecs(
        production_context->a_qq,
        &workspace->q_template_input,
        &workspace->q_template_output);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecDuplicate(
        workspace->q_template_output,
        &workspace->isolated_context.feedback);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    Vec *q_vectors[] = {
        &workspace->candidate_input,
        &workspace->secondary_input,
        &workspace->sum_input,
        &workspace->production_action,
        &workspace->isolated_action,
        &workspace->isolated_repeat_action,
        &workspace->isolated_secondary_action,
        &workspace->isolated_sum_action,
        &workspace->isolated_gyrotropic_action,
        &workspace->exact_matrix_action,
        &workspace->difference,
        &workspace->live_pc_rhs,
        &workspace->live_pc_solution,
        &workspace->live_pc_repeat_solution,
        &workspace->live_pc_candidate_snapshot,
        &workspace->live_pc_pmat_action,
        &workspace->live_pc_expected_pmat_action,
        &workspace->live_pc_operator_solution,
        &workspace->live_pc_operator_action,
        &workspace->live_pc_residual};
    for (Vec *vector : q_vectors) {
        error = VecDuplicate(workspace->q_template_output, vector);
        if (error != PETSC_SUCCESS) {
            return error;
        }
    }
    error = VecDuplicate(
        workspace->isolated_context.phi_rhs,
        &workspace->production_phi_rhs);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecDuplicate(
        workspace->isolated_context.phi_solution,
        &workspace->production_phi_solution);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecDuplicate(
        workspace->isolated_context.phi_rhs,
        &workspace->production_poisson_residual);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    if (exact_shifted_matrix_available) {
        error = MatDuplicate(
            exact_shifted_matrix,
            MAT_COPY_VALUES,
            &workspace->exact_shifted_matrix);
        if (error == PETSC_SUCCESS) {
            workspace->exact_shifted_matrix_available = true;
            shifted_lu.exact_shifted_matrix_available = true;
            shifted_lu.reason = "shifted_lu_factor_setups_pending";
        } else {
            // A failure in this optional comparison does not disable the
            // independent Poisson replay or change the production solve.
            record_candidate_diagnostic_error(workspace, error);
            shifted_lu.reason = "exact_shifted_matrix_copy_failed";
        }
    }
    if (workspace->exact_shifted_matrix_available) {
        initialize_candidate_shifted_lu_policy(
            workspace,
            &workspace->mat_shift_nonzero_matrix,
            &workspace->mat_shift_nonzero_ksp,
            &shifted_lu.mat_shift_nonzero,
            MAT_SHIFT_NONZERO,
            static_cast<PetscReal>(factorization_shift_amount));
        initialize_candidate_shifted_lu_policy(
            workspace,
            &workspace->mat_shift_none_matrix,
            &workspace->mat_shift_none_ksp,
            &shifted_lu.mat_shift_none,
            MAT_SHIFT_NONE,
            static_cast<PetscReal>(factorization_shift_amount));

        error = MatCreateVecs(
            workspace->exact_shifted_matrix,
            &workspace->shifted_lu_solution_template,
            &workspace->shifted_lu_rhs);
        if (error == PETSC_SUCCESS) {
            Vec *shifted_lu_vectors[] = {
                &workspace->shifted_lu_nonzero_solution,
                &workspace->shifted_lu_nonzero_repeat_solution,
                &workspace->shifted_lu_none_solution,
                &workspace->shifted_lu_none_repeat_solution,
                &workspace->shifted_lu_operator_solution,
                &workspace->shifted_lu_operator_repeat_solution,
                &workspace->shifted_lu_preconditioner_action,
                &workspace->shifted_lu_operator_action,
                &workspace->shifted_lu_residual,
                &workspace->shifted_lu_difference};
            for (Vec *vector : shifted_lu_vectors) {
                error = VecDuplicate(workspace->shifted_lu_solution_template, vector);
                if (error != PETSC_SUCCESS) {
                    break;
                }
            }
        }
        if (error == PETSC_SUCCESS) {
            workspace->shifted_lu_vectors_available = true;
        } else {
            shifted_lu.status = "partial";
            shifted_lu.reason = "shifted_lu_workspace_vectors_unavailable";
            record_candidate_diagnostic_error(workspace, error);
        }
    }
    error = VecSet(workspace->secondary_input, static_cast<PetscScalar>(0.0));
    if (error != PETSC_SUCCESS) {
        return error;
    }
    PetscInt secondary_size = 0;
    error = VecGetSize(workspace->secondary_input, &secondary_size);
    if (error != PETSC_SUCCESS || secondary_size <= 0) {
        return error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_SIZ;
    }
    PetscScalar *secondary_values = nullptr;
    error = VecGetArray(workspace->secondary_input, &secondary_values);
    if (error != PETSC_SUCCESS || secondary_values == nullptr) {
        return error != PETSC_SUCCESS ? error : PETSC_ERR_LIB;
    }
    for (PetscInt index = 0; index < secondary_size; ++index) {
        const int pattern = static_cast<int>(
            (static_cast<std::uint64_t>(index) * 19u + 7u) % 31u) - 15;
        secondary_values[index] = static_cast<PetscScalar>(pattern) / 15.0;
    }
    error = VecRestoreArray(workspace->secondary_input, &secondary_values);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    workspace->summary.workspace_available = true;
    workspace->summary.status = "ready";
    workspace->summary.reason = "awaiting_true_probe_candidate";
    if (workspace->exact_shifted_matrix_available) {
        const bool shifted_lu_workspace_ready =
            detail::floquet_candidate_shifted_lu_workspace_ready(
                workspace->exact_shifted_matrix_available,
                workspace->shifted_lu_vectors_available,
                shifted_lu.mat_shift_nonzero.factorization_setup_available,
                shifted_lu.mat_shift_none.factorization_setup_available);
        shifted_lu.status = shifted_lu_workspace_ready ? "ready" : "partial";
        shifted_lu.reason = shifted_lu_workspace_ready
            ? "awaiting_live_shifted_ksp_rhs"
            : !workspace->shifted_lu_vectors_available
                ? "shifted_lu_workspace_vectors_unavailable"
                : "one_or_more_lu_factor_setups_unavailable";
    }
    workspace->shifted_lu_setup_summary = shifted_lu;
    return PETSC_SUCCESS;
}

bool prepare_candidate_operator_diagnostic(
    const NativeFloquetMatShellContext *production_context,
    Mat exact_shifted_matrix,
    bool exact_shifted_matrix_available,
    Mat gyrotropic,
    PetscScalar shift,
    double operator_normalization_scale,
    double preconditioner_normalization_scale,
    double shifted_preconditioner_matrix_norm_inf,
    double factorization_shift_amount,
    detail::FloquetShiftedKspTrueConvergenceContext *callback_context,
    FloquetCandidateOperatorDiagnostic *out_summary,
    PetscErrorCode *out_fatal_error)
{
    if (out_summary == nullptr || out_fatal_error == nullptr) {
        return true;
    }
    *out_fatal_error = PETSC_SUCCESS;
    *out_summary = FloquetCandidateOperatorDiagnostic{};
    if (!floquet_candidate_operator_diagnostic_requested()) {
        return false;
    }
    out_summary->requested = true;
    out_summary->status = "unavailable";
    out_summary->reason = "candidate_diagnostic_not_started";
    out_summary->preconditioner_normalization_scale =
        preconditioner_normalization_scale;
    auto &shifted_lu = out_summary->shifted_lu_policy_comparison;
    shifted_lu.requested = true;
    shifted_lu.exact_shifted_matrix_available = exact_shifted_matrix_available;
    shifted_lu.status = "unavailable";
    shifted_lu.reason = exact_shifted_matrix_available
        ? "shifted_lu_workspace_setup_pending"
        : "exact_materialized_shifted_schur_matrix_unavailable";
    shifted_lu.target_shift_rad_s = static_cast<double>(PetscRealPart(shift));
    shifted_lu.operator_normalization_scale = operator_normalization_scale;
    shifted_lu.preconditioner_normalization_scale =
        preconditioner_normalization_scale;
    shifted_lu.shifted_preconditioner_matrix_infinity_norm_after_normalization =
        shifted_preconditioner_matrix_norm_inf;
    shifted_lu.requested_factorization_shift_amount = factorization_shift_amount;
    if (production_context == nullptr || callback_context == nullptr ||
        production_context->q_split_count <= 0 ||
        production_context->phi_split_count <= 0) {
        out_summary->reason = "invalid_candidate_diagnostic_context";
        out_summary->last_error_code = PETSC_ERR_ARG_WRONGSTATE;
        return false;
    }
    if (production_context->q_split_count > 512 ||
        production_context->phi_split_count > 512) {
        out_summary->reason = "real_split_dimension_exceeds_512";
        shifted_lu.reason = "real_split_dimension_exceeds_512";
        return false;
    }
    auto *workspace = new (std::nothrow)
        FloquetCandidateOperatorDiagnosticWorkspace{};
    if (workspace == nullptr) {
        out_summary->reason = "candidate_diagnostic_workspace_allocation_failed";
        out_summary->last_error_code = PETSC_ERR_MEM;
        return false;
    }
    workspace->summary.requested = true;
    workspace->summary.status = "unavailable";
    workspace->summary.reason = "workspace_setup_incomplete";
    workspace->summary.preconditioner_normalization_scale =
        preconditioner_normalization_scale;
    void *raw_workspace = workspace;
    PetscErrorCode setup_error = PETSC_SUCCESS;
    const auto transaction =
        detail::run_floquet_candidate_diagnostic_setup_transaction(
            [&]() {
                return PetscPushErrorHandler(PetscReturnErrorHandler, nullptr);
            },
            [&]() {
                setup_error = initialize_candidate_operator_diagnostic_workspace(
                    workspace,
                    production_context,
                    exact_shifted_matrix,
                    exact_shifted_matrix_available,
                    gyrotropic,
                    shift,
                    operator_normalization_scale,
                    preconditioner_normalization_scale,
                    shifted_preconditioner_matrix_norm_inf,
                    factorization_shift_amount,
                    callback_context->rtol,
                    callback_context->atol);
                return setup_error;
            },
            [&]() {
                workspace->summary.workspace_available = false;
                workspace->summary.status = "unavailable";
                workspace->summary.reason =
                    "candidate_diagnostic_workspace_setup_failed";
                workspace->summary.last_error_code =
                    static_cast<int>(setup_error);
                *out_summary = workspace->summary;
                return destroy_candidate_operator_diagnostic_workspace(
                    &raw_workspace);
            },
            [&]() { return PetscPopErrorHandler(); });

    if (transaction.push_error != PETSC_SUCCESS) {
        workspace->summary.reason = "petsc_return_error_handler_push_failed";
        workspace->summary.last_error_code =
            static_cast<int>(transaction.push_error);
        *out_summary = workspace->summary;
        delete workspace;
        *out_fatal_error = transaction.fatal_error;
        return true;
    }
    if (transaction.cleanup_error != PETSC_SUCCESS) {
        workspace->summary.reason =
            "candidate_diagnostic_workspace_cleanup_failed";
        workspace->summary.last_error_code =
            static_cast<int>(transaction.cleanup_error);
        *out_summary = workspace->summary;
        callback_context->candidate_operator_diagnostic_context = raw_workspace;
        callback_context->candidate_operator_diagnostic_destroy =
            destroy_candidate_operator_diagnostic_workspace;
        *out_fatal_error = transaction.fatal_error;
        return true;
    }
    if (transaction.pop_error != PETSC_SUCCESS) {
        out_summary->status = "unavailable";
        out_summary->reason = "petsc_return_error_handler_restore_failed";
        out_summary->last_error_code = static_cast<int>(transaction.pop_error);
        if (raw_workspace != nullptr) {
            // A failed handler restoration leaves the PETSc workspace unsafe
            // for the ordinary callback cleanup path to retry.
            workspace->cleanup_failed = true;
            workspace->cleanup_error = transaction.pop_error;
            workspace->summary.status = "unavailable";
            workspace->summary.reason =
                "petsc_return_error_handler_restore_failed";
            workspace->summary.last_error_code =
                static_cast<int>(transaction.pop_error);
            *out_summary = workspace->summary;
            callback_context->candidate_operator_diagnostic_context = raw_workspace;
            callback_context->candidate_operator_diagnostic_destroy =
                destroy_candidate_operator_diagnostic_workspace;
        }
        *out_fatal_error = transaction.fatal_error;
        return true;
    }
    if (transaction.setup_error != PETSC_SUCCESS) {
        return false;
    }
    callback_context->candidate_operator_diagnostic_context = workspace;
    callback_context->candidate_operator_diagnostic_begin =
        begin_candidate_operator_diagnostic_sample;
    callback_context->candidate_operator_diagnostic_capture =
        capture_candidate_operator_diagnostic_sample;
    callback_context->candidate_operator_diagnostic_destroy =
        destroy_candidate_operator_diagnostic_workspace;
    *out_summary = workspace->summary;
    return false;
}

PetscErrorCode floquet_candidate_relative_vector_defect(
    Vec lhs,
    Vec rhs,
    Vec difference,
    double *out)
{
    if (lhs == nullptr || rhs == nullptr || difference == nullptr || out == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    PetscErrorCode error = VecCopy(lhs, difference);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecAXPY(difference, static_cast<PetscScalar>(-1.0), rhs);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    PetscReal lhs_norm = 0.0;
    PetscReal rhs_norm = 0.0;
    PetscReal difference_norm = 0.0;
    error = VecNorm(lhs, NORM_2, &lhs_norm);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecNorm(rhs, NORM_2, &rhs_norm);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecNorm(difference, NORM_2, &difference_norm);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    const double denominator = std::max(
        {static_cast<double>(lhs_norm),
         static_cast<double>(rhs_norm),
         std::numeric_limits<double>::min()});
    *out = static_cast<double>(difference_norm) / denominator;
    return std::isfinite(*out) ? PETSC_SUCCESS : PETSC_ERR_FP;
}

PetscErrorCode apply_isolated_candidate_shifted_action(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    Vec input,
    Vec output)
{
    if (workspace == nullptr || input == nullptr || output == nullptr ||
        workspace->isolated_context.p_ksp == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    PetscInt size = 0;
    PetscErrorCode error = VecGetSize(input, &size);
    if (error != PETSC_SUCCESS || size != workspace->isolated_context.q_split_count) {
        return error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_SIZ;
    }
    error = VecGetSize(workspace->isolated_context.phi_rhs, &size);
    if (error != PETSC_SUCCESS || size != workspace->isolated_context.phi_split_count) {
        return error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_SIZ;
    }
    error = MatMult(
        workspace->isolated_context.a_phiq,
        input,
        workspace->isolated_context.phi_rhs);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecScale(
        workspace->isolated_context.phi_rhs,
        static_cast<PetscScalar>(-1.0));
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = KSPSolve(
        workspace->isolated_context.p_ksp,
        workspace->isolated_context.phi_rhs,
        workspace->isolated_context.phi_solution);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    KSPConvergedReason poisson_reason = KSP_CONVERGED_ITERATING;
    error = KSPGetConvergedReason(
        workspace->isolated_context.p_ksp,
        &poisson_reason);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    if (poisson_reason <= KSP_CONVERGED_ITERATING) {
        return PETSC_ERR_NOT_CONVERGED;
    }
    error = MatMult(
        workspace->isolated_context.a_qq,
        input,
        output);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = MatMult(
        workspace->isolated_context.a_qphi,
        workspace->isolated_context.phi_solution,
        workspace->isolated_context.feedback);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecAXPY(
        output,
        static_cast<PetscScalar>(1.0),
        workspace->isolated_context.feedback);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = rotate_native_floquet_vector_in_place(
        &workspace->isolated_context,
        output);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    if (PetscAbsScalar(workspace->shift) != 0.0) {
        error = MatMult(workspace->gyrotropic, input,
                        workspace->isolated_gyrotropic_action);
        if (error != PETSC_SUCCESS) {
            return error;
        }
        error = VecAXPY(
            output,
            -workspace->shift,
            workspace->isolated_gyrotropic_action);
        if (error != PETSC_SUCCESS) {
            return error;
        }
    }
    return PETSC_SUCCESS;
}

void capture_candidate_shifted_lu_policy_outcome(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    KSP ksp,
    Vec solution,
    Vec repeat_solution,
    FloquetCandidateOperatorDiagnostic::ShiftedLuPolicyOutcome *outcome,
    double rhs_norm,
    double true_residual_threshold)
{
    if (workspace == nullptr || outcome == nullptr ||
        !outcome->factorization_setup_available) {
        return;
    }
    if (ksp == nullptr || solution == nullptr || repeat_solution == nullptr) {
        outcome->solve_error_code = PETSC_ERR_ARG_WRONGSTATE;
        record_candidate_diagnostic_error(workspace, PETSC_ERR_ARG_WRONGSTATE);
        return;
    }
    const auto record_failure = [workspace, outcome](PetscErrorCode error) {
        const PetscErrorCode recorded_error = error != PETSC_SUCCESS
            ? error
            : PETSC_ERR_LIB;
        if (outcome->solve_error_code == 0) {
            outcome->solve_error_code = static_cast<int>(recorded_error);
        }
        record_candidate_diagnostic_error(workspace, recorded_error);
    };
    PetscErrorCode error = VecSet(solution, static_cast<PetscScalar>(0.0));
    if (error == PETSC_SUCCESS) {
        error = KSPSolve(ksp, workspace->shifted_lu_rhs, solution);
    }
    KSPConvergedReason solve_reason = KSP_CONVERGED_ITERATING;
    if (error == PETSC_SUCCESS) {
        error = KSPGetConvergedReason(ksp, &solve_reason);
    }
    outcome->solve_reason_available = error == PETSC_SUCCESS;
    outcome->solve_reason = static_cast<int>(solve_reason);
    if (error == PETSC_SUCCESS && solve_reason <= KSP_CONVERGED_ITERATING) {
        error = PETSC_ERR_NOT_CONVERGED;
    }
    if (error != PETSC_SUCCESS) {
        record_failure(error);
        return;
    }

    PetscReal solution_norm = 0.0;
    error = VecNorm(solution, NORM_2, &solution_norm);
    if (error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(solution_norm)) && solution_norm >= 0.0) {
        outcome->preconditioner_solution_l2_norm_available = true;
        outcome->preconditioner_solution_l2_norm = static_cast<double>(solution_norm);
    } else {
        record_failure(error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
    }

    error = MatMult(
        workspace->exact_shifted_matrix,
        solution,
        workspace->shifted_lu_preconditioner_action);
    if (error == PETSC_SUCCESS) {
        error = VecAXPY(
            workspace->shifted_lu_preconditioner_action,
            static_cast<PetscScalar>(-1.0),
            workspace->shifted_lu_rhs);
    }
    PetscReal preconditioner_residual_norm = 0.0;
    if (error == PETSC_SUCCESS) {
        error = VecNorm(
            workspace->shifted_lu_preconditioner_action,
            NORM_2,
            &preconditioner_residual_norm);
    }
    if (error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(preconditioner_residual_norm)) &&
        preconditioner_residual_norm >= 0.0) {
        outcome->preconditioner_residual_l2_norm_available = true;
        outcome->preconditioner_residual_l2_norm =
            static_cast<double>(preconditioner_residual_norm);
        PetscReal relative_residual =
            std::numeric_limits<PetscReal>::quiet_NaN();
        const PetscErrorCode relative_error = detail::calculate_floquet_relative_residual(
            preconditioner_residual_norm,
            static_cast<PetscReal>(rhs_norm),
            &relative_residual);
        outcome->preconditioner_relative_residual_available =
            relative_error == PETSC_SUCCESS;
        if (outcome->preconditioner_relative_residual_available) {
            outcome->preconditioner_relative_residual =
                static_cast<double>(relative_residual);
        } else {
            record_failure(relative_error);
        }
    } else {
        record_failure(error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
    }

    error = VecCopy(solution, workspace->shifted_lu_operator_solution);
    if (error == PETSC_SUCCESS) {
        error = VecScale(
            workspace->shifted_lu_operator_solution,
            static_cast<PetscScalar>(
                workspace->summary.shifted_lu_policy_comparison
                    .preconditioner_normalization_scale));
    }
    PetscReal operator_solution_norm = 0.0;
    if (error == PETSC_SUCCESS) {
        error = VecNorm(
            workspace->shifted_lu_operator_solution,
            NORM_2,
            &operator_solution_norm);
    }
    if (error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(operator_solution_norm)) &&
        operator_solution_norm >= 0.0) {
        outcome->operator_solution_l2_norm_available = true;
        outcome->operator_solution_l2_norm =
            static_cast<double>(operator_solution_norm);
    } else {
        error = error != PETSC_SUCCESS ? error : PETSC_ERR_FP;
        record_failure(error);
    }

    error = outcome->operator_solution_l2_norm_available
        ? apply_isolated_candidate_shifted_action(
              workspace,
              workspace->shifted_lu_operator_solution,
              workspace->shifted_lu_operator_action)
        : PETSC_ERR_ARG_WRONGSTATE;
    if (error == PETSC_SUCCESS) {
        error = VecAXPY(
            workspace->shifted_lu_operator_action,
            static_cast<PetscScalar>(-1.0),
            workspace->shifted_lu_rhs);
    }
    PetscReal operator_residual_norm = 0.0;
    if (error == PETSC_SUCCESS) {
        error = VecNorm(
            workspace->shifted_lu_operator_action,
            NORM_2,
            &operator_residual_norm);
    }
    if (error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(operator_residual_norm)) &&
        operator_residual_norm >= 0.0) {
        outcome->operator_residual_l2_norm_available = true;
        outcome->operator_residual_l2_norm =
            static_cast<double>(operator_residual_norm);
        PetscReal relative_residual =
            std::numeric_limits<PetscReal>::quiet_NaN();
        const PetscErrorCode relative_error = detail::calculate_floquet_relative_residual(
            operator_residual_norm,
            static_cast<PetscReal>(rhs_norm),
            &relative_residual);
        outcome->operator_relative_residual_available =
            relative_error == PETSC_SUCCESS;
        if (outcome->operator_relative_residual_available) {
            outcome->operator_relative_residual =
                static_cast<double>(relative_residual);
        } else {
            record_failure(relative_error);
        }
        if (std::isfinite(true_residual_threshold) && true_residual_threshold > 0.0) {
            const double ratio = static_cast<double>(operator_residual_norm) /
                true_residual_threshold;
            if (std::isfinite(ratio) && ratio >= 0.0) {
                outcome->operator_tolerance_ratio_available = true;
                outcome->operator_tolerance_ratio = ratio;
            } else {
                record_failure(PETSC_ERR_FP);
            }
        }
    } else {
        record_failure(error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
    }

    error = VecSet(repeat_solution, static_cast<PetscScalar>(0.0));
    if (error == PETSC_SUCCESS) {
        error = KSPSolve(ksp, workspace->shifted_lu_rhs, repeat_solution);
    }
    KSPConvergedReason repeat_reason = KSP_CONVERGED_ITERATING;
    if (error == PETSC_SUCCESS) {
        error = KSPGetConvergedReason(ksp, &repeat_reason);
    }
    outcome->repeat_solve_reason_available = error == PETSC_SUCCESS;
    outcome->repeat_solve_reason = static_cast<int>(repeat_reason);
    if (error == PETSC_SUCCESS && repeat_reason <= KSP_CONVERGED_ITERATING) {
        error = PETSC_ERR_NOT_CONVERGED;
    }
    if (error != PETSC_SUCCESS) {
        record_failure(error);
        return;
    }
    outcome->solve_available = true;

    error = VecCopy(repeat_solution, workspace->shifted_lu_operator_repeat_solution);
    if (error == PETSC_SUCCESS) {
        error = VecScale(
            workspace->shifted_lu_operator_repeat_solution,
            static_cast<PetscScalar>(
                workspace->summary.shifted_lu_policy_comparison
                    .preconditioner_normalization_scale));
    }
    PetscReal repeat_operator_solution_norm = 0.0;
    if (error == PETSC_SUCCESS) {
        error = VecNorm(
            workspace->shifted_lu_operator_repeat_solution,
            NORM_2,
            &repeat_operator_solution_norm);
    }
    if (error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(repeat_operator_solution_norm)) &&
        repeat_operator_solution_norm >= 0.0) {
        outcome->repeat_operator_solution_l2_norm_available = true;
        outcome->repeat_operator_solution_l2_norm =
            static_cast<double>(repeat_operator_solution_norm);
    } else {
        record_failure(error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
    }

    if (outcome->operator_solution_l2_norm_available &&
        outcome->repeat_operator_solution_l2_norm_available) {
        error = VecCopy(
            workspace->shifted_lu_operator_solution,
            workspace->shifted_lu_difference);
        if (error == PETSC_SUCCESS) {
            error = VecAXPY(
                workspace->shifted_lu_difference,
                static_cast<PetscScalar>(-1.0),
                workspace->shifted_lu_operator_repeat_solution);
        }
        PetscReal repeatability_norm = 0.0;
        if (error == PETSC_SUCCESS) {
            error = VecNorm(
                workspace->shifted_lu_difference,
                NORM_2,
                &repeatability_norm);
        }
        if (error == PETSC_SUCCESS &&
            std::isfinite(static_cast<double>(repeatability_norm)) &&
            repeatability_norm >= 0.0) {
            const double denominator = std::max(
                {outcome->operator_solution_l2_norm,
                 outcome->repeat_operator_solution_l2_norm,
                 std::numeric_limits<double>::min()});
            const double defect = static_cast<double>(repeatability_norm) / denominator;
            if (std::isfinite(defect) && defect >= 0.0) {
                outcome->repeatability_relative_defect_available = true;
                outcome->repeatability_relative_defect = defect;
            } else {
                record_failure(PETSC_ERR_FP);
            }
        } else {
            record_failure(error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
        }
    } else {
        record_failure(PETSC_ERR_ARG_WRONGSTATE);
    }
}

PetscErrorCode capture_candidate_shifted_lu_comparison(
    FloquetCandidateOperatorDiagnosticWorkspace *workspace,
    Mat shifted_operator,
    Vec shifted_rhs) noexcept
{
    if (workspace == nullptr) {
        return PETSC_SUCCESS;
    }
    auto &comparison = workspace->summary.shifted_lu_policy_comparison;
    if (!comparison.requested || !workspace->exact_shifted_matrix_available) {
        return PETSC_SUCCESS;
    }
    if (!workspace->shifted_lu_vectors_available) {
        comparison.available = false;
        comparison.status = "partial";
        comparison.reason = "shifted_lu_workspace_vectors_unavailable";
        return PETSC_SUCCESS;
    }
    if (shifted_operator == nullptr || shifted_rhs == nullptr ||
        workspace->shifted_lu_rhs == nullptr) {
        comparison.available = false;
        comparison.status = "unavailable";
        comparison.reason = "live_shifted_operator_or_rhs_missing";
        record_candidate_diagnostic_error(workspace, PETSC_ERR_ARG_WRONGSTATE);
        return PETSC_SUCCESS;
    }

    const auto transaction =
        detail::run_floquet_candidate_diagnostic_capture_transaction(
            []() {
                return PetscPushErrorHandler(PetscReturnErrorHandler, nullptr);
            },
            [&]() {
                PetscErrorCode error = PETSC_SUCCESS;
                PetscInt operator_rows = 0;
                PetscInt operator_columns = 0;
                PetscInt rhs_size = 0;
                error = MatGetSize(shifted_operator, &operator_rows, &operator_columns);
                if (error == PETSC_SUCCESS) {
                    error = VecGetSize(shifted_rhs, &rhs_size);
                }
                if (error == PETSC_SUCCESS &&
                    (operator_rows <= 0 || operator_rows != operator_columns ||
                     operator_rows != rhs_size ||
                     rhs_size != workspace->production_context->q_split_count)) {
                    error = PETSC_ERR_ARG_SIZ;
                }
                if (error == PETSC_SUCCESS) {
                    error = VecCopy(shifted_rhs, workspace->shifted_lu_rhs);
                }
                PetscReal rhs_norm = 0.0;
                if (error == PETSC_SUCCESS) {
                    error = VecNorm(workspace->shifted_lu_rhs, NORM_2, &rhs_norm);
                }
                if (error == PETSC_SUCCESS &&
                    (!std::isfinite(static_cast<double>(rhs_norm)) || rhs_norm < 0.0)) {
                    error = PETSC_ERR_FP;
                }
                if (error == PETSC_SUCCESS) {
                    comparison.rhs_available = true;
                    comparison.rhs_l2_norm_available = true;
                    comparison.rhs_l2_norm = static_cast<double>(rhs_norm);
                    const double threshold = std::max(
                        comparison.shifted_ksp_atol,
                        comparison.shifted_ksp_rtol * comparison.rhs_l2_norm);
                    if (std::isfinite(threshold) && threshold >= 0.0) {
                        comparison.true_residual_threshold_available = true;
                        comparison.true_residual_threshold_l2_norm = threshold;
                    } else {
                        error = PETSC_ERR_FP;
                    }
                }
                if (error == PETSC_SUCCESS) {
                    capture_candidate_shifted_lu_policy_outcome(
                        workspace,
                        workspace->mat_shift_nonzero_ksp,
                        workspace->shifted_lu_nonzero_solution,
                        workspace->shifted_lu_nonzero_repeat_solution,
                        &comparison.mat_shift_nonzero,
                        comparison.rhs_l2_norm,
                        comparison.true_residual_threshold_l2_norm);
                    capture_candidate_shifted_lu_policy_outcome(
                        workspace,
                        workspace->mat_shift_none_ksp,
                        workspace->shifted_lu_none_solution,
                        workspace->shifted_lu_none_repeat_solution,
                        &comparison.mat_shift_none,
                        comparison.rhs_l2_norm,
                        comparison.true_residual_threshold_l2_norm);
                    comparison.available =
                        detail::floquet_candidate_shifted_lu_comparison_complete(
                            comparison,
                            workspace->shifted_lu_vectors_available);
                    comparison.status = comparison.available ? "measured" : "partial";
                    comparison.reason = comparison.available
                        ? "exact_shifted_lu_policy_comparison"
                        : "one_or_more_lu_policy_measurements_unavailable";
                } else {
                    comparison.available = false;
                    comparison.status = "partial";
                    comparison.reason = "live_rhs_or_matrix_measurement_failed";
                    record_candidate_diagnostic_error(workspace, error);
                }
                return error;
            },
            []() { return PetscPopErrorHandler(); });

    if (transaction.push_error != PETSC_SUCCESS) {
        comparison.available = false;
        comparison.status = "unavailable";
        comparison.reason = "petsc_return_error_handler_push_failed";
        record_candidate_diagnostic_error(workspace, transaction.push_error);
        return transaction.fatal_error;
    }
    if (transaction.pop_error != PETSC_SUCCESS) {
        workspace->cleanup_failed = true;
        workspace->cleanup_error = transaction.pop_error;
        comparison.available = false;
        comparison.status = "unavailable";
        comparison.reason = "petsc_return_error_handler_restore_failed";
        record_candidate_diagnostic_error(workspace, transaction.pop_error);
        return transaction.fatal_error;
    }
    if (transaction.capture_error != PETSC_SUCCESS) {
        // The capture body already recorded this optional measurement as partial.
        return PETSC_SUCCESS;
    }
    return transaction.fatal_error;
}

void begin_candidate_operator_diagnostic_sample(
    void *raw_workspace,
    PetscInt iteration,
    std::uint64_t callback_ordinal) noexcept
{
    auto *workspace =
        static_cast<FloquetCandidateOperatorDiagnosticWorkspace *>(raw_workspace);
    if (workspace == nullptr) {
        return;
    }
    const double preconditioner_scale =
        workspace->summary.preconditioner_normalization_scale;
    const std::uint64_t setup_failure_count =
        workspace->summary.measurement_failure_count;
    const int setup_error_code = workspace->summary.last_error_code;
    const auto shifted_lu_setup_summary = workspace->shifted_lu_setup_summary;
    workspace->summary = FloquetCandidateOperatorDiagnostic{};
    workspace->summary.requested = true;
    workspace->summary.workspace_available = true;
    workspace->summary.measurement_failure_count = setup_failure_count;
    workspace->summary.last_error_code = setup_error_code;
    workspace->summary.status = "unavailable";
    workspace->summary.reason = "candidate_action_not_observed";
    workspace->summary.live_pc_observation.requested = true;
    workspace->summary.live_pc_observation.status = "unavailable";
    workspace->summary.live_pc_observation.reason = "awaiting_live_ksp_capture";
    workspace->summary.callback_ordinal = callback_ordinal;
    workspace->summary.iteration = static_cast<std::int64_t>(iteration);
    workspace->summary.preconditioner_normalization_scale = preconditioner_scale;
    workspace->summary.shifted_lu_policy_comparison = shifted_lu_setup_summary;
}

PetscErrorCode capture_candidate_operator_diagnostic_sample(
    void *raw_workspace,
    PetscInt iteration,
    std::uint64_t callback_ordinal,
    KSP live_ksp,
    Mat shifted_operator,
    Vec shifted_rhs,
    Vec candidate_solution,
    Vec shifted_operator_action) noexcept
{
    auto *workspace =
        static_cast<FloquetCandidateOperatorDiagnosticWorkspace *>(raw_workspace);
    if (workspace == nullptr || !workspace->summary.workspace_available) {
        return PETSC_SUCCESS;
    }
    workspace->summary.callback_ordinal = callback_ordinal;
    workspace->summary.iteration = static_cast<std::int64_t>(iteration);
    workspace->summary.sample_available = false;
    workspace->summary.status = "unavailable";
    workspace->summary.reason = "production_candidate_capture_failed";

    // Preserve the production MatShell scratch and candidate action before
    // any independent observation runs. The observer uses owned vectors and
    // the isolated production-Schur MatShell context.
    PetscErrorCode error = VecCopy(
        workspace->production_context->phi_rhs,
        workspace->production_phi_rhs);
    if (error != PETSC_SUCCESS) {
        record_candidate_diagnostic_error(workspace, error);
        return PETSC_SUCCESS;
    }
    error = VecCopy(
        workspace->production_context->phi_solution,
        workspace->production_phi_solution);
    if (error != PETSC_SUCCESS) {
        record_candidate_diagnostic_error(workspace, error);
        return PETSC_SUCCESS;
    }
    error = VecCopy(shifted_operator_action, workspace->production_action);
    if (error != PETSC_SUCCESS) {
        record_candidate_diagnostic_error(workspace, error);
        return PETSC_SUCCESS;
    }

    const PetscErrorCode live_pc_error = capture_candidate_live_pc_observation(
        workspace,
        live_ksp,
        shifted_operator,
        shifted_rhs,
        candidate_solution);
    if (live_pc_error != PETSC_SUCCESS) {
        return live_pc_error;
    }
    (void)emit_floquet_factor_action_probe_marker(workspace);

    workspace->summary.sample_available = true;
    workspace->summary.status = "partial";
    workspace->summary.reason = "measurements_pending";

    PetscReal phi_rhs_norm = 0.0;
    error = VecNorm(workspace->production_phi_rhs, NORM_2, &phi_rhs_norm);
    if (error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(phi_rhs_norm)) && phi_rhs_norm >= 0.0) {
        workspace->summary.production_phi_rhs_norm_available = true;
        workspace->summary.production_phi_rhs_norm = static_cast<double>(phi_rhs_norm);
    } else {
        record_candidate_diagnostic_error(workspace,
            error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
    }
    PetscReal phi_norm = 0.0;
    error = VecNorm(workspace->production_phi_solution, NORM_2, &phi_norm);
    if (error == PETSC_SUCCESS &&
        std::isfinite(static_cast<double>(phi_norm)) && phi_norm >= 0.0) {
        workspace->summary.production_phi_norm_available = true;
        workspace->summary.production_phi_norm = static_cast<double>(phi_norm);
    } else {
        record_candidate_diagnostic_error(workspace,
            error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
    }
    error = MatMult(
        workspace->production_context->p,
        workspace->production_phi_solution,
        workspace->production_poisson_residual);
    if (error == PETSC_SUCCESS) {
        error = VecAXPY(
            workspace->production_poisson_residual,
            static_cast<PetscScalar>(-1.0),
            workspace->production_phi_rhs);
    }
    if (error == PETSC_SUCCESS) {
        PetscReal residual_norm = 0.0;
        error = VecNorm(
            workspace->production_poisson_residual,
            NORM_2,
            &residual_norm);
        if (error == PETSC_SUCCESS &&
            std::isfinite(static_cast<double>(residual_norm)) &&
            residual_norm >= 0.0) {
            workspace->summary.production_poisson_residual_available = true;
            workspace->summary.production_poisson_residual_norm =
                static_cast<double>(residual_norm);
            if (workspace->summary.production_phi_rhs_norm_available) {
                PetscReal relative_residual =
                    std::numeric_limits<PetscReal>::quiet_NaN();
                const PetscErrorCode relative_error =
                    detail::calculate_floquet_relative_residual(
                        residual_norm,
                        static_cast<PetscReal>(
                            workspace->summary.production_phi_rhs_norm),
                        &relative_residual);
                workspace->summary.production_poisson_relative_residual_available =
                    relative_error == PETSC_SUCCESS;
                if (workspace->summary.production_poisson_relative_residual_available) {
                    workspace->summary.production_poisson_relative_residual =
                        static_cast<double>(relative_residual);
                } else {
                    record_candidate_diagnostic_error(workspace, relative_error);
                }
            }
        } else if (error == PETSC_SUCCESS) {
            error = PETSC_ERR_FP;
        }
    }
    if (error != PETSC_SUCCESS) {
        record_candidate_diagnostic_error(workspace,
            error != PETSC_SUCCESS ? error : PETSC_ERR_FP);
    }

    const PetscErrorCode candidate_copy_error = VecCopy(
        candidate_solution,
        workspace->candidate_input);
    const bool candidate_copy_available =
        candidate_copy_error == PETSC_SUCCESS;
    if (!candidate_copy_available) {
        record_candidate_diagnostic_error(workspace, candidate_copy_error);
    } else {
        PetscErrorCode replay_error = apply_isolated_candidate_shifted_action(
            workspace,
            workspace->candidate_input,
            workspace->isolated_action);
        if (replay_error == PETSC_SUCCESS) {
            replay_error = floquet_candidate_relative_vector_defect(
                workspace->production_action,
                workspace->isolated_action,
                workspace->difference,
                &workspace->summary.production_vs_isolated_replay_relative_defect);
            workspace->summary.production_vs_isolated_replay_available =
                replay_error == PETSC_SUCCESS;
        }
        if (replay_error != PETSC_SUCCESS) {
            record_candidate_diagnostic_error(workspace, replay_error);
        } else {
            replay_error = apply_isolated_candidate_shifted_action(
                workspace,
                workspace->candidate_input,
                workspace->isolated_repeat_action);
            if (replay_error == PETSC_SUCCESS) {
                replay_error = floquet_candidate_relative_vector_defect(
                    workspace->isolated_action,
                    workspace->isolated_repeat_action,
                    workspace->difference,
                    &workspace->summary.isolated_repeatability_relative_defect);
                workspace->summary.isolated_repeatability_available =
                    replay_error == PETSC_SUCCESS;
            }
            if (replay_error != PETSC_SUCCESS) {
                record_candidate_diagnostic_error(workspace, replay_error);
            }
        }
        if (replay_error == PETSC_SUCCESS) {
            replay_error = VecCopy(workspace->candidate_input, workspace->sum_input);
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecAXPY(
                    workspace->sum_input,
                    static_cast<PetscScalar>(1.0),
                    workspace->secondary_input);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = apply_isolated_candidate_shifted_action(
                    workspace,
                    workspace->secondary_input,
                    workspace->isolated_secondary_action);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = apply_isolated_candidate_shifted_action(
                    workspace,
                    workspace->sum_input,
                    workspace->isolated_sum_action);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecCopy(
                    workspace->isolated_sum_action,
                    workspace->difference);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecAXPY(
                    workspace->difference,
                    static_cast<PetscScalar>(-1.0),
                    workspace->isolated_action);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecAXPY(
                    workspace->difference,
                    static_cast<PetscScalar>(-1.0),
                    workspace->isolated_secondary_action);
            }
            PetscReal additivity_error = 0.0;
            PetscReal sum_norm = 0.0;
            PetscReal first_norm = 0.0;
            PetscReal second_norm = 0.0;
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecNorm(workspace->difference, NORM_2,
                                       &additivity_error);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecNorm(workspace->isolated_sum_action, NORM_2,
                                       &sum_norm);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecNorm(workspace->isolated_action, NORM_2,
                                       &first_norm);
            }
            if (replay_error == PETSC_SUCCESS) {
                replay_error = VecNorm(workspace->isolated_secondary_action,
                                       NORM_2, &second_norm);
            }
            if (replay_error == PETSC_SUCCESS) {
                const double denominator = std::max(
                    {static_cast<double>(sum_norm),
                     static_cast<double>(first_norm) +
                         static_cast<double>(second_norm),
                     std::numeric_limits<double>::min()});
                workspace->summary.isolated_additivity_relative_defect =
                    static_cast<double>(additivity_error) / denominator;
                workspace->summary.isolated_additivity_available =
                    std::isfinite(
                        workspace->summary.isolated_additivity_relative_defect);
                if (!workspace->summary.isolated_additivity_available) {
                    replay_error = PETSC_ERR_FP;
                }
            }
            if (replay_error != PETSC_SUCCESS) {
                record_candidate_diagnostic_error(workspace, replay_error);
            }
        }
    }

    if (workspace->exact_shifted_matrix_available && candidate_copy_available) {
        error = MatMult(
            workspace->exact_shifted_matrix,
            workspace->candidate_input,
            workspace->exact_matrix_action);
        if (error == PETSC_SUCCESS) {
            error = VecScale(
                workspace->exact_matrix_action,
                static_cast<PetscScalar>(
                    1.0 / workspace->summary.preconditioner_normalization_scale));
        }
        if (error == PETSC_SUCCESS) {
            error = floquet_candidate_relative_vector_defect(
                workspace->production_action,
                workspace->exact_matrix_action,
                workspace->difference,
                &workspace->summary.exact_shifted_matrix_relative_defect);
        }
        workspace->summary.exact_shifted_matrix_comparison_available =
            error == PETSC_SUCCESS;
        if (error != PETSC_SUCCESS) {
            record_candidate_diagnostic_error(workspace, error);
        }
    }
    error = capture_candidate_shifted_lu_comparison(
        workspace,
        shifted_operator,
        shifted_rhs);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    auto &live_pc = workspace->summary.live_pc_observation;
    const auto &shifted_lu =
        workspace->summary.shifted_lu_policy_comparison;
    if (live_pc.pc_apply_success_count == 1u &&
        shifted_lu.mat_shift_nonzero.solve_available &&
        workspace->shifted_lu_nonzero_solution != nullptr) {
        error = floquet_candidate_relative_vector_defect(
            workspace->live_pc_solution,
            workspace->shifted_lu_nonzero_solution,
            workspace->difference,
            &live_pc.mat_shift_nonzero_solution_relative_defect);
        if (error == PETSC_SUCCESS) {
            live_pc.mat_shift_nonzero_solution_defect_available = true;
        } else {
            record_candidate_diagnostic_error(workspace, error);
        }
    }
    if (live_pc.pc_apply_success_count == 1u &&
        shifted_lu.mat_shift_none.solve_available &&
        workspace->shifted_lu_none_solution != nullptr) {
        error = floquet_candidate_relative_vector_defect(
            workspace->live_pc_solution,
            workspace->shifted_lu_none_solution,
            workspace->difference,
            &live_pc.mat_shift_none_solution_relative_defect);
        if (error == PETSC_SUCCESS) {
            live_pc.mat_shift_none_solution_defect_available = true;
        } else {
            record_candidate_diagnostic_error(workspace, error);
        }
    }
    if (workspace->summary.measurement_failure_count == 0u) {
        workspace->summary.status = "measured";
        workspace->summary.reason = "bounded_candidate_operator_observation";
    } else {
        workspace->summary.status = "partial";
        workspace->summary.reason = "one_or_more_measurements_unavailable";
    }
    return PETSC_SUCCESS;
}

bool run_floquet_schur_action_diagnostic(
    NativeFloquetMatShellContext *context,
    double operator_normalization_scale,
    double preconditioner_normalization_scale,
    FloquetSchurActionDiagnostic *out)
{
    if (out == nullptr) {
        return false;
    }
    *out = FloquetSchurActionDiagnostic{};
    out->requested = floquet_schur_action_diagnostic_requested();
    if (!out->requested) {
        return true;
    }
    out->status = "unavailable";
    out->reason = "diagnostic_not_started";
    out->operator_normalization_scale = operator_normalization_scale;
    out->preconditioner_normalization_scale = preconditioner_normalization_scale;
    if (context == nullptr || context->q_complex_count <= 0 ||
        context->q_split_count <= 0 || context->phi_split_count <= 0 ||
        context->q_complex_count > std::numeric_limits<PetscInt>::max() / 2 ||
        context->q_split_count != 2 * context->q_complex_count ||
        (context->phase_sign != -1 && context->phase_sign != 1) ||
        context->q_complex_count > static_cast<PetscInt>(std::numeric_limits<int>::max()) ||
        context->q_split_count > static_cast<PetscInt>(std::numeric_limits<int>::max()) ||
        !std::isfinite(operator_normalization_scale) ||
        !std::isfinite(preconditioner_normalization_scale)) {
        out->reason = "invalid_action_context";
        return false;
    }
    out->q_complex_dof_count = static_cast<int>(context->q_complex_count);
    out->real_split_dimension = static_cast<int>(context->q_split_count);
    out->context_phase_sign = context->phase_sign;

    Vec x0 = nullptr;
    Vec x1 = nullptr;
    Vec xsum = nullptr;
    Vec xhalf = nullptr;
    Vec xdouble = nullptr;
    Vec xtiny = nullptr;
    Vec output0 = nullptr;
    Vec output_repeat = nullptr;
    Vec output_third = nullptr;
    Vec output_half = nullptr;
    Vec output_double = nullptr;
    Vec output_tiny = nullptr;
    Vec output1 = nullptr;
    Vec output_sum = nullptr;
    Vec magnetic = nullptr;
    Vec feedback = nullptr;
    Vec combined = nullptr;
    Vec rotated_magnetic = nullptr;
    Vec rotated_feedback = nullptr;
    Vec rotated_combined = nullptr;
    Vec phi_rhs = nullptr;
    Vec phi_solution = nullptr;
    Vec potential_rhs = nullptr;
    Vec potential_residual = nullptr;
    Vec defect = nullptr;
    const PetscInt q_size = context->q_split_count;
    const PetscInt phi_size = context->phi_split_count;
    auto destroy_vectors = [&]() noexcept {
        VecDestroy(&defect);
        VecDestroy(&potential_residual);
        VecDestroy(&potential_rhs);
        VecDestroy(&phi_solution);
        VecDestroy(&phi_rhs);
        VecDestroy(&rotated_combined);
        VecDestroy(&rotated_feedback);
        VecDestroy(&rotated_magnetic);
        VecDestroy(&combined);
        VecDestroy(&feedback);
        VecDestroy(&magnetic);
        VecDestroy(&output_sum);
        VecDestroy(&output1);
        VecDestroy(&output_tiny);
        VecDestroy(&output_double);
        VecDestroy(&output_half);
        VecDestroy(&output_third);
        VecDestroy(&output_repeat);
        VecDestroy(&output0);
        VecDestroy(&xtiny);
        VecDestroy(&xdouble);
        VecDestroy(&xhalf);
        VecDestroy(&xsum);
        VecDestroy(&x1);
        VecDestroy(&x0);
    };
    auto fail = [&](const char *reason) {
        out->status = "failed";
        out->reason = reason;
        destroy_vectors();
        return false;
    };
    auto create_vector = [](PetscInt size, Vec *vector) {
        return vector != nullptr && VecCreateSeq(PETSC_COMM_SELF, size, vector) == 0;
    };
    if (!create_vector(q_size, &x0) || !create_vector(q_size, &x1) ||
        !create_vector(q_size, &xsum) || !create_vector(q_size, &xhalf) ||
        !create_vector(q_size, &xdouble) || !create_vector(q_size, &xtiny) ||
        !create_vector(q_size, &output0) || !create_vector(q_size, &output_repeat) ||
        !create_vector(q_size, &output_third) || !create_vector(q_size, &output_half) ||
        !create_vector(q_size, &output_double) || !create_vector(q_size, &output_tiny) ||
        !create_vector(q_size, &output1) || !create_vector(q_size, &output_sum) ||
        !create_vector(q_size, &magnetic) || !create_vector(q_size, &feedback) ||
        !create_vector(q_size, &combined) || !create_vector(q_size, &rotated_magnetic) ||
        !create_vector(q_size, &rotated_feedback) || !create_vector(q_size, &rotated_combined) ||
        !create_vector(phi_size, &phi_rhs) || !create_vector(phi_size, &phi_solution) ||
        !create_vector(phi_size, &potential_rhs) ||
        !create_vector(phi_size, &potential_residual) || !create_vector(q_size, &defect)) {
        return fail("workspace_allocation_failed");
    }
    PetscScalar *x0_values = nullptr;
    PetscScalar *x1_values = nullptr;
    if (VecGetArray(x0, &x0_values) != 0 || VecGetArray(x1, &x1_values) != 0 ||
        x0_values == nullptr || x1_values == nullptr) {
        if (x0_values != nullptr) {
            VecRestoreArray(x0, &x0_values);
        }
        if (x1_values != nullptr) {
            VecRestoreArray(x1, &x1_values);
        }
        return fail("input_workspace_access_failed");
    }
    for (PetscInt index = 0; index < q_size; ++index) {
        const std::uint64_t stable_index = static_cast<std::uint64_t>(index);
        const int first = static_cast<int>((stable_index * 17u + 3u) % 31u) - 15;
        const int second = static_cast<int>((stable_index * 29u + 11u) % 37u) - 18;
        x0_values[index] = static_cast<PetscScalar>(first) / 15.0;
        x1_values[index] = static_cast<PetscScalar>(second) / 18.0;
    }
    const PetscErrorCode restore_x0_error = VecRestoreArray(x0, &x0_values);
    const PetscErrorCode restore_x1_error = VecRestoreArray(x1, &x1_values);
    if (restore_x0_error != 0 || restore_x1_error != 0 ||
        VecCopy(x0, xsum) != 0 || VecAXPY(xsum, static_cast<PetscScalar>(1.0), x1) != 0 ||
        VecCopy(x0, xhalf) != 0 || VecScale(xhalf, static_cast<PetscScalar>(0.5)) != 0 ||
        VecCopy(x0, xdouble) != 0 || VecScale(xdouble, static_cast<PetscScalar>(2.0)) != 0 ||
        VecCopy(x0, xtiny) != 0 || VecScale(xtiny, static_cast<PetscScalar>(1.0e-12)) != 0) {
        return fail("input_workspace_initialization_failed");
    }

    auto update_max = [](double *target, double value) {
        if (target == nullptr || !std::isfinite(value)) {
            return false;
        }
        if (!std::isfinite(*target)) {
            *target = value;
        } else {
            *target = std::max(*target, value);
        }
        return true;
    };
    auto update_min = [](double *target, double value) {
        if (target == nullptr || !std::isfinite(value)) {
            return false;
        }
        if (!std::isfinite(*target)) {
            *target = value;
        } else {
            *target = std::min(*target, value);
        }
        return true;
    };
    auto relative_vector_defect = [&](Vec lhs, Vec rhs, double rhs_scale) {
        PetscReal lhs_norm = 0.0;
        PetscReal rhs_norm = 0.0;
        PetscReal defect_norm = 0.0;
        if (VecCopy(lhs, defect) != 0 ||
            VecAXPY(defect, static_cast<PetscScalar>(-rhs_scale), rhs) != 0 ||
            VecNorm(lhs, NORM_2, &lhs_norm) != 0 ||
            VecNorm(rhs, NORM_2, &rhs_norm) != 0 ||
            VecNorm(defect, NORM_2, &defect_norm) != 0) {
            return std::numeric_limits<double>::quiet_NaN();
        }
        const double denominator = std::max(
            std::max(static_cast<double>(lhs_norm),
                     std::abs(rhs_scale) * static_cast<double>(rhs_norm)),
            std::numeric_limits<double>::min());
        return static_cast<double>(defect_norm) / denominator;
    };
    auto measure_action = [&](Vec input, Vec output) {
        const PetscErrorCode component_error = apply_native_floquet_schur_components(
            context,
            input,
            magnetic,
            feedback,
            phi_rhs,
            phi_solution,
            potential_rhs);
        if (component_error != 0) {
            return false;
        }
        if (MatMult(context->p, phi_solution, potential_residual) != 0 ||
            VecAXPY(potential_residual, static_cast<PetscScalar>(1.0), potential_rhs) != 0) {
            return false;
        }
        PetscReal rhs_norm = 0.0;
        PetscReal potential_residual_norm = 0.0;
        PetscReal magnetic_norm = 0.0;
        PetscReal feedback_norm = 0.0;
        PetscReal combined_norm = 0.0;
        if (VecNorm(potential_rhs, NORM_2, &rhs_norm) != 0 ||
            VecNorm(potential_residual, NORM_2, &potential_residual_norm) != 0 ||
            VecNorm(magnetic, NORM_2, &magnetic_norm) != 0 ||
            VecNorm(feedback, NORM_2, &feedback_norm) != 0 ||
            VecCopy(magnetic, combined) != 0 ||
            VecAXPY(combined, static_cast<PetscScalar>(1.0), feedback) != 0 ||
            VecNorm(combined, NORM_2, &combined_norm) != 0 ||
            VecCopy(magnetic, rotated_magnetic) != 0 ||
            VecCopy(feedback, rotated_feedback) != 0 ||
            VecCopy(combined, rotated_combined) != 0 ||
            rotate_native_floquet_vector_in_place(context, rotated_magnetic) != 0 ||
            rotate_native_floquet_vector_in_place(context, rotated_feedback) != 0 ||
            rotate_native_floquet_vector_in_place(context, rotated_combined) != 0 ||
            VecCopy(rotated_combined, output) != 0) {
            return false;
        }
        const double rhs_norm_double = static_cast<double>(rhs_norm);
        const double potential_denominator = std::max(
            rhs_norm_double, std::numeric_limits<double>::min());
        const double potential_relative_residual =
            static_cast<double>(potential_residual_norm) / potential_denominator;
        const double cancellation_ratio = static_cast<double>(combined_norm) /
            std::max(static_cast<double>(magnetic_norm) +
                         static_cast<double>(feedback_norm),
                     std::numeric_limits<double>::min());
        if (!std::isfinite(rhs_norm_double) ||
            !std::isfinite(potential_relative_residual) ||
            !std::isfinite(cancellation_ratio) ||
            !update_max(&out->max_potential_relative_residual,
                        potential_relative_residual) ||
            !update_max(&out->max_magnetic_l2_norm,
                        static_cast<double>(magnetic_norm)) ||
            !update_max(&out->max_feedback_l2_norm,
                        static_cast<double>(feedback_norm)) ||
            !update_max(&out->max_combined_l2_norm,
                        static_cast<double>(combined_norm)) ||
            !update_min(&out->min_rhs_l2_norm, rhs_norm_double) ||
            !update_max(&out->max_rhs_l2_norm, rhs_norm_double) ||
            !update_min(&out->min_cancellation_ratio, cancellation_ratio)) {
            return false;
        }
        if (static_cast<double>(combined_norm) > std::numeric_limits<double>::min()) {
            ++out->nonzero_signal_count;
        }
        ++out->action_count;
        return true;
    };
    if (!measure_action(x0, output0) || !measure_action(x0, output_repeat) ||
        !measure_action(x0, output_third) || !measure_action(xhalf, output_half) ||
        !measure_action(xdouble, output_double) || !measure_action(xtiny, output_tiny) ||
        !measure_action(x1, output1) || !measure_action(xsum, output_sum)) {
        return fail("schur_action_measurement_failed");
    }
    const double repeatability_first =
        relative_vector_defect(output_repeat, output0, 1.0);
    const double repeatability_second =
        relative_vector_defect(output_third, output0, 1.0);
    const double homogeneity_half =
        relative_vector_defect(output_half, output0, 0.5);
    const double homogeneity_double =
        relative_vector_defect(output_double, output0, 2.0);
    const double homogeneity_tiny =
        relative_vector_defect(output_tiny, output0, 1.0e-12);
    if (!std::isfinite(repeatability_first) ||
        !std::isfinite(repeatability_second) ||
        !std::isfinite(homogeneity_half) ||
        !std::isfinite(homogeneity_double) ||
        !std::isfinite(homogeneity_tiny)) {
        return fail("nonfinite_action_defect");
    }
    out->repeatability_first_relative_defect = repeatability_first;
    out->repeatability_second_relative_defect = repeatability_second;
    out->max_repeatability_relative_defect = std::max(
        repeatability_first, repeatability_second);
    out->homogeneity_half_relative_defect = homogeneity_half;
    out->homogeneity_double_relative_defect = homogeneity_double;
    out->homogeneity_tiny_relative_defect = homogeneity_tiny;
    out->max_homogeneity_relative_defect = std::max({
        homogeneity_half, homogeneity_double, homogeneity_tiny});
    PetscReal additivity_norm = 0.0;
    PetscReal sum_norm = 0.0;
    PetscReal first_norm = 0.0;
    PetscReal second_norm = 0.0;
    if (VecCopy(output_sum, defect) != 0 ||
        VecAXPY(defect, static_cast<PetscScalar>(-1.0), output0) != 0 ||
        VecAXPY(defect, static_cast<PetscScalar>(-1.0), output1) != 0 ||
        VecNorm(defect, NORM_2, &additivity_norm) != 0 ||
        VecNorm(output_sum, NORM_2, &sum_norm) != 0 ||
        VecNorm(output0, NORM_2, &first_norm) != 0 ||
        VecNorm(output1, NORM_2, &second_norm) != 0) {
        return fail("additivity_measurement_failed");
    }
    out->additivity_relative_defect = static_cast<double>(additivity_norm) /
        std::max({static_cast<double>(sum_norm),
                  static_cast<double>(first_norm) + static_cast<double>(second_norm),
                  std::numeric_limits<double>::min()});
    if (!std::isfinite(out->max_repeatability_relative_defect) ||
        !std::isfinite(out->max_homogeneity_relative_defect) ||
        !std::isfinite(out->additivity_relative_defect)) {
        return fail("nonfinite_action_defect");
    }

    // Reapply the same callback used by the production MatShell once, but
    // through an isolated context copy.  Only the scalar KSP and immutable
    // block matrices are shared; all callback scratch vectors and the error
    // buffer belong to the clone and are destroyed before this workspace.
    NativeFloquetMatShellContext callback_context = *context;
    callback_context.error_message[0] = '\0';
    callback_context.phi_rhs = nullptr;
    callback_context.phi_solution = nullptr;
    callback_context.feedback = nullptr;
    Mat callback_shell = nullptr;
    Vec callback_phi_rhs = nullptr;
    Vec callback_phi_solution = nullptr;
    Vec callback_feedback = nullptr;
    auto destroy_callback_clone = [&]() noexcept {
        if (callback_shell != nullptr) {
            MatDestroy(&callback_shell);
        }
        VecDestroy(&callback_feedback);
        VecDestroy(&callback_phi_solution);
        VecDestroy(&callback_phi_rhs);
    };
    if (VecDuplicate(context->phi_rhs, &callback_phi_rhs) != 0 ||
        VecDuplicate(context->phi_solution, &callback_phi_solution) != 0 ||
        VecDuplicate(context->feedback, &callback_feedback) != 0) {
        destroy_callback_clone();
        return fail("mat_shell_clone_workspace_allocation_failed");
    }
    callback_context.phi_rhs = callback_phi_rhs;
    callback_context.phi_solution = callback_phi_solution;
    callback_context.feedback = callback_feedback;
    if (MatCreateShell(
            PETSC_COMM_SELF,
            q_size,
            q_size,
            q_size,
            q_size,
            &callback_context,
            &callback_shell) != 0 ||
        MatShellSetOperation(
            callback_shell,
            MATOP_MULT,
            reinterpret_cast<void (*)(void)>(native_floquet_matmult)) != 0) {
        destroy_callback_clone();
        return fail("mat_shell_clone_creation_failed");
    }
    const PetscErrorCode callback_error =
        native_floquet_matmult(callback_shell, x0, output_repeat);
    if (callback_error != 0) {
        destroy_callback_clone();
        return fail("mat_shell_callback_measurement_failed");
    }
    ++out->action_count;
    out->mat_shell_reconstruction_relative_defect =
        relative_vector_defect(output_repeat, output0, 1.0);
    if (!std::isfinite(out->mat_shell_reconstruction_relative_defect)) {
        destroy_callback_clone();
        return fail("nonfinite_mat_shell_reconstruction_defect");
    }
    destroy_callback_clone();
    out->available = true;
    out->status = "measured";
    out->reason = "bounded_action_and_matshell_observation";
    destroy_vectors();
    return true;
}

bool destroy_native_floquet_context_locked(
    NativeFloquetMatShellContext *context) noexcept
{
    if (context == nullptr) {
        return true;
    }
    if (context->feedback != nullptr &&
        (VecDestroy(&context->feedback) != PETSC_SUCCESS ||
         context->feedback != nullptr)) {
        return false;
    }
    if (context->q_physical_imag != nullptr &&
        (VecDestroy(&context->q_physical_imag) != PETSC_SUCCESS ||
         context->q_physical_imag != nullptr)) {
        return false;
    }
    if (context->q_physical_real != nullptr &&
        (VecDestroy(&context->q_physical_real) != PETSC_SUCCESS ||
         context->q_physical_real != nullptr)) {
        return false;
    }
    if (context->phi_solution != nullptr &&
        (VecDestroy(&context->phi_solution) != PETSC_SUCCESS ||
         context->phi_solution != nullptr)) {
        return false;
    }
    if (context->phi_rhs != nullptr &&
        (VecDestroy(&context->phi_rhs) != PETSC_SUCCESS ||
         context->phi_rhs != nullptr)) {
        return false;
    }
    if (context->p_ksp != nullptr &&
        (KSPDestroy(&context->p_ksp) != PETSC_SUCCESS ||
         context->p_ksp != nullptr)) {
        return false;
    }
    if (context->p != nullptr &&
        (MatDestroy(&context->p) != PETSC_SUCCESS || context->p != nullptr)) {
        return false;
    }
    if (context->rotated_a_qq != nullptr &&
        (MatDestroy(&context->rotated_a_qq) != PETSC_SUCCESS ||
         context->rotated_a_qq != nullptr)) {
        return false;
    }
    if (context->a_phiq != nullptr &&
        (MatDestroy(&context->a_phiq) != PETSC_SUCCESS || context->a_phiq != nullptr)) {
        return false;
    }
    if (context->a_qphi != nullptr &&
        (MatDestroy(&context->a_qphi) != PETSC_SUCCESS || context->a_qphi != nullptr)) {
        return false;
    }
    if (context->a_qq != nullptr &&
        (MatDestroy(&context->a_qq) != PETSC_SUCCESS || context->a_qq != nullptr)) {
        return false;
    }
    return true;
}

struct ReusableFloquetWindowState {
    NativeFloquetMatShellContext context{};
    Mat shell = nullptr;
    Mat gyrotropic = nullptr;
    Mat raw_a_qq = nullptr;
    Mat raw_rotated_a_qq = nullptr;
    Mat raw_a_qphi = nullptr;
    Mat raw_gyrotropic = nullptr;
    Mat cached_exact_schur = nullptr;
    double cached_exact_schur_scale = 0.0;
    const FloquetSharedDomainSparseModalOperator *operator_identity = nullptr;
    const char *boundary_kind = nullptr;
    const char *gauge_policy = nullptr;
    std::array<double, 3> k_rad_per_m{};
    double mu0_T_m_A = 0.0;
    int phase_sign = 0;
    double applied_normalization_scale = 1.0;
    double residual_tolerance = 0.0;
    int max_linear_iterations = 0;
    double poisson_ksp_rtol = 0.0;
    double poisson_ksp_atol = 0.0;
    int poisson_ksp_max_iterations = 0;
    bool initialized = false;
    // A hard EPSSolve failure can leave SLEPc holding borrowed DS/Mat views.
    // Such a state is permanently unusable and must never be entered by a
    // later subwindow.
    bool invalidated = false;
    // When EPSDestroy is unsafe after a hard PETSc/SLEPc error, all objects
    // reachable from the EPS are intentionally process-bounded leaks.  This
    // keeps their matrices alive until OS teardown instead of destroying a
    // view still owned by SLEPc.
    bool eps_lifetime_unsafe = false;
    bool live_cpu_graph_registered = false;
    bool demag_probe_completed = false;
    FloquetDemagOperatorProbeResult demag_probe{};
    // Shift-invariant MUMPS augmented shift-invert solver reused across
    // inertia probes and frequency-window subwindows (single METIS analysis).
    std::unique_ptr<AugmentedShiftSolver, AugmentedShiftSolverDeleter>
        reusable_augmented_shift{};
    double reusable_augmented_shift_target =
        std::numeric_limits<double>::quiet_NaN();
    double reusable_augmented_shift_scale = 0.0;
};

void mark_reusable_floquet_state_unsafe_locked(
    ReusableFloquetWindowState *state) noexcept
{
    if (state != nullptr) {
        state->invalidated = true;
        state->eps_lifetime_unsafe = true;
    }
    fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
}

bool destroy_reusable_floquet_window_state_locked(
    ReusableFloquetWindowState *state) noexcept
{
    if (state == nullptr) {
        return true;
    }
    if (state->eps_lifetime_unsafe ||
        fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        mark_reusable_floquet_state_unsafe_locked(state);
        return false;
    }
    PetscBool finalized = PETSC_FALSE;
    if (PetscFinalized(&finalized) != PETSC_SUCCESS || finalized == PETSC_TRUE) {
        mark_reusable_floquet_state_unsafe_locked(state);
        return false;
    }
    if (state->shell != nullptr &&
        (MatDestroy(&state->shell) != PETSC_SUCCESS || state->shell != nullptr)) {
        mark_reusable_floquet_state_unsafe_locked(state);
        return false;
    }
    if (state->gyrotropic != nullptr &&
        (MatDestroy(&state->gyrotropic) != PETSC_SUCCESS ||
         state->gyrotropic != nullptr)) {
        mark_reusable_floquet_state_unsafe_locked(state);
        return false;
    }
    Mat *extra_mats[] = {
        &state->raw_a_qq,
        &state->raw_rotated_a_qq,
        &state->raw_a_qphi,
        &state->raw_gyrotropic,
        &state->cached_exact_schur};
    for (Mat *mat_ptr : extra_mats) {
        if (*mat_ptr != nullptr &&
            (MatDestroy(mat_ptr) != PETSC_SUCCESS || *mat_ptr != nullptr)) {
            mark_reusable_floquet_state_unsafe_locked(state);
            return false;
        }
    }
    state->cached_exact_schur_scale = 0.0;
    state->reusable_augmented_shift.reset();
    state->reusable_augmented_shift_target =
        std::numeric_limits<double>::quiet_NaN();
    state->reusable_augmented_shift_scale = 0.0;
    if (!destroy_native_floquet_context_locked(&state->context)) {
        mark_reusable_floquet_state_unsafe_locked(state);
        return false;
    }
    state->operator_identity = nullptr;
    state->boundary_kind = nullptr;
    state->gauge_policy = nullptr;
    state->k_rad_per_m = {};
    state->mu0_T_m_A = 0.0;
    state->phase_sign = 0;
    state->applied_normalization_scale = 1.0;
    state->residual_tolerance = 0.0;
    state->max_linear_iterations = 0;
    state->poisson_ksp_rtol = 0.0;
    state->poisson_ksp_atol = 0.0;
    state->poisson_ksp_max_iterations = 0;
    state->initialized = false;
    state->invalidated = false;
    state->demag_probe_completed = false;
    state->demag_probe = FloquetDemagOperatorProbeResult{};
    return true;
}

bool destroy_opaque_floquet_window_context_locked(void *opaque) noexcept
{
    auto *state = static_cast<ReusableFloquetWindowState *>(opaque);
    if (state == nullptr ||
        !destroy_reusable_floquet_window_state_locked(state)) {
        return state == nullptr;
    }
    const bool registered = state->live_cpu_graph_registered;
    delete state;
    if (registered) {
        fullmag::fem::runtime::unregister_petsc_slepc_live_cpu_graph_locked();
    }
    return true;
}

// The solver explicitly closes this local owner before returning a result.
// Its deleter is a last-resort fallback while the shared lock remains held.
struct ReusableFloquetWindowStateDeleter {
    void operator()(ReusableFloquetWindowState *state) const noexcept
    {
        (void)destroy_opaque_floquet_window_context_locked(state);
    }
};

using ReusableFloquetWindowStateOwner =
    std::unique_ptr<ReusableFloquetWindowState,
                    ReusableFloquetWindowStateDeleter>;

bool solve_native_floquet_phi_for_vector(
    NativeFloquetMatShellContext *context,
    Vec q,
    std::vector<double> &out_phi)
{
    if (context == nullptr || q == nullptr ||
        MatMult(context->a_phiq, q, context->phi_rhs) != 0 ||
        VecScale(context->phi_rhs, static_cast<PetscScalar>(-1.0)) != 0 ||
        KSPSolve(context->p_ksp, context->phi_rhs, context->phi_solution) != 0) {
        return false;
    }
    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    if (KSPGetConvergedReason(context->p_ksp, &reason) != 0 || reason < 0) {
        return false;
    }
    const PetscScalar *values = nullptr;
    if (VecGetArrayRead(context->phi_solution, &values) != 0) {
        return false;
    }
    out_phi.resize(static_cast<std::size_t>(context->phi_split_count));
    for (PetscInt index = 0; index < context->phi_split_count; ++index) {
        out_phi[static_cast<std::size_t>(index)] =
            static_cast<double>(PetscRealPart(values[index]));
    }
    VecRestoreArrayRead(context->phi_solution, &values);
    return true;
}

Complex complex_inner_product(
    const std::vector<Complex> &left,
    const std::vector<Complex> &right) noexcept
{
    if (left.size() != right.size()) {
        return Complex(std::numeric_limits<double>::infinity(), 0.0);
    }
    Complex value{};
    for (std::size_t index = 0u; index < left.size(); ++index) {
        value += std::conj(left[index]) * right[index];
    }
    return value;
}

bool solve_floquet_demag_probe_sample(
    NativeFloquetMatShellContext *context,
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const std::vector<double> &probe_values,
    FloquetDemagOperatorProbeSample *out_sample,
    std::vector<Complex> &out_q,
    std::vector<Complex> &out_phi)
{
    if (context == nullptr || out_sample == nullptr ||
        probe_values.size() != static_cast<std::size_t>(context->q_complex_count) ||
        context->q_physical_real == nullptr) {
        return false;
    }
    out_q.assign(probe_values.size(), Complex{});
    for (std::size_t index = 0u; index < probe_values.size(); ++index) {
        out_q[index] = Complex(probe_values[index], 0.0);
    }
    out_sample->q_l2_norm = complex_vector_norm(out_q);
    const double zero_threshold = 64.0 * std::numeric_limits<double>::epsilon() *
        std::sqrt(static_cast<double>(probe_values.size()));
    if (!std::isfinite(out_sample->q_l2_norm)) {
        return false;
    }
    if (out_sample->q_l2_norm <= zero_threshold) {
        out_sample->attempted = false;
        return true;
    }

    PetscInt split_size = 0;
    if (VecGetSize(context->q_physical_real, &split_size) != 0 ||
        split_size != 2 * context->q_complex_count ||
        VecSet(context->q_physical_real, static_cast<PetscScalar>(0.0)) != 0) {
        return false;
    }
    PetscScalar *split_values = nullptr;
    if (VecGetArray(context->q_physical_real, &split_values) != 0) {
        return false;
    }
    for (PetscInt index = 0; index < context->q_complex_count; ++index) {
        split_values[index] = static_cast<PetscScalar>(
            probe_values[static_cast<std::size_t>(index)]);
        split_values[context->q_complex_count + index] = static_cast<PetscScalar>(0.0);
    }
    const PetscErrorCode restore_code =
        VecRestoreArray(context->q_physical_real, &split_values);
    if (restore_code != 0) {
        return false;
    }

    std::vector<double> phi_split;
    if (!solve_native_floquet_phi_for_vector(
            context, context->q_physical_real, phi_split) ||
        phi_split.size() != static_cast<std::size_t>(context->phi_split_count) ||
        context->phi_split_count != 2 * static_cast<PetscInt>(operator_view.phi_dof_count)) {
        return false;
    }
    out_phi.resize(static_cast<std::size_t>(operator_view.phi_dof_count));
    for (std::size_t index = 0u; index < out_phi.size(); ++index) {
        out_phi[index] = Complex(
            phi_split[index], phi_split[out_phi.size() + index]);
    }

    out_sample->attempted = true;
    out_sample->potential_relative_residual =
        floquet_potential_residual(operator_view, out_q, out_phi);
    const std::vector<Complex> p_phi = complex_csr_matvec(*operator_view.p, out_phi);
    const std::vector<Complex> a_qphi_phi =
        complex_csr_matvec(*operator_view.a_qphi, out_phi);
    if (p_phi.size() != out_phi.size() || a_qphi_phi.size() != out_q.size()) {
        return false;
    }
    const Complex potential_quadratic = complex_inner_product(out_phi, p_phi);
    const Complex feedback_quadratic = complex_inner_product(out_q, a_qphi_phi);
    out_sample->potential_energy_j =
        0.5 * operator_view.mu0_T_m_A * potential_quadratic.real();
    out_sample->self_energy_j = 0.5 * feedback_quadratic.real();
    out_sample->passed = std::isfinite(out_sample->potential_relative_residual) &&
        out_sample->potential_relative_residual <= kFloquetDemagProbeRelativeTolerance &&
        std::isfinite(potential_quadratic.real()) &&
        std::isfinite(feedback_quadratic.real()) &&
        std::isfinite(out_sample->potential_energy_j) &&
        std::isfinite(out_sample->self_energy_j);
    return true;
}

bool run_floquet_demag_operator_probe(
    NativeFloquetMatShellContext *context,
    const FloquetSharedDomainSparseModalOperator &operator_view,
    FloquetDemagOperatorProbeResult *out_probe)
{
    if (context == nullptr || out_probe == nullptr) {
        return false;
    }
    *out_probe = FloquetDemagOperatorProbeResult{};
    if (operator_view.uniform_transverse_probe_q_y == nullptr &&
        operator_view.uniform_transverse_probe_q_z == nullptr) {
        return true;
    }
    out_probe->requested = true;
    if (operator_view.uniform_transverse_probe_q_y == nullptr ||
        operator_view.uniform_transverse_probe_q_z == nullptr) {
        return false;
    }

    std::vector<Complex> q_y;
    std::vector<Complex> q_z;
    std::vector<Complex> phi_y;
    std::vector<Complex> phi_z;
    if (!solve_floquet_demag_probe_sample(
            context,
            operator_view,
            *operator_view.uniform_transverse_probe_q_y,
            &out_probe->global_y,
            q_y,
            phi_y) ||
        !solve_floquet_demag_probe_sample(
            context,
            operator_view,
            *operator_view.uniform_transverse_probe_q_z,
            &out_probe->global_z,
            q_z,
            phi_z)) {
        return false;
    }

    const bool both_directions_observable =
        out_probe->global_y.attempted && out_probe->global_z.attempted;
    out_probe->available = both_directions_observable;
    if ((out_probe->global_y.attempted && !out_probe->global_y.passed) ||
        (out_probe->global_z.attempted && !out_probe->global_z.passed)) {
        out_probe->passed = false;
        return false;
    }
    if (!both_directions_observable) {
        out_probe->passed = false;
        return true;
    }

    const std::vector<Complex> a_qphi_phi_y =
        complex_csr_matvec(*operator_view.a_qphi, phi_y);
    const std::vector<Complex> a_qphi_phi_z =
        complex_csr_matvec(*operator_view.a_qphi, phi_z);
    if (a_qphi_phi_y.size() != q_y.size() || a_qphi_phi_z.size() != q_z.size()) {
        return false;
    }
    const Complex cross_yz = complex_inner_product(q_y, a_qphi_phi_z);
    const Complex cross_zy = complex_inner_product(q_z, a_qphi_phi_y);
    const double cross_scale = std::max(
        {std::abs(cross_yz), std::abs(cross_zy),
         std::abs(out_probe->global_y.self_energy_j),
         std::abs(out_probe->global_z.self_energy_j),
         std::numeric_limits<double>::min()});
    out_probe->hermitian_relative_defect =
        std::abs(cross_yz - std::conj(cross_zy)) / cross_scale;

    const double energy_scale = std::max(
        {std::abs(out_probe->global_y.self_energy_j),
         std::abs(out_probe->global_z.self_energy_j),
         std::abs(out_probe->global_y.potential_energy_j),
         std::abs(out_probe->global_z.potential_energy_j),
         std::numeric_limits<double>::min()});
    const double negative_energy_tolerance =
        kFloquetDemagProbeRelativeTolerance * energy_scale;
    for (FloquetDemagOperatorProbeSample *sample :
         {&out_probe->global_y, &out_probe->global_z}) {
        sample->energy_form_relative_defect =
            std::abs(sample->self_energy_j - sample->potential_energy_j) / energy_scale;
        sample->passed = sample->passed &&
            sample->self_energy_j >= -negative_energy_tolerance &&
            sample->potential_energy_j >= -negative_energy_tolerance &&
            sample->energy_form_relative_defect <=
                kFloquetDemagProbeRelativeTolerance;
    }
    out_probe->passed = out_probe->global_y.passed && out_probe->global_z.passed &&
        std::isfinite(out_probe->hermitian_relative_defect) &&
        out_probe->hermitian_relative_defect <= kFloquetDemagProbeRelativeTolerance;
    return out_probe->passed;
}

bool solve_native_floquet_phi_for_physical_mode(
    NativeFloquetMatShellContext *context,
    Vec xr,
    Vec xi,
    std::vector<Complex> &out_phi)
{
    if (context == nullptr || xr == nullptr || xi == nullptr ||
        context->q_physical_real == nullptr || context->q_physical_imag == nullptr ||
        context->q_complex_count <= 0) {
        return false;
    }
    PetscInt real_size = 0;
    PetscInt imag_size = 0;
    if (VecGetSize(xr, &real_size) != 0 || VecGetSize(xi, &imag_size) != 0 ||
        real_size != context->q_split_count || imag_size != context->q_split_count) {
        return false;
    }

    const PetscScalar *real_values = nullptr;
    const PetscScalar *imag_values = nullptr;
    PetscScalar *q_real_values = nullptr;
    PetscScalar *q_imag_values = nullptr;
    const PetscInt q_count = context->q_complex_count;
    if (VecGetArrayRead(xr, &real_values) != 0 ||
        VecGetArrayRead(xi, &imag_values) != 0 ||
        VecGetArray(context->q_physical_real, &q_real_values) != 0 ||
        VecGetArray(context->q_physical_imag, &q_imag_values) != 0) {
        if (real_values != nullptr) {
            VecRestoreArrayRead(xr, &real_values);
        }
        if (imag_values != nullptr) {
            VecRestoreArrayRead(xi, &imag_values);
        }
        if (q_real_values != nullptr) {
            VecRestoreArray(context->q_physical_real, &q_real_values);
        }
        if (q_imag_values != nullptr) {
            VecRestoreArray(context->q_physical_imag, &q_imag_values);
        }
        return false;
    }
    for (PetscInt index = 0; index < q_count; ++index) {
        // EPS stores a (possibly complex) eigenvector of the real-split
        // rotated pencil as x = x_r + i*x_i.  The physical q is obtained by
        // collapsing the two split blocks, q = x[0:q] + i*x[q:2q].
        const PetscScalar physical_real =
            real_values[index] - imag_values[q_count + index];
        const PetscScalar physical_imag =
            imag_values[index] + real_values[q_count + index];
        q_real_values[index] = physical_real;
        q_real_values[q_count + index] = physical_imag;
        q_imag_values[index] = 0.0;
        q_imag_values[q_count + index] = 0.0;
    }
    VecRestoreArrayRead(xr, &real_values);
    VecRestoreArrayRead(xi, &imag_values);
    VecRestoreArray(context->q_physical_real, &q_real_values);
    VecRestoreArray(context->q_physical_imag, &q_imag_values);

    std::vector<double> phi_split;
    if (!solve_native_floquet_phi_for_vector(
            context, context->q_physical_real, phi_split) ||
        phi_split.size() != static_cast<std::size_t>(context->phi_split_count) ||
        context->phi_split_count % 2 != 0) {
        return false;
    }
    const PetscInt phi_count = context->phi_split_count / 2;
    out_phi.resize(static_cast<std::size_t>(phi_count));
    for (PetscInt index = 0; index < phi_count; ++index) {
        // q_physical_real carries the complete real split [Re(q), Im(q)].
        // Solving that split system once produces [Re(phi), Im(phi)] for the
        // same physical complex q.  Solving separate real and imaginary
        // right-hand sides would erase the phase of q before the Poisson
        // reconstruction and is incorrect for genuine nonzero-k modes.
        out_phi[static_cast<std::size_t>(index)] = Complex(
            phi_split[static_cast<std::size_t>(index)],
            phi_split[static_cast<std::size_t>(phi_count + index)]);
    }
    return true;
}

bool copy_native_floquet_eigenvector(
    Vec xr,
    Vec xi,
    PetscInt size,
    std::vector<Complex> &out)
{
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
        return false;
    }
    out.resize(static_cast<std::size_t>(size));
    for (PetscInt index = 0; index < size; ++index) {
        out[static_cast<std::size_t>(index)] = Complex(
            static_cast<double>(PetscRealPart(real_values[index])),
            static_cast<double>(PetscRealPart(imag_values[index])));
    }
    VecRestoreArrayRead(xr, &real_values);
    VecRestoreArrayRead(xi, &imag_values);
    return true;
}

bool floquet_dense_oracle_requested() noexcept
{
    const char *value = std::getenv("FULLMAG_FLOQUET_DENSE_ORACLE");
    return value != nullptr && std::strcmp(value, "1") == 0;
}

bool floquet_candidate_operator_diagnostic_requested() noexcept
{
    return floquet_dense_oracle_requested() ||
        floquet_schur_action_diagnostic_requested();
}

bool copy_sparse_matrix_to_dense(
    Mat sparse,
    PetscInt dimension,
    Mat *dense) noexcept
{
    if (sparse == nullptr || dense == nullptr || dimension <= 0 ||
        MatCreateSeqDense(PETSC_COMM_SELF, dimension, dimension, nullptr, dense) != 0) {
        return false;
    }
    for (PetscInt row = 0; row < dimension; ++row) {
        PetscInt nonzero_count = 0;
        const PetscInt *columns = nullptr;
        const PetscScalar *values = nullptr;
        if (MatGetRow(sparse, row, &nonzero_count, &columns, &values) != 0) {
            MatDestroy(dense);
            return false;
        }
        bool ok = true;
        for (PetscInt entry = 0; entry < nonzero_count; ++entry) {
            if (MatSetValue(
                    *dense,
                    row,
                    columns[entry],
                    values[entry],
                    INSERT_VALUES) != 0) {
                ok = false;
                break;
            }
        }
        if (MatRestoreRow(
                sparse, row, &nonzero_count, &columns, &values) != 0 || !ok) {
            MatDestroy(dense);
            return false;
        }
    }
    if (MatAssemblyBegin(*dense, MAT_FINAL_ASSEMBLY) != 0 ||
        MatAssemblyEnd(*dense, MAT_FINAL_ASSEMBLY) != 0) {
        MatDestroy(dense);
        return false;
    }
    return true;
}

bool set_real_split_vector_from_complex(
    Vec vector,
    const std::vector<Complex> &values) noexcept
{
    if (vector == nullptr || values.empty()) {
        return false;
    }
    PetscInt dimension = 0;
    if (VecGetSize(vector, &dimension) != 0 ||
        dimension != static_cast<PetscInt>(2u * values.size()) ||
        VecSet(vector, static_cast<PetscScalar>(0.0)) != 0) {
        return false;
    }
    for (std::size_t index = 0u; index < values.size(); ++index) {
        if (VecSetValue(
                vector,
                static_cast<PetscInt>(index),
                static_cast<PetscScalar>(values[index].real()),
                INSERT_VALUES) != 0 ||
            VecSetValue(
                vector,
                static_cast<PetscInt>(values.size() + index),
                static_cast<PetscScalar>(values[index].imag()),
                INSERT_VALUES) != 0) {
            return false;
        }
    }
    return VecAssemblyBegin(vector) == 0 && VecAssemblyEnd(vector) == 0;
}

bool read_real_split_complex_vector(
    Vec vector,
    std::uint64_t complex_count,
    std::vector<Complex> &out) noexcept
{
    if (vector == nullptr || complex_count == 0u) {
        return false;
    }
    PetscInt dimension = 0;
    if (VecGetSize(vector, &dimension) != 0 ||
        dimension != static_cast<PetscInt>(2u * complex_count)) {
        return false;
    }
    const PetscScalar *values = nullptr;
    if (VecGetArrayRead(vector, &values) != 0) {
        return false;
    }
    out.resize(static_cast<std::size_t>(complex_count));
    for (std::uint64_t index = 0u; index < complex_count; ++index) {
        out[static_cast<std::size_t>(index)] = Complex(
            static_cast<double>(PetscRealPart(values[index])),
            static_cast<double>(PetscRealPart(values[complex_count + index])));
    }
    return VecRestoreArrayRead(vector, &values) == 0;
}

bool run_floquet_dense_original_oracle(
    NativeFloquetMatShellContext *context,
    Mat shell,
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request,
    double operator_normalization_scale,
    FloquetDenseOracleDiagnostics *out_diagnostics) noexcept
{
    if (out_diagnostics == nullptr) {
        return false;
    }
    *out_diagnostics = FloquetDenseOracleDiagnostics{};
    if (!floquet_dense_oracle_requested()) {
        return true;
    }
    out_diagnostics->requested = true;
    out_diagnostics->status = "unavailable";
    out_diagnostics->q_complex_dof_count =
        operator_view.q_complex_dof_count <=
                static_cast<std::uint64_t>(std::numeric_limits<int>::max())
            ? static_cast<int>(operator_view.q_complex_dof_count)
            : 0;
    out_diagnostics->phi_dof_count =
        operator_view.phi_dof_count <=
                static_cast<std::uint64_t>(std::numeric_limits<int>::max())
            ? static_cast<int>(operator_view.phi_dof_count)
            : 0;
    out_diagnostics->operator_normalization_scale = operator_normalization_scale;

    if (context == nullptr || shell == nullptr ||
        operator_view.q_complex_dof_count == 0u ||
        operator_view.q_complex_dof_count > 256u ||
        context->q_split_count !=
            static_cast<PetscInt>(2u * operator_view.q_complex_dof_count)) {
        out_diagnostics->reason = "real_split_dimension_exceeds_512_or_invalid";
        return false;
    }
    out_diagnostics->real_split_dimension = context->q_split_count;

    Mat direct_a_qq = nullptr;
    Mat direct_b_qq = nullptr;
    Mat direct_p = nullptr;
    Mat direct_a_qphi = nullptr;
    Mat direct_a_phiq = nullptr;
    Mat dense_schur = nullptr;
    Mat dense_rotated_schur = nullptr;
    Mat dense_b_qq = nullptr;
    KSP oracle_p_ksp = nullptr;
    EPS oracle_eps = nullptr;
    ST oracle_st = nullptr;
    Vec basis = nullptr;
    Vec rhs_phi = nullptr;
    Vec phi_solution = nullptr;
    Vec poisson_residual = nullptr;
    Vec a_qq_column = nullptr;
    Vec feedback_column = nullptr;
    Vec schur_column = nullptr;
    Vec probe = nullptr;
    Vec shell_action = nullptr;
    Vec dense_action = nullptr;
    Vec action_difference = nullptr;
    Vec eigenvector_real = nullptr;
    Vec eigenvector_imag = nullptr;
    Vec physical_q = nullptr;

    auto destroy = [&]() noexcept {
        if (physical_q != nullptr) {
            VecDestroy(&physical_q);
        }
        if (eigenvector_real != nullptr) {
            VecDestroy(&eigenvector_real);
        }
        if (eigenvector_imag != nullptr) {
            VecDestroy(&eigenvector_imag);
        }
        if (action_difference != nullptr) {
            VecDestroy(&action_difference);
        }
        if (dense_action != nullptr) {
            VecDestroy(&dense_action);
        }
        if (shell_action != nullptr) {
            VecDestroy(&shell_action);
        }
        if (probe != nullptr) {
            VecDestroy(&probe);
        }
        if (schur_column != nullptr) {
            VecDestroy(&schur_column);
        }
        if (feedback_column != nullptr) {
            VecDestroy(&feedback_column);
        }
        if (a_qq_column != nullptr) {
            VecDestroy(&a_qq_column);
        }
        if (poisson_residual != nullptr) {
            VecDestroy(&poisson_residual);
        }
        if (phi_solution != nullptr) {
            VecDestroy(&phi_solution);
        }
        if (rhs_phi != nullptr) {
            VecDestroy(&rhs_phi);
        }
        if (basis != nullptr) {
            VecDestroy(&basis);
        }
        if (oracle_eps != nullptr) {
            EPSDestroy(&oracle_eps);
        }
        if (oracle_p_ksp != nullptr) {
            KSPDestroy(&oracle_p_ksp);
        }
        if (dense_b_qq != nullptr) {
            MatDestroy(&dense_b_qq);
        }
        if (dense_rotated_schur != nullptr) {
            MatDestroy(&dense_rotated_schur);
        }
        if (dense_schur != nullptr) {
            MatDestroy(&dense_schur);
        }
        if (direct_a_phiq != nullptr) {
            MatDestroy(&direct_a_phiq);
        }
        if (direct_a_qphi != nullptr) {
            MatDestroy(&direct_a_qphi);
        }
        if (direct_p != nullptr) {
            MatDestroy(&direct_p);
        }
        if (direct_b_qq != nullptr) {
            MatDestroy(&direct_b_qq);
        }
        if (direct_a_qq != nullptr) {
            MatDestroy(&direct_a_qq);
        }
    };
    auto fail = [&](const char *reason) noexcept {
        out_diagnostics->status = "error";
        out_diagnostics->reason = reason;
        destroy();
        return false;
    };

    const PetscInt q_split_count = context->q_split_count;
    const PetscInt phi_split_count = context->phi_split_count;
    const double normalization_scale =
        std::isfinite(operator_normalization_scale) &&
                operator_normalization_scale != 0.0
            ? operator_normalization_scale
            : 1.0;
    if (!create_real_split_matrix(*operator_view.a_qq, &direct_a_qq) ||
        !create_real_split_matrix(*operator_view.b_qq, &direct_b_qq) ||
        !create_real_split_matrix(*operator_view.p, &direct_p) ||
        !create_real_split_matrix(*operator_view.a_qphi, &direct_a_qphi) ||
        !create_real_split_matrix(*operator_view.a_phiq, &direct_a_phiq) ||
        MatScale(direct_a_qq, static_cast<PetscScalar>(normalization_scale)) != 0 ||
        MatScale(direct_a_qphi, static_cast<PetscScalar>(normalization_scale)) != 0 ||
        MatScale(direct_b_qq, static_cast<PetscScalar>(normalization_scale)) != 0 ||
        MatCreateSeqDense(
            PETSC_COMM_SELF,
            q_split_count,
            q_split_count,
            nullptr,
            &dense_schur) != 0 ||
        MatCreateSeqDense(
            PETSC_COMM_SELF,
            q_split_count,
            q_split_count,
            nullptr,
            &dense_rotated_schur) != 0 ||
        !copy_sparse_matrix_to_dense(direct_b_qq, q_split_count, &dense_b_qq)) {
        return fail("dense_oracle_matrix_creation_failed");
    }

    PC oracle_pc = nullptr;
    if (KSPCreate(PETSC_COMM_SELF, &oracle_p_ksp) != 0 ||
        KSPSetOperators(oracle_p_ksp, direct_p, direct_p) != 0 ||
        KSPSetType(oracle_p_ksp, KSPPREONLY) != 0 ||
        KSPGetPC(oracle_p_ksp, &oracle_pc) != 0 ||
        PCSetType(oracle_pc, PCLU) != 0 ||
        PCFactorSetShiftType(oracle_pc, MAT_SHIFT_NONE) != 0 ||
        KSPSetErrorIfNotConverged(oracle_p_ksp, PETSC_TRUE) != 0 ||
        KSPSetUp(oracle_p_ksp) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, q_split_count, &basis) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, phi_split_count, &rhs_phi) != 0 ||
        VecDuplicate(rhs_phi, &phi_solution) != 0 ||
        VecDuplicate(rhs_phi, &poisson_residual) != 0 ||
        VecDuplicate(basis, &a_qq_column) != 0 ||
        VecDuplicate(basis, &feedback_column) != 0 ||
        VecDuplicate(basis, &schur_column) != 0) {
        return fail("dense_oracle_poisson_lu_setup_failed");
    }

    double poisson_residual_max = 0.0;
    for (PetscInt column = 0; column < q_split_count; ++column) {
        if (VecSet(basis, static_cast<PetscScalar>(0.0)) != 0 ||
            VecSetValue(basis, column, static_cast<PetscScalar>(1.0), INSERT_VALUES) != 0 ||
            VecAssemblyBegin(basis) != 0 || VecAssemblyEnd(basis) != 0 ||
            MatMult(direct_a_phiq, basis, rhs_phi) != 0 ||
            VecScale(rhs_phi, static_cast<PetscScalar>(-1.0)) != 0 ||
            KSPSolve(oracle_p_ksp, rhs_phi, phi_solution) != 0) {
            return fail("dense_oracle_poisson_lu_solve_failed");
        }
        KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
        if (KSPGetConvergedReason(oracle_p_ksp, &reason) != 0 || reason < 0 ||
            MatMult(direct_p, phi_solution, poisson_residual) != 0 ||
            VecAXPY(poisson_residual, static_cast<PetscScalar>(-1.0), rhs_phi) != 0) {
            return fail("dense_oracle_poisson_lu_not_converged");
        }
        PetscReal residual_norm = 0.0;
        PetscReal rhs_norm = 0.0;
        if (VecNorm(poisson_residual, NORM_2, &residual_norm) != 0 ||
            VecNorm(rhs_phi, NORM_2, &rhs_norm) != 0) {
            return fail("dense_oracle_poisson_residual_measurement_failed");
        }
        poisson_residual_max = std::max(
            poisson_residual_max,
            static_cast<double>(residual_norm) /
                std::max(static_cast<double>(rhs_norm), std::numeric_limits<double>::min()));
        if (MatMult(direct_a_qq, basis, a_qq_column) != 0 ||
            MatMult(direct_a_qphi, phi_solution, feedback_column) != 0 ||
            VecCopy(a_qq_column, schur_column) != 0 ||
            VecAXPY(schur_column, static_cast<PetscScalar>(1.0), feedback_column) != 0) {
            return fail("dense_oracle_schur_action_failed");
        }
        const PetscScalar *column_values = nullptr;
        if (VecGetArrayRead(schur_column, &column_values) != 0) {
            return fail("dense_oracle_schur_column_read_failed");
        }
        bool column_ok = true;
        for (PetscInt row = 0; row < q_split_count; ++row) {
            if (MatSetValue(
                    dense_schur,
                    row,
                    column,
                    column_values[row],
                    INSERT_VALUES) != 0) {
                column_ok = false;
                break;
            }
        }
        if (VecRestoreArrayRead(schur_column, &column_values) != 0 || !column_ok) {
            return fail("dense_oracle_schur_column_write_failed");
        }
    }
    out_diagnostics->poisson_relative_residual_max = poisson_residual_max;
    if (!std::isfinite(poisson_residual_max)) {
        return fail("dense_oracle_nonfinite_poisson_residual");
    }
    if (MatAssemblyBegin(dense_schur, MAT_FINAL_ASSEMBLY) != 0 ||
        MatAssemblyEnd(dense_schur, MAT_FINAL_ASSEMBLY) != 0) {
        return fail("dense_oracle_schur_assembly_failed");
    }

    const PetscInt q_complex_count = static_cast<PetscInt>(
        operator_view.q_complex_dof_count);
    for (PetscInt row = 0; row < q_split_count; ++row) {
        for (PetscInt column = 0; column < q_split_count; ++column) {
            PetscScalar value = 0.0;
            const PetscInt source_row = row < q_complex_count
                ? q_complex_count + row
                : row - q_complex_count;
            if (MatGetValue(dense_schur, source_row, column, &value) != 0 ||
                MatSetValue(
                    dense_rotated_schur,
                    row,
                    column,
                    static_cast<PetscScalar>(context->phase_sign) *
                        (row < q_complex_count ? value : -value),
                    INSERT_VALUES) != 0) {
                return fail("dense_oracle_rotation_failed");
            }
        }
    }
    if (MatAssemblyBegin(dense_rotated_schur, MAT_FINAL_ASSEMBLY) != 0 ||
        MatAssemblyEnd(dense_rotated_schur, MAT_FINAL_ASSEMBLY) != 0) {
        return fail("dense_oracle_rotation_assembly_failed");
    }

    if (VecCreateSeq(PETSC_COMM_SELF, q_split_count, &probe) != 0 ||
        VecDuplicate(probe, &shell_action) != 0 ||
        VecDuplicate(probe, &dense_action) != 0 ||
        VecDuplicate(probe, &action_difference) != 0) {
        return fail("dense_oracle_action_vector_creation_failed");
    }
    const PetscInt probe_count = std::min<PetscInt>(8, q_split_count);
    double action_error_max = 0.0;
    for (PetscInt probe_index = 0; probe_index < probe_count; ++probe_index) {
        if (VecSet(probe, static_cast<PetscScalar>(0.0)) != 0) {
            return fail("dense_oracle_action_probe_reset_failed");
        }
        if (probe_index < 4) {
            const PetscInt index = probe_index == 2
                ? q_complex_count
                : probe_index == 3 ? q_complex_count + 1 : probe_index;
            if (index < q_split_count &&
                (VecSetValue(
                     probe,
                     index,
                     static_cast<PetscScalar>(1.0),
                     INSERT_VALUES) != 0)) {
                return fail("dense_oracle_basis_probe_failed");
            }
        } else {
            for (PetscInt index = 0; index < q_split_count; ++index) {
                const int pattern = static_cast<int>(
                    ((index + 1) * (probe_index + 3)) % 17) - 8;
                if (VecSetValue(
                        probe,
                        index,
                        static_cast<PetscScalar>(pattern) / 8.0,
                        INSERT_VALUES) != 0) {
                    return fail("dense_oracle_dense_probe_failed");
                }
            }
        }
        if (VecAssemblyBegin(probe) != 0 || VecAssemblyEnd(probe) != 0 ||
            MatMult(shell, probe, shell_action) != 0 ||
            MatMult(dense_rotated_schur, probe, dense_action) != 0 ||
            VecCopy(shell_action, action_difference) != 0 ||
            VecAXPY(action_difference, static_cast<PetscScalar>(-1.0), dense_action) != 0) {
            return fail("dense_oracle_action_comparison_failed");
        }
        PetscReal difference_norm = 0.0;
        PetscReal direct_norm = 0.0;
        if (VecNorm(action_difference, NORM_2, &difference_norm) != 0 ||
            VecNorm(dense_action, NORM_2, &direct_norm) != 0) {
            return fail("dense_oracle_action_norm_failed");
        }
        action_error_max = std::max(
            action_error_max,
            static_cast<double>(difference_norm) /
                std::max(static_cast<double>(direct_norm), std::numeric_limits<double>::min()));
    }
    out_diagnostics->action_probe_count = static_cast<int>(probe_count);
    out_diagnostics->action_relative_error_max = action_error_max;
    out_diagnostics->action_match = std::isfinite(action_error_max) && action_error_max <= 1.0e-10;
    if (!out_diagnostics->action_match) {
        return fail("dense_oracle_shell_action_mismatch");
    }

    if (EPSCreate(PETSC_COMM_SELF, &oracle_eps) != 0 ||
        EPSSetOperators(oracle_eps, dense_rotated_schur, dense_b_qq) != 0 ||
        EPSSetProblemType(oracle_eps, EPS_GNHEP) != 0 ||
        EPSSetType(oracle_eps, EPSLAPACK) != 0 ||
        EPSGetST(oracle_eps, &oracle_st) != 0 ||
        STSetType(oracle_st, STSHIFT) != 0 ||
        STSetShift(oracle_st, static_cast<PetscScalar>(0.0)) != 0 ||
        EPSSetTrueResidual(oracle_eps, PETSC_TRUE) != 0 ||
        EPSSetDimensions(oracle_eps, q_split_count, PETSC_DEFAULT, PETSC_DEFAULT) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, q_split_count, &eigenvector_real) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, q_split_count, &eigenvector_imag) != 0 ||
        EPSSolve(oracle_eps) != 0) {
        return fail("dense_oracle_eps_lapack_failed");
    }
    const char *resolved_st_type = nullptr;
    PetscScalar resolved_shift = 0.0;
    if (STGetType(oracle_st, &resolved_st_type) != 0 ||
        resolved_st_type == nullptr ||
        std::strcmp(resolved_st_type, STSHIFT) != 0 ||
        STGetShift(oracle_st, &resolved_shift) != 0 ||
        PetscAbsScalar(resolved_shift) != 0.0) {
        return fail("dense_oracle_nonzero_spectral_shift");
    }
    out_diagnostics->st_shift_zero = true;
    PetscInt converged_count = 0;
    EPSConvergedReason converged_reason = EPS_CONVERGED_ITERATING;
    if (EPSGetConverged(oracle_eps, &converged_count) != 0 ||
        EPSGetConvergedReason(oracle_eps, &converged_reason) != 0) {
        return fail("dense_oracle_eps_convergence_query_failed");
    }
    out_diagnostics->available = true;
    out_diagnostics->eps_converged_count = static_cast<int>(converged_count);
    out_diagnostics->eps_converged_reason_available = true;
    out_diagnostics->eps_converged_reason = static_cast<int>(converged_reason);
    out_diagnostics->raw_spectrum_count_available = true;
    out_diagnostics->raw_spectrum_total_count = static_cast<int>(converged_count);
    out_diagnostics->raw_spectrum_entry_count = static_cast<int>(std::min<PetscInt>(
        converged_count,
        static_cast<PetscInt>(FloquetDenseOracleDiagnostics::kRawSpectrumCapacity)));
    out_diagnostics->raw_spectrum_truncated =
        converged_count > static_cast<PetscInt>(
            FloquetDenseOracleDiagnostics::kRawSpectrumCapacity);
    if (converged_reason <= EPS_CONVERGED_ITERATING) {
        return fail("dense_oracle_eps_not_converged");
    }
    if (converged_count <= 0) {
        return fail("dense_oracle_eps_returned_no_eigenpairs");
    }

    const double target_omega = omega_rad_s_from_frequency_hz(
        std::max(0.0, spectral_request.target_frequency_hz));
    const bool filter_window = spectral_request.frequency_max_hz >
        spectral_request.frequency_min_hz && spectral_request.frequency_max_hz > 0.0;
    const double eigenvalue_imaginary_limit =
        std::max(1.0e-8, 10.0e-12);
    PetscInt selected_index = -1;
    PetscScalar selected_kr = 0.0;
    PetscScalar selected_ki = 0.0;
    double selected_omega = 0.0;
    double selected_imaginary = 0.0;
    double selected_distance = std::numeric_limits<double>::infinity();
    for (PetscInt index = 0; index < converged_count; ++index) {
        PetscScalar kr = 0.0;
        PetscScalar ki = 0.0;
        if (EPSGetEigenpair(
                oracle_eps,
                index,
                &kr,
                &ki,
                eigenvector_real,
                eigenvector_imag) != 0) {
            continue;
        }
        const double omega = static_cast<double>(PetscRealPart(kr));
        const double imaginary = static_cast<double>(PetscRealPart(ki));
        if (index < static_cast<PetscInt>(
                FloquetDenseOracleDiagnostics::kRawSpectrumCapacity)) {
            auto &raw = out_diagnostics->raw_spectrum[
                static_cast<std::size_t>(index)];
            raw.eps_index = static_cast<int>(index);
            raw.rotated_real_rad_s = omega;
            raw.rotated_imaginary_rad_s = imaginary;
            raw.raw_lambda_real_per_s =
                -static_cast<double>(context->phase_sign) * imaginary;
            raw.raw_lambda_imag_rad_s =
                static_cast<double>(context->phase_sign) * omega;
            raw.available = std::isfinite(omega) && std::isfinite(imaginary);
            if (raw.available) {
                const auto shift_distance =
                    detail::floquet_complex_spectral_shift_distance(
                        omega,
                        imaginary,
                        target_omega);
                raw.shift_distance_available = shift_distance.available;
                if (raw.shift_distance_available) {
                    raw.shift_distance_rad_s = shift_distance.rad_s;
                    raw.shift_distance_hz = shift_distance.hz;
                }
            }
        }
        if (!std::isfinite(omega) || !std::isfinite(imaginary) ||
            std::abs(imaginary) > eigenvalue_imaginary_limit *
                std::max(1.0, std::abs(omega))) {
            continue;
        }
        const ModeKinematics kinematics = map_eigenvalue(
            {0.0, static_cast<double>(context->phase_sign) * omega},
            spectral_request.phase_convention);
        if (!select_positive_frequency_mode(
                kinematics,
                ZeroFrequencyModePolicy::exclude) ||
            (filter_window &&
             (kinematics.frequency_hz < spectral_request.frequency_min_hz ||
              kinematics.frequency_hz > spectral_request.frequency_max_hz))) {
            continue;
        }
        std::vector<Complex> trial_split;
        if (!copy_native_floquet_eigenvector(
                eigenvector_real, eigenvector_imag, q_split_count, trial_split)) {
            continue;
        }
        const std::vector<Complex> trial_q = physical_complex_vector_from_split(
            trial_split, operator_view.q_complex_dof_count);
        const double trial_q_norm = complex_vector_norm(trial_q);
        const double trial_split_norm = complex_vector_norm(trial_split);
        if (trial_q.size() != static_cast<std::size_t>(operator_view.q_complex_dof_count) ||
            !std::isfinite(trial_q_norm) || !std::isfinite(trial_split_norm) ||
            trial_q_norm <= std::numeric_limits<double>::epsilon() ||
            trial_q_norm / std::max(
                trial_split_norm, std::numeric_limits<double>::min()) <=
                std::sqrt(std::numeric_limits<double>::epsilon())) {
            continue;
        }
        const double distance = std::abs(kinematics.omega_rad_s - target_omega);
        if (selected_index < 0 || distance < selected_distance) {
            selected_index = index;
            selected_kr = kr;
            selected_ki = ki;
            selected_omega = omega;
            selected_imaginary = imaginary;
            selected_distance = distance;
        }
    }
    if (selected_index < 0) {
        out_diagnostics->reason = "dense_oracle_no_positive_frequency_candidate";
        destroy();
        return false;
    }
    if (EPSGetEigenpair(
            oracle_eps,
            selected_index,
            &selected_kr,
            &selected_ki,
            eigenvector_real,
            eigenvector_imag) != 0) {
        return fail("dense_oracle_selected_eigenvector_query_failed");
    }
    std::vector<Complex> split_eigenvector;
    std::vector<Complex> q;
    if (!copy_native_floquet_eigenvector(
            eigenvector_real,
            eigenvector_imag,
            q_split_count,
            split_eigenvector) ||
        (q = physical_complex_vector_from_split(
             split_eigenvector,
             operator_view.q_complex_dof_count)).size() !=
            static_cast<std::size_t>(operator_view.q_complex_dof_count) ||
        VecCreateSeq(PETSC_COMM_SELF, q_split_count, &physical_q) != 0 ||
        !set_real_split_vector_from_complex(physical_q, q)) {
        return fail("dense_oracle_selected_mode_reconstruction_failed");
    }
    if (MatMult(direct_a_phiq, physical_q, rhs_phi) != 0 ||
        VecScale(rhs_phi, static_cast<PetscScalar>(-1.0)) != 0 ||
        KSPSolve(oracle_p_ksp, rhs_phi, phi_solution) != 0) {
        return fail("dense_oracle_selected_poisson_solve_failed");
    }
    KSPConvergedReason selected_poisson_reason = KSP_CONVERGED_ITERATING;
    if (KSPGetConvergedReason(oracle_p_ksp, &selected_poisson_reason) != 0 ||
        selected_poisson_reason < 0) {
        return fail("dense_oracle_selected_poisson_not_converged");
    }
    std::vector<Complex> phi;
    if (!read_real_split_complex_vector(
            phi_solution,
            operator_view.phi_dof_count,
            phi)) {
        return fail("dense_oracle_selected_phi_reconstruction_failed");
    }
    PetscReal eps_residual = 0.0;
    if (EPSComputeError(
            oracle_eps,
            selected_index,
            EPS_ERROR_ABSOLUTE,
            &eps_residual) != 0) {
        return fail("dense_oracle_selected_eps_residual_failed");
    }
    const double raw_lambda_real =
        -static_cast<double>(context->phase_sign) * selected_imaginary;
    const double raw_lambda_imag =
        static_cast<double>(context->phase_sign) * selected_omega;
    const double projected_lambda_imag = raw_lambda_imag;
    const double magnetic_raw = floquet_magnetic_residual(
        operator_view,
        q,
        phi,
        Complex(raw_lambda_real, raw_lambda_imag));
    const double magnetic_projected = floquet_magnetic_residual(
        operator_view,
        q,
        phi,
        Complex(0.0, projected_lambda_imag));
    const double potential = floquet_potential_residual(operator_view, q, phi);
    const ModeKinematics projected_kinematics = map_eigenvalue(
        {0.0, projected_lambda_imag},
        spectral_request.phase_convention);
    const double split_norm = complex_vector_norm(split_eigenvector);
    const double q_norm = complex_vector_norm(q);
    if (!std::isfinite(static_cast<double>(eps_residual)) ||
        !std::isfinite(magnetic_raw) ||
        !std::isfinite(magnetic_projected) ||
        !std::isfinite(potential) ||
        !std::isfinite(projected_kinematics.frequency_hz) ||
        !std::isfinite(split_norm) || !std::isfinite(q_norm) ||
        !(q_norm > std::numeric_limits<double>::epsilon())) {
        return fail("dense_oracle_nonfinite_or_null_physical_mode");
    }
    out_diagnostics->candidate_found = true;
    out_diagnostics->reason = "";
    out_diagnostics->status = "ok";
    out_diagnostics->eps_absolute_residual = static_cast<double>(eps_residual);
    out_diagnostics->rotated_omega_rad_s = selected_omega;
    out_diagnostics->rotated_imaginary_rad_s = selected_imaginary;
    out_diagnostics->frequency_hz = projected_kinematics.frequency_hz;
    out_diagnostics->frequency_distance_hz = selected_distance /
        (2.0 * std::acos(-1.0));
    out_diagnostics->raw_lambda_real_per_s = raw_lambda_real;
    out_diagnostics->raw_lambda_imag_rad_per_s = raw_lambda_imag;
    out_diagnostics->projected_lambda_real_per_s = 0.0;
    out_diagnostics->projected_lambda_imag_rad_per_s = projected_lambda_imag;
    out_diagnostics->magnetic_residual_raw = magnetic_raw;
    out_diagnostics->magnetic_residual_projected = magnetic_projected;
    out_diagnostics->potential_residual = potential;
    out_diagnostics->q_projection_ratio = q_norm /
        std::max(split_norm, std::numeric_limits<double>::min());
    destroy();
    return true;
}

#endif

} // namespace

bool certify_floquet_device_mode(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    std::vector<std::complex<double>> &q_reduced, std::vector<std::complex<double>> &phi_reduced,
    std::complex<double> lambda, double tolerance, FloquetDeviceModeCertificate &out)
{
    out = {};
#if FULLMAG_HAS_MFEM_STACK
    const auto *mass = operator_view.positive_tangent_mass;
    if (!complex_sparse_view_is_valid(mass) || mass->row_count != q_reduced.size() ||
        mass->column_count != q_reduced.size()) {
        return false;
    }
    const auto weighted = complex_csr_matvec(*mass, q_reduced);
    std::complex<double> norm_squared{};
    double term_scale = 0.0;
    for (std::size_t index = 0; index < q_reduced.size(); ++index) {
        const auto term = std::conj(q_reduced[index]) * weighted[index];
        norm_squared += term;
        term_scale += std::abs(term);
    }
    constexpr double roundoff = 64.0 * std::numeric_limits<double>::epsilon();
    if (!std::isfinite(norm_squared.real()) || norm_squared.real() <= 0.0 ||
        !std::isfinite(norm_squared.imag()) || !std::isfinite(term_scale) ||
        std::abs(norm_squared.imag()) > roundoff * term_scale) {
        return false;
    }
    const double norm = std::sqrt(norm_squared.real());
    for (auto &value : q_reduced) {
        value /= norm;
    }
    for (auto &value : phi_reduced) {
        value /= norm;
    }
    const auto certificate = certify_floquet_full_descriptor(
        operator_view, q_reduced, phi_reduced, lambda, tolerance, &out.cartesian_delta_m);
    if (!certificate.full_descriptor_certified) {
        return false;
    }
    out.magnetic_relative_residual = certificate.magnetic_relative_residual;
    out.potential_relative_residual = certificate.potential_relative_residual;
    out.scalar_phase_seam_relative_residual = certificate.scalar_phase_seam_relative_residual;
    out.tangent_frame_seam_relative_residual = certificate.tangent_frame_seam_relative_residual;
    out.cartesian_magnetic_seam_relative_residual = certificate.cartesian_magnetic_seam_relative_residual;
    out.equilibrium_pair_relative_residual = certificate.equilibrium_pair_relative_residual;
    return true;
#else
    (void)operator_view;
    (void)q_reduced;
    (void)phi_reduced;
    (void)lambda;
    (void)tolerance;
    return false;
#endif
}

FloquetPhiBackingStorageTestHarness *set_floquet_phi_backing_storage_test_harness(
    FloquetPhiBackingStorageTestHarness *harness) noexcept
{
    auto *previous = active_phi_backing_storage_test_harness;
    active_phi_backing_storage_test_harness = harness;
    return previous;
}

namespace detail {

FloquetModalCandidateFinalization finalize_certified_floquet_candidates(
    std::vector<CertifiedFloquetModalCandidate> candidates,
    std::uint64_t q_complex_dof_count,
    const PoissonAirboxSharedDomainComplexCsrMatrix *positive_tangent_mass,
    std::size_t requested_mode_count)
{
    FloquetModalCandidateFinalization result{};
    if (q_complex_dof_count == 0u ||
        q_complex_dof_count > std::numeric_limits<std::size_t>::max()) {
        result.failure_reason = "floquet_mass_overlap_parameters_invalid";
        return result;
    }
    if (positive_tangent_mass == nullptr) {
        result.failure_reason = "floquet_shared_domain_positive_tangent_mass_missing";
        return result;
    }
    if (!complex_sparse_view_is_valid(positive_tangent_mass) ||
        positive_tangent_mass->values.empty()) {
        result.failure_reason =
            "floquet_shared_domain_positive_tangent_mass_csr_is_invalid";
        return result;
    }
    if (positive_tangent_mass->row_count != q_complex_dof_count ||
        positive_tangent_mass->column_count != q_complex_dof_count) {
        result.failure_reason =
            "floquet_shared_domain_positive_tangent_mass_dimension_mismatch";
        return result;
    }
    if (!complex_sparse_view_is_hermitian(positive_tangent_mass)) {
        result.failure_reason =
            "floquet_shared_domain_positive_tangent_mass_not_hermitian";
        return result;
    }

    std::vector<ModalCandidate> metric_candidates;
    metric_candidates.reserve(candidates.size());
    for (std::size_t index = 0u; index < candidates.size(); ++index) {
        const CertifiedFloquetModalCandidate &candidate = candidates[index];
        if (index >= static_cast<std::size_t>(std::numeric_limits<int>::max()) ||
            !std::isfinite(candidate.target_distance) ||
            candidate.target_distance < 0.0) {
            result.failure_reason =
                "floquet_mass_overlap_candidate_invalid";
            return result;
        }
        ModalCandidate metric_candidate{};
        metric_candidate.frequency_hz = candidate.mode.frequency_hz;
        metric_candidate.relative_residual = candidate.mode.relative_residual;
        metric_candidate.source_index = static_cast<int>(index);
        metric_candidate.mode = candidate.mode.mode_vector;
        metric_candidates.push_back(std::move(metric_candidate));
    }

    const ModalDeduplicationResult mass_deduplication =
        deduplicate_modes_by_frequency_and_overlap_with_mass_action(
            metric_candidates,
            static_cast<std::size_t>(q_complex_dof_count),
            apply_positive_tangent_mass_action,
            positive_tangent_mass,
            kFloquetDedupFrequencyRelativeTolerance,
            kFloquetDedupFrequencyAbsoluteToleranceHz,
            kFloquetDedupOverlapThreshold);
    if (mass_deduplication.status != ModalDeduplicationStatus::success) {
        result.failure_reason =
            floquet_mass_deduplication_failure_reason(mass_deduplication.status);
        return result;
    }

    result.accepted_candidates.reserve(mass_deduplication.modes.size());
    for (const ModalCandidate &survivor : mass_deduplication.modes) {
        if (survivor.source_index < 0 ||
            static_cast<std::size_t>(survivor.source_index) >= candidates.size()) {
            result.accepted_candidates.clear();
            result.failure_reason = "floquet_mass_overlap_source_index_invalid";
            return result;
        }
        result.accepted_candidates.push_back(
            std::move(candidates[static_cast<std::size_t>(survivor.source_index)]));
    }

    // Deduplicate all already-certified candidates before target ranking or
    // the requested publication cap. Keep the original accepted mode attached
    // to its candidate so the comparison-only normalization cannot alter q,
    // phi, residual certificates, or eigenpair provenance.
    std::stable_sort(
        result.accepted_candidates.begin(),
        result.accepted_candidates.end(),
        [](const CertifiedFloquetModalCandidate &left,
           const CertifiedFloquetModalCandidate &right) {
            if (left.target_distance == right.target_distance) {
                return left.mode.frequency_hz < right.mode.frequency_hz;
            }
            return left.target_distance < right.target_distance;
        });
    const std::size_t accepted_limit = std::min<std::size_t>(
        result.accepted_candidates.size(),
        std::max<std::size_t>(1u, requested_mode_count));
    result.accepted_candidates.resize(accepted_limit);
    std::stable_sort(
        result.accepted_candidates.begin(),
        result.accepted_candidates.end(),
        [](const CertifiedFloquetModalCandidate &left,
           const CertifiedFloquetModalCandidate &right) {
            return left.mode.frequency_hz < right.mode.frequency_hz;
        });
    for (std::size_t index = 0u; index < result.accepted_candidates.size(); ++index) {
        result.accepted_candidates[index].mode.positive_frequency_pair_index =
            static_cast<int>(index);
    }
    result.success = true;
    result.failure_reason = nullptr;
    return result;
}

} // namespace detail

FloquetSharedDomainSparseModalSolveContext::FloquetSharedDomainSparseModalSolveContext() noexcept = default;

bool FloquetSharedDomainSparseModalSolveContext::close() noexcept
{
#if FULLMAG_FEM_WITH_SLEPC
    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    if (opaque == nullptr) {
        return true;
    }
    if (!destroy_opaque_floquet_window_context_locked(opaque)) {
        return false;
    }
    opaque = nullptr;
    return true;
#else
    opaque = nullptr;
    return true;
#endif
}

FloquetSharedDomainSparseModalSolveContext::
    ~FloquetSharedDomainSparseModalSolveContext() noexcept
{
    (void)close();
}

FloquetModalSolverAdmission admit_floquet_modal_request(
    const ModalEigenRequest &request,
    const SLEPcTinyGyrotropicModalEigenRequest &spectral_request) noexcept
{
    FloquetModalSolverAdmission admission{};
    if (!frequency_window_is_valid(spectral_request, &admission.frequency_window)) {
        admission.reason = "floquet_modal_requires_valid_frequency_window";
        return admission;
    }
    admission.dynamic_demag_k = request.operator_request.include_demag != 0;
    if (request.execution_target == ModalExecutionTarget::production_gpu) {
        admission.reason = "floquet_modal_gpu_lane_not_owned_by_cpu_solver";
        return admission;
    }
    if (request.operator_request.spin_wave_bc_kind == nullptr ||
        std::strcmp(request.operator_request.spin_wave_bc_kind, "floquet") != 0) {
        admission.reason = "floquet_modal_requires_floquet_boundary";
        return admission;
    }
    if (!floquet_k_payload_is_consistent(request)) {
        admission.reason = "floquet_modal_k_vector_payload_mismatch";
        return admission;
    }
    const floquet_k::Classification k_classification =
        request_floquet_k_classification(request);
    if (k_classification == floquet_k::Classification::invalid) {
        admission.reason = "floquet_modal_requires_finite_nonzero_three_vector";
        return admission;
    }
    if (k_classification == floquet_k::Classification::gamma) {
        admission.reason = "floquet_modal_requires_finite_nonzero_three_vector";
        return admission;
    }
    admission.nonzero_k = true;
    if (request.floquet_periodic_pair_count == 0u ||
        request.floquet_periodic_pairs == nullptr) {
        admission.reason = "floquet_modal_requires_periodic_pair_payload";
        return admission;
    }
    if (!has_floquet_payload_marker(request)) {
        admission.reason = "floquet_modal_requires_bloch_floquet_operator_payload";
        return admission;
    }
    if (request.operator_request.include_demag != 0) {
        if (request.dynamic_demag_k_tangent_matrix_row_major == nullptr ||
            request.dynamic_demag_k_tangent_matrix_value_count == 0u) {
            admission.reason = "floquet_modal_requires_dynamic_demag_k_payload";
            return admission;
        }
        if (!dense_matrix_payload_is_valid(
                request.dynamic_demag_k_tangent_matrix_row_major,
                request.dynamic_demag_k_tangent_matrix_value_count,
                spectral_request.tangent_dof_count)) {
            admission.reason =
                "floquet_modal_requires_finite_square_dynamic_demag_k_payload";
            return admission;
        }
    }
    if (spectral_request.tangent_dof_count <= 0 ||
        spectral_request.stiffness_matrix_row_major == nullptr ||
        spectral_request.gyrotropic_matrix_row_major == nullptr) {
        admission.reason = "floquet_modal_requires_realified_spectral_operator";
        return admission;
    }
    admission.accepted = true;
    admission.reason = "accepted_floquet_cpu_slepc";
    return admission;
}

FloquetModalSolverAdmission admit_floquet_modal_sparse_request(
    const ModalEigenRequest &request,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request) noexcept
{
    FloquetModalSolverAdmission admission{};
    if (!frequency_window_is_valid(spectral_request, &admission.frequency_window)) {
        admission.reason = "floquet_modal_requires_valid_frequency_window";
        return admission;
    }
    if (request.execution_target == ModalExecutionTarget::production_gpu) {
        admission.reason = "floquet_modal_gpu_lane_not_owned_by_cpu_solver";
        return admission;
    }
    if (request.operator_request.spin_wave_bc_kind == nullptr ||
        std::strcmp(request.operator_request.spin_wave_bc_kind, "floquet") != 0) {
        admission.reason = "floquet_modal_requires_floquet_boundary";
        return admission;
    }
    if (!floquet_k_payload_is_consistent(request)) {
        admission.reason = "floquet_modal_k_vector_payload_mismatch";
        return admission;
    }
    const floquet_k::Classification k_classification =
        request_floquet_k_classification(request);
    if (k_classification == floquet_k::Classification::invalid) {
        admission.reason = "floquet_modal_requires_finite_nonzero_three_vector";
        return admission;
    }
    if (k_classification == floquet_k::Classification::gamma) {
        admission.reason = "floquet_modal_requires_finite_nonzero_three_vector";
        return admission;
    }
    admission.nonzero_k = true;
    if (request.floquet_periodic_pair_count == 0u ||
        request.floquet_periodic_pairs == nullptr) {
        admission.reason = "floquet_modal_requires_periodic_pair_payload";
        return admission;
    }
    if (!has_floquet_payload_marker(request)) {
        admission.reason = "floquet_modal_requires_bloch_floquet_operator_payload";
        return admission;
    }
    if (request.operator_request.include_demag != 0) {
        admission.dynamic_demag_k = true;
        if (spectral_request.floquet_shared_domain_operator == nullptr) {
            admission.reason =
                "floquet_sparse_modal_requires_shared_domain_sparse_owner";
            return admission;
        }
    }
    if (spectral_request.tangent_dof_count <= 0) {
        admission.reason = "floquet_modal_requires_realified_sparse_operator";
        return admission;
    }
    if (spectral_request.floquet_shared_domain_operator != nullptr) {
        admission.reason = floquet_shared_operator_invalid_reason(
            spectral_request.floquet_shared_domain_operator,
            spectral_request.tangent_dof_count);
        if (admission.reason != nullptr) {
            return admission;
        }
    } else if (!sparse_view_is_valid(spectral_request.stiffness_csr) ||
               !sparse_view_is_valid(spectral_request.gyrotropic_csr) ||
               spectral_request.stiffness_csr.row_count !=
                   static_cast<std::uint64_t>(spectral_request.tangent_dof_count) ||
               spectral_request.gyrotropic_csr.row_count !=
                   static_cast<std::uint64_t>(spectral_request.tangent_dof_count)) {
            admission.reason = "floquet_modal_requires_realified_sparse_operator";
            return admission;
    }
    admission.accepted = true;
    admission.reason = "accepted_floquet_cpu_sparse_slepc";
    return admission;
}

SLEPcTinyGyrotropicModalEigenResult solve_floquet_modal_spectrum(
    const ModalEigenRequest &request,
    const SLEPcTinyGyrotropicModalEigenRequest &spectral_request) noexcept
{
    const FloquetModalSolverAdmission admission =
        admit_floquet_modal_request(request, spectral_request);
    if (!admission.accepted) {
        return validation_failure(admission.reason);
    }
    return solve_slepc_tiny_gyrotropic_modal_eigen(spectral_request);
}

SLEPcTinyGyrotropicModalEigenResult solve_floquet_modal_sparse_spectrum(
    const ModalEigenRequest &request,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request) noexcept
{
    const FloquetModalSolverAdmission admission =
        admit_floquet_modal_sparse_request(request, spectral_request);
    if (!admission.accepted) {
        return validation_failure(admission.reason);
    }
    if (spectral_request.floquet_shared_domain_operator != nullptr) {
        return solve_floquet_shared_domain_sparse_modal_spectrum(
            *spectral_request.floquet_shared_domain_operator,
            spectral_request);
    }
    return solve_slepc_sparse_gyrotropic_modal_eigen(spectral_request);
}

SLEPcTinyGyrotropicModalEigenResult
solve_floquet_shared_domain_sparse_modal_spectrum(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request) noexcept
{
    return solve_floquet_shared_domain_sparse_modal_spectrum_reusing_context(
        operator_view,
        spectral_request,
        nullptr);
}

SLEPcTinyGyrotropicModalEigenResult
solve_floquet_shared_domain_sparse_modal_spectrum_reusing_context(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request,
    FloquetSharedDomainSparseModalSolveContext *reuse_context) noexcept
{
    SLEPcTinyGyrotropicModalEigenResult result{};
    // Seed the opt-in diagnostic before any shared-operator validation or
    // PETSc/SLEPc setup. Every early return must distinguish an enabled but
    // unreachable probe from the environment-disabled null field.
    initialize_floquet_schur_action_diagnostic(&result);
    result.solver_adapter = "floquet_airbox_cpu_schur_slepc";
    result.eps_type = "krylovschur";
    result.problem_type = "gnhep";
    result.spectral_transform = "shift_invert";
    result.which_eigenpairs = "target_magnitude";
    result.ksp_type = "gmres";
    result.ksp_orthogonalization = "classical_gram_schmidt_refine_always";
    result.ksp_breakdown_tolerance =
        static_cast<double>(kFloquetShiftedGmresBreakdownTolerance);
    result.pc_type = "lu";
    result.factorization_package = "petsc_default_lu";
    result.factorization_shift_policy = "pending_preconditioner_norm";
    result.poisson_ksp_type = "preonly";
    result.poisson_pc_type = "lu";
#if FULLMAG_FEM_WITH_SLEPC
    result.poisson_factorization_package = kModalPoissonLuPackage;
#else
    result.poisson_factorization_package = "petsc_default_lu";
#endif
    result.poisson_factorization_shift_policy = "MAT_SHIFT_NONE";
    result.poisson_iteration_semantics =
        "preonly_factorization_no_iterative_convergence";
    result.nullspace_policy = "nonzero_k_invertible_poisson";
    result.unsupported_reason = "";
    const double not_measured = std::numeric_limits<double>::quiet_NaN();
    result.ksp_final_residual = not_measured;
    result.max_candidate_relative_residual = not_measured;
    result.eps_normalized_absolute_tolerance = not_measured;
    result.max_eps_normalized_absolute_residual = not_measured;
    result.max_floquet_magnetic_relative_residual = not_measured;
    result.max_floquet_potential_relative_residual = not_measured;

    const int advertised_dimension = spectral_request.tangent_dof_count;
    const char *operator_invalid_reason =
        floquet_shared_operator_invalid_reason(&operator_view, advertised_dimension);
    if (operator_invalid_reason != nullptr) {
        result.status = "validation_error";
        result.unsupported_reason = operator_invalid_reason;
        return result;
    }

#if !FULLMAG_FEM_WITH_SLEPC
    (void)operator_view;
    (void)spectral_request;
    result.unsupported_reason = "slepc_not_available";
    return result;
#elif defined(PETSC_USE_COMPLEX)
    (void)operator_view;
    (void)spectral_request;
    result.unsupported_reason = "floquet_shared_domain_requires_real_petsc_split";
    return result;
#else
    if (spectral_request.cancel_requested != nullptr &&
        spectral_request.cancel_requested(spectral_request.cancel_user_data) != 0) {
        result.status = "cancelled";
        result.unsupported_reason = "user_cancelled";
        result.eps_cancellation_observed = true;
        return result;
    }
    std::unique_ptr<NativeFloquetEpsCancellationContext> cancellation_context_owner(
        new (std::nothrow) NativeFloquetEpsCancellationContext{});
    if (cancellation_context_owner == nullptr) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_eps_cancellation_context_allocation_failed";
        return result;
    }
    cancellation_context_owner->user_data = spectral_request.cancel_user_data;
    cancellation_context_owner->cancel_requested = spectral_request.cancel_requested;
    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    // Exact augmented shift-invert factorizations (note 0830).  Declared after
    // the PETSc lock so they are destroyed while it is still held.  An EPS can
    // reference the PCSHELL context, so these are released (leaked) together
    // with any EPS whose cleanup is unsafe.
    std::vector<std::unique_ptr<AugmentedShiftSolver, AugmentedShiftSolverDeleter>>
        augmented_shift_owners;
    PetscReal augmented_shift_target = 0.0;
    ReusableFloquetWindowState *state = nullptr;
    const auto release_augmented_shift_owners = [&]() noexcept {
        for (auto &owner : augmented_shift_owners) {
            static_cast<void>(owner.release());
        }
        if (state != nullptr && state->reusable_augmented_shift != nullptr) {
            static_cast<void>(state->reusable_augmented_shift.release());
            state->reusable_augmented_shift_target =
                std::numeric_limits<double>::quiet_NaN();
            state->reusable_augmented_shift_scale = 0.0;
        }
    };

    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        result.status = "solve_error";
        result.unsupported_reason = "petsc_runtime_unsafe";
        return result;
    }

    PetscBool petsc_finalized = PETSC_FALSE;
    if (PetscFinalized(&petsc_finalized) != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "petsc_finalization_query_failed";
        return result;
    }
    if (petsc_finalized == PETSC_TRUE) {
        result.status = "solve_error";
        result.unsupported_reason = "petsc_runtime_finalized";
        return result;
    }
    PetscBool slepc_initialized = PETSC_FALSE;
    if (SlepcInitialized(&slepc_initialized) != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "slepc_initialization_query_failed";
        return result;
    }
    if (!slepc_initialized && SlepcInitializeNoArguments() != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "slepc_initialization_failed";
        return result;
    }

    const bool borrowed_reuse_state = reuse_context != nullptr;
    ReusableFloquetWindowStateOwner local_state_owner;
    const auto clear_accepted_payload = [&]() noexcept {
        result.accepted_modes.clear();
        result.accepted_mode_count = 0;
        result.converged_eigenpair_count = 0;
        result.selected_eigenpair_index = -1;
        result.positive_frequency_candidate_count = 0;
        result.frequency_window_candidate_count = 0;
        const double unavailable = std::numeric_limits<double>::quiet_NaN();
        result.lambda_real = unavailable;
        result.lambda_imag = unavailable;
        result.frequency_hz = unavailable;
        result.relative_residual = unavailable;
        result.max_relative_residual = unavailable;
        result.max_candidate_relative_residual = unavailable;
        result.eps_normalized_absolute_tolerance = unavailable;
        result.max_eps_normalized_absolute_residual = unavailable;
        result.max_floquet_magnetic_relative_residual = unavailable;
        result.max_floquet_potential_relative_residual = unavailable;
        result.worst_candidate_frequency_hz = unavailable;
        result.worst_candidate_eps_normalized_absolute_residual = unavailable;
        result.worst_candidate_floquet_magnetic_relative_residual = unavailable;
        result.worst_candidate_floquet_potential_relative_residual = unavailable;
        result.worst_candidate_unprojected_magnetic_relative_residual = unavailable;
        result.worst_candidate_rotated_imaginary_rad_s = unavailable;
        result.worst_candidate_q_projection_ratio = unavailable;
        result.min_candidate_frequency_hz = unavailable;
        result.max_candidate_frequency_hz = unavailable;
    };
    const auto close_local_state_before_return = [&]() noexcept {
        if (!local_state_owner) {
            return;
        }
        if (destroy_opaque_floquet_window_context_locked(local_state_owner.get())) {
            (void)local_state_owner.release();
            return;
        }
        const bool prior_hard_failure = result.slepc_graph_quarantined ||
            (result.status != nullptr &&
             (std::strcmp(result.status, "solve_error") == 0 ||
              std::strcmp(result.status, "validation_error") == 0 ||
              std::strcmp(result.status, "cancelled") == 0));
        result.ok = false;
        if (!prior_hard_failure) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_context_cleanup_failed";
        }
        result.slepc_graph_quarantined = true;
        clear_accepted_payload();
    };
    if (!borrowed_reuse_state) {
        local_state_owner.reset(new (std::nothrow) ReusableFloquetWindowState{});
        if (!local_state_owner) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_local_state_allocation_failed";
            close_local_state_before_return();
            return result;
        }
        state = local_state_owner.get();
    }
    const int requested_phase_sign = spectral_request.phase_convention ==
        FrequencyDomainPhaseConvention::exp_i_omega_t ? 1 : -1;
    const auto reuse_text_matches = [](const char *left, const char *right) noexcept {
        if (left == nullptr || right == nullptr) {
            return left == right;
        }
        return std::strcmp(left, right) == 0;
    };
    if (reuse_context != nullptr) {
        if (reuse_context->opaque == nullptr) {
            auto *created = new (std::nothrow) ReusableFloquetWindowState{};
            if (created == nullptr) {
                result.status = "solve_error";
                result.unsupported_reason = "floquet_reuse_context_allocation_failed";
                close_local_state_before_return();
                return result;
            }
            // The graph outlives this solver lease; keep finalization fenced
            // until its public context owner is destroyed.
            fullmag::fem::runtime::register_petsc_slepc_live_cpu_graph_locked();
            created->live_cpu_graph_registered = true;
            reuse_context->opaque = created;
        }
        state = static_cast<ReusableFloquetWindowState *>(reuse_context->opaque);
        if (state->invalidated) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_reuse_context_invalidated";
            close_local_state_before_return();
            return result;
        }
        if (state->initialized &&
            (state->operator_identity != &operator_view ||
             state->phase_sign != requested_phase_sign ||
             state->context.q_complex_count != static_cast<PetscInt>(
                 operator_view.q_complex_dof_count) ||
             state->context.q_split_count != static_cast<PetscInt>(
                 2u * operator_view.q_complex_dof_count) ||
             state->context.phi_split_count != static_cast<PetscInt>(
                 2u * operator_view.phi_dof_count) ||
             !reuse_text_matches(state->boundary_kind, operator_view.boundary_kind) ||
             !reuse_text_matches(state->gauge_policy, operator_view.gauge_policy) ||
             state->k_rad_per_m != operator_view.k_rad_per_m ||
             state->mu0_T_m_A != operator_view.mu0_T_m_A ||
             state->residual_tolerance != spectral_request.residual_tolerance ||
             state->max_linear_iterations != spectral_request.max_linear_iterations)) {
            result.status = "validation_error";
            result.unsupported_reason = "floquet_reuse_context_mismatch";
            close_local_state_before_return();
            return result;
        }
    }
    NativeFloquetMatShellContext &context = state->context;
    Mat &shell = state->shell;
    Mat &gyrotropic = state->gyrotropic;
    // Error text belongs to one attempt; a later subwindow must not inherit a
    // diagnostic from a previous shift that reused the same MatShell.
    context.error_message[0] = '\0';
    Mat shifted_preconditioner = nullptr;
    bool exact_schur_preconditioner_materialized = false;
    EPS eps = nullptr;
    bool eps_cleanup_is_safe = true;
    Vec xr = nullptr;
    Vec xi = nullptr;
    LastFloquetShiftedSolveSnapshot last_shifted_solve{};
    std::unique_ptr<detail::FloquetShiftedKspTrueConvergenceContext>
        shifted_ksp_true_convergence_context{};
    // Borrowed from the outer PCSHELL. Its retained inner reference keeps the
    // configured GMRES, monitor and convergence callback alive after STSetKSP.
    detail::FloquetShiftedKspCertifiedRecoveryContext *certified_recovery = nullptr;
    KSP certified_transport_ksp = nullptr; // Owns the construction reference.
    bool shifted_ksp_true_convergence_test_registration_attempted = false;
    const auto quarantine_cleanup_failure = [&](const char *reason) noexcept {
        const bool primary_failure = result.status != nullptr &&
            (std::strcmp(result.status, "solve_error") == 0 ||
             std::strcmp(result.status, "validation_error") == 0 ||
             std::strcmp(result.status, "cancelled") == 0);
        result.ok = false;
        if (!primary_failure) {
            result.status = "solve_error";
            result.unsupported_reason = reason;
        }
        result.slepc_graph_quarantined = true;
        state->invalidated = true;
        state->eps_lifetime_unsafe = true;
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        clear_accepted_payload();
        if (shifted_ksp_true_convergence_context != nullptr) {
            (void)shifted_ksp_true_convergence_context.release();
        }
        (void)cancellation_context_owner.release();
        release_augmented_shift_owners();
        (void)local_state_owner.release();
    };
    auto destroy_all = [&]() noexcept {
        bool cleanup_succeeded = eps_cleanup_is_safe;
        PetscErrorCode eps_destroy_error = 0;
        if (eps != nullptr && eps_cleanup_is_safe) {
            eps_destroy_error = EPSDestroy(&eps);
            cleanup_succeeded = cleanup_succeeded && eps_destroy_error == 0;
        }
        // A live or unsafe EPS may still reference its callbacks, shifted
        // preconditioner, and the reusable operator graph. Retain the entire
        // reachable state and fail closed instead of freeing callback owners
        // or allowing a later EPSCreate to overwrite this handle.
        if (eps != nullptr) {
            const bool diagnostic_cleanup_failed =
                shifted_ksp_true_convergence_context != nullptr &&
                shifted_ksp_true_convergence_context->
                    candidate_operator_diagnostic_cleanup_failed;
            quarantine_cleanup_failure(
                diagnostic_cleanup_failed
                    ? "floquet_diagnostic_cleanup_failed"
                    : "floquet_eps_cleanup_failed");
            return false;
        }
        if (eps_destroy_error != PETSC_SUCCESS) {
            const bool diagnostic_cleanup_failed =
                shifted_ksp_true_convergence_context != nullptr &&
                shifted_ksp_true_convergence_context->
                    candidate_operator_diagnostic_cleanup_failed;
            quarantine_cleanup_failure(
                diagnostic_cleanup_failed
                    ? "floquet_diagnostic_cleanup_failed"
                    : "floquet_eps_cleanup_failed");
            return false;
        }
        if (certified_transport_ksp != nullptr) {
            const PetscErrorCode transport_destroy_error =
                KSPDestroy(&certified_transport_ksp);
            if (transport_destroy_error != PETSC_SUCCESS ||
                certified_transport_ksp != nullptr) {
                quarantine_cleanup_failure("floquet_certified_transport_cleanup_failed");
                return false;
            }
        }
        certified_recovery = nullptr;
        if (shifted_ksp_true_convergence_context != nullptr) {
            if (!eps_cleanup_is_safe &&
                shifted_ksp_true_convergence_test_registration_attempted) {
                (void)shifted_ksp_true_convergence_context.release();
            } else {
                const PetscErrorCode clear_error =
                    detail::clear_floquet_shifted_ksp_true_convergence_context(
                        shifted_ksp_true_convergence_context.get());
                if (clear_error != PETSC_SUCCESS) {
                    const bool diagnostic_cleanup_failed =
                        shifted_ksp_true_convergence_context->
                            candidate_operator_diagnostic_cleanup_failed;
                    quarantine_cleanup_failure(
                        diagnostic_cleanup_failed
                            ? "floquet_diagnostic_cleanup_failed"
                            : "floquet_eps_cleanup_failed");
                    return false;
                }
                cleanup_succeeded = cleanup_succeeded && clear_error == 0;
            }
        }
        if (!eps_cleanup_is_safe) {
            (void)cancellation_context_owner.release();
            release_augmented_shift_owners();
        }
        if (last_shifted_solve.rhs != nullptr) {
            const PetscErrorCode error = VecDestroy(&last_shifted_solve.rhs);
            cleanup_succeeded = cleanup_succeeded && error == 0 &&
                last_shifted_solve.rhs == nullptr;
        }
        if (last_shifted_solve.solution != nullptr) {
            const PetscErrorCode error = VecDestroy(&last_shifted_solve.solution);
            cleanup_succeeded = cleanup_succeeded && error == 0 &&
                last_shifted_solve.solution == nullptr;
        }
        if (last_shifted_solve.true_residual != nullptr) {
            const PetscErrorCode error =
                VecDestroy(&last_shifted_solve.true_residual);
            cleanup_succeeded = cleanup_succeeded && error == 0 &&
                last_shifted_solve.true_residual == nullptr;
        }
        if (xr != nullptr) {
            const PetscErrorCode error = VecDestroy(&xr);
            cleanup_succeeded = cleanup_succeeded && error == 0 && xr == nullptr;
        }
        if (xi != nullptr) {
            const PetscErrorCode error = VecDestroy(&xi);
            cleanup_succeeded = cleanup_succeeded && error == 0 && xi == nullptr;
        }
        if (last_shifted_solve.shifted_operator != nullptr) {
            const PetscErrorCode error =
                MatDestroy(&last_shifted_solve.shifted_operator);
            cleanup_succeeded = cleanup_succeeded && error == 0 &&
                last_shifted_solve.shifted_operator == nullptr;
        }
        if (shifted_preconditioner != nullptr) {
            const PetscErrorCode error = MatDestroy(&shifted_preconditioner);
            cleanup_succeeded = cleanup_succeeded && error == 0 &&
                shifted_preconditioner == nullptr;
        }
        if (!cleanup_succeeded) {
            state->invalidated = true;
            state->eps_lifetime_unsafe = true;
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            const bool already_solve_error = result.status != nullptr &&
                std::strcmp(result.status, "solve_error") == 0;
            result.ok = false;
            result.status = "solve_error";
            if (!already_solve_error) {
                result.unsupported_reason = "floquet_eps_cleanup_failed";
            }
        }
        // Heap-owned nonreuse state is released by local_state_owner.  A
        // borrowed window state belongs to FloquetSharedDomainSparseModal-
        // SolveContext and remains available for the next subwindow.
        return detail::floquet_eps_cleanup_allows_refill(
            cleanup_succeeded && eps_destroy_error == 0,
            eps != nullptr);
    };

    // These setup failures precede EPSCreate. If the retained operator graph
    // cannot be destroyed safely, do not issue further PETSc destroys here.
    auto cleanup_failed_initial_context = [&]() noexcept {
        if (destroy_reusable_floquet_window_state_locked(state)) {
            (void)destroy_all();
        }
    };

    const PetscReal target_shift = static_cast<PetscReal>(
        omega_rad_s_from_frequency_hz(
            std::max(0.0, spectral_request.target_frequency_hz)));
    // Both fresh Poisson setup and every shifted solve use the request policy.
    // Bound the unspecified default to 1000 linear iterations (rather than
    // PETSC_DEFAULT = 10000) so a fallback solve cannot stall indefinitely.
    constexpr PetscInt kFloquetDefaultMaxLinearIterations = 1000;
    const PetscInt requested_linear_iterations =
        spectral_request.max_linear_iterations > 0
            ? static_cast<PetscInt>(spectral_request.max_linear_iterations)
            : kFloquetDefaultMaxLinearIterations;
    if (!state->initialized) {
        context.phase_sign = requested_phase_sign;
        context.q_complex_count = static_cast<PetscInt>(
            operator_view.q_complex_dof_count);
        context.q_split_count = static_cast<PetscInt>(
            2u * operator_view.q_complex_dof_count);
        context.phi_split_count = static_cast<PetscInt>(
            2u * operator_view.phi_dof_count);
        if (!create_real_split_matrix(*operator_view.a_qq, &context.a_qq) ||
            !create_real_split_matrix(
                *operator_view.a_qq,
                &context.rotated_a_qq,
                context.phase_sign) ||
            !create_real_split_matrix(*operator_view.a_qphi, &context.a_qphi) ||
            !create_real_split_matrix(*operator_view.a_phiq, &context.a_phiq) ||
            !create_real_split_matrix(*operator_view.p, &context.p) ||
            !create_real_split_matrix(*operator_view.b_qq, &gyrotropic) ||
            MatDuplicate(context.a_qq, MAT_COPY_VALUES, &state->raw_a_qq) != 0 ||
            MatDuplicate(context.rotated_a_qq, MAT_COPY_VALUES, &state->raw_rotated_a_qq) != 0 ||
            MatDuplicate(context.a_qphi, MAT_COPY_VALUES, &state->raw_a_qphi) != 0 ||
            MatDuplicate(gyrotropic, MAT_COPY_VALUES, &state->raw_gyrotropic) != 0) {
            result.status = "solve_error";
            result.unsupported_reason =
                "petsc_floquet_sparse_matrix_creation_failed";
            cleanup_failed_initial_context();
            close_local_state_before_return();
            return result;
        }
        if (KSPCreate(PETSC_COMM_SELF, &context.p_ksp) != 0 ||
            KSPSetOperators(context.p_ksp, context.p, context.p) != 0 ||
            KSPSetType(context.p_ksp, KSPPREONLY) != 0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_poisson_ksp_creation_failed";
            cleanup_failed_initial_context();
            close_local_state_before_return();
            return result;
        }
        const PetscReal poisson_ksp_rtol = std::max(
        static_cast<PetscReal>(1.0e-13),
        std::min(
            static_cast<PetscReal>(1.0e-10),
            static_cast<PetscReal>(1.0e-3 * std::max(
                spectral_request.residual_tolerance,
                1.0e-10))));
        // Keep both KSP layers explicit.  PETSC_DEFAULT is part of the selected
        // PETSc policy here; query the resolved value below instead of reporting
        // a guessed zero or introducing a hidden absolute-tolerance constant.
        PC poisson_pc = nullptr;
        // This preonly LU computes P(k)^-1 inside the physical Schur operator.
        // A factorization shift would change that inverse, so an unusable P(k)
        // must fail closed instead of regularizing the physical Poisson block.
        // MUMPS (when available) pivots and applies no shift either.
        if (KSPGetPC(context.p_ksp, &poisson_pc) != 0 ||
        configure_modal_poisson_lu(poisson_pc, MAT_SHIFT_NONE) != 0 ||
        KSPSetTolerances(
            context.p_ksp,
            poisson_ksp_rtol,
            PETSC_DEFAULT,
            PETSC_DEFAULT,
            requested_linear_iterations) != 0 ||
        KSPSetErrorIfNotConverged(context.p_ksp, PETSC_TRUE) != 0 ||
        KSPSetUp(context.p_ksp) != 0 ||
        !create_floquet_phi_vectors(&context) ||
        VecCreateSeq(PETSC_COMM_SELF, context.q_split_count, &context.feedback) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, context.q_split_count, &context.q_physical_real) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, context.q_split_count, &context.q_physical_imag) != 0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_poisson_ksp_setup_failed";
            cleanup_failed_initial_context();
            close_local_state_before_return();
            return result;
        }
        PetscReal poisson_actual_rtol = 0.0;
        PetscReal poisson_actual_atol = 0.0;
        PetscReal poisson_actual_dtol = 0.0;
        PetscInt poisson_actual_max_iterations = 0;
        if (KSPGetTolerances(
            context.p_ksp,
            &poisson_actual_rtol,
            &poisson_actual_atol,
            &poisson_actual_dtol,
            &poisson_actual_max_iterations) != 0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_poisson_ksp_tolerance_query_failed";
            cleanup_failed_initial_context();
            close_local_state_before_return();
            return result;
        }
        (void)poisson_actual_dtol;
        state->poisson_ksp_rtol = static_cast<double>(poisson_actual_rtol);
        state->poisson_ksp_atol = static_cast<double>(poisson_actual_atol);
        state->poisson_ksp_max_iterations = poisson_actual_max_iterations > 0
            ? static_cast<int>(poisson_actual_max_iterations)
            : 0;
        result.poisson_ksp_rtol = state->poisson_ksp_rtol;
        result.poisson_ksp_atol = state->poisson_ksp_atol;
        result.poisson_ksp_max_iterations = state->poisson_ksp_max_iterations;
        if (operator_view.uniform_transverse_probe_q_y != nullptr ||
        operator_view.uniform_transverse_probe_q_z != nullptr) {
            if (!run_floquet_demag_operator_probe(
                &context,
                operator_view,
                &state->demag_probe)) {
                result.status = "solve_error";
                result.unsupported_reason = "floquet_dynamic_demag_operator_probe_failed";
                cleanup_failed_initial_context();
                close_local_state_before_return();
                return result;
            }
            state->demag_probe_completed = true;
            result.dynamic_demag_operator_probe = state->demag_probe;
        }
        if (MatCreateShell(
            PETSC_COMM_SELF,
            context.q_split_count,
            context.q_split_count,
            context.q_split_count,
            context.q_split_count,
            &context,
            &shell) != 0 ||
        MatShellSetOperation(
            shell,
            MATOP_MULT,
            reinterpret_cast<void (*)(void)>(native_floquet_matmult)) != 0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_matshell_creation_failed";
            cleanup_failed_initial_context();
            close_local_state_before_return();
            return result;
        }
        state->operator_identity = &operator_view;
        state->boundary_kind = operator_view.boundary_kind;
        state->gauge_policy = operator_view.gauge_policy;
        state->k_rad_per_m = operator_view.k_rad_per_m;
        state->mu0_T_m_A = operator_view.mu0_T_m_A;
        state->phase_sign = requested_phase_sign;
        state->residual_tolerance = spectral_request.residual_tolerance;
        state->max_linear_iterations = spectral_request.max_linear_iterations;
        state->applied_normalization_scale = 1.0;
        state->initialized = true;
    }
    if (state->demag_probe_completed) {
        result.dynamic_demag_operator_probe = state->demag_probe;
    }
    result.poisson_ksp_rtol = state->poisson_ksp_rtol;
    result.poisson_ksp_atol = state->poisson_ksp_atol;
    result.poisson_ksp_max_iterations = state->poisson_ksp_max_iterations;
    if (!normalize_native_floquet_pencil(
            &context,
            gyrotropic,
            state->raw_a_qq,
            state->raw_rotated_a_qq,
            state->raw_a_qphi,
            state->raw_gyrotropic,
            target_shift,
            &result.operator_normalization_scale)) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_operator_normalization_failed";
        // MatScale can fail after modifying only a prefix of the pencil.  The
        // borrowed context must therefore be discarded rather than reused
        // with matrices whose relative scale is no longer known.
        cleanup_failed_initial_context();
        close_local_state_before_return();
        return result;
    }
    state->applied_normalization_scale = result.operator_normalization_scale;
    if (floquet_dense_oracle_requested()) {
        // C2 is explicitly diagnostic.  Its failure must never change the
        // production Schur/Krylov path or introduce a fallback solver.
        (void)run_floquet_dense_original_oracle(
            &context,
            shell,
            operator_view,
            spectral_request,
            result.operator_normalization_scale,
            &result.floquet_dense_oracle);
    }
    const PetscInt split_dimension = context.q_split_count;
    const PetscInt initial_nev_cap = std::max<PetscInt>(1, split_dimension - 1);
    const PetscInt requested_mode_count = std::max<PetscInt>(
        1, static_cast<PetscInt>(spectral_request.requested_mode_count));
    const PetscInt initial_nev = requested_mode_count > initial_nev_cap / 2
        ? initial_nev_cap
        : static_cast<PetscInt>(2 * requested_mode_count);
    // The default Krylov subspace can be too narrow for the clustered
    // interior spectrum produced by the Floquet Schur pencil. Use a bounded
    // 32-vector floor for the current small-mode path, while preserving the
    // usual >= 2*nev relation and never exceeding the operator dimension.
    // This is a solver-convergence experiment; original-pencil residual gates
    // remain unchanged and decide physical acceptance.
    const PetscInt doubled_nev = initial_nev > split_dimension / 2
        ? split_dimension
        : static_cast<PetscInt>(2 * initial_nev);
    const PetscInt ncv = std::min<PetscInt>(
        split_dimension, std::max<PetscInt>(32, doubled_nev));
    const PetscInt legal_nev_cap = std::min<PetscInt>(
        initial_nev_cap,
        std::max<PetscInt>(1, ncv - 1));
    PetscInt current_nev = initial_nev;
    PetscInt initial_mpd = PETSC_DEFAULT;
    PetscInt total_outer_iteration_budget = 0;
    PetscInt cumulative_outer_iterations = 0;
    result.eps_initial_nev = static_cast<int>(std::min<PetscInt>(
        initial_nev,
        static_cast<PetscInt>(std::numeric_limits<int>::max())));
    ST spectral_transform = nullptr;
    KSP shifted_ksp = nullptr;
    PC shifted_pc = nullptr;
    const PetscReal eigen_tolerance = static_cast<PetscReal>(
        spectral_request.residual_tolerance > 0.0
            ? spectral_request.residual_tolerance
            : 1.0e-10);
    // The generalized pencil has been normalized by its global operator
    // scale, while the physical acceptance gate uses a per-mode backward
    // residual formed from the magnetic and demag blocks. Those scales can
    // differ substantially when airbox modes dominate the global norm. Use a
    // conservative 1e-3 safety factor for EPS's absolute true-residual
    // prefilter; the independent original-block residual below remains the
    // only physical acceptance gate. EPS_ERROR_RELATIVE divides by |lambda|
    // and is not a dimensionless residual for this SI-valued pencil.
    const PetscReal default_eps_absolute_tolerance = std::max(
        static_cast<PetscReal>(100.0 * PETSC_MACHINE_EPSILON),
        static_cast<PetscReal>(kFloquetEpsTrueResidualSafetyFactor) *
            eigen_tolerance);
    const PetscReal default_shifted_ksp_tolerance = std::max(
        static_cast<PetscReal>(1.0e-11),
        std::min(static_cast<PetscReal>(1.0e-8),
                 static_cast<PetscReal>(1.0e-3 * eigen_tolerance)));
    const ModalKrylovTuning default_tuning{
        static_cast<double>(default_eps_absolute_tolerance),
        static_cast<double>(default_shifted_ksp_tolerance),
        static_cast<int>(kFloquetShiftedGmresDefaultRestart),
        "gmres"};
    ModalKrylovTuning resolved_tuning{};
    if (!resolve_modal_krylov_tuning(default_tuning, true, &resolved_tuning)) {
        result.status = "validation_error";
        result.unsupported_reason = "floquet_diagnostic_ksp_option_invalid";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    const PetscReal eps_absolute_tolerance =
        static_cast<PetscReal>(resolved_tuning.eps_prefilter_abs);
    const PetscReal shifted_ksp_tolerance =
        static_cast<PetscReal>(resolved_tuning.shifted_ksp_rtol);
    const bool shifted_ksp_type_override_requested =
        std::getenv("FULLMAG_MODAL_SHIFTED_KSP_TYPE") != nullptr ||
        std::getenv("FULLMAG_FLOQUET_SHIFTED_KSP_TYPE") != nullptr;
    const char *base_shifted_ksp_type = resolved_tuning.shifted_ksp_type;
    const PetscInt requested_gmres_restart =
        static_cast<PetscInt>(resolved_tuning.gmres_restart);
    const auto set_ksp_type_diagnostics = [&](const char *ksp_type) {
        result.ksp_type = ksp_type;
        result.ksp_breakdown_tolerance = std::strcmp(ksp_type, KSPGMRES) == 0
            ? static_cast<double>(kFloquetShiftedGmresBreakdownTolerance)
            : std::numeric_limits<double>::quiet_NaN();
    };
    set_ksp_type_diagnostics(base_shifted_ksp_type);
    result.eps_normalized_absolute_tolerance =
        static_cast<double>(eps_absolute_tolerance);
    const PetscInt configured_max_outer = spectral_request.max_outer_iterations > 0
        ? static_cast<PetscInt>(spectral_request.max_outer_iterations)
        : PETSC_DEFAULT;
    // Recreate EPS/ST/KSP on each attempt while retaining the normalized
    // operator and Poisson context; every retry keeps the initial NCV/MPD.
    for (;;) {
        // A refill attempt may follow one that activated the augmented owner.
        // Reset diagnostics before any early return, then select the actual
        // KSP once the current attempt's owner is resolved below.
        set_ksp_type_diagnostics(base_shifted_ksp_type);
        result.pc_type = "lu";
        result.factorization_package = "petsc_default_lu";
        if (cancellation_context_owner->cancel_requested != nullptr &&
            cancellation_context_owner->cancel_requested(
                cancellation_context_owner->user_data) != 0) {
            result.status = "cancelled";
            result.unsupported_reason = "user_cancelled";
            result.eps_cancellation_observed = true;
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        ++result.eps_attempt_count;
        result.shifted_ksp_failure_probe = {};
        result.shifted_ksp_failure_probe.eps_attempt_number =
            result.eps_attempt_count;
        auto &candidate_diagnostic =
            result.shifted_ksp_failure_probe.candidate_operator_diagnostic;
        candidate_diagnostic.requested =
            floquet_candidate_operator_diagnostic_requested();
        candidate_diagnostic.status = candidate_diagnostic.requested
            ? "unavailable"
            : "disabled";
        candidate_diagnostic.reason = candidate_diagnostic.requested
            ? "candidate_diagnostic_not_reached"
            : "";
        candidate_diagnostic.preconditioner_normalization_scale =
            std::numeric_limits<double>::quiet_NaN();
        eps_cleanup_is_safe = true;
        context.error_message[0] = '\0';
        exact_schur_preconditioner_materialized = false;
        spectral_transform = nullptr;
        shifted_ksp = nullptr;
        shifted_pc = nullptr;
        certified_recovery = nullptr;
        certified_transport_ksp = nullptr;
        result.shifted_ksp_certified_recovery = {};
        last_shifted_solve = {};
        last_shifted_solve.live_pclu_configuration_during_ksp_monitor.requested =
            candidate_diagnostic.requested;
        last_shifted_solve.live_pclu_configuration_during_ksp_monitor.
            eps_attempt_number_available = result.eps_attempt_count > 0;
        last_shifted_solve.live_pclu_configuration_during_ksp_monitor.
            eps_attempt_number = result.eps_attempt_count;
        result.live_pclu_configuration_during_ksp_monitor =
            last_shifted_solve.live_pclu_configuration_during_ksp_monitor;
        shifted_ksp_true_convergence_context.reset();
        shifted_ksp_true_convergence_test_registration_attempted = false;
        if (EPSCreate(PETSC_COMM_SELF, &eps) != 0 ||
            EPSSetOperators(eps, shell, gyrotropic) != 0 ||
            EPSSetProblemType(eps, EPS_GNHEP) != 0 ||
            EPSSetType(eps, EPSKRYLOVSCHUR) != 0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_slepc_configuration_failed";
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        const PetscInt attempt_max_outer = result.eps_attempt_count == 1
            ? configured_max_outer
            : total_outer_iteration_budget - cumulative_outer_iterations;
        if (result.eps_attempt_count > 1 && attempt_max_outer <= 0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_slepc_configuration_failed";
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        result.shifted_ksp_failure_probe.eps_nev_argument =
            static_cast<std::int64_t>(current_nev);
        result.shifted_ksp_failure_probe.eps_ncv_argument =
            static_cast<std::int64_t>(ncv);
        result.shifted_ksp_failure_probe.eps_dimension_arguments_available = true;
        if (EPSSetDimensions(
                eps,
                current_nev,
                ncv,
                result.eps_attempt_count == 1 ? PETSC_DEFAULT : initial_mpd) != 0 ||
            EPSSetWhichEigenpairs(eps, EPS_TARGET_MAGNITUDE) != 0 ||
            EPSSetTarget(eps, static_cast<PetscScalar>(target_shift)) != 0 ||
            EPSSetTrueResidual(eps, PETSC_TRUE) != 0 ||
            EPSSetConvergenceTest(eps, EPS_CONV_ABS) != 0 ||
            EPSMonitorSet(eps, monitor_native_floquet_eps, &result, nullptr) != 0 ||
            EPSSetStoppingTestFunction(
                eps,
                stop_native_floquet_eps,
                cancellation_context_owner.get(),
                nullptr) != 0 ||
            EPSSetTolerances(eps, eps_absolute_tolerance, attempt_max_outer) != 0 ||
            EPSGetST(eps, &spectral_transform) != 0 ||
            STSetType(spectral_transform, STSINVERT) != 0 ||
            // Keep the generalized shift-invert action matrix-free.  With the
            // default COPY mode PETSc tries to materialize shell - sigma*B;
            // the explicit rotated magnetic block below is only its safe
            // preconditioner and must not become the eigensolver operator.
            STSetMatMode(spectral_transform, ST_MATMODE_SHELL) != 0 ||
            STSetShift(spectral_transform, static_cast<PetscScalar>(target_shift)) != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_slepc_configuration_failed";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    // Beyond the dense exact materialization bound, factor or reuse the exact
    // shift-invariant augmented (q, phi) MUMPS LDL^T/LU solver directly from
    // the complex CSR blocks (1 METIS symbolic analysis across the entire
    // frequency window).
    AugmentedShiftSolver *augmented_shift = nullptr;
    const bool allow_augmented_shift =
        split_dimension > kFloquetExactSchurPreconditionerMaxDimension &&
        floquet_augmented_shift_solver_enabled();
    if (allow_augmented_shift) {
        auto to_complex_view = [](const PoissonAirboxSharedDomainComplexCsrMatrix &m) noexcept
            -> ComplexCsrMatrixView {
            ComplexCsrMatrixView v{};
            v.row_count = m.row_count;
            v.column_count = m.column_count;
            v.row_offsets = m.row_offsets.data();
            v.column_indices = m.column_indices.empty() ? nullptr : m.column_indices.data();
            v.values = m.values.empty() ? nullptr : m.values.data();
            return v;
        };
        FloquetAugmentedShiftProblem aug_problem{};
        aug_problem.a_qq = to_complex_view(*operator_view.a_qq);
        aug_problem.b_qq = to_complex_view(*operator_view.b_qq);
        aug_problem.a_qphi = to_complex_view(*operator_view.a_qphi);
        aug_problem.a_phiq = to_complex_view(*operator_view.a_phiq);
        aug_problem.p = to_complex_view(*operator_view.p);
        aug_problem.q_complex_count = operator_view.q_complex_dof_count;
        aug_problem.phi_complex_count = operator_view.phi_dof_count;
        aug_problem.phase_sign = context.phase_sign;
        aug_problem.mu0_t_m_a = operator_view.mu0_T_m_A;

        if (state->reusable_augmented_shift == nullptr) {
            state->reusable_augmented_shift.reset(new (std::nothrow) AugmentedShiftSolver{});
        }
        const double target_shift_d = static_cast<double>(target_shift);
        const bool already_factored =
            state->reusable_augmented_shift != nullptr &&
            state->reusable_augmented_shift->symbolic_analysis_done &&
            state->reusable_augmented_shift->ksp != nullptr &&
            std::isfinite(state->reusable_augmented_shift_target) &&
            state->reusable_augmented_shift_target == target_shift_d &&
            state->reusable_augmented_shift_scale == result.operator_normalization_scale;
        if (already_factored) {
            augmented_shift = state->reusable_augmented_shift.get();
        } else if (state->reusable_augmented_shift != nullptr &&
                   update_floquet_augmented_shift_solver(
                       aug_problem,
                       result.operator_normalization_scale,
                       target_shift_d,
                       state->reusable_augmented_shift.get())) {
            state->reusable_augmented_shift_target = target_shift_d;
            state->reusable_augmented_shift_scale = result.operator_normalization_scale;
            augmented_shift = state->reusable_augmented_shift.get();
        } else {
            // Fall back to the block-assembled builder once if direct CSR
            // update fails (for example on an unusual unsorted fixture).
            if (state->reusable_augmented_shift != nullptr) {
                destroy_augmented_shift_solver(state->reusable_augmented_shift.get());
                state->reusable_augmented_shift_target =
                    std::numeric_limits<double>::quiet_NaN();
                state->reusable_augmented_shift_scale = 0.0;
            }
            if (!augmented_shift_owners.empty() &&
                augmented_shift_owners.back() != nullptr &&
                augmented_shift_target == target_shift) {
                augmented_shift = augmented_shift_owners.back().get();
            } else {
                augmented_shift = create_native_floquet_augmented_shift_solver(
                    context,
                    gyrotropic,
                    static_cast<PetscScalar>(target_shift),
                    result.operator_normalization_scale,
                    operator_view.mu0_T_m_A,
                    &augmented_shift_owners);
                if (augmented_shift != nullptr) {
                    augmented_shift_target = target_shift;
                }
            }
        }
    }

    const bool need_shifted_preconditioner_matrix =
        augmented_shift == nullptr ||
        candidate_diagnostic.requested ||
        floquet_factor_matrix_snapshot_requested();
    PetscReal shifted_preconditioner_norm = 1.0;
    PetscReal factorization_shift_amount = 0.0;
    if (need_shifted_preconditioner_matrix) {
        if (!create_native_floquet_shifted_preconditioner(
                shell,
                context.rotated_a_qq,
                gyrotropic,
                static_cast<PetscScalar>(target_shift),
                &state->cached_exact_schur,
                result.operator_normalization_scale,
                &state->cached_exact_schur_scale,
                &shifted_preconditioner,
                &result.preconditioner_normalization_scale,
                &exact_schur_preconditioner_materialized)) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_slepc_configuration_failed";
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        if (MatNorm(shifted_preconditioner, NORM_INFINITY,
                    &shifted_preconditioner_norm) != 0 ||
            !std::isfinite(static_cast<double>(shifted_preconditioner_norm)) ||
            shifted_preconditioner_norm <= 0.0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_shifted_preconditioner_norm_failed";
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        // This shift regularizes only the LU factorization used as a
        // preconditioner for the exact matrix-free Schur shift-invert action. The
        // preconditioner is norm-scaled above; sqrt(machine epsilon) times its
        // measured norm is large enough to clear PETSc's zero-pivot threshold but
        // remains a small relative perturbation. EPS/KSP still applies the exact
        // shell operator and accepted modes must pass the original-pencil residual.
        factorization_shift_amount =
            std::sqrt(static_cast<PetscReal>(PETSC_MACHINE_EPSILON)) *
            shifted_preconditioner_norm;
        if (!std::isfinite(static_cast<double>(factorization_shift_amount)) ||
            factorization_shift_amount <= 0.0) {
            result.status = "solve_error";
            result.unsupported_reason = "floquet_factorization_shift_invalid";
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        result.factorization_shift_policy = exact_schur_preconditioner_materialized
            ? "exact_schur_materialized_MAT_SHIFT_NONZERO_sqrt_machine_epsilon_times_norm"
            : "magnetic_only_MAT_SHIFT_NONZERO_sqrt_machine_epsilon_times_norm";
        result.factorization_shift_amount =
            static_cast<double>(factorization_shift_amount);
    } else {
        result.preconditioner_normalization_scale = 1.0;
    }
    const char *requested_shifted_ksp_type =
        select_shifted_ksp_type_for_augmented_shift(
            base_shifted_ksp_type,
            shifted_ksp_type_override_requested,
            augmented_shift != nullptr);
    set_ksp_type_diagnostics(requested_shifted_ksp_type);
    if (augmented_shift != nullptr) {
        result.factorization_shift_policy = augmented_shift->symmetric_ldlt
            ? "augmented_exact_shift_mumps_ldlt"
            : "augmented_exact_shift_mumps";
        result.factorization_shift_amount = 0.0;
        result.pc_type = "shell";
        result.factorization_package = "mumps";
    }
    // The explicit magnetic shifted pencil remains a preconditioner only; the
    // shell is the eigensolver operator. A Jacobi diagonal is invalid here
    // because the real-frequency rotation puts magnetic and gyrotropic terms
    // in off-diagonal real-split slots.
    if (
        (shifted_preconditioner != nullptr &&
         STSetPreconditionerMat(spectral_transform, shifted_preconditioner) != 0) ||
        STGetKSP(spectral_transform, &shifted_ksp) != 0 ||
        KSPSetType(shifted_ksp, requested_shifted_ksp_type) != 0 ||
        KSPGMRESSetRestart(shifted_ksp, requested_gmres_restart) != 0 ||
        // The Schur MatShell applies Poisson through PREONLY/LU. Roundoff
        // can make the recursive GMRES norm drift from the explicitly
        // recomputed norm at restart. Permit residual replacement while the
        // rebuilt norm stays within twice the norm at the beginning of the
        // cycle. PETSc still reports larger discrepancies and all actual
        // nonconvergence as hard errors; the independent true-residual and
        // original-pencil gates below remain authoritative.
        (std::strcmp(requested_shifted_ksp_type, KSPGMRES) == 0 &&
         KSPGMRESSetBreakdownTolerance(
             shifted_ksp,
             kFloquetShiftedGmresBreakdownTolerance) != 0) ||
        // The CGS refinement pilot did not clear the physical mode gate.
        // The restart option tests whether recomputing the residual before
        // projected convergence improves the true shifted-solve residual.
        KSPGMRESSetOrthogonalization(
            shifted_ksp,
            KSPGMRESClassicalGramSchmidtOrthogonalization) != 0 ||
        KSPGMRESSetCGSRefinementType(
            shifted_ksp,
            KSP_GMRES_CGS_REFINE_ALWAYS) != 0 ||
        // A left-preconditioned norm can be tiny even when the original
        // shifted Schur equation has a large residual.  Right GMRES measures
        // the unpreconditioned equation; physical mode acceptance still uses
        // the independently reconstructed original block residuals.
        KSPSetPCSide(shifted_ksp, PC_RIGHT) != 0 ||
        KSPSetNormType(shifted_ksp, KSP_NORM_UNPRECONDITIONED) != 0 ||
        KSPGetPC(shifted_ksp, &shifted_pc) != 0 ||
        (augmented_shift != nullptr
             ? configure_augmented_shift_pc(shifted_pc, augmented_shift) != 0
             : (PCSetType(shifted_pc, PCLU) != 0 ||
                PCFactorReorderForNonzeroDiagonal(shifted_pc, 1.0e-12) != 0 ||
                PCFactorSetShiftType(shifted_pc, MAT_SHIFT_NONZERO) != 0 ||
                PCFactorSetShiftAmount(shifted_pc, factorization_shift_amount) != 0)) ||
        KSPSetTolerances(
            shifted_ksp,
            shifted_ksp_tolerance,
            PETSC_DEFAULT,
            PETSC_DEFAULT,
            requested_linear_iterations) != 0 ||
        KSPSetErrorIfNotConverged(shifted_ksp, PETSC_TRUE) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, split_dimension, &xr) != 0 ||
        VecCreateSeq(PETSC_COMM_SELF, split_dimension, &xi) != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_slepc_configuration_failed";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    const char *resolved_shifted_ksp_type = nullptr;
    if (KSPGetType(shifted_ksp, &resolved_shifted_ksp_type) != 0 ||
        resolved_shifted_ksp_type == nullptr ||
        std::strcmp(resolved_shifted_ksp_type, requested_shifted_ksp_type) != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_shifted_ksp_type_mismatch";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    result.ksp_type = requested_shifted_ksp_type; // Static token survives EPS teardown.
    PetscReal shifted_actual_rtol = 0.0;
    PetscReal shifted_actual_atol = 0.0;
    PetscReal shifted_actual_dtol = 0.0;
    PetscInt shifted_actual_max_iterations = 0;
    PetscInt shifted_actual_gmres_restart = 0;
    if (KSPGetTolerances(
            shifted_ksp,
            &shifted_actual_rtol,
            &shifted_actual_atol,
            &shifted_actual_dtol,
            &shifted_actual_max_iterations) != 0 ||
        KSPGMRESGetRestart(shifted_ksp,
                           &shifted_actual_gmres_restart) != 0 ||
        shifted_actual_gmres_restart != requested_gmres_restart) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_shifted_ksp_tolerance_query_failed";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    (void)shifted_actual_dtol;
    result.ksp_rtol = static_cast<double>(shifted_actual_rtol);
    result.ksp_restart = static_cast<int>(shifted_actual_gmres_restart);
    result.ksp_atol = static_cast<double>(shifted_actual_atol);
    last_shifted_solve.expected_rtol = shifted_actual_rtol;
    last_shifted_solve.expected_atol = shifted_actual_atol;
    result.ksp_max_iterations = shifted_actual_max_iterations > 0
        ? static_cast<int>(shifted_actual_max_iterations)
        : 0;

    // Copy configuration while ST/KSP are safe to inspect. A hard EPS error
    // can leave borrowed DS views alive, so failure reporting must not query
    // those objects. This is pre-setup configuration, not convergence proof.
    result.shifted_ksp_configuration_before_eps_available = false;
    PCSide configured_pc_side = PC_SIDE_DEFAULT;
    KSPNormType configured_norm_type = KSP_NORM_DEFAULT;
    if (KSPGetPCSide(shifted_ksp, &configured_pc_side) == 0 &&
        KSPGetNormType(shifted_ksp, &configured_norm_type) == 0) {
        result.shifted_ksp_configuration_before_eps_available = true;
        result.shifted_ksp_pc_side_before_eps = static_cast<int>(configured_pc_side);
        result.shifted_ksp_norm_type_before_eps = static_cast<int>(configured_norm_type);
    }

    // Optional action-only observation is completed before EPSSolve. It owns
    // bounded scratch vectors and never writes the production MatShell error
    // buffer, demag certificate, or solver tolerances. Its status is
    // diagnostic evidence only; it cannot qualify the physical operator.
    (void)run_floquet_schur_action_diagnostic(
        &context,
        result.operator_normalization_scale,
        result.preconditioner_normalization_scale,
        &result.floquet_schur_action_diagnostic);

    // Configure the ST operator before allocating callback work vectors. This
    // makes the workspaces match the actual shifted system, not its
    // preconditioner approximation.
    // Process mutex serializes this diagnostic sequence; it is not a public
    // run identity and must be combined with the CTest process/log context.
    static std::uint64_t snapshot_attempt_sequence = 0;
    context.factor_snapshot_attempt_scope_id = 0;
    if (floquet_factor_matrix_snapshot_requested() &&
        snapshot_attempt_sequence < std::numeric_limits<std::uint64_t>::max()) {
        context.factor_snapshot_attempt_scope_id = ++snapshot_attempt_sequence;
    }
    (void)emit_floquet_factor_matrix_snapshot(
        "A_shifted_pmat_before_live_setup", shifted_preconditioner,
        context.factor_snapshot_attempt_scope_id, 0, 0, PETSC_ERR_ARG_WRONGSTATE, false, shifted_pc);
    (void)emit_floquet_factor_phase_marker("live_setup_begin");
    const PetscErrorCode live_setup_error = EPSSetUp(eps);
    (void)emit_floquet_factor_phase_marker("live_setup_end");
    if (live_setup_error != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_slepc_setup_failed";
        state->invalidated = true;
        state->eps_lifetime_unsafe = true;
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        eps_cleanup_is_safe = false;
        (void)cancellation_context_owner.release();
        release_augmented_shift_owners();
        close_local_state_before_return();
        return result;
    }
    PetscInt attempt_resolved_nev = 0;
    PetscInt attempt_resolved_ncv = 0;
    PetscInt attempt_resolved_mpd = 0;
    PetscReal attempt_resolved_tolerance = 0.0;
    PetscInt attempt_resolved_max_iterations = 0;
    const PetscInt result_int_max = static_cast<PetscInt>(
        std::numeric_limits<int>::max());
    if (EPSGetDimensions(
            eps,
            &attempt_resolved_nev,
            &attempt_resolved_ncv,
            &attempt_resolved_mpd) != 0 ||
        EPSGetTolerances(
            eps,
            &attempt_resolved_tolerance,
            &attempt_resolved_max_iterations) != 0 ||
        attempt_resolved_nev != current_nev ||
        attempt_resolved_ncv != ncv ||
        attempt_resolved_mpd <= 0 ||
        attempt_resolved_tolerance != eps_absolute_tolerance ||
        attempt_resolved_max_iterations <= 0 ||
        attempt_resolved_max_iterations > result_int_max) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_slepc_refill_setup_query_failed";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    if (result.eps_attempt_count == 1) {
        initial_mpd = attempt_resolved_mpd;
        // Retain the dimensions SLEPc actually resolved after setup; refill
        // attempts are checked against these values below.
        result.eps_initial_ncv = static_cast<int>(std::min<PetscInt>(
            attempt_resolved_ncv,
            result_int_max));
        result.eps_initial_mpd = static_cast<int>(std::min<PetscInt>(
            attempt_resolved_mpd,
            result_int_max));
        total_outer_iteration_budget = attempt_resolved_max_iterations;
        result.max_outer_iterations =
            static_cast<int>(total_outer_iteration_budget);
        result.eps_iteration_budget_available = true;
    } else if (attempt_resolved_mpd != initial_mpd ||
               attempt_resolved_ncv != ncv ||
               attempt_resolved_max_iterations != attempt_max_outer) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_slepc_refill_policy_changed";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    const char *resolved_shifted_ksp_type_after_setup = nullptr;
    if (KSPGetType(shifted_ksp, &resolved_shifted_ksp_type_after_setup) != 0 ||
        resolved_shifted_ksp_type_after_setup == nullptr ||
        std::strcmp(
            resolved_shifted_ksp_type_after_setup,
            requested_shifted_ksp_type) != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_shifted_ksp_type_mismatch_after_setup";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    detail::FloquetShiftedKspTrueConvergenceContext *raw_true_convergence_context =
        nullptr;
    const PetscErrorCode true_convergence_setup_error =
        detail::create_floquet_shifted_ksp_true_convergence_context(
            shifted_ksp,
            &raw_true_convergence_context);
    if (raw_true_convergence_context != nullptr) {
        shifted_ksp_true_convergence_context.reset(raw_true_convergence_context);
    }
    if (true_convergence_setup_error != PETSC_SUCCESS ||
        shifted_ksp_true_convergence_context == nullptr) {
        result.status = "solve_error";
        result.unsupported_reason =
            "floquet_shifted_true_convergence_setup_failed";
        if (shifted_ksp_true_convergence_context != nullptr &&
            shifted_ksp_true_convergence_context->cleanup_failed) {
            const bool diagnostic_cleanup_failed =
                shifted_ksp_true_convergence_context->
                    candidate_operator_diagnostic_cleanup_failed;
            quarantine_cleanup_failure(
                diagnostic_cleanup_failed
                    ? "floquet_diagnostic_cleanup_failed"
                    : "floquet_eps_cleanup_failed");
            return result;
        }
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    if (shifted_ksp_true_convergence_context->rtol != shifted_actual_rtol ||
        shifted_ksp_true_convergence_context->atol != shifted_actual_atol ||
        shifted_ksp_true_convergence_context->max_iterations !=
            shifted_actual_max_iterations) {
        result.status = "solve_error";
        result.unsupported_reason =
            "floquet_shifted_ksp_tolerances_changed_during_setup";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    PetscErrorCode candidate_diagnostic_setup_error = PETSC_SUCCESS;
    if (prepare_candidate_operator_diagnostic(
            &context,
            shifted_preconditioner,
            exact_schur_preconditioner_materialized,
            gyrotropic,
            static_cast<PetscScalar>(target_shift),
            result.operator_normalization_scale,
            result.preconditioner_normalization_scale,
            static_cast<double>(shifted_preconditioner_norm),
            static_cast<double>(factorization_shift_amount),
            shifted_ksp_true_convergence_context.get(),
            &candidate_diagnostic,
            &candidate_diagnostic_setup_error)) {
        // A handler-stack restoration or diagnostic-owner teardown failure
        // makes further PETSc calls unsafe. Keep the entire graph alive.
        (void)candidate_diagnostic_setup_error;
        quarantine_cleanup_failure("floquet_diagnostic_cleanup_failed");
        return result;
    }
    shifted_ksp_true_convergence_test_registration_attempted = true;
    if (KSPSetConvergenceTest(
            shifted_ksp,
            detail::floquet_shifted_true_convergence_test,
            shifted_ksp_true_convergence_context.get(),
            detail::destroy_floquet_shifted_ksp_true_convergence_context) != 0) {
        result.status = "solve_error";
        result.unsupported_reason =
            "floquet_shifted_true_convergence_registration_failed";
        destroy_all();
        close_local_state_before_return();
        return result;
    }

    // Monitor data is copied during KSP iterations, before a hard EPSSolve
    // error can unwind through PETSc. Registration failure is diagnostic-only.
    last_shifted_solve.monitor_registered =
        KSPMonitorSet(
            shifted_ksp,
            capture_floquet_shifted_ksp_progress,
            &last_shifted_solve,
            nullptr) == 0;
    // EPSSetUp has materialized ST's shifted operator and configured the original
    // GMRES/PCLU. STSetKSP does not transfer those operators or reset ST state,
    // so explicitly seed the transport before replacing ST's retained KSP.
    Mat certified_operator = nullptr;
    Mat certified_pmat = nullptr;
    PC certified_transport_pc = nullptr;
    PetscErrorCode certified_setup_error =
        KSPGetOperators(shifted_ksp, &certified_operator, &certified_pmat);
    if (certified_setup_error == PETSC_SUCCESS &&
        (certified_operator == nullptr || certified_pmat == nullptr)) {
        certified_setup_error = PETSC_ERR_ARG_WRONGSTATE;
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPCreate(PETSC_COMM_SELF, &certified_transport_ksp);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPSetType(certified_transport_ksp, KSPPREONLY);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPSetPCSide(certified_transport_ksp, PC_LEFT);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPSetNormType(certified_transport_ksp, KSP_NORM_NONE);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPGetPC(certified_transport_ksp, &certified_transport_pc);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = PCSetType(certified_transport_pc, PCSHELL);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPSetOperators(
            certified_transport_ksp, certified_operator, certified_pmat);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error =
            detail::create_floquet_shifted_ksp_certified_recovery_shell(
                certified_transport_pc, shifted_ksp,
                shifted_ksp_true_convergence_context.get(), &certified_recovery);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        last_shifted_solve.inner_ksp = shifted_ksp;
        last_shifted_solve.certified_recovery = certified_recovery;
        certified_setup_error = KSPSetPostSolve(
            certified_transport_ksp, capture_last_floquet_shifted_solve,
            &last_shifted_solve);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPSetErrorIfNotConverged(
            certified_transport_ksp, PETSC_TRUE);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = STSetKSP(spectral_transform, certified_transport_ksp);
    }
    if (certified_setup_error == PETSC_SUCCESS) {
        certified_setup_error = KSPSetUp(certified_transport_ksp);
    }
    const auto *certified_setup_snapshot =
        detail::floquet_shifted_ksp_certified_recovery_snapshot(certified_recovery);
    if (certified_setup_error != PETSC_SUCCESS) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_certified_transport_setup_failed";
        auto &failed_transport = result.shifted_ksp_certified_recovery;
        failed_transport.available = certified_setup_snapshot != nullptr;
        failed_transport.primary_error = static_cast<int>(certified_setup_error);
        failed_transport.unsafe =
            (certified_setup_snapshot != nullptr && certified_setup_snapshot->unsafe) ||
            fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked();
        if (certified_setup_snapshot != nullptr) {
            failed_transport.cleanup_error =
                static_cast<int>(certified_setup_snapshot->cleanup_error);
        }
        if ((certified_setup_snapshot != nullptr && certified_setup_snapshot->unsafe) ||
            fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
            eps_cleanup_is_safe = false;
            quarantine_cleanup_failure("floquet_certified_transport_setup_unsafe");
            return result;
        }
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    const char *transport_type = nullptr;
    const char *transport_pc_type = nullptr;
    PCSide transport_side = PC_SIDE_DEFAULT;
    KSPNormType transport_norm = KSP_NORM_DEFAULT;
    const bool transport_configuration_available =
        KSPGetType(certified_transport_ksp, &transport_type) == PETSC_SUCCESS &&
        PCGetType(certified_transport_pc, &transport_pc_type) == PETSC_SUCCESS &&
        KSPGetPCSide(certified_transport_ksp, &transport_side) == PETSC_SUCCESS &&
        KSPGetNormType(certified_transport_ksp, &transport_norm) == PETSC_SUCCESS;
    if (!transport_configuration_available) {
        eps_cleanup_is_safe = false;
        result.shifted_ksp_certified_recovery.unsafe = true;
        quarantine_cleanup_failure("floquet_certified_transport_configuration_unavailable");
        return result;
    }
    if (transport_type == nullptr || std::strcmp(transport_type, KSPPREONLY) != 0 ||
        transport_pc_type == nullptr || std::strcmp(transport_pc_type, PCSHELL) != 0 ||
        transport_side != PC_LEFT || transport_norm != KSP_NORM_NONE) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_certified_transport_configuration_mismatch";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    result.shifted_ksp_certified_recovery.available = true;
    result.shifted_ksp_certified_recovery.transport_pc_side =
        static_cast<int>(transport_side);
    result.shifted_ksp_certified_recovery.transport_norm_type =
        static_cast<int>(transport_norm);
    cancellation_context_owner->observed = false;
    result.eps_monitor_iteration = 0;
    result.eps_first_unconverged_error_estimate =
        std::numeric_limits<double>::quiet_NaN();
    result.eps_cumulative_iterations_available = false;
    result.ksp_diagnostics_available = false;
    result.ksp_converged_reason_available = false;
    result.ksp_converged_reason = 0;
    result.linear_iterations_total = 0;
    result.ksp_last_iterations = 0;
    result.ksp_final_residual = std::numeric_limits<double>::quiet_NaN();
    result.ksp_monitor_registered = false;
    result.ksp_monitor_observation_count = 0;
    result.ksp_monitor_last_iteration_available = false;
    result.ksp_monitor_recursive_residual_available = false;
    result.ksp_monitor_last_reason_available = false;
    result.ksp_true_residual_sample_count = 0;
    result.ksp_true_residual_measurement_failure_count = 0;
    result.ksp_true_criterion_solve_count = 0;
    result.ksp_true_criterion_measured_count = 0;
    result.ksp_true_criterion_violation_count = 0;
    result.ksp_true_criterion_unavailable_count = 0;
    result.ksp_true_criterion_maximum_tolerance_ratio =
        std::numeric_limits<double>::quiet_NaN();
    result.ksp_max_true_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.ksp_last_true_residual_available = false;
    result.ksp_last_true_residual_norm =
        std::numeric_limits<double>::quiet_NaN();
    result.ksp_last_rhs_norm = std::numeric_limits<double>::quiet_NaN();
    result.ksp_last_true_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    const PetscErrorCode eps_solve_error = EPSSolve(eps);
    result.eps_solve_error_available = true;
    result.eps_solve_error_code = static_cast<int>(eps_solve_error);
    // A KSP error can unwind through Krylov--Schur while SLEPc owns a
    // DSGetMat() view.  SLEPc 3.24 then cannot safely destroy that EPS because
    // DSReset() attempts to destroy the still-borrowed dense parent.  Keep the
    // first error authoritative and leave this one process-bounded EPS object
    // for OS reclamation; the runtime fails closed immediately afterwards.
    eps_cleanup_is_safe = eps_solve_error == 0;
    // The owner snapshot is ordinary cached data, including after an unsafe
    // inner error. Never query a PETSc handle to fill recovery provenance here.
    if (const auto *source =
            detail::floquet_shifted_ksp_certified_recovery_snapshot(certified_recovery)) {
        auto &target = result.shifted_ksp_certified_recovery;
        target.solve_count = source->solve_count;
        target.certified_count = source->certified_count;
        target.failed_count = source->failed_count;
        target.recovery_attempt_count = source->recovery_attempt_count;
        target.recovered_solve_count = source->recovered_solve_count;
        target.inner_attempt_count = source->inner_attempt_count;
        target.failed_inner_attempt_count = source->failed_inner_attempt_count;
        target.cumulative_iterations_total = source->cumulative_iterations_total;
        target.last_cumulative_iterations =
            static_cast<std::int64_t>(source->last_cumulative_iterations);
        target.last_cycle_count = static_cast<std::int64_t>(source->last_cycle_count);
        target.max_cumulative_iterations_per_solve =
            static_cast<std::int64_t>(source->max_cumulative_iterations_per_solve);
        target.last_candidate_iteration =
            static_cast<std::int64_t>(source->last_candidate_iteration);
        target.last_terminal_iteration =
            static_cast<std::int64_t>(source->last_terminal_iteration);
        target.last_candidate_source = source->last_candidate_source;
        target.last_certified = source->last_certified;
        target.last_recovered = source->last_recovered;
        target.last_inner_reason_available = source->last_inner_reason_available;
        target.last_inner_reason = source->last_inner_reason;
        target.last_failed_inner_reason_available =
            source->last_failed_inner_reason_available;
        target.last_failed_inner_reason = source->last_failed_inner_reason;
        target.last_failed_inner_iterations =
            static_cast<std::int64_t>(source->last_failed_inner_iterations);
        target.final_residual_available = source->final_residual_available;
        target.final_residual = static_cast<double>(source->final_residual);
        target.last_rhs_norm_available = source->last_rhs_norm_available;
        target.last_rhs_norm = static_cast<double>(source->last_rhs_norm);
        target.threshold_available = source->threshold_available;
        target.threshold = static_cast<double>(source->threshold);
        target.max_tolerance_ratio_available = source->max_tolerance_ratio_available;
        target.max_tolerance_ratio = static_cast<double>(source->max_tolerance_ratio);
        target.certificate_source = source->certificate_source;
        target.primary_error = static_cast<int>(source->primary_error);
        target.cleanup_error = static_cast<int>(source->cleanup_error);
        target.unsafe = source->unsafe;
        target.transport_converged_reason_available =
            last_shifted_solve.transport_reason_available;
        target.transport_converged_reason = last_shifted_solve.transport_reason;
        if (source->unsafe) {
            eps_cleanup_is_safe = false;
        }
    }
    result.live_pclu_configuration_during_ksp_monitor =
        last_shifted_solve.live_pclu_configuration_during_ksp_monitor;
    // Copy only ordinary cached values here. In particular, a hard error
    // below must not query any PETSc handle to recover this progress.
    if (shifted_ksp_true_convergence_context != nullptr) {
        const auto &source = *shifted_ksp_true_convergence_context;
        auto &probe = result.shifted_ksp_failure_probe;
        if (source.candidate_operator_diagnostic_context != nullptr) {
            const auto *candidate_workspace =
                static_cast<const FloquetCandidateOperatorDiagnosticWorkspace *>(
                    source.candidate_operator_diagnostic_context);
            probe.candidate_operator_diagnostic = candidate_workspace->summary;
        }
        probe.callback_count = source.callback_count;
        probe.callback_observation_available =
            source.callback_observation_available;
        probe.last_callback_iteration = static_cast<std::int64_t>(
            source.last_callback_iteration);
        probe.last_recursive_residual_available =
            source.last_recursive_residual_available;
        if (source.last_recursive_residual_available) {
            probe.last_recursive_residual_norm = static_cast<double>(
                source.last_recursive_residual_norm);
        }
        probe.last_default_reason_available =
            source.last_default_reason_available;
        probe.last_default_reason = source.last_default_reason;
        probe.last_reason_after_gate_available =
            source.last_reason_after_gate_available;
        probe.last_reason_after_gate = source.last_reason_after_gate;
        probe.true_probe_attempt_count = source.true_probe_attempt_count;
        probe.true_probe_count = source.true_probe_count;
        probe.true_probe_measurement_failure_count =
            source.true_probe_measurement_failure_count;
        probe.true_probe_auxiliary_measurement_failure_count =
            source.true_probe_auxiliary_measurement_failure_count;
        probe.last_true_build_reason_available =
            source.last_true_build_reason_available;
        probe.last_true_build_reason = source.last_true_build_reason;
        probe.last_true_probe_available = source.last_true_probe_available;
        probe.last_true_probe_callback_ordinal =
            source.last_true_probe_callback_ordinal;
        probe.last_true_probe_iteration = static_cast<std::int64_t>(
            source.last_true_probe_iteration);
        probe.last_true_solution_norm_available =
            source.last_true_solution_norm_available;
        if (source.last_true_solution_norm_available) {
            probe.last_true_solution_norm = static_cast<double>(
                source.last_true_solution_norm);
        }
        probe.last_true_operator_action_norm_available =
            source.last_true_operator_action_norm_available;
        if (source.last_true_operator_action_norm_available) {
            probe.last_true_operator_action_norm = static_cast<double>(
                source.last_true_operator_action_norm);
        }
        if (source.last_true_probe_available) {
            probe.last_true_rhs_norm = static_cast<double>(
                source.last_true_rhs_norm);
            probe.last_true_residual_norm = static_cast<double>(
                source.last_true_residual_norm);
            probe.last_true_residual_threshold = static_cast<double>(
                source.last_true_residual_threshold);
            probe.last_true_rtol = static_cast<double>(source.last_true_rtol);
            probe.last_true_atol = static_cast<double>(source.last_true_atol);
        }
        probe.last_true_probe_recursive_residual_available =
            source.last_true_probe_recursive_residual_available;
        if (source.last_true_probe_recursive_residual_available) {
            probe.last_true_probe_recursive_residual_norm =
                static_cast<double>(
                    source.last_true_probe_recursive_residual_norm);
        }
        probe.last_true_probe_default_reason_available =
            source.last_true_probe_default_reason_available;
        probe.last_true_probe_default_reason =
            source.last_true_probe_default_reason;
        probe.last_true_probe_reason_after_gate_available =
            source.last_true_probe_reason_after_gate_available;
        probe.last_true_probe_reason_after_gate =
            source.last_true_probe_reason_after_gate;
        probe.last_true_tolerance_ratio_available =
            source.last_true_tolerance_ratio_available;
        if (source.last_true_tolerance_ratio_available) {
            probe.last_true_tolerance_ratio = static_cast<double>(
                source.last_true_tolerance_ratio);
        }
    }
    result.ksp_monitor_registered = last_shifted_solve.monitor_registered;
    result.ksp_monitor_observation_count =
        last_shifted_solve.monitor_observation_count;
    result.ksp_monitor_last_iteration_available =
        last_shifted_solve.monitor_last_iteration_available;
    result.ksp_monitor_last_iteration =
        last_shifted_solve.monitor_last_iteration;
    result.ksp_monitor_recursive_residual_available =
        last_shifted_solve.monitor_recursive_residual_available;
    result.ksp_monitor_recursive_residual_norm =
        last_shifted_solve.monitor_recursive_residual_norm;
    result.ksp_monitor_last_reason_available =
        last_shifted_solve.monitor_last_reason_available;
    result.ksp_monitor_last_observed_reason =
        last_shifted_solve.monitor_last_observed_reason;
    result.ksp_true_residual_sample_count =
        last_shifted_solve.true_residual_sample_count;
    result.ksp_true_residual_measurement_failure_count =
        last_shifted_solve.true_residual_measurement_failure_count;
    result.ksp_true_criterion_solve_count = last_shifted_solve.criterion_solve_count;
    result.ksp_true_criterion_measured_count = last_shifted_solve.criterion_measured_count;
    result.ksp_true_criterion_violation_count = last_shifted_solve.criterion_violation_count;
    result.ksp_true_criterion_unavailable_count = last_shifted_solve.criterion_unavailable_count;
    result.eps_cancellation_observed =
        result.eps_cancellation_observed || cancellation_context_owner->observed;
    if (last_shifted_solve.criterion_measured_count > 0) {
        result.ksp_true_criterion_maximum_tolerance_ratio =
            last_shifted_solve.criterion_maximum_tolerance_ratio;
    }
    if (last_shifted_solve.true_residual_sample_count > 0) {
        result.ksp_max_true_relative_residual =
            last_shifted_solve.maximum_true_relative_residual;
    }
    if (eps_solve_error != 0 || result.shifted_ksp_certified_recovery.unsafe) {
        // An inner numerical failure can be safe in isolation while its error
        // unwinds an EPS-owned DS view. This marks the retained transport graph,
        // without changing the cached inner reason or certificate outcome.
        result.shifted_ksp_certified_recovery.unsafe = true;
        result.eps_cumulative_iterations_available = false;
        result.status = "solve_error";
        result.unsupported_reason =
            context.error_message[0] != '\0'
                ? "floquet_matshell_action_failed"
                : "floquet_slepc_solve_failed";
        // Do not query or mutate EPS, its ST/KSP, or any matrix in the
        // reusable context after this point.  SLEPc may still own a DSGetMat
        // view, so EPSDestroy and matrix destruction are unsafe.  Marking the
        // context invalid makes the production window stop before another
        // subwindow can touch the borrowed operators; teardown intentionally
        // leaves the process-bounded object graph alive for OS reclamation.
        state->invalidated = true;
        state->eps_lifetime_unsafe = true;
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        if (shifted_ksp_true_convergence_test_registration_attempted) {
            // Keep the callback context alive with the intentionally retained
            // EPS/KSP graph after an unsafe hard failure.
            (void)shifted_ksp_true_convergence_context.release();
        }
        (void)cancellation_context_owner.release();
        release_augmented_shift_owners();
        close_local_state_before_return();
        return result;
    }
    ++result.eps_solved_attempt_count;
    result.eps_nev = static_cast<int>(
        std::min<PetscInt>(attempt_resolved_nev, result_int_max));
    result.eps_ncv = static_cast<int>(
        std::min<PetscInt>(attempt_resolved_ncv, result_int_max));
    result.eps_mpd = static_cast<int>(
        std::min<PetscInt>(attempt_resolved_mpd, result_int_max));
    result.eps_dimensions_available = true;
    // These values describe the inner shift-invert KSP, separately from the
    // EPS outer iteration count. KSPGetTotalIterations accumulates over every
    // linear solve made by this KSP object; the last-solve values identify
    // whether the final shift-invert action itself converged.
    PetscInt shifted_total_iterations = 0;
    PetscInt shifted_last_iterations = 0;
    PetscReal shifted_final_residual = PETSC_INFINITY;
    KSPConvergedReason shifted_converged_reason = KSP_CONVERGED_ITERATING;
    PetscErrorCode ksp_diagnostics_code =
        KSPGetTotalIterations(shifted_ksp, &shifted_total_iterations);
    if (ksp_diagnostics_code == 0) {
        ksp_diagnostics_code =
            KSPGetIterationNumber(shifted_ksp, &shifted_last_iterations);
    }
    if (ksp_diagnostics_code == 0) {
        ksp_diagnostics_code =
            KSPGetResidualNorm(shifted_ksp, &shifted_final_residual);
    }
    if (ksp_diagnostics_code == 0) {
        ksp_diagnostics_code =
            KSPGetConvergedReason(shifted_ksp, &shifted_converged_reason);
    }
    if (ksp_diagnostics_code == 0 &&
        (shifted_converged_reason != KSP_CONVERGED_ITERATING ||
         eps_solve_error != 0)) {
        const PetscInt int_max = static_cast<PetscInt>(
            std::numeric_limits<int>::max());
        result.linear_iterations_total = static_cast<int>(
            std::min(std::max<PetscInt>(0, shifted_total_iterations), int_max));
        result.ksp_last_iterations = static_cast<int>(
            std::min(std::max<PetscInt>(0, shifted_last_iterations), int_max));
        result.ksp_final_residual =
            static_cast<double>(shifted_final_residual);
        result.ksp_diagnostics_available = true;
        result.ksp_converged_reason_available = true;
        result.ksp_converged_reason =
            static_cast<int>(shifted_converged_reason);
    }
    // SLEPc may release the KSP's borrowed rhs and solution when EPSSolve
    // returns. The post-solve hook copied the last pair while both were live.
    // PETSc's reported norm may also be preconditioned, so compute the true
    // residual against the shifted operator with those owned copies.
    if (result.ksp_diagnostics_available && last_shifted_solve.available) {
        Vec true_residual = nullptr;
        PetscReal rhs_norm = 0.0;
        PetscReal residual_norm = 0.0;
        PCSide pc_side = PC_LEFT;
        KSPNormType norm_type = KSP_NORM_DEFAULT;
        const bool residual_measured =
            VecDuplicate(last_shifted_solve.rhs, &true_residual) == 0 &&
            MatMult(
                last_shifted_solve.shifted_operator,
                last_shifted_solve.solution,
                true_residual) == 0 &&
            VecAYPX(true_residual, -1.0, last_shifted_solve.rhs) == 0 &&
            VecNorm(last_shifted_solve.rhs, NORM_2, &rhs_norm) == 0 &&
            VecNorm(true_residual, NORM_2, &residual_norm) == 0 &&
            KSPGetPCSide(shifted_ksp, &pc_side) == 0 &&
            KSPGetNormType(shifted_ksp, &norm_type) == 0;
        if (true_residual != nullptr) {
            VecDestroy(&true_residual);
        }
        if (residual_measured &&
            std::isfinite(static_cast<double>(rhs_norm)) &&
            std::isfinite(static_cast<double>(residual_norm))) {
            result.ksp_last_true_residual_available = true;
            result.ksp_last_rhs_norm = static_cast<double>(rhs_norm);
            result.ksp_last_true_residual_norm =
                static_cast<double>(residual_norm);
            result.ksp_last_true_relative_residual =
                static_cast<double>(residual_norm) /
                std::max(static_cast<double>(rhs_norm),
                         std::numeric_limits<double>::min());
            result.ksp_pc_side = static_cast<int>(pc_side);
            result.ksp_norm_type = static_cast<int>(norm_type);
        }
    }

    // EPSGetIterationNumber/EPSGetConverged require PetscInt lvalues.  The
    // result fields are intentionally ABI-sized ints, so retrieve the values
    // again through local variables before candidate filtering.
    PetscInt outer_iterations = 0;
    PetscInt converged_eigenpair_count = 0;
    EPSConvergedReason converged_reason = EPS_CONVERGED_ITERATING;
    if (EPSGetIterationNumber(eps, &outer_iterations) != 0 ||
        EPSGetConverged(eps, &converged_eigenpair_count) != 0 ||
        EPSGetConvergedReason(eps, &converged_reason) != 0) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_slepc_convergence_query_failed";
        result.eps_cumulative_iterations_available = false;
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    if (!result.eps_iteration_budget_available || outer_iterations < 0 ||
        cumulative_outer_iterations > total_outer_iteration_budget ||
        outer_iterations >
            total_outer_iteration_budget - cumulative_outer_iterations ||
        outer_iterations > result_int_max ||
        cumulative_outer_iterations + outer_iterations > result_int_max) {
        result.status = "solve_error";
        result.unsupported_reason = "floquet_refill_outer_iteration_budget_exceeded";
        result.eps_cumulative_iterations_available = false;
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    cumulative_outer_iterations += outer_iterations;
    result.outer_iterations = static_cast<int>(cumulative_outer_iterations);
    result.eps_cumulative_iterations_available = true;
    result.eps_converged_reason_available = true;
    result.eps_converged_reason = static_cast<int>(converged_reason);
    result.converged_eigenpair_count = static_cast<int>(
        std::min<PetscInt>(converged_eigenpair_count, result_int_max));
    result.eps_cancellation_observed =
        result.eps_cancellation_observed || cancellation_context_owner->observed ||
        converged_reason == EPS_CONVERGED_USER;

    result.positive_frequency_candidate_count = 0;
    result.frequency_window_candidate_count = 0;
    result.residual_rejection_count = 0;
    result.non_real_rotated_eigenvalue_count = 0;
    result.residual_evaluation_candidate_count = 0;
    result.eigenpair_evaluation_failure_count = 0;
    result.mode_vector_failure_count = 0;
    result.potential_reconstruction_failure_count = 0;
    result.max_candidate_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.max_eps_normalized_absolute_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.max_floquet_magnetic_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.max_floquet_potential_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.worst_candidate_frequency_hz = 0.0;
    result.worst_candidate_eps_normalized_absolute_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.worst_candidate_floquet_magnetic_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.worst_candidate_floquet_potential_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.worst_candidate_unprojected_magnetic_relative_residual =
        std::numeric_limits<double>::quiet_NaN();
    result.worst_candidate_rotated_imaginary_rad_s =
        std::numeric_limits<double>::quiet_NaN();
    result.worst_candidate_q_projection_ratio =
        std::numeric_limits<double>::quiet_NaN();
    result.min_candidate_frequency_hz = 0.0;
    result.max_candidate_frequency_hz = 0.0;

    using Candidate = detail::CertifiedFloquetModalCandidate;
    std::vector<Candidate> candidates;
    candidates.reserve(static_cast<std::size_t>(
        std::max(1, spectral_request.requested_mode_count)));
    bool saw_positive_frequency = false;
    bool saw_window_candidate = false;
    bool saw_residual_rejection = false;
    bool saw_phi_failure = false;
    bool saw_eigenpair_evaluation_failure = false;
    bool saw_mode_vector_failure = false;
    bool saw_descriptor_failure = false;
    const bool filter_window = spectral_request.frequency_max_hz >
        spectral_request.frequency_min_hz && spectral_request.frequency_max_hz > 0.0;
    const double target_omega = omega_rad_s_from_frequency_hz(
        std::max(0.0, spectral_request.target_frequency_hz));
    const bool b_is_damped = [&]() {
        if (operator_view.b_qq == nullptr || operator_view.b_qq->row_count == 0u ||
            operator_view.b_qq->row_count != operator_view.b_qq->column_count) {
            return false;
        }
        const auto &b = *operator_view.b_qq;
        double max_abs = 0.0;
        double max_diag_re = 0.0;
        for (std::uint64_t r = 0u; r < b.row_count; ++r) {
            for (std::uint32_t e = b.row_offsets[r]; e < b.row_offsets[r + 1u]; ++e) {
                const double mag = std::abs(b.values[e]);
                if (mag > max_abs) {
                    max_abs = mag;
                }
                if (static_cast<std::uint64_t>(b.column_indices[e]) == r) {
                    max_diag_re = std::max(max_diag_re, std::abs(b.values[e].real()));
                }
            }
        }
        return max_abs > 0.0 && max_diag_re > 1.0e-10 * max_abs;
    }();
    for (PetscInt index = 0; index < converged_eigenpair_count; ++index) {
        PetscScalar kr = 0.0;
        PetscScalar ki = 0.0;
        PetscReal eps_absolute_residual = 0.0;
        if (EPSGetEigenpair(eps, index, &kr, &ki, xr, xi) != 0 ||
            EPSComputeError(eps, index, EPS_ERROR_ABSOLUTE, &eps_absolute_residual) != 0) {
            saw_eigenpair_evaluation_failure = true;
            ++result.eigenpair_evaluation_failure_count;
            continue;
        }
        const double rotated_omega = static_cast<double>(PetscRealPart(kr));
        const double rotated_imaginary = static_cast<double>(PetscRealPart(ki));
        const double rotated_imag_tol =
            std::max(1.0e-8, 10.0 * static_cast<double>(eigen_tolerance)) *
            std::max(1.0, std::abs(rotated_omega));
        const bool imag_rejected = b_is_damped
            ? (static_cast<double>(context.phase_sign) * rotated_imaginary < -rotated_imag_tol)
            : (std::abs(rotated_imaginary) > rotated_imag_tol);
        if (!std::isfinite(rotated_omega) || !std::isfinite(rotated_imaginary) ||
            imag_rejected) {
            ++result.non_real_rotated_eigenvalue_count;
            continue;
        }
        // The native operator is rotated to the real-frequency pencil
        // (-i*phase_sign*A)q = omega*Bq.  Convert the EPS value back to
        // the canonical descriptor eigenvalue lambda=i*phase_sign*(omega + i*ki)
        // before applying the original residual and frequency map.
        const double lambda_real = b_is_damped
            ? (-static_cast<double>(context.phase_sign) * rotated_imaginary)
            : 0.0;
        const double lambda_imag =
            static_cast<double>(context.phase_sign) * rotated_omega;
        const ModeKinematics kinematics = map_eigenvalue(
            {lambda_real, lambda_imag},
            spectral_request.phase_convention);
        if (!select_positive_frequency_mode(
                kinematics,
                ZeroFrequencyModePolicy::exclude)) {
            continue;
        }
        saw_positive_frequency = true;
        ++result.positive_frequency_candidate_count;
        if (result.positive_frequency_candidate_count == 1) {
            result.min_candidate_frequency_hz = kinematics.frequency_hz;
            result.max_candidate_frequency_hz = kinematics.frequency_hz;
        } else {
            result.min_candidate_frequency_hz = std::min(
                result.min_candidate_frequency_hz,
                kinematics.frequency_hz);
            result.max_candidate_frequency_hz = std::max(
                result.max_candidate_frequency_hz,
                kinematics.frequency_hz);
        }
        if (filter_window &&
            (kinematics.frequency_hz < spectral_request.frequency_min_hz ||
             kinematics.frequency_hz > spectral_request.frequency_max_hz)) {
            continue;
        }
        saw_window_candidate = true;
        ++result.frequency_window_candidate_count;
        std::vector<Complex> split_eigenvector;
        if (!copy_native_floquet_eigenvector(xr, xi, split_dimension, split_eigenvector)) {
            saw_mode_vector_failure = true;
            ++result.mode_vector_failure_count;
            continue;
        }
        const std::vector<Complex> q = physical_complex_vector_from_split(
            split_eigenvector,
            operator_view.q_complex_dof_count);
        const double q_norm = complex_vector_norm(q);
        const double split_norm = complex_vector_norm(split_eigenvector);
        if (q.size() != static_cast<std::size_t>(operator_view.q_complex_dof_count) ||
            !std::isfinite(q_norm) ||
            !(q_norm > std::numeric_limits<double>::epsilon()) ||
            (b_is_damped &&
             q_norm / std::max(split_norm, std::numeric_limits<double>::min()) <=
                 std::sqrt(std::numeric_limits<double>::epsilon()))) {
            saw_mode_vector_failure = true;
            ++result.mode_vector_failure_count;
            continue;
        }
        std::vector<Complex> phi;
        if (!solve_native_floquet_phi_for_physical_mode(&context, xr, xi, phi)) {
            saw_phi_failure = true;
            ++result.potential_reconstruction_failure_count;
            continue;
        }
        const Complex lambda(lambda_real, lambda_imag);
        const double magnetic_residual = floquet_magnetic_residual(
            operator_view, q, phi, lambda);
        const double unprojected_magnetic_residual =
            floquet_magnetic_residual(
                operator_view,
                q,
                phi,
                Complex(
                    -static_cast<double>(context.phase_sign) * rotated_imaginary,
                    lambda_imag));
        const double potential_residual = floquet_potential_residual(
            operator_view, q, phi);
        FloquetFullDescriptorDiagnostics full_descriptor{};
#if FULLMAG_HAS_MFEM_STACK
        const double full_certificate_tolerance = std::min(
            static_cast<double>(eigen_tolerance),
            kFloquetPotentialResidualTolerance);
        full_descriptor = certify_floquet_full_descriptor(
            operator_view,
            q,
            phi,
            lambda,
            full_certificate_tolerance);
#endif
        const bool full_descriptor_required =
            operator_view.full_descriptor_assembly != nullptr;
        const double eps_normalized_absolute_residual =
            static_cast<double>(eps_absolute_residual);
        bool residual_components_finite =
            std::isfinite(eps_normalized_absolute_residual) &&
            std::isfinite(magnetic_residual) &&
            std::isfinite(potential_residual);
        double residual = residual_components_finite
            ? std::max({magnetic_residual, potential_residual})
            : std::numeric_limits<double>::infinity();
        if (full_descriptor_required) {
            if (!full_descriptor.available) {
                saw_descriptor_failure = true;
                residual_components_finite = false;
                residual = std::numeric_limits<double>::infinity();
            } else {
                const double full_residual = std::max({
                    full_descriptor.magnetic_relative_residual,
                    full_descriptor.potential_relative_residual,
                    full_descriptor.scalar_phase_seam_relative_residual,
                    full_descriptor.tangent_frame_seam_relative_residual,
                    full_descriptor.cartesian_magnetic_seam_relative_residual,
                    full_descriptor.equilibrium_pair_relative_residual});
                residual_components_finite =
                    residual_components_finite && std::isfinite(full_residual) &&
                    full_descriptor.full_descriptor_certified;
                residual = residual_components_finite
                    ? std::max(residual, full_residual)
                    : std::numeric_limits<double>::infinity();
            }
        }
        const auto update_residual_max = [](double candidate, double &maximum) {
            if (!std::isfinite(candidate)) {
                maximum = std::numeric_limits<double>::infinity();
            } else if (std::isnan(maximum)) {
                maximum = candidate;
            } else if (std::isfinite(maximum)) {
                maximum = std::max(maximum, candidate);
            }
        };
        update_residual_max(
            eps_normalized_absolute_residual,
            result.max_eps_normalized_absolute_residual);
        update_residual_max(
            magnetic_residual,
            result.max_floquet_magnetic_relative_residual);
        update_residual_max(
            potential_residual,
            result.max_floquet_potential_relative_residual);
        const bool first_residual_candidate =
            result.residual_evaluation_candidate_count == 0;
        const bool residual_is_worse = std::isfinite(residual)
            ? std::isfinite(result.max_candidate_relative_residual) &&
                  residual > result.max_candidate_relative_residual
            : std::isfinite(result.max_candidate_relative_residual);
        if (first_residual_candidate || residual_is_worse) {
            result.worst_candidate_frequency_hz = kinematics.frequency_hz;
            result.worst_candidate_eps_normalized_absolute_residual =
                eps_normalized_absolute_residual;
            result.worst_candidate_floquet_magnetic_relative_residual =
                magnetic_residual;
            result.worst_candidate_floquet_potential_relative_residual =
                potential_residual;
            result.worst_candidate_unprojected_magnetic_relative_residual =
                unprojected_magnetic_residual;
            result.worst_candidate_rotated_imaginary_rad_s =
                rotated_imaginary;
            result.worst_candidate_q_projection_ratio =
                q_norm / std::max(split_norm, std::numeric_limits<double>::min());
        }
        ++result.residual_evaluation_candidate_count;
        if (std::isfinite(residual)) {
            if (std::isnan(result.max_candidate_relative_residual)) {
                result.max_candidate_relative_residual = residual;
            } else if (std::isfinite(result.max_candidate_relative_residual)) {
                result.max_candidate_relative_residual = std::max(
                    result.max_candidate_relative_residual,
                    residual);
            }
        } else {
            result.max_candidate_relative_residual =
                std::numeric_limits<double>::infinity();
        }
        if (!std::isfinite(residual) || residual > eigen_tolerance) {
            saw_residual_rejection = true;
            ++result.residual_rejection_count;
            continue;
        }
        Candidate candidate{};
        // Production shared-domain solves must also pass the independently
        // reconstructed weak-form and periodic seam checks. Direct sparse
        // fixtures without full assembly data remain explicitly uncertified.
        candidate.mode.floquet_descriptor_certified =
            full_descriptor.full_descriptor_certified;
        candidate.mode.floquet_seam_frame_certified =
            full_descriptor.seam_frame_certified;
        candidate.mode.floquet_gauge_policy_satisfied =
            full_descriptor.gauge_policy_satisfied;
        if (operator_view.boundary_kind != nullptr) {
            std::strncpy(
                candidate.mode.floquet_poisson_boundary_kind.data(),
                operator_view.boundary_kind,
                candidate.mode.floquet_poisson_boundary_kind.size() - 1u);
        }
        if (operator_view.gauge_policy != nullptr) {
            std::strncpy(
                candidate.mode.floquet_poisson_gauge_policy.data(),
                operator_view.gauge_policy,
                candidate.mode.floquet_poisson_gauge_policy.size() - 1u);
        }
        candidate.mode.floquet_magnetic_residual = magnetic_residual;
        candidate.mode.floquet_potential_residual = potential_residual;
        candidate.mode.floquet_full_magnetic_residual =
            full_descriptor.magnetic_relative_residual;
        candidate.mode.floquet_full_potential_residual =
            full_descriptor.potential_relative_residual;
        candidate.mode.floquet_scalar_phase_seam_residual =
            full_descriptor.scalar_phase_seam_relative_residual;
        candidate.mode.floquet_tangent_frame_seam_residual =
            full_descriptor.tangent_frame_seam_relative_residual;
        candidate.mode.floquet_cartesian_seam_residual =
            full_descriptor.cartesian_magnetic_seam_relative_residual;
        candidate.mode.floquet_equilibrium_pair_residual =
            full_descriptor.equilibrium_pair_relative_residual;
        candidate.mode.floquet_potential_real_split = std::move(phi);
        candidate.mode.eigenpair_index = static_cast<int>(index);
        double published_lambda_real = lambda_real;
        if (operator_view.perturbative_damping &&
            operator_view.d_qq != nullptr &&
            operator_view.b_qq != nullptr &&
            operator_view.d_qq->row_count == operator_view.q_complex_dof_count &&
            operator_view.b_qq->row_count == operator_view.q_complex_dof_count) {
            const std::vector<Complex> d_q =
                complex_csr_matvec(*operator_view.d_qq, q);
            const std::vector<Complex> b_q =
                complex_csr_matvec(*operator_view.b_qq, q);
            Complex d_quad(0.0, 0.0);
            Complex b_quad(0.0, 0.0);
            for (std::size_t i = 0; i < q.size(); ++i) {
                d_quad += std::conj(q[i]) * d_q[i];
                b_quad += std::conj(q[i]) * b_q[i];
            }
            const double b_imag = std::abs(b_quad.imag());
            if (std::isfinite(d_quad.real()) && std::isfinite(b_imag) &&
                b_imag > 1.0e-300 && kinematics.omega_rad_s > 0.0) {
                const double gamma_rate =
                    kinematics.omega_rad_s * std::max(0.0, d_quad.real()) / b_imag;
                if (std::isfinite(gamma_rate)) {
                    published_lambda_real = -gamma_rate;
                }
            }
        }
        candidate.mode.lambda_real = published_lambda_real;
        candidate.mode.lambda_imag = lambda_imag;
        candidate.mode.frequency_hz = kinematics.frequency_hz;
        candidate.mode.relative_residual = residual;
        candidate.mode.mode_vector = q;
        candidate.mode.floquet_mode_vector_physical_complex = true;
        candidate.target_distance =
            std::abs(kinematics.omega_rad_s - target_omega);
        candidates.push_back(std::move(candidate));
    }
    if (cancellation_context_owner->cancel_requested != nullptr &&
        cancellation_context_owner->cancel_requested(
            cancellation_context_owner->user_data) != 0) {
        result.eps_cancellation_observed = true;
    }
    if (candidates.empty() &&
        (!saw_residual_rejection || saw_phi_failure ||
         saw_eigenpair_evaluation_failure || saw_mode_vector_failure ||
         saw_descriptor_failure)) {
        if (result.eps_cancellation_observed) {
            result.status = "cancelled";
            result.unsupported_reason = "user_cancelled";
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        if (converged_reason == EPS_DIVERGED_ITS &&
            !saw_phi_failure && !saw_eigenpair_evaluation_failure &&
            !saw_mode_vector_failure && !saw_descriptor_failure) {
            result.status = "partial";
            result.unsupported_reason =
                "floquet_nev_refill_outer_iteration_budget_exhausted";
            destroy_all();
            close_local_state_before_return();
            return result;
        }
        result.status = "solve_error";
        if (converged_eigenpair_count == 0 && converged_reason < 0) {
            result.unsupported_reason = converged_reason == EPS_DIVERGED_ITS
                ? "floquet_slepc_iteration_limit_reached"
                : "floquet_slepc_no_converged_eigenpairs";
        } else if (!saw_positive_frequency) {
            result.unsupported_reason = "no_positive_frequency_eigenpair";
        } else if (filter_window && !saw_window_candidate) {
            result.unsupported_reason = "no_positive_frequency_eigenpair_in_window";
        } else if (saw_phi_failure) {
            result.unsupported_reason = "floquet_potential_reconstruction_failed";
        } else if (saw_eigenpair_evaluation_failure) {
            result.unsupported_reason = "floquet_slepc_eigenpair_evaluation_failed";
        } else if (saw_mode_vector_failure) {
            result.unsupported_reason = "floquet_slepc_mode_vector_failed";
        } else if (saw_descriptor_failure) {
            result.unsupported_reason = "floquet_full_descriptor_unavailable";
        } else if (saw_residual_rejection) {
            result.unsupported_reason = "floquet_original_descriptor_residual_not_met";
        } else {
            result.unsupported_reason = "no_accepted_positive_frequency_mode";
        }
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    detail::FloquetModalCandidateFinalization finalization =
        detail::finalize_certified_floquet_candidates(
            std::move(candidates),
            operator_view.q_complex_dof_count,
            operator_view.positive_tangent_mass,
            static_cast<std::size_t>(std::max(
                1, spectral_request.requested_mode_count)));
    if (!finalization.success) {
        result.status = "solve_error";
        result.unsupported_reason = finalization.failure_reason;
        destroy_all();
        close_local_state_before_return();
        return result;
    }

    result.accepted_modes.clear();
    result.max_relative_residual = 0.0;
    result.accepted_modes.reserve(finalization.accepted_candidates.size());
    for (Candidate &candidate : finalization.accepted_candidates) {
        result.max_relative_residual = std::max(
            result.max_relative_residual,
            candidate.mode.relative_residual);
        result.accepted_modes.push_back(std::move(candidate.mode));
    }
    result.accepted_mode_count = static_cast<int>(result.accepted_modes.size());
    result.eps_finalized_attempt_number = result.eps_attempt_count;
    result.eps_finalized_nev = static_cast<int>(std::min<PetscInt>(
        attempt_resolved_nev,
        result_int_max));
    result.eps_unique_certified_mode_count = result.accepted_mode_count;
    if (result.eps_attempt_count == 1) {
        // Cache the certified count only after this attempt's actual pool has
        // passed the original descriptor and positive-mass finalizer.
        result.eps_first_attempt_unique_certified_mode_count =
            result.eps_unique_certified_mode_count;
        result.eps_first_attempt_unique_certified_mode_count_available = true;
    }
    if (!result.accepted_modes.empty()) {
        const SLEPcModalAcceptedMode &first = result.accepted_modes.front();
        result.selected_eigenpair_index = first.eigenpair_index;
        result.lambda_real = first.lambda_real;
        result.lambda_imag = first.lambda_imag;
        result.frequency_hz = first.frequency_hz;
        result.relative_residual = first.relative_residual;
    } else {
        result.selected_eigenpair_index = -1;
        result.lambda_real = 0.0;
        result.lambda_imag = 0.0;
        result.frequency_hz = 0.0;
        result.relative_residual = 0.0;
    }

    const bool cancellation_now = detail::floquet_cancellation_is_observed(
        result.eps_cancellation_observed,
        cancellation_context_owner->observed,
        spectral_request.cancel_requested != nullptr &&
            spectral_request.cancel_requested(
                spectral_request.cancel_user_data) != 0);
    if (cancellation_now) {
        result.eps_cancellation_observed = true;
        result.ok = false;
        result.status = "cancelled";
        result.unsupported_reason = "user_cancelled";
        destroy_all();
        close_local_state_before_return();
        return result;
    }
    const PetscInt requested_certified_modes = std::max<PetscInt>(
        1, static_cast<PetscInt>(spectral_request.requested_mode_count));
    if (static_cast<PetscInt>(result.accepted_mode_count) >=
        requested_certified_modes) {
        result.ok = true;
        result.status = "ok";
        result.unsupported_reason = "";
        destroy_all();
        close_local_state_before_return();
        return result;
    }

    const bool hard_candidate_failure =
        saw_phi_failure || saw_eigenpair_evaluation_failure ||
        saw_mode_vector_failure || saw_descriptor_failure;
    const bool refill_candidate_pool_available =
        saw_window_candidate || saw_residual_rejection;
    const bool eps_reason_allows_refill =
        converged_reason > 0 && converged_reason != EPS_CONVERGED_USER;
    const bool iteration_budget_remains =
        cumulative_outer_iterations < total_outer_iteration_budget;
    if (!hard_candidate_failure &&
        refill_candidate_pool_available &&
        eps_reason_allows_refill &&
        iteration_budget_remains &&
        current_nev < legal_nev_cap) {
        const PetscInt next_nev = current_nev > legal_nev_cap / 2
            ? legal_nev_cap
            : static_cast<PetscInt>(current_nev * 2);
        if (next_nev > current_nev &&
            next_nev <= legal_nev_cap &&
            next_nev < ncv &&
            next_nev < split_dimension) {
            const bool cleanup_succeeded = destroy_all();
            if (!detail::floquet_eps_cleanup_allows_refill(
                    cleanup_succeeded,
                    eps != nullptr)) {
                result.ok = false;
                if (result.status == nullptr ||
                    std::strcmp(result.status, "solve_error") != 0) {
                    result.status = "solve_error";
                    result.unsupported_reason =
                        "floquet_eps_refill_cleanup_failed";
                }
                close_local_state_before_return();
                return result;
            }
            current_nev = next_nev;
            continue;
        }
    }

    result.ok = false;
    if (hard_candidate_failure) {
        result.status = "solve_error";
        result.unsupported_reason = saw_phi_failure
            ? "floquet_potential_reconstruction_failed"
            : saw_descriptor_failure
                ? "floquet_full_descriptor_unavailable"
                : saw_mode_vector_failure
                    ? "floquet_slepc_mode_vector_failed"
                    : "floquet_slepc_eigenpair_evaluation_failed";
    } else if (result.accepted_modes.empty() && saw_residual_rejection) {
        // R-7: Never mask total residual certification failure as "partial".
        result.status = "solve_error";
        result.unsupported_reason = "floquet_original_descriptor_residual_not_met";
    } else {
        result.status = "partial";
        result.unsupported_reason =
            converged_reason == EPS_DIVERGED_ITS || !iteration_budget_remains
                ? "floquet_nev_refill_outer_iteration_budget_exhausted"
                : current_nev >= legal_nev_cap
                    ? "floquet_nev_refill_dimension_limit_reached"
                    : converged_reason <= 0
                        ? "floquet_nev_refill_eps_stopped_without_convergence"
                        : "floquet_nev_refill_insufficient_certified_modes";
    }
    destroy_all();
    close_local_state_before_return();
    return result;
    }
#endif
}

const char *floquet_modal_solver_model() noexcept
{
    return "floquet_real_frequency_slepc";
}

// The inertia query has just factored D H_sigma D for this wave vector.
// Applying that inverse to [D B v, 0] yields both trial fields. The omitted
// scalar i * operator_scale is immaterial after column normalization.
bool apply_bdmm_shift(
    FloquetSharedDomainSparseModalSolveContext &context,
    const std::vector<std::complex<double>> &rhs,
    std::vector<std::complex<double>> &q,
    std::vector<std::complex<double>> &phi)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC && defined(PETSC_HAVE_MUMPS) && !defined(PETSC_USE_COMPLEX)
    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    auto *state = static_cast<ReusableFloquetWindowState *>(context.opaque);
    if (!state || state->invalidated || state->eps_lifetime_unsafe ||
        fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) return false;
    auto *factor = state->reusable_augmented_shift.get();
    if (!factor || !factor->inertia_valid || !factor->symmetric_ldlt ||
        !factor->ksp || !factor->rhs || !factor->solution ||
        factor->split_q_count != static_cast<PetscInt>(2 * rhs.size()) ||
        factor->phi_count <= 0 || factor->phi_count % 2 != 0 ||
        factor->dimension != factor->split_q_count + factor->phi_count ||
        factor->equilibration.size() != static_cast<std::size_t>(factor->dimension)) return false;
    const auto &d = factor->equilibration;
    const auto n = rhs.size();
    q.resize(n);
    phi.resize(static_cast<std::size_t>(factor->phi_count / 2));
    PetscScalar *b = nullptr;
    if (VecGetArray(factor->rhs, &b)) return false;
    for (std::size_t i = 0; i < n; ++i) {
        b[i] = d[i] * rhs[i].real();
        b[i + n] = d[i + n] * rhs[i].imag();
    }
    std::fill(b + 2 * n, b + d.size(), 0.);
    if (VecRestoreArray(factor->rhs, &b)) return false;
    KSPConvergedReason reason = KSP_CONVERGED_ITERATING;
    if (KSPSolve(factor->ksp, factor->rhs, factor->solution) ||
        KSPGetConvergedReason(factor->ksp, &reason) || reason <= 0) return false;
    ++factor->apply_count;

    const PetscScalar *x = nullptr;
    if (VecGetArrayRead(factor->solution, &x)) return false;
    const auto unpack = [&](std::size_t start, std::vector<Complex> &field) {
        for (std::size_t i = 0; i < field.size(); ++i) {
            const auto r = start + i;
            const auto im = r + field.size();
            field[i] = Complex{d[r] * x[r], d[im] * x[im]};
        }
    };
    unpack(0, q);
    unpack(2 * n, phi);
    return VecRestoreArrayRead(factor->solution, &x) == 0;
#else
    (void)context; (void)rhs; (void)q; (void)phi;
    return false;
#endif
}

bool certify_bdmm_ritz_mode(
    const FloquetSharedDomainSparseModalOperator &op,
    std::vector<std::complex<double>> q,
    std::vector<std::complex<double>> phi,
    double omega, double tolerance, SLEPcModalAcceptedMode &mode)
{
#if FULLMAG_HAS_MFEM_STACK
    // LAPACK returns an energy-normalized Ritz vector. Scale both fields by
    // the same number before the descriptor checks and modal publication.
    const double amplitude = complex_vector_norm(q);
    if (!(amplitude > 0.) || !std::isfinite(amplitude)) return false;
    for (auto &value : q) value /= amplitude;
    for (auto &value : phi) value /= amplitude;
    const Complex lambda{0., omega};
    const double magnetic = floquet_magnetic_residual(op, q, phi, lambda);
    if (!std::isfinite(magnetic) || magnetic > tolerance) return false;
    const double potential = floquet_potential_residual(op, q, phi);
    if (!std::isfinite(potential) || potential > tolerance) return false;
    const auto full = certify_floquet_full_descriptor(op, q, phi, lambda, tolerance);
    if (!full.full_descriptor_certified || !full.seam_frame_certified ||
        !full.gauge_policy_satisfied) return false;
    mode.floquet_descriptor_certified = true;
    mode.floquet_seam_frame_certified = true;
    mode.floquet_gauge_policy_satisfied = true;
    mode.floquet_mode_vector_physical_complex = true;
    if (op.boundary_kind) {
        std::snprintf(mode.floquet_poisson_boundary_kind.data(),
                      mode.floquet_poisson_boundary_kind.size(), "%s", op.boundary_kind);
    }
    if (op.gauge_policy) {
        std::snprintf(mode.floquet_poisson_gauge_policy.data(),
                      mode.floquet_poisson_gauge_policy.size(), "%s", op.gauge_policy);
    }
    mode.floquet_magnetic_residual = magnetic;
    mode.floquet_potential_residual = potential;
    mode.floquet_full_magnetic_residual = full.magnetic_relative_residual;
    mode.floquet_full_potential_residual = full.potential_relative_residual;
    mode.floquet_scalar_phase_seam_residual = full.scalar_phase_seam_relative_residual;
    mode.floquet_tangent_frame_seam_residual = full.tangent_frame_seam_relative_residual;
    mode.floquet_cartesian_seam_residual = full.cartesian_magnetic_seam_relative_residual;
    mode.floquet_equilibrium_pair_residual = full.equilibrium_pair_relative_residual;
    mode.relative_residual = std::max({
        magnetic, potential, full.magnetic_relative_residual, full.potential_relative_residual,
        full.scalar_phase_seam_relative_residual, full.tangent_frame_seam_relative_residual,
        full.cartesian_magnetic_seam_relative_residual, full.equilibrium_pair_relative_residual});
    mode.lambda_imag = omega;
    mode.frequency_hz = map_eigenvalue(
        {0., omega}, FrequencyDomainPhaseConvention::exp_i_omega_t).frequency_hz;
    mode.mode_vector = std::move(q);
    mode.floquet_potential_real_split = std::move(phi);
    return std::isfinite(mode.relative_residual) && mode.relative_residual <= tolerance;
#else
    (void)op; (void)q; (void)phi; (void)omega; (void)tolerance; (void)mode;
    return false;
#endif
}

bool query_floquet_shared_domain_sylvester_inertia(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    FrequencyDomainPhaseConvention phase_convention,
    double frequency_hz,
    FloquetSharedDomainSparseModalSolveContext *reuse_context,
    std::int64_t *out_n_neg_complex,
    std::uint64_t *out_symbolic_count,
    std::uint64_t *out_numeric_count,
    bool allow_jitter) noexcept
{
#if !FULLMAG_FEM_WITH_SLEPC || defined(PETSC_USE_COMPLEX)
    (void)allow_jitter;
    (void)operator_view;
    (void)phase_convention;
    (void)frequency_hz;
    (void)reuse_context;
    (void)out_n_neg_complex;
    (void)out_symbolic_count;
    (void)out_numeric_count;
    return false;
#else
    if (out_n_neg_complex == nullptr || !std::isfinite(frequency_hz) ||
        frequency_hz < 0.0 || !floquet_augmented_shift_solver_enabled() ||
        operator_view.a_qq == nullptr || operator_view.b_qq == nullptr ||
        operator_view.a_qphi == nullptr || operator_view.a_phiq == nullptr ||
        operator_view.p == nullptr ||
        operator_view.q_complex_dof_count == 0u ||
        operator_view.phi_dof_count == 0u ||
        !std::isfinite(operator_view.mu0_T_m_A) ||
        operator_view.mu0_T_m_A <= 0.0) {
        return false;
    }

    const std::lock_guard<std::mutex> lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        return false;
    }
    PetscBool petsc_finalized = PETSC_FALSE;
    if (PetscFinalized(&petsc_finalized) != 0 || petsc_finalized == PETSC_TRUE) {
        return false;
    }
    PetscBool slepc_initialized = PETSC_FALSE;
    if (SlepcInitialized(&slepc_initialized) != 0) {
        return false;
    }
    if (!slepc_initialized && SlepcInitializeNoArguments() != 0) {
        return false;
    }

    const int requested_phase_sign =
        phase_convention == FrequencyDomainPhaseConvention::exp_i_omega_t ? 1 : -1;
    ReusableFloquetWindowStateOwner local_state_owner;
    ReusableFloquetWindowState *state = nullptr;
    if (reuse_context != nullptr) {
        if (reuse_context->opaque == nullptr) {
            auto *created = new (std::nothrow) ReusableFloquetWindowState{};
            if (created == nullptr) {
                return false;
            }
            fullmag::fem::runtime::register_petsc_slepc_live_cpu_graph_locked();
            created->live_cpu_graph_registered = true;
            reuse_context->opaque = created;
        }
        state = static_cast<ReusableFloquetWindowState *>(reuse_context->opaque);
        if (state->invalidated || state->eps_lifetime_unsafe) {
            return false;
        }
    } else {
        local_state_owner.reset(new (std::nothrow) ReusableFloquetWindowState{});
        if (!local_state_owner) {
            return false;
        }
        state = local_state_owner.get();
    }

    auto to_complex_view = [](const PoissonAirboxSharedDomainComplexCsrMatrix &m) noexcept
        -> ComplexCsrMatrixView {
        ComplexCsrMatrixView v{};
        v.row_count = m.row_count;
        v.column_count = m.column_count;
        v.row_offsets = m.row_offsets.data();
        v.column_indices = m.column_indices.empty() ? nullptr : m.column_indices.data();
        v.values = m.values.empty() ? nullptr : m.values.data();
        return v;
    };
    FloquetAugmentedShiftProblem aug_problem{};
    aug_problem.a_qq = to_complex_view(*operator_view.a_qq);
    aug_problem.b_qq = to_complex_view(*operator_view.b_qq);
    aug_problem.a_qphi = to_complex_view(*operator_view.a_qphi);
    aug_problem.a_phiq = to_complex_view(*operator_view.a_phiq);
    aug_problem.p = to_complex_view(*operator_view.p);
    aug_problem.q_complex_count = operator_view.q_complex_dof_count;
    aug_problem.phi_complex_count = operator_view.phi_dof_count;
    aug_problem.phase_sign = requested_phase_sign;
    aug_problem.mu0_t_m_a = operator_view.mu0_T_m_A;

    if (state->reusable_augmented_shift == nullptr) {
        state->reusable_augmented_shift.reset(new (std::nothrow) AugmentedShiftSolver{});
        if (state->reusable_augmented_shift == nullptr) {
            return false;
        }
    }
    const double max_a = augmented_shift_detail::complex_csr_max_abs(aug_problem.a_qq);
    const double max_b = augmented_shift_detail::complex_csr_max_abs(aug_problem.b_qq);
    const double omega_ref = omega_rad_s_from_frequency_hz(std::max(1.0, frequency_hz));
    const double scale_ref = std::max({max_a, max_b, omega_ref * max_b, 1.0e-30});
    const double operator_scale = 1.0 / scale_ref;

    const bool ok = query_floquet_augmented_shift_inertia(
        aug_problem,
        operator_scale,
        frequency_hz,
        state->reusable_augmented_shift.get(),
        out_n_neg_complex,
        allow_jitter);
    // Invalidate cached SLEPc shift tuple so the next shift-invert solve
    // updates values for its exact normalization scale while keeping the
    // MUMPS METIS symbolic ordering intact.
    state->reusable_augmented_shift_target =
        std::numeric_limits<double>::quiet_NaN();
    state->reusable_augmented_shift_scale = 0.0;
    if (ok) {
        if (out_symbolic_count != nullptr) {
            *out_symbolic_count = state->reusable_augmented_shift->symbolic_analysis_count;
        }
        if (out_numeric_count != nullptr) {
            *out_numeric_count = state->reusable_augmented_shift->numeric_factorization_count;
        }
    }
    return ok;
#endif
}

} // namespace fullmag::fem::frequency_domain
