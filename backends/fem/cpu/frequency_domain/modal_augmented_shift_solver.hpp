#pragma once

// Exact shift-invert action for the real-split K0 and Floquet Schur pencils
// (note 0830, eq-poisson-airbox-augmented-shift; audit O-1).
//
// The shifted Schur operator
//
//   S_sigma = s * blockdiag(S, S) - sigma * m_s * J(B_qq),
//   S = A_qq - A_qphi P_g^{-1} A_phiq,
//
// is the q-block Schur complement of the sparse augmented matrix.  When the
// pencil is reciprocal and lossless (A_qq = A_qq^T, B_qq = -B_qq^T, P = P^T,
// A_qphi = -mu0 * A_phiq^T), multiplying the potential rows by -s*mu0 yields
// a strictly real symmetric indefinite matrix
//
//   H_sigma = [[  s*A_qq,        +c*B_qq,      s*A_qphi,        0          ],
//              [ -c*B_qq,         s*A_qq,      0,               s*A_qphi   ],
//              [ -s*mu0*A_phiq,   0,          -s*mu0*P_eff,     0          ],
//              [  0,             -s*mu0*A_phiq, 0,             -s*mu0*P_eff]]
//
// with c = sigma * m_s.  Applying positive diagonal congruence equilibration
// D H_sigma D eliminates the ~1e8-1e16 scale gap between magnetic and potential
// blocks while preserving exact symmetry and Sylvester inertia:
//
//   n_-(D H_sigma D) = 2 * N_phi + 2 * n_-(s*S - i*c*B_qq).
//
// Thus MUMPS symmetric indefinite LDL^T (PCCHOLESKY + MAT_SYMMETRIC +
// MAT_SPD=FALSE + ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0) cuts factorization
// memory/time by ~2x, reuses METIS symbolic ordering across shifts via
// shift-invariant structural union + SAME_NONZERO_PATTERN, and certifies exact
// mode counts in any interval (f_lo, f_hi) via INFOG(12).
//
// For pure_neumann at k=0 whose discrete weak form satisfies zero total charge
// (1^T A_phiq = 0, A_qphi 1 = 0, P 1 = 0), a single-node diagonal pin
// P_eff = P + gamma * e_{v0} e_{v0}^T eliminates the two dense mean-zero rows
// without altering either the Schur complement S or the inertia offset 2*N_phi.
// Non-reciprocal or damped (unsymmetric) pencils automatically fall back to
// equilibrated MUMPS unsymmetric LU with symbolic reuse.

#if FULLMAG_FEM_WITH_SLEPC

#include "cpu/frequency_domain/poisson_airbox_modal_eigen.hpp"
#include "fem_common.hpp"

#include <petscksp.h>

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <vector>

namespace fullmag::fem::frequency_domain {

#if defined(PETSC_HAVE_MUMPS)
inline constexpr bool kAugmentedShiftSolverAvailable = true;
#else
inline constexpr bool kAugmentedShiftSolverAvailable = false;
#endif

struct AugmentedShiftSolver {
    Mat matrix = nullptr;
    KSP ksp = nullptr;
    Vec rhs = nullptr;
    Vec solution = nullptr;
    PetscInt split_q_count = 0;
    PetscInt dimension = 0;
    PetscInt phi_count = 0;
    PetscInt effective_phi_count = 0;
    bool symmetric_ldlt = false;
    bool gauge_augmented = false;
    bool single_node_pin_gauge = false;
    PetscInt pinned_phi_dof = -1;
    double pinned_phi_diag = 0.0;
    double mu0_t_m_a = fullmag::fem::kMu0;
    double potential_row_scale = 1.0;
    int rhs_rotation_sign = 0;
    int icntl14_percent = 50;
    std::vector<double> equilibration{};
    bool symbolic_analysis_done = false;
    std::uint64_t symbolic_analysis_count = 0;
    std::uint64_t numeric_factorization_count = 0;
    std::uint64_t apply_count = 0;
    std::uint64_t factor_nonzeros = 0;
    bool inertia_valid = false;
    std::int64_t inertia_neg_real = 0;
    std::int64_t inertia_zero_real = 0;
};

inline void destroy_augmented_shift_solver(AugmentedShiftSolver *solver) noexcept
{
    if (solver == nullptr) {
        return;
    }
    if (solver->solution != nullptr) {
        VecDestroy(&solver->solution);
    }
    if (solver->rhs != nullptr) {
        VecDestroy(&solver->rhs);
    }
    if (solver->ksp != nullptr) {
        KSPDestroy(&solver->ksp);
    }
    if (solver->matrix != nullptr) {
        MatDestroy(&solver->matrix);
    }
    solver->split_q_count = 0;
    solver->dimension = 0;
    solver->phi_count = 0;
    solver->effective_phi_count = 0;
    solver->symmetric_ldlt = false;
    solver->gauge_augmented = false;
    solver->single_node_pin_gauge = false;
    solver->pinned_phi_dof = -1;
    solver->pinned_phi_diag = 0.0;
    solver->potential_row_scale = 1.0;
    solver->rhs_rotation_sign = 0;
    solver->icntl14_percent = 50;
    solver->equilibration.clear();
    solver->symbolic_analysis_done = false;
    solver->symbolic_analysis_count = 0;
    solver->numeric_factorization_count = 0;
    solver->apply_count = 0;
    solver->factor_nonzeros = 0;
    solver->inertia_valid = false;
    solver->inertia_neg_real = 0;
    solver->inertia_zero_real = 0;
}

struct AugmentedShiftSolverDeleter {
    void operator()(AugmentedShiftSolver *solver) const noexcept
    {
        destroy_augmented_shift_solver(solver);
        delete solver;
    }
};

// The exact augmented solve is the default whenever PETSc provides MUMPS.
// FULLMAG_K0_AUGMENTED_SHIFT=0 keeps the magnetic-only preconditioner for an
// A/B measurement on the same build; any other value keeps the default.
inline bool augmented_shift_solver_enabled() noexcept
{
    if (!kAugmentedShiftSolverAvailable) {
        return false;
    }
    const char *value = std::getenv("FULLMAG_K0_AUGMENTED_SHIFT");
    return value == nullptr || std::strcmp(value, "0") != 0;
}

// Floquet k != 0 counterpart; FULLMAG_FLOQUET_AUGMENTED_SHIFT=0 keeps the
// magnetic-only shifted preconditioner for an A/B measurement.
inline bool floquet_augmented_shift_solver_enabled() noexcept
{
    if (!kAugmentedShiftSolverAvailable) {
        return false;
    }
    const char *value = std::getenv("FULLMAG_FLOQUET_AUGMENTED_SHIFT");
    return value == nullptr || std::strcmp(value, "0") != 0;
}

namespace augmented_shift_detail {

inline std::uint64_t csr_row_count(const CsrMatrixView &matrix, std::uint64_t row) noexcept
{
    return static_cast<std::uint64_t>(matrix.row_offsets[row + 1u]) -
        static_cast<std::uint64_t>(matrix.row_offsets[row]);
}

inline bool csr_shape_matches(
    const CsrMatrixView &matrix,
    std::uint64_t rows,
    std::uint64_t columns) noexcept
{
    return matrix.row_count == rows && matrix.column_count == columns &&
        matrix.row_offsets != nullptr &&
        (matrix.row_offsets[rows] == 0u ||
         (matrix.column_indices != nullptr && matrix.values != nullptr));
}

inline double csr_lookup_value(
    const CsrMatrixView &matrix,
    std::uint64_t row,
    std::uint32_t column) noexcept
{
    const std::uint32_t begin = matrix.row_offsets[row];
    const std::uint32_t end = matrix.row_offsets[row + 1u];
    const std::uint32_t *first = matrix.column_indices + begin;
    const std::uint32_t *last = matrix.column_indices + end;
    const std::uint32_t *found = std::lower_bound(first, last, column);
    if (found != last && *found == column) {
        return matrix.values[static_cast<std::size_t>(found - matrix.column_indices)];
    }
    return 0.0;
}

inline double csr_max_abs(const CsrMatrixView &matrix) noexcept
{
    double scale = 0.0;
    const std::uint64_t nnz = matrix.row_offsets[matrix.row_count];
    for (std::uint64_t i = 0u; i < nnz; ++i) {
        scale = std::max(scale, std::abs(matrix.values[i]));
    }
    return scale;
}

inline bool csr_is_sorted(const CsrMatrixView &matrix) noexcept
{
    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        const std::uint32_t begin = matrix.row_offsets[row];
        const std::uint32_t end = matrix.row_offsets[row + 1u];
        if (begin > end) {
            return false;
        }
        for (std::uint32_t entry = begin; entry < end; ++entry) {
            if (matrix.column_indices[entry] >= matrix.column_count ||
                !std::isfinite(matrix.values[entry]) ||
                (entry > begin &&
                 matrix.column_indices[entry - 1u] >= matrix.column_indices[entry])) {
                return false;
            }
        }
    }
    return true;
}

inline bool csr_transpose_relation(
    const CsrMatrixView &left,
    const CsrMatrixView &right,
    double right_transpose_scale) noexcept
{
    if (left.row_count != right.column_count ||
        left.column_count != right.row_count ||
        !std::isfinite(right_transpose_scale)) {
        return false;
    }
    const double scale = std::max({
        csr_max_abs(left),
        std::abs(right_transpose_scale) * csr_max_abs(right),
        std::numeric_limits<double>::min()});
    const double tol = 256.0 * std::numeric_limits<double>::epsilon() * scale;
    for (std::uint64_t row = 0u; row < left.row_count; ++row) {
        for (std::uint32_t entry = left.row_offsets[row];
             entry < left.row_offsets[row + 1u];
             ++entry) {
            const std::uint32_t col = left.column_indices[entry];
            const double expected = right_transpose_scale *
                csr_lookup_value(right, col, static_cast<std::uint32_t>(row));
            if (std::abs(left.values[entry] - expected) > tol) {
                return false;
            }
        }
    }
    for (std::uint64_t row = 0u; row < right.row_count; ++row) {
        for (std::uint32_t entry = right.row_offsets[row];
             entry < right.row_offsets[row + 1u];
             ++entry) {
            const std::uint32_t col = right.column_indices[entry];
            const double expected = right_transpose_scale * right.values[entry];
            const double actual =
                csr_lookup_value(left, col, static_cast<std::uint32_t>(row));
            if (std::abs(actual - expected) > tol) {
                return false;
            }
        }
    }
    return true;
}

// Check whether a real K0 block problem satisfies exact lossless reciprocity:
//   A_qq = A_qq^T, B_qq = -B_qq^T, P = P^T, A_qphi = -mu0 * A_phiq^T.
inline bool detect_k0_symmetric_reciprocity(
    const PoissonAirboxEigenBlockProblem &problem,
    double mu0) noexcept
{
    if (!std::isfinite(mu0) || mu0 <= 0.0 ||
        !csr_is_sorted(problem.A_qq) ||
        !csr_is_sorted(problem.B_qq) ||
        !csr_is_sorted(problem.A_qphi) ||
        !csr_is_sorted(problem.A_phiq) ||
        !csr_is_sorted(problem.A_phiphi)) {
        return false;
    }
    return csr_transpose_relation(problem.A_qq, problem.A_qq, 1.0) &&
        csr_transpose_relation(problem.B_qq, problem.B_qq, -1.0) &&
        csr_transpose_relation(problem.A_phiphi, problem.A_phiphi, 1.0) &&
        csr_transpose_relation(problem.A_qphi, problem.A_phiq, -mu0);
}

// Check whether pure_neumann P and its couplings annihilate the constant
// potential vector 1, allowing a zero-fill single-node diagonal pin
// P_eff = P + gamma * e_{v0} e_{v0}^T without changing the Schur complement.
inline bool detect_single_node_pin_gauge(
    const PoissonAirboxEigenBlockProblem &problem,
    PetscInt *out_pin_dof,
    double *out_pin_diag) noexcept
{
    if (out_pin_dof == nullptr || out_pin_diag == nullptr ||
        problem.phi_dof_count < 2u ||
        !csr_is_sorted(problem.A_phiphi) ||
        !csr_is_sorted(problem.A_phiq) ||
        !csr_is_sorted(problem.A_qphi)) {
        return false;
    }
    const std::uint64_t q = problem.q_dof_count;
    const std::uint64_t phi = problem.phi_dof_count;
    const double p_scale = std::max(csr_max_abs(problem.A_phiphi), 1.0e-300);
    const double phiq_scale = std::max(csr_max_abs(problem.A_phiq), 1.0e-300);
    const double qphi_scale = std::max(csr_max_abs(problem.A_qphi), 1.0e-300);

    PetscInt best_pin = -1;
    double best_diag = 0.0;
    for (std::uint64_t row = 0u; row < phi; ++row) {
        double row_sum = 0.0;
        double diag = 0.0;
        for (std::uint32_t e = problem.A_phiphi.row_offsets[row];
             e < problem.A_phiphi.row_offsets[row + 1u];
             ++e) {
            const double v = problem.A_phiphi.values[e];
            row_sum += v;
            if (problem.A_phiphi.column_indices[e] == row) {
                diag = v;
            }
        }
        if (std::abs(row_sum) > 1.0e-9 * p_scale) {
            return false;
        }
        if (std::isfinite(diag) && diag > best_diag) {
            best_diag = diag;
            best_pin = static_cast<PetscInt>(row);
        }
    }
    if (best_pin < 0 || !(best_diag > 0.0)) {
        return false;
    }

    std::vector<double> phiq_col_sums(static_cast<std::size_t>(q), 0.0);
    for (std::uint64_t row = 0u; row < phi; ++row) {
        for (std::uint32_t e = problem.A_phiq.row_offsets[row];
             e < problem.A_phiq.row_offsets[row + 1u];
             ++e) {
            phiq_col_sums[problem.A_phiq.column_indices[e]] += problem.A_phiq.values[e];
        }
    }
    for (double s : phiq_col_sums) {
        if (std::abs(s) > 1.0e-9 * phiq_scale) {
            return false;
        }
    }
    for (std::uint64_t row = 0u; row < q; ++row) {
        double row_sum = 0.0;
        for (std::uint32_t e = problem.A_qphi.row_offsets[row];
             e < problem.A_qphi.row_offsets[row + 1u];
             ++e) {
            row_sum += problem.A_qphi.values[e];
        }
        if (std::abs(row_sum) > 1.0e-9 * qphi_scale) {
            return false;
        }
    }

    *out_pin_dof = best_pin;
    *out_pin_diag = best_diag;
    return true;
}

// Compute diagonal equilibration D_ii = 1 / sqrt(row_l1_norm) on the exact
// un-equilibrated K0 augmented matrix.  For a symmetric matrix, row L1 norms
// equal column L1 norms so D H D stays strictly symmetric and preserves
// Sylvester inertia.
inline bool compute_k0_equilibration(
    const PoissonAirboxEigenBlockProblem &problem,
    bool bordered_gauge,
    bool single_node_pin,
    PetscInt pinned_phi_dof,
    double pinned_phi_diag,
    double operator_scale,
    double shifted_mass_coefficient,
    double potential_row_scale,
    std::vector<double> *out_equilibration)
{
    if (out_equilibration == nullptr) {
        return false;
    }
    const std::uint64_t q = problem.q_dof_count;
    const std::uint64_t phi = problem.phi_dof_count;
    const std::uint64_t phi_block = phi + (bordered_gauge ? 1u : 0u);
    const std::uint64_t dim = 2u * (q + phi_block);
    out_equilibration->assign(static_cast<std::size_t>(dim), 1.0);

    const std::size_t q_imag = static_cast<std::size_t>(q);
    const std::size_t phi_real = static_cast<std::size_t>(2u * q);
    const std::size_t phi_imag = static_cast<std::size_t>(2u * q + phi_block);
    const double abs_c = std::abs(shifted_mass_coefficient);
    const double abs_phi_scale = std::abs(potential_row_scale);

    for (std::uint64_t row = 0u; row < q; ++row) {
        double norm = 0.0;
        for (std::uint32_t e = problem.A_qq.row_offsets[row];
             e < problem.A_qq.row_offsets[row + 1u]; ++e) {
            norm += std::abs(operator_scale * problem.A_qq.values[e]);
        }
        for (std::uint32_t e = problem.B_qq.row_offsets[row];
             e < problem.B_qq.row_offsets[row + 1u]; ++e) {
            norm += abs_c * std::abs(problem.B_qq.values[e]);
        }
        for (std::uint32_t e = problem.A_qphi.row_offsets[row];
             e < problem.A_qphi.row_offsets[row + 1u]; ++e) {
            norm += std::abs(operator_scale * problem.A_qphi.values[e]);
        }
        if (!std::isfinite(norm)) {
            return false;
        }
        const double d = norm > 0.0 ? (1.0 / std::sqrt(norm)) : 1.0;
        (*out_equilibration)[static_cast<std::size_t>(row)] = d;
        (*out_equilibration)[q_imag + static_cast<std::size_t>(row)] = d;
    }

    for (std::uint64_t row = 0u; row < phi; ++row) {
        double norm = 0.0;
        for (std::uint32_t e = problem.A_phiq.row_offsets[row];
             e < problem.A_phiq.row_offsets[row + 1u]; ++e) {
            norm += abs_phi_scale * std::abs(problem.A_phiq.values[e]);
        }
        for (std::uint32_t e = problem.A_phiphi.row_offsets[row];
             e < problem.A_phiphi.row_offsets[row + 1u]; ++e) {
            double val = problem.A_phiphi.values[e];
            if (single_node_pin &&
                static_cast<PetscInt>(row) == pinned_phi_dof &&
                static_cast<PetscInt>(problem.A_phiphi.column_indices[e]) == pinned_phi_dof) {
                val += pinned_phi_diag;
            }
            norm += abs_phi_scale * std::abs(val);
        }
        if (bordered_gauge) {
            norm += abs_phi_scale * std::abs(problem.phi_mean_weights[row]);
        }
        if (!std::isfinite(norm)) {
            return false;
        }
        const double d = norm > 0.0 ? (1.0 / std::sqrt(norm)) : 1.0;
        (*out_equilibration)[phi_real + static_cast<std::size_t>(row)] = d;
        (*out_equilibration)[phi_imag + static_cast<std::size_t>(row)] = d;
    }

    if (bordered_gauge) {
        double norm = 0.0;
        for (std::uint64_t col = 0u; col < phi; ++col) {
            norm += abs_phi_scale * std::abs(problem.phi_mean_weights[col]);
        }
        if (!std::isfinite(norm)) {
            return false;
        }
        const double d = norm > 0.0 ? (1.0 / std::sqrt(norm)) : 1.0;
        (*out_equilibration)[phi_real + static_cast<std::size_t>(phi)] = d;
        (*out_equilibration)[phi_imag + static_cast<std::size_t>(phi)] = d;
    }

    return true;
}

inline bool populate_k0_augmented_matrix(
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double shifted_mass_coefficient,
    AugmentedShiftSolver *solver)
{
    if (solver == nullptr || solver->matrix == nullptr) {
        return false;
    }
    const std::uint64_t q = problem.q_dof_count;
    const std::uint64_t phi = problem.phi_dof_count;
    const bool bordered_gauge = solver->gauge_augmented && !solver->single_node_pin_gauge;
    const PetscInt q_count = static_cast<PetscInt>(q);
    const PetscInt phi_block = solver->effective_phi_count;
    const PetscInt q_imag = q_count;
    const PetscInt phi_real = 2 * q_count;
    const PetscInt phi_imag = 2 * q_count + phi_block;
    const double pot_scale = solver->symmetric_ldlt
        ? (-operator_scale * solver->mu0_t_m_a)
        : 1.0;
    solver->potential_row_scale = pot_scale;

    if (!compute_k0_equilibration(
            problem,
            bordered_gauge,
            solver->single_node_pin_gauge,
            solver->pinned_phi_dof,
            solver->pinned_phi_diag,
            operator_scale,
            shifted_mass_coefficient,
            pot_scale,
            &solver->equilibration)) {
        return false;
    }
    const auto &eq = solver->equilibration;
    Mat matrix = solver->matrix;

    std::vector<PetscInt> columns;
    std::vector<PetscScalar> values;
    auto insert_row = [&](PetscInt row) noexcept {
        return columns.empty() ||
            MatSetValues(
                matrix, 1, &row,
                static_cast<PetscInt>(columns.size()), columns.data(),
                values.data(), ADD_VALUES) == 0;
    };
    auto append_equilibrated = [&](
        const CsrMatrixView &block,
        std::uint64_t local_row,
        PetscInt global_row,
        PetscInt col_offset,
        double scale) {
        const double d_row = eq[static_cast<std::size_t>(global_row)];
        for (std::uint32_t e = block.row_offsets[local_row];
             e < block.row_offsets[local_row + 1u]; ++e) {
            const PetscInt gcol = col_offset + static_cast<PetscInt>(block.column_indices[e]);
            const double d_col = eq[static_cast<std::size_t>(gcol)];
            columns.push_back(gcol);
            values.push_back(static_cast<PetscScalar>(d_row * d_col * scale * block.values[e]));
        }
    };

    const double c = shifted_mass_coefficient;
    for (std::uint64_t row = 0u; row < q; ++row) {
        const PetscInt r_real = static_cast<PetscInt>(row);
        const PetscInt r_imag = q_imag + r_real;

        // Real q row: s*A_qq q_r + c*B_qq q_i + s*A_qphi phi_r.
        // Always include all structural B_qq columns even when c == 0 so the
        // sparsity pattern is strictly shift-invariant across all shifts.
        columns.clear();
        values.clear();
        append_equilibrated(problem.A_qq, row, r_real, 0, operator_scale);
        append_equilibrated(problem.B_qq, row, r_real, q_imag, c);
        append_equilibrated(problem.A_qphi, row, r_real, phi_real, operator_scale);
        if (!insert_row(r_real)) {
            return false;
        }

        // Imag q row: -c*B_qq q_r + s*A_qq q_i + s*A_qphi phi_i.
        columns.clear();
        values.clear();
        append_equilibrated(problem.B_qq, row, r_imag, 0, -c);
        append_equilibrated(problem.A_qq, row, r_imag, q_imag, operator_scale);
        append_equilibrated(problem.A_qphi, row, r_imag, phi_imag, operator_scale);
        if (!insert_row(r_imag)) {
            return false;
        }
    }

    for (int part = 0; part < 2; ++part) {
        const PetscInt q_offset = part == 0 ? 0 : q_imag;
        const PetscInt phi_offset = part == 0 ? phi_real : phi_imag;
        for (std::uint64_t row = 0u; row < phi; ++row) {
            const PetscInt grow = phi_offset + static_cast<PetscInt>(row);
            const double d_row = eq[static_cast<std::size_t>(grow)];
            columns.clear();
            values.clear();
            append_equilibrated(problem.A_phiq, row, grow, q_offset, pot_scale);
            for (std::uint32_t e = problem.A_phiphi.row_offsets[row];
                 e < problem.A_phiphi.row_offsets[row + 1u]; ++e) {
                const PetscInt lcol = static_cast<PetscInt>(problem.A_phiphi.column_indices[e]);
                const PetscInt gcol = phi_offset + lcol;
                double val = problem.A_phiphi.values[e];
                if (solver->single_node_pin_gauge &&
                    static_cast<PetscInt>(row) == solver->pinned_phi_dof &&
                    lcol == solver->pinned_phi_dof) {
                    val += solver->pinned_phi_diag;
                }
                columns.push_back(gcol);
                values.push_back(static_cast<PetscScalar>(
                    d_row * eq[static_cast<std::size_t>(gcol)] * pot_scale * val));
            }
            if (bordered_gauge) {
                const PetscInt gcol = phi_offset + static_cast<PetscInt>(phi);
                columns.push_back(gcol);
                values.push_back(static_cast<PetscScalar>(
                    d_row * eq[static_cast<std::size_t>(gcol)] * pot_scale *
                    problem.phi_mean_weights[row]));
            }
            if (!insert_row(grow)) {
                return false;
            }
        }
        if (bordered_gauge) {
            const PetscInt grow = phi_offset + static_cast<PetscInt>(phi);
            const double d_row = eq[static_cast<std::size_t>(grow)];
            columns.clear();
            values.clear();
            for (std::uint64_t col = 0u; col < phi; ++col) {
                const PetscInt gcol = phi_offset + static_cast<PetscInt>(col);
                columns.push_back(gcol);
                values.push_back(static_cast<PetscScalar>(
                    d_row * eq[static_cast<std::size_t>(gcol)] * pot_scale *
                    problem.phi_mean_weights[col]));
            }
            columns.push_back(grow);
            values.push_back(static_cast<PetscScalar>(0.0));
            if (!insert_row(grow)) {
                return false;
            }
        }
    }

    if (MatAssemblyBegin(matrix, MAT_FINAL_ASSEMBLY) != 0 ||
        MatAssemblyEnd(matrix, MAT_FINAL_ASSEMBLY) != 0) {
        return false;
    }
    if (solver->symmetric_ldlt) {
        if (MatSetOption(matrix, MAT_SYMMETRIC, PETSC_TRUE) != 0 ||
            MatSetOption(matrix, MAT_SPD, PETSC_FALSE) != 0) {
            return false;
        }
    }
    return true;
}

inline void read_mumps_diagnostics(Mat factor, AugmentedShiftSolver *out) noexcept
{
    if (factor == nullptr || out == nullptr) {
        return;
    }
#if defined(PETSC_HAVE_MUMPS)
    PetscInt factor_entries = 0;
    if (MatMumpsGetInfog(factor, 29, &factor_entries) == 0 && factor_entries > 0) {
        out->factor_nonzeros = static_cast<std::uint64_t>(factor_entries);
    }
    out->inertia_valid = false;
    out->inertia_neg_real = 0;
    out->inertia_zero_real = 0;
    if (out->symmetric_ldlt) {
        PetscInt infog_status = 0;
        PetscInt n_neg = 0;
        PetscInt n_zero = 0;
        if (MatMumpsGetInfog(factor, 1, &infog_status) == 0 && infog_status >= 0 &&
            MatMumpsGetInfog(factor, 12, &n_neg) == 0 &&
            MatMumpsGetInfog(factor, 28, &n_zero) == 0) {
            out->inertia_neg_real = static_cast<std::int64_t>(n_neg);
            out->inertia_zero_real = static_cast<std::int64_t>(n_zero);
            out->inertia_valid = (n_zero == 0 && n_neg >= 0 && (n_neg % 2 == 0));
        }
    }
#endif
}

// Factor out->matrix (already assembled, owned by `out`) with MUMPS.
// Uses symmetric indefinite LDL^T when out->symmetric_ldlt is true, with
// automatic fallback to unsymmetric MUMPS LU if symmetric LDL^T cannot factor.
inline bool factor_augmented_shift_matrix(PetscInt split_q_count, AugmentedShiftSolver *out)
{
    if (out == nullptr || out->matrix == nullptr) {
        return false;
    }
    Mat matrix = out->matrix;
    PetscInt rows = 0;
    PetscInt columns = 0;
    if (MatGetSize(matrix, &rows, &columns) != 0 || rows != columns ||
        split_q_count <= 0 || split_q_count >= rows) {
        destroy_augmented_shift_solver(out);
        return false;
    }
#if defined(PETSC_HAVE_MUMPS)
    auto is_mumps_workspace_error = [](Mat factor) noexcept -> bool {
        if (factor == nullptr) {
            return false;
        }
        PetscInt infog1 = 0;
        if (MatMumpsGetInfog(factor, 1, &infog1) != 0) {
            return false;
        }
        return infog1 == -8 || infog1 == -9 || infog1 == -13;
    };
    auto attempt_factor = [&](bool use_symmetric_ldlt, int icntl14, bool *workspace_error) -> bool {
        if (workspace_error != nullptr) {
            *workspace_error = false;
        }
        if (out->ksp != nullptr) {
            KSPDestroy(&out->ksp);
        }
        PC pc = nullptr;
        Mat factor = nullptr;
        if (use_symmetric_ldlt) {
            if (MatSetOption(matrix, MAT_SYMMETRIC, PETSC_TRUE) != 0 ||
                MatSetOption(matrix, MAT_SPD, PETSC_FALSE) != 0) {
                return false;
            }
        } else {
            (void)MatSetOption(matrix, MAT_SPD, PETSC_FALSE);
        }
        bool ok =
            KSPCreate(PETSC_COMM_SELF, &out->ksp) == 0 &&
            KSPSetOperators(out->ksp, matrix, matrix) == 0 &&
            KSPSetType(out->ksp, KSPPREONLY) == 0 &&
            KSPGetPC(out->ksp, &pc) == 0 &&
            PCSetType(pc, use_symmetric_ldlt ? PCCHOLESKY : PCLU) == 0 &&
            PCFactorSetMatSolverType(pc, MATSOLVERMUMPS) == 0 &&
            PCFactorSetUpMatSolverType(pc) == 0 &&
            PCFactorGetMatrix(pc, &factor) == 0;
#if defined(PETSC_HAVE_METIS)
        if (ok) {
            ok = MatMumpsSetIcntl(factor, 7, 5) == 0;
        }
#endif
        if (ok && use_symmetric_ldlt) {
            // Exact Sylvester inertia contract (matches magnon_polaron_slepc.hpp):
            //   ICNTL(13) = 1: disable ScaLAPACK on root node so INFOG(12) is exact
            //   ICNTL(24) = 1: enable null pivot detection (INFOG(28))
            //   ICNTL(35) = 0: disable BLR low-rank approximation
            ok = MatMumpsSetIcntl(factor, 13, 1) == 0 &&
                MatMumpsSetIcntl(factor, 24, 1) == 0 &&
                MatMumpsSetIcntl(factor, 35, 0) == 0;
        }
        if (ok) {
            // Extra workspace headroom for delayed pivots of the indefinite,
            // gyrotropic system (default 20%, escalated on workspace error).
            ok = MatMumpsSetIcntl(factor, 14, icntl14) == 0 &&
                KSPSetErrorIfNotConverged(out->ksp, PETSC_TRUE) == 0 &&
                KSPSetUp(out->ksp) == 0;
        }
        if (ok) {
            out->symmetric_ldlt = use_symmetric_ldlt;
            out->icntl14_percent = icntl14;
            read_mumps_diagnostics(factor, out);
        } else {
            if (workspace_error != nullptr) {
                *workspace_error = is_mumps_workspace_error(factor);
            }
            if (out->ksp != nullptr) {
                KSPDestroy(&out->ksp);
            }
        }
        return ok;
    };

    auto attempt_with_escalation = [&](bool use_symmetric_ldlt) -> bool {
        constexpr int kIcntl14Schedule[] = {50, 120, 250};
        for (int icntl14 : kIcntl14Schedule) {
            bool workspace_error = false;
            if (attempt_factor(use_symmetric_ldlt, icntl14, &workspace_error)) {
                return true;
            }
            if (!workspace_error) {
                break;
            }
        }
        return false;
    };

    // A failed factorization (for example MUMPS workspace exhaustion or
    // numerical singularity on a shift landing on an eigenvalue) is an
    // expected, recoverable outcome here.
    PetscPushErrorHandler(PetscReturnErrorHandler, nullptr);
    bool factored = false;
    if (out->symmetric_ldlt) {
        factored = attempt_with_escalation(true);
        if (!factored) {
            factored = attempt_with_escalation(false);
        }
    } else {
        factored = attempt_with_escalation(false);
    }
    PetscPopErrorHandler();

    if (!factored) {
        destroy_augmented_shift_solver(out);
        return false;
    }
    if (out->rhs == nullptr && VecCreateSeq(PETSC_COMM_SELF, rows, &out->rhs) != 0) {
        destroy_augmented_shift_solver(out);
        return false;
    }
    if (out->solution == nullptr && VecCreateSeq(PETSC_COMM_SELF, rows, &out->solution) != 0) {
        destroy_augmented_shift_solver(out);
        return false;
    }
    out->split_q_count = split_q_count;
    out->dimension = rows;
    out->symbolic_analysis_done = true;
    out->symbolic_analysis_count = 1u;
    out->numeric_factorization_count = 1u;
    out->apply_count = 0u;
    return true;
#else
    destroy_augmented_shift_solver(out);
    return false;
#endif
}

}  // namespace augmented_shift_detail

// Query whether a K0 problem qualifies for symmetric indefinite MUMPS LDL^T
// and exact Sylvester inertia counting.
inline bool augmented_shift_problem_is_symmetric_reciprocal(
    const PoissonAirboxEigenBlockProblem &problem,
    double mu0 = fullmag::fem::kMu0) noexcept
{
    return augmented_shift_detail::detect_k0_symmetric_reciprocity(problem, mu0);
}

// Assemble and factor K_sigma (symmetric indefinite LDL^T when reciprocal and
// lossless, equilibrated unsymmetric LU otherwise).  Returns false (with all
// resources released) when MUMPS is unavailable or assembly/factorization fails.
inline bool create_augmented_shift_solver(
    const PoissonAirboxEigenBlockProblem &problem,
    bool gauge_augmented,
    double operator_scale,
    double shifted_mass_coefficient,
    AugmentedShiftSolver *out,
    double mu0 = fullmag::fem::kMu0)
{
    namespace detail = augmented_shift_detail;
    if (out == nullptr || !kAugmentedShiftSolverAvailable) {
        return false;
    }
    destroy_augmented_shift_solver(out);
    const std::uint64_t q = problem.q_dof_count;
    const std::uint64_t phi = problem.phi_dof_count;
    if (q == 0u || phi == 0u ||
        !std::isfinite(operator_scale) || operator_scale <= 0.0 ||
        !std::isfinite(shifted_mass_coefficient) ||
        !std::isfinite(mu0) || mu0 <= 0.0 ||
        !detail::csr_shape_matches(problem.A_qq, q, q) ||
        !detail::csr_shape_matches(problem.B_qq, q, q) ||
        !detail::csr_shape_matches(problem.A_qphi, q, phi) ||
        !detail::csr_shape_matches(problem.A_phiq, phi, q) ||
        !detail::csr_shape_matches(problem.A_phiphi, phi, phi) ||
        (gauge_augmented &&
         (problem.phi_mean_weights == nullptr || problem.phi_mean_weights_count != phi))) {
        return false;
    }

    const bool symmetric_reciprocal = detail::detect_k0_symmetric_reciprocity(problem, mu0);
    PetscInt pin_dof = -1;
    double pin_diag = 0.0;
    const bool use_single_pin = gauge_augmented &&
        detail::detect_single_node_pin_gauge(problem, &pin_dof, &pin_diag);
    const bool bordered_gauge = gauge_augmented && !use_single_pin;
    const std::uint64_t phi_augmented = phi + (bordered_gauge ? 1u : 0u);
    const std::uint64_t dimension = 2u * (q + phi_augmented);
    if (dimension > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max())) {
        return false;
    }

    const PetscInt q_count = static_cast<PetscInt>(q);
    const PetscInt phi_block = static_cast<PetscInt>(phi_augmented);
    const PetscInt q_imag = q_count;
    const PetscInt phi_real = 2 * q_count;
    const PetscInt phi_imag = 2 * q_count + phi_block;
    const PetscInt rows = static_cast<PetscInt>(dimension);

    std::vector<PetscInt> row_nonzeros(static_cast<std::size_t>(rows), 0);
    for (std::uint64_t row = 0u; row < q; ++row) {
        const std::uint64_t count = detail::csr_row_count(problem.A_qq, row) +
            detail::csr_row_count(problem.B_qq, row) +
            detail::csr_row_count(problem.A_qphi, row);
        if (count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max())) {
            return false;
        }
        row_nonzeros[static_cast<std::size_t>(row)] = static_cast<PetscInt>(count);
        row_nonzeros[static_cast<std::size_t>(q_imag + static_cast<PetscInt>(row))] =
            static_cast<PetscInt>(count);
    }
    for (std::uint64_t row = 0u; row < phi; ++row) {
        const std::uint64_t count = detail::csr_row_count(problem.A_phiq, row) +
            detail::csr_row_count(problem.A_phiphi, row) + (bordered_gauge ? 1u : 0u);
        if (count > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max())) {
            return false;
        }
        row_nonzeros[static_cast<std::size_t>(phi_real + static_cast<PetscInt>(row))] =
            static_cast<PetscInt>(count);
        row_nonzeros[static_cast<std::size_t>(phi_imag + static_cast<PetscInt>(row))] =
            static_cast<PetscInt>(count);
    }
    if (bordered_gauge) {
        const PetscInt count = static_cast<PetscInt>(phi + 1u);
        row_nonzeros[static_cast<std::size_t>(phi_real + static_cast<PetscInt>(phi))] = count;
        row_nonzeros[static_cast<std::size_t>(phi_imag + static_cast<PetscInt>(phi))] = count;
    }

    Mat matrix = nullptr;
    if (MatCreateSeqAIJ(PETSC_COMM_SELF, rows, rows, 0, row_nonzeros.data(), &matrix) != 0) {
        return false;
    }
    out->matrix = matrix;
    out->phi_count = static_cast<PetscInt>(phi);
    out->effective_phi_count = phi_block;
    out->symmetric_ldlt = symmetric_reciprocal;
    out->gauge_augmented = gauge_augmented;
    out->single_node_pin_gauge = use_single_pin;
    out->pinned_phi_dof = pin_dof;
    out->pinned_phi_diag = pin_diag;
    out->mu0_t_m_a = mu0;
    if (MatSetOption(matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != 0 ||
        !detail::populate_k0_augmented_matrix(
            problem, operator_scale, shifted_mass_coefficient, out)) {
        destroy_augmented_shift_solver(out);
        return false;
    }
    // Lock the shift-invariant sparsity pattern so subsequent shift updates
    // preserve SAME_NONZERO_PATTERN and reuse MUMPS METIS symbolic ordering.
    (void)MatSetOption(matrix, MAT_NEW_NONZERO_LOCATION_ERR, PETSC_TRUE);

    return detail::factor_augmented_shift_matrix(2 * q_count, out);
}

// Update an existing AugmentedShiftSolver to a new shift while REUSING its
// assembled Mat sparsity pattern and MUMPS METIS symbolic factorization.
// Falls back cleanly to a fresh factorization if dimensions/flags differ or
// the solver was not yet initialized.
inline bool update_augmented_shift_solver(
    const PoissonAirboxEigenBlockProblem &problem,
    bool gauge_augmented,
    double operator_scale,
    double shifted_mass_coefficient,
    AugmentedShiftSolver *solver,
    double mu0 = fullmag::fem::kMu0)
{
    namespace detail = augmented_shift_detail;
    if (solver == nullptr || !kAugmentedShiftSolverAvailable) {
        return false;
    }
    if (!solver->symbolic_analysis_done || solver->matrix == nullptr ||
        solver->ksp == nullptr ||
        solver->split_q_count != static_cast<PetscInt>(2u * problem.q_dof_count) ||
        solver->phi_count != static_cast<PetscInt>(problem.phi_dof_count) ||
        solver->gauge_augmented != gauge_augmented ||
        std::abs(solver->mu0_t_m_a - mu0) > 1.0e-18) {
        return create_augmented_shift_solver(
            problem, gauge_augmented, operator_scale, shifted_mass_coefficient, solver, mu0);
    }
#if defined(PETSC_HAVE_MUMPS)
    if (MatZeroEntries(solver->matrix) != 0 ||
        !detail::populate_k0_augmented_matrix(
            problem, operator_scale, shifted_mass_coefficient, solver)) {
        return false;
    }
    PetscPushErrorHandler(PetscReturnErrorHandler, nullptr);
    PC pc = nullptr;
    Mat factor = nullptr;
    // Keeping the exact same Mat object with unchanged nonzero pattern tells
    // PETSc/MUMPS to run ONLY numeric factorization (reusing METIS ordering).
    bool ok =
        KSPSetOperators(solver->ksp, solver->matrix, solver->matrix) == 0 &&
        KSPSetUp(solver->ksp) == 0 &&
        KSPGetPC(solver->ksp, &pc) == 0 &&
        PCFactorGetMatrix(pc, &factor) == 0;
    if (!ok && KSPGetPC(solver->ksp, &pc) == 0 && PCFactorGetMatrix(pc, &factor) == 0) {
        PetscInt infog1 = 0;
        if (MatMumpsGetInfog(factor, 1, &infog1) == 0 &&
            (infog1 == -8 || infog1 == -9 || infog1 == -13)) {
            constexpr int kIcntl14Escalations[] = {120, 250};
            for (int next_icntl14 : kIcntl14Escalations) {
                if (next_icntl14 <= solver->icntl14_percent) {
                    continue;
                }
                if (MatMumpsSetIcntl(factor, 14, next_icntl14) == 0 &&
                    KSPSetOperators(solver->ksp, solver->matrix, solver->matrix) == 0 &&
                    KSPSetUp(solver->ksp) == 0) {
                    solver->icntl14_percent = next_icntl14;
                    ok = true;
                    break;
                }
            }
        }
    }
    if (ok) {
        detail::read_mumps_diagnostics(factor, solver);
        ++solver->numeric_factorization_count;
    }
    PetscPopErrorHandler();
    return ok;
#else
    return false;
#endif
}

// Query exact complex negative Sylvester inertia n_-(H_f) at frequency f_hz
// using a reusable symmetric indefinite MUMPS LDL^T AugmentedShiftSolver.
// Retries with tiny relative jitter if f_hz lands directly on an eigenvalue
// (INFOG(28) > 0).  Sets *out_n_neg_complex = INFOG(12) / 2.
inline bool query_augmented_shift_inertia_k0(
    const PoissonAirboxEigenBlockProblem &problem,
    bool gauge_augmented,
    double operator_scale,
    double mass_scale,
    double angular_frequency_scale,
    double frequency_hz,
    AugmentedShiftSolver *solver,
    std::int64_t *out_n_neg_complex,
    double mu0 = fullmag::fem::kMu0)
{
    if (solver == nullptr || out_n_neg_complex == nullptr ||
        !std::isfinite(frequency_hz) || frequency_hz < 0.0 ||
        !std::isfinite(angular_frequency_scale) || !(angular_frequency_scale > 0.0)) {
        return false;
    }
    constexpr double kTwoPi = 6.283185307179586476925286766559;
    constexpr double kJitters[] = {0.0, 1.0e-9, -1.0e-9, 1.0e-7, -1.0e-7};
    for (double jitter : kJitters) {
        double probed_hz = frequency_hz;
        if (jitter != 0.0) {
            const double delta = frequency_hz > 0.0
                ? std::abs(frequency_hz * jitter)
                : std::abs(jitter) * std::max(1.0, angular_frequency_scale / kTwoPi * 1.0e-6);
            probed_hz = frequency_hz + (jitter > 0.0 ? delta : -delta);
            if (probed_hz < 0.0) {
                continue;
            }
        }
        const double scaled_shift = (kTwoPi * probed_hz) / angular_frequency_scale;
        const double shifted_mass_coeff = scaled_shift * mass_scale;
        if (!update_augmented_shift_solver(
                problem,
                gauge_augmented,
                operator_scale,
                shifted_mass_coeff,
                solver,
                mu0)) {
            return false;
        }
        if (!solver->symmetric_ldlt) {
            return false;
        }
        if (solver->inertia_valid) {
            *out_n_neg_complex = solver->inertia_neg_real / 2;
            return true;
        }
    }
    return false;
}

// Assemble K = [[top_left, top_right], [bottom_left, bottom_right]] from
// existing sequential AIJ blocks (borrowed, unchanged) and factor it.  Used by
// the Floquet lane, whose operator blocks already exist as PETSc matrices.
// When `potential_row_scale < 0.0` (i.e. -normalization_scale * mu0), scales
// the potential rows by that congruence factor and equilibrates the system,
// enabling MUMPS symmetric indefinite LDL^T when the assembled matrix is
// symmetric.
inline bool create_augmented_shift_solver_from_blocks(
    Mat top_left,
    Mat top_right,
    Mat bottom_left,
    Mat bottom_right,
    AugmentedShiftSolver *out,
    double potential_row_scale = 0.0,
    int rhs_rotation_sign = 0)
{
    if (out == nullptr || !kAugmentedShiftSolverAvailable || top_left == nullptr ||
        top_right == nullptr || bottom_left == nullptr || bottom_right == nullptr) {
        return false;
    }
    destroy_augmented_shift_solver(out);
    PetscInt q_rows = 0, q_columns = 0, phi_rows = 0, phi_columns = 0;
    PetscInt tr_rows = 0, tr_columns = 0, bl_rows = 0, bl_columns = 0;
    if (MatGetSize(top_left, &q_rows, &q_columns) != 0 ||
        MatGetSize(bottom_right, &phi_rows, &phi_columns) != 0 ||
        MatGetSize(top_right, &tr_rows, &tr_columns) != 0 ||
        MatGetSize(bottom_left, &bl_rows, &bl_columns) != 0 ||
        q_rows != q_columns || phi_rows != phi_columns || q_rows <= 0 || phi_rows <= 0 ||
        tr_rows != q_rows || tr_columns != phi_rows ||
        bl_rows != phi_rows || bl_columns != q_rows) {
        return false;
    }
    Mat blocks[4] = {top_left, top_right, bottom_left, bottom_right};
    Mat nest = nullptr;
    if (MatCreateNest(PETSC_COMM_SELF, 2, nullptr, 2, nullptr, blocks, &nest) != 0) {
        return false;
    }
    const PetscErrorCode convert_error =
        MatConvert(nest, MATAIJ, MAT_INITIAL_MATRIX, &out->matrix);
    MatDestroy(&nest);
    if (convert_error != 0 || out->matrix == nullptr) {
        destroy_augmented_shift_solver(out);
        return false;
    }

    const PetscInt total_rows = q_rows + phi_rows;
    out->phi_count = phi_rows;
    out->effective_phi_count = phi_rows;
    out->rhs_rotation_sign = rhs_rotation_sign;
    out->equilibration.assign(static_cast<std::size_t>(total_rows), 1.0);
    if (std::isfinite(potential_row_scale) && potential_row_scale < 0.0) {
        // Congruently scale bottom (potential) rows by -s*mu0, then apply
        // diagonal equilibration D H D via MatDiagonalScale.
        Vec left_scale = nullptr;
        Vec right_scale = nullptr;
        PetscScalar *left_vals = nullptr;
        PetscScalar *right_vals = nullptr;
        if (VecCreateSeq(PETSC_COMM_SELF, total_rows, &left_scale) != 0 ||
            VecCreateSeq(PETSC_COMM_SELF, total_rows, &right_scale) != 0) {
            if (left_scale != nullptr) VecDestroy(&left_scale);
            if (right_scale != nullptr) VecDestroy(&right_scale);
            destroy_augmented_shift_solver(out);
            return false;
        }
        // First apply row scale [1, ..., 1, pot_scale, ..., pot_scale].
        if (VecGetArray(left_scale, &left_vals) == 0 &&
            VecGetArray(right_scale, &right_vals) == 0) {
            for (PetscInt r = 0; r < q_rows; ++r) {
                left_vals[r] = 1.0;
                right_vals[r] = 1.0;
            }
            for (PetscInt r = q_rows; r < total_rows; ++r) {
                left_vals[r] = static_cast<PetscScalar>(potential_row_scale);
                right_vals[r] = 1.0;
            }
            VecRestoreArray(left_scale, &left_vals);
            VecRestoreArray(right_scale, &right_vals);
            (void)MatDiagonalScale(out->matrix, left_scale, nullptr);
        }
        // Compute row L1 norms for positive diagonal congruence equilibration.
        bool eq_ok = true;
        for (PetscInt r = 0; r < total_rows; ++r) {
            PetscInt ncols = 0;
            const PetscInt *cols = nullptr;
            const PetscScalar *vals = nullptr;
            if (MatGetRow(out->matrix, r, &ncols, &cols, &vals) != 0) {
                eq_ok = false;
                break;
            }
            double row_l1 = 0.0;
            for (PetscInt j = 0; j < ncols; ++j) {
                row_l1 += std::abs(static_cast<double>(PetscRealPart(vals[j])));
            }
            MatRestoreRow(out->matrix, r, &ncols, &cols, &vals);
            out->equilibration[static_cast<std::size_t>(r)] =
                (std::isfinite(row_l1) && row_l1 > 0.0) ? (1.0 / std::sqrt(row_l1)) : 1.0;
        }
        if (eq_ok && VecGetArray(left_scale, &left_vals) == 0) {
            for (PetscInt r = 0; r < total_rows; ++r) {
                left_vals[r] = static_cast<PetscScalar>(
                    out->equilibration[static_cast<std::size_t>(r)]);
            }
            VecRestoreArray(left_scale, &left_vals);
            (void)MatDiagonalScale(out->matrix, left_scale, left_scale);
            out->potential_row_scale = potential_row_scale;
            // Verify symmetry on the equilibrated matrix before selecting LDL^T.
            PetscBool is_sym = PETSC_FALSE;
            if (MatIsSymmetric(out->matrix, 1.0e-10, &is_sym) == 0 &&
                is_sym == PETSC_TRUE) {
                out->symmetric_ldlt = true;
            }
        }
        VecDestroy(&left_scale);
        VecDestroy(&right_scale);
    }

    return augmented_shift_detail::factor_augmented_shift_matrix(q_rows, out);
}

// Lightweight non-owning view of a complex CSR matrix for Floquet direct
// augmented shift assembly with shift-invariant MUMPS METIS symbolic reuse.
struct ComplexCsrMatrixView {
    std::uint64_t row_count = 0u;
    std::uint64_t column_count = 0u;
    const std::uint32_t *row_offsets = nullptr;
    const std::uint32_t *column_indices = nullptr;
    const std::complex<double> *values = nullptr;
};

struct FloquetAugmentedShiftProblem {
    ComplexCsrMatrixView a_qq{};
    ComplexCsrMatrixView b_qq{};
    ComplexCsrMatrixView a_qphi{};
    ComplexCsrMatrixView a_phiq{};
    ComplexCsrMatrixView p{};
    std::uint64_t q_complex_count = 0u;
    std::uint64_t phi_complex_count = 0u;
    int phase_sign = 1;
    double mu0_t_m_a = fullmag::fem::kMu0;
};

namespace augmented_shift_detail {

inline bool complex_csr_shape_matches(
    const ComplexCsrMatrixView &matrix,
    std::uint64_t rows,
    std::uint64_t columns) noexcept
{
    return matrix.row_count == rows && matrix.column_count == columns &&
        matrix.row_offsets != nullptr &&
        (matrix.row_offsets[rows] == 0u ||
         (matrix.column_indices != nullptr && matrix.values != nullptr));
}

inline std::complex<double> complex_csr_lookup(
    const ComplexCsrMatrixView &matrix,
    std::uint64_t row,
    std::uint32_t column) noexcept
{
    const std::uint32_t begin = matrix.row_offsets[row];
    const std::uint32_t end = matrix.row_offsets[row + 1u];
    const std::uint32_t *first = matrix.column_indices + begin;
    const std::uint32_t *last = matrix.column_indices + end;
    const std::uint32_t *found = std::lower_bound(first, last, column);
    if (found != last && *found == column) {
        return matrix.values[static_cast<std::size_t>(found - matrix.column_indices)];
    }
    return std::complex<double>{0.0, 0.0};
}

inline double complex_csr_max_abs(const ComplexCsrMatrixView &matrix) noexcept
{
    double scale = 0.0;
    const std::uint64_t nnz = matrix.row_offsets[matrix.row_count];
    for (std::uint64_t i = 0u; i < nnz; ++i) {
        scale = std::max(scale, std::abs(matrix.values[i]));
    }
    return scale;
}

inline bool complex_csr_is_sorted(const ComplexCsrMatrixView &matrix) noexcept
{
    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        const std::uint32_t begin = matrix.row_offsets[row];
        const std::uint32_t end = matrix.row_offsets[row + 1u];
        if (begin > end) {
            return false;
        }
        for (std::uint32_t entry = begin; entry < end; ++entry) {
            const auto &v = matrix.values[entry];
            if (matrix.column_indices[entry] >= matrix.column_count ||
                !std::isfinite(v.real()) || !std::isfinite(v.imag()) ||
                (entry > begin &&
                 matrix.column_indices[entry - 1u] >= matrix.column_indices[entry])) {
                return false;
            }
        }
    }
    return true;
}

// Verify left == right_conj_transpose_scale * right^H within tight tolerance.
inline bool complex_csr_hermitian_relation(
    const ComplexCsrMatrixView &left,
    const ComplexCsrMatrixView &right,
    double right_scale) noexcept
{
    if (left.row_count != right.column_count ||
        left.column_count != right.row_count ||
        !std::isfinite(right_scale)) {
        return false;
    }
    const double scale = std::max({
        complex_csr_max_abs(left),
        std::abs(right_scale) * complex_csr_max_abs(right),
        std::numeric_limits<double>::min()});
    const double tol = 1.0e-10 * scale;
    for (std::uint64_t row = 0u; row < left.row_count; ++row) {
        for (std::uint32_t e = left.row_offsets[row]; e < left.row_offsets[row + 1u]; ++e) {
            const std::uint32_t col = left.column_indices[e];
            const auto expected =
                right_scale * std::conj(complex_csr_lookup(right, col, static_cast<std::uint32_t>(row)));
            if (std::abs(left.values[e] - expected) > tol) {
                return false;
            }
        }
    }
    for (std::uint64_t row = 0u; row < right.row_count; ++row) {
        for (std::uint32_t e = right.row_offsets[row]; e < right.row_offsets[row + 1u]; ++e) {
            const std::uint32_t col = right.column_indices[e];
            const auto expected = right_scale * std::conj(right.values[e]);
            const auto actual = complex_csr_lookup(left, col, static_cast<std::uint32_t>(row));
            if (std::abs(actual - expected) > tol) {
                return false;
            }
        }
    }
    return true;
}

inline bool detect_floquet_hermitian_reciprocity(
    const FloquetAugmentedShiftProblem &problem) noexcept
{
    if (!std::isfinite(problem.mu0_t_m_a) || problem.mu0_t_m_a <= 0.0) {
        return false;
    }
    if (!complex_csr_is_sorted(problem.a_qq) ||
        !complex_csr_is_sorted(problem.b_qq) ||
        !complex_csr_is_sorted(problem.a_qphi) ||
        !complex_csr_is_sorted(problem.a_phiq) ||
        !complex_csr_is_sorted(problem.p)) {
        return false;
    }
    return complex_csr_hermitian_relation(problem.a_qq, problem.a_qq, 1.0) &&
        complex_csr_hermitian_relation(problem.b_qq, problem.b_qq, -1.0) &&
        complex_csr_hermitian_relation(problem.p, problem.p, 1.0) &&
        complex_csr_hermitian_relation(problem.a_qphi, problem.a_phiq, -problem.mu0_t_m_a);
}

inline bool compute_floquet_equilibration(
    const FloquetAugmentedShiftProblem &problem,
    double operator_scale,
    double shift_omega,
    double pot_scale,
    std::vector<double> *out_equilibration)
{
    if (out_equilibration == nullptr) {
        return false;
    }
    const std::uint64_t q = problem.q_complex_count;
    const std::uint64_t phi = problem.phi_complex_count;
    const std::size_t q_sz = static_cast<std::size_t>(q);
    const std::size_t phi_sz = static_cast<std::size_t>(phi);
    const std::size_t total = 2u * (q_sz + phi_sz);
    out_equilibration->assign(total, 1.0);

    const double abs_op = std::abs(operator_scale);
    const double abs_shift_op = std::abs(operator_scale * shift_omega);
    const double abs_pot = std::abs(pot_scale);
    for (std::uint64_t row = 0u; row < q; ++row) {
        double norm = 0.0;
        for (std::uint32_t e = problem.a_qq.row_offsets[row];
             e < problem.a_qq.row_offsets[row + 1u]; ++e) {
            const auto &v = problem.a_qq.values[e];
            norm += abs_op * (std::abs(v.real()) + std::abs(v.imag()));
        }
        for (std::uint32_t e = problem.b_qq.row_offsets[row];
             e < problem.b_qq.row_offsets[row + 1u]; ++e) {
            const auto &v = problem.b_qq.values[e];
            norm += abs_shift_op * (std::abs(v.real()) + std::abs(v.imag()));
        }
        for (std::uint32_t e = problem.a_qphi.row_offsets[row];
             e < problem.a_qphi.row_offsets[row + 1u]; ++e) {
            const auto &v = problem.a_qphi.values[e];
            norm += abs_op * (std::abs(v.real()) + std::abs(v.imag()));
        }
        if (!std::isfinite(norm)) {
            return false;
        }
        const double d = norm > 0.0 ? (1.0 / std::sqrt(norm)) : 1.0;
        (*out_equilibration)[static_cast<std::size_t>(row)] = d;
        (*out_equilibration)[q_sz + static_cast<std::size_t>(row)] = d;
    }
    const std::size_t phi_real = 2u * q_sz;
    const std::size_t phi_imag = 2u * q_sz + phi_sz;
    for (std::uint64_t row = 0u; row < phi; ++row) {
        double norm = 0.0;
        for (std::uint32_t e = problem.a_phiq.row_offsets[row];
             e < problem.a_phiq.row_offsets[row + 1u]; ++e) {
            const auto &v = problem.a_phiq.values[e];
            norm += abs_pot * (std::abs(v.real()) + std::abs(v.imag()));
        }
        for (std::uint32_t e = problem.p.row_offsets[row];
             e < problem.p.row_offsets[row + 1u]; ++e) {
            const auto &v = problem.p.values[e];
            norm += abs_pot * (std::abs(v.real()) + std::abs(v.imag()));
        }
        if (!std::isfinite(norm)) {
            return false;
        }
        const double d = norm > 0.0 ? (1.0 / std::sqrt(norm)) : 1.0;
        (*out_equilibration)[phi_real + static_cast<std::size_t>(row)] = d;
        (*out_equilibration)[phi_imag + static_cast<std::size_t>(row)] = d;
    }
    return true;
}

// Populate the real-split symmetric Floquet augmented matrix
//   H_tau = [[scale * R0(A_qq - i*s*tau*B_qq),  scale * R0(A_qphi)],
//            [pot_scale * R0(A_phiq),           pot_scale * R0(P) ]]
// equilibrated as D H_tau D.  Every structural entry emitted depends solely on
// the raw CSR blocks (never on tau or scale), guaranteeing a strictly
// shift-invariant sparsity pattern across all shifts.
inline bool populate_floquet_augmented_matrix(
    const FloquetAugmentedShiftProblem &problem,
    double operator_scale,
    double shift_omega,
    AugmentedShiftSolver *solver)
{
    if (solver == nullptr || solver->matrix == nullptr) {
        return false;
    }
    const std::uint64_t q = problem.q_complex_count;
    const std::uint64_t phi = problem.phi_complex_count;
    const PetscInt q_count = static_cast<PetscInt>(q);
    const PetscInt phi_count = static_cast<PetscInt>(phi);
    const PetscInt q_imag = q_count;
    const PetscInt phi_real = 2 * q_count;
    const PetscInt phi_imag = 2 * q_count + phi_count;
    const double pot_scale = solver->symmetric_ldlt
        ? (-operator_scale * solver->mu0_t_m_a)
        : 1.0;
    solver->potential_row_scale = pot_scale;

    if (!compute_floquet_equilibration(
            problem, operator_scale, shift_omega, pot_scale, &solver->equilibration)) {
        return false;
    }
    const auto &eq = solver->equilibration;
    Mat matrix = solver->matrix;
    const double tau_s = shift_omega * static_cast<double>(problem.phase_sign);

    std::vector<PetscInt> columns;
    std::vector<PetscScalar> values;
    auto insert_row = [&](PetscInt row) noexcept {
        return columns.empty() ||
            MatSetValues(
                matrix, 1, &row,
                static_cast<PetscInt>(columns.size()), columns.data(),
                values.data(), ADD_VALUES) == 0;
    };

    for (std::uint64_t row = 0u; row < q; ++row) {
        const PetscInt r_re = static_cast<PetscInt>(row);
        const PetscInt r_im = q_imag + r_re;
        const double d_re = eq[static_cast<std::size_t>(r_re)];
        const double d_im = eq[static_cast<std::size_t>(r_im)];

        // Real q row: scale * (A_r + tau*s*B_i) q_r + scale * (-A_i + tau*s*B_r) q_i
        //             + scale * A_qphi_r phi_r - scale * A_qphi_i phi_i.
        columns.clear();
        values.clear();
        for (std::uint32_t e = problem.a_qq.row_offsets[row];
             e < problem.a_qq.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.a_qq.column_indices[e]);
            const auto &v = problem.a_qq.values[e];
            if (v.real() != 0.0) {
                columns.push_back(c);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(c)] * operator_scale * v.real()));
            }
            if (v.imag() != 0.0) {
                const PetscInt gc = q_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(gc)] * operator_scale * (-v.imag())));
            }
        }
        for (std::uint32_t e = problem.b_qq.row_offsets[row];
             e < problem.b_qq.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.b_qq.column_indices[e]);
            const auto &v = problem.b_qq.values[e];
            if (v.imag() != 0.0) {
                columns.push_back(c);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(c)] * operator_scale * (tau_s * v.imag())));
            }
            if (v.real() != 0.0) {
                const PetscInt gc = q_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(gc)] * operator_scale * (tau_s * v.real())));
            }
        }
        for (std::uint32_t e = problem.a_qphi.row_offsets[row];
             e < problem.a_qphi.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.a_qphi.column_indices[e]);
            const auto &v = problem.a_qphi.values[e];
            if (v.real() != 0.0) {
                const PetscInt gc = phi_real + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(gc)] * operator_scale * v.real()));
            }
            if (v.imag() != 0.0) {
                const PetscInt gc = phi_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(gc)] * operator_scale * (-v.imag())));
            }
        }
        if (!insert_row(r_re)) {
            return false;
        }

        // Imag q row: scale * (A_i - tau*s*B_r) q_r + scale * (A_r + tau*s*B_i) q_i
        //             + scale * A_qphi_i phi_r + scale * A_qphi_r phi_i.
        columns.clear();
        values.clear();
        for (std::uint32_t e = problem.a_qq.row_offsets[row];
             e < problem.a_qq.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.a_qq.column_indices[e]);
            const auto &v = problem.a_qq.values[e];
            if (v.imag() != 0.0) {
                columns.push_back(c);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(c)] * operator_scale * v.imag()));
            }
            if (v.real() != 0.0) {
                const PetscInt gc = q_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(gc)] * operator_scale * v.real()));
            }
        }
        for (std::uint32_t e = problem.b_qq.row_offsets[row];
             e < problem.b_qq.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.b_qq.column_indices[e]);
            const auto &v = problem.b_qq.values[e];
            if (v.real() != 0.0) {
                columns.push_back(c);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(c)] * operator_scale * (-tau_s * v.real())));
            }
            if (v.imag() != 0.0) {
                const PetscInt gc = q_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(gc)] * operator_scale * (tau_s * v.imag())));
            }
        }
        for (std::uint32_t e = problem.a_qphi.row_offsets[row];
             e < problem.a_qphi.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.a_qphi.column_indices[e]);
            const auto &v = problem.a_qphi.values[e];
            if (v.imag() != 0.0) {
                const PetscInt gc = phi_real + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(gc)] * operator_scale * v.imag()));
            }
            if (v.real() != 0.0) {
                const PetscInt gc = phi_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(gc)] * operator_scale * v.real()));
            }
        }
        if (!insert_row(r_im)) {
            return false;
        }
    }

    for (std::uint64_t row = 0u; row < phi; ++row) {
        const PetscInt p_re = phi_real + static_cast<PetscInt>(row);
        const PetscInt p_im = phi_imag + static_cast<PetscInt>(row);
        const double d_re = eq[static_cast<std::size_t>(p_re)];
        const double d_im = eq[static_cast<std::size_t>(p_im)];

        // Real phi row: pot_scale * (A_phiq_r q_r - A_phiq_i q_i + P_r phi_r - P_i phi_i).
        columns.clear();
        values.clear();
        for (std::uint32_t e = problem.a_phiq.row_offsets[row];
             e < problem.a_phiq.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.a_phiq.column_indices[e]);
            const auto &v = problem.a_phiq.values[e];
            if (v.real() != 0.0) {
                columns.push_back(c);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(c)] * pot_scale * v.real()));
            }
            if (v.imag() != 0.0) {
                const PetscInt gc = q_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(gc)] * pot_scale * (-v.imag())));
            }
        }
        for (std::uint32_t e = problem.p.row_offsets[row];
             e < problem.p.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.p.column_indices[e]);
            const auto &v = problem.p.values[e];
            if (v.real() != 0.0) {
                const PetscInt gc = phi_real + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(gc)] * pot_scale * v.real()));
            }
            if (v.imag() != 0.0) {
                const PetscInt gc = phi_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_re * eq[static_cast<std::size_t>(gc)] * pot_scale * (-v.imag())));
            }
        }
        if (!insert_row(p_re)) {
            return false;
        }

        // Imag phi row: pot_scale * (A_phiq_i q_r + A_phiq_r q_i + P_i phi_r + P_r phi_i).
        columns.clear();
        values.clear();
        for (std::uint32_t e = problem.a_phiq.row_offsets[row];
             e < problem.a_phiq.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.a_phiq.column_indices[e]);
            const auto &v = problem.a_phiq.values[e];
            if (v.imag() != 0.0) {
                columns.push_back(c);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(c)] * pot_scale * v.imag()));
            }
            if (v.real() != 0.0) {
                const PetscInt gc = q_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(gc)] * pot_scale * v.real()));
            }
        }
        for (std::uint32_t e = problem.p.row_offsets[row];
             e < problem.p.row_offsets[row + 1u]; ++e) {
            const PetscInt c = static_cast<PetscInt>(problem.p.column_indices[e]);
            const auto &v = problem.p.values[e];
            if (v.imag() != 0.0) {
                const PetscInt gc = phi_real + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(gc)] * pot_scale * v.imag()));
            }
            if (v.real() != 0.0) {
                const PetscInt gc = phi_imag + c;
                columns.push_back(gc);
                values.push_back(static_cast<PetscScalar>(
                    d_im * eq[static_cast<std::size_t>(gc)] * pot_scale * v.real()));
            }
        }
        if (!insert_row(p_im)) {
            return false;
        }
    }

    if (MatAssemblyBegin(matrix, MAT_FINAL_ASSEMBLY) != 0 ||
        MatAssemblyEnd(matrix, MAT_FINAL_ASSEMBLY) != 0) {
        return false;
    }
    if (solver->symmetric_ldlt) {
        if (MatSetOption(matrix, MAT_SYMMETRIC, PETSC_TRUE) != 0 ||
            MatSetOption(matrix, MAT_SPD, PETSC_FALSE) != 0) {
            return false;
        }
    }
    return true;
}

}  // namespace augmented_shift_detail

inline bool floquet_augmented_shift_problem_is_hermitian_reciprocal(
    const FloquetAugmentedShiftProblem &problem) noexcept
{
    return augmented_shift_detail::detect_floquet_hermitian_reciprocity(problem);
}

// Assemble and factor the shift-invariant Floquet augmented matrix directly
// from complex CSR blocks.  Locks the sparsity pattern with
// MAT_NEW_NONZERO_LOCATION_ERR so subsequent shifts reuse the single MUMPS
// METIS symbolic analysis and ordering via SAME_NONZERO_PATTERN.
inline bool create_floquet_augmented_shift_solver(
    const FloquetAugmentedShiftProblem &problem,
    double operator_scale,
    double shift_omega,
    AugmentedShiftSolver *out)
{
    namespace detail = augmented_shift_detail;
    if (out == nullptr || !kAugmentedShiftSolverAvailable) {
        return false;
    }
    destroy_augmented_shift_solver(out);
    const std::uint64_t q = problem.q_complex_count;
    const std::uint64_t phi = problem.phi_complex_count;
    if (q == 0u || phi == 0u ||
        (problem.phase_sign != 1 && problem.phase_sign != -1) ||
        !std::isfinite(operator_scale) || operator_scale <= 0.0 ||
        !std::isfinite(shift_omega) ||
        !std::isfinite(problem.mu0_t_m_a) || problem.mu0_t_m_a <= 0.0 ||
        !detail::complex_csr_shape_matches(problem.a_qq, q, q) ||
        !detail::complex_csr_shape_matches(problem.b_qq, q, q) ||
        !detail::complex_csr_shape_matches(problem.a_qphi, q, phi) ||
        !detail::complex_csr_shape_matches(problem.a_phiq, phi, q) ||
        !detail::complex_csr_shape_matches(problem.p, phi, phi)) {
        return false;
    }

    const std::uint64_t dimension = 2u * (q + phi);
    if (dimension > static_cast<std::uint64_t>(std::numeric_limits<PetscInt>::max())) {
        return false;
    }
    const PetscInt q_count = static_cast<PetscInt>(q);
    const PetscInt phi_count = static_cast<PetscInt>(phi);
    const PetscInt rows = static_cast<PetscInt>(dimension);

    std::vector<PetscInt> row_nonzeros(static_cast<std::size_t>(rows), 0);
    for (std::uint64_t row = 0u; row < q; ++row) {
        const std::uint64_t a_cnt = static_cast<std::uint64_t>(
            problem.a_qq.row_offsets[row + 1u] - problem.a_qq.row_offsets[row]);
        const std::uint64_t b_cnt = static_cast<std::uint64_t>(
            problem.b_qq.row_offsets[row + 1u] - problem.b_qq.row_offsets[row]);
        const std::uint64_t qp_cnt = static_cast<std::uint64_t>(
            problem.a_qphi.row_offsets[row + 1u] - problem.a_qphi.row_offsets[row]);
        const std::uint64_t upper = 2u * (a_cnt + b_cnt + qp_cnt);
        const PetscInt cap = static_cast<PetscInt>(std::min<std::uint64_t>(upper, dimension));
        row_nonzeros[static_cast<std::size_t>(row)] = cap;
        row_nonzeros[static_cast<std::size_t>(q + row)] = cap;
    }
    for (std::uint64_t row = 0u; row < phi; ++row) {
        const std::uint64_t pq_cnt = static_cast<std::uint64_t>(
            problem.a_phiq.row_offsets[row + 1u] - problem.a_phiq.row_offsets[row]);
        const std::uint64_t p_cnt = static_cast<std::uint64_t>(
            problem.p.row_offsets[row + 1u] - problem.p.row_offsets[row]);
        const std::uint64_t upper = 2u * (pq_cnt + p_cnt);
        const PetscInt cap = static_cast<PetscInt>(std::min<std::uint64_t>(upper, dimension));
        row_nonzeros[static_cast<std::size_t>(2u * q + row)] = cap;
        row_nonzeros[static_cast<std::size_t>(2u * q + phi + row)] = cap;
    }

    Mat matrix = nullptr;
    if (MatCreateSeqAIJ(PETSC_COMM_SELF, rows, rows, 0, row_nonzeros.data(), &matrix) != 0) {
        return false;
    }
    out->matrix = matrix;
    out->phi_count = 2 * phi_count;
    out->effective_phi_count = 2 * phi_count;
    out->symmetric_ldlt = detail::detect_floquet_hermitian_reciprocity(problem);
    out->gauge_augmented = false;
    out->single_node_pin_gauge = false;
    out->mu0_t_m_a = problem.mu0_t_m_a;
    out->rhs_rotation_sign = problem.phase_sign;
    if (MatSetOption(matrix, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) != 0 ||
        !detail::populate_floquet_augmented_matrix(problem, operator_scale, shift_omega, out)) {
        destroy_augmented_shift_solver(out);
        return false;
    }
    (void)MatSetOption(matrix, MAT_NEW_NONZERO_LOCATION_ERR, PETSC_TRUE);
    return detail::factor_augmented_shift_matrix(2 * q_count, out);
}

// Update an existing Floquet AugmentedShiftSolver to a new shift_omega while
// reusing its locked sparsity pattern and single MUMPS METIS symbolic ordering.
inline bool update_floquet_augmented_shift_solver(
    const FloquetAugmentedShiftProblem &problem,
    double operator_scale,
    double shift_omega,
    AugmentedShiftSolver *solver)
{
    namespace detail = augmented_shift_detail;
    if (solver == nullptr || !kAugmentedShiftSolverAvailable) {
        return false;
    }
    if (!solver->symbolic_analysis_done || solver->matrix == nullptr ||
        solver->ksp == nullptr ||
        solver->split_q_count != static_cast<PetscInt>(2u * problem.q_complex_count) ||
        solver->phi_count != static_cast<PetscInt>(2u * problem.phi_complex_count) ||
        solver->rhs_rotation_sign != problem.phase_sign ||
        std::abs(solver->mu0_t_m_a - problem.mu0_t_m_a) > 1.0e-18) {
        return create_floquet_augmented_shift_solver(
            problem, operator_scale, shift_omega, solver);
    }
#if defined(PETSC_HAVE_MUMPS)
    if (MatZeroEntries(solver->matrix) != 0 ||
        !detail::populate_floquet_augmented_matrix(
            problem, operator_scale, shift_omega, solver)) {
        return false;
    }
    PetscPushErrorHandler(PetscReturnErrorHandler, nullptr);
    PC pc = nullptr;
    Mat factor = nullptr;
    bool ok =
        KSPSetOperators(solver->ksp, solver->matrix, solver->matrix) == 0 &&
        KSPSetUp(solver->ksp) == 0 &&
        KSPGetPC(solver->ksp, &pc) == 0 &&
        PCFactorGetMatrix(pc, &factor) == 0;
    if (!ok && KSPGetPC(solver->ksp, &pc) == 0 && PCFactorGetMatrix(pc, &factor) == 0) {
        PetscInt infog1 = 0;
        if (MatMumpsGetInfog(factor, 1, &infog1) == 0 &&
            (infog1 == -8 || infog1 == -9 || infog1 == -13)) {
            constexpr int kIcntl14Escalations[] = {120, 250};
            for (int next_icntl14 : kIcntl14Escalations) {
                if (next_icntl14 <= solver->icntl14_percent) {
                    continue;
                }
                if (MatMumpsSetIcntl(factor, 14, next_icntl14) == 0 &&
                    KSPSetOperators(solver->ksp, solver->matrix, solver->matrix) == 0 &&
                    KSPSetUp(solver->ksp) == 0) {
                    solver->icntl14_percent = next_icntl14;
                    ok = true;
                    break;
                }
            }
        }
    }
    if (ok) {
        detail::read_mumps_diagnostics(factor, solver);
        ++solver->numeric_factorization_count;
    }
    PetscPopErrorHandler();
    return ok;
#else
    return false;
#endif
}

// Query exact complex negative Sylvester inertia n_-(H_f) at frequency_hz for a
// Hermitian reciprocal Floquet problem using MUMPS LDL^T INFOG(12)/2.
inline bool query_floquet_augmented_shift_inertia(
    const FloquetAugmentedShiftProblem &problem,
    double operator_scale,
    double frequency_hz,
    AugmentedShiftSolver *solver,
    std::int64_t *out_n_neg_complex,
    bool allow_jitter = true)
{
    if (solver == nullptr || out_n_neg_complex == nullptr ||
        !std::isfinite(frequency_hz) || frequency_hz < 0.0 ||
        !std::isfinite(operator_scale) || !(operator_scale > 0.0)) {
        return false;
    }
    constexpr double kTwoPi = 6.283185307179586476925286766559;
    constexpr double kJitters[] = {0.0, 1.0e-9, -1.0e-9, 1.0e-7, -1.0e-7};
    for (double jitter : kJitters) {
        if (!allow_jitter && jitter != 0.0) return false;
        double probed_hz = frequency_hz;
        if (jitter != 0.0) {
            const double delta = frequency_hz > 0.0
                ? std::abs(frequency_hz * jitter)
                : std::abs(jitter) * 1.0e3;
            probed_hz = frequency_hz + (jitter > 0.0 ? delta : -delta);
            if (probed_hz < 0.0) {
                continue;
            }
        }
        const double shift_omega = kTwoPi * probed_hz;
        if (!update_floquet_augmented_shift_solver(
                problem, operator_scale, shift_omega, solver)) {
            return false;
        }
        if (!solver->symmetric_ldlt) {
            return false;
        }
        if (solver->inertia_valid) {
            *out_n_neg_complex = solver->inertia_neg_real / 2;
            return true;
        }
    }
    return false;
}

// y = S_sigma^{-1} r: the q-block of K_sigma^{-1} [r; 0].
// Accounts for diagonal congruence equilibration D H D:
//   H u = [r; 0]  <=>  (D H D) u_tilde = [D_q r; 0],  u_q = D_q u_tilde_q.
inline PetscErrorCode apply_augmented_shift_solver(AugmentedShiftSolver *solver, Vec r, Vec y)
{
    if (solver == nullptr || solver->ksp == nullptr || r == nullptr || y == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    PetscInt size = 0;
    if (VecGetSize(r, &size) != 0 || size != solver->split_q_count) {
        return PETSC_ERR_ARG_SIZ;
    }
    const bool has_eq =
        solver->equilibration.size() == static_cast<std::size_t>(solver->dimension);
    const PetscScalar *input = nullptr;
    PetscScalar *rhs = nullptr;
    if (VecGetArrayRead(r, &input) != 0) {
        return PETSC_ERR_LIB;
    }
    if (VecGetArray(solver->rhs, &rhs) != 0) {
        VecRestoreArrayRead(r, &input);
        return PETSC_ERR_LIB;
    }
    if (solver->rhs_rotation_sign != 0 && (solver->split_q_count % 2 == 0)) {
        // Left-multiplication of the q-row by R^T maps b -> R^T b where
        // (R^T b)_re = -s * b_im, (R^T b)_im = +s * b_re.
        const PetscInt half = solver->split_q_count / 2;
        const PetscScalar s = static_cast<PetscScalar>(solver->rhs_rotation_sign);
        for (PetscInt index = 0; index < half; ++index) {
            const PetscScalar b_re = -s * input[half + index];
            const PetscScalar b_im = s * input[index];
            rhs[index] = has_eq
                ? static_cast<PetscScalar>(
                      solver->equilibration[static_cast<std::size_t>(index)]) * b_re
                : b_re;
            rhs[half + index] = has_eq
                ? static_cast<PetscScalar>(
                      solver->equilibration[static_cast<std::size_t>(half + index)]) * b_im
                : b_im;
        }
    } else {
        for (PetscInt index = 0; index < solver->split_q_count; ++index) {
            rhs[index] = has_eq
                ? static_cast<PetscScalar>(
                      solver->equilibration[static_cast<std::size_t>(index)]) *
                      input[index]
                : input[index];
        }
    }
    for (PetscInt index = solver->split_q_count; index < solver->dimension; ++index) {
        rhs[index] = static_cast<PetscScalar>(0.0);
    }
    VecRestoreArray(solver->rhs, &rhs);
    VecRestoreArrayRead(r, &input);
    if (KSPSolve(solver->ksp, solver->rhs, solver->solution) != 0) {
        return PETSC_ERR_NOT_CONVERGED;
    }
    ++solver->apply_count;
    const PetscScalar *solution = nullptr;
    PetscScalar *output = nullptr;
    if (VecGetArrayRead(solver->solution, &solution) != 0) {
        return PETSC_ERR_LIB;
    }
    if (VecGetArray(y, &output) != 0) {
        VecRestoreArrayRead(solver->solution, &solution);
        return PETSC_ERR_LIB;
    }
    bool finite_output = true;
    for (PetscInt index = 0; index < solver->split_q_count; ++index) {
        const PetscScalar value = has_eq
            ? static_cast<PetscScalar>(
                  solver->equilibration[static_cast<std::size_t>(index)]) *
                  solution[index]
            : solution[index];
        if (!std::isfinite(static_cast<double>(PetscRealPart(value))) ||
            !std::isfinite(static_cast<double>(PetscImaginaryPart(value)))) {
            finite_output = false;
            output[index] = static_cast<PetscScalar>(0.0);
        } else {
            output[index] = value;
        }
    }
    VecRestoreArray(y, &output);
    VecRestoreArrayRead(solver->solution, &solution);
    return finite_output ? 0 : PETSC_ERR_NOT_CONVERGED;
}

inline PetscErrorCode augmented_shift_pc_apply(PC pc, Vec x, Vec y)
{
    void *raw = nullptr;
    if (PCShellGetContext(pc, &raw) != 0 || raw == nullptr) {
        return PETSC_ERR_ARG_NULL;
    }
    return apply_augmented_shift_solver(static_cast<AugmentedShiftSolver *>(raw), x, y);
}

// Install the exact augmented solve as the shift-invert preconditioner.  The
// caller keeps ownership of `solver` and must keep it alive while `pc` can be
// applied (including when an EPS is intentionally leaked after a failed solve).
inline PetscErrorCode configure_augmented_shift_pc(PC pc, AugmentedShiftSolver *solver)
{
    PetscErrorCode error = PCSetType(pc, PCSHELL);
    if (error == 0) {
        error = PCShellSetContext(pc, solver);
    }
    if (error == 0) {
        error = PCShellSetApply(pc, augmented_shift_pc_apply);
    }
    if (error == 0) {
        error = PCShellSetName(
            pc,
            solver != nullptr && solver->symmetric_ldlt
                ? "k0_augmented_exact_shift_mumps_ldlt"
                : "k0_augmented_exact_shift_mumps");
    }
    return error;
}

}  // namespace fullmag::fem::frequency_domain

#endif  // FULLMAG_FEM_WITH_SLEPC
