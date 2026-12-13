#pragma once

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

} // namespace fullmag::fem::nonlinear::gpu
