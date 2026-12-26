#include "distributed_fft.hpp"
#include "context.hpp"

#include <algorithm>
#include <chrono>
#include <climits>
#include <memory>
#include <stdexcept>
#include <vector>

namespace fullmag {
namespace fdm {
namespace {

using Complex = cufftDoubleComplex;

void check(cudaError_t result, const char *what) {
    if (result != cudaSuccess) {
        throw std::runtime_error(std::string(what) + ": " + cudaGetErrorString(result));
    }
}

void check(cufftResult result, const char *what) {
    if (result != CUFFT_SUCCESS) {
        throw std::runtime_error(std::string(what) + ": cuFFT " + std::to_string(result));
    }
}

struct Range {
    int first, count;
};

Range split(int extent, int parts, int i) {
    const int extra = extent % parts;
    return {i * (extent / parts) + std::min(i, extra), extent / parts + (i < extra)};
}

struct Part {
    int device = 0;
    Range y{}, kx{};
    cudaStream_t stream = nullptr;
    cufftHandle forward = 0, inverse = 0, vertical = 0;
    Complex *rows = nullptr;    // [3][local y][all kx] or in-place padded reals
    Complex *panel = nullptr;   // [3][all y][local kx]
    Complex *tensor = nullptr;  // [xx, yy, zz, xy, xz, yz][all ky][local kx]
};

// Direct UVA loads/stores on enabled peers. No pageable or pinned host staging.
// The same rectangular copy handles redistribution in either direction.
__global__ void copy_rectangle(
    Complex *dst, int dst_pitch, const Complex *src, int src_pitch,
    int width, int height)
{
    const int x = blockIdx.x * blockDim.x + threadIdx.x;
    if (x >= width) return;
    for (int y = blockIdx.y; y < height; y += gridDim.y) {
        dst[y * dst_pitch + x] = src[y * src_pitch + x];
    }
}

void transfer(
    Complex *dst, int dst_pitch, const Complex *src, int src_pitch,
    int width, int height, cudaStream_t stream)
{
    const dim3 grid((width + 127) / 128, std::min(height, 65535));
    copy_rectangle<<<grid, 128, 0, stream>>>(dst, dst_pitch, src, src_pitch, width, height);
    check(cudaGetLastError(), "copy demag FFT rectangle");
}

void make_plan(
    Context &ctx, cufftHandle &plan, cudaStream_t stream, cufftType type,
    int length, int batch, int in_embed, int out_embed,
    int stride, int in_dist, int out_dist)
{
    check(context_gpu_workspace_cufft_create(ctx, &plan), "create partition FFT plan");
    size_t work_size = 0;
    check(cufftMakePlanMany(plan, 1, &length, &in_embed, stride, in_dist,
                            &out_embed, stride, out_dist, type, batch, &work_size),
          "plan partition FFT");
    check(cufftSetStream(plan, stream), "bind partition FFT stream");
}

void transform_y(Part &p, int ny, int direction) {
    for (int axis = 0; axis < 3; ++axis) {
        auto *field = p.panel + axis * size_t(ny) * p.kx.count;
        check(cufftExecZ2Z(p.vertical, field, field, direction), "demag FFT along y");
    }
}

} // namespace

// Owned by a dedicated Heun handle or a field-only run. Allocation, peer setup,
// tensor distribution and planning precede the warm-up and timed evaluations.
struct DistributedFFT2D {
    Context &ctx;
    const int ny, half;
    std::vector<Part> parts;
    bool enabled[4][4]{};
    bool failed = false;
    int peer_pairs = 0;

    DistributedFFT2D(Context &context, int count)
        : ctx(context), ny(ctx.fft_ny), half(ctx.fft_half_nx), parts(count) {}
    DistributedFFT2D(const DistributedFFT2D &) = delete;
    DistributedFFT2D &operator=(const DistributedFFT2D &) = delete;

    ~DistributedFFT2D() {
        // On partial setup or execution failure, drain every reader before
        // releasing any peer-visible storage. Keep the original error.
        for (auto &p : parts) {
            if (p.stream && cudaSetDevice(p.device) == cudaSuccess)
                cudaStreamSynchronize(p.stream);
        }
        for (auto &p : parts) {
            if (cudaSetDevice(p.device) != cudaSuccess) continue;
            if (p.forward) cufftDestroy(p.forward);
            if (p.inverse) cufftDestroy(p.inverse);
            if (p.vertical) cufftDestroy(p.vertical);
            if (p.rows) context_gpu_workspace_cuda_free(ctx, p.rows);
            if (p.stream) cudaStreamDestroy(p.stream);
        }
        for (int i = 0; i < 4; ++i) {
            for (int j = 0; j < 4; ++j) {
                if (enabled[i][j] && cudaSetDevice(i) == cudaSuccess)
                    cudaDeviceDisablePeerAccess(j);
            }
        }
        cudaSetDevice(0);
    }

    void synchronize() {
        for (auto &p : parts) {
            check(cudaSetDevice(p.device), "select FFT device");
            check(cudaStreamSynchronize(p.stream), "complete demag FFT stage");
        }
        check(cudaSetDevice(0), "restore primary FFT device");
    }

    void connect(int devices) {
        int visible = 0;
        check(cudaGetDeviceCount(&visible), "count visible GPUs");
        if (devices > visible) throw std::runtime_error("insufficient visible GPUs for demag FFT");
        for (int i = 0; i < devices; ++i) {
            check(cudaSetDevice(i), "select FFT peer");
            for (int j = 0; j < devices; ++j) {
                if (i == j) continue;
                int accessible = 0;
                check(cudaDeviceCanAccessPeer(&accessible, i, j), "query FFT peer access");
                if (!accessible) {
                    throw std::runtime_error("demag FFT requires P2P from GPU " +
                                             std::to_string(i) + " to " + std::to_string(j));
                }
                const auto status = cudaDeviceEnablePeerAccess(j, 0);
                if (status == cudaErrorPeerAccessAlreadyEnabled) {
                    cudaGetLastError(); // Do not disable peer access owned by the caller.
                } else {
                    check(status, "enable FFT peer access");
                    enabled[i][j] = true;
                }
                ++peer_pairs;
            }
        }
    }

    void prepare(int devices) {
        connect(devices);
        const int nx = ctx.fft_nx;
        const int count = static_cast<int>(parts.size());
        const auto &k = ctx.demag_kernel;
        const void *spectra[] = {k.xx, k.yy, k.zz, k.xy, k.xz, k.yz};
        for (int i = 0; i < count; ++i) {
            auto &p = parts[i];
            p.device = devices == 1 ? 0 : i;
            p.y = split(ny, count, i);
            p.kx = split(half, count, i);
            check(cudaSetDevice(p.device), "select FFT partition");
            check(cudaStreamCreateWithFlags(&p.stream, cudaStreamNonBlocking), "create FFT stream");
            const size_t row_size = size_t(p.y.count) * half;
            const size_t panel_size = size_t(ny) * p.kx.count;
            check(context_gpu_workspace_cuda_malloc(
                      ctx, &p.rows, (3 * row_size + 9 * panel_size) * sizeof(Complex)),
                  "allocate demag FFT partition");
            p.panel = p.rows + 3 * row_size;
            p.tensor = p.panel + 3 * panel_size;
            make_plan(ctx, p.forward, p.stream, CUFFT_D2Z, nx, 3 * p.y.count,
                      2 * half, half, 1, 2 * half, half);
            make_plan(ctx, p.inverse, p.stream, CUFFT_Z2D, nx, 3 * p.y.count,
                      half, 2 * half, 1, half, 2 * half);
            // Consecutive transforms start one complex value apart. A column
            // advances by the width of this panel, including uneven remainders.
            make_plan(ctx, p.vertical, p.stream, CUFFT_Z2Z, ny, p.kx.count,
                      ny, ny, p.kx.count, 1, 1);
            for (int a = 0; a < 6; ++a) {
                transfer(p.tensor + a * panel_size, p.kx.count,
                         static_cast<const Complex *>(spectra[a]) + p.kx.first, half,
                         p.kx.count, ny, p.stream);
            }
        }
        synchronize();
    }

    // In both directions the destination GPU pulls a disjoint rectangle
    // from each source. All producers finish before any consumer starts.
    void redistribute(Part &dst, bool to_columns) {
        for (const auto &src : parts) {
            const Part &r = to_columns ? src : dst;
            const Part &c = to_columns ? dst : src;
            for (int a = 0; a < 3; ++a) {
                auto *row = r.rows + size_t(a) * r.y.count * half + c.kx.first;
                auto *column = c.panel + (size_t(a) * ny + r.y.first) * c.kx.count;
                if (to_columns) {
                    transfer(column, c.kx.count, row, half, c.kx.count, r.y.count, dst.stream);
                } else {
                    transfer(row, half, column, c.kx.count, c.kx.count, r.y.count, dst.stream);
                }
            }
        }
    }

    void move_rows(Part &p, bool scatter) {
        void *base[] = {ctx.fft_x, ctx.fft_y, ctx.fft_z};
        for (int a = 0; a < 3; ++a) {
            auto *global = static_cast<Complex *>(base[a]) + size_t(p.y.first) * half;
            auto *local = p.rows + size_t(a) * p.y.count * half;
            transfer(scatter ? local : global, half, scatter ? global : local, half,
                     half, p.y.count, p.stream);
        }
    }

    void convolve() {
        check(cudaStreamSynchronize(context_compute_stream(ctx)), "finish packing demag input");
        for (auto &p : parts) {
            check(cudaSetDevice(p.device), "select row owner");
            move_rows(p, true);
            check(cufftExecD2Z(p.forward, reinterpret_cast<double *>(p.rows), p.rows),
                  "forward demag FFT along x");
        }
        synchronize();
        for (auto &p : parts) {
            check(cudaSetDevice(p.device), "select column owner");
            redistribute(p, true);
            transform_y(p, ny, CUFFT_FORWARD);
            launch_partition_tensor_fp64(p.panel, p.tensor, ny * p.kx.count, p.stream);
            check(cudaGetLastError(), "multiply partition demag tensor");
            transform_y(p, ny, CUFFT_INVERSE);
        }
        synchronize();
        for (auto &p : parts) {
            check(cudaSetDevice(p.device), "select inverse row owner");
            redistribute(p, false);
            check(cufftExecZ2D(p.inverse, p.rows, reinterpret_cast<double *>(p.rows)),
                  "inverse demag FFT along x");
            move_rows(p, false);
        }
        synchronize();
    }
};

bool execute_distributed_fft_2d(Context &ctx, DistributedFFT2D &plan) {
    try {
        if (plan.failed) throw std::runtime_error("distributed FFT failed earlier, recreate the handle");
        plan.convolve();
        if (ctx.distributed_fft_2d == &plan) ++ctx.distributed_fft_evaluations;
        return true;
    } catch (const std::exception &e) {
        // A partial redistribution may still be reading GPU 0. Drain all
        // peers before releasing the step transaction or reusing its buffers.
        plan.failed = true;
        for (auto &p : plan.parts) {
            if (p.stream && cudaSetDevice(p.device) == cudaSuccess)
                cudaStreamSynchronize(p.stream);
        }
        cudaSetDevice(0);
        ctx.last_error = e.what();
        return false;
    }
}

static bool validate_fft_setup(Context &ctx, int parts, std::string &error) {
    const auto &k = ctx.demag_kernel;
    if (ctx.distributed_fft_2d || !ctx.last_error.empty() || !ctx.enable_demag || !ctx.has_demag_tensor_kernel ||
        !ctx.thin_film_2d_demag || ctx.nz != 1 || ctx.fft_nz != 1 ||
        ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE || ctx.has_multilayer_plan_v2 ||
        ctx.demag_z_slab_active || ctx.adaptive_graph_capture_active || ctx.gpu_workspace_step_active ||
        !ctx.fft_plan_valid || !ctx.fft_plan_inv_valid || !ctx.fft_x || !ctx.fft_y || !ctx.fft_z ||
        !k.xx || !k.yy || !k.zz || !k.xy || !k.xz || !k.yz ||
        ctx.fft_half_nx < unsigned(parts) || ctx.fft_ny < unsigned(parts) ||
        ctx.fft_real_stride > INT_MAX - 256 || ctx.fft_ny > INT_MAX / 3) {
        error = ctx.last_error.empty() ? "demag FFT requires an idle FP64 thin-film tensor plan "
                                         "with nonempty row and column partitions" : ctx.last_error;
        return false;
    }
    try {
        int current = -1;
        check(cudaGetDevice(&current), "query primary GPU");
        cudaPointerAttributes attributes{};
        check(cudaPointerGetAttributes(&attributes, ctx.fft_x), "query demag buffer owner");
        if (current != 0 || attributes.device != 0) {
            error = "demag FFT requires the handle and current device on visible GPU 0";
            return false;
        }
        cudaStreamCaptureStatus capture{};
        const auto stream = context_compute_stream(ctx);
        check(cudaStreamIsCapturing(stream, &capture), "query demag stream capture");
        if (capture != cudaStreamCaptureStatusNone) {
            error = "distributed demag FFT does not support graph capture";
            return false;
        }
        check(cudaDeviceSynchronize(), "finish preparing primary demag workspace");
        return true;
    } catch (const std::exception &e) {
        error = e.what();
        return false;
    }
}

bool enable_distributed_heun_2d(
    fullmag_fdm_backend *handle, int devices, int parts, std::string &error)
{
    error.clear();
    if (!handle || (parts != 2 && parts != 4) || (devices != 1 && devices != parts)) {
        error = "expected a dedicated handle and two or four matching GPUs/parts, or one test GPU";
        return false;
    }
    auto &ctx = *reinterpret_cast<Context *>(handle);
    if (ctx.integrator != FULLMAG_FDM_INTEGRATOR_HEUN || ctx.static_field_probe ||
        ctx.adaptive_enabled || ctx.step_count != 0 || ctx.accepted_step_pending) {
        error = "distributed demag requires fixed-step Heun before the first step";
        return false;
    }
    if (!validate_fft_setup(ctx, parts, error)) return false;
    try {
        auto plan = std::make_unique<DistributedFFT2D>(ctx, parts);
        plan->prepare(devices);
        context_invalidate_observables(ctx);
        context_mark_gpu_workspace_setup_complete(ctx);
        ctx.distributed_fft_peer_pairs = plan->peer_pairs;
        ctx.distributed_fft_2d = plan.release();
        return true;
    } catch (const std::exception &e) {
        error = e.what();
        return false;
    }
}

void release_distributed_fft_2d(Context &ctx) {
    delete ctx.distributed_fft_2d;
    ctx.distributed_fft_2d = nullptr;
    ctx.distributed_fft_peer_pairs = 0;
}

bool measure_demag_fft_2d(
    fullmag_fdm_backend *handle, int devices, int parts, int repetitions,
    double *out_xyz, double &seconds_per_field, std::string &error)
{
    error.clear();
    seconds_per_field = 0;
    if (!handle || !out_xyz || repetitions < 1 ||
        (parts != 1 && parts != 2 && parts != 4) || (devices != 1 && devices != parts)) {
        error = "expected a handle, output, positive repetitions and 1, 2 or 4 matching GPUs/parts";
        return false;
    }
    auto &ctx = *reinterpret_cast<Context *>(handle);
    if (!validate_fft_setup(ctx, parts, error)) return false;
    try {
        const auto stream = context_compute_stream(ctx);
        DistributedFFT2D plan(ctx, parts == 1 ? 0 : parts);
        if (parts > 1) plan.prepare(devices);
        context_invalidate_observables(ctx);
        const auto evaluate = [&]() {
            launch_demag_field_fp64_with_plan(ctx, parts == 1 ? nullptr : &plan);
            if (!ctx.last_error.empty()) throw std::runtime_error(ctx.last_error);
            check(cudaStreamSynchronize(stream), "complete demag field");
        };
        evaluate();
        using Clock = std::chrono::steady_clock;
        const auto start = Clock::now();
        for (int i = 0; i < repetitions; ++i) evaluate();
        seconds_per_field = std::chrono::duration<double>(Clock::now() - start).count() / repetitions;

        // Only qualification reads the field back. Exclude readback and
        // layout conversion from both the stock and distributed timings.
        const void *field[] = {ctx.h_demag.x, ctx.h_demag.y, ctx.h_demag.z};
        std::vector<double> component(ctx.cell_count);
        for (int a = 0; a < 3; ++a) {
            check(fullmag_fdm_receipt_cuda_memcpy(
                      ctx, component.data(), field[a], component.size() * sizeof(double),
                      cudaMemcpyDeviceToHost), "read back demag field");
            for (size_t i = 0; i < component.size(); ++i) out_xyz[3 * i + a] = component[i];
        }
        return true;
    } catch (const std::exception &e) {
        error = ctx.last_error.empty() ? e.what() : ctx.last_error;
        return false;
    }
}

} // namespace fdm
} // namespace fullmag
