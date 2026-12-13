#pragma once

#include "cpu/frequency_domain/nonlinear/autonomous_orbit.hpp"
#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"
#include "cpu/frequency_domain/nonlinear/driven_orbit.hpp"

namespace fullmag::fem::nonlinear::gpu {

class OrbitField;

fd::ConservativeOrbitStatus solve_conservative_orbit(
    const fd::ConservativeOrbitProblem &problem,
    OrbitField &field,
    fd::ConservativeOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

fd::DrivenOrbitBranchResult continue_driven_orbit_branch(
    const fd::DrivenOrbitProblem &problem,
    const fd::DrivenOrbitBranchPolicy &policy,
    const fd::DrivenOrbitBranchCallbacks &callbacks,
    OrbitField &field) noexcept;

fd::AutonomousOrbitStatus solve_autonomous_orbit_at_current(
    const fd::AutonomousOrbitProblem &problem, const double *seed, double j, double omega,
    OrbitField &field, fd::AutonomousOrbitResult *out, char *error, std::size_t capacity) noexcept;

fd::AutonomousOrbitBranchResult continue_autonomous_current_branch(
    const fd::AutonomousOrbitProblem &problem,
    const double *a, double ja, double wa, const double *b, double jb, double wb,
    const fd::AutonomousOrbitBranchPolicy &policy, const fd::AutonomousOrbitBranchCallbacks &callbacks,
    OrbitField &field) noexcept;

} // namespace fullmag::fem::nonlinear::gpu
