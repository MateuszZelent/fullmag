#include "gpu/cuda/frequency_domain/nonlinear/hbm_driven.cuh"
#include "gpu_hbm_derivatives.cuh"

bool verify_gpu_driven_linearization(fullmag::fem::nonlinear::gpu::OrbitField &field,
                                     const fullmag::fem::fd::DrivenOrbitProblem &problem,
                                     double scale) {
    using namespace fullmag::fem::nonlinear::gpu;
    hbm::DrivenSystem system(field, problem, scale);
    const int n = system.shape.coefficients();
    system.set_scalars(0.97, 0.0);
    system.pump.amplitude = 0.68;
    if (!check_hbm_derivatives(system, n, "2B fixed")) return false;
    system.remember();
    std::vector<double> x(system.x.size());
    system.x.download(x.data(), x.size());
    for (int i = 0; i < n; ++i) x[i] += 0.005 * std::sin(i + 0.37);
    x[n] = 0.95;
    system.x.upload(x.data(), x.size());
    system.remember();
    system.pump.amplitude = 1.0;
    system.arc = true;
    system.predict(0.014);
    std::vector<double> predicted(x.size()), repeated(x.size());
    system.x.download(predicted.data(), predicted.size());
    if (!check_hbm_derivatives(system, n + 1, "2B PALC")) return false;

    // Discard the failed trial and verify both accepted endpoints survived.
    system.x.zero();
    system.predict(0.014);
    system.x.download(repeated.data(), repeated.size());
    if (repeated != predicted) return false;
    system.predict(1.e-25);
    return std::abs(system.published_plane(0.0) - 1.0) < 1.e-10;
}

// Start where the public cell starts, before the first RF increment. The
// independently assembled matrices in note 0853 fix these norms regardless
// of the ordering of the 25 periodic classes or the orientation of x and y.
bool verify_gpu_driven_cell_seed(fullmag::fem::nonlinear::gpu::OrbitField &field, double omega) {
    using namespace fullmag::fem::nonlinear::gpu;
    if (field.spin_count() != 25 || !field.has_periodic_cell()) return false;
    fullmag::fem::fd::DrivenOrbitProblem p{};
    p.spin_count = field.spin_count();
    p.harmonics = 3;
    p.phase_samples = 17;
    p.validation_samples = 35;
    p.seed_phase_count = p.output_phase_count = 32;
    p.gamma0_m_per_a_s = 2.211e5;
    p.periodic_cell = true;
    p.newton_rtol = 1.e-10;
    p.llg_residual_rtol = 1.e-8;
    p.max_iterations = 20;
    p.drive_cos_a_per_m_xyz[0] = p.drive_sin_a_per_m_xyz[1] = 1000.0;
    p.physics_fingerprint[0] = 0x2b;
    p.alpha_by_spin = field.alpha_by_spin().data();
    p.spin_action_j_s = field.spin_weights_j_s().data();
    std::vector<double> seed(3 * p.spin_count * p.seed_phase_count);
    for (std::size_t i = 2; i < seed.size(); i += 3) seed[i] = 1.0;
    p.reference_m_aos = p.seed_m_aos = seed.data();

    hbm::DrivenSystem system(field, p, omega);
    const int n = system.shape.coefficients();
    system.set_scalars(1.0, 0.0);
    system.pump.amplitude = 0.0;
    if (n != 350 || !system.evaluate(system.x)) return false;
    std::vector<double> h(3 * p.spin_count * p.phase_samples), residual(n), jacobian(n*n), delta(n);
    system.h.download(h.data(), h.size());
    system.residual.download(residual.data(), residual.size());
    system.assemble();
    system.jacobian.download(jacobian.data(), jacobian.size());

    const auto norms = [](const std::vector<double> &values) {
        double largest = 0.0, length = 0.0;
        for (const double v : values) {
            largest = std::max(largest, std::abs(v));
            length = std::hypot(length, v);
        }
        return std::array<double, 2>{largest, length};
    };
    double hx = 0.0, hy = 0.0, zmin = h[2], zmax = h[2], drift = 0.0;
    for (std::size_t i = 0; i < h.size(); i += 3) {
        hx = std::max(hx, std::abs(h[i]));
        hy = std::max(hy, std::abs(h[i+1]));
        zmin = std::min(zmin, h[i+2]);
        zmax = std::max(zmax, h[i+2]);
        for (int c = 0; c < 3; ++c) {
            if (!std::isfinite(h[i+c])) return false;
            drift = std::max(drift, std::abs(h[i+c] - h[i % (3*p.spin_count) + c]));
        }
    }
    const auto r = norms(residual), j = norms(jacobian);
    std::fprintf(stderr,
        "2B GPU static P1/P2 H=(%.15g,%.15g,[%.15g,%.15g]) drift=%.3g "
        "residual_inf=%.15g residual_2=%.15g J_max=%.15g J_F=%.15g\n",
        hx, hy, zmin, zmax, drift, r[0], r[1], j[0], j[1]);
    system.linear_solve(n);
    system.step.download(delta.data(), delta.size());
    double dc = 0.0, ac = 0.0, solve_error = 0.0;
    for (int i = 0; i < n; ++i) {
        double &peak = i < system.shape.width() ? dc : ac;
        peak = std::max(peak, std::abs(delta[i]));
        double e = -residual[i];
        for (int c = 0; c < n; ++c) e += jacobian[c*n+i] * delta[c];
        if (!std::isfinite(e)) return false;
        solve_error = std::max(solve_error, std::abs(e));
    }
    std::fprintf(stderr, "2B GPU static step DC=%.15g AC=%.3g ||J step - r||inf=%.3g\n",
                 dc, ac, solve_error);
    const bool derivative = check_hbm_derivatives(system, n, "2B static P1/P2");
    return derivative && drift < 1.e-6 && std::abs(hx-825.855334224) < 1.e-5 &&
           std::abs(hy-17085.326283632) < 1.e-5 &&
           std::abs(zmin-187394.48864621) < 1.e-5 && std::abs(zmax-203725.33096905) < 1.e-5 &&
           std::abs(r[0]-0.04325311112725) < 1.e-11 && std::abs(r[1]-0.115453091235476) < 1.e-11 &&
           std::abs(j[0]-33.50372092472) < 1.e-9 && std::abs(j[1]-408.421594011129) < 1.e-8 &&
           std::abs(dc-0.002578285870124) < 1.e-12 && ac < 1.e-12 && solve_error < 1.e-13;
}
