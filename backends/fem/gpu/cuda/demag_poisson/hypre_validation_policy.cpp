#include "gpu/cuda/demag_poisson/hypre_validation_policy.hpp"

#include <cstdlib>
#include <cstring>

namespace fullmag::fem {

bool demag_gpu_strict_residual_certification_requested() noexcept
{
    const char *raw = std::getenv(kDemagGpuStrictResidualCertEnv);
    if (raw == nullptr || raw[0] == '\0') {
        return false;
    }
    return std::strcmp(raw, "1") == 0 ||
        std::strcmp(raw, "true") == 0 ||
        std::strcmp(raw, "TRUE") == 0 ||
        std::strcmp(raw, "yes") == 0 ||
        std::strcmp(raw, "YES") == 0 ||
        std::strcmp(raw, "on") == 0 ||
        std::strcmp(raw, "ON") == 0;
}

HypreResidualValidationNeeds resolve_hypre_residual_validation_needs(
    bool solver_reported_converged,
    bool has_absolute_tolerance,
    bool force_independent_validation) noexcept
{
    const bool independent_residual =
        !solver_reported_converged || force_independent_validation;
    return HypreResidualValidationNeeds{
        independent_residual || has_absolute_tolerance,
        independent_residual,
    };
}

} // namespace fullmag::fem
