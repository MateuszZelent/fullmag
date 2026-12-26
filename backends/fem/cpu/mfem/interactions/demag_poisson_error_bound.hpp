#pragma once

/*
 * Energy-norm bound for the algebraic error of an airbox Poisson solve.
 *
 * With A the assembled SPD operator, x an approximate potential and r = b - A x,
 * the work of the field error on any magnetization displacement v satisfies
 *   |b(v)^T A^-1 r| <= ||M_s v||_L2 * ||r||_(D^-1),   A >= D > 0 diagonal.
 * This module owns D and the residual norm. It does not decide acceptance.
 * The kernels below are free of MFEM so that they can be checked in isolation.
 */

#include "cpu/mfem/relaxation/compensated_increment.hpp"
#include "src/relaxation_numerics.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <limits>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

// Curved Poisson requires one P2 potential space and exactly one complete
// exterior boundary, even when no relaxation proof is requested (RF).
bool mapped_airbox_boundary_is_complete(const Context &ctx);

// Largest 3*eta - eta^2 R^2 with eta*R <= beta. It follows from
// int |grad u + eta y u|^2 >= 0, y = x - x0, |y| <= R on the whole domain.
// A homogeneous Dirichlet boundary has no surface term (beta = infinity).
inline double poisson_airbox_coercivity(double radius_m, double beta_per_m)
{
    if (!std::isfinite(radius_m) || !(radius_m > 0.0) || !(beta_per_m > 0.0)) {
        return 0.0;
    }
    const double eta = std::min(1.5 / (radius_m * radius_m), beta_per_m / radius_m);
    return eta * (3.0 - eta * radius_m * radius_m);
}

// Lower bound of the smallest eigenvalue of the nodal tetrahedral mass matrix
// divided by the element volume. Zero marks an unsupported order.
inline double tetrahedral_mass_floor(int potential_order)
{
    return potential_order == 1 ? 0.0499 : potential_order == 2 ? 0.00727 : 0.0;
}

// Upper bound of ||b - A x||_(D^-1). The row residual uses error-free products
// and compensated sums because r is many orders smaller than its operands.
// Rows with zero inverse weight are eliminated essential values.
inline double poisson_residual_dual_norm(
    int rows,
    const int *offsets,
    const int *columns,
    const double *values,
    const double *rhs,
    const double *solution,
    const std::vector<double> &inverse_diagonal)
{
    double sum = 0.0;
    for (int i = 0; i < rows; ++i) {
        const double inverse = inverse_diagonal[static_cast<std::size_t>(i)];
        if (inverse == 0.0) {
            continue;
        }
        relaxation::CompensatedIncrement residual;
        residual.add(rhs[i]);
        for (int p = offsets[i]; p < offsets[i + 1]; ++p) {
            const double x = solution[columns[p]];
            const double product = values[p] * x;
            residual.add(-product);
            residual.add(-std::fma(values[p], x, -product));
        }
        const double bound = std::abs(residual.value()) + residual.roundoff();
        sum += bound * bound * inverse;
    }
    // Every summand is nonnegative. The factor covers its own rounding.
    return std::sqrt(sum) *
        (1.0 + relaxation::reduction_roundoff_bound(static_cast<std::size_t>(rows) + 8u));
}

/*
 * Build 1/D for the current operator, or leave it empty when the geometry,
 * element type, boundary coverage or reduction is outside the proof.
 */
void build_demag_poisson_error_weights(Context &ctx);

/* Evaluate the last linear system. NaN when no certificate is available. */
double demag_poisson_error_norm(
    const Context &ctx,
    const double *rhs,
    const double *solution);

/* Residual norm of the published field, or NaN when unavailable. */
double published_demag_poisson_error_norm(const Context &ctx);

/* True when the published demag field carries a finite residual norm. */
bool demag_poisson_error_norm_available(const Context &ctx);

} // namespace fullmag::fem
