#pragma once

#include <cstdint>
#include <string>

namespace fullmag::fem {

struct DemagLinearSolveResult {
    const char *solver_kind = "unknown";
    bool solver_reported_converged = false;
    bool residual_independently_certified = false;
    int iterations = 0;
    double relative_residual = 0.0;
    bool has_absolute_residual = false;
    double absolute_residual = 0.0;
    double relative_tolerance = 0.0;
    bool has_absolute_tolerance = false;
    double absolute_tolerance = 0.0;
    uint32_t max_iterations = 0;
};

// Measurement branch only: marks solves made by the RF demag tangent callback.
inline thread_local bool demag_trace_rf_tangent = false;

bool validate_demag_linear_solve_result(
    const DemagLinearSolveResult &result,
    std::string &error);

} // namespace fullmag::fem
