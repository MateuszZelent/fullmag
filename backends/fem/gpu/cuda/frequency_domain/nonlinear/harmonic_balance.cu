#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/hbm_system.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh"

#include <cstdio>
#include <memory>

namespace fullmag::fem::nonlinear::gpu {

fd::ConservativeOrbitStatus solve_conservative_orbit(
    const fd::ConservativeOrbitProblem &problem, OrbitField &field,
    fd::ConservativeOrbitResult *out_result, char *error_message, std::size_t error_capacity) noexcept {
    using Status = fd::ConservativeOrbitStatus;
    const auto fail = [&](Status status, const char *message) {
        if (error_message && error_capacity) std::snprintf(error_message, error_capacity, "%s", message);
        return status;
    };
    if (!out_result) return fail(Status::invalid_input, "missing GPU HBM result");
    *out_result = {};
    if (problem.spin_count != field.spin_count() || !hbm::positive(problem.gamma0_m_per_a_s) ||
        !hbm::positive(problem.frequency_seed_rad_s) || !hbm::tolerance(problem.residual_rtol) ||
        !(problem.target_action_j_s >= 0.0) || !std::isfinite(problem.target_action_j_s) ||
        !problem.max_iterations || problem.max_iterations > std::numeric_limits<int>::max()) {
        return fail(Status::invalid_input, "invalid GPU HBM frequency, gamma, action, dimensions or tolerance");
    }
    try {
        Workspace &ws = field.workspace();
        std::unique_ptr<hbm::ConservativeSystem> system;
        {
            ScopedTimer preparation(ws, ws.stats().preparation_seconds);
            system = std::make_unique<hbm::ConservativeSystem>(field, problem);
        }
        fd::ConservativeOrbitResult result{};
        result.projected_residual = system->newton(*system, system->shape.coefficients()+2,
            std::min(1.e-10, 0.01 * problem.residual_rtol), static_cast<int>(problem.max_iterations));
        try {
            system->certify(problem, result);
        } catch (const hbm::Nonconvergence &e) {
            return fail(Status::residual_rejected, e.what());
        }
        *out_result = std::move(result);
        return Status::success;
    } catch (const std::invalid_argument &e) {
        return fail(Status::invalid_input, e.what());
    } catch (const std::exception &e) {
        return fail(Status::nonlinear_solve_failed, e.what());
    } catch (...) {
        return fail(Status::nonlinear_solve_failed, "unexpected nonlinear FEM GPU failure");
    }
}

} // namespace fullmag::fem::nonlinear::gpu
