// Exercise the device builder independently of the multilayer Rust tensor upload.
#include "../gpu/cuda/demag/newell_tensor_fp64.cuh"

#include <cstdio>
#include <cstdlib>

namespace {
void check(cudaError_t status) {
    if (status != cudaSuccess) {
        std::fprintf(stderr, "%s\n", cudaGetErrorString(status));
        std::exit(EXIT_FAILURE);
    }
}

template <typename Real>
bool probe() {
    using namespace fullmag::fdm;
    constexpr int nx = 3, ny = 11, nz = 42;
    constexpr int px = 2 * nx, py = 2 * ny, pz = 2 * nz, pitch = px * py * pz;
    constexpr int fsx = nx + 2, fsy = ny + 2, fsz = ASYMPTOTIC_DISTANCE + 2;
    constexpr int block = 128;
    constexpr double dx = 1.0, dy = 0.8, dz = 0.15;
    double* fg;
    Real* tensor;
    check(cudaMalloc(&fg, 6 * fsx * fsy * fsz * sizeof(double)));
    check(cudaMalloc(&tensor, 6 * pitch * sizeof(Real)));
    newell_fill_fg_kernel<<<(fsx * fsy * fsz + block - 1) / block, block>>>(
        fg, fsx, fsy, fsz, dx, dy, dz);
    check(cudaGetLastError());
    newell_stencil_and_place_kernel<Real><<<(nx * ny * nz + block - 1) / block, block>>>(
        fg, tensor, tensor + pitch, tensor + 2 * pitch, tensor + 3 * pitch,
        tensor + 4 * pitch, tensor + 5 * pitch, nx, ny, nz, px, py, pz, fsx, fsy, dx, dy, dz);
    check(cudaGetLastError());
    check(cudaDeviceSynchronize());

    // GL8 on each source and destination coordinate (shifted_newell_oracle.rs).
    // First lag is outside the f/g table, second is inside but |index| > 40.
    const int offsets[] = {(41 * py + (py - 1)) * px + 1, ((pz - 39) * py + 10) * px + 1};
    const double expected[][6] = {
        {3.494193114345374e-05, 3.6082559543916996e-05, -7.102449068737074e-05,
         2.234500014347943e-06, -1.7398959225069117e-05, 1.4023105351976538e-05},
        {9.33609780459512e-06, -8.958505529028626e-06, -3.775922755664956e-07,
         -2.31808412768298e-06, 1.7038844850620592e-06, 1.3672680328633687e-05},
    };
    bool valid = true;
    for (int lag = 0; lag < 2; ++lag) {
        for (int component = 0; component < 6; ++component) {
            Real value;
            check(cudaMemcpy(&value, tensor + component * pitch + offsets[lag],
                             sizeof(Real), cudaMemcpyDeviceToHost));
            if (!(std::abs(value - expected[lag][component]) <= 2e-10)) {
                std::fprintf(stderr, "FP%zu lag %d component %d: %.17g vs %.17g\n",
                             sizeof(Real) * 8, lag, component,
                             static_cast<double>(value), expected[lag][component]);
                valid = false;
            }
        }
    }
    check(cudaFree(fg));
    check(cudaFree(tensor));
    return valid;
}
}  // namespace

int main() {
    const bool fp64 = probe<double>();
    const bool fp32 = probe<float>();
    if (!fp64 || !fp32) return EXIT_FAILURE;
    std::puts("Newell CUDA FP64+FP32: 24 components passed");
    return EXIT_SUCCESS;
}
