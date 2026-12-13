#pragma once

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <vector>

// The contract deliberately downloads a small tetrahedron Jacobian. The
// solver does not. Fixed continuation coordinates are held constant in
// each trial and the last direction isolates the final Jacobian column.
template <class System>
bool check_hbm_derivatives(System &system, int n, const char *description) {
    std::vector<double> x(system.x.size()), trial(x.size()), plus(n), minus(n), direction(n);
    std::vector<double> jac(static_cast<std::size_t>(n)*n);
    system.x.download(x.data(), x.size());
    if (!system.evaluate(system.x)) return false;
    system.assemble();
    system.jacobian.download(jac.data(), jac.size());
    const auto sample = [&](double h, std::vector<double> &r) {
        trial = x;
        for (int i = 0; i < n; ++i) trial[i] = x[i] + h*direction[i];
        system.trial.upload(trial.data(), trial.size());
        if (!system.evaluate(system.trial)) return false;
        system.residual.download(r.data(), n);
        return true;
    };
    constexpr double h = 2.e-6;
    double worst = 0;
    for (int run = 1; run <= 4; ++run) {
        for (int i = 0; i < n; ++i) direction[i] = run == 4 ? double(i == n-1)
            : std::sin(0.37*(i+3)*run);
        if (!sample(h, plus) || !sample(-h, minus)) return false;
        for (int i = 0; i < n; ++i) {
            double tangent = 0.0;
            for (int col = 0; col < n; ++col) tangent += jac[col*n+i] * direction[col];
            const double fd = (plus[i]-minus[i]) / (2*h);
            if (!std::isfinite(fd) || !std::isfinite(tangent)) return false;
            worst = std::max(worst, std::abs(tangent-fd) / std::max(1.0, std::abs(fd)));
        }
    }
    std::fprintf(stderr, "%s GPU HBM full directional derivative error %.12g\n", description, worst);
    return worst < 2.e-7;
}
