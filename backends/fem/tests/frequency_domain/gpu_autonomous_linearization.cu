#include "gpu/cuda/frequency_domain/nonlinear/hbm_autonomous.cuh"
#include "gpu_hbm_derivatives.cuh"

bool verify_gpu_autonomous_linearization(
    fullmag::fem::nonlinear::gpu::OrbitField &field,
    const fullmag::fem::fd::AutonomousOrbitProblem &problem, const double *seed,
    double j, double omega) {
    using namespace fullmag::fem::nonlinear::gpu;
    hbm::AutonomousSystem system(field, problem);
    system.initialize(seed);
    system.current_scale = std::abs(j);
    system.fixed_current = j;
    system.dc.frequency_scale = omega;
    system.set_scalars(0.94, j/std::abs(j));
    system.seed_state.copy_from(system.x.data(), system.x.size());
    system.remember();
    // Nonuniform, off-solution state with higher harmonics. The final
    // column in each check is first frequency, then signed current.
    std::vector<double> x(system.x.size());
    system.x.download(x.data(), x.size());
    const int nc = system.shape.coefficients();
    for (int i = 0; i < nc; ++i) x[i] += 0.014*std::cos(i+0.31);
    x[nc] += 0.045;
    system.x.upload(x.data(), x.size());
    if (!check_hbm_derivatives(system, system.size(), "2C fixed")) return false;
    system.remember();
    system.arc = true;
    system.seed_state.copy_from(system.current.data(), system.x.size());
    system.predict(0.015);
    return check_hbm_derivatives(system, system.size(), "2C PALC");
}
