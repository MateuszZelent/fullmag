#pragma once

#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"

namespace fullmag::fem::nonlinear::gpu {

class OrbitField;

fd::ConservativeOrbitStatus solve_conservative_orbit(
    const fd::ConservativeOrbitProblem &problem,
    OrbitField &field,
    fd::ConservativeOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

} // namespace fullmag::fem::nonlinear::gpu
