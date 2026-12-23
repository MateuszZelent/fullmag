#include "../interactions/prescribed_mel.cuh"
/*
 * reductions_fp64.cu — GPU-side scalar reductions for FDM CUDA backends.
 *
 * Provides device reductions for:
 *   - max |v| diagnostics
 *   - exchange energy
 *   - demag energy
 *   - external-field energy
 *
 * Results are accumulated in fp64 and only a single scalar is copied back to
 * the host for each observable, removing the old whole-field host round-trip.
 */

#include "context.hpp"
#include "adaptive_controller.cuh"
#include "../interactions/regional_field_drive.cuh"
#include "../interactions/dmi_bond_moriya.cuh"
#include <cuda_runtime.h>
#include <math_constants.h>
#include <cmath>
#include <cstring>
#include <limits>
#include <type_traits>

namespace fullmag {
namespace fdm {

namespace {

constexpr size_t kPinnedScalarSlots = 16;
constexpr size_t kStepStatsScalarCount = 11;
constexpr uint64_t kMaxSecondPassBlocks = 8;
constexpr uint64_t kStepStatsMinScratchLen =
    static_cast<uint64_t>(kStepStatsScalarCount) + kMaxSecondPassBlocks;

struct PinnedReductionStaging {
    double *host = nullptr;
    bool alloc_attempted = false;

    ~PinnedReductionStaging() {
        if (host != nullptr) {
            if (cudaFreeHost(host) != cudaSuccess) {
                (void)cudaGetLastError();
            }
            host = nullptr;
        }
    }

    double *acquire() {
        if (!alloc_attempted) {
            alloc_attempted = true;
            void *ptr = nullptr;
            if (cudaHostAlloc(
                    &ptr,
                    kPinnedScalarSlots * sizeof(double),
                    cudaHostAllocPortable) == cudaSuccess) {
                host = static_cast<double *>(ptr);
            } else {
                (void)cudaGetLastError();
            }
        }
        return host;
    }

    void invalidate() {
        if (host != nullptr) {
            if (cudaFreeHost(host) != cudaSuccess) {
                (void)cudaGetLastError();
            }
            host = nullptr;
        }
        alloc_attempted = false;
    }
};

PinnedReductionStaging &pinned_reduction_staging() {
    thread_local PinnedReductionStaging staging;
    return staging;
}

} // namespace

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

static constexpr double MU0 = 4.0 * kFullmagPi * 1e-7;
static constexpr int REDUCTION_BLOCK_SIZE = 256;

template <typename T>
__device__ __forceinline__ double to_f64(T value) {
    return static_cast<double>(value);
}

__device__ __forceinline__ int pbc_neighbor_index(
    int coord, int dim, int stride, int idx, int delta, int periodic)
{
    int nc = coord + delta;
    if (periodic && dim > 1) {
        if (nc < 0) nc = dim - 1;
        if (nc >= dim) nc = 0;
        return idx + (nc - coord) * stride;
    }
    if (nc < 0 || nc >= dim) return idx;
    return idx + delta * stride;
}

__global__ void reduce_sum_blocks_kernel(const double *input, double *output, uint64_t n) {
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t global = static_cast<uint64_t>(blockIdx.x) * blockDim.x * 2ULL + threadIdx.x;

    double sum = 0.0;
    if (global < n) {
        sum += input[global];
    }
    uint64_t other = global + blockDim.x;
    if (other < n) {
        sum += input[other];
    }

    shared[threadIdx.x] = sum;
    __syncthreads();

    for (int stride = blockDim.x / 2; stride > 0; stride >>= 1) {
        if (threadIdx.x < stride) {
            shared[threadIdx.x] += shared[threadIdx.x + stride];
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        output[blockIdx.x] = shared[0];
    }
}

__global__ void reduce_max_blocks_kernel(const double *input, double *output, uint64_t n) {
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t global = static_cast<uint64_t>(blockIdx.x) * blockDim.x * 2ULL + threadIdx.x;

    double local_max = -1.0e300;
    if (global < n) {
        local_max = input[global];
    }
    uint64_t other = global + blockDim.x;
    if (other < n) {
        local_max = fmax(local_max, input[other]);
    }

    shared[threadIdx.x] = local_max;
    __syncthreads();

    for (int stride = blockDim.x / 2; stride > 0; stride >>= 1) {
        if (threadIdx.x < stride) {
            shared[threadIdx.x] = fmax(shared[threadIdx.x], shared[threadIdx.x + stride]);
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        output[blockIdx.x] = shared[0];
    }
}

__global__ void reduce_max_metric_triplet_blocks_kernel(
    const double *input,
    double *output,
    uint64_t n,
    uint64_t metric_stride)
{
    __shared__ double shared[3][REDUCTION_BLOCK_SIZE];
    const uint64_t global =
        static_cast<uint64_t>(blockIdx.x) * blockDim.x * 2ULL + threadIdx.x;
    const uint64_t other = global + blockDim.x;

    for (int metric = 0; metric < 3; ++metric) {
        const double *metric_input = input + metric * metric_stride;
        double local_max = -1.0e300;
        if (global < n) local_max = metric_input[global];
        if (other < n) local_max = fmax(local_max, metric_input[other]);
        shared[metric][threadIdx.x] = local_max;
    }
    __syncthreads();

    for (int stride = blockDim.x / 2; stride > 0; stride >>= 1) {
        if (threadIdx.x < stride) {
            for (int metric = 0; metric < 3; ++metric) {
                shared[metric][threadIdx.x] = fmax(
                    shared[metric][threadIdx.x],
                    shared[metric][threadIdx.x + stride]);
            }
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        for (int metric = 0; metric < 3; ++metric) {
            output[metric * metric_stride + blockIdx.x] = shared[metric][0];
        }
    }
}

__global__ void adaptive_error_policy_kernel(
    const double *max_error_sq,
    const double *max_norm_defect,
    const double *max_spin_rotation,
    AdaptiveDeviceControl *policy_out,
    fullmag_fdm_adaptive_attempt_v1 *attempt_trace,
    double dt,
    double adaptive_dt_min,
    double adaptive_dt_max,
    double adaptive_safety,
    double adaptive_growth_limit,
    double adaptive_shrink_limit,
    int has_norm_tolerance,
    double norm_tolerance,
    int has_max_spin_rotation,
    double max_spin_rotation_limit,
    double exponent,
    int order_est,
    int canonical_controller,
    double previous_error,
    int has_previous_error,
    uint32_t rejected_attempts,
    int force_retry,
    bool bounded_rk45_endpoint)
{
    policy_out->bounded_rk45_endpoint = bounded_rk45_endpoint ? 1U : 0U;
    const double input_previous_error = previous_error;
    const uint32_t input_has_previous_error = has_previous_error != 0 ? 1U : 0U;
    evaluate_adaptive_error_policy_device(
        max_error_sq != nullptr ? max_error_sq[0] : 0.0,
        max_norm_defect != nullptr ? max_norm_defect[0] : 0.0,
        max_spin_rotation != nullptr ? max_spin_rotation[0] : 0.0,
        has_norm_tolerance,
        norm_tolerance,
        has_max_spin_rotation,
        max_spin_rotation_limit,
        policy_out,
        attempt_trace,
        dt,
        adaptive_dt_min,
        adaptive_dt_max,
        adaptive_safety,
        adaptive_growth_limit,
        adaptive_shrink_limit,
        exponent,
        order_est,
        canonical_controller,
        previous_error,
        has_previous_error,
        rejected_attempts,
        force_retry,
        bounded_rk45_endpoint);
    policy_out->decision_input_previous_error = input_previous_error;
    policy_out->decision_input_has_previous_error = input_has_previous_error;
    policy_out->last_max_norm_defect =
        max_norm_defect != nullptr ? max_norm_defect[0] : 0.0;
    policy_out->last_max_spin_rotation_radians =
        max_spin_rotation != nullptr ? max_spin_rotation[0] : 0.0;
    if (rejected_attempts == 0) {
        policy_out->max_attempt_error = policy_out->embedded_error;
        policy_out->max_attempt_norm_defect = policy_out->last_max_norm_defect;
        policy_out->max_attempt_spin_rotation_radians =
            policy_out->last_max_spin_rotation_radians;
    } else {
        policy_out->max_attempt_error = fmax(
            policy_out->max_attempt_error,
            policy_out->embedded_error);
        policy_out->max_attempt_norm_defect = fmax(
            policy_out->max_attempt_norm_defect,
            policy_out->last_max_norm_defect);
        policy_out->max_attempt_spin_rotation_radians = fmax(
            policy_out->max_attempt_spin_rotation_radians,
            policy_out->last_max_spin_rotation_radians);
    }
}

__global__ void adaptive_error_policy_loop_kernel(
    const double *max_error_sq,
    const double *max_norm_defect,
    const double *max_spin_rotation,
    AdaptiveDeviceControl *control,
    fullmag_fdm_adaptive_attempt_v1 *attempt_trace,
    double adaptive_dt_min,
    double adaptive_dt_max,
    double adaptive_safety,
    double adaptive_growth_limit,
    double adaptive_shrink_limit,
    int has_norm_tolerance,
    double norm_tolerance,
    int has_max_spin_rotation,
    double max_spin_rotation_limit,
    double exponent,
    int order_est,
    int canonical_controller,
    cudaGraphConditionalHandle loop_handle)
{
    const uint32_t attempt = control->next_rejected_attempts;
    const double input_previous_error = control->previous_error;
    const uint32_t input_has_previous_error = control->has_previous_error;
    evaluate_adaptive_error_policy_loop_device(
        max_error_sq != nullptr ? max_error_sq[0] : 0.0,
        max_norm_defect != nullptr ? max_norm_defect[0] : 0.0,
        max_spin_rotation != nullptr ? max_spin_rotation[0] : 0.0,
        has_norm_tolerance,
        norm_tolerance,
        has_max_spin_rotation,
        max_spin_rotation_limit,
        control,
        attempt_trace,
        adaptive_dt_min,
        adaptive_dt_max,
        adaptive_safety,
        adaptive_growth_limit,
        adaptive_shrink_limit,
        exponent,
        order_est,
        canonical_controller,
        0,
        loop_handle);
    control->decision_input_previous_error = input_previous_error;
    control->decision_input_has_previous_error = input_has_previous_error;
    control->last_max_norm_defect =
        max_norm_defect != nullptr ? max_norm_defect[0] : 0.0;
    control->last_max_spin_rotation_radians =
        max_spin_rotation != nullptr ? max_spin_rotation[0] : 0.0;
    if (attempt == 0) {
        control->max_attempt_error = control->embedded_error;
        control->max_attempt_norm_defect = control->last_max_norm_defect;
        control->max_attempt_spin_rotation_radians =
            control->last_max_spin_rotation_radians;
    } else {
        control->max_attempt_error = fmax(
            control->max_attempt_error,
            control->embedded_error);
        control->max_attempt_norm_defect = fmax(
            control->max_attempt_norm_defect,
            control->last_max_norm_defect);
        control->max_attempt_spin_rotation_radians = fmax(
            control->max_attempt_spin_rotation_radians,
            control->last_max_spin_rotation_radians);
    }
}

static const char *adaptive_device_reason_id(uint32_t reason) {
    switch (reason) {
        case ADAPTIVE_DEVICE_REASON_WITHIN_TOLERANCE: return "within_tolerance";
        case ADAPTIVE_DEVICE_REASON_ERROR_ABOVE_TOLERANCE: return "error_above_tolerance";
        case ADAPTIVE_DEVICE_REASON_DT_MIN_EXHAUSTED: return "dt_min_exhausted";
        case ADAPTIVE_DEVICE_REASON_INVALID_TIMESTEP: return "invalid_timestep";
        case ADAPTIVE_DEVICE_REASON_INVALID_CURRENT_ERROR: return "invalid_current_error";
        case ADAPTIVE_DEVICE_REASON_INVALID_PREVIOUS_ERROR: return "invalid_previous_error";
        case ADAPTIVE_DEVICE_REASON_RETRY_LIMIT_EXHAUSTED: return "retry_limit_exhausted";
        default: return "invalid_decision_reason";
    }
}

template <typename Scalar>
__global__ void vector_max_norm_blocks_kernel(
    const Scalar *vx,
    const Scalar *vy,
    const Scalar *vz,
    double *block_out,
    uint64_t n)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double local_max = 0.0;
    for (; idx < n; idx += stride) {
        double x = to_f64(vx[idx]);
        double y = to_f64(vy[idx]);
        double z = to_f64(vz[idx]);
        double norm_sq = x * x + y * y + z * z;
        local_max = fmax(local_max, norm_sq);
    }

    shared[threadIdx.x] = local_max;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            shared[threadIdx.x] = fmax(shared[threadIdx.x], shared[threadIdx.x + offset]);
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = shared[0];
    }
}

template <typename Scalar>
__global__ void exchange_energy_blocks_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const uint8_t *active_mask,
    const double *face_xp,
    const double *face_yp,
    const double *face_zp,
    const double *volume_fraction,
    double *block_out,
    int nx,
    int ny,
    int nz,
    int has_active_mask,
    int has_faces,
    int has_volume_fraction,
    double a_times_v,
    double cell_volume,
    double inv_dx2,
    double inv_dy2,
    double inv_dz2,
    int periodic_x,
    int periodic_y,
    int periodic_z)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t total = static_cast<uint64_t>(nx) * ny * nz;
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double energy = 0.0;
    for (; idx < total; idx += stride) {
        if (has_active_mask && active_mask[idx] == 0) {
            continue;
        }
        const double phi_i = has_volume_fraction ? volume_fraction[idx] : 1.0;
        if (phi_i <= 0.0) continue;

        int z = static_cast<int>(idx / (static_cast<uint64_t>(ny) * nx));
        int rem = static_cast<int>(idx - static_cast<uint64_t>(z) * ny * nx);
        int y = rem / nx;
        int x = rem - y * nx;

        double cx = to_f64(mx[idx]);
        double cy = to_f64(my[idx]);
        double cz = to_f64(mz[idx]);

        if (x + 1 < nx || (periodic_x && nx > 1)) {
            uint64_t ni = (x + 1 < nx)
                ? idx + 1
                : idx + 1 - static_cast<uint64_t>(nx);
            if (!has_active_mask || active_mask[ni] != 0) {
                const double phi_j = has_volume_fraction ? volume_fraction[ni] : 1.0;
                if (phi_j > 0.0) {
                    const double phi_pair = 0.5 * (phi_i + phi_j);
                    double coeff = has_faces
                        ? face_xp[idx] * phi_pair * cell_volume
                        : a_times_v * phi_pair;
                    double dx_ = to_f64(mx[ni]) - cx;
                    double dy_ = to_f64(my[ni]) - cy;
                    double dz_ = to_f64(mz[ni]) - cz;
                    energy += coeff * (dx_ * dx_ + dy_ * dy_ + dz_ * dz_) * inv_dx2;
                }
            }
        }
        if (y + 1 < ny || (periodic_y && ny > 1)) {
            uint64_t ni = (y + 1 < ny)
                ? idx + nx
                : idx + static_cast<uint64_t>(nx) - static_cast<uint64_t>(ny) * nx;
            if (!has_active_mask || active_mask[ni] != 0) {
                const double phi_j = has_volume_fraction ? volume_fraction[ni] : 1.0;
                if (phi_j > 0.0) {
                    const double phi_pair = 0.5 * (phi_i + phi_j);
                    double coeff = has_faces
                        ? face_yp[idx] * phi_pair * cell_volume
                        : a_times_v * phi_pair;
                    double dx_ = to_f64(mx[ni]) - cx;
                    double dy_ = to_f64(my[ni]) - cy;
                    double dz_ = to_f64(mz[ni]) - cz;
                    energy += coeff * (dx_ * dx_ + dy_ * dy_ + dz_ * dz_) * inv_dy2;
                }
            }
        }
        if (z + 1 < nz || (periodic_z && nz > 1)) {
            uint64_t layer = static_cast<uint64_t>(nx) * ny;
            uint64_t ni = (z + 1 < nz)
                ? idx + layer
                : idx + layer - static_cast<uint64_t>(nz) * layer;
            if (!has_active_mask || active_mask[ni] != 0) {
                const double phi_j = has_volume_fraction ? volume_fraction[ni] : 1.0;
                if (phi_j > 0.0) {
                    const double phi_pair = 0.5 * (phi_i + phi_j);
                    double coeff = has_faces
                        ? face_zp[idx] * phi_pair * cell_volume
                        : a_times_v * phi_pair;
                    double dx_ = to_f64(mx[ni]) - cx;
                    double dy_ = to_f64(my[ni]) - cy;
                    double dz_ = to_f64(mz[ni]) - cz;
                    energy += coeff * (dx_ * dx_ + dy_ * dy_ + dz_ * dz_) * inv_dz2;
                }
            }
        }

    }

    shared[threadIdx.x] = energy;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            shared[threadIdx.x] += shared[threadIdx.x + offset];
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = shared[0];
    }
}

/*
 * T0 exchange energy kernel — face-link weighted.
 *
 * Uses the same discretization as exchange_t0_fp64.cu field kernel:
 *   E_pair = A_ij × f_d × V_eff_i × |m_j - m_i|² / Δd²
 * where f_d is the face_link fraction for the given direction.
 */
template <typename Scalar>
__global__ void exchange_energy_t0_blocks_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const uint8_t *active_mask,
    const double *volume_fraction,
    const double *face_xp,
    const double *face_xm,
    const double *face_yp,
    const double *face_ym,
    const double *face_zp,
    const double *face_zm,
    const double *exch_xp,
    const double *exch_yp,
    const double *exch_zp,
    double *block_out,
    int nx,
    int ny,
    int nz,
    int has_active_mask,
    double A_uniform,
    double cell_volume,
    double phi_floor,
    double inv_dx2,
    double inv_dy2,
    double inv_dz2,
    int periodic_x,
    int periodic_y,
    int periodic_z)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t total = static_cast<uint64_t>(nx) * ny * nz;
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;
    const uint64_t plane_stride = static_cast<uint64_t>(ny) * nx;

    double energy = 0.0;
    for (; idx < total; idx += stride) {
        if (has_active_mask && active_mask[idx] == 0) continue;

        const double phi_i = volume_fraction[idx];
        if (phi_i <= 0.0) continue;
        // Variational consistency with exchange_field_t0_fp64_kernel:
        // H_ex_i scales by 1/phi_eff_i while cell weighting scales by phi_eff_i * cell_volume,
        // so phi_eff_i cancels and each face link carries weight A_ij * f * cell_volume.
        (void)phi_floor;

        int z = static_cast<int>(idx / plane_stride);
        int rem = static_cast<int>(idx - static_cast<uint64_t>(z) * plane_stride);
        int y = rem / nx;
        int x = rem - y * nx;

        double cx = to_f64(mx[idx]);
        double cy = to_f64(my[idx]);
        double cz = to_f64(mz[idx]);

        // +x neighbor (wrapping periodic seam when periodic_x != 0)
        if (x + 1 < nx || (periodic_x && nx > 1)) {
            const double f = face_xp[idx];
            if (f > 0.0) {
                const int nb_x = (x + 1 < nx) ? (x + 1) : 0;
                uint64_t ni = static_cast<uint64_t>(z) * plane_stride + static_cast<uint64_t>(y) * nx + nb_x;
                if ((!has_active_mask || active_mask[ni] != 0) && volume_fraction[ni] > 0.0) {
                    double A_ij = exch_xp ? exch_xp[idx] : A_uniform;
                    double dmx = to_f64(mx[ni]) - cx;
                    double dmy = to_f64(my[ni]) - cy;
                    double dmz = to_f64(mz[ni]) - cz;
                    energy += A_ij * f * cell_volume * (dmx*dmx + dmy*dmy + dmz*dmz) * inv_dx2;
                }
            }
        }
        // +y neighbor (wrapping periodic seam when periodic_y != 0)
        if (y + 1 < ny || (periodic_y && ny > 1)) {
            const double f = face_yp[idx];
            if (f > 0.0) {
                const int nb_y = (y + 1 < ny) ? (y + 1) : 0;
                uint64_t ni = static_cast<uint64_t>(z) * plane_stride + static_cast<uint64_t>(nb_y) * nx + x;
                if ((!has_active_mask || active_mask[ni] != 0) && volume_fraction[ni] > 0.0) {
                    double A_ij = exch_yp ? exch_yp[idx] : A_uniform;
                    double dmx = to_f64(mx[ni]) - cx;
                    double dmy = to_f64(my[ni]) - cy;
                    double dmz = to_f64(mz[ni]) - cz;
                    energy += A_ij * f * cell_volume * (dmx*dmx + dmy*dmy + dmz*dmz) * inv_dy2;
                }
            }
        }
        // +z neighbor (wrapping periodic seam when periodic_z != 0)
        if (z + 1 < nz || (periodic_z && nz > 1)) {
            const double f = face_zp[idx];
            if (f > 0.0) {
                const int nb_z = (z + 1 < nz) ? (z + 1) : 0;
                uint64_t ni = static_cast<uint64_t>(nb_z) * plane_stride + static_cast<uint64_t>(y) * nx + x;
                if ((!has_active_mask || active_mask[ni] != 0) && volume_fraction[ni] > 0.0) {
                    double A_ij = exch_zp ? exch_zp[idx] : A_uniform;
                    double dmx = to_f64(mx[ni]) - cx;
                    double dmy = to_f64(my[ni]) - cy;
                    double dmz = to_f64(mz[ni]) - cz;
                    energy += A_ij * f * cell_volume * (dmx*dmx + dmy*dmy + dmz*dmz) * inv_dz2;
                }
            }
        }
    }

    shared[threadIdx.x] = energy;
    __syncthreads();
    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) shared[threadIdx.x] += shared[threadIdx.x + offset];
        __syncthreads();
    }
    if (threadIdx.x == 0) block_out[blockIdx.x] = shared[0];
}

__device__ __forceinline__ int vdw_energy_step_neighbor(
    int x, int y, int z,
    int sx, int sy, int sz,
    int nx, int ny, int nz,
    int periodic_x, int periodic_y, int periodic_z,
    const uint8_t *active_mask,
    int has_active_mask)
{
    int tx = x + sx;
    if (periodic_x) {
        tx = ((tx % nx) + nx) % nx;
    } else if (tx < 0 || tx >= nx) {
        return -1;
    }
    int ty = y + sy;
    if (periodic_y) {
        ty = ((ty % ny) + ny) % ny;
    } else if (ty < 0 || ty >= ny) {
        return -1;
    }
    int tz = z + sz;
    if (periodic_z) {
        tz = ((tz % nz) + nz) % nz;
    } else if (tz < 0 || tz >= nz) {
        return -1;
    }
    const int nb = (tz * ny + ty) * nx + tx;
    if (has_active_mask && active_mask[nb] == 0) return -1;
    return nb;
}

__device__ __forceinline__ void vdw_energy_tensor_at(
    int idx,
    const double *a_par_field,
    double a_par_scalar,
    const double *a_perp_field,
    int has_a_perp_scalar,
    double a_perp_scalar,
    const double *norm_x,
    const double *norm_y,
    const double *norm_z,
    double unx, double uny, double unz,
    double A_out[3][3])
{
    const double a_par = a_par_field ? a_par_field[idx] : a_par_scalar;
    const double a_perp = a_perp_field
        ? a_perp_field[idx]
        : (has_a_perp_scalar ? a_perp_scalar : a_par);
    const double n0 = norm_x ? norm_x[idx] : unx;
    const double n1 = norm_y ? norm_y[idx] : uny;
    const double n2 = norm_z ? norm_z[idx] : unz;
    const double diff = a_perp - a_par;
    A_out[0][0] = a_par + diff * n0 * n0;
    A_out[0][1] = diff * n0 * n1;
    A_out[0][2] = diff * n0 * n2;
    A_out[1][0] = A_out[0][1];
    A_out[1][1] = a_par + diff * n1 * n1;
    A_out[1][2] = diff * n1 * n2;
    A_out[2][0] = A_out[0][2];
    A_out[2][1] = A_out[1][2];
    A_out[2][2] = a_par + diff * n2 * n2;
}

__device__ __forceinline__ double vdw_energy_axial_weight(
    const double A_ten[3][3],
    const double deltas[3],
    int axis)
{
    double coeff = A_ten[axis][axis];
    for (int other = 0; other < 3; ++other) {
        if (other != axis) {
            coeff -= fabs(A_ten[axis][other]) * (deltas[axis] / deltas[other]);
        }
    }
    return coeff / (deltas[axis] * deltas[axis]);
}

template <typename Scalar>
__global__ void vdw_exchange_energy_blocks_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const uint8_t *active_mask,
    const double *a_par_field,
    const double *a_perp_field,
    const double *norm_x,
    const double *norm_y,
    const double *norm_z,
    double *block_out,
    int nx, int ny, int nz,
    int has_active_mask,
    double a_par_scalar,
    int has_a_perp_scalar,
    double a_perp_scalar,
    double unx, double uny, double unz,
    double dx, double dy, double dz,
    double cell_volume,
    int periodic_x, int periodic_y, int periodic_z)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    const uint64_t total = static_cast<uint64_t>(nx) * ny * nz;
    uint64_t gidx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;
    const double deltas[3] = {dx, dy, dz};

    double energy = 0.0;
    for (; gidx < total; gidx += stride) {
        const int idx = static_cast<int>(gidx);
        if (has_active_mask && active_mask[idx] == 0) continue;

        const int z = idx / (ny * nx);
        const int rem = idx - z * ny * nx;
        const int y = rem / nx;
        const int x = rem - y * nx;
        const double cx = to_f64(mx[idx]);
        const double cy = to_f64(my[idx]);
        const double cz = to_f64(mz[idx]);

        double A_i[3][3];
        vdw_energy_tensor_at(
            idx, a_par_field, a_par_scalar, a_perp_field, has_a_perp_scalar, a_perp_scalar,
            norm_x, norm_y, norm_z, unx, uny, unz, A_i);

        // Positive half-star: 3 axial bonds
        const int ax_dx[3] = {1, 0, 0};
        const int ax_dy[3] = {0, 1, 0};
        const int ax_dz[3] = {0, 0, 1};
        for (int axis = 0; axis < 3; ++axis) {
            const int nb = vdw_energy_step_neighbor(
                x, y, z, ax_dx[axis], ax_dy[axis], ax_dz[axis],
                nx, ny, nz, periodic_x, periodic_y, periodic_z,
                active_mask, has_active_mask);
            if (nb < 0 || nb == idx) continue;
            double A_j[3][3];
            vdw_energy_tensor_at(
                nb, a_par_field, a_par_scalar, a_perp_field, has_a_perp_scalar, a_perp_scalar,
                norm_x, norm_y, norm_z, unx, uny, unz, A_j);
            const double g_bond = 0.5 * (
                vdw_energy_axial_weight(A_i, deltas, axis) +
                vdw_energy_axial_weight(A_j, deltas, axis));
            if (g_bond == 0.0) continue;
            const double dmx = cx - to_f64(mx[nb]);
            const double dmy = cy - to_f64(my[nb]);
            const double dmz = cz - to_f64(mz[nb]);
            energy += g_bond * cell_volume * (dmx * dmx + dmy * dmy + dmz * dmz);
        }

        // Positive half-star: 6 face-diagonal bonds
        const int dg_a[6] = {0, 0, 0, 0, 1, 1};
        const int dg_b[6] = {1, 1, 2, 2, 2, 2};
        const int dg_dx[6] = {1, 1, 1, 1, 0, 0};
        const int dg_dy[6] = {1, -1, 0, 0, 1, 1};
        const int dg_dz[6] = {0, 0, 1, -1, 1, -1};
        const double dg_s[6] = {1.0, -1.0, 1.0, -1.0, 1.0, -1.0};
        for (int k = 0; k < 6; ++k) {
            const int nb = vdw_energy_step_neighbor(
                x, y, z, dg_dx[k], dg_dy[k], dg_dz[k],
                nx, ny, nz, periodic_x, periodic_y, periodic_z,
                active_mask, has_active_mask);
            if (nb < 0 || nb == idx) continue;
            const int a = dg_a[k];
            const int b = dg_b[k];
            const double sign_want = dg_s[k];
            const double a_ab_i = A_i[a][b];
            double A_j[3][3];
            vdw_energy_tensor_at(
                nb, a_par_field, a_par_scalar, a_perp_field, has_a_perp_scalar, a_perp_scalar,
                norm_x, norm_y, norm_z, unx, uny, unz, A_j);
            const double a_ab_j = A_j[a][b];
            const double inv_area = 1.0 / (deltas[a] * deltas[b]);
            const double wi = (a_ab_i * sign_want > 0.0) ? (fabs(a_ab_i) * inv_area) : 0.0;
            const double wj = (a_ab_j * sign_want > 0.0) ? (fabs(a_ab_j) * inv_area) : 0.0;
            const double g_diag = 0.5 * (wi + wj);
            if (g_diag == 0.0) continue;
            const double dmx = cx - to_f64(mx[nb]);
            const double dmy = cy - to_f64(my[nb]);
            const double dmz = cz - to_f64(mz[nb]);
            energy += g_diag * cell_volume * (dmx * dmx + dmy * dmy + dmz * dmz);
        }
    }

    shared[threadIdx.x] = energy;
    __syncthreads();
    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) shared[threadIdx.x] += shared[threadIdx.x + offset];
        __syncthreads();
    }
    if (threadIdx.x == 0) block_out[blockIdx.x] = shared[0];
}

/*
 * T1 exchange energy kernel — delta-corrected (ECB/García stencil).
 *
 * Uses the same discretization as exchange_t1_fp64.cu field kernel:
 *   E_pair = A_ij × V_eff_i × 2 × |m_j - m_i|² / [Δd × (Δd + δ_opp)]
 * where δ_opp is the intersection distance toward the opposite boundary.
 */
template <typename Scalar>
__global__ void exchange_energy_t1_blocks_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const uint8_t *active_mask,
    const double *volume_fraction,
    const double *d_delta_xp,
    const double *d_delta_xm,
    const double *d_delta_yp,
    const double *d_delta_ym,
    const double *d_delta_zp,
    const double *d_delta_zm,
    const double *exch_xp,
    const double *exch_yp,
    const double *exch_zp,
    double *block_out,
    int nx,
    int ny,
    int nz,
    int has_active_mask,
    double A_uniform,
    double cell_volume,
    double dx,
    double dy,
    double dz,
    double delta_min,
    double phi_floor)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t total = static_cast<uint64_t>(nx) * ny * nz;
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double energy = 0.0;
    for (; idx < total; idx += stride) {
        if (has_active_mask && active_mask[idx] == 0) continue;

        const double phi_i = volume_fraction[idx];
        if (phi_i <= 0.0) continue;
        (void)phi_floor;

        int z = static_cast<int>(idx / (static_cast<uint64_t>(ny) * nx));
        int rem = static_cast<int>(idx - static_cast<uint64_t>(z) * ny * nx);
        int y = rem / nx;
        int x = rem - y * nx;

        double cx = to_f64(mx[idx]);
        double cy = to_f64(my[idx]);
        double cz = to_f64(mz[idx]);

        // ── X axis ──
        const double dxm = fmax(d_delta_xm[idx], delta_min);
        const double dxp = fmax(d_delta_xp[idx], delta_min);

        // +x neighbor: symmetrized forward/backward T1 denominator
        if (x + 1 < nx && dxp > 0.0) {
            uint64_t ni = idx + 1;
            const double mn_x = to_f64(mx[ni]), mn_y = to_f64(my[ni]), mn_z = to_f64(mz[ni]);
            if (mn_x != 0.0 || mn_y != 0.0 || mn_z != 0.0) {
                if ((!has_active_mask || active_mask[ni] != 0) && volume_fraction[ni] > 0.0) {
                    double A_ij = exch_xp ? exch_xp[idx] : A_uniform;
                    const double dxp_ni = fmax(d_delta_xp[ni], delta_min);
                    const double inv_denom_sym = 0.5 * (
                        2.0 / (dx * (dx + dxm)) +
                        2.0 / (dx * (dx + dxp_ni))
                    );
                    double dmx = mn_x - cx, dmy = mn_y - cy, dmz = mn_z - cz;
                    energy += A_ij * cell_volume * inv_denom_sym * (dmx*dmx + dmy*dmy + dmz*dmz);
                }
            }
        }

        // ── Y axis ──
        const double dym = fmax(d_delta_ym[idx], delta_min);
        const double dyp = fmax(d_delta_yp[idx], delta_min);

        if (y + 1 < ny && dyp > 0.0) {
            uint64_t ni = idx + nx;
            const double mn_x = to_f64(mx[ni]), mn_y = to_f64(my[ni]), mn_z = to_f64(mz[ni]);
            if (mn_x != 0.0 || mn_y != 0.0 || mn_z != 0.0) {
                if ((!has_active_mask || active_mask[ni] != 0) && volume_fraction[ni] > 0.0) {
                    double A_ij = exch_yp ? exch_yp[idx] : A_uniform;
                    const double dyp_ni = fmax(d_delta_yp[ni], delta_min);
                    const double inv_denom_sym = 0.5 * (
                        2.0 / (dy * (dy + dym)) +
                        2.0 / (dy * (dy + dyp_ni))
                    );
                    double dmx = mn_x - cx, dmy = mn_y - cy, dmz = mn_z - cz;
                    energy += A_ij * cell_volume * inv_denom_sym * (dmx*dmx + dmy*dmy + dmz*dmz);
                }
            }
        }

        // ── Z axis (3D only) ──
        if (nz > 1) {
            const double dzm = fmax(d_delta_zm[idx], delta_min);
            const double dzp = fmax(d_delta_zp[idx], delta_min);

            if (z + 1 < nz && dzp > 0.0) {
                uint64_t ni = idx + static_cast<uint64_t>(nx) * ny;
                const double mn_x = to_f64(mx[ni]), mn_y = to_f64(my[ni]), mn_z = to_f64(mz[ni]);
                if (mn_x != 0.0 || mn_y != 0.0 || mn_z != 0.0) {
                    if ((!has_active_mask || active_mask[ni] != 0) && volume_fraction[ni] > 0.0) {
                        double A_ij = exch_zp ? exch_zp[idx] : A_uniform;
                        const double dzp_ni = fmax(d_delta_zp[ni], delta_min);
                        const double inv_denom_sym = 0.5 * (
                            2.0 / (dz * (dz + dzm)) +
                            2.0 / (dz * (dz + dzp_ni))
                        );
                        double dmx = mn_x - cx, dmy = mn_y - cy, dmz = mn_z - cz;
                        energy += A_ij * cell_volume * inv_denom_sym * (dmx*dmx + dmy*dmy + dmz*dmz);
                    }
                }
            }
        }
    }

    shared[threadIdx.x] = energy;
    __syncthreads();
    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) shared[threadIdx.x] += shared[threadIdx.x + offset];
        __syncthreads();
    }
    if (threadIdx.x == 0) block_out[blockIdx.x] = shared[0];
}

template <typename Scalar>
__global__ void demag_energy_blocks_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const Scalar *hx,
    const Scalar *hy,
    const Scalar *hz,
    const double *volume_fraction,
    const double *ms_field,
    double *block_out,
    uint64_t n,
    int has_volume_fraction,
    double coeff)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double energy = 0.0;
    for (; idx < n; idx += stride) {
        // Per-cell volume weighting: E_demag_i = -½ μ₀ Ms φ_i V_cell (m · H_demag)
        const double phi_i = has_volume_fraction ? volume_fraction[idx] : 1.0;
        double mdoth = to_f64(mx[idx]) * to_f64(hx[idx])
            + to_f64(my[idx]) * to_f64(hy[idx])
            + to_f64(mz[idx]) * to_f64(hz[idx]);
        // With a cellwise Ms the launcher leaves Ms out of coeff.
        const double ms_i = ms_field ? ms_field[idx] : 1.0;
        energy += coeff * ms_i * phi_i * mdoth;
    }

    shared[threadIdx.x] = energy;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            shared[threadIdx.x] += shared[threadIdx.x + offset];
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = shared[0];
    }
}

template <typename Scalar>
__global__ void external_energy_blocks_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const double *volume_fraction,
    const double *ms_field,
    double *block_out,
    uint64_t n,
    int has_volume_fraction,
    double coeff,
    double hx,
    double hy,
    double hz,
    const Scalar *oe_x,
    const Scalar *oe_y,
    const Scalar *oe_z,
    double oe_scale,
    const Scalar *regional_drive_x,
    const Scalar *regional_drive_y,
    const Scalar *regional_drive_z,
    const RegionalFieldDriveParams *regional_drive_params,
    const double *regional_drive_points,
    RegionalFieldDriveHostMultipliers regional_drive_host,
    uint32_t regional_drive_count,
    uint64_t regional_drive_cell_count,
    double evaluation_time_s)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double energy = 0.0;
    for (; idx < n; idx += stride) {
        const double phi_i = has_volume_fraction ? volume_fraction[idx] : 1.0;
        double field_x = hx;
        double field_y = hy;
        double field_z = hz;
        if (oe_x != nullptr) {
            field_x += oe_scale * to_f64(oe_x[idx]);
            field_y += oe_scale * to_f64(oe_y[idx]);
            field_z += oe_scale * to_f64(oe_z[idx]);
        }
        field_x += regional_field_drive_component(
            regional_drive_x, regional_drive_params, regional_drive_points, regional_drive_host,
            regional_drive_count, regional_drive_cell_count, idx, evaluation_time_s);
        field_y += regional_field_drive_component(
            regional_drive_y, regional_drive_params, regional_drive_points, regional_drive_host,
            regional_drive_count, regional_drive_cell_count, idx, evaluation_time_s);
        field_z += regional_field_drive_component(
            regional_drive_z, regional_drive_params, regional_drive_points, regional_drive_host,
            regional_drive_count, regional_drive_cell_count, idx, evaluation_time_s);
        double mdoth =
            to_f64(mx[idx]) * field_x + to_f64(my[idx]) * field_y + to_f64(mz[idx]) * field_z;
        // With a cellwise Ms the launcher leaves Ms out of coeff.
        const double ms_i = ms_field ? ms_field[idx] : 1.0;
        energy += coeff * ms_i * phi_i * mdoth;
    }

    shared[threadIdx.x] = energy;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            shared[threadIdx.x] += shared[threadIdx.x + offset];
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = shared[0];
    }
}
template <typename Scalar>
__global__ void uniaxial_anisotropy_energy_blocks_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const double *volume_fraction,
    double *block_out,
    uint64_t n,
    int has_volume_fraction,
    double coeff,
    double Ku1,
    double Ku2,
    double ux,
    double uy,
    double uz,
    const double *ku1_field,
    const double *ku2_field,
    const double *anis_ux,
    const double *anis_uy,
    const double *anis_uz,
    const double *ms_field)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double energy = 0.0;
    for (; idx < n; idx += stride) {
        if (ms_field != nullptr && ms_field[idx] <= 0.0) continue;
        const double phi_i = has_volume_fraction ? volume_fraction[idx] : 1.0;
        double ku1_val = ku1_field ? ku1_field[idx] : Ku1;
        double ku2_val = ku2_field ? ku2_field[idx] : Ku2;
        const double u_x = anis_ux ? anis_ux[idx] : ux;
        const double u_y = anis_uy ? anis_uy[idx] : uy;
        const double u_z = anis_uz ? anis_uz[idx] : uz;
        double m_dot_u = to_f64(mx[idx]) * u_x + to_f64(my[idx]) * u_y + to_f64(mz[idx]) * u_z;
        double m_dot_u_sq = m_dot_u * m_dot_u;
        energy += coeff * phi_i * (ku1_val * m_dot_u_sq + ku2_val * m_dot_u_sq * m_dot_u_sq);
    }

    shared[threadIdx.x] = energy;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            shared[threadIdx.x] += shared[threadIdx.x + offset];
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = shared[0];
    }
}
static uint64_t launch_grid_for(uint64_t n) {
    uint64_t blocks = (n + REDUCTION_BLOCK_SIZE - 1) / REDUCTION_BLOCK_SIZE;
    if (blocks == 0) {
        blocks = 1;
    }
    if (blocks > 4096) {
        blocks = 4096;
    }
    return blocks;
}

static double finalize_sum_reduction(Context &ctx, double *device_values, uint64_t n) {
    if (device_values == nullptr || n == 0) {
        return 0.0;
    }
    const bool use_compute_stream =
        ctx.compute_stream != nullptr &&
        ctx.compute_ready_event != nullptr &&
        ctx.compute_done_event != nullptr;
    if (use_compute_stream &&
        !context_begin_compute_stream_work(ctx, "finalize_sum_reduction")) {
        return 0.0;
    }
    cudaStream_t stream = use_compute_stream
        ? context_compute_stream(ctx)
        : context_orchestration_stream(ctx);

    const uint64_t first_pass_blocks =
        (n + REDUCTION_BLOCK_SIZE * 2ULL - 1ULL) / (REDUCTION_BLOCK_SIZE * 2ULL);
    double *src = device_values;
    double *dst = (ctx.reduction_scratch_aux != nullptr &&
                   ctx.reduction_scratch_aux != device_values &&
                   ctx.reduction_scratch_aux_len >= first_pass_blocks)
        ? ctx.reduction_scratch_aux
        : device_values;
    uint64_t current = n;
    while (current > 1) {
        uint64_t blocks = (current + REDUCTION_BLOCK_SIZE * 2 - 1) / (REDUCTION_BLOCK_SIZE * 2);
        reduce_sum_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
            src,
            dst,
            current);
        current = blocks;
        if (dst != src) {
            double *tmp = src;
            src = dst;
            dst = tmp;
        }
    }

    double result = 0.0;
    auto &staging = pinned_reduction_staging();
    double *pinned = staging.acquire();
    double *dst_host = pinned != nullptr ? pinned : &result;
    cudaError_t err = cudaMemcpyAsync(dst_host, src, sizeof(double), cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess && pinned != nullptr) {
        (void)cudaGetLastError();
        staging.invalidate();
        pinned = nullptr;
        err = cudaMemcpyAsync(&result, src, sizeof(double), cudaMemcpyDeviceToHost, stream);
    }
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err == cudaSuccess && pinned != nullptr) {
        result = *pinned;
    }
    if (err == cudaSuccess) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_REDUCTION);
        if (fullmag_fdm_solver_phase_active(*ctx.execution_receipt)) {
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);
        }
    } else {
        set_cuda_error(ctx, "finalize_sum_reduction", err);
        result = 0.0;
    }
    if (use_compute_stream) {
        context_end_compute_stream_work(ctx, "finalize_sum_reduction");
    }
    return result;
}

static double finalize_max_reduction(Context &ctx, double *device_values, uint64_t n) {
    if (device_values == nullptr || n == 0) {
        return 0.0;
    }
    const bool use_compute_stream =
        ctx.compute_stream != nullptr &&
        ctx.compute_ready_event != nullptr &&
        ctx.compute_done_event != nullptr;
    if (use_compute_stream &&
        !context_begin_compute_stream_work(ctx, "finalize_max_reduction")) {
        return 0.0;
    }
    cudaStream_t stream = use_compute_stream
        ? context_compute_stream(ctx)
        : context_orchestration_stream(ctx);

    const uint64_t first_pass_blocks =
        (n + REDUCTION_BLOCK_SIZE * 2ULL - 1ULL) / (REDUCTION_BLOCK_SIZE * 2ULL);
    double *src = device_values;
    double *dst = (ctx.reduction_scratch_aux != nullptr &&
                   ctx.reduction_scratch_aux != device_values &&
                   ctx.reduction_scratch_aux_len >= first_pass_blocks)
        ? ctx.reduction_scratch_aux
        : device_values;
    uint64_t current = n;
    while (current > 1) {
        uint64_t blocks = (current + REDUCTION_BLOCK_SIZE * 2 - 1) / (REDUCTION_BLOCK_SIZE * 2);
        reduce_max_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
            src,
            dst,
            current);
        current = blocks;
        if (dst != src) {
            double *tmp = src;
            src = dst;
            dst = tmp;
        }
    }

    double result = 0.0;
    auto &staging = pinned_reduction_staging();
    double *pinned = staging.acquire();
    double *dst_host = pinned != nullptr ? pinned : &result;
    cudaError_t err = cudaMemcpyAsync(dst_host, src, sizeof(double), cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess && pinned != nullptr) {
        (void)cudaGetLastError();
        staging.invalidate();
        pinned = nullptr;
        err = cudaMemcpyAsync(&result, src, sizeof(double), cudaMemcpyDeviceToHost, stream);
    }
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err == cudaSuccess && pinned != nullptr) {
        result = *pinned;
    }
    if (err == cudaSuccess) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_REDUCTION);
        if (fullmag_fdm_solver_phase_active(*ctx.execution_receipt)) {
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);
        }
    } else {
        set_cuda_error(ctx, "finalize_max_reduction", err);
        result = 0.0;
    }
    if (use_compute_stream) {
        context_end_compute_stream_work(ctx, "finalize_max_reduction");
    }
    return result;
}

double reduce_max_scalar_sqrt(Context &ctx, double *device_values, uint64_t n) {
    if (device_values == nullptr || n == 0) {
        return 0.0;
    }
    if (!context_begin_compute_stream_work(ctx, "reduce_max_scalar_sqrt")) {
        return 0.0;
    }
    cudaStream_t stream = context_compute_stream(ctx);

    double *src = device_values;
    double *dst = ctx.reduction_scratch_aux;
    uint64_t current = n;
    while (current > 1) {
        uint64_t blocks = (current + REDUCTION_BLOCK_SIZE * 2 - 1) / (REDUCTION_BLOCK_SIZE * 2);
        reduce_max_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
            src,
            dst,
            current);
        current = blocks;
        double *tmp = src;
        src = dst;
        dst = tmp;
    }

    double max_value = 0.0;
    cudaError_t err = cudaMemcpyAsync(&max_value, src, sizeof(double), cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpyAsync(reduce_max_scalar_sqrt)", err);
        context_end_compute_stream_work(ctx, "reduce_max_scalar_sqrt");
        return 0.0;
    }
    err = cudaStreamSynchronize(stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaStreamSynchronize(reduce_max_scalar_sqrt)", err);
        context_end_compute_stream_work(ctx, "reduce_max_scalar_sqrt");
        return 0.0;
    }
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    if (!context_end_compute_stream_work(ctx, "reduce_max_scalar_sqrt")) {
        return 0.0;
    }
    return max_value > 0.0 ? std::sqrt(max_value) : 0.0;
}

AdaptiveErrorPolicy reduce_adaptive_error_policy(
    Context &ctx,
    double *device_values,
    uint64_t n,
    uint64_t metric_stride,
    double dt,
    double exponent)
{
    AdaptiveErrorPolicy policy{};
    policy.dt_candidate = ctx.adaptive_dt_max;
    policy.accepted = 1;
    if (device_values == nullptr || n == 0 || ctx.adaptive_policy_scratch == nullptr) {
        return policy;
    }
    if (!context_begin_compute_stream_work(ctx, "reduce_adaptive_error_policy")) {
        return policy;
    }
    cudaStream_t stream = context_compute_stream(ctx);

    double *src = device_values;
    double *dst = ctx.reduction_scratch_aux;
    uint64_t current = n;
    while (current > 1) {
        uint64_t blocks = (current + REDUCTION_BLOCK_SIZE * 2 - 1) / (REDUCTION_BLOCK_SIZE * 2);
        reduce_max_metric_triplet_blocks_kernel<<<
            static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
            src, dst, current, metric_stride);
        current = blocks;
        double *tmp = src;
        src = dst;
        dst = tmp;
    }

    const int force_retry = ctx.gpu_transport_test_force_adaptive_retry ? 1 : 0;
    ctx.gpu_transport_test_force_adaptive_retry = false;
    const int order_est = exponent == 0.2 ? 4 : 2;
    adaptive_error_policy_kernel<<<1, 1, 0, stream>>>(
        src,
        src + metric_stride,
        src + 2 * metric_stride,
        ctx.adaptive_policy_scratch,
        ctx.adaptive_attempt_trace_device,
        dt,
        ctx.adaptive_dt_min,
        ctx.adaptive_dt_max,
        ctx.adaptive_safety,
        ctx.adaptive_growth_limit,
        ctx.adaptive_shrink_limit,
        ctx.has_adaptive_norm_tolerance ? 1 : 0,
        ctx.adaptive_norm_tolerance,
        ctx.has_adaptive_max_spin_rotation ? 1 : 0,
        ctx.adaptive_max_spin_rotation,
        exponent,
        order_est,
        ctx.adaptive_canonical_controller ? 1 : 0,
        ctx.adaptive_previous_error,
        ctx.adaptive_has_previous_error ? 1 : 0,
        ctx.adaptive_rejected_attempts,
        force_retry,
        ctx.single_rk45_stage_end_s > 0.0);

    AdaptiveDeviceControl host_control{};
    cudaError_t err = cudaMemcpyAsync(
        &host_control, ctx.adaptive_policy_scratch, sizeof(host_control),
        cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpyAsync(reduce_adaptive_error_policy)", err);
        context_end_compute_stream_work(ctx, "reduce_adaptive_error_policy");
        return policy;
    }
    err = cudaStreamSynchronize(stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaStreamSynchronize(reduce_adaptive_error_policy)", err);
        context_end_compute_stream_work(ctx, "reduce_adaptive_error_policy");
        return policy;
    }
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(host_control));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    if (!context_end_compute_stream_work(ctx, "reduce_adaptive_error_policy")) {
        return policy;
    }
    fullmag_fdm_note_operator_device_execution(
        ctx, FULLMAG_FDM_OPERATOR_REDUCTION);
    policy.error = host_control.error;
    policy.dt_candidate = host_control.dt_candidate;
    policy.ratio = host_control.ratio;
    policy.accepted = host_control.decision == ADAPTIVE_DEVICE_DECISION_ACCEPTED ? 1 : 0;
    policy.dt_min_exhausted =
        host_control.reason == ADAPTIVE_DEVICE_REASON_DT_MIN_EXHAUSTED;
    policy.failed = host_control.decision == ADAPTIVE_DEVICE_DECISION_FAILED;
    policy.reason = host_control.reason;
    policy.rejected_attempts = host_control.next_rejected_attempts;
    ctx.adaptive_rejected_attempts = host_control.next_rejected_attempts;
    if (host_control.decision == ADAPTIVE_DEVICE_DECISION_ACCEPTED ||
        host_control.decision == ADAPTIVE_DEVICE_DECISION_FAILED) {
        ctx.adaptive_attempt_trace_count = host_control.attempt_index + 1;
    }
    if (policy.accepted && ctx.adaptive_canonical_controller) {
        ctx.adaptive_has_previous_error = host_control.has_previous_error != 0;
        ctx.adaptive_previous_error = host_control.previous_error;
    }
    if (host_control.decision == ADAPTIVE_DEVICE_DECISION_FAILED &&
        !policy.dt_min_exhausted) {
        ctx.last_error = adaptive_device_reason_id(host_control.reason);
    }
    if (host_control.decision != ADAPTIVE_DEVICE_DECISION_RETRY) {
        context_record_adaptive_numerics_terminal(
            ctx, host_control, order_est, ctx.single_rk45_stage_end_s > 0.0);
    }
    return policy;
}

bool enqueue_adaptive_error_policy_device_loop(
    Context &ctx,
    double *device_values,
    uint64_t n,
    uint64_t metric_stride,
    double exponent,
    cudaGraphConditionalHandle loop_handle)
{
    if (device_values == nullptr || n == 0 ||
        ctx.adaptive_policy_scratch == nullptr) {
        ctx.last_error = "adaptive_device_loop_scratch_unavailable";
        return false;
    }
    if (!context_begin_compute_stream_work(
            ctx, "enqueue_adaptive_error_policy_device_loop")) {
        return false;
    }
    cudaStream_t stream = context_compute_stream(ctx);
    double *src = device_values;
    double *dst = ctx.reduction_scratch_aux;
    uint64_t current = n;
    while (current > 1) {
        const uint64_t blocks =
            (current + REDUCTION_BLOCK_SIZE * 2 - 1) /
            (REDUCTION_BLOCK_SIZE * 2);
        reduce_max_metric_triplet_blocks_kernel<<<
            static_cast<unsigned int>(blocks),
            REDUCTION_BLOCK_SIZE,
            0,
            stream>>>(src, dst, current, metric_stride);
        current = blocks;
        double *temporary = src;
        src = dst;
        dst = temporary;
    }
    const int order_est = exponent == 0.2 ? 4 : 2;
    adaptive_error_policy_loop_kernel<<<1, 1, 0, stream>>>(
        src,
        src + metric_stride,
        src + 2 * metric_stride,
        ctx.adaptive_policy_scratch,
        ctx.adaptive_attempt_trace_device,
        ctx.adaptive_dt_min,
        ctx.adaptive_dt_max,
        ctx.adaptive_safety,
        ctx.adaptive_growth_limit,
        ctx.adaptive_shrink_limit,
        ctx.has_adaptive_norm_tolerance ? 1 : 0,
        ctx.adaptive_norm_tolerance,
        ctx.has_adaptive_max_spin_rotation ? 1 : 0,
        ctx.adaptive_max_spin_rotation,
        exponent,
        order_est,
        ctx.adaptive_canonical_controller ? 1 : 0,
        loop_handle);
    const cudaError_t launch_error = cudaGetLastError();
    if (launch_error != cudaSuccess) {
        set_cuda_error(
            ctx,
            "adaptive_error_policy_loop_kernel",
            launch_error);
        context_end_compute_stream_work(
            ctx, "enqueue_adaptive_error_policy_device_loop");
        return false;
    }
    if (!context_end_compute_stream_work(
            ctx, "enqueue_adaptive_error_policy_device_loop")) {
        return false;
    }
    fullmag_fdm_note_operator_device_execution(
        ctx, FULLMAG_FDM_OPERATOR_REDUCTION);
    return true;
}

double reduce_max_norm_fp64(Context &ctx, const void *vx, const void *vy, const void *vz, uint64_t n) {
    uint64_t blocks = launch_grid_for(n);
    vector_max_norm_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const double *>(vx),
        static_cast<const double *>(vy),
        static_cast<const double *>(vz),
        ctx.reduction_scratch,
        n);
    double max_norm_sq = finalize_max_reduction(ctx, ctx.reduction_scratch, blocks);
    return std::sqrt(max_norm_sq);
}

double reduce_max_norm_fp32(Context &ctx, const void *vx, const void *vy, const void *vz, uint64_t n) {
    uint64_t blocks = launch_grid_for(n);
    vector_max_norm_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const float *>(vx),
        static_cast<const float *>(vy),
        static_cast<const float *>(vz),
        ctx.reduction_scratch,
        n);
    double max_norm_sq = finalize_max_reduction(ctx, ctx.reduction_scratch, blocks);
    return std::sqrt(max_norm_sq);
}

// ── max |a × b| (fused cross-product max-norm reduction) ──

template <typename Scalar>
__global__ void cross_max_norm_blocks_kernel(
    const Scalar *ax, const Scalar *ay, const Scalar *az,
    const Scalar *bx, const Scalar *by, const Scalar *bz,
    const uint8_t *active_mask,
    const uint8_t *frozen_mask,
    int has_active_mask,
    int has_frozen_mask,
    double *block_out,
    uint64_t n)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double local_max = 0.0;
    for (; idx < n; idx += stride) {
        if ((has_active_mask && active_mask[idx] == 0) ||
            (has_frozen_mask && frozen_mask[idx] != 0)) {
            continue;
        }
        double a0 = to_f64(ax[idx]), a1 = to_f64(ay[idx]), a2 = to_f64(az[idx]);
        double b0 = to_f64(bx[idx]), b1 = to_f64(by[idx]), b2 = to_f64(bz[idx]);
        double cx = a1 * b2 - a2 * b1;
        double cy = a2 * b0 - a0 * b2;
        double cz = a0 * b1 - a1 * b0;
        double norm_sq = cx * cx + cy * cy + cz * cz;
        local_max = fmax(local_max, norm_sq);
    }

    shared[threadIdx.x] = local_max;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            shared[threadIdx.x] = fmax(shared[threadIdx.x], shared[threadIdx.x + offset]);
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = shared[0];
    }
}

double reduce_max_cross_norm_fp64(Context &ctx,
    const void *ax, const void *ay, const void *az,
    const void *bx, const void *by, const void *bz,
    uint64_t n) {
    uint64_t blocks = launch_grid_for(n);
    cross_max_norm_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const double *>(ax), static_cast<const double *>(ay), static_cast<const double *>(az),
        static_cast<const double *>(bx), static_cast<const double *>(by), static_cast<const double *>(bz),
        ctx.active_mask,
        ctx.frozen_mask,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_frozen_mask ? 1 : 0,
        ctx.reduction_scratch, n);
    double max_norm_sq = finalize_max_reduction(ctx, ctx.reduction_scratch, blocks);
    return std::sqrt(max_norm_sq);
}

double reduce_max_cross_norm_fp32(Context &ctx,
    const void *ax, const void *ay, const void *az,
    const void *bx, const void *by, const void *bz,
    uint64_t n) {
    uint64_t blocks = launch_grid_for(n);
    cross_max_norm_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const float *>(ax), static_cast<const float *>(ay), static_cast<const float *>(az),
        static_cast<const float *>(bx), static_cast<const float *>(by), static_cast<const float *>(bz),
        ctx.active_mask,
        ctx.frozen_mask,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_frozen_mask ? 1 : 0,
        ctx.reduction_scratch, n);
    double max_norm_sq = finalize_max_reduction(ctx, ctx.reduction_scratch, blocks);
    return std::sqrt(max_norm_sq);
}

// Helper: dispatch exchange energy reduction to the correct kernel tier.
template <typename Scalar>
static double reduce_exchange_energy_dispatch(Context &ctx) {
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    double cell_volume = ctx.dx * ctx.dy * ctx.dz;

    if (ctx.boundary_tier >= 2 && ctx.delta_xp != nullptr) {
        // T1 (full boundary correction) — delta-corrected energy
        exchange_energy_t1_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.active_mask,
            ctx.volume_fraction,
            ctx.delta_xp, ctx.delta_xm,
            ctx.delta_yp, ctx.delta_ym,
            ctx.delta_zp, ctx.delta_zm,
            ctx.exchange_face_xp, ctx.exchange_face_yp, ctx.exchange_face_zp,
            ctx.reduction_scratch,
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.nz),
            ctx.has_active_mask ? 1 : 0,
            ctx.A,
            cell_volume,
            ctx.dx, ctx.dy, ctx.dz,
            ctx.delta_min,
            ctx.phi_floor);
    } else if (ctx.has_vdw_exchange) {
        const double *nx_ptr = ctx.vdw_normal_x;
        const double *ny_ptr = ctx.vdw_normal_y;
        const double *nz_ptr = ctx.vdw_normal_z;
        double unx = ctx.vdw_uniform_normal[0];
        double uny = ctx.vdw_uniform_normal[1];
        double unz = ctx.vdw_uniform_normal[2];
        if (nx_ptr == nullptr && !ctx.vdw_has_uniform_normal) {
            if (ctx.anisotropy_axis_x != nullptr) {
                nx_ptr = ctx.anisotropy_axis_x;
                ny_ptr = ctx.anisotropy_axis_y;
                nz_ptr = ctx.anisotropy_axis_z;
            } else if (ctx.has_curvilinear_dmi) {
                unx = ctx.dmi_interface_normal[0];
                uny = ctx.dmi_interface_normal[1];
                unz = ctx.dmi_interface_normal[2];
            } else if (ctx.has_uniaxial_anisotropy) {
                const double nrm = std::sqrt(
                    ctx.anisU[0] * ctx.anisU[0] +
                    ctx.anisU[1] * ctx.anisU[1] +
                    ctx.anisU[2] * ctx.anisU[2]);
                if (nrm > 1e-12) {
                    unx = ctx.anisU[0] / nrm;
                    uny = ctx.anisU[1] / nrm;
                    unz = ctx.anisU[2] / nrm;
                }
            }
        }
        vdw_exchange_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.active_mask,
            ctx.vdw_a_par_field,
            ctx.vdw_a_perp_field,
            nx_ptr, ny_ptr, nz_ptr,
            ctx.reduction_scratch,
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.nz),
            ctx.has_active_mask ? 1 : 0,
            ctx.A,
            ctx.vdw_has_a_perp_scalar ? 1 : 0,
            ctx.vdw_a_perp_scalar,
            unx, uny, unz,
            ctx.dx, ctx.dy, ctx.dz,
            cell_volume,
            ctx.periodic_x ? 1 : 0,
            ctx.periodic_y ? 1 : 0,
            ctx.periodic_z ? 1 : 0);
    } else if (ctx.boundary_tier >= 1 && ctx.face_link_xp != nullptr) {
        // T0 (volume boundary correction) — face-link weighted energy (PBC-aware)
        exchange_energy_t0_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.active_mask,
            ctx.volume_fraction,
            ctx.face_link_xp, ctx.face_link_xm,
            ctx.face_link_yp, ctx.face_link_ym,
            ctx.face_link_zp, ctx.face_link_zm,
            ctx.exchange_face_xp, ctx.exchange_face_yp, ctx.exchange_face_zp,
            ctx.reduction_scratch,
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.nz),
            ctx.has_active_mask ? 1 : 0,
            ctx.A,
            cell_volume,
            ctx.phi_floor,
            1.0 / (ctx.dx * ctx.dx),
            1.0 / (ctx.dy * ctx.dy),
            1.0 / (ctx.dz * ctx.dz),
            ctx.periodic_x ? 1 : 0,
            ctx.periodic_y ? 1 : 0,
            ctx.periodic_z ? 1 : 0);
    } else {
        // Legacy (no boundary correction)
        int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
        exchange_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.active_mask,
            ctx.exchange_face_xp,
            ctx.exchange_face_yp,
            ctx.exchange_face_zp,
            ctx.volume_fraction,
            ctx.reduction_scratch,
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.nz),
            ctx.has_active_mask ? 1 : 0,
            ctx.has_exchange_faces ? 1 : 0,
            has_vf,
            ctx.A * cell_volume,
            cell_volume,
            1.0 / (ctx.dx * ctx.dx),
            1.0 / (ctx.dy * ctx.dy),
            1.0 / (ctx.dz * ctx.dz),
            ctx.periodic_x ? 1 : 0,
            ctx.periodic_y ? 1 : 0,
            ctx.periodic_z ? 1 : 0);
    }
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_exchange_energy_fp64(Context &ctx) {
    return reduce_exchange_energy_dispatch<double>(ctx);
}

double reduce_exchange_energy_fp32(Context &ctx) {
    return reduce_exchange_energy_dispatch<float>(ctx);
}

double reduce_demag_energy_fp64(Context &ctx) {
    if (!ctx.enable_demag) {
        return 0.0;
    }
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    double coeff = -0.5 * MU0 * (ctx.ms_field ? 1.0 : ctx.Ms) * ctx.dx * ctx.dy * ctx.dz;
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    demag_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
        static_cast<const double *>(ctx.h_demag.x),
        static_cast<const double *>(ctx.h_demag.y),
        static_cast<const double *>(ctx.h_demag.z),
        ctx.volume_fraction,
        ctx.ms_field,
        ctx.reduction_scratch,
        ctx.cell_count,
        has_vf,
        coeff);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_demag_energy_fp32(Context &ctx) {
    if (!ctx.enable_demag) {
        return 0.0;
    }
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    double coeff = -0.5 * MU0 * (ctx.ms_field ? 1.0 : ctx.Ms) * ctx.dx * ctx.dy * ctx.dz;
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    demag_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const float *>(ctx.m.x),
        static_cast<const float *>(ctx.m.y),
        static_cast<const float *>(ctx.m.z),
        static_cast<const float *>(ctx.h_demag.x),
        static_cast<const float *>(ctx.h_demag.y),
        static_cast<const float *>(ctx.h_demag.z),
        ctx.volume_fraction,
        ctx.ms_field,
        ctx.reduction_scratch,
        ctx.cell_count,
        has_vf,
        coeff);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_external_energy_fp64(Context &ctx) {
    const bool has_external_profile =
        ctx.has_static_external_field_profile || ctx.has_oersted_field;
    if (!ctx.has_external_field && !has_external_profile &&
        ctx.regional_field_drive_count == 0) {
        return 0.0;
    }
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    double coeff = -MU0 * (ctx.ms_field ? 1.0 : ctx.Ms) * ctx.dx * ctx.dy * ctx.dz;
    const auto *oe_x = has_external_profile ? static_cast<const double *>(ctx.h_oe_static.x) : nullptr;
    const auto *oe_y = has_external_profile ? static_cast<const double *>(ctx.h_oe_static.y) : nullptr;
    const auto *oe_z = has_external_profile ? static_cast<const double *>(ctx.h_oe_static.z) : nullptr;
    external_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
        ctx.volume_fraction,
        ctx.ms_field,
        ctx.reduction_scratch,
        ctx.cell_count,
        has_vf,
        coeff,
        ctx.external_field[0],
        ctx.external_field[1],
        ctx.external_field[2],
        oe_x,
        oe_y,
        oe_z,
        ctx.has_static_external_field_profile ? 1.0 : oersted_field_scale(ctx, ctx.current_time),
        static_cast<const double *>(ctx.regional_field_drive_x),
        static_cast<const double *>(ctx.regional_field_drive_y),
        static_cast<const double *>(ctx.regional_field_drive_z),
        ctx.regional_field_drive_params,
        ctx.regional_field_drive_points,
        context_regional_field_drive_host_multipliers(ctx, ctx.current_time),
        ctx.regional_field_drive_count,
        ctx.cell_count,
        ctx.current_time);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_external_energy_fp32(Context &ctx) {
    const bool has_external_profile =
        ctx.has_static_external_field_profile || ctx.has_oersted_field;
    if (!ctx.has_external_field && !has_external_profile &&
        ctx.regional_field_drive_count == 0) {
        return 0.0;
    }
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    double coeff = -MU0 * (ctx.ms_field ? 1.0 : ctx.Ms) * ctx.dx * ctx.dy * ctx.dz;
    const auto *oe_x = has_external_profile ? static_cast<const float *>(ctx.h_oe_static.x) : nullptr;
    const auto *oe_y = has_external_profile ? static_cast<const float *>(ctx.h_oe_static.y) : nullptr;
    const auto *oe_z = has_external_profile ? static_cast<const float *>(ctx.h_oe_static.z) : nullptr;
    external_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const float *>(ctx.m.x),
        static_cast<const float *>(ctx.m.y),
        static_cast<const float *>(ctx.m.z),
        ctx.volume_fraction,
        ctx.ms_field,
        ctx.reduction_scratch,
        ctx.cell_count,
        has_vf,
        coeff,
        ctx.external_field[0],
        ctx.external_field[1],
        ctx.external_field[2],
        oe_x,
        oe_y,
        oe_z,
        ctx.has_static_external_field_profile ? 1.0 : oersted_field_scale(ctx, ctx.current_time),
        static_cast<const float *>(ctx.regional_field_drive_x),
        static_cast<const float *>(ctx.regional_field_drive_y),
        static_cast<const float *>(ctx.regional_field_drive_z),
        ctx.regional_field_drive_params,
        ctx.regional_field_drive_points,
        context_regional_field_drive_host_multipliers(ctx, ctx.current_time),
        ctx.regional_field_drive_count,
        ctx.cell_count,
        ctx.current_time);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_uniaxial_anisotropy_energy_fp64(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    if (!ctx.has_uniaxial_anisotropy) {
        return 0.0;
    }
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    double coeff = -1.0 * ctx.dx * ctx.dy * ctx.dz;  // Energy is -Ku1*(m.u)^2 ...
    uniaxial_anisotropy_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
        ctx.volume_fraction,
        ctx.reduction_scratch,
        ctx.cell_count,
        has_vf,
        coeff,
        ctx.Ku1,
        ctx.Ku2,
        ctx.anisU[0],
        ctx.anisU[1],
        ctx.anisU[2],
        ctx.ku1_field,
        ctx.ku2_field,
        ctx.anisotropy_axis_x,
        ctx.anisotropy_axis_y,
        ctx.anisotropy_axis_z,
        ctx.ms_field);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_uniaxial_anisotropy_energy_fp32(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    if (!ctx.has_uniaxial_anisotropy) {
        return 0.0;
    }
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    double coeff = -1.0 * ctx.dx * ctx.dy * ctx.dz;
    uniaxial_anisotropy_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const float *>(ctx.m.x),
        static_cast<const float *>(ctx.m.y),
        static_cast<const float *>(ctx.m.z),
        ctx.volume_fraction,
        ctx.reduction_scratch,
        ctx.cell_count,
        has_vf,
        coeff,
        ctx.Ku1,
        ctx.Ku2,
        ctx.anisU[0],
        ctx.anisU[1],
        ctx.anisU[2],
        ctx.ku1_field,
        ctx.ku2_field,
        nullptr,
        nullptr,
        nullptr,
        ctx.ms_field);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

// --- Magnetoelastic energy (prescribed uniform strain, B1/B2) ---
// e_mel = B1 (mx^2 e11 + my^2 e22 + mz^2 e33) + 2 B2 (mx my e12 + mx mz e13 + my mz e23)
// with tensor shear strain e_jk = (Voigt 2e_jk) / 2. The density does not
// depend on Ms; it matches the CPU reference (no m-independent offset).
template <typename Scalar>
__global__ void magnetoelastic_energy_blocks_kernel(
    const Scalar *mx, const Scalar *my, const Scalar *mz,
    const uint8_t *active_mask, const double *volume_fraction, double *block_out,
    uint64_t n, int has_active_mask, int has_volume_fraction, double cell_volume,
    DevicePrescribedMagneticEnergy prescribed, double b1, double b2,
    double e11, double e22, double e33, double e23, double e13, double e12)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double energy = 0.0;
    for (; idx < n; idx += stride) {
        if (has_active_mask && active_mask[idx] == 0) continue;
        const double phi_i = has_volume_fraction ? volume_fraction[idx] : 1.0;
        const double m1 = to_f64(mx[idx]);
        const double m2 = to_f64(my[idx]);
        const double m3 = to_f64(mz[idx]);
        const double density = prescribed.coefficients ? prescribed_mel_density(prescribed, idx, m1, m2, m3) :
            b1 * (m1 * m1 * e11 + m2 * m2 * e22 + m3 * m3 * e33) +
            2.0 * b2 * (m1 * m2 * e12 + m1 * m3 * e13 + m2 * m3 * e23);
        energy += cell_volume * phi_i * density;
    }

    shared[threadIdx.x] = energy;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            shared[threadIdx.x] += shared[threadIdx.x + offset];
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = shared[0];
    }
}

template <typename Scalar>
static double reduce_magnetoelastic_energy(Context &ctx) {
    // Count only real reductions so runs without MEL keep their counters.
    if (ctx.elasto_ws != nullptr || !ctx.has_magnetoelastic) {
        return 0.0;
    }
    ++ctx.endpoint_field_cache.energy_reduction_count;
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    magnetoelastic_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const Scalar *>(ctx.m.x),
        static_cast<const Scalar *>(ctx.m.y),
        static_cast<const Scalar *>(ctx.m.z),
        ctx.active_mask,
        ctx.volume_fraction,
        ctx.reduction_scratch,
        ctx.cell_count,
        ctx.has_active_mask ? 1 : 0,
        has_vf,
        ctx.dx * ctx.dy * ctx.dz,
        ctx.prescribed_mel, ctx.mel_b1,
        ctx.mel_b2,
        ctx.mel_strain[0], ctx.mel_strain[1], ctx.mel_strain[2],
        0.5 * ctx.mel_strain[3], 0.5 * ctx.mel_strain[4], 0.5 * ctx.mel_strain[5]);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_magnetoelastic_energy_fp64(Context &ctx) {
    return reduce_magnetoelastic_energy<double>(ctx);
}

double reduce_magnetoelastic_energy_fp32(Context &ctx) {
    return reduce_magnetoelastic_energy<float>(ctx);
}

// Fixed deformation has magnetic H/E observables without a displacement workspace.
// A scalar request copies one reduced double per native layer. Vector snapshots
// use the same local law, native layout and active mask as the field operator.
template <class Scalar>
__global__ void prescribed_mel_snapshot_kernel(DevicePrescribedMagneticEnergy form,
    const Scalar *mx, const Scalar *my, const Scalar *mz, const uint8_t *active,
    const double *ms_field, double ms, uint64_t n, unsigned field_id, double *out)
{
    for (uint64_t i = uint64_t(blockIdx.x)*blockDim.x + threadIdx.x; i < n;
         i += uint64_t(gridDim.x)*blockDim.x) {
        const bool present = !active || active[i];
        const double x=mx[i], y=my[i], z=mz[i];
        if (field_id == FULLMAG_FDM_MECH_FIELD_H_MEL) {
            double hx=0, hy=0, hz=0;
            if (present) add_prescribed_mel_field(form, i, x, y, z, ms_field ? ms_field[i] : ms, hx, hy, hz);
            out[3*i]=hx; out[3*i+1]=hy; out[3*i+2]=hz;
        } else {
            out[i]=present ? prescribed_mel_density(form, i, x, y, z) : 0.0;
        }
    }
}

__global__ void prescribed_mel_sum_kernel(const double *partial, uint64_t n, double *sum) {
    __shared__ double values[REDUCTION_BLOCK_SIZE];
    double local=0.0;
    for (uint64_t j=threadIdx.x; j<n; j+=blockDim.x) local+=partial[j];
    values[threadIdx.x]=local;
    __syncthreads();
    for (unsigned s=blockDim.x/2; s; s/=2) {
        if (threadIdx.x<s) values[threadIdx.x]+=values[threadIdx.x+s];
        __syncthreads();
    }
    if (threadIdx.x==0) *sum=values[0];
}

template <class Scalar>
static bool read_prescribed_mel_layer(Context &ctx, cudaStream_t stream, DevicePrescribedMagneticEnergy form,
    const DeviceVectorField &m, uint64_t n, const uint8_t *mask, const double *vf, const double *ms_field,
    double ms, double volume, unsigned field_id, double *out, double &energy) {
    double *scratch = ctx.prescribed_mel_scratch;
    const unsigned blocks = static_cast<unsigned>(launch_grid_for(n));
    const Scalar *x=static_cast<const Scalar *>(m.x), *y=static_cast<const Scalar *>(m.y), *z=static_cast<const Scalar *>(m.z);
    if (!scratch || !form.coefficients) return false;
    double result=0.0;
    size_t bytes=0;
    double *source;
    if (out) {
        prescribed_mel_snapshot_kernel<<<blocks,REDUCTION_BLOCK_SIZE,0,stream>>>(
            form,x,y,z,mask,ms_field,ms,n,field_id,scratch);
        bytes=n*(field_id == FULLMAG_FDM_MECH_FIELD_H_MEL ? 3 : 1)*sizeof(double);
        source=scratch;
    } else {
        magnetoelastic_energy_blocks_kernel<<<blocks,REDUCTION_BLOCK_SIZE,0,stream>>>(
            x,y,z,mask,vf,scratch,n,mask!=nullptr,vf!=nullptr,volume,form,0.,0.,0.,0.,0.,0.,0.,0.);
        source=scratch+blocks;
        prescribed_mel_sum_kernel<<<1,REDUCTION_BLOCK_SIZE,0,stream>>>(scratch,blocks,source);
    }
    auto err=cudaGetLastError();
    if (out) {
        // Full-field observation: finish the kernel, then copy through the receipt wrapper so the bytes are recorded.
        if (err==cudaSuccess) err=cudaStreamSynchronize(stream);
        if (err==cudaSuccess) err=fullmag_fdm_receipt_cuda_memcpy(ctx, out, source, bytes, cudaMemcpyDeviceToHost);
    } else {
        if (err==cudaSuccess) err=cudaMemcpyAsync(&result, source, sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (err==cudaSuccess) err=cudaStreamSynchronize(stream);
    }
    if (err!=cudaSuccess) { set_cuda_error(ctx,"read prescribed magnetoelastic observable",err); return false; }
    if (!out) {
        energy+=result;
        fullmag_fdm_note_operator_device_execution(ctx,FULLMAG_FDM_OPERATOR_REDUCTION);
        if (fullmag_fdm_solver_phase_active(*ctx.execution_receipt)) {
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);
        }
    }
    return true;
}

bool context_prescribed_mel_observables(Context &ctx, unsigned field_id, double *out, uint64_t len, double &energy) {
    const size_t components=field_id==FULLMAG_FDM_MECH_FIELD_H_MEL ? 3 : 1;
    if (out && field_id!=FULLMAG_FDM_MECH_FIELD_H_MEL && field_id!=FULLMAG_FDM_MECH_FIELD_EDEN_MEL) {
        ctx.last_error="prescribed strain exposes magnetic H_mel and eden_mel without a displacement solve";
        return false;
    }
    uint64_t cells=ctx.cell_count;
    if (ctx.has_multilayer_plan_v2) {
        cells=0;
        for (const auto &layer:ctx.multilayer_layers) cells+=layer.cell_count;
    }
    if (out && len!=components*cells) { ctx.last_error="prescribed MEL native field length mismatch"; return false; }
    const char *label="prescribed magnetoelastic observable";
    if (!context_begin_compute_stream_work(ctx,label)) return false;
    const auto stream=context_compute_stream(ctx);
    const auto read_layer=ctx.precision==FULLMAG_FDM_PRECISION_DOUBLE ?
        read_prescribed_mel_layer<double> : read_prescribed_mel_layer<float>;
    energy=0.0;
    bool ok=true;
    if (ctx.has_multilayer_plan_v2) {
        uint64_t offset=0;
        for (const auto &layer:ctx.multilayer_layers) {
            auto &g=layer.native_grid;
            ok=read_layer(ctx,stream,layer.prescribed_mel,layer.m,layer.cell_count,
                layer.has_active_mask ? layer.active_mask : nullptr,nullptr,
                ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE ? layer.ms_field : nullptr,
                layer.material.saturation_magnetisation,g.dx*g.dy*g.dz,field_id,
                out ? out+offset : nullptr,energy);
            if (!ok) break;
            offset+=components*layer.cell_count;
        }
    } else {
        ok=read_layer(ctx,stream,ctx.prescribed_mel,ctx.m,ctx.cell_count,ctx.has_active_mask ? ctx.active_mask : nullptr,
            ctx.boundary_tier>0 ? ctx.volume_fraction : nullptr,ctx.ms_field,ctx.Ms,
            ctx.dx*ctx.dy*ctx.dz,field_id,out,energy);
    }
    return context_end_compute_stream_work(ctx,label) && ok;
}

// --- Cubic anisotropy energy kernel ---
template <typename Scalar>
__global__ void cubic_anisotropy_energy_blocks_kernel(
    const Scalar *mx, const Scalar *my, const Scalar *mz,
    const double *volume_fraction, double *block_out, uint64_t n,
    int has_volume_fraction, double coeff,
    double Kc1, double Kc2, double Kc3,
    double c1x, double c1y, double c1z,
    double c2x, double c2y, double c2z,
    const double *kc1_field, const double *kc2_field, const double *kc3_field,
    const double *ms_field)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    // c3 = c1 × c2
    double c3x = c1y * c2z - c1z * c2y;
    double c3y = c1z * c2x - c1x * c2z;
    double c3z = c1x * c2y - c1y * c2x;

    double energy = 0.0;
    for (; idx < n; idx += stride) {
        if (ms_field != nullptr && ms_field[idx] <= 0.0) continue;
        const double phi_i = has_volume_fraction ? volume_fraction[idx] : 1.0;
        double kc1_val = kc1_field ? kc1_field[idx] : Kc1;
        double kc2_val = kc2_field ? kc2_field[idx] : Kc2;
        double kc3_val = kc3_field ? kc3_field[idx] : Kc3;
        double mmx = to_f64(mx[idx]), mmy = to_f64(my[idx]), mmz = to_f64(mz[idx]);
        double m1 = mmx * c1x + mmy * c1y + mmz * c1z;
        double m2 = mmx * c2x + mmy * c2y + mmz * c2z;
        double m3 = mmx * c3x + mmy * c3y + mmz * c3z;
        double m1sq = m1 * m1, m2sq = m2 * m2, m3sq = m3 * m3;
        double sigma = m1sq * m2sq + m2sq * m3sq + m1sq * m3sq;
        energy += coeff * phi_i * (kc1_val * sigma + kc2_val * m1sq * m2sq * m3sq + kc3_val * sigma * sigma);
    }

    shared[threadIdx.x] = energy;
    __syncthreads();
    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) shared[threadIdx.x] += shared[threadIdx.x + offset];
        __syncthreads();
    }
    if (threadIdx.x == 0) block_out[blockIdx.x] = shared[0];
}

// --- DMI energy kernel (interfacial + rotated interfacial + bulk) ---
template <typename Scalar>
__global__ void dmi_energy_blocks_kernel(
    const Scalar *mx, const Scalar *my, const Scalar *mz,
    double *block_out, uint64_t n, double coeff,
    int has_interfacial, int has_rotated_interfacial, int has_bulk,
    double D_int, double D_rotated_int, double D_bulk,
    CurvilinearDmiDeviceParams curvilinear_dmi,
    int nx, int ny, int nz,
    int periodic_x, int periodic_y, int periodic_z,
    double inv_2dx, double inv_2dy, double inv_2dz,
    double exchange_stiffness,
    const uint8_t *active_mask, int has_active_mask)
{
    __shared__ double shared[REDUCTION_BLOCK_SIZE];
    uint64_t gidx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double energy = 0.0;
    for (; gidx < n; gidx += stride) {
        if (has_active_mask && active_mask[gidx] == 0) continue;

        int idx = static_cast<int>(gidx);
        int iz = idx / (ny * nx);
        int rem = idx - iz * ny * nx;
        int iy = rem / nx;
        int ix = rem - iy * nx;

        int xm = pbc_neighbor_index(ix, nx, 1, idx, -1, periodic_x);
        int xp = pbc_neighbor_index(ix, nx, 1, idx, 1, periodic_x);
        int ym = pbc_neighbor_index(iy, ny, nx, idx, -1, periodic_y);
        int yp = pbc_neighbor_index(iy, ny, nx, idx, 1, periodic_y);
        int zm = pbc_neighbor_index(iz, nz, nx * ny, idx, -1, periodic_z);
        int zp = pbc_neighbor_index(iz, nz, nx * ny, idx, 1, periodic_z);

        if (has_active_mask) {
            if (active_mask[xm] == 0) xm = idx;
            if (active_mask[xp] == 0) xp = idx;
            if (active_mask[ym] == 0) ym = idx;
            if (active_mask[yp] == 0) yp = idx;
            if (active_mask[zm] == 0) zm = idx;
            if (active_mask[zp] == 0) zp = idx;
        }

        double mmx = to_f64(mx[idx]), mmy = to_f64(my[idx]), mmz = to_f64(mz[idx]);
        (void)exchange_stiffness;

        double mxm = to_f64(mx[xm]), mym = to_f64(my[xm]), mzm = to_f64(mz[xm]);
        double mxp = to_f64(mx[xp]), myp = to_f64(my[xp]), mzp = to_f64(mz[xp]);
        double mxym = to_f64(mx[ym]), myym = to_f64(my[ym]), mzym = to_f64(mz[ym]);
        double mxyP = to_f64(mx[yp]), myyP = to_f64(my[yp]), mzyP = to_f64(mz[yp]);
        (void)mym;
        (void)myp;
        (void)mxym;
        (void)mxyP;

        if (has_interfacial) {
            if (sizeof(Scalar) == sizeof(double) && curvilinear_dmi.enabled) {
                double rx = 0.0, ry = 0.0, rz = 0.0, phi_i = 1.0;
                bond_moriya_dmi_residual_fp64(
                    curvilinear_dmi,
                    gidx,
                    static_cast<uint32_t>(ix),
                    static_cast<uint32_t>(iy),
                    static_cast<uint32_t>(iz),
                    static_cast<uint32_t>(nx),
                    static_cast<uint32_t>(ny),
                    static_cast<uint32_t>(nz),
                    periodic_x, periodic_y, periodic_z,
                    2.0 * inv_2dx, 2.0 * inv_2dy, 2.0 * inv_2dz,
                    mx, my, mz,
                    active_mask, has_active_mask,
                    nullptr, 0u,
                    rx, ry, rz, phi_i);
                energy += coeff * 0.5 * (mmx * rx + mmy * ry + mmz * rz);
            } else {
                // Clamped central difference matches the exact face-based DMI energy
                // functional from fullmag-engine (dmi.rs) and energy_density_fp64.cu.
                double dmx_dx = (mxp - mxm) * inv_2dx;
                double dmy_dy = (myyP - myym) * inv_2dy;
                double dmz_dx = (mzp - mzm) * inv_2dx;
                double dmz_dy = (mzyP - mzym) * inv_2dy;
                energy += coeff * D_int * (mmz * (dmx_dx + dmy_dy) - mmx * dmz_dx - mmy * dmz_dy);
            }
        }

        if (has_rotated_interfacial) {
            const double sx = 2.0 * coeff * inv_2dx;
            const double sy = 2.0 * coeff * inv_2dy;
            if ((periodic_x || ix + 1 < nx) &&
                (!has_active_mask || active_mask[xp] != 0)) {
                const double right_x = to_f64(mx[xp]);
                const double right_z = to_f64(mz[xp]);
                energy += D_rotated_int * sx *
                    (0.5 * (mmz + right_z) * (right_x - mmx) -
                     0.5 * (mmx + right_x) * (right_z - mmz));
            }
            if ((periodic_y || iy + 1 < ny) &&
                (!has_active_mask || active_mask[yp] != 0)) {
                const double right_x = to_f64(mx[yp]);
                const double right_y = to_f64(my[yp]);
                energy += D_rotated_int * sy *
                    (0.5 * (mmx + right_x) * (right_y - mmy) -
                     0.5 * (mmy + right_y) * (right_x - mmx));
            }
        }

        if (has_bulk) {
            // E_bulk = D * m · (curl m) * V
            double dmz_dy = (to_f64(mz[yp]) - to_f64(mz[ym])) * inv_2dy;
            double dmy_dz = (to_f64(my[zp]) - to_f64(my[zm])) * inv_2dz;
            double dmx_dz = (to_f64(mx[zp]) - to_f64(mx[zm])) * inv_2dz;
            double dmz_dx = (to_f64(mz[xp]) - to_f64(mz[xm])) * inv_2dx;
            double dmy_dx = (to_f64(my[xp]) - to_f64(my[xm])) * inv_2dx;
            double dmx_dy = (to_f64(mx[yp]) - to_f64(mx[ym])) * inv_2dy;
            double curl_x = dmz_dy - dmy_dz;
            double curl_y = dmx_dz - dmz_dx;
            double curl_z = dmy_dx - dmx_dy;
            energy += coeff * D_bulk * (mmx * curl_x + mmy * curl_y + mmz * curl_z);
        }
    }

    shared[threadIdx.x] = energy;
    __syncthreads();
    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) shared[threadIdx.x] += shared[threadIdx.x + offset];
        __syncthreads();
    }
    if (threadIdx.x == 0) block_out[blockIdx.x] = shared[0];
}

double reduce_cubic_anisotropy_energy_fp64(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    if (!ctx.has_cubic_anisotropy) return 0.0;
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    double coeff = ctx.dx * ctx.dy * ctx.dz;
    cubic_anisotropy_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
        ctx.volume_fraction, ctx.reduction_scratch, ctx.cell_count, has_vf, coeff,
        ctx.Kc1, ctx.Kc2, ctx.Kc3,
        ctx.cubic_axis1[0], ctx.cubic_axis1[1], ctx.cubic_axis1[2],
        ctx.cubic_axis2[0], ctx.cubic_axis2[1], ctx.cubic_axis2[2],
        ctx.kc1_field, ctx.kc2_field, ctx.kc3_field, ctx.ms_field);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_cubic_anisotropy_energy_fp32(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    if (!ctx.has_cubic_anisotropy) return 0.0;
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    double coeff = ctx.dx * ctx.dy * ctx.dz;
    cubic_anisotropy_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const float *>(ctx.m.x),
        static_cast<const float *>(ctx.m.y),
        static_cast<const float *>(ctx.m.z),
        ctx.volume_fraction, ctx.reduction_scratch, ctx.cell_count, has_vf, coeff,
        ctx.Kc1, ctx.Kc2, ctx.Kc3,
        ctx.cubic_axis1[0], ctx.cubic_axis1[1], ctx.cubic_axis1[2],
        ctx.cubic_axis2[0], ctx.cubic_axis2[1], ctx.cubic_axis2[2],
        ctx.kc1_field, ctx.kc2_field, ctx.kc3_field, ctx.ms_field);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_dmi_energy_fp64(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    if (!ctx.has_interfacial_dmi && !ctx.has_rotated_interfacial_dmi &&
        !ctx.has_bulk_dmi) return 0.0;
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    double coeff = ctx.dx * ctx.dy * ctx.dz;
    dmi_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const double *>(ctx.m.x),
        static_cast<const double *>(ctx.m.y),
        static_cast<const double *>(ctx.m.z),
        ctx.reduction_scratch, ctx.cell_count, coeff,
        ctx.has_interfacial_dmi ? 1 : 0,
        ctx.has_rotated_interfacial_dmi ? 1 : 0,
        ctx.has_bulk_dmi ? 1 : 0,
        ctx.D_interfacial, ctx.D_rotated_interfacial, ctx.D_bulk,
        make_single_grid_curvilinear_dmi_params(ctx),
        static_cast<int>(ctx.nx), static_cast<int>(ctx.ny), static_cast<int>(ctx.nz),
        ctx.periodic_x ? 1 : 0, ctx.periodic_y ? 1 : 0, ctx.periodic_z ? 1 : 0,
        0.5 / ctx.dx, 0.5 / ctx.dy, 0.5 / ctx.dz,
        ctx.A,
        ctx.active_mask, ctx.has_active_mask ? 1 : 0);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

double reduce_dmi_energy_fp32(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    if (!ctx.has_interfacial_dmi && !ctx.has_rotated_interfacial_dmi &&
        !ctx.has_bulk_dmi) return 0.0;
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    double coeff = ctx.dx * ctx.dy * ctx.dz;
    dmi_energy_blocks_kernel<<<static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE>>>(
        static_cast<const float *>(ctx.m.x),
        static_cast<const float *>(ctx.m.y),
        static_cast<const float *>(ctx.m.z),
        ctx.reduction_scratch, ctx.cell_count, coeff,
        ctx.has_interfacial_dmi ? 1 : 0,
        ctx.has_rotated_interfacial_dmi ? 1 : 0,
        ctx.has_bulk_dmi ? 1 : 0,
        ctx.D_interfacial, ctx.D_rotated_interfacial, ctx.D_bulk,
        make_disabled_curvilinear_dmi_params(),
        static_cast<int>(ctx.nx), static_cast<int>(ctx.ny), static_cast<int>(ctx.nz),
        ctx.periodic_x ? 1 : 0, ctx.periodic_y ? 1 : 0, ctx.periodic_z ? 1 : 0,
        0.5 / ctx.dx, 0.5 / ctx.dy, 0.5 / ctx.dz,
        ctx.A,
        ctx.active_mask, ctx.has_active_mask ? 1 : 0);
    return finalize_sum_reduction(ctx, ctx.reduction_scratch, blocks);
}

// ── Moment-weighted average magnetization (<mx>, <my>, <mz>) on GPU ──
// Matches crates/fullmag-runner/src/scalar_metrics.rs:moment_weighted_average_magnetization.

template <typename Scalar>
__global__ void average_m_blocks_kernel(
    const Scalar * __restrict__ mx,
    const Scalar * __restrict__ my,
    const Scalar * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ ms_field,
    double * __restrict__ block_out,
    uint64_t n,
    uint64_t out_stride,
    int has_active_mask)
{
    __shared__ double shared[4][REDUCTION_BLOCK_SIZE];
    uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;

    double sx = 0.0;
    double sy = 0.0;
    double sz = 0.0;
    double sw = 0.0;
    for (; idx < n; idx += stride) {
        if (has_active_mask && active_mask[idx] == 0) {
            continue;
        }
        const double vx = to_f64(mx[idx]);
        const double vy = to_f64(my[idx]);
        const double vz = to_f64(mz[idx]);
        if (!isfinite(vx) || !isfinite(vy) || !isfinite(vz)) {
            continue;
        }
        if (ms_field != nullptr) {
            const double w = ms_field[idx];
            if (!isfinite(w) || w <= 0.0) {
                continue;
            }
            sx += w * vx;
            sy += w * vy;
            sz += w * vz;
            sw += w;
        } else {
            sx += vx;
            sy += vy;
            sz += vz;
            sw += 1.0;
        }
    }

    shared[0][threadIdx.x] = sx;
    shared[1][threadIdx.x] = sy;
    shared[2][threadIdx.x] = sz;
    shared[3][threadIdx.x] = sw;
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            for (int c = 0; c < 4; ++c) {
                shared[c][threadIdx.x] += shared[c][threadIdx.x + offset];
            }
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        for (int c = 0; c < 4; ++c) {
            block_out[c * out_stride + blockIdx.x] = shared[c][0];
        }
    }
}

__global__ void reduce_sum_quad_blocks_kernel(
    const double * __restrict__ input,
    double * __restrict__ output,
    uint64_t n,
    uint64_t in_stride,
    uint64_t out_stride)
{
    __shared__ double shared[4][REDUCTION_BLOCK_SIZE];
    const uint64_t global =
        static_cast<uint64_t>(blockIdx.x) * blockDim.x * 2ULL + threadIdx.x;
    const uint64_t other = global + blockDim.x;

    for (int c = 0; c < 4; ++c) {
        const double *channel = input + c * in_stride;
        double sum = 0.0;
        if (global < n) sum += channel[global];
        if (other < n) sum += channel[other];
        shared[c][threadIdx.x] = sum;
    }
    __syncthreads();

    for (int offset = blockDim.x / 2; offset > 0; offset >>= 1) {
        if (threadIdx.x < offset) {
            for (int c = 0; c < 4; ++c) {
                shared[c][threadIdx.x] += shared[c][threadIdx.x + offset];
            }
        }
        __syncthreads();
    }

    if (threadIdx.x == 0) {
        for (int c = 0; c < 4; ++c) {
            output[c * out_stride + blockIdx.x] = shared[c][0];
        }
    }
}

template <typename Scalar>
static bool reduce_average_m_impl(Context &ctx, double out_avg_m[3]) {
    if (out_avg_m == nullptr) return false;
    out_avg_m[0] = 0.0;
    out_avg_m[1] = 0.0;
    out_avg_m[2] = 0.0;
    if (ctx.cell_count == 0) return true;
    if (ctx.reduction_scratch == nullptr || ctx.reduction_scratch_aux == nullptr ||
        ctx.reduction_scratch_len < 4 || ctx.reduction_scratch_aux_len < 4) {
        ctx.last_error = "average_m reduction scratch unavailable";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, "reduce_average_m")) {
        return false;
    }
    cudaStream_t stream = context_compute_stream(ctx);
    const uint64_t max_blocks = ctx.reduction_scratch_len / 4ULL;
    uint64_t blocks = launch_grid_for(ctx.cell_count);
    if (blocks > max_blocks) blocks = max_blocks;
    if (blocks == 0) blocks = 1;

    average_m_blocks_kernel<Scalar><<<
        static_cast<unsigned int>(blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
        static_cast<const Scalar *>(ctx.m.x),
        static_cast<const Scalar *>(ctx.m.y),
        static_cast<const Scalar *>(ctx.m.z),
        ctx.active_mask,
        ctx.ms_field,
        ctx.reduction_scratch,
        ctx.cell_count,
        blocks,
        ctx.has_active_mask ? 1 : 0);

    double *src = ctx.reduction_scratch;
    double *dst = ctx.reduction_scratch_aux;
    uint64_t current = blocks;
    uint64_t src_stride = blocks;
    while (current > 1) {
        const uint64_t next_blocks =
            (current + REDUCTION_BLOCK_SIZE * 2ULL - 1ULL) /
            (REDUCTION_BLOCK_SIZE * 2ULL);
        reduce_sum_quad_blocks_kernel<<<
            static_cast<unsigned int>(next_blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
            src, dst, current, src_stride, next_blocks);
        current = next_blocks;
        src_stride = next_blocks;
        double *tmp = src;
        src = dst;
        dst = tmp;
    }

    double host_sums[4] = {0.0, 0.0, 0.0, 0.0};
    auto &staging = pinned_reduction_staging();
    double *pinned = staging.acquire();
    double *dst_host = pinned != nullptr ? pinned : host_sums;
    cudaError_t err = cudaMemcpyAsync(
        dst_host, src, sizeof(host_sums), cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess && pinned != nullptr) {
        (void)cudaGetLastError();
        staging.invalidate();
        pinned = nullptr;
        err = cudaMemcpyAsync(
            host_sums, src, sizeof(host_sums), cudaMemcpyDeviceToHost, stream);
    }
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err == cudaSuccess && pinned != nullptr) {
        std::memcpy(host_sums, pinned, sizeof(host_sums));
    }
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpyAsync(reduce_average_m)", err);
        context_end_compute_stream_work(ctx, "reduce_average_m");
        return false;
    }
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_REDUCTION);
    if (fullmag_fdm_solver_phase_active(*ctx.execution_receipt)) {
        fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(host_sums));
        fullmag_fdm_record_control_scalar_host_sync(ctx);
    }
    if (!context_end_compute_stream_work(ctx, "reduce_average_m")) {
        return false;
    }
    if (host_sums[3] > 0.0) {
        out_avg_m[0] = host_sums[0] / host_sums[3];
        out_avg_m[1] = host_sums[1] / host_sums[3];
        out_avg_m[2] = host_sums[2] / host_sums[3];
    }
    return true;
}

bool reduce_average_m_fp64(Context &ctx, double out_avg_m[3]) {
    return reduce_average_m_impl<double>(ctx, out_avg_m);
}

bool reduce_average_m_fp32(Context &ctx, double out_avg_m[3]) {
    return reduce_average_m_impl<float>(ctx, out_avg_m);
}

// ── Batched multi-scalar step stats reduction (1 D2H + 1 sync per snapshot) ──

static void finalize_sum_into_slot(
    double *scratch,
    double *slots_and_tmp,
    size_t slot_index,
    uint64_t blocks,
    cudaStream_t stream)
{
    if (blocks <= 1) {
        return;
    }
    if (blocks <= REDUCTION_BLOCK_SIZE * 2ULL) {
        reduce_sum_blocks_kernel<<<1U, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            scratch, slots_and_tmp + slot_index, blocks);
        return;
    }
    const uint64_t second_pass_blocks =
        (blocks + REDUCTION_BLOCK_SIZE * 2ULL - 1ULL) / (REDUCTION_BLOCK_SIZE * 2ULL);
    reduce_sum_blocks_kernel<<<static_cast<unsigned int>(second_pass_blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
        scratch, slots_and_tmp + kStepStatsScalarCount, blocks);
    reduce_sum_blocks_kernel<<<1U, REDUCTION_BLOCK_SIZE, 0, stream>>>(
        slots_and_tmp + kStepStatsScalarCount, slots_and_tmp + slot_index, second_pass_blocks);
}

static void finalize_max_into_slot(
    double *scratch,
    double *slots_and_tmp,
    size_t slot_index,
    uint64_t blocks,
    cudaStream_t stream)
{
    if (blocks <= 1) {
        return;
    }
    if (blocks <= REDUCTION_BLOCK_SIZE * 2ULL) {
        reduce_max_blocks_kernel<<<1U, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            scratch, slots_and_tmp + slot_index, blocks);
        return;
    }
    const uint64_t second_pass_blocks =
        (blocks + REDUCTION_BLOCK_SIZE * 2ULL - 1ULL) / (REDUCTION_BLOCK_SIZE * 2ULL);
    reduce_max_blocks_kernel<<<static_cast<unsigned int>(second_pass_blocks), REDUCTION_BLOCK_SIZE, 0, stream>>>(
        scratch, slots_and_tmp + kStepStatsScalarCount, blocks);
    reduce_max_blocks_kernel<<<1U, REDUCTION_BLOCK_SIZE, 0, stream>>>(
        slots_and_tmp + kStepStatsScalarCount, slots_and_tmp + slot_index, second_pass_blocks);
}

template <typename Scalar>
static void reduce_step_stats_impl(
    Context &ctx,
    double dt,
    const DeviceVectorField &rhs_field,
    fullmag_fdm_step_stats *stats)
{
    if (stats == nullptr) {
        return;
    }

    const bool can_batch =
        ctx.cell_count > 0 &&
        ctx.compute_stream != nullptr &&
        ctx.compute_ready_event != nullptr &&
        ctx.compute_done_event != nullptr &&
        ctx.reduction_scratch != nullptr &&
        ctx.reduction_scratch_aux != nullptr &&
        ctx.reduction_scratch_aux_len >= kStepStatsMinScratchLen;

    if (!can_batch) {
        double e_ex = 0.0;
        if (ctx.enable_exchange) {
            ++ctx.endpoint_field_cache.energy_reduction_count;
            e_ex = reduce_exchange_energy_dispatch<Scalar>(ctx);
        }
        ++ctx.endpoint_field_cache.energy_reduction_count;
        const double e_demag = std::is_same<Scalar, double>::value
            ? reduce_demag_energy_fp64(ctx)
            : reduce_demag_energy_fp32(ctx);
        ++ctx.endpoint_field_cache.energy_reduction_count;
        const double e_ext = std::is_same<Scalar, double>::value
            ? reduce_external_energy_fp64(ctx)
            : reduce_external_energy_fp32(ctx);
        const double e_aniso = std::is_same<Scalar, double>::value
            ? reduce_uniaxial_anisotropy_energy_fp64(ctx)
            : reduce_uniaxial_anisotropy_energy_fp32(ctx);
        const double e_cubic = std::is_same<Scalar, double>::value
            ? reduce_cubic_anisotropy_energy_fp64(ctx)
            : reduce_cubic_anisotropy_energy_fp32(ctx);
        const double e_dmi = std::is_same<Scalar, double>::value
            ? reduce_dmi_energy_fp64(ctx)
            : reduce_dmi_energy_fp32(ctx);
        const double e_mel = reduce_magnetoelastic_energy<Scalar>(ctx);
        const double max_h_eff = std::is_same<Scalar, double>::value
            ? reduce_max_norm_fp64(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count)
            : reduce_max_norm_fp32(ctx, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
        const double max_h_demag = ctx.enable_demag
            ? (std::is_same<Scalar, double>::value
                ? reduce_max_norm_fp64(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count)
                : reduce_max_norm_fp32(ctx, ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z, ctx.cell_count))
            : 0.0;
        const double max_torque = std::is_same<Scalar, double>::value
            ? reduce_max_cross_norm_fp64(
                ctx, ctx.m.x, ctx.m.y, ctx.m.z, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count)
            : reduce_max_cross_norm_fp32(
                ctx, ctx.m.x, ctx.m.y, ctx.m.z, ctx.work.x, ctx.work.y, ctx.work.z, ctx.cell_count);
        const double max_dm_dt = std::is_same<Scalar, double>::value
            ? reduce_max_norm_fp64(ctx, rhs_field.x, rhs_field.y, rhs_field.z, ctx.cell_count)
            : reduce_max_norm_fp32(ctx, rhs_field.x, rhs_field.y, rhs_field.z, ctx.cell_count);

        stats->step = ctx.pending_step_count;
        stats->time_seconds = ctx.pending_time;
        stats->dt_seconds = dt;
        stats->exchange_energy_joules = e_ex;
        stats->demag_energy_joules = e_demag;
        stats->external_energy_joules = e_ext;
        stats->anisotropy_energy_joules = e_aniso;
        stats->cubic_energy_joules = e_cubic;
        stats->dmi_energy_joules = e_dmi;
        stats->total_energy_joules = e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel;
        stats->max_effective_field_amplitude = max_h_eff;
        stats->max_demag_field_amplitude = max_h_demag;
        stats->max_rhs_amplitude = max_dm_dt;
        stats->max_torque_Apm = max_torque;
        return;
    }

    if (!context_begin_compute_stream_work(ctx, "reduce_step_stats")) {
        return;
    }

    // Preserve exact endpoint_field_cache energy reduction accounting.
    if (ctx.enable_exchange) {
        ++ctx.endpoint_field_cache.energy_reduction_count;
    }
    ctx.endpoint_field_cache.energy_reduction_count += 5; // demag, ext, uniaxial, cubic, dmi
    if (ctx.has_magnetoelastic) {
        ++ctx.endpoint_field_cache.energy_reduction_count;
    }
    cudaStream_t stream = context_compute_stream(ctx);
    const uint64_t blocks = launch_grid_for(ctx.cell_count);
    const unsigned int grid_blocks = static_cast<unsigned int>(blocks);
    double *scratch = ctx.reduction_scratch;
    double *slots = ctx.reduction_scratch_aux;
    const double cell_volume = ctx.dx * ctx.dy * ctx.dz;
    const int has_vf = (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;

    bool active[kStepStatsScalarCount] = {};
    auto block_target = [&](size_t slot_index) -> double * {
        return blocks == 1 ? (slots + slot_index) : scratch;
    };

    // Slot 0: exchange energy
    if (ctx.enable_exchange) {
        active[0] = true;
        double *out = block_target(0);
        if (ctx.boundary_tier >= 2 && ctx.delta_xp != nullptr) {
            exchange_energy_t1_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(ctx.m.x),
                static_cast<const Scalar *>(ctx.m.y),
                static_cast<const Scalar *>(ctx.m.z),
                ctx.active_mask,
                ctx.volume_fraction,
                ctx.delta_xp, ctx.delta_xm,
                ctx.delta_yp, ctx.delta_ym,
                ctx.delta_zp, ctx.delta_zm,
                ctx.exchange_face_xp, ctx.exchange_face_yp, ctx.exchange_face_zp,
                out,
                static_cast<int>(ctx.nx),
                static_cast<int>(ctx.ny),
                static_cast<int>(ctx.nz),
                ctx.has_active_mask ? 1 : 0,
                ctx.A,
                cell_volume,
                ctx.dx, ctx.dy, ctx.dz,
                ctx.delta_min,
                ctx.phi_floor);
        } else if (ctx.has_vdw_exchange) {
            const double *nx_ptr = ctx.vdw_normal_x;
            const double *ny_ptr = ctx.vdw_normal_y;
            const double *nz_ptr = ctx.vdw_normal_z;
            double unx = ctx.vdw_uniform_normal[0];
            double uny = ctx.vdw_uniform_normal[1];
            double unz = ctx.vdw_uniform_normal[2];
            if (nx_ptr == nullptr && !ctx.vdw_has_uniform_normal) {
                if (ctx.anisotropy_axis_x != nullptr) {
                    nx_ptr = ctx.anisotropy_axis_x;
                    ny_ptr = ctx.anisotropy_axis_y;
                    nz_ptr = ctx.anisotropy_axis_z;
                } else if (ctx.has_curvilinear_dmi) {
                    unx = ctx.dmi_interface_normal[0];
                    uny = ctx.dmi_interface_normal[1];
                    unz = ctx.dmi_interface_normal[2];
                } else if (ctx.has_uniaxial_anisotropy) {
                    const double nrm = std::sqrt(
                        ctx.anisU[0] * ctx.anisU[0] +
                        ctx.anisU[1] * ctx.anisU[1] +
                        ctx.anisU[2] * ctx.anisU[2]);
                    if (nrm > 1e-12) {
                        unx = ctx.anisU[0] / nrm;
                        uny = ctx.anisU[1] / nrm;
                        unz = ctx.anisU[2] / nrm;
                    }
                }
            }
            vdw_exchange_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(ctx.m.x),
                static_cast<const Scalar *>(ctx.m.y),
                static_cast<const Scalar *>(ctx.m.z),
                ctx.active_mask,
                ctx.vdw_a_par_field,
                ctx.vdw_a_perp_field,
                nx_ptr, ny_ptr, nz_ptr,
                out,
                static_cast<int>(ctx.nx),
                static_cast<int>(ctx.ny),
                static_cast<int>(ctx.nz),
                ctx.has_active_mask ? 1 : 0,
                ctx.A,
                ctx.vdw_has_a_perp_scalar ? 1 : 0,
                ctx.vdw_a_perp_scalar,
                unx, uny, unz,
                ctx.dx, ctx.dy, ctx.dz,
                cell_volume,
                ctx.periodic_x ? 1 : 0,
                ctx.periodic_y ? 1 : 0,
                ctx.periodic_z ? 1 : 0);
        } else if (ctx.boundary_tier >= 1 && ctx.face_link_xp != nullptr) {
            exchange_energy_t0_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(ctx.m.x),
                static_cast<const Scalar *>(ctx.m.y),
                static_cast<const Scalar *>(ctx.m.z),
                ctx.active_mask,
                ctx.volume_fraction,
                ctx.face_link_xp, ctx.face_link_xm,
                ctx.face_link_yp, ctx.face_link_ym,
                ctx.face_link_zp, ctx.face_link_zm,
                ctx.exchange_face_xp, ctx.exchange_face_yp, ctx.exchange_face_zp,
                out,
                static_cast<int>(ctx.nx),
                static_cast<int>(ctx.ny),
                static_cast<int>(ctx.nz),
                ctx.has_active_mask ? 1 : 0,
                ctx.A,
                cell_volume,
                ctx.phi_floor,
                1.0 / (ctx.dx * ctx.dx),
                1.0 / (ctx.dy * ctx.dy),
                1.0 / (ctx.dz * ctx.dz),
                ctx.periodic_x ? 1 : 0,
                ctx.periodic_y ? 1 : 0,
                ctx.periodic_z ? 1 : 0);
        } else {
            exchange_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
                static_cast<const Scalar *>(ctx.m.x),
                static_cast<const Scalar *>(ctx.m.y),
                static_cast<const Scalar *>(ctx.m.z),
                ctx.active_mask,
                ctx.exchange_face_xp,
                ctx.exchange_face_yp,
                ctx.exchange_face_zp,
                ctx.volume_fraction,
                out,
                static_cast<int>(ctx.nx),
                static_cast<int>(ctx.ny),
                static_cast<int>(ctx.nz),
                ctx.has_active_mask ? 1 : 0,
                ctx.has_exchange_faces ? 1 : 0,
                has_vf,
                ctx.A * cell_volume,
                cell_volume,
                1.0 / (ctx.dx * ctx.dx),
                1.0 / (ctx.dy * ctx.dy),
                1.0 / (ctx.dz * ctx.dz),
                ctx.periodic_x ? 1 : 0,
                ctx.periodic_y ? 1 : 0,
                ctx.periodic_z ? 1 : 0);
        }
        finalize_sum_into_slot(scratch, slots, 0, blocks, stream);
    }

    // Slot 1: demag energy
    if (ctx.enable_demag) {
        active[1] = true;
        const double coeff = -0.5 * MU0 * (ctx.ms_field ? 1.0 : ctx.Ms) * cell_volume;
        demag_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            static_cast<const Scalar *>(ctx.h_demag.x),
            static_cast<const Scalar *>(ctx.h_demag.y),
            static_cast<const Scalar *>(ctx.h_demag.z),
            ctx.volume_fraction,
            ctx.ms_field,
            block_target(1),
            ctx.cell_count,
            has_vf,
            coeff);
        finalize_sum_into_slot(scratch, slots, 1, blocks, stream);
    }

    // Slot 2: external / oersted / regional drive energy
    const bool has_external_profile =
        ctx.has_static_external_field_profile || ctx.has_oersted_field;
    if (ctx.has_external_field || has_external_profile ||
        ctx.regional_field_drive_count != 0) {
        active[2] = true;
        const double coeff = -MU0 * (ctx.ms_field ? 1.0 : ctx.Ms) * cell_volume;
        const auto *oe_x = has_external_profile ? static_cast<const Scalar *>(ctx.h_oe_static.x) : nullptr;
        const auto *oe_y = has_external_profile ? static_cast<const Scalar *>(ctx.h_oe_static.y) : nullptr;
        const auto *oe_z = has_external_profile ? static_cast<const Scalar *>(ctx.h_oe_static.z) : nullptr;
        external_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.volume_fraction,
            ctx.ms_field,
            block_target(2),
            ctx.cell_count,
            has_vf,
            coeff,
            ctx.external_field[0],
            ctx.external_field[1],
            ctx.external_field[2],
            oe_x,
            oe_y,
            oe_z,
            ctx.has_static_external_field_profile ? 1.0 : oersted_field_scale(ctx, ctx.current_time),
            static_cast<const Scalar *>(ctx.regional_field_drive_x),
            static_cast<const Scalar *>(ctx.regional_field_drive_y),
            static_cast<const Scalar *>(ctx.regional_field_drive_z),
            ctx.regional_field_drive_params,
            ctx.regional_field_drive_points,
            context_regional_field_drive_host_multipliers(ctx, ctx.current_time),
            ctx.regional_field_drive_count,
            ctx.cell_count,
            ctx.current_time);
        finalize_sum_into_slot(scratch, slots, 2, blocks, stream);
    }

    // Slot 3: uniaxial anisotropy energy
    if (ctx.has_uniaxial_anisotropy) {
        active[3] = true;
        uniaxial_anisotropy_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.volume_fraction,
            block_target(3),
            ctx.cell_count,
            has_vf,
            -cell_volume,
            ctx.Ku1,
            ctx.Ku2,
            ctx.anisU[0],
            ctx.anisU[1],
            ctx.anisU[2],
            ctx.ku1_field,
            ctx.ku2_field,
            sizeof(Scalar) == sizeof(double) ? ctx.anisotropy_axis_x : nullptr,
            sizeof(Scalar) == sizeof(double) ? ctx.anisotropy_axis_y : nullptr,
            sizeof(Scalar) == sizeof(double) ? ctx.anisotropy_axis_z : nullptr,
            ctx.ms_field);
        finalize_sum_into_slot(scratch, slots, 3, blocks, stream);
    }

    // Slot 4: cubic anisotropy energy
    if (ctx.has_cubic_anisotropy) {
        active[4] = true;
        cubic_anisotropy_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.volume_fraction,
            block_target(4),
            ctx.cell_count,
            has_vf,
            cell_volume,
            ctx.Kc1, ctx.Kc2, ctx.Kc3,
            ctx.cubic_axis1[0], ctx.cubic_axis1[1], ctx.cubic_axis1[2],
            ctx.cubic_axis2[0], ctx.cubic_axis2[1], ctx.cubic_axis2[2],
            ctx.kc1_field, ctx.kc2_field, ctx.kc3_field,
            ctx.ms_field);
        finalize_sum_into_slot(scratch, slots, 4, blocks, stream);
    }

    // Slot 5: DMI energy
    if (ctx.has_interfacial_dmi || ctx.has_rotated_interfacial_dmi || ctx.has_bulk_dmi) {
        active[5] = true;
        dmi_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            block_target(5),
            ctx.cell_count,
            cell_volume,
            ctx.has_interfacial_dmi ? 1 : 0,
            ctx.has_rotated_interfacial_dmi ? 1 : 0,
            ctx.has_bulk_dmi ? 1 : 0,
            ctx.D_interfacial, ctx.D_rotated_interfacial, ctx.D_bulk,
            sizeof(Scalar) == sizeof(double)
                ? make_single_grid_curvilinear_dmi_params(ctx)
                : make_disabled_curvilinear_dmi_params(),
            static_cast<int>(ctx.nx), static_cast<int>(ctx.ny), static_cast<int>(ctx.nz),
            ctx.periodic_x ? 1 : 0, ctx.periodic_y ? 1 : 0, ctx.periodic_z ? 1 : 0,
            0.5 / ctx.dx, 0.5 / ctx.dy, 0.5 / ctx.dz,
            ctx.A,
            ctx.active_mask, ctx.has_active_mask ? 1 : 0);
        finalize_sum_into_slot(scratch, slots, 5, blocks, stream);
    }

    // Slot 6: magnetoelastic energy
    if (ctx.has_magnetoelastic) {
        active[6] = true;
        magnetoelastic_energy_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(ctx.m.x),
            static_cast<const Scalar *>(ctx.m.y),
            static_cast<const Scalar *>(ctx.m.z),
            ctx.active_mask,
            ctx.volume_fraction,
            block_target(6),
            ctx.cell_count,
            ctx.has_active_mask ? 1 : 0,
            has_vf,
            cell_volume,
            ctx.prescribed_mel, ctx.mel_b1,
            ctx.mel_b2,
            ctx.mel_strain[0], ctx.mel_strain[1], ctx.mel_strain[2],
            0.5 * ctx.mel_strain[3], 0.5 * ctx.mel_strain[4], 0.5 * ctx.mel_strain[5]);
        finalize_sum_into_slot(scratch, slots, 6, blocks, stream);
    }

    // Slot 7: max |H_eff|^2
    active[7] = true;
    vector_max_norm_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
        static_cast<const Scalar *>(ctx.work.x),
        static_cast<const Scalar *>(ctx.work.y),
        static_cast<const Scalar *>(ctx.work.z),
        block_target(7),
        ctx.cell_count);
    finalize_max_into_slot(scratch, slots, 7, blocks, stream);

    // Slot 8: max |H_demag|^2
    if (ctx.enable_demag) {
        active[8] = true;
        vector_max_norm_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(ctx.h_demag.x),
            static_cast<const Scalar *>(ctx.h_demag.y),
            static_cast<const Scalar *>(ctx.h_demag.z),
            block_target(8),
            ctx.cell_count);
        finalize_max_into_slot(scratch, slots, 8, blocks, stream);
    }

    // Slot 9: max |m x H_eff|^2
    active[9] = true;
    cross_max_norm_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
        static_cast<const Scalar *>(ctx.m.x),
        static_cast<const Scalar *>(ctx.m.y),
        static_cast<const Scalar *>(ctx.m.z),
        static_cast<const Scalar *>(ctx.work.x),
        static_cast<const Scalar *>(ctx.work.y),
        static_cast<const Scalar *>(ctx.work.z),
        ctx.active_mask,
        ctx.frozen_mask,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_frozen_mask ? 1 : 0,
        block_target(9),
        ctx.cell_count);
    finalize_max_into_slot(scratch, slots, 9, blocks, stream);

    // Slot 10: max |dm/dt|^2
    active[10] = true;
    vector_max_norm_blocks_kernel<<<grid_blocks, REDUCTION_BLOCK_SIZE, 0, stream>>>(
        static_cast<const Scalar *>(rhs_field.x),
        static_cast<const Scalar *>(rhs_field.y),
        static_cast<const Scalar *>(rhs_field.z),
        block_target(10),
        ctx.cell_count);
    finalize_max_into_slot(scratch, slots, 10, blocks, stream);

    double host_scalars[kStepStatsScalarCount] = {};
    constexpr size_t copy_bytes = kStepStatsScalarCount * sizeof(double);
    auto &staging = pinned_reduction_staging();
    double *pinned = staging.acquire();
    double *dst_host = pinned != nullptr ? pinned : host_scalars;
    cudaError_t err = cudaMemcpyAsync(dst_host, slots, copy_bytes, cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess && pinned != nullptr) {
        (void)cudaGetLastError();
        staging.invalidate();
        pinned = nullptr;
        err = cudaMemcpyAsync(host_scalars, slots, copy_bytes, cudaMemcpyDeviceToHost, stream);
    }
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err == cudaSuccess && pinned != nullptr) {
        std::memcpy(host_scalars, pinned, copy_bytes);
    }
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "reduce_step_stats", err);
        context_end_compute_stream_work(ctx, "reduce_step_stats");
        return;
    }
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_REDUCTION);
    if (fullmag_fdm_solver_phase_active(*ctx.execution_receipt)) {
        fullmag_fdm_record_control_scalar_d2h(ctx, copy_bytes);
        fullmag_fdm_record_control_scalar_host_sync(ctx);
    }
    context_end_compute_stream_work(ctx, "reduce_step_stats");

    const double e_ex = active[0] ? host_scalars[0] : 0.0;
    const double e_demag = active[1] ? host_scalars[1] : 0.0;
    const double e_ext = active[2] ? host_scalars[2] : 0.0;
    const double e_aniso = active[3] ? host_scalars[3] : 0.0;
    const double e_cubic = active[4] ? host_scalars[4] : 0.0;
    const double e_dmi = active[5] ? host_scalars[5] : 0.0;
    const double e_mel = active[6] ? host_scalars[6] : 0.0;

    stats->step = ctx.pending_step_count;
    stats->time_seconds = ctx.pending_time;
    stats->dt_seconds = dt;
    stats->exchange_energy_joules = e_ex;
    stats->demag_energy_joules = e_demag;
    stats->external_energy_joules = e_ext;
    stats->anisotropy_energy_joules = e_aniso;
    stats->cubic_energy_joules = e_cubic;
    stats->dmi_energy_joules = e_dmi;
    stats->total_energy_joules = e_ex + e_demag + e_ext + e_aniso + e_cubic + e_dmi + e_mel;
    stats->max_effective_field_amplitude = std::sqrt(host_scalars[7]);
    stats->max_demag_field_amplitude = active[8] ? std::sqrt(host_scalars[8]) : 0.0;
    stats->max_torque_Apm = std::sqrt(host_scalars[9]);
    stats->max_rhs_amplitude = std::sqrt(host_scalars[10]);
}

void reduce_step_stats_fp64(
    Context &ctx,
    double dt,
    const DeviceVectorField &rhs_field,
    fullmag_fdm_step_stats *stats)
{
    reduce_step_stats_impl<double>(ctx, dt, rhs_field, stats);
}

void reduce_step_stats_fp32(
    Context &ctx,
    double dt,
    const DeviceVectorField &rhs_field,
    fullmag_fdm_step_stats *stats)
{
    reduce_step_stats_impl<float>(ctx, dt, rhs_field, stats);
}

} // namespace fdm
} // namespace fullmag
