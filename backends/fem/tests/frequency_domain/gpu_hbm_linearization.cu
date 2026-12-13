#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <vector>

// The contract deliberately downloads this small tetrahedron Jacobian. The
// solver does not. Each test direction exercises different spins and modes.
bool verify_gpu_hbm_linearization(fullmag::fem::nonlinear::gpu::OrbitField &field,
                                  const fullmag::fem::fd::ConservativeOrbitProblem &problem) {
    using namespace fullmag::fem::nonlinear::gpu;
    // The impossible 20+ TiB dense layout must be refused without trying
    // to allocate its matrix or consuming a library workspace.
    try {
        (void)hbm::Layout::make(1000000, 1, 64, 129, 24, 24);
        return false;
    } catch (const std::length_error &) {
    }
    hbm::ConservativeSystem system(field, problem);
    const int n = system.shape.coefficients() + 2;
    std::vector<double> x(n), plus(n), minus(n), direction(n), trial(n);
    std::vector<double> jac(static_cast<std::size_t>(n)*n);
    system.x.download(x.data(), n);
    if (!system.evaluate(system.x)) return false;
    system.assemble();
    system.jacobian.download(jac.data(), jac.size());
    const auto sample = [&](double h, std::vector<double> &r) {
        for (int i = 0; i < n; ++i) trial[i] = x[i] + h*direction[i];
        system.trial.upload(trial.data(), n);
        if (!system.evaluate(system.trial)) return false;
        system.residual.download(r.data(), n);
        return true;
    };
    constexpr double h = 2.e-6;
    double worst = 0;
    for (int run = 1; run <= 3; ++run) {
        for (int i = 0; i < n; ++i) direction[i] = std::sin(0.37*(i+3)*run);
        if (!sample(h, plus) || !sample(-h, minus)) return false;
        for (int i = 0; i < n; ++i) {
            double tangent = 0.0;
            for (int col = 0; col < n; ++col) tangent += jac[col*n+i] * direction[col];
            const double fd = (plus[i]-minus[i]) / (2*h);
            if (!std::isfinite(fd) || !std::isfinite(tangent)) return false;
            worst = std::max(worst, std::abs(tangent-fd) / std::max(1.0, std::abs(fd)));
        }
    }
    std::fprintf(stderr, "2A GPU HBM full directional derivative error %.12g\n", worst);
    return worst < 2.e-7;
}
