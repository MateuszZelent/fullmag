#include "../gpu/cuda/elastodynamics/elastodynamics_gpu.hpp"
#include "magnetic_overlap_fixture.hpp"
#include <cstdio>

__global__ void check_on_device(int *out) {
    *out = magnetic_overlap_contract<fullmag::fdm::elastodynamics::DeviceElasticMaterial>();
}

int main() {
    int devices = 0;
    if (cudaGetDeviceCount(&devices) != cudaSuccess || !devices) return 77;
    int *out = nullptr;
    if (cudaMalloc(&out, sizeof(int)) != cudaSuccess) return 1;
    check_on_device<<<1, 1>>>(out);
    int status = -1;
    const auto rc = cudaMemcpy(&status, out, sizeof(status), cudaMemcpyDeviceToHost);
    cudaFree(out);
    if (rc != cudaSuccess || status != 0) {
        std::fprintf(stderr, "magnetic overlap GPU contract: %s, numerical check %d\n",
                     cudaGetErrorString(rc), status);
        return 1;
    }
    return 0;
}
