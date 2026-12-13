#pragma once

#include "gpu/cuda/frequency_domain/nonlinear/hbm_chart.cuh"

#include <algorithm>
#include <array>
#include <cmath>

namespace fullmag::fem::nonlinear::gpu::hbm {

static __global__ void project_residual(Grid g, const double *local, double *r,
                                        unsigned long long *counter) {
    mark_kernel(counter);
    const int i = static_cast<int>(index());
    if (i >= g.shape.coefficients()) return;
    const int mode = i / g.shape.width(), row = i % g.shape.width();
    double sum = 0.0;
    for (std::size_t p = 0; p < g.phases; ++p) {
        sum += g.basis[p*g.shape.modes + mode].x * local[p*g.shape.width() + row];
    }
    r[i] = sum / g.phases;
}

// Column-major dense corrector. The Jacobian of the full nonlinear equations
// is unrelated to the time-evolution operator used for Floquet stability.
static __global__ void project_jacobian(Grid g, int n, const double2 *local, double *jac,
                                        unsigned long long *counter) {
    mark_kernel(counter);
    const auto i = index();
    const int nc = g.shape.coefficients(), width = g.shape.width();
    if (i >= static_cast<std::size_t>(n)*nc) return;
    const int row = i % nc, col = i / nc;
    const int directions = width + n - nc;
    const int j = col < nc ? col % width : width + col - nc;
    double sum = 0.0;
    for (std::size_t p = 0; p < g.phases; ++p) {
        const auto *basis = g.basis + p*g.shape.modes;
        const double2 a = local[(p*directions+j)*width + row%width];
        const double2 b = col < nc ? basis[col/width] : make_double2(1.0, 0.0);
        sum += basis[row/width].x * (a.x*b.x + a.y*b.y);
    }
    jac[static_cast<std::size_t>(col)*n + row] = sum / g.phases;
}

static __global__ void trial_update(int n, int capacity, const double *x, const double *step,
                                    double damping, double *trial, unsigned long long *counter) {
    mark_kernel(counter);
    const int i = static_cast<int>(index());
    if (i < capacity) trial[i] = i < n ? x[i] - damping * step[i] : x[i];
}

static __global__ void measure_residual(int n, const double *r, double *out,
                                        unsigned long long *counter) {
    mark_kernel(counter);
    double norm = 0.0;
    for (int i = threadIdx.x; i < n; i += threads) {
        norm = isfinite(r[i]) ? fmax(norm, fabs(r[i])) : CUDART_INF;
    }
    const double result = reduce<true>(norm);
    if (!threadIdx.x) *out = result;
}

class Nonconvergence final : public std::runtime_error {
public:
    using std::runtime_error::runtime_error;
};

struct Corrector {
    Workspace &ws;
    Shape shape;
    Buffer<double> x, trial, residual, step, jacobian, scratch;
    Buffer<int> pivots, info;
    Buffer<double> lu;
    int iterations = 0;

    Corrector(Workspace &workspace, Shape dimensions)
        : ws(workspace), shape(dimensions),
          x(ws, shape.coefficients() + 2), trial(ws, x.size()),
          residual(ws, x.size()), step(ws, x.size()),
          jacobian(ws, checked_product(x.size(), x.size())), scratch(ws, 8),
          pivots(ws, x.size()), info(ws, 1) {
        // Fixed and bordered correctors reuse the same allocation. Do not
        // assume that a library's workspace size is monotone across blocks.
        int count = 0;
        for (int n = shape.coefficients(); n <= static_cast<int>(x.size()); ++n) {
            int need = 0;
            check_solver(cusolverDnDgetrf_bufferSize(ws.solver(), n, n, jacobian.data(), n,
                                                      &need), "query HBM LU workspace");
            if (need < 0) throw std::overflow_error("HBM LU workspace exceeds cuSOLVER capacity");
            count = std::max(count, need);
        }
        StorageEstimate storage;
        storage.add<double>(static_cast<std::size_t>(count));
        storage.require_available("GPU HBM LU workspace");
        lu = Buffer<double>(ws, static_cast<std::size_t>(count));
    }

    void linear_solve(int n) {
        ScopedTimer timer(ws, ws.stats().linear_solve_seconds);
        int status = 0;
        step.copy_from(residual.data(), n);
        check_solver(cusolverDnDgetrf(ws.solver(), n, n, jacobian.data(), n,
                                      lu.data(), pivots.data(), info.data()), "HBM LU factorization");
        info.download(&status, 1);
        if (status > 0) throw Nonconvergence("nonlinear FEM GPU corrector is singular");
        if (status < 0) throw std::runtime_error("invalid cuSOLVER HBM LU argument");
        check_solver(cusolverDnDgetrs(ws.solver(), CUBLAS_OP_N, n, 1, jacobian.data(), n,
                                     pivots.data(), step.data(), n, info.data()), "HBM LU solve");
        info.download(&status, 1);
        if (status != 0) throw std::runtime_error("cuSOLVER HBM substitution failed");
        ++ws.stats().linear_solve_count;
    }

    double measure(const Buffer<double> &, int n) {
        measure_residual<<<1, threads, 0, ws.stream()>>>(
            n, residual.data(), scratch.data(), ws.counter());
        ws.launched("HBM projected defect");
        double norm = 0;
        scratch.download(&norm, 1);
        return norm;
    }

    template <class Equations>
    double newton(Equations &equations, int n, double tolerance, int limit) {
        ScopedTimer timer(ws, ws.stats().iteration_seconds);
        const auto evaluate = [&](const Buffer<double> &point) -> double {
            ws.check_interrupt();
            if (!equations.evaluate(point)) return std::numeric_limits<double>::infinity();
            return equations.measure(point, n);
        };
        double norm = evaluate(x);
        if (!std::isfinite(norm)) throw Nonconvergence("nonfinite HBM seed or Lambert antipode");
        for (iterations = 0; norm > tolerance; ++iterations) {
            if (iterations >= limit) {
                throw Nonconvergence("nonlinear FEM GPU Newton iteration limit reached");
            }
            {
                ScopedTimer assembly(ws, ws.stats().assembly_seconds);
                equations.assemble();
            }
            ws.check_interrupt();
            linear_solve(n);
            bool accepted = false;
            for (double damping = 1.0; damping >= 1.0/65536.0; damping *= 0.5) {
                trial_update<<<blocks(trial.size()), threads, 0, ws.stream()>>>(
                    n, static_cast<int>(trial.size()), x.data(), step.data(), damping, trial.data(), ws.counter());
                ws.launched("HBM backtracking step");
                const double next = evaluate(trial);
                if (next <= tolerance || next < norm * (1.0 - 1.e-4*damping)) {
                    x.swap(trial);
                    norm = next;
                    accepted = true;
                    break;
                }
            }
            if (!accepted) throw Nonconvergence("nonlinear FEM GPU Newton line search stalled");
        }
        return norm;
    }
};

} // namespace fullmag::fem::nonlinear::gpu::hbm
