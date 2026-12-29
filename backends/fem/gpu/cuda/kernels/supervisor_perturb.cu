/*
 * GPU CUDA hysteresis supervisor perturbation kernel source contract.
 *
 * This source owns the deterministic Philox-4x32-10 + vertex-coordinate low-k
 * periodic transverse perturbation kernel operating directly on device-resident
 * FEM magnetization SoA buffers. It does not own Context lifecycle, ring-buffer
 * management, RK stepping, or C ABI entrypoints.
 */

#include "gpu/cuda/kernels/supervisor_perturb.hpp"

#include "fullmag_fem.h"

#include <cmath>
#include <cstdint>

namespace fullmag::fem {

namespace {

constexpr int kSupervisorPerturbBlockSize = 256;
constexpr uint32_t kPhiloxM0 = 0xD2511F53u;
constexpr uint32_t kPhiloxM1 = 0xCD9E8D57u;
constexpr uint32_t kPhiloxW0 = 0x9E3779B9u;
constexpr uint32_t kPhiloxW1 = 0xBB67AE85u;
constexpr uint32_t kSupervisorCellDomainTag = 0x53555052u; // "SUPR"
constexpr uint32_t kSupervisorModeDomainTag = 0x4D4F4445u; // "MODE"
constexpr double kInvTwoPow32 = 1.0 / 4294967296.0;
constexpr double kTwoPi = 6.283185307179586476925286766559005768;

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

__global__ void fem_supervisor_perturb_kernel(
    double * __restrict__ mx,
    double * __restrict__ my,
    double * __restrict__ mz,
    const double * __restrict__ nodes_xyz,
    const uint8_t * __restrict__ magnetic_node_mask,
    const uint8_t * __restrict__ frozen_mask,
    const uint8_t * __restrict__ active_nonzero_ms_mask,
    const double * __restrict__ ms,
    const uint32_t * __restrict__ periodic_reduced_node,
    uint64_t node_count,
    double bbox_min_x,
    double bbox_min_y,
    double bbox_min_z,
    double bbox_span_x,
    double bbox_span_y,
    double bbox_span_z,
    double angle_rad,
    uint32_t mode_flags,
    uint32_t key0,
    uint32_t key1,
    double phi_x,
    double phi_y,
    double phi_z)
{
    const uint64_t idx =
        static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= node_count) return;

    if (magnetic_node_mask != nullptr && magnetic_node_mask[idx] == 0u) return;
    if (frozen_mask != nullptr && frozen_mask[idx] != 0u) return;
    if (active_nonzero_ms_mask != nullptr && active_nonzero_ms_mask[idx] == 0u) return;
    if (ms != nullptr && !(ms[idx] > 0.0)) return;

    double vx = mx[idx];
    double vy = my[idx];
    double vz = mz[idx];
    const double norm2 = vx * vx + vy * vy + vz * vz;
    if (!(norm2 > 0.0)) return;
    const double inv_norm = 1.0 / sqrt(norm2);
    vx *= inv_norm;
    vy *= inv_norm;
    vz *= inv_norm;

    const bool has_rand =
        (mode_flags & FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE) != 0u;
    const bool has_lowk =
        (mode_flags & FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC) != 0u;

    double rand1 = 0.0;
    double rand2 = 0.0;
    if (has_rand) {
        const uint64_t rng_idx = periodic_reduced_node != nullptr
            ? static_cast<uint64_t>(periodic_reduced_node[idx])
            : idx;
        const Philox4x32 r = philox4x32_10(
            static_cast<uint32_t>(rng_idx),
            static_cast<uint32_t>(rng_idx >> 32),
            0u,
            kSupervisorCellDomainTag,
            key0,
            key1);
        rand1 = (static_cast<double>(r.v0) + 0.5) * (2.0 * kInvTwoPow32) - 1.0;
        rand2 = (static_cast<double>(r.v1) + 0.5) * (2.0 * kInvTwoPow32) - 1.0;
    }

    double mode1 = 0.0;
    double mode2 = 0.0;
    if (has_lowk && nodes_xyz != nullptr) {
        const double x = nodes_xyz[3u * idx + 0u];
        const double y = nodes_xyz[3u * idx + 1u];
        const double z = nodes_xyz[3u * idx + 2u];
        int active_axes = 0;
        if (bbox_span_x > 1.0e-18) {
            const double fx = (x - bbox_min_x) / bbox_span_x;
            const double arg = kTwoPi * fx + phi_x;
            mode1 += cos(arg);
            mode2 += sin(arg);
            ++active_axes;
        }
        if (bbox_span_y > 1.0e-18) {
            const double fy = (y - bbox_min_y) / bbox_span_y;
            const double arg = kTwoPi * fy + phi_y;
            mode1 += cos(arg);
            mode2 += sin(arg);
            ++active_axes;
        }
        if (active_axes == 0 && bbox_span_z > 1.0e-18) {
            const double fz = (z - bbox_min_z) / bbox_span_z;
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
        // Blend uniform k=0 coherent transverse tilt (zero exchange stiffness)
        // with k=2*pi/L periodic spatial seed.
        const double k0_1 = (phi_z < 0.5 * kTwoPi) ? 1.0 : -1.0;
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

    mx[idx] = px * p_inv;
    my[idx] = py * p_inv;
    mz[idx] = pz * p_inv;
}

} // namespace

void fullmag_cuda_fem_supervisor_perturb(
    double *mx,
    double *my,
    double *mz,
    const double *nodes_xyz,
    const uint8_t *magnetic_node_mask,
    const uint8_t *frozen_mask,
    const uint8_t *active_nonzero_ms_mask,
    const double *ms,
    const uint32_t *periodic_reduced_node,
    uint64_t node_count,
    double bbox_min_x,
    double bbox_min_y,
    double bbox_min_z,
    double bbox_span_x,
    double bbox_span_y,
    double bbox_span_z,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed,
    cudaStream_t stream)
{
    if (node_count == 0u || angle_rad == 0.0 || mode_flags == 0u) {
        return;
    }
    const uint32_t key0 = static_cast<uint32_t>(seed);
    const uint32_t key1 = static_cast<uint32_t>(seed >> 32);
    const Philox4x32 mode_rng = philox4x32_10(
        0xFFFFFFFFu,
        0xFFFFFFFFu,
        0u,
        kSupervisorModeDomainTag,
        key0,
        key1);
    const double phi_x = (static_cast<double>(mode_rng.v0) + 0.5) * (kTwoPi * kInvTwoPow32);
    const double phi_y = (static_cast<double>(mode_rng.v1) + 0.5) * (kTwoPi * kInvTwoPow32);
    const double phi_z = (static_cast<double>(mode_rng.v2) + 0.5) * (kTwoPi * kInvTwoPow32);

    const uint64_t blocks_u64 =
        (node_count + static_cast<uint64_t>(kSupervisorPerturbBlockSize) - 1u) /
        static_cast<uint64_t>(kSupervisorPerturbBlockSize);
    const unsigned int blocks = static_cast<unsigned int>(blocks_u64);

    fem_supervisor_perturb_kernel<<<blocks, kSupervisorPerturbBlockSize, 0, stream>>>(
        mx,
        my,
        mz,
        nodes_xyz,
        magnetic_node_mask,
        frozen_mask,
        active_nonzero_ms_mask,
        ms,
        periodic_reduced_node,
        node_count,
        bbox_min_x,
        bbox_min_y,
        bbox_min_z,
        bbox_span_x,
        bbox_span_y,
        bbox_span_z,
        angle_rad,
        mode_flags,
        key0,
        key1,
        phi_x,
        phi_y,
        phi_z);
}

} // namespace fullmag::fem
