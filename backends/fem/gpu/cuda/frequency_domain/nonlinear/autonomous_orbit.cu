#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/hbm_autonomous.cuh"
#include "src/frequency_domain/autonomous_branch.hpp"

#include <memory>

namespace fullmag::fem::nonlinear::gpu {
namespace {

using Status = fd::AutonomousOrbitStatus;
using BranchStatus = fd::AutonomousOrbitBranchStatus;
using Result = fd::AutonomousOrbitResult;
namespace branch = fd::autonomous_branch;

template <class Operation>
Status attempt(Operation run, char *error, std::size_t capacity) noexcept {
    const auto fail = [&](Status status, const char *why) {
        if (error && capacity) std::snprintf(error, capacity, "%s", why);
        return status;
    };
    try {
        run();
        return Status::success;
    } catch (const Interrupted &e) {
        return fail(Status::cancelled, e.what());
    } catch (const std::invalid_argument &e) {
        return fail(Status::invalid_input, e.what());
    } catch (const hbm::CertificateFailure &e) {
        return fail(Status::residual_rejected, e.what());
    } catch (const hbm::Nonconvergence &e) {
        return fail(Status::nonlinear_solve_failed, e.what());
    } catch (const std::exception &e) {
        return fail(Status::callback_failed, e.what());
    } catch (...) {
        return fail(Status::callback_failed, "unexpected FEM GPU autonomous solver failure");
    }
}

std::unique_ptr<hbm::AutonomousSystem> prepare(
    OrbitField &field, const fd::AutonomousOrbitProblem &problem) {
    auto &ws = field.workspace();
    ws.check_interrupt();
    ScopedTimer timer(ws, ws.stats().preparation_seconds);
    return std::make_unique<hbm::AutonomousSystem>(field, problem);
}

} // namespace

fd::AutonomousOrbitStatus solve_autonomous_orbit_at_current(
    const fd::AutonomousOrbitProblem &problem, const double *seed, double j, double omega,
    OrbitField &field, Result *out, char *error, std::size_t capacity) noexcept {
    return attempt([&] {
        if (!out) throw std::invalid_argument("missing 2C orbit output");
        *out = {};
        *out = prepare(field, problem)->fixed(seed, j, omega, true);
    }, error, capacity);
}

fd::AutonomousOrbitBranchResult continue_autonomous_current_branch(
    const fd::AutonomousOrbitProblem &problem,
    const double *a, double ja, double wa, const double *b, double jb, double wb,
    const fd::AutonomousOrbitBranchPolicy &policy, const fd::AutonomousOrbitBranchCallbacks &callbacks,
    OrbitField &field) noexcept {
    fd::AutonomousOrbitBranchResult summary{};
    summary.next_arc_step = policy.initial_arc_step;
    char diagnostic[512]{};
    const auto failed = [&](Status status) {
        summary.status = status == Status::cancelled ? BranchStatus::cancelled :
            status == Status::callback_failed ? BranchStatus::callback_failed :
            status == Status::invalid_input ? BranchStatus::invalid_input : BranchStatus::incomplete;
        branch::set_branch_solver_message(summary, status, diagnostic);
    };
    std::unique_ptr<hbm::AutonomousSystem> system;
    const auto check_cancel = [&] {
        if (branch::branch_interrupted(problem, callbacks)) throw Interrupted();
    };
    const Status status = attempt([&] {
        if (!a || !b || a == b || !callbacks.on_certified_point || !branch::valid_policy(policy)) {
            throw std::invalid_argument("2C requires two seeds, a point callback and valid PALC limits");
        }
        check_cancel();
        system = prepare(field, problem);
        Result first, second;
        const double distance = system->initialize_pair(a, ja, wa, b, jb, wb, first, second);
        summary.frequency_scale_rad_s = first.frequency_scale_rad_s;
        summary.current_scale_a_per_m2 = first.current_scale_a_per_m2;
        branch::Publication publication{problem, callbacks, summary};
        if (!publication.accept(first, 0.0, 0u) || !publication.accept(second, distance, 0u)) return;
        first = {};
        second = {};

        while (summary.accepted_palc_step_count < policy.max_steps) {
            double step = summary.next_arc_step;
            std::size_t retries = 0;
            Result candidate;
            for (;;) {
                check_cancel();
                const Status trial = attempt([&] {
                    candidate = system->correct(step, summary.last_angular_frequency_rad_s,
                                                summary.last_current_density_a_per_m2);
                }, diagnostic, sizeof(diagnostic));
                if (trial == Status::success) break;
                const double reduced = std::max(policy.min_arc_step, 0.5*step);
                if ((trial != Status::residual_rejected && trial != Status::nonlinear_solve_failed) ||
                    !(reduced < step)) {
                    failed(trial);
                    return;
                }
                step = reduced;
                ++retries;
                ++summary.retry_count;
            }
            if (!publication.accept(candidate, step, retries)) return;
            summary.next_arc_step = std::min(policy.max_arc_step, 1.25*step);
        }
        summary.status = BranchStatus::completed;
        branch::set_branch_message(summary, "2C GPU PALC completed all requested correctors");
    }, diagnostic, sizeof(diagnostic));
    if (status != Status::success) failed(status);
    return summary;
}

} // namespace fullmag::fem::nonlinear::gpu
