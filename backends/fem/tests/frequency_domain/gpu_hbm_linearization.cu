#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh"

#include "gpu_hbm_derivatives.cuh"

bool verify_gpu_hbm_linearization(fullmag::fem::nonlinear::gpu::OrbitField &field,
                                  const fullmag::fem::fd::ConservativeOrbitProblem &problem) {
    using namespace fullmag::fem::nonlinear::gpu;
    // The impossible 20+ TiB dense layout must be refused without trying
    // to allocate its matrix or consuming a library workspace.
    try {
        (void)hbm::Layout::make(1000000, 1, 64, 129, 24, 24);
        return false;
    } catch (const std::length_error &) {
    }
    hbm::ConservativeSystem system(field, problem);
    return check_hbm_derivatives(system, system.shape.coefficients() + 2, "2A");
}
