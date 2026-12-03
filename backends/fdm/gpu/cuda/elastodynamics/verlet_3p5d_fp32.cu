/*
 * verlet_3p5d_fp32.cu — Single-precision (FP32) race-free 2-kernel 3.5D ping-pong
 * Velocity-Verlet using incremental displacement perturbation `u = u_ref_fp64 + du_fp32`
 * to prevent catastrophic cancellation around static equilibrium deformations.
 */

#include "elastodynamics_gpu.hpp"

#include <curand_kernel.h>

#include <algorithm>
#include <cmath>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace elastodynamics {

namespace {

static constexpr uint32_t kTileX = 32u;
static constexpr uint32_t kTileY = 8u;
static constexpr uint32_t kSmemStrideX = 35u;
static constexpr uint32_t kSmemHeightY = 10u;
static constexpr size_t kSmemBytesFp32 = kSmemStrideX * kSmemHeightY * 3u * 6u * sizeof(float); /* 25,200 B = 24.61 KiB */

__global__ void sync_fp32_from_fp64_kernel(
    const double *__restrict__ u_fp64,
    const double *__restrict__ v_fp64,
    double *__restrict__ u_ref_fp64,
    float *__restrict__ du_fp32,
    float *__restrict__ v_fp32,
    uint64_t count)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= count) return;
    u_ref_fp64[i] = u_fp64[i];
    du_fp32[i] = 0.0f;
    v_fp32[i] = static_cast<float>(v_fp64[i]);
}

__global__ void sync_fp64_from_fp32_kernel(
    const double *__restrict__ u_ref_fp64,
    const float *__restrict__ du_fp32,
    const float *__restrict__ v_fp32,
    double *__restrict__ u_fp64,
    double *__restrict__ v_fp64,
    uint64_t count)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= count) return;
    u_fp64[i] = u_ref_fp64[i] + static_cast<double>(du_fp32[i]);
    v_fp64[i] = static_cast<double>(v_fp32[i]);
}

__device__ inline float philox_thermal_impulse_f32(
    bool active,
    double temperature_k,
    uint64_t seed,
    uint32_t step_id,
    uint32_t half_kick_id,
    uint64_t face_global_id,
    double rayleigh_gamma,
    double mass,
    double dt_sub)
{
    if (!active || temperature_k <= 0.0 || rayleigh_gamma <= 0.0 || mass <= 0.0 || dt_sub <= 0.0) {
        return 0.0f;
    }
    const float sigma_v = static_cast<float>(sqrt((rayleigh_gamma * kBoltzmann * temperature_k * dt_sub) / mass));
    curandStatePhilox4_32_10_t rng;
    const uint64_t seq = (static_cast<uint64_t>(step_id) << 33) ^
                         (static_cast<uint64_t>(half_kick_id) << 31) ^
                         face_global_id;
    curand_init(seed, seq, 0ULL, &rng);
    return sigma_v * curand_normal(&rng);
}

__global__ void verlet_half_kick1_drift_3p5d_fp32_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ u_ref_x,
    const double *__restrict__ u_ref_y,
    const double *__restrict__ u_ref_z,
    const float *__restrict__ dux_in,
    const float *__restrict__ duy_in,
    const float *__restrict__ duz_in,
    const float *__restrict__ vx_in,
    const float *__restrict__ vy_in,
    const float *__restrict__ vz_in,
    const double *__restrict__ fx_in,
    const double *__restrict__ fy_in,
    const double *__restrict__ fz_in,
    float *__restrict__ dux_out,
    float *__restrict__ duy_out,
    float *__restrict__ duz_out,
    float *__restrict__ vx_out,
    float *__restrict__ vy_out,
    float *__restrict__ vz_out,
    double dt_sub,
    bool plane_stress_2d,
    bool thermal_active,
    double temperature_k,
    uint64_t thermal_seed,
    uint32_t step_id)
{
    extern __shared__ float smem_f[];
    const uint32_t tx = threadIdx.x;
    const uint32_t ty = threadIdx.y;
    const uint32_t ix = blockIdx.x * kTileX + tx;
    const uint32_t iy = blockIdx.y * kTileY + ty;
    const float dt_f = static_cast<float>(dt_sub);
    const float half_dt_f = 0.5f * dt_f;
    const uint64_t off_y = static_cast<uint64_t>(dims.fx_nx) * dims.ny * dims.nz;
    const uint64_t off_z = off_y + static_cast<uint64_t>(dims.nx) * dims.fy_ny * dims.nz;
    const uint32_t max_z = (dims.fz_nz > dims.nz) ? dims.fz_nz : dims.nz;

    for (uint32_t iz = 0; iz < max_z; ++iz) {
        const uint32_t slot = (iz % 3u) * (kSmemHeightY * kSmemStrideX) + (ty + 1u) * kSmemStrideX + (tx + 1u);
        if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
            const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
            const uint64_t p = dims.idx_fx_xyz(ix, iy, iz);
            const auto &info = faces_x[f];
            if (!info.active) {
                dux_out[p] = 0.0f; vx_out[p] = 0.0f;
            } else if (info.is_dirichlet) {
                dux_out[p] = static_cast<float>(info.dirichlet_value - u_ref_x[p]);
                vx_out[p] = 0.0f;
            } else {
                smem_f[slot] = dux_in[p];
                const float gamma = static_cast<float>(info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass);
                const float c_half = 0.25f * gamma * dt_f;
                const float noise = philox_thermal_impulse_f32(
                    thermal_active, temperature_k, thermal_seed, step_id, 1u, f,
                    info.thermal_mass_damping, info.mass, dt_sub);
                const float acc = static_cast<float>(fx_in[f] / info.mass);
                const float v_half = ((1.0f - c_half) * vx_in[p] + half_dt_f * acc + noise) / (1.0f + c_half);
                vx_out[p] = v_half;
                dux_out[p] = smem_f[slot] + dt_f * v_half;
            }
        }
        if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
            const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
            const uint64_t p = dims.idx_fy_xyz(ix, iy, iz);
            const auto &info = faces_y[f];
            if (!info.active) {
                duy_out[p] = 0.0f; vy_out[p] = 0.0f;
            } else if (info.is_dirichlet) {
                duy_out[p] = static_cast<float>(info.dirichlet_value - u_ref_y[p]);
                vy_out[p] = 0.0f;
            } else {
                const float gamma = static_cast<float>(info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass);
                const float c_half = 0.25f * gamma * dt_f;
                const float noise = philox_thermal_impulse_f32(
                    thermal_active, temperature_k, thermal_seed, step_id, 1u, off_y + f,
                    info.thermal_mass_damping, info.mass, dt_sub);
                const float acc = static_cast<float>(fy_in[f] / info.mass);
                const float v_half = ((1.0f - c_half) * vy_in[p] + half_dt_f * acc + noise) / (1.0f + c_half);
                vy_out[p] = v_half;
                duy_out[p] = duy_in[p] + dt_f * v_half;
            }
        }
        if (!plane_stress_2d && ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
            const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
            const uint64_t p = dims.idx_fz_xyz(ix, iy, iz);
            const auto &info = faces_z[f];
            if (!info.active) {
                duz_out[p] = 0.0f; vz_out[p] = 0.0f;
            } else if (info.is_dirichlet) {
                duz_out[p] = static_cast<float>(info.dirichlet_value - u_ref_z[p]);
                vz_out[p] = 0.0f;
            } else {
                const float gamma = static_cast<float>(info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass);
                const float c_half = 0.25f * gamma * dt_f;
                const float noise = philox_thermal_impulse_f32(
                    thermal_active, temperature_k, thermal_seed, step_id, 1u, off_z + f,
                    info.thermal_mass_damping, info.mass, dt_sub);
                const float acc = static_cast<float>(fz_in[f] / info.mass);
                const float v_half = ((1.0f - c_half) * vz_in[p] + half_dt_f * acc + noise) / (1.0f + c_half);
                vz_out[p] = v_half;
                duz_out[p] = duz_in[p] + dt_f * v_half;
            }
        }
        __syncthreads();
    }
}

__global__ void verlet_half_kick2_fp32_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ fx_in,
    const double *__restrict__ fy_in,
    const double *__restrict__ fz_in,
    float *__restrict__ vx_io,
    float *__restrict__ vy_io,
    float *__restrict__ vz_io,
    double dt_sub,
    bool plane_stress_2d,
    bool thermal_active,
    double temperature_k,
    uint64_t thermal_seed,
    uint32_t step_id)
{
    const uint32_t ix = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t iy = blockIdx.y * blockDim.y + threadIdx.y;
    const uint32_t iz = blockIdx.z;
    const float dt_f = static_cast<float>(dt_sub);
    const float half_dt_f = 0.5f * dt_f;
    const uint64_t off_y = static_cast<uint64_t>(dims.fx_nx) * dims.ny * dims.nz;
    const uint64_t off_z = off_y + static_cast<uint64_t>(dims.nx) * dims.fy_ny * dims.nz;

    if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
        const auto &info = faces_x[f];
        if (info.active && !info.is_dirichlet) {
            const uint64_t p = dims.idx_fx_xyz(ix, iy, iz);
            const float gamma = static_cast<float>(info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass);
            const float c_half = 0.25f * gamma * dt_f;
            const float noise = philox_thermal_impulse_f32(
                thermal_active, temperature_k, thermal_seed, step_id, 2u, f,
                info.thermal_mass_damping, info.mass, dt_sub);
            const float acc = static_cast<float>(fx_in[f] / info.mass);
            vx_io[p] = ((1.0f - c_half) * vx_io[p] + half_dt_f * acc + noise) / (1.0f + c_half);
        }
    }
    if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
        const auto &info = faces_y[f];
        if (info.active && !info.is_dirichlet) {
            const uint64_t p = dims.idx_fy_xyz(ix, iy, iz);
            const float gamma = static_cast<float>(info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass);
            const float c_half = 0.25f * gamma * dt_f;
            const float noise = philox_thermal_impulse_f32(
                thermal_active, temperature_k, thermal_seed, step_id, 2u, off_y + f,
                info.thermal_mass_damping, info.mass, dt_sub);
            const float acc = static_cast<float>(fy_in[f] / info.mass);
            vy_io[p] = ((1.0f - c_half) * vy_io[p] + half_dt_f * acc + noise) / (1.0f + c_half);
        }
    }
    if (!plane_stress_2d && ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
        const auto &info = faces_z[f];
        if (info.active && !info.is_dirichlet) {
            const uint64_t p = dims.idx_fz_xyz(ix, iy, iz);
            const float gamma = static_cast<float>(info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass);
            const float c_half = 0.25f * gamma * dt_f;
            const float noise = philox_thermal_impulse_f32(
                thermal_active, temperature_k, thermal_seed, step_id, 2u, off_z + f,
                info.thermal_mass_damping, info.mass, dt_sub);
            const float acc = static_cast<float>(fz_in[f] / info.mass);
            vz_io[p] = ((1.0f - c_half) * vz_io[p] + half_dt_f * acc + noise) / (1.0f + c_half);
        }
    }
}

} // namespace

bool elasto_sync_fp32_from_fp64(Context &ctx, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->du_fp32.x == nullptr) return true;
    const uint32_t th = 256u;
    sync_fp32_from_fp64_kernel<<<static_cast<uint32_t>((ws->padded_fx_count + th - 1u) / th), th, 0, stream>>>(
        ws->u.x, ws->v.x, ws->u_ref_fp64.x, ws->du_fp32.x, ws->v_fp32.x, ws->padded_fx_count);
    sync_fp32_from_fp64_kernel<<<static_cast<uint32_t>((ws->padded_fy_count + th - 1u) / th), th, 0, stream>>>(
        ws->u.y, ws->v.y, ws->u_ref_fp64.y, ws->du_fp32.y, ws->v_fp32.y, ws->padded_fy_count);
    sync_fp32_from_fp64_kernel<<<static_cast<uint32_t>((ws->padded_fz_count + th - 1u) / th), th, 0, stream>>>(
        ws->u.z, ws->v.z, ws->u_ref_fp64.z, ws->du_fp32.z, ws->v_fp32.z, ws->padded_fz_count);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_sync_fp32_from_fp64", err); return false; }
    return true;
}

bool elasto_sync_fp64_from_fp32(Context &ctx, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->du_fp32.x == nullptr) return true;
    const uint32_t th = 256u;
    sync_fp64_from_fp32_kernel<<<static_cast<uint32_t>((ws->padded_fx_count + th - 1u) / th), th, 0, stream>>>(
        ws->u_ref_fp64.x, ws->du_fp32.x, ws->v_fp32.x, ws->u.x, ws->v.x, ws->padded_fx_count);
    sync_fp64_from_fp32_kernel<<<static_cast<uint32_t>((ws->padded_fy_count + th - 1u) / th), th, 0, stream>>>(
        ws->u_ref_fp64.y, ws->du_fp32.y, ws->v_fp32.y, ws->u.y, ws->v.y, ws->padded_fy_count);
    sync_fp64_from_fp32_kernel<<<static_cast<uint32_t>((ws->padded_fz_count + th - 1u) / th), th, 0, stream>>>(
        ws->u_ref_fp64.z, ws->du_fp32.z, ws->v_fp32.z, ws->u.z, ws->v.z, ws->padded_fz_count);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_sync_fp64_from_fp32", err); return false; }
    return true;
}

bool elasto_verlet_substep_fp32(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    const uint32_t step_id = ws->subcycle_step_id++;

    if (!ws->forces_valid) {
        if (!elasto_sync_fp64_from_fp32(ctx, stream)) return false;
        if (!elasto_evaluate_forces_fp64(ctx, d_m_start, t_start, dt_sub, false, false, stream)) {
            return false;
        }
    }

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const dim3 blk35(kTileX, kTileY, 1u);
    const dim3 grd35((max_x + kTileX - 1u) / kTileX, (max_y + kTileY - 1u) / kTileY, 1u);

    /* Kernel 1 (FP32): 3.5D Ping-Pong Half-Kick 1 + Incremental Drift */
    verlet_half_kick1_drift_3p5d_fp32_kernel<<<grd35, blk35, kSmemBytesFp32, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->u_ref_fp64.x, ws->u_ref_fp64.y, ws->u_ref_fp64.z,
        ws->du_fp32.x, ws->du_fp32.y, ws->du_fp32.z,
        ws->v_fp32.x, ws->v_fp32.y, ws->v_fp32.z,
        ws->d_fx, ws->d_fy, ws->d_fz,
        ws->du_next_fp32.x, ws->du_next_fp32.y, ws->du_next_fp32.z,
        ws->v_next_fp32.x, ws->v_next_fp32.y, ws->v_next_fp32.z,
        dt_sub, ws->plane_stress_2d,
        ws->thermal_bath_active, ws->temperature_k, ws->thermal_seed, step_id);
    std::swap(ws->du_fp32, ws->du_next_fp32);
    std::swap(ws->v_fp32, ws->v_next_fp32);

    /* Reconstruct u = u_ref_fp64 + du_fp32 for high-accuracy stress-difference & BDF2 closure */
    if (!elasto_sync_fp64_from_fp32(ctx, stream)) return false;
    if (!elasto_evaluate_forces_fp64(ctx, d_m_end, t_start + dt_sub, dt_sub, true, true, stream)) {
        return false;
    }

    /* Kernel 2 (FP32): Half-Kick 2 on v_fp32 */
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk2(16u, 16u, 1u);
    const dim3 grd2((max_x + blk2.x - 1u) / blk2.x, (max_y + blk2.y - 1u) / blk2.y, max_z);
    verlet_half_kick2_fp32_kernel<<<grd2, blk2, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_fx, ws->d_fy, ws->d_fz,
        ws->v_fp32.x, ws->v_fp32.y, ws->v_fp32.z,
        dt_sub, ws->plane_stress_2d,
        ws->thermal_bath_active, ws->temperature_k, ws->thermal_seed, step_id);

    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_verlet_substep_fp32", err); return false; }
    return true;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
