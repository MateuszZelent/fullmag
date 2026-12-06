#pragma once

#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "cpu/frequency_domain/poisson_airbox_modal_eigen.hpp"

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <limits>
#include <optional>
#include <string_view>
#include <utility>
#include <vector>

namespace fullmag::fem::frequency_domain::gpu {

struct OpenAirboxAugmentedPencil {
    PoissonAirboxSharedDomainComplexCsrMatrix complex_csr;
    std::vector<double> equilibration;
    double potential_row_scale = 0.0;
    // Set for pure_neumann k=0 when one potential DOF is grounded (phi(v0)=0)
    // to remove the 1D constant nullspace while preserving sparsity, Hermiticity,
    // and exact Sylvester inertia.
    std::optional<std::uint32_t> grounded_phi_dof;
};

// Non-owning view over the original phase-reduced complex Floquet blocks.
// Their dimensions define q and phi; their values remain owned by the CPU
// shared-domain assembly result for the duration of assembly/Ritz evaluation.
struct FloquetAirboxAugmentedPencilView {
    const PoissonAirboxSharedDomainComplexCsrMatrix &a_qq;
    const PoissonAirboxSharedDomainComplexCsrMatrix &b_qq;
    const PoissonAirboxSharedDomainComplexCsrMatrix &p;
    const PoissonAirboxSharedDomainComplexCsrMatrix &a_qphi;
    const PoissonAirboxSharedDomainComplexCsrMatrix &a_phiq;
};

namespace augmented_pencil_detail {

inline bool token_is(const char *value, std::string_view expected) noexcept
{
    return value != nullptr && value == expected;
}

inline bool valid_ordered_csr(const CsrMatrixView &block, std::uint64_t rows, std::uint64_t columns) noexcept
{
    if (block.row_count != rows || block.column_count != columns || block.row_offsets == nullptr ||
        block.row_offsets_len != rows + 1 || block.row_offsets[0] != 0 ||
        block.column_indices_len != block.values_len || block.row_offsets[rows] != block.values_len ||
        (block.values_len != 0 && (block.column_indices == nullptr || block.values == nullptr))) {
        return false;
    }
    for (std::uint64_t row = 0; row < rows; ++row) {
        const auto begin = block.row_offsets[row];
        const auto end = block.row_offsets[row + 1];
        if (begin > end || end > block.values_len) {
            return false;
        }
        for (auto entry = begin; entry < end; ++entry) {
            if (block.column_indices[entry] >= columns || !std::isfinite(block.values[entry]) ||
                (entry > begin && block.column_indices[entry - 1] >= block.column_indices[entry])) {
                return false;
            }
        }
    }
    return true;
}

inline bool valid_ordered_complex_csr(
    const PoissonAirboxSharedDomainComplexCsrMatrix &block,
    std::uint64_t rows,
    std::uint64_t columns) noexcept
{
    if (block.row_count != rows || block.column_count != columns ||
        block.row_offsets.size() != rows + 1u || block.row_offsets.empty() ||
        block.row_offsets.front() != 0u ||
        block.column_indices.size() != block.values.size() ||
        block.row_offsets.back() != block.values.size()) {
        return false;
    }
    for (std::uint64_t row = 0; row < rows; ++row) {
        const auto begin = block.row_offsets[static_cast<std::size_t>(row)];
        const auto end = block.row_offsets[static_cast<std::size_t>(row + 1u)];
        if (begin > end || end > block.values.size()) {
            return false;
        }
        for (auto entry = begin; entry < end; ++entry) {
            const auto index = static_cast<std::size_t>(entry);
            const auto value = block.values[index];
            if (block.column_indices[index] >= columns ||
                !std::isfinite(value.real()) || !std::isfinite(value.imag()) ||
                (entry > begin &&
                 block.column_indices[index - 1u] >= block.column_indices[index])) {
                return false;
            }
        }
    }
    return true;
}

inline std::complex<double> complex_csr_value(
    const PoissonAirboxSharedDomainComplexCsrMatrix &matrix,
    std::uint64_t row,
    std::uint32_t column) noexcept
{
    const auto begin = matrix.column_indices.begin() +
        matrix.row_offsets[static_cast<std::size_t>(row)];
    const auto end = matrix.column_indices.begin() +
        matrix.row_offsets[static_cast<std::size_t>(row + 1u)];
    const auto found = std::lower_bound(begin, end, column);
    return found != end && *found == column
        ? matrix.values[static_cast<std::size_t>(found - matrix.column_indices.begin())]
        : std::complex<double>{};
}

inline bool complex_csr_adjoint_identity(
    const PoissonAirboxSharedDomainComplexCsrMatrix &left,
    const PoissonAirboxSharedDomainComplexCsrMatrix &right,
    double adjoint_scale) noexcept
{
    if (!std::isfinite(adjoint_scale) ||
        left.row_count != right.column_count || left.column_count != right.row_count) {
        return false;
    }
    double scale = 0.0;
    for (const auto value : left.values) {
        scale = std::max(scale, std::abs(value));
    }
    for (const auto value : right.values) {
        scale = std::max(scale, std::abs(adjoint_scale * value));
    }
    scale = std::max(scale, std::numeric_limits<double>::min());
    const double tolerance = 256.0 * std::numeric_limits<double>::epsilon() * scale;
    for (std::uint64_t row = 0; row < left.row_count; ++row) {
        for (auto entry = left.row_offsets[static_cast<std::size_t>(row)];
             entry < left.row_offsets[static_cast<std::size_t>(row + 1u)]; ++entry) {
            const auto index = static_cast<std::size_t>(entry);
            const auto column = left.column_indices[index];
            const auto expected = adjoint_scale * std::conj(complex_csr_value(right, column,
                static_cast<std::uint32_t>(row)));
            if (!std::isfinite(std::abs(left.values[index] - expected)) ||
                std::abs(left.values[index] - expected) > tolerance) {
                return false;
            }
        }
    }
    for (std::uint64_t row = 0; row < right.row_count; ++row) {
        for (auto entry = right.row_offsets[static_cast<std::size_t>(row)];
             entry < right.row_offsets[static_cast<std::size_t>(row + 1u)]; ++entry) {
            const auto index = static_cast<std::size_t>(entry);
            const auto column = right.column_indices[index];
            const auto expected = adjoint_scale * std::conj(right.values[index]);
            const auto actual = complex_csr_value(left, column, static_cast<std::uint32_t>(row));
            if (!std::isfinite(std::abs(actual - expected)) ||
                std::abs(actual - expected) > tolerance) {
                return false;
            }
        }
    }
    return true;
}

inline bool equilibrate_and_check_hermitian(OpenAirboxAugmentedPencil &pencil)
{
    auto &matrix = pencil.complex_csr;
    const auto dimension = matrix.row_count;
    auto &scales = pencil.equilibration;
    scales.resize(dimension);
    for (std::uint64_t row = 0; row < dimension; ++row) {
        double norm = 0.0;
        for (auto entry = matrix.row_offsets[row]; entry < matrix.row_offsets[row + 1]; ++entry) {
            norm += std::abs(matrix.values[entry]);
        }
        if (!std::isfinite(norm) || norm <= 0.0) {
            return false;
        }
        scales[row] = 1.0 / std::sqrt(norm);
    }
    for (std::uint64_t row = 0; row < dimension; ++row) {
        for (auto entry = matrix.row_offsets[row]; entry < matrix.row_offsets[row + 1]; ++entry) {
            auto &value = matrix.values[entry];
            value *= scales[row];
            value *= scales[matrix.column_indices[entry]];
        }
    }

    constexpr double tolerance = 128.0 * std::numeric_limits<double>::epsilon();
    for (std::uint32_t row = 0; row < dimension; ++row) {
        for (auto entry = matrix.row_offsets[row]; entry < matrix.row_offsets[row + 1]; ++entry) {
            const auto column = matrix.column_indices[entry];
            const auto first = matrix.column_indices.begin() + matrix.row_offsets[column];
            const auto last = matrix.column_indices.begin() + matrix.row_offsets[column + 1];
            const auto transposed = std::lower_bound(first, last, row);
            const auto opposite = transposed != last && *transposed == row
                ? matrix.values[transposed - matrix.column_indices.begin()]
                : std::complex<double>{};
            const double difference = std::abs(matrix.values[entry] - std::conj(opposite));
            if (!std::isfinite(difference) || difference > tolerance) {
                return false;
            }
        }
    }
    return true;
}

inline bool is_coercive_k0_boundary(const char *boundary_kind) noexcept
{
    return token_is(boundary_kind, "poisson_robin") ||
        token_is(boundary_kind, "poisson_robin_local") ||
        token_is(boundary_kind, "poisson_dtn_robin") ||
        token_is(boundary_kind, "poisson_dirichlet");
}

inline bool valid_phi_mean_weights(const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    if (problem.phi_mean_weights == nullptr ||
        problem.phi_mean_weights_count != problem.phi_dof_count ||
        problem.phi_dof_count < 2u) {
        return false;
    }
    double sum = 0.0;
    for (std::uint64_t i = 0; i < problem.phi_dof_count; ++i) {
        const double w = problem.phi_mean_weights[i];
        if (!std::isfinite(w) || w < 0.0) {
            return false;
        }
        sum += w;
    }
    return std::isfinite(sum) && sum > 0.0;
}

inline double real_csr_value(const CsrMatrixView &matrix, std::uint64_t row, std::uint32_t column) noexcept
{
    const auto begin = matrix.column_indices + matrix.row_offsets[row];
    const auto end = matrix.column_indices + matrix.row_offsets[row + 1u];
    const auto found = std::lower_bound(begin, end, column);
    return found != end && *found == column
        ? matrix.values[static_cast<std::size_t>(found - matrix.column_indices)]
        : 0.0;
}

inline bool real_csr_transpose_identity(
    const CsrMatrixView &left, const CsrMatrixView &right, double scale_factor) noexcept
{
    if (!std::isfinite(scale_factor) ||
        left.row_count != right.column_count || left.column_count != right.row_count) {
        return false;
    }
    double scale = 0.0;
    for (std::uint64_t i = 0; i < left.values_len; ++i) {
        scale = std::max(scale, std::abs(left.values[i]));
    }
    for (std::uint64_t i = 0; i < right.values_len; ++i) {
        scale = std::max(scale, std::abs(scale_factor * right.values[i]));
    }
    scale = std::max(scale, std::numeric_limits<double>::min());
    const double tolerance = 256.0 * std::numeric_limits<double>::epsilon() * scale;
    for (std::uint64_t row = 0; row < left.row_count; ++row) {
        for (auto entry = left.row_offsets[row]; entry < left.row_offsets[row + 1u]; ++entry) {
            const auto col = left.column_indices[entry];
            const double expected = scale_factor * real_csr_value(right, col, static_cast<std::uint32_t>(row));
            if (!std::isfinite(left.values[entry] - expected) ||
                std::abs(left.values[entry] - expected) > tolerance) {
                return false;
            }
        }
    }
    for (std::uint64_t row = 0; row < right.row_count; ++row) {
        for (auto entry = right.row_offsets[row]; entry < right.row_offsets[row + 1u]; ++entry) {
            const auto col = right.column_indices[entry];
            const double expected = scale_factor * right.values[entry];
            const double actual = real_csr_value(left, col, static_cast<std::uint32_t>(row));
            if (!std::isfinite(actual - expected) || std::abs(actual - expected) > tolerance) {
                return false;
            }
        }
    }
    return true;
}

// Verify pure-Neumann constant-vector nullspace (P*1 == 0 and A_qphi*1 == 0)
// and select the potential DOF with largest positive diagonal for ground gauge.
inline std::optional<std::uint32_t> select_pure_neumann_ground_dof(
    const PoissonAirboxEigenBlockProblem &problem) noexcept
{
    const auto q = problem.q_dof_count;
    const auto phi = problem.phi_dof_count;
    if (phi < 2u) {
        return std::nullopt;
    }
    double p_max_norm = 0.0;
    double best_diag = 0.0;
    std::uint32_t best_dof = 0u;
    bool found_diag = false;
    for (std::uint64_t row = 0; row < phi; ++row) {
        double row_abs = 0.0;
        for (auto entry = problem.A_phiphi.row_offsets[row];
             entry < problem.A_phiphi.row_offsets[row + 1u]; ++entry) {
            const double val = problem.A_phiphi.values[entry];
            row_abs += std::abs(val);
            if (problem.A_phiphi.column_indices[entry] == row && val > best_diag) {
                best_diag = val;
                best_dof = static_cast<std::uint32_t>(row);
                found_diag = true;
            }
        }
        p_max_norm = std::max(p_max_norm, row_abs);
    }
    if (!found_diag || !(best_diag > 0.0) || !(p_max_norm > 0.0)) {
        return std::nullopt;
    }
    const double p_tol = 1024.0 * std::numeric_limits<double>::epsilon() * p_max_norm;
    for (std::uint64_t row = 0; row < phi; ++row) {
        double row_sum = 0.0;
        for (auto entry = problem.A_phiphi.row_offsets[row];
             entry < problem.A_phiphi.row_offsets[row + 1u]; ++entry) {
            row_sum += problem.A_phiphi.values[entry];
        }
        if (!std::isfinite(row_sum) || std::abs(row_sum) > p_tol) {
            return std::nullopt;
        }
    }
    double qphi_max_norm = 0.0;
    for (std::uint64_t row = 0; row < q; ++row) {
        double row_abs = 0.0;
        for (auto entry = problem.A_qphi.row_offsets[row];
             entry < problem.A_qphi.row_offsets[row + 1u]; ++entry) {
            row_abs += std::abs(problem.A_qphi.values[entry]);
        }
        qphi_max_norm = std::max(qphi_max_norm, row_abs);
    }
    if (qphi_max_norm > 0.0) {
        const double qphi_tol = 1024.0 * std::numeric_limits<double>::epsilon() * qphi_max_norm;
        for (std::uint64_t row = 0; row < q; ++row) {
            double row_sum = 0.0;
            for (auto entry = problem.A_qphi.row_offsets[row];
                 entry < problem.A_qphi.row_offsets[row + 1u]; ++entry) {
                row_sum += problem.A_qphi.values[entry];
            }
            if (!std::isfinite(row_sum) || std::abs(row_sum) > qphi_tol) {
                return std::nullopt;
            }
        }
    }
    return best_dof;
}

inline bool validate_k0_problem_metadata(
    const PoissonAirboxEigenBlockProblem &problem,
    bool allow_periodic_k0,
    bool &is_pure_neumann_k0) noexcept
{
    constexpr auto limit = static_cast<std::uint64_t>(std::numeric_limits<std::int32_t>::max());
    const auto q = problem.q_dof_count;
    const auto phi = problem.phi_dof_count;
    is_pure_neumann_k0 = false;
    if (q == 0 || phi == 0 || phi > limit || q > limit - phi ||
        !problem.k0_only || !problem.alpha_zero_required || !problem.real_fem_blocks) {
        return false;
    }
    const bool open_k0 = token_is(problem.demag_kind, "open_airbox_k0") &&
        problem.magnetic_pair_count == 0 && problem.airbox_pair_count == 0;
    const bool periodic_k0 = allow_periodic_k0 &&
        token_is(problem.demag_kind, "periodic_airbox_k0") &&
        problem.magnetic_pair_count > 0 && problem.airbox_pair_count > 0;
    if (!open_k0 && !periodic_k0) {
        return false;
    }
    if (is_coercive_k0_boundary(problem.outer_boundary_kind)) {
        const bool needs_positive_beta = periodic_k0 &&
            (token_is(problem.outer_boundary_kind, "poisson_robin") ||
             token_is(problem.outer_boundary_kind, "poisson_robin_local") ||
             token_is(problem.outer_boundary_kind, "poisson_dtn_robin"));
        if (needs_positive_beta && (!std::isfinite(problem.robin_beta) || problem.robin_beta <= 0.0)) {
            return false;
        }
        return problem.phi_mean_weights_count == 0 && token_is(problem.gauge_policy, "none");
    }
    if (periodic_k0 && token_is(problem.outer_boundary_kind, "pure_neumann")) {
        if (!token_is(problem.gauge_policy, "mean_zero_augmented") ||
            !valid_phi_mean_weights(problem)) {
            return false;
        }
        is_pure_neumann_k0 = true;
        return true;
    }
    return false;
}

inline std::optional<OpenAirboxAugmentedPencil> assemble_real_airbox_augmented_pencil_impl(
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double shifted_mass_coefficient,
    double mu0,
    bool allow_periodic_k0)
{
    constexpr auto limit = static_cast<std::uint64_t>(std::numeric_limits<std::int32_t>::max());
    const auto q = problem.q_dof_count;
    const auto phi = problem.phi_dof_count;
    bool is_pure_neumann_k0 = false;
    if (!validate_k0_problem_metadata(problem, allow_periodic_k0, is_pure_neumann_k0) ||
        !std::isfinite(operator_scale) || operator_scale <= 0.0 ||
        !std::isfinite(shifted_mass_coefficient) || !std::isfinite(mu0) || mu0 <= 0.0 ||
        !valid_ordered_csr(problem.A_qq, q, q) || !valid_ordered_csr(problem.B_qq, q, q) ||
        !valid_ordered_csr(problem.A_qphi, q, phi) || !valid_ordered_csr(problem.A_phiq, phi, q) ||
        !valid_ordered_csr(problem.A_phiphi, phi, phi)) {
        return std::nullopt;
    }

    std::optional<std::uint32_t> grounded_dof;
    double grounded_diag = 0.0;
    if (is_pure_neumann_k0) {
        grounded_dof = select_pure_neumann_ground_dof(problem);
        if (!grounded_dof.has_value()) {
            return std::nullopt;
        }
        grounded_diag = real_csr_value(problem.A_phiphi, *grounded_dof, *grounded_dof);
        if (!std::isfinite(grounded_diag) || grounded_diag <= 0.0) {
            return std::nullopt;
        }
    }

    OpenAirboxAugmentedPencil result;
    result.potential_row_scale = -operator_scale * mu0;
    result.grounded_phi_dof = grounded_dof;
    if (!std::isfinite(result.potential_row_scale) || result.potential_row_scale == 0.0) {
        return std::nullopt;
    }
    auto &matrix = result.complex_csr;
    matrix.row_count = matrix.column_count = q + phi;
    matrix.row_offsets.reserve(q + phi + 1);
    matrix.row_offsets.push_back(0);

    const auto append_structural = [&matrix](std::uint32_t column, std::complex<double> value) {
        matrix.column_indices.push_back(column);
        matrix.values.push_back(value);
    };
    const auto append_nonzero = [&matrix](std::uint32_t column, std::complex<double> value) {
        if (value != std::complex<double>{}) {
            matrix.column_indices.push_back(column);
            matrix.values.push_back(value);
        }
    };
    const auto append_real_row = [&append_nonzero](
        const CsrMatrixView &block, std::uint64_t row, std::uint32_t offset, double scale,
        std::optional<std::uint32_t> skip_column = std::nullopt) {
        for (auto entry = block.row_offsets[row]; entry < block.row_offsets[row + 1]; ++entry) {
            const auto col = block.column_indices[entry];
            if (skip_column.has_value() && col == *skip_column) {
                continue;
            }
            append_nonzero(offset + col, scale * block.values[entry]);
        }
    };
    const auto commit_row = [&] {
        if (matrix.values.size() > limit) {
            return false;
        }
        matrix.row_offsets.push_back(static_cast<std::uint32_t>(matrix.values.size()));
        return true;
    };
    const auto &a = problem.A_qq;
    const auto &b = problem.B_qq;
    const auto q_offset = static_cast<std::uint32_t>(q);
    for (std::uint64_t row = 0; row < q; ++row) {
        auto ai = a.row_offsets[row];
        auto bi = b.row_offsets[row];
        const auto a_end = a.row_offsets[row + 1];
        const auto b_end = b.row_offsets[row + 1];
        while (ai < a_end || bi < b_end) {
            const auto ac = ai < a_end ? a.column_indices[ai] : q_offset;
            const auto bc = bi < b_end ? b.column_indices[bi] : q_offset;
            const auto column = std::min(ac, bc);
            const bool has_a = ac == column;
            const bool has_b = bc == column;
            const double a_raw = has_a ? a.values[ai++] : 0.0;
            const double b_raw = has_b ? b.values[bi++] : 0.0;
            // Preserve the shift-invariant structural union of nonzero A_qq and B_qq
            // entries so CUDSS_PHASE_ANALYSIS can be reused across all shifts including 0.
            if (a_raw != 0.0 || b_raw != 0.0) {
                append_structural(column, {operator_scale * a_raw, -shifted_mass_coefficient * b_raw});
            }
        }
        append_real_row(problem.A_qphi, row, q_offset, operator_scale, grounded_dof);
        if (!commit_row()) {
            return std::nullopt;
        }
    }
    for (std::uint64_t row = 0; row < phi; ++row) {
        if (grounded_dof.has_value() && row == *grounded_dof) {
            append_structural(q_offset + *grounded_dof,
                              {result.potential_row_scale * grounded_diag, 0.0});
        } else {
            append_real_row(problem.A_phiq, row, 0, result.potential_row_scale);
            append_real_row(problem.A_phiphi, row, q_offset, result.potential_row_scale, grounded_dof);
        }
        if (!commit_row()) {
            return std::nullopt;
        }
    }
    if (!equilibrate_and_check_hermitian(result)) {
        return std::nullopt;
    }
    return result;
}

} // namespace augmented_pencil_detail

// Q is the native complex tangent coordinate. With s = operator_scale and
// c = shifted_mass_coefficient the magnetic block is s*A_qq - i*c*B_qq.
// Multiplying the potential rows by -s*mu0 makes the reciprocal coupling
// Hermitian and leaves the zero potential RHS unchanged. See note 0830.
inline std::optional<OpenAirboxAugmentedPencil> assemble_open_airbox_augmented_pencil(
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double shifted_mass_coefficient,
    double mu0)
{
    return augmented_pencil_detail::assemble_real_airbox_augmented_pencil_impl(
        problem, operator_scale, shifted_mass_coefficient, mu0, /*allow_periodic_k0=*/false);
}

// Supports open_airbox_k0 (Robin/local Robin/Dirichlet) and periodic_airbox_k0
// (Robin/Dirichlet/pure_neumann with grounded gauge + post-solve mean subtraction).
inline std::optional<OpenAirboxAugmentedPencil> assemble_k0_airbox_augmented_pencil(
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double shifted_mass_coefficient,
    double mu0)
{
    return augmented_pencil_detail::assemble_real_airbox_augmented_pencil_impl(
        problem, operator_scale, shifted_mass_coefficient, mu0, /*allow_periodic_k0=*/true);
}

// Zero-allocation eligibility predicate (O-3: avoids building/copying the augmented CSR).
inline bool k0_airbox_augmented_pencil_eligible(
    const PoissonAirboxEigenBlockProblem &problem,
    double mu0) noexcept
{
    using namespace augmented_pencil_detail;
    bool is_pure_neumann_k0 = false;
    if (!validate_k0_problem_metadata(problem, /*allow_periodic_k0=*/true, is_pure_neumann_k0) ||
        !std::isfinite(mu0) || mu0 <= 0.0 ||
        !valid_ordered_csr(problem.A_qq, problem.q_dof_count, problem.q_dof_count) ||
        !valid_ordered_csr(problem.B_qq, problem.q_dof_count, problem.q_dof_count) ||
        !valid_ordered_csr(problem.A_qphi, problem.q_dof_count, problem.phi_dof_count) ||
        !valid_ordered_csr(problem.A_phiq, problem.phi_dof_count, problem.q_dof_count) ||
        !valid_ordered_csr(problem.A_phiphi, problem.phi_dof_count, problem.phi_dof_count) ||
        !real_csr_transpose_identity(problem.A_qq, problem.A_qq, 1.0) ||
        !real_csr_transpose_identity(problem.B_qq, problem.B_qq, -1.0) ||
        !real_csr_transpose_identity(problem.A_phiphi, problem.A_phiphi, 1.0) ||
        !real_csr_transpose_identity(problem.A_qphi, problem.A_phiq, -mu0)) {
        return false;
    }
    if (is_pure_neumann_k0 && !select_pure_neumann_ground_dof(problem).has_value()) {
        return false;
    }
    return true;
}

// Assemble the phase-reduced Floquet shift directly from the five original
// complex CSR blocks. No dense Schur complement is formed. The original
// blocks are independently checked before the Hermitian CSR is equilibrated.
inline std::optional<OpenAirboxAugmentedPencil> assemble_floquet_airbox_augmented_pencil(
    const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale,
    double shifted_mass_coefficient,
    double mu0)
{
    using namespace augmented_pencil_detail;
    constexpr auto limit = static_cast<std::uint64_t>(std::numeric_limits<std::int32_t>::max());
    const auto q = blocks.a_qq.row_count;
    const auto phi = blocks.p.row_count;
    if (q == 0u || phi == 0u || q > limit || phi > limit - q ||
        !std::isfinite(operator_scale) || operator_scale <= 0.0 ||
        !std::isfinite(shifted_mass_coefficient) || !std::isfinite(mu0) || mu0 <= 0.0 ||
        !valid_ordered_complex_csr(blocks.a_qq, q, q) ||
        !valid_ordered_complex_csr(blocks.b_qq, q, q) ||
        !valid_ordered_complex_csr(blocks.p, phi, phi) ||
        !valid_ordered_complex_csr(blocks.a_qphi, q, phi) ||
        !valid_ordered_complex_csr(blocks.a_phiq, phi, q) ||
        !complex_csr_adjoint_identity(blocks.a_qq, blocks.a_qq, 1.0) ||
        !complex_csr_adjoint_identity(blocks.b_qq, blocks.b_qq, -1.0) ||
        !complex_csr_adjoint_identity(blocks.p, blocks.p, 1.0) ||
        !complex_csr_adjoint_identity(blocks.a_qphi, blocks.a_phiq, -mu0)) {
        return std::nullopt;
    }

    OpenAirboxAugmentedPencil result;
    result.potential_row_scale = -operator_scale * mu0;
    if (!std::isfinite(result.potential_row_scale) || result.potential_row_scale == 0.0) {
        return std::nullopt;
    }
    auto &matrix = result.complex_csr;
    matrix.row_count = matrix.column_count = q + phi;
    matrix.row_offsets.reserve(static_cast<std::size_t>(q + phi + 1u));
    matrix.row_offsets.push_back(0u);

    const auto append_structural = [&matrix](std::uint32_t column, std::complex<double> value) {
        matrix.column_indices.push_back(column);
        matrix.values.push_back(value);
    };
    const auto append_nonzero = [&matrix](std::uint32_t column, std::complex<double> value) {
        if (value != std::complex<double>{}) {
            matrix.column_indices.push_back(column);
            matrix.values.push_back(value);
        }
    };
    const auto append_complex_row = [&append_nonzero](
        const PoissonAirboxSharedDomainComplexCsrMatrix &block,
        std::uint64_t row,
        std::uint32_t column_offset,
        double scale) {
        for (auto entry = block.row_offsets[static_cast<std::size_t>(row)];
             entry < block.row_offsets[static_cast<std::size_t>(row + 1u)]; ++entry) {
            const auto index = static_cast<std::size_t>(entry);
            append_nonzero(column_offset + block.column_indices[index], scale * block.values[index]);
        }
    };
    const auto commit_row = [&matrix] {
        if (matrix.values.size() > static_cast<std::size_t>(std::numeric_limits<std::uint32_t>::max())) {
            return false;
        }
        matrix.row_offsets.push_back(static_cast<std::uint32_t>(matrix.values.size()));
        return true;
    };

    const auto q_offset = static_cast<std::uint32_t>(q);
    const std::complex<double> minus_i_shift(0.0, -shifted_mass_coefficient);
    for (std::uint64_t row = 0; row < q; ++row) {
        auto ai = blocks.a_qq.row_offsets[static_cast<std::size_t>(row)];
        auto bi = blocks.b_qq.row_offsets[static_cast<std::size_t>(row)];
        const auto a_end = blocks.a_qq.row_offsets[static_cast<std::size_t>(row + 1u)];
        const auto b_end = blocks.b_qq.row_offsets[static_cast<std::size_t>(row + 1u)];
        while (ai < a_end || bi < b_end) {
            const auto ac = ai < a_end ? blocks.a_qq.column_indices[static_cast<std::size_t>(ai)] : q_offset;
            const auto bc = bi < b_end ? blocks.b_qq.column_indices[static_cast<std::size_t>(bi)] : q_offset;
            const auto column = std::min(ac, bc);
            std::complex<double> a_raw{};
            std::complex<double> b_raw{};
            if (ac == column) {
                a_raw = blocks.a_qq.values[static_cast<std::size_t>(ai++)];
            }
            if (bc == column) {
                b_raw = blocks.b_qq.values[static_cast<std::size_t>(bi++)];
            }
            if (a_raw != std::complex<double>{} || b_raw != std::complex<double>{}) {
                append_structural(column, operator_scale * a_raw + minus_i_shift * b_raw);
            }
        }
        append_complex_row(blocks.a_qphi, row, q_offset, operator_scale);
        if (!commit_row()) {
            return std::nullopt;
        }
    }
    for (std::uint64_t row = 0; row < phi; ++row) {
        append_complex_row(blocks.a_phiq, row, 0u, result.potential_row_scale);
        append_complex_row(blocks.p, row, q_offset, result.potential_row_scale);
        if (!commit_row()) {
            return std::nullopt;
        }
    }
    if (!equilibrate_and_check_hermitian(result)) {
        return std::nullopt;
    }
    return result;
}

} // namespace fullmag::fem::frequency_domain::gpu
