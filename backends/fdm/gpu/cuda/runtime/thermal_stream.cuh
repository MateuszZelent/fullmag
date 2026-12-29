#pragma once

#include <cuda_runtime.h>

#include <cstdint>

namespace fullmag {
namespace fdm {

/*
 * Philox key of one stochastic interval (docs/physics/0406-thermal-noise.md,
 * eq-thermal-stream-key). Use it as the curand_init seed with offset 0: the
 * offset counts single 32-bit outputs, so an interval index passed there makes
 * consecutive intervals share random words.
 *
 * For a second index (layer, half-kick) nest the calls. Exclusive-or of two
 * index products would give equal keys to different index pairs.
 */
__host__ __device__ inline uint64_t thermal_interval_key(
    uint64_t base_seed, uint64_t interval)
{
    constexpr uint64_t increment = 0x9E3779B97F4A7C15ULL;
    uint64_t z = base_seed ^ ((interval + 1ULL) * increment);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    z = z ^ (z >> 31);
    return z == 0ULL ? increment : z;
}

} // namespace fdm
} // namespace fullmag
