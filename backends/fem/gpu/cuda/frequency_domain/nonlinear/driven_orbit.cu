#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/hbm_driven.cuh"
#include "src/frequency_domain/driven_branch.hpp"

#include <memory>

namespace fullmag::fem::nonlinear::gpu {

fd::DrivenOrbitBranchResult continue_driven_orbit_branch(
    const fd::DrivenOrbitProblem &problem,
    const fd::DrivenOrbitBranchPolicy &policy,
    const fd::DrivenOrbitBranchCallbacks &callbacks,
    OrbitField &field) noexcept {
    using Problem = fd::DrivenOrbitProblem;
    using Result = fd::DrivenOrbitResult;
    using Status = fd::DrivenOrbitStatus;
    const double scale = std::max(policy.first_frequency_rad_s, policy.second_frequency_rad_s);
    std::unique_ptr<hbm::DrivenSystem> system;
    const auto solve = [&](double frequency, double amplitude, double step, Result *out,
                           char *error, std::size_t capacity) -> Status {
        const auto fail = [&](Status status, const char *why) {
            std::snprintf(error, capacity, "%s", why);
            return status;
        };
        try {
            if (!system) {
                auto &ws = field.workspace();
                ScopedTimer preparation(ws, ws.stats().preparation_seconds);
                system = std::make_unique<hbm::DrivenSystem>(field, problem, scale);
            }
            return system->solve(problem, frequency, amplitude, step, *out, error, capacity);
        } catch (const Interrupted &e) {
            return fail(Status::cancelled, e.what());
        } catch (const std::invalid_argument &e) {
            return fail(Status::invalid_input, e.what());
        } catch (const hbm::Nonconvergence &e) {
            return fail(Status::nonlinear_solve_failed, e.what());
        } catch (const std::exception &e) {
            return fail(Status::callback_failed, e.what());
        } catch (...) {
            return fail(Status::callback_failed, "unexpected FEM GPU driven solver failure");
        }
    };
    return fd::driven_branch::run(problem, policy, callbacks,
        [](const Problem &p, Problem *resolved, char *, std::size_t) noexcept {
            *resolved = p;
            return true;
        },
        [&](const Problem &, double omega, double amplitude,
            Result *out, char *error, std::size_t capacity) {
            return solve(omega, amplitude, 0.0, out, error, capacity);
        },
        [&](const Problem &, const Result &, const Result &, double step,
            Result *out, char *error, std::size_t capacity) {
            return solve(0.0, 1.0, step, out, error, capacity);
        });
}

} // namespace fullmag::fem::nonlinear::gpu
