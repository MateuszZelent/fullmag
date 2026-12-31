// Measure actual FEM Brown fields over consecutive accepted intervals.
#include "context.hpp"
#include "cpu/mfem/interactions/thermal_brown.hpp"
#include "../../fdm/tests/thermal_brown_contract_statistics.hpp"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/interactions/thermal/thermal_kernels.hpp"
#include <cuda_runtime.h>
#endif

#include <algorithm>
#include <array>
#include <cstdint>
#include <cstring>
#include <vector>

namespace {
using namespace thermal_statistics;
constexpr double alpha = 0.1, temperature = 300.0, gamma = 2.211e5;
constexpr double ms = 8.0e5, width = 5.0e-9, dt = 1.0e-13;
constexpr uint64_t seed = 0x51a7e123456789abULL;
constexpr double volume = width * width * width;

void sample_cpu() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = static_cast<uint32_t>(cells);
    ctx.mesh.node_volumes.assign(cells, volume);
    ctx.thermal_brown.temperature = temperature;
    ctx.thermal_brown.seed = seed;
    ctx.adaptive_dt.current_dt = dt;
    ctx.material_fields.material.damping = alpha;
    ctx.material_fields.material.gyromagnetic_ratio = gamma;
    ctx.material_fields.material.saturation_magnetisation = ms;
    fullmag::fem::initialize_thermal_brown_field(ctx);
    Statistics stats(expected_sigma(alpha, temperature, gamma, ms, volume, dt));
    std::vector<std::array<double, 3>> field(cells);
    for (size_t step = 1; step <= steps; ++step) {
        ctx.state.step_count = step;
        fullmag::fem::refresh_thermal_brown_field(ctx);
        require(ctx.thermal_brown.h_xyz.size() == cells * 3, "FEM CPU field size");
        for (size_t i = 0; i < cells; ++i)
            for (size_t axis = 0; axis < 3; ++axis)
                field[i][axis] = ctx.thermal_brown.h_xyz[3 * i + axis];
        stats.add(field);
    }
    stats.finish("FEM CPU");
}

#if FULLMAG_HAS_CUDA_RUNTIME
void cuda_check(cudaError_t status, const char *operation) {
    if (status != cudaSuccess) {
        std::fprintf(stderr, "FAIL: %s: %s\n", operation, cudaGetErrorString(status));
        std::exit(1);
    }
}

struct DeviceArray {
    double *ptr = nullptr;
    DeviceArray() { cuda_check(cudaMalloc(reinterpret_cast<void **>(&ptr), cells * sizeof(double)),
                               "allocate FEM thermal array"); }
    ~DeviceArray() { if (ptr) cudaFree(ptr); }
    DeviceArray(const DeviceArray &) = delete;
    DeviceArray &operator=(const DeviceArray &) = delete;
};

void sample_gpu() {
    int count = 0;
    cuda_check(cudaGetDeviceCount(&count), "query CUDA device");
    require(count > 0, "FEM GPU qualification requires a CUDA device");
    DeviceArray d_ms, d_volume, hx, hy, hz;
    std::vector<double> uniform(cells, ms);
    cuda_check(cudaMemcpy(d_ms.ptr, uniform.data(), cells * sizeof(double),
                          cudaMemcpyHostToDevice), "copy FEM Ms");
    std::fill(uniform.begin(), uniform.end(), volume);
    cuda_check(cudaMemcpy(d_volume.ptr, uniform.data(), cells * sizeof(double),
                          cudaMemcpyHostToDevice), "copy FEM volumes");
    Statistics stats(expected_sigma(alpha, temperature, gamma, ms, volume, dt));
    std::vector<std::array<double, 3>> field(cells);
    std::vector<double> component(cells);
    for (size_t step = 1; step <= steps; ++step) {
        fullmag::fem::fullmag_cuda_thermal_field_blocks(
            d_ms.ptr, nullptr, d_volume.ptr, nullptr, hx.ptr, hy.ptr, hz.ptr, nullptr,
            gamma, alpha, temperature, dt, seed, step, false, static_cast<int>(cells));
        const double *device[] = {hx.ptr, hy.ptr, hz.ptr};
        for (size_t axis = 0; axis < 3; ++axis) {
            cuda_check(cudaMemcpy(component.data(), device[axis], cells * sizeof(double),
                                  cudaMemcpyDeviceToHost), "copy FEM GPU Brown field");
            for (size_t i = 0; i < cells; ++i) field[i][axis] = component[i];
        }
        stats.add(field);
    }
    stats.finish("FEM GPU");
}
#endif
} // namespace

int main(int argc, char **argv) {
    if (argc == 1) {
        sample_cpu();
        return 0;
    }
    require(argc == 2 && std::strcmp(argv[1], "--gpu") == 0, "expected no arguments or --gpu");
#if FULLMAG_HAS_CUDA_RUNTIME
    sample_gpu();
    return 0;
#else
    require(false, "FEM GPU support was not built");
    return 1;
#endif
}
