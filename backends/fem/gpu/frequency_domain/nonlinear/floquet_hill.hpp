#pragma once

#include "cpu/frequency_domain/nonlinear/floquet_hill.hpp"

#include <cstddef>

namespace fullmag::fem::nonlinear::gpu {

class OrbitField;

// Solve and certify the supplied complete nonlinear-orbit spectrum using the
// CUDA/MFEM GPU realization. This entry point never changes the requested lane
// and never dispatches to the FEM CPU reference solver.
FloquetHillStatus solve_floquet_hill(
    const FloquetHillProblem &problem,
    OrbitField &field,
    FloquetHillResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

} // namespace fullmag::fem::nonlinear::gpu
