/*
 * supervisor_perturb.cu — Zero-overhead CUDA Philox-4x32-10 + low-k periodic
 * transverse perturbation kernel for Fullmag's Hysteresis Supervisor (FDM GPU).
 *
 * Bit-identical Philox-4x32-10 counter-based RNG and transverse orthonormal
 * basis (e1, e2) ⊥ m matching the FEM GPU/CPU and FDM CPU implementations.
 */

#include "context.hpp"

#include <cuda_runtime.h>
#include <cmath>
#include <cstdint>
#include <string>
#include <type_traits>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr int kSupervisorPerturbBlockSize = 256;
constexpr uint32_t kPhiloxM0 = 0xD2511F53u;
constexpr uint32_t kPhiloxM1 = 0xCD9E8D57u;
constexpr uint32_t kPhiloxW0 = 0x9E3779B9u;
constexpr uint32_t kPhiloxW1 = 0xBB67AE85u;
constexpr uint32_t kSupervisorCellDomainTag = 0x53555052u; // "SUPR"
constexpr uint32_t kSupervisorModeDomainTag = 0x4D4F4445u; // "MODE"
constexpr double kInvTwoPow32 = 1.0 / 4294967296.0;
constexpr double kTwoPi = 2.0 * kFullmagPi;

struct Philox4x32 {
    uint32_t v0;
    uint32_t v1;
    uint32_t v2;
    uint32_t v3;
};

__host__ __device__ __forceinline__ Philox4x32 philox4x32_10(
    uint32_t c0,
    uint32_t c1,
    uint32_t c2,
    uint32_t c3,
    uint32_t k0,
    uint32_t k1)
{
    #pragma unroll
    for (int r = 0; r < 10; ++r) {
        const uint64_t p0 =
            static_cast<uint64_t>(kPhiloxM0) * static_cast<uint64_t>(c0);
        const uint64_t p1 =
            static_cast<uint64_t>(kPhiloxM1) * static_cast<uint64_t>(c2);
        const uint32_t hi0 = static_cast<uint32_t>(p0 >> 32);
        const uint32_t lo0 = static_cast<uint32_t>(p0);
        const uint32_t hi1 = static_cast<uint32_t>(p1 >> 32);
        const uint32_t lo1 = static_cast<uint32_t>(p1);
        c0 = hi1 ^ c1 ^ k0;
        c1 = lo1;
        c2 = hi0 ^ c3 ^ k1;
        c3 = lo0;
        if (r < 9) {
            k0 += kPhiloxW0;
            k1 += kPhiloxW1;
        }
    }
    return Philox4x32{c0, c1, c2, c3};
}

template <typename Scalar>
__global__ void supervisor_perturb_kernel(
    Scalar * __restrict__ mx,
    Scalar * __restrict__ my,
    Scalar * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const uint8_t * __restrict__ frozen_mask,
    const double * __restrict__ ms_field,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    uint64_t cell_count,
    double angle_rad,
    uint32_t mode_flags,
    uint32_t stream_tag,
    uint32_t key0,
    uint32_t key1,
    double phi_x,
    double phi_y,
    double phi_z)
{
    const uint64_t idx =
        static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= cell_count) return;

    if (active_mask != nullptr && active_mask[idx] == 0u) return;
    if (frozen_mask != nullptr && frozen_mask[idx] != 0u) return;
    if (ms_field != nullptr && ms_field[idx] <= 0.0) return;

    double vx = static_cast<double>(mx[idx]);
    double vy = static_cast<double>(my[idx]);
    double vz = static_cast<double>(mz[idx]);
    const double norm2 = vx * vx + vy * vy + vz * vz;
    if (!(norm2 > 0.0)) return;
    const double inv_norm = 1.0 / sqrt(norm2);
    vx *= inv_norm;
    vy *= inv_norm;
    vz *= inv_norm;

    const bool has_rand =
        (mode_flags & FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE) != 0u;
    const bool has_lowk =
        (mode_flags & FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC) != 0u;

    double rand1 = 0.0;
    double rand2 = 0.0;
    if (has_rand) {
        const Philox4x32 r = philox4x32_10(
            static_cast<uint32_t>(idx),
            static_cast<uint32_t>(idx >> 32),
            stream_tag,
            kSupervisorCellDomainTag,
            key0,
            key1);
        rand1 = (static_cast<double>(r.v0) + 0.5) * (2.0 * kInvTwoPow32) - 1.0;
        rand2 = (static_cast<double>(r.v1) + 0.5) * (2.0 * kInvTwoPow32) - 1.0;
    }

    double mode1 = 0.0;
    double mode2 = 0.0;
    if (has_lowk) {
        const uint64_t nx64 = static_cast<uint64_t>(nx);
        const uint64_t ny64 = static_cast<uint64_t>(ny);
        const uint32_t ix = static_cast<uint32_t>(idx % nx64);
        const uint64_t rem = idx / nx64;
        const uint32_t iy = static_cast<uint32_t>(rem % ny64);
        const uint32_t iz = static_cast<uint32_t>(rem / ny64);

        int active_axes = 0;
        if (nx > 1u) {
            const double fx =
                (static_cast<double>(ix) + 0.5) / static_cast<double>(nx);
            const double arg = kTwoPi * fx + phi_x;
            mode1 += cos(arg);
            mode2 += sin(arg);
            ++active_axes;
        }
        if (ny > 1u) {
            const double fy =
                (static_cast<double>(iy) + 0.5) / static_cast<double>(ny);
            const double arg = kTwoPi * fy + phi_y;
            mode1 += cos(arg);
            mode2 += sin(arg);
            ++active_axes;
        }
        if (active_axes == 0 && nz > 1u) {
            const double fz =
                (static_cast<double>(iz) + 0.5) / static_cast<double>(nz);
            const double arg = kTwoPi * fz + phi_z;
            mode1 += cos(arg);
            mode2 += sin(arg);
            active_axes = 1;
        }
        if (active_axes > 1) {
            const double scale = 1.0 / sqrt(static_cast<double>(active_axes));
            mode1 *= scale;
            mode2 *= scale;
        }
        // Blend uniform k=0 coherent transverse tilt (zero exchange stiffness for
        // Stoner-Wohlfarth easy-axis and hard-axis unloading modes) with k=2*pi/L.
        const double k0_1 = (phi_z < kFullmagPi) ? 1.0 : -1.0;
        const double k0_2 = sin(phi_z);
        mode1 = 0.6 * k0_1 + 0.4 * mode1;
        mode2 = 0.6 * k0_2 + 0.4 * mode2;
    }

    double eta1 = 0.0;
    double eta2 = 0.0;
    if (has_rand && has_lowk) {
        eta1 = 0.5 * rand1 + 0.5 * mode1;
        eta2 = 0.5 * rand2 + 0.5 * mode2;
    } else if (has_rand) {
        eta1 = rand1;
        eta2 = rand2;
    } else if (has_lowk) {
        eta1 = mode1;
        eta2 = mode2;
    }

    // Deterministic orthonormal basis (e1, e2) ⊥ m
    double e1x, e1y, e1z;
    if (fabs(vz) < 0.9) {
        const double inv1 = 1.0 / sqrt(vx * vx + vy * vy);
        e1x = -vy * inv1;
        e1y = vx * inv1;
        e1z = 0.0;
    } else {
        const double inv1 = 1.0 / sqrt(vy * vy + vz * vz);
        e1x = 0.0;
        e1y = -vz * inv1;
        e1z = vy * inv1;
    }
    const double e2x = vy * e1z - vz * e1y;
    const double e2y = vz * e1x - vx * e1z;
    const double e2z = vx * e1y - vy * e1x;

    const double px = vx + angle_rad * (e1x * eta1 + e2x * eta2);
    const double py = vy + angle_rad * (e1y * eta1 + e2y * eta2);
    const double pz = vz + angle_rad * (e1z * eta1 + e2z * eta2);
    const double p_norm2 = px * px + py * py + pz * pz;
    if (!(p_norm2 > 0.0)) return;
    const double p_inv = 1.0 / sqrt(p_norm2);
    const double ox = px * p_inv;
    const double oy = py * p_inv;
    const double oz = pz * p_inv;

    if constexpr (std::is_same<Scalar, float>::value) {
        float fx = static_cast<float>(ox);
        float fy = static_cast<float>(oy);
        float fz = static_cast<float>(oz);
        const float fn2 = fx * fx + fy * fy + fz * fz;
        if (fn2 > 0.0f) {
            const float finv = rsqrtf(fn2);
            fx *= finv;
            fy *= finv;
            fz *= finv;
        }
        mx[idx] = fx;
        my[idx] = fy;
        mz[idx] = fz;
    } else {
        mx[idx] = ox;
        my[idx] = oy;
        mz[idx] = oz;
    }
}

bool launch_perturb_grid(
    Context &ctx,
    DeviceVectorField &m_field,
    const uint8_t *active_mask,
    const uint8_t *frozen_mask,
    const double *ms_field,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    uint64_t cell_count,
    double angle_rad,
    uint32_t mode_flags,
    uint32_t stream_tag,
    uint64_t seed,
    cudaStream_t stream)
{
    if (cell_count == 0) return true;
    const uint32_t key0 = static_cast<uint32_t>(seed);
    const uint32_t key1 = static_cast<uint32_t>(seed >> 32);

    const Philox4x32 mode_rng = philox4x32_10(
        0xFFFFFFFFu,
        0xFFFFFFFFu,
        stream_tag,
        kSupervisorModeDomainTag,
        key0,
        key1);
    const double phi_x = (static_cast<double>(mode_rng.v0) + 0.5) * (kTwoPi * kInvTwoPow32);
    const double phi_y = (static_cast<double>(mode_rng.v1) + 0.5) * (kTwoPi * kInvTwoPow32);
    const double phi_z = (static_cast<double>(mode_rng.v2) + 0.5) * (kTwoPi * kInvTwoPow32);

    const uint64_t blocks_u64 =
        (cell_count + static_cast<uint64_t>(kSupervisorPerturbBlockSize) - 1u) /
        static_cast<uint64_t>(kSupervisorPerturbBlockSize);
    const unsigned int blocks = static_cast<unsigned int>(blocks_u64);

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        supervisor_perturb_kernel<double>
            <<<blocks, kSupervisorPerturbBlockSize, 0, stream>>>(
                static_cast<double *>(m_field.x),
                static_cast<double *>(m_field.y),
                static_cast<double *>(m_field.z),
                active_mask,
                frozen_mask,
                ms_field,
                nx,
                ny,
                nz,
                cell_count,
                angle_rad,
                mode_flags,
                stream_tag,
                key0,
                key1,
                phi_x,
                phi_y,
                phi_z);
    } else {
        supervisor_perturb_kernel<float>
            <<<blocks, kSupervisorPerturbBlockSize, 0, stream>>>(
                static_cast<float *>(m_field.x),
                static_cast<float *>(m_field.y),
                static_cast<float *>(m_field.z),
                active_mask,
                frozen_mask,
                ms_field,
                nx,
                ny,
                nz,
                cell_count,
                angle_rad,
                mode_flags,
                stream_tag,
                key0,
                key1,
                phi_x,
                phi_y,
                phi_z);
    }
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "supervisor_perturb_kernel", err);
        return false;
    }
    return true;
}

} // namespace

bool launch_supervisor_perturb(
    Context &ctx,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed)
{
    if (angle_rad == 0.0 || mode_flags == 0u) {
        return true;
    }

    const bool use_compute_stream =
        ctx.compute_stream != nullptr && ctx.compute_ready_event != nullptr;
    if (use_compute_stream &&
        !context_begin_compute_stream_work(ctx, "launch_supervisor_perturb")) {
        return false;
    }
    const cudaStream_t stream =
        use_compute_stream ? context_compute_stream(ctx) : nullptr;

    bool ok = true;
    if (ctx.has_multilayer_plan_v2) {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            if (!launch_perturb_grid(
                    ctx,
                    layer.m,
                    layer.has_active_mask ? layer.active_mask : nullptr,
                    nullptr,
                    layer.ms_field,
                    layer.native_grid.nx,
                    layer.native_grid.ny,
                    layer.native_grid.nz,
                    layer.cell_count,
                    angle_rad,
                    mode_flags,
                    layer.layer_index,
                    seed,
                    stream)) {
                ok = false;
                break;
            }
        }
    } else {
        ok = launch_perturb_grid(
            ctx,
            ctx.m,
            ctx.has_active_mask ? ctx.active_mask : nullptr,
            ctx.has_frozen_mask ? ctx.frozen_mask : nullptr,
            ctx.ms_field,
            ctx.nx,
            ctx.ny,
            ctx.nz,
            ctx.cell_count,
            angle_rad,
            mode_flags,
            0u,
            seed,
            stream);
    }

    if (use_compute_stream) {
        const std::string saved_error = ok ? std::string() : ctx.last_error;
        const bool end_ok =
            context_end_compute_stream_work(ctx, "launch_supervisor_perturb");
        if (!ok) {
            if (!saved_error.empty()) {
                ctx.last_error = saved_error;
            }
            return false;
        }
        if (!end_ok) {
            return false;
        }
    }
    if (!ok) {
        return false;
    }

    context_reset_integrator_history(ctx);
    context_invalidate_observables(ctx);
    return true;
}

} // namespace fdm
} // namespace fullmag
