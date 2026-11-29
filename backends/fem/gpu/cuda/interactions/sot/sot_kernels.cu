// GPU CUDA prescribed-SOT kernel source contract.
// This source owns only the local prescribed_sot.fullmag.v1 algebra.

#include "gpu/cuda/interactions/sot/sot_kernels.hpp"

#include <cmath>
#include <cub/cub.cuh>

namespace fullmag::fem {

namespace {

constexpr int kBlockSize = 256;
constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
constexpr double kHbar = 1.054571817e-34;
constexpr double kExactElectronCharge = 1.602176634e-19;

template <bool ComputeBlockMax>
__global__ void prescribed_sot_rhs_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ ms,
    const double *__restrict__ alpha,
    const uint8_t *__restrict__ magnetic_node_mask,
    const uint8_t *__restrict__ active_node_mask,
    double *__restrict__ dmx,
    double *__restrict__ dmy,
    double *__restrict__ dmz,
    double *__restrict__ block_max_rhs,
    double omega_dl_num,
    double omega_fl_num,
    double sx,
    double sy,
    double sz,
    bool torque_active,
    int node_count)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if constexpr (!ComputeBlockMax) {
        if (i >= node_count ||
            (magnetic_node_mask != nullptr && magnetic_node_mask[i] == 0u) ||
            (active_node_mask != nullptr && active_node_mask[i] == 0u)) {
            return;
        }
        const double ms_i = ms[i];
        const double alpha_i = alpha != nullptr ? alpha[i] : 0.0;
        if (isfinite(ms_i) && ms_i > 0.0 && isfinite(alpha_i)) {
            const double inv_ms = 1.0 / ms_i;
            const double omega_dl = omega_dl_num * inv_ms;
            const double omega_fl = omega_fl_num * inv_ms;
            const double inv_gilbert = 1.0 / (1.0 + alpha_i * alpha_i);
            const double damping_like =
                (omega_dl - alpha_i * omega_fl) * inv_gilbert;
            const double field_like =
                (omega_fl + alpha_i * omega_dl) * inv_gilbert;
            const double lmx = mx[i];
            const double lmy = my[i];
            const double lmz = mz[i];
            const double mxs_x = lmy * sz - lmz * sy;
            const double mxs_y = lmz * sx - lmx * sz;
            const double mxs_z = lmx * sy - lmy * sx;
            const double mxmxs_x = lmy * mxs_z - lmz * mxs_y;
            const double mxmxs_y = lmz * mxs_x - lmx * mxs_z;
            const double mxmxs_z = lmx * mxs_y - lmy * mxs_x;

            dmx[i] += -damping_like * mxmxs_x + field_like * mxs_x;
            dmy[i] += -damping_like * mxmxs_y + field_like * mxs_y;
            dmz[i] += -damping_like * mxmxs_z + field_like * mxs_z;
        }
        return;
    }

    double rhs_norm = 0.0;
    if (i < node_count) {
        if (torque_active &&
            (magnetic_node_mask == nullptr || magnetic_node_mask[i] != 0u) &&
            (active_node_mask == nullptr || active_node_mask[i] != 0u)) {
            const double ms_i = ms[i];
            const double alpha_i = alpha != nullptr ? alpha[i] : 0.0;
            if (isfinite(ms_i) && ms_i > 0.0 && isfinite(alpha_i)) {
                const double inv_ms = 1.0 / ms_i;
                const double omega_dl = omega_dl_num * inv_ms;
                const double omega_fl = omega_fl_num * inv_ms;
                const double inv_gilbert = 1.0 / (1.0 + alpha_i * alpha_i);
                const double damping_like =
                    (omega_dl - alpha_i * omega_fl) * inv_gilbert;
                const double field_like =
                    (omega_fl + alpha_i * omega_dl) * inv_gilbert;
                const double lmx = mx[i];
                const double lmy = my[i];
                const double lmz = mz[i];
                const double mxs_x = lmy * sz - lmz * sy;
                const double mxs_y = lmz * sx - lmx * sz;
                const double mxs_z = lmx * sy - lmy * sx;
                const double mxmxs_x = lmy * mxs_z - lmz * mxs_y;
                const double mxmxs_y = lmz * mxs_x - lmx * mxs_z;
                const double mxmxs_z = lmx * mxs_y - lmy * mxs_x;

                dmx[i] += -damping_like * mxmxs_x + field_like * mxs_x;
                dmy[i] += -damping_like * mxmxs_y + field_like * mxs_y;
                dmz[i] += -damping_like * mxmxs_z + field_like * mxs_z;
            }
        }
        const double rx = dmx[i];
        const double ry = dmy[i];
        const double rz = dmz[i];
        rhs_norm = sqrt(rx * rx + ry * ry + rz * rz);
    }

    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    const double block_max = BlockReduce(temp_storage).Reduce(rhs_norm, cub::Max());
    if (threadIdx.x == 0 && block_max_rhs != nullptr) {
        block_max_rhs[blockIdx.x] = block_max;
    }
}

} // namespace

void fullmag_cuda_add_prescribed_sot_rhs(
    const double *mx,
    const double *my,
    const double *mz,
    const double *ms,
    const double *alpha,
    const uint8_t *magnetic_node_mask,
    const uint8_t *active_node_mask,
    double *dmx,
    double *dmy,
    double *dmz,
    double *block_max_rhs,
    double current_density_am2,
    double xi_dl,
    double xi_fl,
    double envelope_value,
    double gamma0,
    double thickness,
    double sigma_x,
    double sigma_y,
    double sigma_z,
    int node_count,
    cudaStream_t stream)
{
    if (node_count <= 0) {
        return;
    }
    const double sigma_norm = std::sqrt(
        sigma_x * sigma_x + sigma_y * sigma_y + sigma_z * sigma_z);
    const bool geometry_valid =
        std::isfinite(sigma_norm) && sigma_norm > 1.0e-30 &&
        std::isfinite(thickness) && thickness > 0.0 &&
        std::isfinite(current_density_am2) && std::isfinite(envelope_value) &&
        std::isfinite(gamma0) && std::isfinite(xi_dl) && std::isfinite(xi_fl);
    const double sx = geometry_valid ? (sigma_x / sigma_norm) : 0.0;
    const double sy = geometry_valid ? (sigma_y / sigma_norm) : 0.0;
    const double sz = geometry_valid ? (sigma_z / sigma_norm) : 0.0;
    const double gamma_e = gamma0 / kMu0;
    const double omega_base_num = geometry_valid
        ? (gamma_e * kHbar * (current_density_am2 * envelope_value) /
              (2.0 * kExactElectronCharge * thickness))
        : 0.0;
    const double omega_dl_num = omega_base_num * xi_dl;
    const double omega_fl_num = omega_base_num * xi_fl;
    const bool torque_active =
        geometry_valid && (omega_dl_num != 0.0 || omega_fl_num != 0.0);

    if (!torque_active && block_max_rhs == nullptr) {
        return;
    }
    const int num_blocks = (node_count + kBlockSize - 1) / kBlockSize;
    if (block_max_rhs != nullptr) {
        prescribed_sot_rhs_kernel<true><<<num_blocks, kBlockSize, 0, stream>>>(
            mx,
            my,
            mz,
            ms,
            alpha,
            magnetic_node_mask,
            active_node_mask,
            dmx,
            dmy,
            dmz,
            block_max_rhs,
            omega_dl_num,
            omega_fl_num,
            sx,
            sy,
            sz,
            torque_active,
            node_count);
    } else {
        prescribed_sot_rhs_kernel<false><<<num_blocks, kBlockSize, 0, stream>>>(
            mx,
            my,
            mz,
            ms,
            alpha,
            magnetic_node_mask,
            active_node_mask,
            dmx,
            dmy,
            dmz,
            nullptr,
            omega_dl_num,
            omega_fl_num,
            sx,
            sy,
            sz,
            torque_active,
            node_count);
    }
}

} // namespace fullmag::fem
