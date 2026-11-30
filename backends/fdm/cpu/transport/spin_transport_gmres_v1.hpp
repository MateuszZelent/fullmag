#pragma once

#include <fullmag/fdm/cpu/spin_transport_v1.hpp>

#include <cstddef>
#include <functional>
#include <vector>

namespace fullmag::fdm::cpu::transport::spin::v1::detail {

using MatrixFreeApply =
    std::function<SolveResult(const std::vector<double> &, std::vector<double> &)>;
using RawOperatorApply =
    std::function<SolveResult(const double *, double *, std::size_t)>;
using RawPreconditionerApply =
    std::function<void(const double *, double *, std::size_t)>;

struct GmresWorkspace {
    std::vector<double> basis;
    std::vector<double> hessenberg;
    std::vector<double> cosine;
    std::vector<double> sine;
    std::vector<double> projected_rhs;
    std::vector<double> coefficients;
    std::vector<double> applied;
    std::vector<double> residual;
    std::vector<double> preconditioned;
    std::vector<double> y_update;

    void prepare(std::size_t dimension, std::size_t max_cycle);
};

double l2_norm(const std::vector<double> &values);

SolveResult block_gmres(const std::vector<double> &rhs,
                        const SolverOptions &options,
                        double tolerance,
                        const RawOperatorApply &apply,
                        const RawPreconditionerApply &right_preconditioner,
                        std::vector<double> &solution,
                        std::size_t &iterations,
                        double &recursive_residual,
                        GmresWorkspace *workspace = nullptr);

SolveResult block_gmres(const std::vector<double> &rhs,
                        const SolverOptions &options,
                        double tolerance,
                        const MatrixFreeApply &apply,
                        std::vector<double> &solution,
                        std::size_t &iterations,
                        double &recursive_residual);

SolveResult solve_with_initial_guess(const Problem &problem,
                                     const SolverOptions &options,
                                     const std::vector<Vector3> *initial_guess);

} // namespace fullmag::fdm::cpu::transport::spin::v1::detail
