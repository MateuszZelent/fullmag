// Sample the production CUDA Brown field over accepted interval indices.
#include "context.hpp"
#include "thermal_brown_contract_statistics.hpp"

#include <cuda_runtime.h>
#include <array>
#include <vector>

namespace fullmag::fdm {
void launch_effective_field_fp32(Context &, double);
void launch_effective_field_fp64(Context &, double);
}

namespace {
using namespace thermal_statistics;

void cuda_check(cudaError_t status, const char *operation) {
    if (status != cudaSuccess) {
        std::fprintf(stderr, "FAIL: %s: %s\n", operation, cudaGetErrorString(status));
        std::exit(1);
    }
}

template <typename Scalar>
void sample_gpu(fullmag_fdm_precision precision) {
    constexpr double alpha = 0.1, temperature = 300.0, gamma = 2.211e5;
    constexpr double ms = 8.0e5, width = 5.0e-9, dt = 1.0e-13;
    std::vector<double> m(cells * 3, 0.0);
    for (size_t i = 0; i < cells; ++i) m[3 * i] = 1.0;
    fullmag_fdm_plan_desc plan{};
    plan.grid = {static_cast<uint32_t>(cells), 1, 1, width, width, width};
    plan.material = {ms, 1.3e-11, alpha, gamma};
    plan.precision = precision;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 0;
    plan.enable_demag = 0;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.initial_magnetization_xyz = m.data();
    plan.initial_magnetization_len = m.size();
    plan.temperature = temperature;
    plan.thermal_seed = 0x51a7e123456789abULL;
    auto *handle = fullmag_fdm_backend_create(&plan);
    require(handle != nullptr && fullmag_fdm_backend_last_error(handle) == nullptr,
            "create FDM CUDA Brown backend");
    auto &ctx = *reinterpret_cast<fullmag::fdm::Context *>(handle);
    require(ctx.thermal_noise.x && ctx.thermal_noise.y && ctx.thermal_noise.z,
            "CUDA thermal buffers not allocated");
    ctx.current_dt = dt;
    ctx.trial_dt = dt;
    Statistics stats(expected_sigma(alpha, temperature, gamma, ms, width * width * width, dt));
    std::array<std::vector<Scalar>, 3> components;
    for (auto &component : components) component.resize(cells);
    std::vector<std::array<double, 3>> field(cells);
    for (size_t step = 1; step <= steps; ++step) {
        ctx.accepted_step_index = step;
        if constexpr (sizeof(Scalar) == sizeof(float)) {
            fullmag::fdm::launch_effective_field_fp32(ctx, 0.0);
        } else {
            fullmag::fdm::launch_effective_field_fp64(ctx, 0.0);
        }
        require(ctx.last_error.empty(), "CUDA effective field launch failed");
        const void *device[] = {ctx.thermal_noise.x, ctx.thermal_noise.y, ctx.thermal_noise.z};
        for (size_t axis = 0; axis < 3; ++axis) {
            cuda_check(cudaMemcpy(components[axis].data(), device[axis], cells * sizeof(Scalar),
                                  cudaMemcpyDeviceToHost), "copy CUDA Brown field");
            for (size_t i = 0; i < cells; ++i) field[i][axis] = components[axis][i];
        }
        stats.add(field);
    }
    stats.finish(sizeof(Scalar) == sizeof(float) ? "FDM GPU FP32" : "FDM GPU FP64");
    fullmag_fdm_backend_destroy(handle);
}
} // namespace

int main() {
    int count = 0;
    cuda_check(cudaGetDeviceCount(&count), "query CUDA device");
    require(count > 0, "FDM GPU qualification requires a CUDA device");
    sample_gpu<float>(FULLMAG_FDM_PRECISION_SINGLE);
    sample_gpu<double>(FULLMAG_FDM_PRECISION_DOUBLE);
    return 0;
}
