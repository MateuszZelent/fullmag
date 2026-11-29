#include "gpu/cuda/interactions/oersted/direct_tetra_farfield_kernels.hpp"

#include <cuda_runtime.h>
#include <math_constants.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <mutex>
#include <string>
#include <vector>

namespace fullmag::fem::oersted {
namespace {

constexpr double kPi = 3.141592653589793238462643383279502884;
constexpr int kWarpSize = 32;
constexpr int kFarFieldBlockSize = 128;
constexpr int kNumWarps = kFarFieldBlockSize / kWarpSize;
static_assert(kFarFieldBlockSize % kWarpSize == 0,
    "kFarFieldBlockSize must be a multiple of warp size");
constexpr std::size_t kMaxCpuMaskBatchBytes = 64u * 1024u * 1024u;
constexpr std::size_t kMaxGridBlocksPerLaunch = 65535u;

bool check_cuda(cudaError_t status, const char *context, std::string &error)
{
    if (status == cudaSuccess) {
        return true;
    }
    error = std::string("direct tetrahedral Oersted CUDA error in ") + context +
        ": " + cudaGetErrorString(status);
    return false;
}

template <typename T>
class CudaDeviceBuffer {
public:
    CudaDeviceBuffer() = default;
    ~CudaDeviceBuffer() { reset(); }

    CudaDeviceBuffer(const CudaDeviceBuffer &) = delete;
    CudaDeviceBuffer &operator=(const CudaDeviceBuffer &) = delete;

    void reset() noexcept
    {
        if (ptr_ != nullptr) {
            (void)cudaFree(ptr_);
            ptr_ = nullptr;
            capacity_ = 0;
        }
    }

    // Used only during process shutdown if the CUDA runtime is already unloading.
    void detach() noexcept
    {
        ptr_ = nullptr;
        capacity_ = 0;
    }

    bool ensure_capacity(
        std::size_t count,
        const char *context,
        std::string &error,
        std::uint64_t *alloc_counter = nullptr)
    {
        if (count == 0 || count <= capacity_) {
            return true;
        }
        if (count > std::numeric_limits<std::size_t>::max() / sizeof(T)) {
            error = std::string("direct tetrahedral Oersted CUDA allocation overflow in ") +
                context;
            return false;
        }
        reset();
        T *raw = nullptr;
        if (!check_cuda(cudaMalloc(reinterpret_cast<void **>(&raw), count * sizeof(T)),
                context, error)) {
            return false;
        }
        ptr_ = raw;
        capacity_ = count;
        if (alloc_counter != nullptr) {
            ++(*alloc_counter);
        }
        return true;
    }

    bool upload_async(
        const T *host_data,
        std::size_t count,
        cudaStream_t stream,
        const char *context,
        std::string &error,
        std::uint64_t *alloc_counter = nullptr)
    {
        if (!ensure_capacity(count, context, error, alloc_counter)) {
            return false;
        }
        if (count == 0) {
            return true;
        }
        return check_cuda(
            cudaMemcpyAsync(ptr_, host_data, count * sizeof(T), cudaMemcpyHostToDevice, stream),
            context, error);
    }

    T *get() const noexcept { return ptr_; }
    std::size_t capacity() const noexcept { return capacity_; }

private:
    T *ptr_ = nullptr;
    std::size_t capacity_ = 0;
};

struct ContentHash128 {
    std::uint64_t lo = 0xcbf29ce484222325ull;
    std::uint64_t hi = 0x9e3779b97f4a7c15ull;

    bool operator==(const ContentHash128 &other) const noexcept
    {
        return lo == other.lo && hi == other.hi;
    }
    bool operator!=(const ContentHash128 &other) const noexcept
    {
        return !(*this == other);
    }
};

inline std::uint64_t mix64(std::uint64_t x) noexcept
{
    x ^= x >> 30;
    x *= 0xbf58476d1ce4e5b9ull;
    x ^= x >> 27;
    x *= 0x94d049bb133111ebull;
    x ^= x >> 31;
    return x;
}

inline void hash_u64(ContentHash128 &h, std::uint64_t v) noexcept
{
    h.lo ^= v;
    h.lo *= 0x100000001b3ull;
    h.hi = mix64(h.hi ^ (v + 0x9e3779b97f4a7c15ull));
}

inline void hash_double_span(ContentHash128 &h, const double *data, std::size_t count) noexcept
{
    hash_u64(h, static_cast<std::uint64_t>(count));
    for (std::size_t i = 0; i < count; ++i) {
        std::uint64_t bits = 0;
        std::memcpy(&bits, &data[i], sizeof(bits));
        hash_u64(h, bits);
    }
}

ContentHash128 compute_geometry_hash(const GpuDirectTetraSourceHostData &sources) noexcept
{
    ContentHash128 h;
    hash_u64(h, static_cast<std::uint64_t>(sources.source_count));
    hash_double_span(h, sources.vertex_x.data(), sources.vertex_x.size());
    hash_double_span(h, sources.vertex_y.data(), sources.vertex_y.size());
    hash_double_span(h, sources.vertex_z.data(), sources.vertex_z.size());
    hash_double_span(h, sources.center_x.data(), sources.center_x.size());
    hash_double_span(h, sources.center_y.data(), sources.center_y.size());
    hash_double_span(h, sources.center_z.data(), sources.center_z.size());
    hash_double_span(h, sources.bounding_radius.data(), sources.bounding_radius.size());
    hash_double_span(h, sources.abs_det.data(), sources.abs_det.size());
    return h;
}

ContentHash128 compute_coeff_hash(const GpuDirectTetraSourceHostData &sources) noexcept
{
    ContentHash128 h;
    hash_u64(h, static_cast<std::uint64_t>(sources.source_count));
    hash_double_span(h, sources.signed_coefficients_a.data(), sources.signed_coefficients_a.size());
    return h;
}

ContentHash128 compute_rules_hash(
    const double *low_rule_xyzw,
    int low_npts,
    const double *high_rule_xyzw,
    int high_npts) noexcept
{
    ContentHash128 h;
    hash_u64(h, static_cast<std::uint64_t>(low_npts));
    hash_double_span(h, low_rule_xyzw, static_cast<std::size_t>(low_npts) * 4u);
    hash_u64(h, static_cast<std::uint64_t>(high_npts));
    hash_double_span(h, high_rule_xyzw, static_cast<std::size_t>(high_npts) * 4u);
    return h;
}

struct PersistentGpuWorkspace {
    int device_id = -1;
    cudaStream_t stream = nullptr;

    // Source SoA device buffers (retained & reused across calls).
    CudaDeviceBuffer<double> d_vx;
    CudaDeviceBuffer<double> d_vy;
    CudaDeviceBuffer<double> d_vz;
    CudaDeviceBuffer<double> d_coeff;
    CudaDeviceBuffer<double> d_cx;
    CudaDeviceBuffer<double> d_cy;
    CudaDeviceBuffer<double> d_cz;
    CudaDeviceBuffer<double> d_radius;
    CudaDeviceBuffer<double> d_abs_det;

    // Quadrature rule device buffers (retained & reused across calls).
    CudaDeviceBuffer<double> d_low_rule;
    CudaDeviceBuffer<double> d_high_rule;

    // Per-batch target/output device buffers (grow-only, reused across batches & calls).
    CudaDeviceBuffer<double> d_targets;
    CudaDeviceBuffer<double> d_far_h_xyz;
    CudaDeviceBuffer<double> d_far_error_sum;
    CudaDeviceBuffer<double> d_far_wn_sum;
    CudaDeviceBuffer<double> d_far_max_err;
    CudaDeviceBuffer<std::uint64_t> d_far_pair_count;
    CudaDeviceBuffer<std::uint64_t> d_far_kernel_evals;
    CudaDeviceBuffer<std::uint32_t> d_cpu_mask;
    CudaDeviceBuffer<std::uint8_t> d_target_full_cpu;

    // Reusable host staging buffer for per-batch CPU handoff bitmasks.
    std::vector<std::uint32_t> h_cpu_mask;

    // Fingerprints for avoiding redundant H2D transfers.
    bool geom_valid = false;
    std::size_t geom_source_count = 0;
    ContentHash128 geom_hash{};

    bool coeff_valid = false;
    std::size_t coeff_source_count = 0;
    ContentHash128 coeff_hash{};

    bool rules_valid = false;
    int cached_low_npts = 0;
    int cached_high_npts = 0;
    ContentHash128 rules_hash{};

    GpuDirectTetraWorkspaceStats stats{};

    ~PersistentGpuWorkspace() { release_all(); }

    void invalidate_fingerprints() noexcept
    {
        geom_valid = false;
        geom_source_count = 0;
        coeff_valid = false;
        coeff_source_count = 0;
        rules_valid = false;
        cached_low_npts = 0;
        cached_high_npts = 0;
    }

    void detach_without_free() noexcept
    {
        d_vx.detach();
        d_vy.detach();
        d_vz.detach();
        d_coeff.detach();
        d_cx.detach();
        d_cy.detach();
        d_cz.detach();
        d_radius.detach();
        d_abs_det.detach();
        d_low_rule.detach();
        d_high_rule.detach();
        d_targets.detach();
        d_far_h_xyz.detach();
        d_far_error_sum.detach();
        d_far_wn_sum.detach();
        d_far_max_err.detach();
        d_far_pair_count.detach();
        d_far_kernel_evals.detach();
        d_cpu_mask.detach();
        d_target_full_cpu.detach();
        stream = nullptr;
        device_id = -1;
        h_cpu_mask.clear();
        h_cpu_mask.shrink_to_fit();
        invalidate_fingerprints();
        stats.stream_initialized = false;
    }

    void release_all() noexcept
    {
        int dev_count = 0;
        const cudaError_t probe = cudaGetDeviceCount(&dev_count);
        if (probe == cudaErrorCudartUnloading) {
            detach_without_free();
            return;
        }

        int prev_device = -1;
        bool restore_device = false;
        if (device_id >= 0 && probe == cudaSuccess && dev_count > 0) {
            if (cudaGetDevice(&prev_device) == cudaSuccess && prev_device != device_id) {
                if (cudaSetDevice(device_id) == cudaSuccess) {
                    restore_device = true;
                }
            }
        }

        if (stream != nullptr) {
            (void)cudaStreamSynchronize(stream);
            (void)cudaStreamDestroy(stream);
            stream = nullptr;
        }

        d_vx.reset();
        d_vy.reset();
        d_vz.reset();
        d_coeff.reset();
        d_cx.reset();
        d_cy.reset();
        d_cz.reset();
        d_radius.reset();
        d_abs_det.reset();
        d_low_rule.reset();
        d_high_rule.reset();
        d_targets.reset();
        d_far_h_xyz.reset();
        d_far_error_sum.reset();
        d_far_wn_sum.reset();
        d_far_max_err.reset();
        d_far_pair_count.reset();
        d_far_kernel_evals.reset();
        d_cpu_mask.reset();
        d_target_full_cpu.reset();

        if (restore_device) {
            (void)cudaSetDevice(prev_device);
        }

        device_id = -1;
        h_cpu_mask.clear();
        h_cpu_mask.shrink_to_fit();
        invalidate_fingerprints();
        stats.stream_initialized = false;
    }

    bool ensure_stream(int current_device, std::string &error)
    {
        if (device_id >= 0 && device_id != current_device) {
            release_all();
        }
        if (stream == nullptr) {
            if (!check_cuda(
                    cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking),
                    "create persistent far-field stream", error)) {
                stream = nullptr;
                stats.stream_initialized = false;
                return false;
            }
            device_id = current_device;
            stats.stream_initialized = true;
        }
        return true;
    }
};

std::mutex &workspace_mutex()
{
    static std::mutex m;
    return m;
}

PersistentGpuWorkspace &global_workspace()
{
    static PersistentGpuWorkspace ws;
    return ws;
}

struct DoubleDouble {
    double hi;
    double lo;
};

__device__ __forceinline__ DoubleDouble two_sum(double a, double b)
{
    const double s = __dadd_rn(a, b);
    const double bb = __dsub_rn(s, a);
    const double err = __dadd_rn(__dsub_rn(a, __dsub_rn(s, bb)), __dsub_rn(b, bb));
    return {s, err};
}

__device__ __forceinline__ DoubleDouble quick_two_sum(double a, double b)
{
    const double s = __dadd_rn(a, b);
    const double err = __dsub_rn(b, __dsub_rn(s, a));
    return {s, err};
}

__device__ __forceinline__ DoubleDouble two_prod(double a, double b)
{
    const double p = __dmul_rn(a, b);
    const double err = __fma_rn(a, b, -p);
    return {p, err};
}

__device__ __forceinline__ DoubleDouble dd_add(DoubleDouble a, DoubleDouble b)
{
    const DoubleDouble s = two_sum(a.hi, b.hi);
    const DoubleDouble t = two_sum(a.lo, b.lo);
    const DoubleDouble c = quick_two_sum(s.hi, __dadd_rn(s.lo, t.hi));
    return quick_two_sum(c.hi, __dadd_rn(c.lo, t.lo));
}

__device__ __forceinline__ DoubleDouble dd_add_d(DoubleDouble a, double b)
{
    const DoubleDouble s = two_sum(a.hi, b);
    return quick_two_sum(s.hi, __dadd_rn(s.lo, a.lo));
}

__device__ __forceinline__ double dd_to_double_upward(DoubleDouble x)
{
    const double sum = __dadd_rn(x.hi, x.lo);
    const double rem = __dsub_rn(x.lo, __dsub_rn(sum, x.hi));
    if (rem > 0.0 && isfinite(sum)) {
        return nextafter(sum, CUDART_INF);
    }
    return sum;
}

__device__ __forceinline__ bool eval_rt0_current_dd(
    const double vx[4],
    const double vy[4],
    const double vz[4],
    const double coeff[4],
    double abs_det,
    double px,
    double py,
    double pz,
    double &jx,
    double &jy,
    double &jz)
{
    DoubleDouble sx{0.0, 0.0};
    DoubleDouble sy{0.0, 0.0};
    DoubleDouble sz{0.0, 0.0};
    #pragma unroll
    for (int k = 0; k < 4; ++k) {
        const DoubleDouble dx = two_sum(px, -vx[k]);
        const DoubleDouble dy = two_sum(py, -vy[k]);
        const DoubleDouble dz = two_sum(pz, -vz[k]);
        sx = dd_add(sx, two_prod(coeff[k], dx.hi));
        sx = dd_add_d(sx, __dmul_rn(coeff[k], dx.lo));
        sy = dd_add(sy, two_prod(coeff[k], dy.hi));
        sy = dd_add_d(sy, __dmul_rn(coeff[k], dy.lo));
        sz = dd_add(sz, two_prod(coeff[k], dz.hi));
        sz = dd_add_d(sz, __dmul_rn(coeff[k], dz.lo));
    }
    const double sx_sum = __dadd_rn(sx.hi, sx.lo);
    const double sy_sum = __dadd_rn(sy.hi, sy.lo);
    const double sz_sum = __dadd_rn(sz.hi, sz.lo);
    jx = sx_sum / abs_det;
    jy = sy_sum / abs_det;
    jz = sz_sum / abs_det;
    const bool ok_x = isfinite(jx) && ((sx.hi == 0.0 && sx.lo == 0.0) || jx != 0.0);
    const bool ok_y = isfinite(jy) && ((sy.hi == 0.0 && sy.lo == 0.0) || jy != 0.0);
    const bool ok_z = isfinite(jz) && ((sz.hi == 0.0 && sz.lo == 0.0) || jz != 0.0);
    return ok_x && ok_y && ok_z;
}

__device__ __forceinline__ bool eval_tet_rule_dd(
    const double vx[4],
    const double vy[4],
    const double vz[4],
    const double coeff[4],
    double abs_det,
    double tx,
    double ty,
    double tz,
    const double *__restrict__ rule_xyzw,
    int npts,
    DoubleDouble &out_hx,
    DoubleDouble &out_hy,
    DoubleDouble &out_hz,
    DoubleDouble &out_wn)
{
    const double e1x = vx[1] - vx[0];
    const double e1y = vy[1] - vy[0];
    const double e1z = vz[1] - vz[0];
    const double e2x = vx[2] - vx[0];
    const double e2y = vy[2] - vy[0];
    const double e2z = vz[2] - vz[0];
    const double e3x = vx[3] - vx[0];
    const double e3y = vy[3] - vy[0];
    const double e3z = vz[3] - vz[0];

    DoubleDouble hx{0.0, 0.0};
    DoubleDouble hy{0.0, 0.0};
    DoubleDouble hz{0.0, 0.0};
    DoubleDouble wn{0.0, 0.0};

    for (int p = 0; p < npts; ++p) {
        const double b1 = __ldg(&rule_xyzw[4 * p + 0]);
        const double b2 = __ldg(&rule_xyzw[4 * p + 1]);
        const double b3 = __ldg(&rule_xyzw[4 * p + 2]);
        const double rw = __ldg(&rule_xyzw[4 * p + 3]);

        const double px = vx[0] + (e1x * b1 + (e2x * b2 + e3x * b3));
        const double py = vy[0] + (e1y * b1 + (e2y * b2 + e3y * b3));
        const double pz = vz[0] + (e1z * b1 + (e2z * b2 + e3z * b3));

        const double dx = tx - px;
        const double dy = ty - py;
        const double dz = tz - pz;
        const double dist = norm3d(dx, dy, dz);
        if (!(isfinite(dist) && dist > 0.0)) {
            return false;
        }
        const double denom = 4.0 * kPi * dist * dist * dist;
        const double inv_denom = 1.0 / denom;
        if (!(isfinite(denom) && denom > 0.0 && isfinite(inv_denom) && inv_denom > 0.0)) {
            return false;
        }

        double jx = 0.0, jy = 0.0, jz = 0.0;
        if (!eval_rt0_current_dd(vx, vy, vz, coeff, abs_det, px, py, pz, jx, jy, jz)) {
            return false;
        }

        const double cx = jy * dz - jz * dy;
        const double cy = jz * dx - jx * dz;
        const double cz = jx * dy - jy * dx;
        const double w = abs_det * rw;

        const double term_x = (cx * inv_denom) * w;
        const double term_y = (cy * inv_denom) * w;
        const double term_z = (cz * inv_denom) * w;
        const double mag = norm3d(term_x, term_y, term_z);
        if (!isfinite(mag)) {
            return false;
        }

        hx = dd_add_d(hx, term_x);
        hy = dd_add_d(hy, term_y);
        hz = dd_add_d(hz, term_z);
        wn = dd_add_d(wn, mag);
    }

    const double fx = __dadd_rn(hx.hi, hx.lo);
    const double fy = __dadd_rn(hy.hi, hy.lo);
    const double fz = __dadd_rn(hz.hi, hz.lo);
    const double fw = __dadd_rn(wn.hi, wn.lo);
    const bool ok =
        isfinite(fx) && ((hx.hi == 0.0 && hx.lo == 0.0) || fx != 0.0) &&
        isfinite(fy) && ((hy.hi == 0.0 && hy.lo == 0.0) || fy != 0.0) &&
        isfinite(fz) && ((hz.hi == 0.0 && hz.lo == 0.0) || fz != 0.0) &&
        isfinite(fw) && fw >= 0.0;
    if (!ok) {
        return false;
    }

    out_hx = hx;
    out_hy = hy;
    out_hz = hz;
    out_wn = wn;
    return true;
}

struct GpuSourceDeviceViews {
    const double *vertex_x;
    const double *vertex_y;
    const double *vertex_z;
    const double *signed_coefficients_a;
    const double *center_x;
    const double *center_y;
    const double *center_z;
    const double *bounding_radius;
    const double *abs_det;
    std::size_t source_count;
};

__device__ __forceinline__ DoubleDouble warp_reduce_dd(DoubleDouble v, int lane)
{
    #pragma unroll
    for (int offset = kWarpSize / 2; offset > 0; offset >>= 1) {
        const double other_hi = __shfl_down_sync(0xffffffffu, v.hi, offset);
        const double other_lo = __shfl_down_sync(0xffffffffu, v.lo, offset);
        if (lane < offset) {
            v = dd_add(v, DoubleDouble{other_hi, other_lo});
        }
    }
    return v;
}

__device__ __forceinline__ double warp_reduce_max(double v, int lane)
{
    #pragma unroll
    for (int offset = kWarpSize / 2; offset > 0; offset >>= 1) {
        const double other = __shfl_down_sync(0xffffffffu, v, offset);
        if (lane < offset && (other > v || isnan(other))) {
            v = other;
        }
    }
    return v;
}

__device__ __forceinline__ std::uint64_t warp_reduce_u64(std::uint64_t v, int lane)
{
    unsigned long long acc = static_cast<unsigned long long>(v);
    #pragma unroll
    for (int offset = kWarpSize / 2; offset > 0; offset >>= 1) {
        const unsigned long long other = __shfl_down_sync(0xffffffffu, acc, offset);
        if (lane < offset) {
            acc += other;
        }
    }
    return static_cast<std::uint64_t>(acc);
}

__global__ void direct_tetra_root_farfield_kernel(
    GpuSourceDeviceViews src,
    const double *__restrict__ d_target_xyz,
    std::size_t batch_target_count,
    const double *__restrict__ d_low_rule_xyzw,
    int low_npts,
    const double *__restrict__ d_high_rule_xyzw,
    int high_npts,
    double near_radius_factor,
    double relative_tolerance,
    double absolute_tolerance_apm,
    std::size_t words_per_target,
    double *__restrict__ d_far_h_xyz,
    double *__restrict__ d_far_error_sum,
    double *__restrict__ d_far_weighted_norm_sum,
    double *__restrict__ d_far_max_pair_error,
    std::uint64_t *__restrict__ d_far_pair_count,
    std::uint64_t *__restrict__ d_far_kernel_evals,
    std::uint32_t *__restrict__ d_cpu_mask,
    std::uint8_t *__restrict__ d_target_full_cpu)
{
    const std::size_t local_target = static_cast<std::size_t>(blockIdx.x);
    if (local_target >= batch_target_count) {
        return;
    }
    const int tid = static_cast<int>(threadIdx.x);
    const int lane = tid & (kWarpSize - 1);
    const int warp_id = tid >> 5;

    const double tx = __ldg(&d_target_xyz[3u * local_target + 0u]);
    const double ty = __ldg(&d_target_xyz[3u * local_target + 1u]);
    const double tz = __ldg(&d_target_xyz[3u * local_target + 2u]);

    // Thread-local 106-bit DoubleDouble accumulators across strided source tiles:
    // all 128 threads accumulate in parallel with zero per-tile barriers, then
    // combine once via deterministic warp/block tree reduction.
    DoubleDouble t_hx{0.0, 0.0};
    DoubleDouble t_hy{0.0, 0.0};
    DoubleDouble t_hz{0.0, 0.0};
    DoubleDouble t_err{0.0, 0.0};
    DoubleDouble t_wn{0.0, 0.0};
    double t_max_err = 0.0;
    std::uint64_t t_accepted_pairs = 0;

    const double inv_source_count = 1.0 / static_cast<double>(src.source_count);
    const double per_pair_atol = absolute_tolerance_apm * inv_source_count;

    for (std::size_t tile_base = 0; tile_base < src.source_count;
            tile_base += static_cast<std::size_t>(kFarFieldBlockSize)) {
        const std::size_t s = tile_base + static_cast<std::size_t>(tid);
        const bool active = (s < src.source_count);

        std::uint8_t needs_cpu = 0;

        if (active) {
            const double cx = __ldg(&src.center_x[s]);
            const double cy = __ldg(&src.center_y[s]);
            const double cz = __ldg(&src.center_z[s]);
            const double radius = __ldg(&src.bounding_radius[s]);
            const double abs_det = __ldg(&src.abs_det[s]);
            const double dc = norm3d(tx - cx, ty - cy, tz - cz);

            if (!(isfinite(dc) && isfinite(radius) && radius > 0.0 &&
                    isfinite(abs_det) && abs_det > 0.0 &&
                    dc > near_radius_factor * radius)) {
                needs_cpu = 1;
            } else {
                double vx[4], vy[4], vz[4], coeff[4];
                #pragma unroll
                for (int k = 0; k < 4; ++k) {
                    const std::size_t idx = static_cast<std::size_t>(k) * src.source_count + s;
                    vx[k] = __ldg(&src.vertex_x[idx]);
                    vy[k] = __ldg(&src.vertex_y[idx]);
                    vz[k] = __ldg(&src.vertex_z[idx]);
                    coeff[k] = __ldg(&src.signed_coefficients_a[idx]);
                }

                DoubleDouble lo_hx{0.0, 0.0}, lo_hy{0.0, 0.0}, lo_hz{0.0, 0.0}, lo_wn{0.0, 0.0};
                DoubleDouble hi_hx{0.0, 0.0}, hi_hy{0.0, 0.0}, hi_hz{0.0, 0.0}, hi_wn{0.0, 0.0};
                const bool lo_ok = eval_tet_rule_dd(
                    vx, vy, vz, coeff, abs_det, tx, ty, tz,
                    d_low_rule_xyzw, low_npts, lo_hx, lo_hy, lo_hz, lo_wn);
                const bool hi_ok = lo_ok && eval_tet_rule_dd(
                    vx, vy, vz, coeff, abs_det, tx, ty, tz,
                    d_high_rule_xyzw, high_npts, hi_hx, hi_hy, hi_hz, hi_wn);

                if (!hi_ok) {
                    needs_cpu = 1;
                } else {
                    const double hi_x = __dadd_rn(hi_hx.hi, hi_hx.lo);
                    const double hi_y = __dadd_rn(hi_hy.hi, hi_hy.lo);
                    const double hi_z = __dadd_rn(hi_hz.hi, hi_hz.lo);
                    const double lo_x = __dadd_rn(lo_hx.hi, lo_hx.lo);
                    const double lo_y = __dadd_rn(lo_hy.hi, lo_hy.lo);
                    const double lo_z = __dadd_rn(lo_hz.hi, lo_hz.lo);
                    const double err = norm3d(hi_x - lo_x, hi_y - lo_y, hi_z - lo_z);
                    const double hi_norm = norm3d(hi_x, hi_y, hi_z);
                    const DoubleDouble wn = dd_add_d(dd_add(lo_wn, hi_wn), hi_norm);
                    const double pair_hint = 0.25 * fma(relative_tolerance, hi_norm, per_pair_atol);

                    if (isfinite(err) && err >= 0.0 &&
                            isfinite(hi_norm) &&
                            isfinite(wn.hi) && isfinite(wn.lo) && wn.hi >= 0.0 &&
                            isfinite(pair_hint) && err <= pair_hint) {
                        t_hx = dd_add(t_hx, hi_hx);
                        t_hy = dd_add(t_hy, hi_hy);
                        t_hz = dd_add(t_hz, hi_hz);
                        t_err = dd_add_d(t_err, err);
                        t_wn = dd_add(t_wn, wn);
                        if (err > t_max_err) {
                            t_max_err = err;
                        }
                        ++t_accepted_pairs;
                    } else {
                        needs_cpu = 1;
                    }
                }
            }
        }

        const unsigned int warp_mask = __ballot_sync(0xffffffffu, active && (needs_cpu != 0));
        const std::size_t word_idx = (tile_base >> 5) + static_cast<std::size_t>(warp_id);
        if (lane == 0 && word_idx < words_per_target) {
            d_cpu_mask[local_target * words_per_target + word_idx] =
                static_cast<std::uint32_t>(warp_mask);
        }
    }

    // Parallel warp-level DoubleDouble tree reduction + 4-warp block reduction.
    __shared__ DoubleDouble sh_warp_hx[kNumWarps];
    __shared__ DoubleDouble sh_warp_hy[kNumWarps];
    __shared__ DoubleDouble sh_warp_hz[kNumWarps];
    __shared__ DoubleDouble sh_warp_err[kNumWarps];
    __shared__ DoubleDouble sh_warp_wn[kNumWarps];
    __shared__ double sh_warp_max_err[kNumWarps];
    __shared__ std::uint64_t sh_warp_accepted[kNumWarps];

    const unsigned int warp_has_accepted = __ballot_sync(0xffffffffu, t_accepted_pairs != 0u);
    if (warp_has_accepted != 0u) {
        const DoubleDouble w_hx = warp_reduce_dd(t_hx, lane);
        const DoubleDouble w_hy = warp_reduce_dd(t_hy, lane);
        const DoubleDouble w_hz = warp_reduce_dd(t_hz, lane);
        const DoubleDouble w_err = warp_reduce_dd(t_err, lane);
        const DoubleDouble w_wn = warp_reduce_dd(t_wn, lane);
        const double w_max_err = warp_reduce_max(t_max_err, lane);
        const std::uint64_t w_accepted = warp_reduce_u64(t_accepted_pairs, lane);
        if (lane == 0) {
            sh_warp_hx[warp_id] = w_hx;
            sh_warp_hy[warp_id] = w_hy;
            sh_warp_hz[warp_id] = w_hz;
            sh_warp_err[warp_id] = w_err;
            sh_warp_wn[warp_id] = w_wn;
            sh_warp_max_err[warp_id] = w_max_err;
            sh_warp_accepted[warp_id] = w_accepted;
        }
    } else if (lane == 0) {
        sh_warp_hx[warp_id] = {0.0, 0.0};
        sh_warp_hy[warp_id] = {0.0, 0.0};
        sh_warp_hz[warp_id] = {0.0, 0.0};
        sh_warp_err[warp_id] = {0.0, 0.0};
        sh_warp_wn[warp_id] = {0.0, 0.0};
        sh_warp_max_err[warp_id] = 0.0;
        sh_warp_accepted[warp_id] = 0u;
    }
    __syncthreads();

    if (tid == 0) {
        DoubleDouble acc_hx{0.0, 0.0};
        DoubleDouble acc_hy{0.0, 0.0};
        DoubleDouble acc_hz{0.0, 0.0};
        DoubleDouble acc_err{0.0, 0.0};
        DoubleDouble acc_wn{0.0, 0.0};
        double max_pair_err = 0.0;
        std::uint64_t accepted_pairs = 0;

        #pragma unroll
        for (int w = 0; w < kNumWarps; ++w) {
            const std::uint64_t w_count = sh_warp_accepted[w];
            if (w_count != 0u) {
                acc_hx = dd_add(acc_hx, sh_warp_hx[w]);
                acc_hy = dd_add(acc_hy, sh_warp_hy[w]);
                acc_hz = dd_add(acc_hz, sh_warp_hz[w]);
                acc_err = dd_add(acc_err, sh_warp_err[w]);
                acc_wn = dd_add(acc_wn, sh_warp_wn[w]);
                if (sh_warp_max_err[w] > max_pair_err || isnan(sh_warp_max_err[w])) {
                    max_pair_err = sh_warp_max_err[w];
                }
                accepted_pairs += w_count;
            }
        }

        const double out_hx = __dadd_rn(acc_hx.hi, acc_hx.lo);
        const double out_hy = __dadd_rn(acc_hy.hi, acc_hy.lo);
        const double out_hz = __dadd_rn(acc_hz.hi, acc_hz.lo);
        const double out_err = dd_to_double_upward(acc_err);
        const double out_wn = dd_to_double_upward(acc_wn);
        const bool ok =
            isfinite(out_hx) && isfinite(out_hy) && isfinite(out_hz) &&
            isfinite(out_err) && out_err >= 0.0 &&
            isfinite(out_wn) && out_wn >= 0.0 &&
            isfinite(max_pair_err) && max_pair_err >= 0.0;
        if (ok) {
            d_far_h_xyz[3u * local_target + 0u] = out_hx;
            d_far_h_xyz[3u * local_target + 1u] = out_hy;
            d_far_h_xyz[3u * local_target + 2u] = out_hz;
            d_far_error_sum[local_target] = out_err;
            d_far_weighted_norm_sum[local_target] = out_wn;
            d_far_max_pair_error[local_target] = max_pair_err;
            d_far_pair_count[local_target] = accepted_pairs;
            d_far_kernel_evals[local_target] = accepted_pairs *
                static_cast<std::uint64_t>(low_npts + high_npts);
            d_target_full_cpu[local_target] = 0;
        } else {
            d_far_h_xyz[3u * local_target + 0u] = 0.0;
            d_far_h_xyz[3u * local_target + 1u] = 0.0;
            d_far_h_xyz[3u * local_target + 2u] = 0.0;
            d_far_error_sum[local_target] = 0.0;
            d_far_weighted_norm_sum[local_target] = 0.0;
            d_far_max_pair_error[local_target] = 0.0;
            d_far_pair_count[local_target] = 0;
            d_far_kernel_evals[local_target] = 0;
            d_target_full_cpu[local_target] = 1;
        }
    }
}

bool validate_host_inputs(
    const GpuDirectTetraSourceHostData &sources,
    const double *target_xyz,
    std::size_t target_count,
    const double *low_rule_xyzw,
    int low_npts,
    const double *high_rule_xyzw,
    int high_npts,
    double near_radius_factor,
    double relative_tolerance,
    double absolute_tolerance_apm,
    std::string &error)
{
    const std::size_t n = sources.source_count;
    if (n > static_cast<std::size_t>(std::numeric_limits<std::uint32_t>::max())) {
        error = "direct tetrahedral Oersted CUDA source count exceeds uint32 range";
        return false;
    }
    if (sources.vertex_x.size() != 4u * n ||
            sources.vertex_y.size() != 4u * n ||
            sources.vertex_z.size() != 4u * n ||
            sources.signed_coefficients_a.size() != 4u * n ||
            sources.center_x.size() != n ||
            sources.center_y.size() != n ||
            sources.center_z.size() != n ||
            sources.bounding_radius.size() != n ||
            sources.volume.size() != n ||
            sources.abs_det.size() != n) {
        error = "direct tetrahedral Oersted CUDA source SoA host buffers have inconsistent sizes";
        return false;
    }
    if (target_count > 0 && target_xyz == nullptr) {
        error = "direct tetrahedral Oersted CUDA target buffer is null";
        return false;
    }
    if (low_npts <= 0 || high_npts <= 0 ||
            low_rule_xyzw == nullptr || high_rule_xyzw == nullptr) {
        error = "direct tetrahedral Oersted CUDA quadrature rule buffers are invalid";
        return false;
    }
    if (!(std::isfinite(near_radius_factor) && near_radius_factor >= 1.0 &&
            std::isfinite(relative_tolerance) && relative_tolerance >= 0.0 &&
            std::isfinite(absolute_tolerance_apm) && absolute_tolerance_apm >= 0.0)) {
        error = "direct tetrahedral Oersted CUDA tolerances or near-radius factor are invalid";
        return false;
    }
    return true;
}

} // namespace

bool fullmag_cuda_direct_tetra_evaluate_root_farfield(
    const GpuDirectTetraSourceHostData &sources,
    const double *target_xyz,
    std::size_t target_count,
    const double *low_rule_xyzw,
    int low_npts,
    const double *high_rule_xyzw,
    int high_npts,
    double near_radius_factor,
    double relative_tolerance,
    double absolute_tolerance_apm,
    GpuDirectTetraTargetResult &out,
    std::string &error)
{
    out = GpuDirectTetraTargetResult{};
    error.clear();

    if (!validate_host_inputs(sources, target_xyz, target_count,
            low_rule_xyzw, low_npts, high_rule_xyzw, high_npts,
            near_radius_factor, relative_tolerance, absolute_tolerance_apm, error)) {
        return false;
    }

    int device_count = 0;
    const cudaError_t dev_status = cudaGetDeviceCount(&device_count);
    if (dev_status != cudaSuccess || device_count <= 0) {
        error = dev_status != cudaSuccess
            ? std::string("direct tetrahedral Oersted CUDA device query failed: ") +
                cudaGetErrorString(dev_status)
            : "direct tetrahedral Oersted GPU hybrid policy found no CUDA device";
        return false;
    }

    int current_device = 0;
    if (!check_cuda(cudaGetDevice(&current_device), "query active CUDA device", error)) {
        return false;
    }

    out.far_h_xyz_apm.assign(3u * target_count, 0.0);
    out.far_error_sum_apm.assign(target_count, 0.0);
    out.far_weighted_norm_sum_apm.assign(target_count, 0.0);
    out.far_max_pair_error_apm.assign(target_count, 0.0);
    out.far_pair_count.assign(target_count, 0);
    out.far_kernel_evaluations.assign(target_count, 0);
    out.cpu_pair_offsets.assign(target_count + 1u, 0);
    out.target_requires_full_cpu_fallback.assign(target_count, 0);

    if (target_count == 0 || sources.source_count == 0) {
        return true;
    }

    const ContentHash128 geom_hash = compute_geometry_hash(sources);
    const ContentHash128 coeff_hash = compute_coeff_hash(sources);
    const ContentHash128 rules_hash =
        compute_rules_hash(low_rule_xyzw, low_npts, high_rule_xyzw, high_npts);

    std::lock_guard<std::mutex> lock(workspace_mutex());
    PersistentGpuWorkspace &ws = global_workspace();
    if (!ws.ensure_stream(current_device, error)) {
        return false;
    }

    struct StreamCleanupGuard {
        PersistentGpuWorkspace &workspace;
        bool active = true;
        ~StreamCleanupGuard()
        {
            if (active && workspace.stream != nullptr) {
                (void)cudaStreamSynchronize(workspace.stream);
                workspace.invalidate_fingerprints();
            }
        }
    } cleanup_guard{ws, true};

    std::uint64_t *alloc_counter = &ws.stats.device_allocations;

    const bool geom_hit = ws.geom_valid &&
        ws.geom_source_count == sources.source_count &&
        ws.geom_hash == geom_hash;
    if (!geom_hit) {
        ws.geom_valid = false;
        if (!ws.d_vx.upload_async(sources.vertex_x.data(), sources.vertex_x.size(),
                    ws.stream, "vertex_x", error, alloc_counter) ||
                !ws.d_vy.upload_async(sources.vertex_y.data(), sources.vertex_y.size(),
                    ws.stream, "vertex_y", error, alloc_counter) ||
                !ws.d_vz.upload_async(sources.vertex_z.data(), sources.vertex_z.size(),
                    ws.stream, "vertex_z", error, alloc_counter) ||
                !ws.d_cx.upload_async(sources.center_x.data(), sources.center_x.size(),
                    ws.stream, "center_x", error, alloc_counter) ||
                !ws.d_cy.upload_async(sources.center_y.data(), sources.center_y.size(),
                    ws.stream, "center_y", error, alloc_counter) ||
                !ws.d_cz.upload_async(sources.center_z.data(), sources.center_z.size(),
                    ws.stream, "center_z", error, alloc_counter) ||
                !ws.d_radius.upload_async(sources.bounding_radius.data(),
                    sources.bounding_radius.size(), ws.stream, "bounding_radius", error,
                    alloc_counter) ||
                !ws.d_abs_det.upload_async(sources.abs_det.data(), sources.abs_det.size(),
                    ws.stream, "abs_det", error, alloc_counter)) {
            return false;
        }
        ws.geom_valid = true;
        ws.geom_source_count = sources.source_count;
        ws.geom_hash = geom_hash;
        ++ws.stats.source_geometry_uploads;
    }

    const bool coeff_hit = ws.coeff_valid &&
        ws.coeff_source_count == sources.source_count &&
        ws.coeff_hash == coeff_hash;
    if (!coeff_hit) {
        ws.coeff_valid = false;
        if (!ws.d_coeff.upload_async(sources.signed_coefficients_a.data(),
                sources.signed_coefficients_a.size(), ws.stream,
                "signed_coefficients_a", error, alloc_counter)) {
            return false;
        }
        ws.coeff_valid = true;
        ws.coeff_source_count = sources.source_count;
        ws.coeff_hash = coeff_hash;
        ++ws.stats.source_coeff_uploads;
    }

    const bool rules_hit = ws.rules_valid &&
        ws.cached_low_npts == low_npts &&
        ws.cached_high_npts == high_npts &&
        ws.rules_hash == rules_hash;
    if (!rules_hit) {
        ws.rules_valid = false;
        if (!ws.d_low_rule.upload_async(low_rule_xyzw,
                    static_cast<std::size_t>(low_npts) * 4u, ws.stream,
                    "low_rule", error, alloc_counter) ||
                !ws.d_high_rule.upload_async(high_rule_xyzw,
                    static_cast<std::size_t>(high_npts) * 4u, ws.stream,
                    "high_rule", error, alloc_counter)) {
            return false;
        }
        ws.rules_valid = true;
        ws.cached_low_npts = low_npts;
        ws.cached_high_npts = high_npts;
        ws.rules_hash = rules_hash;
        ++ws.stats.rule_uploads;
    }

    const GpuSourceDeviceViews src_views{
        ws.d_vx.get(), ws.d_vy.get(), ws.d_vz.get(), ws.d_coeff.get(),
        ws.d_cx.get(), ws.d_cy.get(), ws.d_cz.get(), ws.d_radius.get(), ws.d_abs_det.get(),
        sources.source_count};

    const std::size_t words_per_target = (sources.source_count + 31u) / 32u;
    const std::size_t mask_bytes_per_target = words_per_target * sizeof(std::uint32_t);
    const std::size_t max_batch_by_mask = std::max<std::size_t>(
        1u, kMaxCpuMaskBatchBytes / std::max<std::size_t>(1u, mask_bytes_per_target));
    const std::size_t max_batch = std::min<std::size_t>(
        target_count, std::min<std::size_t>(kMaxGridBlocksPerLaunch, max_batch_by_mask));

    if (!ws.d_targets.ensure_capacity(3u * max_batch, "targets", error, alloc_counter) ||
            !ws.d_far_h_xyz.ensure_capacity(3u * max_batch, "far_h_xyz", error, alloc_counter) ||
            !ws.d_far_error_sum.ensure_capacity(max_batch, "far_error_sum", error, alloc_counter) ||
            !ws.d_far_wn_sum.ensure_capacity(
                max_batch, "far_weighted_norm_sum", error, alloc_counter) ||
            !ws.d_far_max_err.ensure_capacity(
                max_batch, "far_max_pair_error", error, alloc_counter) ||
            !ws.d_far_pair_count.ensure_capacity(
                max_batch, "far_pair_count", error, alloc_counter) ||
            !ws.d_far_kernel_evals.ensure_capacity(
                max_batch, "far_kernel_evals", error, alloc_counter) ||
            !ws.d_cpu_mask.ensure_capacity(
                max_batch * words_per_target, "cpu_mask", error, alloc_counter) ||
            !ws.d_target_full_cpu.ensure_capacity(
                max_batch, "target_full_cpu", error, alloc_counter)) {
        return false;
    }

    const std::size_t required_mask_words = max_batch * words_per_target;
    if (ws.h_cpu_mask.size() < required_mask_words) {
        ws.h_cpu_mask.resize(required_mask_words);
    }

    for (std::size_t target_offset = 0; target_offset < target_count;
            target_offset += max_batch) {
        const std::size_t batch_count = std::min(max_batch, target_count - target_offset);

        if (!check_cuda(
                cudaMemcpyAsync(ws.d_targets.get(), target_xyz + 3u * target_offset,
                    3u * batch_count * sizeof(double), cudaMemcpyHostToDevice, ws.stream),
                "upload target batch", error)) {
            return false;
        }

        direct_tetra_root_farfield_kernel<<<
            static_cast<unsigned int>(batch_count),
            static_cast<unsigned int>(kFarFieldBlockSize),
            0,
            ws.stream>>>(
                src_views,
                ws.d_targets.get(),
                batch_count,
                ws.d_low_rule.get(),
                low_npts,
                ws.d_high_rule.get(),
                high_npts,
                near_radius_factor,
                relative_tolerance,
                absolute_tolerance_apm,
                words_per_target,
                ws.d_far_h_xyz.get(),
                ws.d_far_error_sum.get(),
                ws.d_far_wn_sum.get(),
                ws.d_far_max_err.get(),
                ws.d_far_pair_count.get(),
                ws.d_far_kernel_evals.get(),
                ws.d_cpu_mask.get(),
                ws.d_target_full_cpu.get());

        if (!check_cuda(cudaGetLastError(), "launch direct_tetra_root_farfield_kernel", error)) {
            return false;
        }

        if (!check_cuda(
                cudaMemcpyAsync(out.far_h_xyz_apm.data() + 3u * target_offset,
                    ws.d_far_h_xyz.get(), 3u * batch_count * sizeof(double),
                    cudaMemcpyDeviceToHost, ws.stream), "download far_h_xyz", error) ||
                !check_cuda(
                    cudaMemcpyAsync(out.far_error_sum_apm.data() + target_offset,
                        ws.d_far_error_sum.get(), batch_count * sizeof(double),
                        cudaMemcpyDeviceToHost, ws.stream), "download far_error_sum", error) ||
                !check_cuda(
                    cudaMemcpyAsync(out.far_weighted_norm_sum_apm.data() + target_offset,
                        ws.d_far_wn_sum.get(), batch_count * sizeof(double),
                        cudaMemcpyDeviceToHost, ws.stream),
                    "download far_weighted_norm_sum", error) ||
                !check_cuda(
                    cudaMemcpyAsync(out.far_max_pair_error_apm.data() + target_offset,
                        ws.d_far_max_err.get(), batch_count * sizeof(double),
                        cudaMemcpyDeviceToHost, ws.stream), "download far_max_pair_error", error) ||
                !check_cuda(
                    cudaMemcpyAsync(out.far_pair_count.data() + target_offset,
                        ws.d_far_pair_count.get(), batch_count * sizeof(std::uint64_t),
                        cudaMemcpyDeviceToHost, ws.stream), "download far_pair_count", error) ||
                !check_cuda(
                    cudaMemcpyAsync(out.far_kernel_evaluations.data() + target_offset,
                        ws.d_far_kernel_evals.get(), batch_count * sizeof(std::uint64_t),
                        cudaMemcpyDeviceToHost, ws.stream),
                    "download far_kernel_evaluations", error) ||
                !check_cuda(
                    cudaMemcpyAsync(out.target_requires_full_cpu_fallback.data() + target_offset,
                        ws.d_target_full_cpu.get(), batch_count * sizeof(std::uint8_t),
                        cudaMemcpyDeviceToHost, ws.stream), "download target_full_cpu", error) ||
                !check_cuda(
                    cudaMemcpyAsync(ws.h_cpu_mask.data(),
                        ws.d_cpu_mask.get(),
                        batch_count * words_per_target * sizeof(std::uint32_t),
                        cudaMemcpyDeviceToHost, ws.stream), "download cpu_mask", error)) {
            return false;
        }

        // Single stream synchronization per batch after kernel + all 8 async D2H copies.
        if (!check_cuda(cudaStreamSynchronize(ws.stream),
                "synchronize direct_tetra_root_farfield batch", error)) {
            return false;
        }

        for (std::size_t local_t = 0; local_t < batch_count; ++local_t) {
            const std::size_t global_t = target_offset + local_t;
            if (out.target_requires_full_cpu_fallback[global_t] == 0) {
                const std::uint32_t *row_mask =
                    ws.h_cpu_mask.data() + local_t * words_per_target;
                for (std::size_t word = 0; word < words_per_target; ++word) {
                    std::uint32_t bits = row_mask[word];
                    if (bits == 0u) {
                        continue;
                    }
                    const std::size_t base_s = word * 32u;
                    while (bits != 0u) {
#if defined(__GNUC__) || defined(__clang__)
                        const int bit = __builtin_ctz(bits);
#else
                        const std::uint32_t lsb = bits & (~bits + 1u);
                        int bit = 0;
                        std::uint32_t shifted = lsb;
                        while ((shifted & 1u) == 0u) {
                            shifted >>= 1u;
                            ++bit;
                        }
#endif
                        const std::size_t s = base_s + static_cast<std::size_t>(bit);
                        if (s < sources.source_count) {
                            out.cpu_pair_sources.push_back(static_cast<std::uint32_t>(s));
                        }
                        bits &= (bits - 1u);
                    }
                }
            }
            out.cpu_pair_offsets[global_t + 1u] =
                static_cast<std::uint64_t>(out.cpu_pair_sources.size());
        }
    }

    ++ws.stats.evaluation_calls;
    cleanup_guard.active = false;
    return true;
}

void fullmag_cuda_direct_tetra_release_workspace()
{
    std::lock_guard<std::mutex> lock(workspace_mutex());
    global_workspace().release_all();
}

GpuDirectTetraWorkspaceStats fullmag_cuda_direct_tetra_workspace_stats()
{
    std::lock_guard<std::mutex> lock(workspace_mutex());
    return global_workspace().stats;
}

} // namespace fullmag::fem::oersted
