#include "spin_transport_gmres_v1.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <stdexcept>
#include <utility>

namespace fullmag::fdm::cpu::transport::spin::v1::detail {
namespace {

bool checked_product(std::size_t left, std::size_t right, std::size_t &result) {
    if (left != 0 && right > std::numeric_limits<std::size_t>::max() / left) {
        return false;
    }
    result = left * right;
    return true;
}

double vector_dot_raw(const double *left, const double *right, std::size_t count) {
    double result = 0.0;
    for (std::size_t index = 0; index < count; ++index) {
        result += left[index] * right[index];
    }
    return result;
}

double l2_norm_raw(const double *values, std::size_t count) {
    double result = 0.0;
    for (std::size_t index = 0; index < count; ++index) {
        result += values[index] * values[index];
    }
    return std::sqrt(result);
}

void axpy_raw(double *target, double factor, const double *source, std::size_t count) {
    for (std::size_t index = 0; index < count; ++index) {
        target[index] += factor * source[index];
    }
}

bool back_substitute_flat(const double *hessenberg,
                          std::size_t stride,
                          const double *rhs,
                          std::size_t count,
                          double *solution) {
    for (std::size_t reverse = 0; reverse < count; ++reverse) {
        const std::size_t row = count - 1 - reverse;
        double value = rhs[row];
        const double *hessenberg_row = hessenberg + row * stride;
        for (std::size_t column = row + 1; column < count; ++column) {
            value -= hessenberg_row[column] * solution[column];
        }
        const double diagonal = hessenberg_row[row];
        if (!std::isfinite(diagonal) || diagonal == 0.0) {
            return false;
        }
        solution[row] = value / diagonal;
    }
    return true;
}

SolveResult failure(Status status, std::string message) {
    return {status, std::move(message), {}};
}

} // namespace

void GmresWorkspace::prepare(std::size_t dimension, std::size_t max_cycle) {
    std::size_t basis_len = 0;
    std::size_t hessenberg_len = 0;
    if (max_cycle == std::numeric_limits<std::size_t>::max() ||
        !checked_product(max_cycle + 1, dimension, basis_len) ||
        !checked_product(max_cycle + 1, max_cycle, hessenberg_len)) {
        throw std::length_error("spin GMRES Krylov workspace length overflows size_t");
    }
    if (basis.size() < basis_len) {
        basis.resize(basis_len);
    }
    if (hessenberg.size() < hessenberg_len) {
        hessenberg.resize(hessenberg_len);
    }
    if (cosine.size() < max_cycle) {
        cosine.resize(max_cycle);
    }
    if (sine.size() < max_cycle) {
        sine.resize(max_cycle);
    }
    if (projected_rhs.size() < max_cycle + 1) {
        projected_rhs.resize(max_cycle + 1);
    }
    if (coefficients.size() < max_cycle) {
        coefficients.resize(max_cycle);
    }
    if (applied.size() < dimension) {
        applied.resize(dimension);
    }
    if (residual.size() < dimension) {
        residual.resize(dimension);
    }
    if (preconditioned.size() < dimension) {
        preconditioned.resize(dimension);
    }
    if (y_update.size() < dimension) {
        y_update.resize(dimension);
    }
}

double l2_norm(const std::vector<double> &values) {
    return l2_norm_raw(values.data(), values.size());
}

SolveResult block_gmres(const std::vector<double> &rhs,
                        const SolverOptions &options,
                        double tolerance,
                        const RawOperatorApply &apply,
                        const RawPreconditionerApply &right_preconditioner,
                        std::vector<double> &solution,
                        std::size_t &iterations,
                        double &recursive_residual,
                        GmresWorkspace *workspace) {
    const std::size_t n = rhs.size();
    const bool has_warm_start = solution.size() == n;
    if (!has_warm_start) {
        solution.assign(n, 0.0);
    }
    iterations = 0;
    if (n == 0) {
        recursive_residual = 0.0;
        return {Status::ok, {}, {}};
    }

    const double initial_solution_norm =
        has_warm_start ? l2_norm_raw(solution.data(), n) : 0.0;
    if (!std::isfinite(initial_solution_norm)) {
        return failure(Status::numerical_failure,
                       "spin block GMRES initial guess contains non-finite values");
    }

    const std::size_t max_cycle = std::min(options.gmres_restart, options.max_iterations);
    GmresWorkspace owned_workspace;
    GmresWorkspace &ws = workspace != nullptr ? *workspace : owned_workspace;
    ws.prepare(n, max_cycle);

    const bool use_preconditioner = static_cast<bool>(right_preconditioner);
    bool first_restart = true;
    while (true) {
        if (first_restart && initial_solution_norm == 0.0) {
            std::copy(rhs.begin(), rhs.end(), ws.residual.begin());
        } else {
            if (auto result = apply(solution.data(), ws.applied.data(), n); !result.ok()) {
                return result;
            }
            for (std::size_t index = 0; index < n; ++index) {
                ws.residual[index] = rhs[index] - ws.applied[index];
            }
        }
        first_restart = false;

        const double beta = l2_norm_raw(ws.residual.data(), n);
        if (!std::isfinite(beta)) {
            return failure(Status::numerical_failure,
                           "spin block GMRES encountered a non-finite residual");
        }
        recursive_residual = beta;
        if (beta <= tolerance) {
            return {Status::ok, {}, {}};
        }
        if (iterations >= options.max_iterations) {
            return failure(Status::did_not_converge,
                           "spin block GMRES exhausted the iteration budget");
        }

        const std::size_t cycle =
            std::min(options.gmres_restart, options.max_iterations - iterations);
        double *v0 = ws.basis.data();
        const double inv_beta = 1.0 / beta;
        for (std::size_t index = 0; index < n; ++index) {
            v0[index] = ws.residual[index] * inv_beta;
        }

        std::fill_n(ws.hessenberg.data(), (cycle + 1) * cycle, 0.0);
        std::fill_n(ws.cosine.data(), cycle, 0.0);
        std::fill_n(ws.sine.data(), cycle, 0.0);
        std::fill_n(ws.projected_rhs.data(), cycle + 1, 0.0);
        ws.projected_rhs[0] = beta;

        std::size_t used = 0;
        for (std::size_t column = 0; column < cycle; ++column) {
            const double *v_col = ws.basis.data() + column * n;
            double *v_next = ws.basis.data() + (column + 1) * n;
            if (use_preconditioner) {
                right_preconditioner(v_col, ws.preconditioned.data(), n);
                if (auto result = apply(ws.preconditioned.data(), v_next, n); !result.ok()) {
                    return result;
                }
            } else {
                if (auto result = apply(v_col, v_next, n); !result.ok()) {
                    return result;
                }
            }
            const double column_norm = l2_norm_raw(v_next, n);
            if (!std::isfinite(column_norm)) {
                return failure(Status::numerical_failure,
                               "spin block GMRES operator produced a non-finite Krylov vector");
            }
            for (std::size_t pass = 0; pass < 2; ++pass) {
                for (std::size_t row = 0; row <= column; ++row) {
                    const double *v_row = ws.basis.data() + row * n;
                    const double coefficient = vector_dot_raw(v_row, v_next, n);
                    ws.hessenberg[row * cycle + column] += coefficient;
                    axpy_raw(v_next, -coefficient, v_row, n);
                }
            }
            const double subdiagonal_norm = l2_norm_raw(v_next, n);
            ws.hessenberg[(column + 1) * cycle + column] = subdiagonal_norm;
            const double threshold =
                32.0 * std::numeric_limits<double>::epsilon() * column_norm;
            if (subdiagonal_norm > threshold) {
                const double inverse = 1.0 / subdiagonal_norm;
                for (std::size_t index = 0; index < n; ++index) {
                    v_next[index] *= inverse;
                }
            } else {
                std::fill_n(v_next, n, 0.0);
            }

            for (std::size_t row = 0; row < column; ++row) {
                const double upper = ws.hessenberg[row * cycle + column];
                const double lower = ws.hessenberg[(row + 1) * cycle + column];
                ws.hessenberg[row * cycle + column] =
                    ws.cosine[row] * upper + ws.sine[row] * lower;
                ws.hessenberg[(row + 1) * cycle + column] =
                    -ws.sine[row] * upper + ws.cosine[row] * lower;
            }
            const double diagonal = ws.hessenberg[column * cycle + column];
            const double subdiagonal = ws.hessenberg[(column + 1) * cycle + column];
            const double magnitude = std::hypot(diagonal, subdiagonal);
            if (!std::isfinite(magnitude) || magnitude == 0.0) {
                return failure(Status::singular_operator,
                               "spin block GMRES encountered a singular Krylov basis");
            }
            ws.cosine[column] = diagonal / magnitude;
            ws.sine[column] = subdiagonal / magnitude;
            ws.hessenberg[column * cycle + column] = magnitude;
            ws.hessenberg[(column + 1) * cycle + column] = 0.0;
            const double upper_rhs = ws.projected_rhs[column];
            ws.projected_rhs[column] = ws.cosine[column] * upper_rhs;
            ws.projected_rhs[column + 1] = -ws.sine[column] * upper_rhs;
            used = column + 1;
            ++iterations;
            if (std::abs(ws.projected_rhs[column + 1]) <= tolerance ||
                iterations >= options.max_iterations) {
                break;
            }
        }

        if (!back_substitute_flat(ws.hessenberg.data(),
                                  cycle,
                                  ws.projected_rhs.data(),
                                  used,
                                  ws.coefficients.data())) {
            return failure(Status::singular_operator,
                           "spin block GMRES triangular solve is singular");
        }
        if (use_preconditioner) {
            std::fill_n(ws.y_update.data(), n, 0.0);
            for (std::size_t column = 0; column < used; ++column) {
                axpy_raw(ws.y_update.data(),
                         ws.coefficients[column],
                         ws.basis.data() + column * n,
                         n);
            }
            right_preconditioner(ws.y_update.data(), ws.preconditioned.data(), n);
            axpy_raw(solution.data(), 1.0, ws.preconditioned.data(), n);
        } else {
            for (std::size_t column = 0; column < used; ++column) {
                axpy_raw(solution.data(),
                         ws.coefficients[column],
                         ws.basis.data() + column * n,
                         n);
            }
        }
    }
}

SolveResult block_gmres(const std::vector<double> &rhs,
                        const SolverOptions &options,
                        double tolerance,
                        const MatrixFreeApply &apply,
                        std::vector<double> &solution,
                        std::size_t &iterations,
                        double &recursive_residual) {
    solution.assign(rhs.size(), 0.0);
    std::vector<double> input_scratch(rhs.size());
    std::vector<double> output_scratch;
    auto raw_apply = [&](const double *input, double *output, std::size_t size) -> SolveResult {
        input_scratch.assign(input, input + size);
        if (auto result = apply(input_scratch, output_scratch); !result.ok()) {
            return result;
        }
        if (output_scratch.size() != size) {
            return failure(Status::numerical_failure,
                           "spin block GMRES operator returned unexpected vector size");
        }
        std::copy(output_scratch.begin(), output_scratch.end(), output);
        return {Status::ok, {}, {}};
    };
    return block_gmres(rhs,
                       options,
                       tolerance,
                       raw_apply,
                       RawPreconditionerApply{},
                       solution,
                       iterations,
                       recursive_residual,
                       nullptr);
}

} // namespace fullmag::fdm::cpu::transport::spin::v1::detail
