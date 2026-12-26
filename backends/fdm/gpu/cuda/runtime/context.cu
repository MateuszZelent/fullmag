/*
 * context.cu — CUDA device memory management for the FDM backend.
 *
 * Handles allocation, upload, download of SoA device buffers.
 * AoS ↔ SoA conversion happens at the host/device boundary.
 */

#include "context.hpp"
#include "../demag/distributed_fft.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "fullmag_time_expression.h"

#include <cuda_runtime.h>
#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <map>
#include <new>
#include <type_traits>
#include <vector>

namespace fullmag {
namespace fdm {

static uint64_t steady_clock_now_ns() {
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(
        std::chrono::steady_clock::now().time_since_epoch()).count());
}

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);
extern void set_cufft_error(Context &ctx, const char *operation, cufftResult err);
extern void launch_exchange_field_fp64(Context &ctx);
extern void launch_exchange_field_fp32(Context &ctx);
extern void launch_demag_field_fp64(Context &ctx);
extern void launch_demag_field_fp32(Context &ctx);
extern void launch_anisotropy_field_fp64(Context &ctx);
extern void launch_anisotropy_field_fp32(Context &ctx);
extern void launch_effective_field_fp64(Context &ctx, double evaluation_time);
extern void launch_effective_field_fp32(Context &ctx, double evaluation_time);
extern void launch_newell_compute_spectra_fp64(Context &ctx);
extern void launch_newell_compute_spectra_fp32(Context &ctx);
extern bool launch_multilayer_dmi_field_fp64(Context &ctx);
extern bool launch_multilayer_dmi_field_fp32(Context &ctx);
extern bool launch_rotated_interfacial_dmi_field_fp64(Context &ctx);
extern bool launch_rotated_interfacial_dmi_field_fp32(Context &ctx);
extern bool launch_multilayer_anisotropy_field_fp64(Context &ctx);
extern bool launch_multilayer_anisotropy_field_fp32(Context &ctx);
extern void launch_multilayer_exchange_field_fp64(Context &ctx);
extern void launch_multilayer_exchange_field_fp32(Context &ctx);
extern bool launch_multilayer_mtj_field_fp64(Context &ctx);
extern bool launch_multilayer_mtj_field_fp32(Context &ctx);
extern bool launch_multilayer_effective_field_fp64(Context &ctx);
extern bool launch_multilayer_effective_field_fp32(Context &ctx);
extern bool launch_energy_density_observable(
    Context &ctx,
    fullmag_fdm_observable observable);

cudaError_t fullmag_fdm_receipt_cuda_memcpy(
    Context &ctx,
    void *destination,
    const void *source,
    size_t bytes,
    cudaMemcpyKind kind)
{
    const cudaError_t status = ::cudaMemcpy(destination, source, bytes, kind);
    if (status == cudaSuccess) {
        if (kind == cudaMemcpyHostToDevice) {
            fullmag_fdm_record_cuda_transfer_success(ctx, true, bytes);
        } else if (kind == cudaMemcpyDeviceToHost) {
            fullmag_fdm_record_cuda_transfer_success(ctx, false, bytes);
        }
    }
    return status;
}

cudaError_t fullmag_fdm_receipt_cuda_memcpy_async(
    Context &ctx,
    void *destination,
    const void *source,
    size_t bytes,
    cudaMemcpyKind kind,
    cudaStream_t stream)
{
    const cudaError_t status =
        ::cudaMemcpyAsync(destination, source, bytes, kind, stream);
    if (status == cudaSuccess) {
        if (kind == cudaMemcpyHostToDevice) {
            fullmag_fdm_record_cuda_transfer_success(ctx, true, bytes);
        }
    }
    return status;
}

cudaError_t context_gpu_workspace_cuda_malloc_raw(
    Context &ctx,
    void **destination,
    size_t bytes)
{
    size_t free_device_bytes = 0;
    size_t total_device_bytes = 0;
    const cudaError_t query_status =
        ::cudaMemGetInfo(&free_device_bytes, &total_device_bytes);
    if (query_status != cudaSuccess) {
        ctx.last_error =
            "fdm_gpu_workspace_memory_query_failed: cuda_error=" +
            std::to_string(static_cast<int>(query_status));
        return query_status;
    }
    // Match the production transport solvers: keep either 256 MiB or 5% of
    // device capacity outside this workspace allocation, whichever is larger.
    constexpr uint64_t minimum_safety_reserve =
        uint64_t{256} * 1024 * 1024;
    const uint64_t proportional_reserve =
        static_cast<uint64_t>(total_device_bytes) / 20;
    const uint64_t safety_reserve =
        std::max(minimum_safety_reserve, proportional_reserve);
    const uint64_t free_bytes = static_cast<uint64_t>(free_device_bytes);
    const uint64_t usable_device_bytes =
        free_bytes > safety_reserve ? free_bytes - safety_reserve : 0;
    const uint64_t required_new_bytes = static_cast<uint64_t>(bytes);
    if (required_new_bytes > usable_device_bytes) {
        ctx.last_error =
            "fdm_gpu_workspace_oom_preflight: required_new_bytes=" +
            std::to_string(required_new_bytes) +
            " usable_device_bytes=" + std::to_string(usable_device_bytes) +
            " free_device_bytes=" + std::to_string(free_bytes) +
            " total_device_bytes=" +
            std::to_string(static_cast<uint64_t>(total_device_bytes)) +
            " safety_reserve_bytes=" + std::to_string(safety_reserve);
        return cudaErrorMemoryAllocation;
    }
    const cudaError_t status = ::cudaMalloc(destination, bytes);
    if (status == cudaSuccess) {
        context_note_gpu_workspace_allocation(ctx, *destination, bytes);
    }
    return status;
}

static bool prepare_single_grid_fft_plan(Context &ctx);
static void free_fft_workspace(Context &ctx);

bool context_preflight_single_grid_workspace(
    Context &ctx,
    const fullmag_fdm_plan_desc &plan,
    bool reserve_rotated_dmi)
{
    constexpr uint64_t maximum = std::numeric_limits<uint64_t>::max();
    uint64_t required_aggregate_workspace_bytes = 0;
    auto overflow = [&]() -> bool {
        ctx.last_error =
            "fdm_gpu_workspace_oom_preflight: aggregate workspace byte count overflows uint64_t";
        return false;
    };
    auto add_bytes = [&](uint64_t bytes) -> bool {
        if (required_aggregate_workspace_bytes > maximum - bytes) {
            return overflow();
        }
        required_aggregate_workspace_bytes += bytes;
        return true;
    };
    auto add_product = [&](uint64_t count, uint64_t element_bytes) -> bool {
        if (count != 0 && element_bytes > maximum / count) {
            return overflow();
        }
        return add_bytes(count * element_bytes);
    };

    const uint64_t scalar_bytes =
        ctx.precision == FULLMAG_FDM_PRECISION_SINGLE
            ? sizeof(float) : sizeof(double);
    if (ctx.cell_count > maximum / scalar_bytes) return overflow();
    const uint64_t component_bytes = ctx.cell_count * scalar_bytes;

    uint64_t vector_field_count = 10;
    if (reserve_rotated_dmi) ++vector_field_count;
    if (ctx.has_frozen_mask) ++vector_field_count;
    if (ctx.temperature > 0.0) ++vector_field_count;
    switch (ctx.integrator) {
    case FULLMAG_FDM_INTEGRATOR_DP45:
        vector_field_count += 7;
        break;
    case FULLMAG_FDM_INTEGRATOR_RK23:
        vector_field_count += 4;
        break;
    case FULLMAG_FDM_INTEGRATOR_RK4:
        vector_field_count += 3;
        break;
    case FULLMAG_FDM_INTEGRATOR_ABM3:
        vector_field_count += 6;
        break;
    default:
        break;
    }
    // h_oe_static is shared by descriptor-provided Oersted data and the
    // late static external-field profile setter.  The latter is intentionally
    // outside the legacy plan descriptor, so reserve its three components in
    // the setup preflight even when no Oersted source was requested yet.
    constexpr uint64_t h_oe_static_vector_fields = 1;
    vector_field_count += h_oe_static_vector_fields;

    // Scientific field snapshots are always reserved. Live-preview slots are
    // setup-owned when the caller enables them.
    const uint64_t snapshot_vector_fields =
        kFdmAsyncFieldSnapshotPoolCapacity +
        (ctx.enable_async_preview_pool ? kFdmAsyncPreviewSnapshotPoolCapacity : 0);
    const uint64_t scalar_component_count =
        3 * (vector_field_count + snapshot_vector_fields) + 1;
    if (!add_product(scalar_component_count, component_bytes)) return false;

    // Synchronous preview accepts FP64 output even for an FP32 context. Keep
    // its maximum downsample target setup-owned so observation never extends
    // the device workspace after the setup baseline has been sealed.
    if (!add_product(ctx.cell_count, uint64_t{3} * sizeof(double))) {
        return false;
    }

    // Reduction arrays are always FP64. Fixed control, accepted-batch, and
    // attempt-trace records are allocated in the same setup transaction.
    if (ctx.cell_count > maximum - 255ULL) return overflow();
    const uint64_t adaptive_metric_blocks = (ctx.cell_count + 255ULL) / 256ULL;
    if (adaptive_metric_blocks > maximum / 3) return overflow();
    const uint64_t scratch_len = std::max<uint64_t>(
        uint64_t{4},
        std::max<uint64_t>(ctx.cell_count, uint64_t{3} * adaptive_metric_blocks));
    if (!add_product(scratch_len, uint64_t{2} * sizeof(double)) ||
        !add_bytes(sizeof(AdaptiveDeviceControl)) ||
        !add_bytes(sizeof(AdaptiveDeviceBatchState)) ||
        !add_product(
            ADAPTIVE_ACCEPTED_BATCH_CAPACITY,
            sizeof(AdaptiveDeviceControl)) ||
        !add_product(
            FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1,
            sizeof(fullmag_fdm_adaptive_attempt_v1))) {
        return false;
    }

    uint64_t mask_bytes_per_cell = 0;
    if (ctx.has_active_mask) ++mask_bytes_per_cell;
    if (ctx.has_frozen_mask) ++mask_bytes_per_cell;
    if (ctx.has_sot_active_mask) ++mask_bytes_per_cell;
    if (ctx.has_slonczewski_active_mask) ++mask_bytes_per_cell;
    if (!add_product(ctx.cell_count, mask_bytes_per_cell)) return false;
    if (ctx.has_region_mask &&
        !add_product(ctx.cell_count, sizeof(uint32_t))) {
        return false;
    }

    if (ctx.enable_demag) {
        uint64_t fft_nx = ctx.fft_nx;
        uint64_t fft_ny = ctx.fft_ny;
        uint64_t fft_nz = ctx.fft_nz;
        if (fft_nx == 0 || fft_ny == 0 || fft_nz == 0) {
            fft_nx = uint64_t{2} * ctx.nx;
            fft_ny = uint64_t{2} * ctx.ny;
            fft_nz = ctx.thin_film_2d_demag ? 1 : uint64_t{2} * ctx.nz;
        }
        if (fft_nx > UINT32_MAX || fft_ny > UINT32_MAX ||
            fft_nz > UINT32_MAX || fft_nx == 0 || fft_ny == 0 ||
            fft_nz == 0 || fft_nx > maximum / fft_ny ||
            fft_nx * fft_ny > maximum / fft_nz) {
            return overflow();
        }
        const uint64_t fft_cell_count = fft_nx * fft_ny * fft_nz;
        const uint64_t fft_half_nx = fft_nx / 2u + 1u;
        if (fft_half_nx > maximum / fft_ny ||
            fft_half_nx * fft_ny > maximum / fft_nz) {
            return overflow();
        }
        const uint64_t fft_half_cell_count = fft_half_nx * fft_ny * fft_nz;
        if (fft_half_cell_count > maximum / 2u) {
            return overflow();
        }
        const uint64_t fft_real_stride = uint64_t{2} * fft_half_cell_count;
        if (fft_cell_count >
                static_cast<uint64_t>(std::numeric_limits<int>::max()) ||
            fft_real_stride >
                static_cast<uint64_t>(std::numeric_limits<int>::max())) {
            ctx.last_error =
                "demag FFT component stride exceeds cuFFT PlanMany limit";
            return false;
        }
        ctx.fft_nx = static_cast<uint32_t>(fft_nx);
        ctx.fft_ny = static_cast<uint32_t>(fft_ny);
        ctx.fft_nz = static_cast<uint32_t>(fft_nz);

        const uint64_t complex_bytes =
            ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
                ? sizeof(cufftDoubleComplex) : sizeof(cufftComplex);
        if (fft_half_cell_count > maximum / 6 ||
            !add_product(uint64_t{3} * fft_half_cell_count, complex_bytes) ||
            !add_product(uint64_t{6} * fft_half_cell_count, complex_bytes)) {
            return false;
        }
    }

    uint64_t optional_f64_fields = 0;
    if (ctx.has_exchange_faces) optional_f64_fields += 3;
    if (plan.ms_field != nullptr) ++optional_f64_fields;
    if (plan.alpha_field != nullptr) ++optional_f64_fields;
    if (ctx.has_uniaxial_anisotropy) {
        if (plan.ku1_field != nullptr) ++optional_f64_fields;
        if (plan.ku2_field != nullptr) ++optional_f64_fields;
    }
    if (ctx.has_cubic_anisotropy) {
        if (plan.kc1_field != nullptr) ++optional_f64_fields;
        if (plan.kc2_field != nullptr) ++optional_f64_fields;
        if (plan.kc3_field != nullptr) ++optional_f64_fields;
    }
    const bool uploads_boundary =
        plan.boundary_correction != FULLMAG_FDM_BOUNDARY_NONE &&
        plan.volume_fraction != nullptr &&
        plan.volume_fraction_len == ctx.cell_count;
    if (uploads_boundary) {
        ++optional_f64_fields;
        if (plan.face_link_xp && plan.face_link_xm &&
            plan.face_link_yp && plan.face_link_ym &&
            plan.face_link_zp && plan.face_link_zm) {
            optional_f64_fields += 6;
        }
        if (plan.boundary_correction == FULLMAG_FDM_BOUNDARY_FULL &&
            plan.delta_xp && plan.delta_xm &&
            plan.delta_yp && plan.delta_ym &&
            plan.delta_zp && plan.delta_zm) {
            optional_f64_fields += 6;
        }
    }
    if (optional_f64_fields != 0) {
        if (ctx.cell_count > maximum / optional_f64_fields) return overflow();
        const uint64_t optional_f64_values =
            optional_f64_fields * ctx.cell_count;
        if (!add_product(optional_f64_values, sizeof(double))) return false;
    }

    if (uploads_boundary && plan.has_demag_boundary_corr &&
        plan.demag_corr_target_idx && plan.demag_corr_source_idx &&
        plan.demag_corr_tensor && plan.demag_corr_target_count != 0 &&
        plan.demag_corr_stencil_size != 0) {
        const uint64_t targets = plan.demag_corr_target_count;
        const uint64_t stencil = plan.demag_corr_stencil_size;
        if (targets > maximum / stencil) return overflow();
        const uint64_t pairs = targets * stencil;
        if (!add_product(targets, sizeof(int32_t)) ||
            !add_product(pairs, sizeof(int32_t)) ||
            pairs > maximum / 6 ||
            !add_product(6 * pairs, sizeof(double))) {
            return false;
        }
    }

    size_t free_device_bytes = 0;
    size_t total_device_bytes = 0;
    uint64_t safety_reserve = 0;
    uint64_t usable_device_bytes = 0;
    auto refresh_budget = [&]() {
        const cudaError_t status = ::cudaMemGetInfo(&free_device_bytes, &total_device_bytes);
        if (status != cudaSuccess) {
            ctx.last_error =
                "fdm_gpu_workspace_memory_query_failed: cuda_error=" +
                std::to_string(static_cast<int>(status));
            return false;
        }
        constexpr uint64_t minimum_safety_reserve = uint64_t{256} * 1024 * 1024;
        const uint64_t proportional_reserve = static_cast<uint64_t>(total_device_bytes) / 20;
        safety_reserve = std::max(minimum_safety_reserve, proportional_reserve);
        usable_device_bytes = free_device_bytes > safety_reserve
            ? free_device_bytes - safety_reserve : 0;
        return true;
    };
    auto reject_budget = [&]() {
        ctx.last_error =
            "fdm_gpu_workspace_oom_preflight: required_aggregate_workspace_bytes=" +
            std::to_string(required_aggregate_workspace_bytes) +
            " usable_device_bytes=" + std::to_string(usable_device_bytes) +
            " free_device_bytes=" + std::to_string(free_device_bytes) +
            " total_device_bytes=" + std::to_string(total_device_bytes) +
            " safety_reserve_bytes=" + std::to_string(safety_reserve);
        return false;
    };

    if (!refresh_budget()) return false;
    if (required_aggregate_workspace_bytes > usable_device_bytes) return reject_budget();
    if (!ctx.enable_demag) return true;

    // Do not charge the worst-case cuFFT bound. Prepare the plan that will
    // execute and query free memory again to account for its own metadata.
    if (!prepare_single_grid_fft_plan(ctx)) return false;
    if (!add_bytes(ctx.fft_work_area_bytes) || !refresh_budget()) {
        free_fft_workspace(ctx);
        return false;
    }
    if (required_aggregate_workspace_bytes > usable_device_bytes) {
        free_fft_workspace(ctx);
        return reject_budget();
    }
    return true;
}

cudaError_t context_gpu_workspace_cuda_free(Context &ctx, void *pointer) {
    const cudaError_t status = ::cudaFree(pointer);
    if (status == cudaSuccess) {
        context_note_gpu_workspace_free(ctx, pointer);
    }
    return status;
}

cufftResult context_gpu_workspace_cufft_create(
    Context &ctx,
    cufftHandle *plan)
{
    const cufftResult status = ::cufftCreate(plan);
    if (status == CUFFT_SUCCESS) {
        context_note_gpu_workspace_fft_plan_creation(ctx);
    }
    return status;
}

static cudaError_t fullmag_fdm_untracked_cuda_free(void *pointer) {
    return ::cudaFree(pointer);
}

// Every host-boundary copy in this translation unit is routed through the
// allocation-free receipt hook. Device-internal copies are intentionally not
// classified as host transfers.
#define cudaMemcpy(destination, source, bytes, kind) \
    fullmag_fdm_receipt_cuda_memcpy( \
        const_cast<Context &>(ctx), destination, source, bytes, kind)
#define cudaMemcpyAsync(destination, source, bytes, kind, stream) \
    fullmag_fdm_receipt_cuda_memcpy_async( \
        const_cast<Context &>(ctx), destination, source, bytes, kind, stream)
#define cudaMalloc(destination, bytes) \
    context_gpu_workspace_cuda_malloc( \
        const_cast<Context &>(ctx), destination, bytes)
#define cudaFree(pointer) \
    context_gpu_workspace_cuda_free(const_cast<Context &>(ctx), pointer)
#define cufftCreate(plan) \
    context_gpu_workspace_cufft_create(const_cast<Context &>(ctx), plan)

static void free_boundary_correction(Context &ctx);
static void free_anisotropy_fields(Context &ctx);
static void free_cubic_anisotropy_fields(Context &ctx);
static bool free_tracked_vector_field(Context &ctx, DeviceVectorField &field);
static bool launch_anisotropy_observable(Context &ctx);
static bool upload_f64_array(Context &ctx, double *&dst, const double *src,
                              uint64_t len, const char *label);

template <typename Scalar>
__global__ static void compose_visual_effective_field_kernel(
    const Scalar *work_x,
    const Scalar *work_y,
    const Scalar *work_z,
    const Scalar *demag_x,
    const Scalar *demag_y,
    const Scalar *demag_z,
    Scalar external_x,
    Scalar external_y,
    Scalar external_z,
    const uint8_t *active_mask,
    Scalar *visual_x,
    Scalar *visual_y,
    Scalar *visual_z,
    uint64_t cell_count,
    bool has_active_mask)
{
    const uint64_t index = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= cell_count) return;
    const bool active = !has_active_mask || active_mask[index] != 0;
    visual_x[index] = active ? work_x[index] : demag_x[index] + external_x;
    visual_y[index] = active ? work_y[index] : demag_y[index] + external_y;
    visual_z[index] = active ? work_z[index] : demag_z[index] + external_z;
}

static bool context_refresh_effective_field_visual(Context &ctx)
{
    if (ctx.h_eff_visual.x == nullptr || ctx.h_eff_visual.y == nullptr ||
        ctx.h_eff_visual.z == nullptr) {
        ctx.last_error = "effective_visual_buffer_unavailable";
        return false;
    }
    constexpr uint32_t threads = 256;
    const uint32_t blocks = static_cast<uint32_t>(
        (ctx.cell_count + threads - 1u) / threads);
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        compose_visual_effective_field_kernel<double><<<blocks, threads>>>(
            static_cast<const double *>(ctx.work.x),
            static_cast<const double *>(ctx.work.y),
            static_cast<const double *>(ctx.work.z),
            static_cast<const double *>(ctx.h_demag_visual.x),
            static_cast<const double *>(ctx.h_demag_visual.y),
            static_cast<const double *>(ctx.h_demag_visual.z),
            static_cast<double>(ctx.has_external_field ? ctx.external_field[0] : 0.0),
            static_cast<double>(ctx.has_external_field ? ctx.external_field[1] : 0.0),
            static_cast<double>(ctx.has_external_field ? ctx.external_field[2] : 0.0),
            ctx.active_mask,
            static_cast<double *>(ctx.h_eff_visual.x),
            static_cast<double *>(ctx.h_eff_visual.y),
            static_cast<double *>(ctx.h_eff_visual.z),
            ctx.cell_count,
            ctx.has_active_mask);
    } else {
        compose_visual_effective_field_kernel<float><<<blocks, threads>>>(
            static_cast<const float *>(ctx.work.x),
            static_cast<const float *>(ctx.work.y),
            static_cast<const float *>(ctx.work.z),
            static_cast<const float *>(ctx.h_demag_visual.x),
            static_cast<const float *>(ctx.h_demag_visual.y),
            static_cast<const float *>(ctx.h_demag_visual.z),
            static_cast<float>(ctx.has_external_field ? ctx.external_field[0] : 0.0),
            static_cast<float>(ctx.has_external_field ? ctx.external_field[1] : 0.0),
            static_cast<float>(ctx.has_external_field ? ctx.external_field[2] : 0.0),
            ctx.active_mask,
            static_cast<float *>(ctx.h_eff_visual.x),
            static_cast<float *>(ctx.h_eff_visual.y),
            static_cast<float *>(ctx.h_eff_visual.z),
            ctx.cell_count,
            ctx.has_active_mask);
    }
    const cudaError_t error = cudaGetLastError();
    if (error != cudaSuccess) {
        set_cuda_error(ctx, "compose_visual_effective_field", error);
        return false;
    }
    return true;
}

/* ── Helper: element size based on precision ── */

static size_t scalar_size(fullmag_fdm_precision prec) {
    return (prec == FULLMAG_FDM_PRECISION_SINGLE) ? sizeof(float) : sizeof(double);
}

static size_t complex_size(fullmag_fdm_precision prec) {
    return (prec == FULLMAG_FDM_PRECISION_SINGLE) ? sizeof(cufftComplex) : sizeof(cufftDoubleComplex);
}

/* ── Allocate one SoA vector field (3 components) ── */

static bool alloc_vector_field(Context &ctx, DeviceVectorField &field) {
    size_t bytes = ctx.cell_count * scalar_size(ctx.precision);
    cudaError_t err;

    err = cudaMalloc(&field.x, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(x)", err); return false; }

    err = cudaMalloc(&field.y, bytes);
    if (err != cudaSuccess) {
        (void)free_tracked_vector_field(ctx, field);
        set_cuda_error(ctx, "cudaMalloc(y)", err);
        return false;
    }

    err = cudaMalloc(&field.z, bytes);
    if (err != cudaSuccess) {
        (void)free_tracked_vector_field(ctx, field);
        set_cuda_error(ctx, "cudaMalloc(z)", err);
        return false;
    }

    return true;
}

static bool alloc_energy_density(Context &ctx) {
    const size_t bytes = ctx.cell_count * scalar_size(ctx.precision);
    const cudaError_t err = cudaMalloc(&ctx.energy_density, bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(energy_density)", err);
        return false;
    }
    return true;
}

static void free_energy_density(Context &ctx) {
    if (ctx.energy_density) {
        cudaFree(ctx.energy_density);
        ctx.energy_density = nullptr;
    }
}

static void free_vector_field(DeviceVectorField &field) {
    if (field.x) { fullmag_fdm_untracked_cuda_free(field.x); field.x = nullptr; }
    if (field.y) { fullmag_fdm_untracked_cuda_free(field.y); field.y = nullptr; }
    if (field.z) { fullmag_fdm_untracked_cuda_free(field.z); field.z = nullptr; }
}

// Rotated-DMI workspace extension allocations happen after the normal setup
// baseline has been sealed.  A memset failure must release the tracked
// allocations before returning so a retry cannot observe a stale complete
// field (or leak the live-allocation accounting entry).  A failed cudaFree is
// deliberately retained in the field so teardown/retry can attempt it again.
static bool free_tracked_vector_field(Context &ctx, DeviceVectorField &field) {
    bool released = true;
    const auto release = [&](void *&pointer) {
        if (!pointer) {
            return;
        }
        if (context_gpu_workspace_cuda_free(ctx, pointer) == cudaSuccess) {
            pointer = nullptr;
        } else {
            ctx.gpu_workspace_accounting_valid = false;
            released = false;
        }
    };
    release(field.x);
    release(field.y);
    release(field.z);
    return released;
}

static void free_regional_field_drives(Context &ctx) {
    if (ctx.regional_field_drive_x) {
        fullmag_fdm_untracked_cuda_free(ctx.regional_field_drive_x);
        ctx.regional_field_drive_x = nullptr;
    }
    if (ctx.regional_field_drive_y) {
        fullmag_fdm_untracked_cuda_free(ctx.regional_field_drive_y);
        ctx.regional_field_drive_y = nullptr;
    }
    if (ctx.regional_field_drive_z) {
        fullmag_fdm_untracked_cuda_free(ctx.regional_field_drive_z);
        ctx.regional_field_drive_z = nullptr;
    }
    if (ctx.regional_field_drive_params) {
        fullmag_fdm_untracked_cuda_free(ctx.regional_field_drive_params);
        ctx.regional_field_drive_params = nullptr;
    }
    if (ctx.regional_field_drive_points) {
        fullmag_fdm_untracked_cuda_free(ctx.regional_field_drive_points);
        ctx.regional_field_drive_points = nullptr;
    }
    ctx.regional_field_drive_count = 0;
    ctx.regional_field_drive_time_dependent = false;
    ctx.regional_field_drive_has_discontinuity = false;
    ctx.regional_field_drive_point_count = 0;
    ctx.regional_field_drive_params_host.clear();
    ctx.regional_pulse_edges_s.clear();
    ctx.regional_field_drive_points_host.clear();
    ctx.regional_field_drive_host_programs.clear();
    ctx.regional_field_drive_host_time_offsets.clear();
}

static void destroy_async_field_snapshot_pool_resources(AsyncFieldSnapshotPool &pool)
{
    for (auto &slot : pool.slots) {
        if (slot.done_event) {
            // Context teardown is the last owner of the pool.  Synchronize the
            // slot event rather than the whole device so an in-flight I/O
            // transfer cannot race resource destruction.
            cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(slot.done_event));
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(slot.done_event));
            slot.done_event = nullptr;
        }
        if (slot.staging_done_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(slot.staging_done_event));
            slot.staging_done_event = nullptr;
        }
        if (slot.ready_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(slot.ready_event));
            slot.ready_event = nullptr;
        }
        if (slot.stream) {
            cudaStreamDestroy(reinterpret_cast<cudaStream_t>(slot.stream));
            slot.stream = nullptr;
        }
        if (slot.host_soa) {
            cudaFreeHost(slot.host_soa);
            slot.host_soa = nullptr;
        }
        free_vector_field(slot.staging);
    }
    pool.component_bytes = 0;
    pool.host_soa_bytes = 0;
    pool.cell_count = 0;
    pool.leased_slots.store(0u, std::memory_order_release);
    pool.retired_slots.store(0u, std::memory_order_release);
    pool.initialized = false;
}

bool initialize_async_field_snapshot_pool(Context &ctx)
{
    ctx.async_field_snapshot_pool = std::shared_ptr<AsyncFieldSnapshotPool>(
        new AsyncFieldSnapshotPool(),
        [](AsyncFieldSnapshotPool *pool) {
            destroy_async_field_snapshot_pool_resources(*pool);
            delete pool;
        });
    AsyncFieldSnapshotPool &pool = *ctx.async_field_snapshot_pool;
    pool.cell_count = ctx.cell_count;
    pool.component_bytes = ctx.cell_count * scalar_size(ctx.precision);
    pool.host_soa_bytes = pool.component_bytes * 3u;

    auto fail = [&](const char *label, cudaError_t error) -> bool {
        set_cuda_error(ctx, label, error);
        destroy_async_field_snapshot_pool_resources(pool);
        return false;
    };

    for (auto &slot : pool.slots) {
        cudaError_t error = cudaMalloc(&slot.staging.x, pool.component_bytes);
        if (error != cudaSuccess) return fail("cudaMalloc(async_snapshot_pool.x)", error);
        error = cudaMalloc(&slot.staging.y, pool.component_bytes);
        if (error != cudaSuccess) return fail("cudaMalloc(async_snapshot_pool.y)", error);
        error = cudaMalloc(&slot.staging.z, pool.component_bytes);
        if (error != cudaSuccess) return fail("cudaMalloc(async_snapshot_pool.z)", error);
        error = cudaHostAlloc(&slot.host_soa, pool.host_soa_bytes, cudaHostAllocDefault);
        if (error != cudaSuccess) return fail("cudaHostAlloc(async_snapshot_pool.host_soa)", error);

        cudaStream_t stream{};
        error = cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking);
        if (error != cudaSuccess) return fail("cudaStreamCreate(async_snapshot_pool)", error);
        slot.stream = reinterpret_cast<void *>(stream);

        cudaEvent_t ready_event{};
        error = cudaEventCreateWithFlags(&ready_event, cudaEventDisableTiming);
        if (error != cudaSuccess) return fail("cudaEventCreate(async_snapshot_pool.ready)", error);
        slot.ready_event = reinterpret_cast<void *>(ready_event);

        cudaEvent_t staging_done_event{};
        error = cudaEventCreateWithFlags(&staging_done_event, cudaEventDisableTiming);
        if (error != cudaSuccess) return fail("cudaEventCreate(async_snapshot_pool.staging_done)", error);
        slot.staging_done_event = reinterpret_cast<void *>(staging_done_event);

        cudaEvent_t done_event{};
        error = cudaEventCreateWithFlags(&done_event, cudaEventDisableTiming);
        if (error != cudaSuccess) return fail("cudaEventCreate(async_snapshot_pool.done)", error);
        slot.done_event = reinterpret_cast<void *>(done_event);
    }
    pool.leased_slots.store(0u, std::memory_order_release);
    pool.retired_slots.store(0u, std::memory_order_release);
    pool.initialized = true;
    return true;
}

void destroy_async_field_snapshot_pool(Context &ctx)
{
    ctx.async_field_snapshot_pool.reset();
}

bool acquire_async_field_snapshot_pool_slot(
    Context &ctx,
    std::size_t &slot_index,
    std::string &error)
{
    if (!ctx.async_field_snapshot_pool) {
        error = "fdm_async_snapshot_pool_uninitialized";
        return false;
    }
    AsyncFieldSnapshotPool &pool = *ctx.async_field_snapshot_pool;
    slot_index = kFdmAsyncFieldSnapshotPoolCapacity;
    if (!pool.initialized) {
        error = "fdm_async_snapshot_pool_uninitialized";
        return false;
    }

    for (std::size_t candidate = 0;
         candidate < kFdmAsyncFieldSnapshotPoolCapacity;
         ++candidate) {
        const uint32_t bit = uint32_t{1} << candidate;
        uint32_t leased = pool.leased_slots.load(std::memory_order_acquire);
        if ((leased & bit) != 0) {
            const uint32_t retired = pool.retired_slots.load(std::memory_order_acquire);
            if ((retired & bit) == 0 ||
                cudaEventQuery(reinterpret_cast<cudaEvent_t>(pool.slots[candidate].done_event)) !=
                    cudaSuccess) {
                continue;
            }
            // A caller released the handle before waiting.  Reclaim it only
            // after the completion event is observable, then retry the same
            // slot through the normal lease CAS.
            pool.retired_slots.fetch_and(~bit, std::memory_order_acq_rel);
            pool.leased_slots.fetch_and(~bit, std::memory_order_acq_rel);
            leased = pool.leased_slots.load(std::memory_order_acquire);
        }
        if ((leased & bit) != 0) continue;
        if (pool.leased_slots.compare_exchange_weak(
                leased,
                leased | bit,
                std::memory_order_acq_rel,
                std::memory_order_acquire)) {
            slot_index = candidate;
            return true;
        }
    }

    error = "fdm_async_snapshot_pool_exhausted";
    return false;
}

void release_async_field_snapshot_pool_slot(
    AsyncFieldSnapshotPool &pool,
    std::size_t slot_index,
    bool work_complete)
{
    if (slot_index >= kFdmAsyncFieldSnapshotPoolCapacity) return;
    const uint32_t bit = uint32_t{1} << slot_index;
    if (work_complete) {
        pool.retired_slots.fetch_and(~bit, std::memory_order_acq_rel);
        pool.leased_slots.fetch_and(~bit, std::memory_order_acq_rel);
    } else {
        pool.retired_slots.fetch_or(bit, std::memory_order_acq_rel);
    }
}

static void destroy_async_preview_snapshot_pool_resources(AsyncPreviewSnapshotPool &pool)
{
    for (auto &slot : pool.slots) {
        if (slot.done_event) {
            cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(slot.done_event));
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(slot.done_event));
            slot.done_event = nullptr;
        }
        if (slot.staging_done_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(slot.staging_done_event));
            slot.staging_done_event = nullptr;
        }
        if (slot.ready_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(slot.ready_event));
            slot.ready_event = nullptr;
        }
        if (slot.stream) {
            cudaStreamDestroy(reinterpret_cast<cudaStream_t>(slot.stream));
            slot.stream = nullptr;
        }
        if (slot.host_xyz) {
            cudaFreeHost(slot.host_xyz);
            slot.host_xyz = nullptr;
        }
        if (slot.device_xyz) {
            fullmag_fdm_untracked_cuda_free(slot.device_xyz);
            slot.device_xyz = nullptr;
        }
    }
    pool.xyz_bytes = 0;
    pool.max_preview_count = 0;
    pool.leased_slots.store(0u, std::memory_order_release);
    pool.retired_slots.store(0u, std::memory_order_release);
    pool.initialized = false;
}

bool initialize_async_preview_snapshot_pool(Context &ctx)
{
    ctx.async_preview_snapshot_pool = std::shared_ptr<AsyncPreviewSnapshotPool>(
        new AsyncPreviewSnapshotPool(),
        [](AsyncPreviewSnapshotPool *pool) {
            destroy_async_preview_snapshot_pool_resources(*pool);
            delete pool;
        });
    AsyncPreviewSnapshotPool &pool = *ctx.async_preview_snapshot_pool;
    pool.max_preview_count = ctx.cell_count;
    pool.xyz_bytes = pool.max_preview_count * 3u * scalar_size(ctx.precision);

    auto fail = [&](const char *label, cudaError_t error) -> bool {
        set_cuda_error(ctx, label, error);
        destroy_async_preview_snapshot_pool_resources(pool);
        return false;
    };

    for (auto &slot : pool.slots) {
        cudaError_t error = cudaMalloc(&slot.device_xyz, pool.xyz_bytes);
        if (error != cudaSuccess) return fail("cudaMalloc(async_preview_pool.device_xyz)", error);
        error = cudaHostAlloc(&slot.host_xyz, pool.xyz_bytes, cudaHostAllocDefault);
        if (error != cudaSuccess) return fail("cudaHostAlloc(async_preview_pool.host_xyz)", error);

        cudaStream_t stream{};
        error = cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking);
        if (error != cudaSuccess) return fail("cudaStreamCreate(async_preview_pool)", error);
        slot.stream = reinterpret_cast<void *>(stream);

        cudaEvent_t ready_event{};
        error = cudaEventCreateWithFlags(&ready_event, cudaEventDisableTiming);
        if (error != cudaSuccess) return fail("cudaEventCreate(async_preview_pool.ready)", error);
        slot.ready_event = reinterpret_cast<void *>(ready_event);

        cudaEvent_t staging_done_event{};
        error = cudaEventCreateWithFlags(&staging_done_event, cudaEventDisableTiming);
        if (error != cudaSuccess) {
            return fail("cudaEventCreate(async_preview_pool.staging_done)", error);
        }
        slot.staging_done_event = reinterpret_cast<void *>(staging_done_event);

        cudaEvent_t done_event{};
        error = cudaEventCreateWithFlags(&done_event, cudaEventDisableTiming);
        if (error != cudaSuccess) return fail("cudaEventCreate(async_preview_pool.done)", error);
        slot.done_event = reinterpret_cast<void *>(done_event);
    }
    pool.leased_slots.store(0u, std::memory_order_release);
    pool.retired_slots.store(0u, std::memory_order_release);
    pool.initialized = true;
    return true;
}

void destroy_async_preview_snapshot_pool(Context &ctx)
{
    ctx.async_preview_snapshot_pool.reset();
}

bool acquire_async_preview_snapshot_pool_slot(
    Context &ctx,
    uint64_t preview_count,
    std::size_t &slot_index,
    std::string &error)
{
    if (!ctx.async_preview_snapshot_pool) {
        error = "fdm_async_preview_snapshot_pool_uninitialized";
        return false;
    }
    AsyncPreviewSnapshotPool &pool = *ctx.async_preview_snapshot_pool;
    slot_index = kFdmAsyncPreviewSnapshotPoolCapacity;
    if (!pool.initialized) {
        error = "fdm_async_preview_snapshot_pool_uninitialized";
        return false;
    }
    if (preview_count > pool.max_preview_count) {
        error = "fdm_async_preview_snapshot_capacity_exceeded";
        return false;
    }

    for (std::size_t candidate = 0;
         candidate < kFdmAsyncPreviewSnapshotPoolCapacity;
         ++candidate) {
        const uint32_t bit = uint32_t{1} << candidate;
        uint32_t leased = pool.leased_slots.load(std::memory_order_acquire);
        if ((leased & bit) != 0) {
            const uint32_t retired = pool.retired_slots.load(std::memory_order_acquire);
            if ((retired & bit) == 0 ||
                cudaEventQuery(reinterpret_cast<cudaEvent_t>(pool.slots[candidate].done_event)) !=
                    cudaSuccess) {
                continue;
            }
            pool.retired_slots.fetch_and(~bit, std::memory_order_acq_rel);
            pool.leased_slots.fetch_and(~bit, std::memory_order_acq_rel);
            leased = pool.leased_slots.load(std::memory_order_acquire);
        }
        if ((leased & bit) != 0) continue;
        if (pool.leased_slots.compare_exchange_weak(
                leased,
                leased | bit,
                std::memory_order_acq_rel,
                std::memory_order_acquire)) {
            slot_index = candidate;
            return true;
        }
    }

    error = "fdm_async_preview_snapshot_pool_exhausted";
    return false;
}

void release_async_preview_snapshot_pool_slot(
    AsyncPreviewSnapshotPool &pool,
    std::size_t slot_index,
    bool work_complete)
{
    if (slot_index >= kFdmAsyncPreviewSnapshotPoolCapacity) return;
    const uint32_t bit = uint32_t{1} << slot_index;
    if (work_complete) {
        pool.retired_slots.fetch_and(~bit, std::memory_order_acq_rel);
        pool.leased_slots.fetch_and(~bit, std::memory_order_acq_rel);
    } else {
        pool.retired_slots.fetch_or(bit, std::memory_order_acq_rel);
    }
}

static bool alloc_demag_kernel(Context &ctx) {
    if (!ctx.enable_demag) {
        return true;
    }
    if (ctx.fft_half_cell_count == 0) {
        ctx.last_error = "demag FFT half-spectrum dimensions uninitialized";
        return false;
    }
    size_t bytes = ctx.fft_half_cell_count * complex_size(ctx.precision);
    cudaError_t err = cudaMalloc(&ctx.demag_kernel.xx, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(kern_xx)", err); return false; }
    err = cudaMalloc(&ctx.demag_kernel.yy, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(kern_yy)", err); return false; }
    err = cudaMalloc(&ctx.demag_kernel.zz, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(kern_zz)", err); return false; }
    err = cudaMalloc(&ctx.demag_kernel.xy, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(kern_xy)", err); return false; }
    err = cudaMalloc(&ctx.demag_kernel.xz, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(kern_xz)", err); return false; }
    err = cudaMalloc(&ctx.demag_kernel.yz, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(kern_yz)", err); return false; }
    return true;
}

static void free_demag_kernel(Context &ctx) {
    if (ctx.demag_kernel.xx) { cudaFree(ctx.demag_kernel.xx); ctx.demag_kernel.xx = nullptr; }
    if (ctx.demag_kernel.yy) { cudaFree(ctx.demag_kernel.yy); ctx.demag_kernel.yy = nullptr; }
    if (ctx.demag_kernel.zz) { cudaFree(ctx.demag_kernel.zz); ctx.demag_kernel.zz = nullptr; }
    if (ctx.demag_kernel.xy) { cudaFree(ctx.demag_kernel.xy); ctx.demag_kernel.xy = nullptr; }
    if (ctx.demag_kernel.xz) { cudaFree(ctx.demag_kernel.xz); ctx.demag_kernel.xz = nullptr; }
    if (ctx.demag_kernel.yz) { cudaFree(ctx.demag_kernel.yz); ctx.demag_kernel.yz = nullptr; }
}

static uint64_t grid_cell_count(const fullmag_fdm_grid_desc &grid) {
    return static_cast<uint64_t>(grid.nx) * grid.ny * grid.nz;
}

static bool alloc_vector_field_cells(
    Context &ctx,
    DeviceVectorField &field,
    uint64_t cell_count,
    const char *label)
{
    size_t bytes = cell_count * scalar_size(ctx.precision);
    auto alloc_component = [&](void **dst, const char *component) -> bool {
        cudaError_t err = cudaMalloc(dst, bytes);
        if (err != cudaSuccess) {
            std::string name = std::string(label) + "." + component;
            set_cuda_error(ctx, name.c_str(), err);
            return false;
        }
        return true;
    };
    if (!alloc_component(&field.x, "x")) return false;
    if (!alloc_component(&field.y, "y")) {
        (void)free_tracked_vector_field(ctx, field);
        return false;
    }
    if (!alloc_component(&field.z, "z")) {
        (void)free_tracked_vector_field(ctx, field);
        return false;
    }
    return true;
}

static bool upload_vector_field_aos_f64(
    Context &ctx,
    DeviceVectorField &dst,
    const double *src_xyz,
    uint64_t cell_count,
    const char *label)
{
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        std::vector<double> hx(cell_count), hy(cell_count), hz(cell_count);
        for (uint64_t i = 0; i < cell_count; ++i) {
            hx[i] = src_xyz[i * 3 + 0];
            hy[i] = src_xyz[i * 3 + 1];
            hz[i] = src_xyz[i * 3 + 2];
        }
        const size_t bytes = cell_count * sizeof(double);
        cudaError_t err = cudaMemcpy(dst.x, hx.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".x").c_str(), err); return false; }
        err = cudaMemcpy(dst.y, hy.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".y").c_str(), err); return false; }
        err = cudaMemcpy(dst.z, hz.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".z").c_str(), err); return false; }
        return true;
    }

    std::vector<float> hx(cell_count), hy(cell_count), hz(cell_count);
    for (uint64_t i = 0; i < cell_count; ++i) {
        hx[i] = static_cast<float>(src_xyz[i * 3 + 0]);
        hy[i] = static_cast<float>(src_xyz[i * 3 + 1]);
        hz[i] = static_cast<float>(src_xyz[i * 3 + 2]);
    }
    const size_t bytes = cell_count * sizeof(float);
    cudaError_t err = cudaMemcpy(dst.x, hx.data(), bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".x").c_str(), err); return false; }
    err = cudaMemcpy(dst.y, hy.data(), bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".y").c_str(), err); return false; }
    err = cudaMemcpy(dst.z, hz.data(), bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".z").c_str(), err); return false; }
    return true;
}

/*
 * Keep cell-wise static profiles independent from the Oersted role.  The
 * legacy descriptor predates static H_ext and the two roles currently share
 * the device allocation, but they must never share the enable flag or the
 * descriptor pointer.  This helper owns the allocation/upload boundary for
 * both roles; the caller decides which semantic role is enabled.
 */
static bool upload_cell_profile(
    Context &ctx,
    const double *field_xyz,
    uint64_t len,
    const char *label)
{
    const uint64_t expected_len = ctx.cell_count * 3u;
    if (!field_xyz || len != expected_len) {
        ctx.last_error = std::string(label) + " length mismatch";
        return false;
    }
    for (uint64_t i = 0; i < len; ++i) {
        if (!std::isfinite(field_xyz[i])) {
            ctx.last_error = std::string(label) + " contains non-finite values";
            return false;
        }
    }

    const bool allocated = ctx.h_oe_static.x != nullptr
        && ctx.h_oe_static.y != nullptr
        && ctx.h_oe_static.z != nullptr;
    if (!allocated) {
        free_vector_field(ctx.h_oe_static);
        if (!alloc_vector_field(ctx, ctx.h_oe_static)) {
            return false;
        }
    }
    if (!upload_vector_field_aos_f64(
            ctx,
            ctx.h_oe_static,
            field_xyz,
            ctx.cell_count,
            label)) {
        ctx.h_oe_static_host_valid = false;
        return false;
    }
    const uint64_t n = ctx.cell_count;
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.h_oe_static_host_f64_x.resize(n);
        ctx.h_oe_static_host_f64_y.resize(n);
        ctx.h_oe_static_host_f64_z.resize(n);
        ctx.h_oe_static_host_f32_x.clear();
        ctx.h_oe_static_host_f32_y.clear();
        ctx.h_oe_static_host_f32_z.clear();
        for (uint64_t i = 0; i < n; ++i) {
            ctx.h_oe_static_host_f64_x[i] = field_xyz[i * 3 + 0];
            ctx.h_oe_static_host_f64_y[i] = field_xyz[i * 3 + 1];
            ctx.h_oe_static_host_f64_z[i] = field_xyz[i * 3 + 2];
        }
    } else {
        ctx.h_oe_static_host_f32_x.resize(n);
        ctx.h_oe_static_host_f32_y.resize(n);
        ctx.h_oe_static_host_f32_z.resize(n);
        ctx.h_oe_static_host_f64_x.clear();
        ctx.h_oe_static_host_f64_y.clear();
        ctx.h_oe_static_host_f64_z.clear();
        for (uint64_t i = 0; i < n; ++i) {
            ctx.h_oe_static_host_f32_x[i] = static_cast<float>(field_xyz[i * 3 + 0]);
            ctx.h_oe_static_host_f32_y[i] = static_cast<float>(field_xyz[i * 3 + 1]);
            ctx.h_oe_static_host_f32_z[i] = static_cast<float>(field_xyz[i * 3 + 2]);
        }
    }
    ctx.h_oe_static_host_valid = true;
    return true;
}

template <typename HostScalar>
static bool upload_vector_field_aos_host(
    Context &ctx,
    DeviceVectorField &dst,
    const HostScalar *src_xyz,
    uint64_t cell_count,
    const char *label)
{
    if (!src_xyz) {
        ctx.last_error = std::string(label) + " source is null";
        return false;
    }

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        std::vector<double> hx(cell_count), hy(cell_count), hz(cell_count);
        for (uint64_t i = 0; i < cell_count; ++i) {
            hx[i] = static_cast<double>(src_xyz[i * 3 + 0]);
            hy[i] = static_cast<double>(src_xyz[i * 3 + 1]);
            hz[i] = static_cast<double>(src_xyz[i * 3 + 2]);
        }
        const size_t bytes = cell_count * sizeof(double);
        cudaError_t err = cudaMemcpy(dst.x, hx.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".x").c_str(), err); return false; }
        err = cudaMemcpy(dst.y, hy.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".y").c_str(), err); return false; }
        err = cudaMemcpy(dst.z, hz.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".z").c_str(), err); return false; }
        return true;
    }

    std::vector<float> hx(cell_count), hy(cell_count), hz(cell_count);
    for (uint64_t i = 0; i < cell_count; ++i) {
        hx[i] = static_cast<float>(src_xyz[i * 3 + 0]);
        hy[i] = static_cast<float>(src_xyz[i * 3 + 1]);
        hz[i] = static_cast<float>(src_xyz[i * 3 + 2]);
    }
    const size_t bytes = cell_count * sizeof(float);
    cudaError_t err = cudaMemcpy(dst.x, hx.data(), bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".x").c_str(), err); return false; }
    err = cudaMemcpy(dst.y, hy.data(), bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".y").c_str(), err); return false; }
    err = cudaMemcpy(dst.z, hz.data(), bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, (std::string(label) + ".z").c_str(), err); return false; }
    return true;
}

static bool alloc_tensor_kernel_cells(
    Context &ctx,
    DeviceDemagKernel &kernel,
    uint64_t cell_count,
    const char *label)
{
    const size_t bytes = cell_count * complex_size(ctx.precision);
    auto alloc_component = [&](void **dst, const char *component) -> bool {
        cudaError_t err = cudaMalloc(dst, bytes);
        if (err != cudaSuccess) {
            std::string name = std::string(label) + "." + component;
            set_cuda_error(ctx, name.c_str(), err);
            return false;
        }
        return true;
    };
    return alloc_component(&kernel.xx, "xx") &&
        alloc_component(&kernel.yy, "yy") &&
        alloc_component(&kernel.zz, "zz") &&
        alloc_component(&kernel.xy, "xy") &&
        alloc_component(&kernel.xz, "xz") &&
        alloc_component(&kernel.yz, "yz");
}

static void free_device_demag_kernel(Context &ctx, DeviceDemagKernel &kernel) {
    if (kernel.xx) { cudaFree(kernel.xx); kernel.xx = nullptr; }
    if (kernel.yy) { cudaFree(kernel.yy); kernel.yy = nullptr; }
    if (kernel.zz) { cudaFree(kernel.zz); kernel.zz = nullptr; }
    if (kernel.xy) { cudaFree(kernel.xy); kernel.xy = nullptr; }
    if (kernel.xz) { cudaFree(kernel.xz); kernel.xz = nullptr; }
    if (kernel.yz) { cudaFree(kernel.yz); kernel.yz = nullptr; }
}

static void free_device_push_map(Context &ctx, DeviceMultilayerPushMap &map) {
    if (map.offsets) {
        cudaFree(map.offsets);
        map.offsets = nullptr;
    }
    if (map.indices) {
        cudaFree(map.indices);
        map.indices = nullptr;
    }
    if (map.weights) {
        cudaFree(map.weights);
        map.weights = nullptr;
    }
    map.cell_count = 0;
    map.entry_count = 0;
    map.pre_normalized = false;
}

static void free_device_pull_csr_map(Context &ctx, DeviceMultilayerPullCsrMap &map) {
    if (map.offsets) {
        cudaFree(map.offsets);
        map.offsets = nullptr;
    }
    if (map.indices) {
        cudaFree(map.indices);
        map.indices = nullptr;
    }
    if (map.weights) {
        cudaFree(map.weights);
        map.weights = nullptr;
    }
    map.cell_count = 0;
    map.entry_count = 0;
    map.active = false;
}

static void free_device_pull_map(Context &ctx, DeviceMultilayerPullMap &map) {
    if (map.indices) {
        cudaFree(map.indices);
        map.indices = nullptr;
    }
    if (map.weights) {
        cudaFree(map.weights);
        map.weights = nullptr;
    }
    map.cell_count = 0;
}

static void unbind_multilayer_fft_workspace(Context &ctx) {
    if (!ctx.fft_workspace_bound_to_multilayer_cache) {
        return;
    }
    ctx.fft_nx = 0;
    ctx.fft_ny = 0;
    ctx.fft_nz = 0;
    ctx.fft_half_nx = 0;
    ctx.fft_cell_count = 0;
    ctx.fft_half_cell_count = 0;
    ctx.fft_real_stride = 0;
    ctx.fft_component_stride = 0;
    ctx.fft_x = nullptr;
    ctx.fft_y = nullptr;
    ctx.fft_z = nullptr;
    ctx.fft_work_area = nullptr;
    ctx.fft_work_area_bytes = 0;
    ctx.fft_plan = 0;
    ctx.fft_plan_inv = 0;
    ctx.fft_plan_valid = false;
    ctx.fft_plan_inv_valid = false;
    ctx.fft_components_share_allocation = false;
    ctx.fft_workspace_bound_to_multilayer_cache = false;
}

static void free_multilayer_fft_workspace(
    Context &ctx,
    DeviceMultilayerFftWorkspace &workspace)
{
    if (workspace.plan_valid) {
        cufftDestroy(workspace.plan);
        workspace.plan = 0;
        workspace.plan_valid = false;
    }
    if (workspace.plan_inv_valid) {
        cufftDestroy(workspace.plan_inv);
        workspace.plan_inv = 0;
        workspace.plan_inv_valid = false;
    }
    if (workspace.work_area) {
        cudaFree(workspace.work_area);
        workspace.work_area = nullptr;
    }
    workspace.work_area_bytes = 0;
    if (workspace.components_share_allocation) {
        if (workspace.fft_x) { cudaFree(workspace.fft_x); }
        workspace.fft_x = nullptr;
        workspace.fft_y = nullptr;
        workspace.fft_z = nullptr;
    } else {
        if (workspace.fft_x) { cudaFree(workspace.fft_x); workspace.fft_x = nullptr; }
        if (workspace.fft_y) { cudaFree(workspace.fft_y); workspace.fft_y = nullptr; }
        if (workspace.fft_z) { cudaFree(workspace.fft_z); workspace.fft_z = nullptr; }
    }
    workspace.half_nx = 0;
    workspace.cell_count = 0;
    workspace.half_cell_count = 0;
    workspace.real_stride = 0;
    workspace.component_stride = 0;
    workspace.components_share_allocation = false;
}

static void free_multilayer_batch_fft_buffers(Context &ctx) {
    if (ctx.multilayer_batch_components_share_allocation) {
        if (ctx.multilayer_batch_source_fft_x) {
            cudaFree(ctx.multilayer_batch_source_fft_x);
        }
        if (ctx.multilayer_batch_destination_fft_x) {
            cudaFree(ctx.multilayer_batch_destination_fft_x);
        }
    } else {
        if (ctx.multilayer_batch_source_fft_x) cudaFree(ctx.multilayer_batch_source_fft_x);
        if (ctx.multilayer_batch_source_fft_y) cudaFree(ctx.multilayer_batch_source_fft_y);
        if (ctx.multilayer_batch_source_fft_z) cudaFree(ctx.multilayer_batch_source_fft_z);
        if (ctx.multilayer_batch_destination_fft_x) cudaFree(ctx.multilayer_batch_destination_fft_x);
        if (ctx.multilayer_batch_destination_fft_y) cudaFree(ctx.multilayer_batch_destination_fft_y);
        if (ctx.multilayer_batch_destination_fft_z) cudaFree(ctx.multilayer_batch_destination_fft_z);
    }
    ctx.multilayer_batch_source_fft_x = nullptr;
    ctx.multilayer_batch_source_fft_y = nullptr;
    ctx.multilayer_batch_source_fft_z = nullptr;
    ctx.multilayer_batch_destination_fft_x = nullptr;
    ctx.multilayer_batch_destination_fft_y = nullptr;
    ctx.multilayer_batch_destination_fft_z = nullptr;
    ctx.multilayer_batch_component_stride = 0;
    ctx.multilayer_batch_layer_stride = 0;
    ctx.multilayer_batch_layer_count = 0;
    ctx.multilayer_batch_components_share_allocation = false;
}

static void free_multilayer_fft_workspaces(Context &ctx) {
    unbind_multilayer_fft_workspace(ctx);
    free_multilayer_batch_fft_buffers(ctx);
    for (DeviceMultilayerFftWorkspace &workspace : ctx.multilayer_fft_workspaces) {
        free_multilayer_fft_workspace(ctx, workspace);
    }
    ctx.multilayer_fft_workspaces.clear();
}

static uint64_t flatten_grid_index(uint32_t x, uint32_t y, uint32_t z, const fullmag_fdm_grid_desc &grid) {
    return (static_cast<uint64_t>(z) * grid.ny + y) * grid.nx + x;
}

static uint64_t flatten_real_fft_index(
    uint32_t x,
    uint32_t y,
    uint32_t z,
    const fullmag_fdm_grid_desc &fft_grid)
{
    const uint64_t real_pitch_x =
        static_cast<uint64_t>(fft_grid.nx / 2u + 1u) * 2u;
    return (static_cast<uint64_t>(z) * fft_grid.ny + y) * real_pitch_x + x;
}

static uint64_t clamp_grid_index(int64_t value, uint32_t upper) {
    if (value < 0) return 0;
    const uint64_t last = upper > 0 ? static_cast<uint64_t>(upper - 1) : 0;
    const uint64_t as_u64 = static_cast<uint64_t>(value);
    return as_u64 > last ? last : as_u64;
}

static bool upload_u64_array(
    Context &ctx,
    uint64_t *&dst,
    const std::vector<uint64_t> &src,
    const char *label)
{
    if (src.empty()) {
        return true;
    }
    cudaError_t err = cudaMalloc(
        reinterpret_cast<void **>(&dst),
        src.size() * sizeof(uint64_t));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    err = cudaMemcpy(dst, src.data(), src.size() * sizeof(uint64_t), cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

static bool upload_f64_vector(
    Context &ctx,
    double *&dst,
    const std::vector<double> &src,
    const char *label)
{
    if (src.empty()) {
        return true;
    }
    cudaError_t err = cudaMalloc(
        reinterpret_cast<void **>(&dst),
        src.size() * sizeof(double));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    err = cudaMemcpy(dst, src.data(), src.size() * sizeof(double), cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

static double push_map_axis_overlap(
    double convolution_lo,
    double convolution_hi,
    int64_t native_index,
    double native_spacing)
{
    const double native_lo =
        static_cast<double>(native_index) * native_spacing;
    const double native_hi = native_lo + native_spacing;
    return std::max(
        0.0,
        std::min(convolution_hi, native_hi) -
            std::max(convolution_lo, native_lo));
}

static bool uses_multilayer_transfer_map(fullmag_fdm_transfer_kind kind) {
    return kind == FULLMAG_FDM_TRANSFER_PUSH_PULL ||
        kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
}

static bool uses_centered_aligned_transfer(fullmag_fdm_transfer_kind kind) {
    return kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
}

static void build_push_map_host(
    const fullmag_fdm_grid_desc &native_grid,
    const fullmag_fdm_grid_desc &convolution_grid,
    std::vector<uint64_t> &offsets,
    std::vector<uint64_t> &indices,
    std::vector<double> &weights)
{
    const uint64_t conv_cells = grid_cell_count(convolution_grid);
    offsets.assign(conv_cells + 1, 0);
    indices.clear();
    weights.clear();

    for (uint32_t cz = 0; cz < convolution_grid.nz; ++cz) {
        for (uint32_t cy = 0; cy < convolution_grid.ny; ++cy) {
            for (uint32_t cx = 0; cx < convolution_grid.nx; ++cx) {
                const uint64_t conv_idx = flatten_grid_index(cx, cy, cz, convolution_grid);
                offsets[conv_idx] = indices.size();

                const double c_lo_x = static_cast<double>(cx) * convolution_grid.dx;
                const double c_lo_y = static_cast<double>(cy) * convolution_grid.dy;
                const double c_lo_z = static_cast<double>(cz) * convolution_grid.dz;
                const double c_hi_x = c_lo_x + convolution_grid.dx;
                const double c_hi_y = c_lo_y + convolution_grid.dy;
                const double c_hi_z = c_lo_z + convolution_grid.dz;

                const int64_t nx_lo = static_cast<int64_t>(std::floor(c_lo_x / native_grid.dx));
                const int64_t nx_hi = static_cast<int64_t>(std::ceil(c_hi_x / native_grid.dx));
                const int64_t ny_lo = static_cast<int64_t>(std::floor(c_lo_y / native_grid.dy));
                const int64_t ny_hi = static_cast<int64_t>(std::ceil(c_hi_y / native_grid.dy));
                const int64_t nz_lo = static_cast<int64_t>(std::floor(c_lo_z / native_grid.dz));
                const int64_t nz_hi = static_cast<int64_t>(std::ceil(c_hi_z / native_grid.dz));

                for (int64_t nz = nz_lo; nz < nz_hi; ++nz) {
                    if (nz < 0 || nz >= static_cast<int64_t>(native_grid.nz)) continue;
                    const double oz = push_map_axis_overlap(
                        c_lo_z, c_hi_z, nz, native_grid.dz);
                    if (oz <= 0.0) continue;
                    for (int64_t ny = ny_lo; ny < ny_hi; ++ny) {
                        if (ny < 0 || ny >= static_cast<int64_t>(native_grid.ny)) continue;
                        const double oy = push_map_axis_overlap(
                            c_lo_y, c_hi_y, ny, native_grid.dy);
                        if (oy <= 0.0) continue;
                        for (int64_t nx = nx_lo; nx < nx_hi; ++nx) {
                            if (nx < 0 || nx >= static_cast<int64_t>(native_grid.nx)) continue;
                            const double ox = push_map_axis_overlap(
                                c_lo_x, c_hi_x, nx, native_grid.dx);
                            if (ox <= 0.0) continue;

                            indices.push_back(flatten_grid_index(
                                static_cast<uint32_t>(nx),
                                static_cast<uint32_t>(ny),
                                static_cast<uint32_t>(nz),
                                native_grid));
                            weights.push_back(ox * oy * oz);
                        }
                    }
                }
            }
        }
    }
    offsets[conv_cells] = indices.size();
}

static void build_pull_map_host(
    const fullmag_fdm_grid_desc &native_grid,
    const fullmag_fdm_grid_desc &convolution_grid,
    const fullmag_fdm_grid_desc &fft_grid,
    std::vector<uint64_t> &indices,
    std::vector<double> &weights)
{
    const uint64_t native_cells = grid_cell_count(native_grid);
    indices.assign(native_cells * 8, 0);
    weights.assign(native_cells * 8, 0.0);

    for (uint32_t nz = 0; nz < native_grid.nz; ++nz) {
        for (uint32_t ny = 0; ny < native_grid.ny; ++ny) {
            for (uint32_t nx = 0; nx < native_grid.nx; ++nx) {
                const uint64_t native_idx = flatten_grid_index(nx, ny, nz, native_grid);
                const double fx = ((static_cast<double>(nx) + 0.5) * native_grid.dx) / convolution_grid.dx - 0.5;
                const double fy = ((static_cast<double>(ny) + 0.5) * native_grid.dy) / convolution_grid.dy - 0.5;
                const double fz = ((static_cast<double>(nz) + 0.5) * native_grid.dz) / convolution_grid.dz - 0.5;

                const double x_floor = std::floor(fx);
                const double y_floor = std::floor(fy);
                const double z_floor = std::floor(fz);
                const int64_t x0 = static_cast<int64_t>(x_floor);
                const int64_t y0 = static_cast<int64_t>(y_floor);
                const int64_t z0 = static_cast<int64_t>(z_floor);
                const double wx = fx - x_floor;
                const double wy = fy - y_floor;
                const double wz = fz - z_floor;

                uint64_t corner = 0;
                for (int dz = 0; dz < 2; ++dz) {
                    const uint32_t iz = static_cast<uint32_t>(clamp_grid_index(z0 + dz, convolution_grid.nz));
                    const double wz_i = dz == 0 ? 1.0 - wz : wz;
                    for (int dy = 0; dy < 2; ++dy) {
                        const uint32_t iy = static_cast<uint32_t>(clamp_grid_index(y0 + dy, convolution_grid.ny));
                        const double wy_i = dy == 0 ? 1.0 - wy : wy;
                        for (int dx = 0; dx < 2; ++dx) {
                            const uint32_t ix = static_cast<uint32_t>(clamp_grid_index(x0 + dx, convolution_grid.nx));
                            const double wx_i = dx == 0 ? 1.0 - wx : wx;
                            const uint64_t dst = native_idx * 8 + corner;
                            indices[dst] = flatten_real_fft_index(ix, iy, iz, fft_grid);
                            weights[dst] = wx_i * wy_i * wz_i;
                            ++corner;
                        }
                    }
                }
            }
        }
    }
}

static void build_centered_aligned_push_map_host(
    const fullmag_fdm_grid_desc &native_grid,
    const fullmag_fdm_grid_desc &convolution_grid,
    std::vector<uint64_t> &offsets,
    std::vector<uint64_t> &indices,
    std::vector<double> &weights)
{
    const uint64_t conv_cells = grid_cell_count(convolution_grid);
    const uint32_t offset_x = (convolution_grid.nx - native_grid.nx) / 2u;
    const uint32_t offset_y = (convolution_grid.ny - native_grid.ny) / 2u;
    offsets.assign(conv_cells + 1, 0);
    indices.clear();
    weights.clear();
    indices.reserve(grid_cell_count(native_grid));
    weights.reserve(grid_cell_count(native_grid));

    for (uint32_t cz = 0; cz < convolution_grid.nz; ++cz) {
        for (uint32_t cy = 0; cy < convolution_grid.ny; ++cy) {
            for (uint32_t cx = 0; cx < convolution_grid.nx; ++cx) {
                const uint64_t conv_idx =
                    flatten_grid_index(cx, cy, cz, convolution_grid);
                offsets[conv_idx] = indices.size();
                if (cz >= native_grid.nz ||
                    cx < offset_x || cx >= offset_x + native_grid.nx ||
                    cy < offset_y || cy >= offset_y + native_grid.ny) {
                    continue;
                }

                indices.push_back(flatten_grid_index(
                    cx - offset_x,
                    cy - offset_y,
                    cz,
                    native_grid));
                // The centered-aligned descriptor is restricted to equal
                // cell volumes, so this one-entry average is exactly the
                // CPU volume-weighted push (coefficient one).
                weights.push_back(1.0);
            }
        }
    }
    offsets[conv_cells] = indices.size();
}

static void build_centered_aligned_pull_map_host(
    const fullmag_fdm_grid_desc &native_grid,
    const fullmag_fdm_grid_desc &convolution_grid,
    const fullmag_fdm_grid_desc &fft_grid,
    std::vector<uint64_t> &indices,
    std::vector<double> &weights)
{
    const uint64_t native_cells = grid_cell_count(native_grid);
    const uint32_t offset_x = (convolution_grid.nx - native_grid.nx) / 2u;
    const uint32_t offset_y = (convolution_grid.ny - native_grid.ny) / 2u;
    indices.assign(native_cells * 8, 0);
    weights.assign(native_cells * 8, 0.0);

    for (uint32_t nz = 0; nz < native_grid.nz; ++nz) {
        for (uint32_t ny = 0; ny < native_grid.ny; ++ny) {
            for (uint32_t nx = 0; nx < native_grid.nx; ++nx) {
                const uint64_t native_idx =
                    flatten_grid_index(nx, ny, nz, native_grid);
                const uint64_t fft_idx = flatten_real_fft_index(
                    nx + offset_x,
                    ny + offset_y,
                    nz,
                    fft_grid);
                const uint64_t map_base = native_idx * 8;
                // The pull kernel dereferences every corner even when its
                // weight is zero. Repeating the valid aligned source index
                // keeps all eight addresses valid while implementing an
                // exact one-hot crop, the transpose of the push map above.
                for (uint32_t corner = 0; corner < 8; ++corner) {
                    indices[map_base + corner] = fft_idx;
                }
                weights[map_base] = 1.0;
            }
        }
    }
}

static bool count_push_axis_overlaps(
    Context &ctx,
    uint32_t convolution_count,
    double convolution_spacing,
    uint32_t native_count,
    double native_spacing,
    uint64_t &overlap_count)
{
    overlap_count = 0;
    constexpr uint64_t maximum = std::numeric_limits<uint64_t>::max();
    const long double int64_max =
        static_cast<long double>(std::numeric_limits<int64_t>::max());

    for (uint32_t convolution_index = 0;
         convolution_index < convolution_count;
         ++convolution_index)
    {
        const double convolution_lo =
            static_cast<double>(convolution_index) * convolution_spacing;
        const double convolution_hi = convolution_lo + convolution_spacing;
        const double native_lo = std::floor(convolution_lo / native_spacing);
        const double native_hi = std::ceil(convolution_hi / native_spacing);
        if (!std::isfinite(native_lo) || !std::isfinite(native_hi) ||
            static_cast<long double>(native_lo) > int64_max ||
            static_cast<long double>(native_hi) > int64_max)
        {
            ctx.last_error =
                "multilayer push-map overlap range exceeds int64";
            return false;
        }

        const int64_t native_lo_index = static_cast<int64_t>(native_lo);
        const int64_t native_hi_index = static_cast<int64_t>(native_hi);
        for (int64_t native_index = native_lo_index;
             native_index < native_hi_index;
             ++native_index)
        {
            if (native_index < 0 ||
                native_index >= static_cast<int64_t>(native_count) ||
                push_map_axis_overlap(
                    convolution_lo,
                    convolution_hi,
                    native_index,
                    native_spacing) <= 0.0)
            {
                continue;
            }
            if (overlap_count == maximum) {
                ctx.last_error =
                    "fdm_gpu_workspace_oom_preflight: aggregate workspace byte count overflows uint64_t";
                return false;
            }
            ++overlap_count;
        }
    }
    return true;
}

static bool count_push_map_entries(
    Context &ctx,
    const fullmag_fdm_grid_desc &native_grid,
    const fullmag_fdm_grid_desc &convolution_grid,
    uint64_t &entry_count)
{
    uint64_t overlap_x = 0;
    uint64_t overlap_y = 0;
    uint64_t overlap_z = 0;
    if (!count_push_axis_overlaps(
            ctx,
            convolution_grid.nx,
            convolution_grid.dx,
            native_grid.nx,
            native_grid.dx,
            overlap_x) ||
        !count_push_axis_overlaps(
            ctx,
            convolution_grid.ny,
            convolution_grid.dy,
            native_grid.ny,
            native_grid.dy,
            overlap_y) ||
        !count_push_axis_overlaps(
            ctx,
            convolution_grid.nz,
            convolution_grid.dz,
            native_grid.nz,
            native_grid.dz,
            overlap_z))
    {
        return false;
    }

    constexpr uint64_t maximum = std::numeric_limits<uint64_t>::max();
    if (overlap_x != 0 && overlap_y > maximum / overlap_x) {
        ctx.last_error =
            "fdm_gpu_workspace_oom_preflight: aggregate workspace byte count overflows uint64_t";
        return false;
    }
    const uint64_t overlap_xy = overlap_x * overlap_y;
    if (overlap_xy != 0 && overlap_z > maximum / overlap_xy) {
        ctx.last_error =
            "fdm_gpu_workspace_oom_preflight: aggregate workspace byte count overflows uint64_t";
        return false;
    }
    entry_count = overlap_xy * overlap_z;
    return true;
}

struct MultilayerWorkspaceEstimate {
    uint64_t layer_bytes = 0;
    uint64_t kernel_bytes = 0;
    uint64_t push_map_bytes = 0;
    uint64_t pull_map_bytes = 0;
    uint64_t fft_buffer_bytes = 0;
    uint64_t fft_work_area_upper_bound_bytes = 0;
    uint64_t batch_fft_bytes = 0;
    uint64_t total_bytes = 0;
    uint64_t allocation_count = 0;
};

struct GpuWorkspaceBudget {
    uint64_t usable_device_bytes = 0;
    uint64_t free_device_bytes = 0;
    uint64_t total_device_bytes = 0;
    uint64_t safety_reserve_bytes = 0;
};

static bool multilayer_workspace_overflow(Context &ctx) {
    ctx.last_error =
        "fdm_gpu_workspace_oom_preflight: aggregate workspace byte count overflows uint64_t";
    return false;
}

static bool add_multilayer_workspace_allocations(
    Context &ctx,
    MultilayerWorkspaceEstimate &estimate,
    uint64_t &component_bytes,
    uint64_t allocation_count,
    uint64_t bytes_per_allocation)
{
    if (allocation_count == 0 || bytes_per_allocation == 0) {
        return true;
    }
    constexpr uint64_t maximum = std::numeric_limits<uint64_t>::max();
    constexpr uint64_t maximum_device_allocation_count = 65536;
    if (estimate.allocation_count > maximum - allocation_count) {
        return multilayer_workspace_overflow(ctx);
    }
    const uint64_t new_allocation_count =
        estimate.allocation_count + allocation_count;
    if (new_allocation_count > maximum_device_allocation_count) {
        ctx.last_error =
            "fdm_gpu_workspace_allocation_count_preflight: required_device_allocations=" +
            std::to_string(new_allocation_count) +
            " maximum_device_allocations=" +
            std::to_string(maximum_device_allocation_count);
        return false;
    }
    if (bytes_per_allocation > maximum / allocation_count) {
        return multilayer_workspace_overflow(ctx);
    }
    const uint64_t requested_bytes =
        allocation_count * bytes_per_allocation;
    if (component_bytes > maximum - requested_bytes ||
        estimate.total_bytes > maximum - requested_bytes)
    {
        return multilayer_workspace_overflow(ctx);
    }
    component_bytes += requested_bytes;
    estimate.total_bytes += requested_bytes;
    estimate.allocation_count = new_allocation_count;
    return true;
}

static bool query_gpu_workspace_budget(
    Context &ctx,
    GpuWorkspaceBudget &budget)
{
    size_t free_device_bytes = 0;
    size_t total_device_bytes = 0;
    const cudaError_t query_status =
        ::cudaMemGetInfo(&free_device_bytes, &total_device_bytes);
    if (query_status != cudaSuccess) {
        ctx.last_error =
            "fdm_gpu_workspace_memory_query_failed: cuda_error=" +
            std::to_string(static_cast<int>(query_status));
        return false;
    }
    constexpr uint64_t minimum_safety_reserve =
        uint64_t{256} * 1024 * 1024;
    budget.total_device_bytes =
        static_cast<uint64_t>(total_device_bytes);
    budget.free_device_bytes =
        static_cast<uint64_t>(free_device_bytes);
    budget.safety_reserve_bytes = std::max(
        minimum_safety_reserve,
        budget.total_device_bytes / 20);
    budget.usable_device_bytes =
        budget.free_device_bytes > budget.safety_reserve_bytes
            ? budget.free_device_bytes - budget.safety_reserve_bytes
            : 0;
    return true;
}

static bool multilayer_workspace_fits_budget(
    Context &ctx,
    const MultilayerWorkspaceEstimate &estimate,
    const GpuWorkspaceBudget &budget)
{
    if (estimate.total_bytes <= budget.usable_device_bytes) {
        return true;
    }
    ctx.last_error =
        "fdm_gpu_workspace_oom_preflight: required_aggregate_multilayer_workspace_bytes=" +
        std::to_string(estimate.total_bytes) +
        " layer_bytes=" + std::to_string(estimate.layer_bytes) +
        " kernel_bytes=" + std::to_string(estimate.kernel_bytes) +
        " push_map_bytes=" + std::to_string(estimate.push_map_bytes) +
        " pull_map_bytes=" + std::to_string(estimate.pull_map_bytes) +
        " fft_buffer_bytes=" + std::to_string(estimate.fft_buffer_bytes) +
        " fft_work_area_upper_bound_bytes=" +
        std::to_string(estimate.fft_work_area_upper_bound_bytes) +
        " batch_fft_bytes=" + std::to_string(estimate.batch_fft_bytes) +
        " required_device_allocations=" +
        std::to_string(estimate.allocation_count) +
        " usable_device_bytes=" +
        std::to_string(budget.usable_device_bytes) +
        " free_device_bytes=" + std::to_string(budget.free_device_bytes) +
        " total_device_bytes=" + std::to_string(budget.total_device_bytes) +
        " safety_reserve_bytes=" +
        std::to_string(budget.safety_reserve_bytes);
    return false;
}

bool context_preflight_multilayer_workspace_v2(
    Context &ctx,
    const fullmag_fdm_multilayer_plan_desc_v2 &plan)
{
    constexpr uint64_t maximum = std::numeric_limits<uint64_t>::max();
    GpuWorkspaceBudget budget;
    if (!query_gpu_workspace_budget(ctx, budget)) {
        return false;
    }
    MultilayerWorkspaceEstimate estimate;
    auto overflow = [&]() -> bool {
        return multilayer_workspace_overflow(ctx);
    };
    auto multiply = [&](uint64_t lhs, uint64_t rhs, uint64_t &product) -> bool {
        if (lhs != 0 && rhs > maximum / lhs) return overflow();
        product = lhs * rhs;
        return true;
    };

    const uint64_t scalar_bytes = scalar_size(ctx.precision);
    const uint64_t complex_bytes = complex_size(ctx.precision);
    // The frozen multilayer v2 descriptor cannot carry rotated DMI. Its
    // versioned setter allocates and validates that optional workspace as a
    // separate transaction after the base multilayer plan has been uploaded.
    const uint64_t layer_vector_component_count = 11 * 3;
    for (uint32_t layer_index = 0;
         layer_index < plan.layer_count;
         ++layer_index)
    {
        const fullmag_fdm_layer_desc_v2 &layer = plan.layers[layer_index];
        const uint64_t native_cells = grid_cell_count(layer.native_grid);
        uint64_t layer_component_bytes = 0;
        if (!multiply(
                native_cells,
                scalar_bytes,
                layer_component_bytes) ||
            !add_multilayer_workspace_allocations(
                ctx,
                estimate,
                estimate.layer_bytes,
                layer_vector_component_count,
                layer_component_bytes))
        {
            return false;
        }
        if (layer.active_mask != nullptr &&
            !add_multilayer_workspace_allocations(
                ctx,
                estimate,
                estimate.layer_bytes,
                1,
                native_cells * sizeof(uint8_t)))
        {
            return false;
        }
    }

    if (plan.kernel_count != 0 && plan.kernels == nullptr) {
        ctx.last_error =
            "kernels pointer must be present when kernel_count is non-zero";
        return false;
    }
    for (uint32_t kernel_index = 0;
         kernel_index < plan.kernel_count;
         ++kernel_index)
    {
        const fullmag_fdm_grid_desc &kgrid = plan.kernels[kernel_index].fft_grid;
        const uint64_t half_nx = static_cast<uint64_t>(kgrid.nx) / 2u + 1u;
        uint64_t half_kernel_len = 0;
        uint64_t kernel_component_bytes = 0;
        if (!multiply(half_nx, kgrid.ny, half_kernel_len) ||
            !multiply(half_kernel_len, kgrid.nz, half_kernel_len) ||
            !multiply(
                half_kernel_len,
                complex_bytes,
                kernel_component_bytes) ||
            !add_multilayer_workspace_allocations(
                ctx,
                estimate,
                estimate.kernel_bytes,
                6,
                kernel_component_bytes))
        {
            return false;
        }
    }

    if (ctx.enable_demag) {
        for (uint32_t layer_index = 0;
             layer_index < plan.layer_count;
             ++layer_index)
        {
            const fullmag_fdm_layer_desc_v2 &layer = plan.layers[layer_index];
            if (!uses_multilayer_transfer_map(layer.transfer_kind)) {
                continue;
            }
            const uint64_t convolution_cells =
                grid_cell_count(layer.convolution_grid);
            if (convolution_cells == maximum) {
                return overflow();
            }
            uint64_t push_offset_bytes = 0;
            if (!multiply(
                    convolution_cells + 1,
                    sizeof(uint64_t),
                    push_offset_bytes) ||
                !add_multilayer_workspace_allocations(
                    ctx,
                    estimate,
                    estimate.push_map_bytes,
                    1,
                    push_offset_bytes))
            {
                return false;
            }
        }

        for (uint32_t kernel_index = 0;
             kernel_index < plan.kernel_count;
             ++kernel_index)
        {
            const fullmag_fdm_tensor_kernel_desc_v2 &kernel =
                plan.kernels[kernel_index];
            const fullmag_fdm_layer_desc_v2 &destination =
                plan.layers[kernel.dst_layer];
            if (!uses_multilayer_transfer_map(destination.transfer_kind)) {
                continue;
            }
            uint64_t pull_entry_count = 0;
            uint64_t pull_component_bytes = 0;
            if (!multiply(
                    grid_cell_count(destination.native_grid),
                    uint64_t{8},
                    pull_entry_count) ||
                !multiply(
                    pull_entry_count,
                    sizeof(uint64_t),
                    pull_component_bytes) ||
                !add_multilayer_workspace_allocations(
                    ctx,
                    estimate,
                    estimate.pull_map_bytes,
                    2,
                    pull_component_bytes))
            {
                return false;
            }
        }

        std::vector<fullmag_fdm_grid_desc> unique_fft_grids;
        unique_fft_grids.reserve(plan.kernel_count);
        for (uint32_t kernel_index = 0;
             kernel_index < plan.kernel_count;
             ++kernel_index)
        {
            const fullmag_fdm_grid_desc &grid =
                plan.kernels[kernel_index].fft_grid;
            const auto existing = std::find_if(
                unique_fft_grids.begin(),
                unique_fft_grids.end(),
                [&](const fullmag_fdm_grid_desc &candidate) {
                    return candidate.nx == grid.nx &&
                        candidate.ny == grid.ny &&
                        candidate.nz == grid.nz;
                });
            if (existing == unique_fft_grids.end()) {
                unique_fft_grids.push_back(grid);
            }
        }

        for (const fullmag_fdm_grid_desc &grid : unique_fft_grids) {
            const uint64_t fft_cell_count = grid_cell_count(grid);
            const uint64_t half_nx = static_cast<uint64_t>(grid.nx) / 2u + 1u;
            uint64_t half_cell_count = 0;
            uint64_t real_stride = 0;
            if (!multiply(half_nx, grid.ny, half_cell_count) ||
                !multiply(half_cell_count, grid.nz, half_cell_count) ||
                !multiply(half_cell_count, uint64_t{2}, real_stride))
            {
                return false;
            }
            if (fft_cell_count >
                    static_cast<uint64_t>(std::numeric_limits<int>::max()) ||
                real_stride >
                    static_cast<uint64_t>(std::numeric_limits<int>::max()))
            {
                ctx.last_error =
                    "multilayer demag FFT component stride exceeds cuFFT PlanMany limit";
                return false;
            }
            uint64_t fft_buffer_element_count = 0;
            uint64_t fft_buffer_allocation_bytes = 0;
            if (!multiply(
                    half_cell_count,
                    uint64_t{3},
                    fft_buffer_element_count) ||
                !multiply(
                    fft_buffer_element_count,
                    complex_bytes,
                    fft_buffer_allocation_bytes) ||
                !add_multilayer_workspace_allocations(
                    ctx,
                    estimate,
                    estimate.fft_buffer_bytes,
                    1,
                    fft_buffer_allocation_bytes))
            {
                return false;
            }

            // NVIDIA documents 8 * batch * N complex elements as the cuFFT
            // worst case. cufftEstimateMany may understate the eventual
            // cufftMakePlanMany requirement for non-smooth dimensions.
            constexpr uint64_t cufft_work_elements_per_fft_cell = 8 * 3;
            uint64_t fft_work_element_count = 0;
            uint64_t fft_work_area_upper_bound_bytes = 0;
            if (!multiply(
                    fft_cell_count,
                    cufft_work_elements_per_fft_cell,
                    fft_work_element_count) ||
                !multiply(
                    fft_work_element_count,
                    complex_bytes,
                    fft_work_area_upper_bound_bytes) ||
                !add_multilayer_workspace_allocations(
                    ctx,
                    estimate,
                    estimate.fft_work_area_upper_bound_bytes,
                    1,
                    fft_work_area_upper_bound_bytes))
            {
                return false;
            }
        }

        const bool all_batch_eligible_transfers = std::all_of(
            plan.layers,
            plan.layers + plan.layer_count,
            [](const fullmag_fdm_layer_desc_v2 &layer) {
                return layer.transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY ||
                    layer.transfer_kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
            });
        if (all_batch_eligible_transfers) {
            const fullmag_fdm_layer_desc_v2 &first_layer = plan.layers[0];
            auto same_grid = [](
                const fullmag_fdm_grid_desc &lhs,
                const fullmag_fdm_grid_desc &rhs) {
                return lhs.nx == rhs.nx && lhs.ny == rhs.ny &&
                    lhs.nz == rhs.nz && lhs.dx == rhs.dx &&
                    lhs.dy == rhs.dy && lhs.dz == rhs.dz;
            };
            bool batch_geometry_common = true;
            for (uint32_t layer_index = 0;
                 layer_index < plan.layer_count;
                 ++layer_index)
            {
                const fullmag_fdm_layer_desc_v2 &layer =
                    plan.layers[layer_index];
                if (layer.transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY &&
                    !same_grid(layer.native_grid, layer.convolution_grid))
                {
                    if (std::all_of(
                            plan.layers,
                            plan.layers + plan.layer_count,
                            [](const fullmag_fdm_layer_desc_v2 &l) {
                                return l.transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY;
                            })) {
                        ctx.last_error =
                            "D-07 batched multilayer workspace requires identity native/convolution grids";
                        return false;
                    }
                    batch_geometry_common = false;
                    break;
                }
                if (!same_grid(
                        layer.convolution_grid,
                        first_layer.convolution_grid))
                {
                    if (std::all_of(
                            plan.layers,
                            plan.layers + plan.layer_count,
                            [](const fullmag_fdm_layer_desc_v2 &l) {
                                return l.transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY;
                            })) {
                        ctx.last_error =
                            "D-07 batched multilayer workspace requires one common identity layer grid";
                        return false;
                    }
                    batch_geometry_common = false;
                    break;
                }
            }

            if (batch_geometry_common) {
                const fullmag_fdm_grid_desc &fft_grid = plan.kernels[0].fft_grid;
                const uint64_t fft_cell_count = grid_cell_count(fft_grid);
                const uint64_t half_nx = static_cast<uint64_t>(fft_grid.nx) / 2u + 1u;
                uint64_t half_cell_count = 0;
                if (!multiply(half_nx, fft_grid.ny, half_cell_count) ||
                    !multiply(half_cell_count, fft_grid.nz, half_cell_count)) {
                    return false;
                }
                const bool conv_grid_fits_fft =
                    first_layer.convolution_grid.nx <= fft_grid.nx &&
                    first_layer.convolution_grid.ny <= fft_grid.ny &&
                    first_layer.convolution_grid.nz <= fft_grid.nz &&
                    first_layer.convolution_grid.dx == fft_grid.dx &&
                    first_layer.convolution_grid.dy == fft_grid.dy &&
                    first_layer.convolution_grid.dz == fft_grid.dz;
                if (fft_cell_count == 0 || !conv_grid_fits_fft) {
                    ctx.last_error =
                        "D-07 batched multilayer workspace requires a common padded FFT grid";
                    return false;
                }
                for (uint32_t kernel_index = 0;
                     kernel_index < plan.kernel_count;
                     ++kernel_index)
                {
                    const fullmag_fdm_tensor_kernel_desc_v2 &kernel =
                        plan.kernels[kernel_index];
                    if (kernel.kernel_len != fft_cell_count ||
                        !same_grid(kernel.fft_grid, fft_grid) ||
                        kernel.src_layer >= plan.layer_count ||
                        kernel.dst_layer >= plan.layer_count)
                    {
                        ctx.last_error =
                            "D-07 batched multilayer workspace requires one common FFT grid and valid layer pairs";
                        return false;
                    }
                }

                uint64_t batch_element_count = 0;
                if (!multiply(
                        static_cast<uint64_t>(plan.layer_count),
                        uint64_t{3},
                        batch_element_count) ||
                    !multiply(
                        batch_element_count,
                        half_cell_count,
                        batch_element_count) ||
                    !multiply(
                        batch_element_count,
                        complex_bytes,
                        batch_element_count) ||
                    !add_multilayer_workspace_allocations(
                        ctx,
                        estimate,
                        estimate.batch_fft_bytes,
                        2,
                        batch_element_count))
                {
                    return false;
                }
            }
        }

        // Reject obviously oversized plans before the exact push-map walk,
        // which can be proportional to the number of map entries.
        if (!multilayer_workspace_fits_budget(ctx, estimate, budget)) {
            return false;
        }
        for (uint32_t layer_index = 0;
             layer_index < plan.layer_count;
             ++layer_index)
        {
            const fullmag_fdm_layer_desc_v2 &layer = plan.layers[layer_index];
            if (!uses_multilayer_transfer_map(layer.transfer_kind)) {
                continue;
            }
            uint64_t push_entry_count = 0;
            uint64_t push_component_bytes = 0;
            if (!count_push_map_entries(
                    ctx,
                    layer.native_grid,
                    layer.convolution_grid,
                    push_entry_count) ||
                !multiply(
                    push_entry_count,
                    sizeof(uint64_t),
                    push_component_bytes) ||
                !add_multilayer_workspace_allocations(
                    ctx,
                    estimate,
                    estimate.push_map_bytes,
                    push_entry_count == 0 ? 0 : 2,
                    push_component_bytes))
            {
                return false;
            }
        }
    }

    GpuWorkspaceBudget final_budget;
    return query_gpu_workspace_budget(ctx, final_budget) &&
        multilayer_workspace_fits_budget(ctx, estimate, final_budget);
}

static bool build_and_upload_push_map(
    Context &ctx,
    DeviceMultilayerLayer &layer)
{
    if (!uses_multilayer_transfer_map(layer.transfer_kind)) {
        return true;
    }

    std::vector<uint64_t> push_offsets;
    std::vector<uint64_t> push_indices;
    std::vector<double> push_weights;
    if (uses_centered_aligned_transfer(layer.transfer_kind)) {
        build_centered_aligned_push_map_host(
            layer.native_grid,
            layer.convolution_grid,
            push_offsets,
            push_indices,
            push_weights);
    } else {
        build_push_map_host(
            layer.native_grid,
            layer.convolution_grid,
            push_offsets,
            push_indices,
            push_weights);
    }

    layer.push_map.cell_count = layer.convolution_cell_count;
    layer.push_map.entry_count = push_indices.size();
    if (!upload_u64_array(ctx, layer.push_map.offsets, push_offsets, "cudaMemcpy(multilayer_push_map_offsets)") ||
        !upload_u64_array(ctx, layer.push_map.indices, push_indices, "cudaMemcpy(multilayer_push_map_indices)") ||
        !upload_f64_vector(ctx, layer.push_map.weights, push_weights, "cudaMemcpy(multilayer_push_map_weights)"))
    {
        return false;
    }

    return true;
}

static bool build_and_upload_kernel_pull_map(
    Context &ctx,
    DeviceMultilayerTensorKernel &kernel,
    const DeviceMultilayerLayer &dst_layer)
{
    if (!uses_multilayer_transfer_map(dst_layer.transfer_kind)) {
        return true;
    }

    std::vector<uint64_t> pull_indices;
    std::vector<double> pull_weights;
    if (uses_centered_aligned_transfer(dst_layer.transfer_kind)) {
        build_centered_aligned_pull_map_host(
            dst_layer.native_grid,
            dst_layer.convolution_grid,
            kernel.fft_grid,
            pull_indices,
            pull_weights);
    } else {
        build_pull_map_host(
            dst_layer.native_grid,
            dst_layer.convolution_grid,
            kernel.fft_grid,
            pull_indices,
            pull_weights);
    }

    kernel.dst_pull_map.cell_count = dst_layer.cell_count;
    return upload_u64_array(
            ctx,
            kernel.dst_pull_map.indices,
            pull_indices,
            "cudaMemcpy(multilayer_pull_map_indices)") &&
        upload_f64_vector(
            ctx,
            kernel.dst_pull_map.weights,
            pull_weights,
            "cudaMemcpy(multilayer_pull_map_weights)");
}

static bool upload_tensor_kernel_component(
    Context &ctx,
    void *dst,
    const fullmag_fdm_complex64 *src,
    uint64_t len,
    const char *label)
{
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        std::vector<cufftDoubleComplex> values(len);
        for (uint64_t i = 0; i < len; ++i) {
            values[i].x = src[i].re;
            values[i].y = src[i].im;
        }
        cudaError_t err = cudaMemcpy(
            dst,
            values.data(),
            len * sizeof(cufftDoubleComplex),
            cudaMemcpyHostToDevice);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, label, err);
            return false;
        }
        return true;
    }

    std::vector<cufftComplex> values(len);
    for (uint64_t i = 0; i < len; ++i) {
        values[i].x = static_cast<float>(src[i].re);
        values[i].y = static_cast<float>(src[i].im);
    }
    cudaError_t err = cudaMemcpy(
        dst,
        values.data(),
        len * sizeof(cufftComplex),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

static bool upload_tensor_kernel_component_r2c(
    Context &ctx,
    void *dst,
    const fullmag_fdm_complex64 *src,
    const fullmag_fdm_grid_desc &fft_grid,
    uint32_t half_nx,
    uint64_t half_kernel_len,
    const char *label)
{
    const uint64_t px = fft_grid.nx;
    const uint64_t py = fft_grid.ny;
    const uint64_t pz = fft_grid.nz;
    const uint64_t sx = half_nx;
    if (sx == 0 || sx > px || half_kernel_len != sx * py * pz) {
        ctx.last_error = "multilayer R2C kernel half-spectrum dimensions mismatch";
        return false;
    }
    // Extract the Hermitian half-spectrum (0 <= kx < px/2 + 1) from the full
    // complex spectrum supplied over the public C ABI, then reuse the
    // existing upload_tensor_kernel_component H2D path.
    std::vector<fullmag_fdm_complex64> half(static_cast<size_t>(half_kernel_len));
    for (uint64_t z = 0; z < pz; ++z) {
        for (uint64_t y = 0; y < py; ++y) {
            const uint64_t src_row = (z * py + y) * px;
            const uint64_t dst_row = (z * py + y) * sx;
            std::memcpy(
                half.data() + dst_row,
                src + src_row,
                static_cast<size_t>(sx) * sizeof(fullmag_fdm_complex64));
        }
    }
    return upload_tensor_kernel_component(ctx, dst, half.data(), half_kernel_len, label);
}

template <typename Ptr>
static bool free_tracked_mtj_ptr(Context &ctx, Ptr *&ptr) {
    if (ptr == nullptr) {
        return true;
    }
    if (context_gpu_workspace_cuda_free(ctx, const_cast<void *>(reinterpret_cast<const void *>(ptr))) ==
        cudaSuccess) {
        ptr = nullptr;
        return true;
    }
    ctx.gpu_workspace_accounting_valid = false;
    return false;
}

static bool free_multilayer_mtj(Context &ctx) {
    bool released = true;
    released = free_tracked_mtj_ptr(ctx, ctx.mtj_layer_mx) && released;
    released = free_tracked_mtj_ptr(ctx, ctx.mtj_layer_my) && released;
    released = free_tracked_mtj_ptr(ctx, ctx.mtj_layer_mz) && released;
    released = free_tracked_mtj_ptr(ctx, ctx.mtj_layer_active_mask) && released;
    released = free_tracked_mtj_ptr(ctx, ctx.mtj_energy_partials) && released;
    released = free_tracked_mtj_ptr(ctx, ctx.mtj_layer_e_ex) && released;
    released = free_tracked_mtj_ptr(ctx, ctx.mtj_layer_e_ani) && released;
    ctx.mtj_energy_partial_capacity = 0;

    for (DeviceMultilayerMtjIecInterface &iec : ctx.mtj_iec_interfaces) {
        released = free_tracked_mtj_ptr(ctx, iec.lower_cells) && released;
        released = free_tracked_mtj_ptr(ctx, iec.upper_cells) && released;
        released = free_tracked_mtj_ptr(ctx, iec.face_areas) && released;
        released = free_tracked_mtj_ptr(ctx, iec.pair_j1) && released;
        released = free_tracked_mtj_ptr(ctx, iec.pair_j2) && released;
    }
    for (DeviceMultilayerMtjEbInterface &eb : ctx.mtj_eb_interfaces) {
        released = free_tracked_mtj_ptr(ctx, eb.target_cells) && released;
        released = free_tracked_mtj_ptr(ctx, eb.face_areas) && released;
    }
    for (DeviceMultilayerMtjIpmaInterface &ipma : ctx.mtj_ipma_interfaces) {
        released = free_tracked_mtj_ptr(ctx, ipma.target_cells) && released;
        released = free_tracked_mtj_ptr(ctx, ipma.face_areas) && released;
        released = free_tracked_mtj_ptr(ctx, ipma.vcma_barrier_face_map) && released;
    }
    if (released) {
        ctx.mtj_iec_interfaces.clear();
        ctx.mtj_eb_interfaces.clear();
        ctx.mtj_ipma_interfaces.clear();
    }

    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        released = free_tracked_vector_field(ctx, layer.h_mtj) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_iec_target_cells) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_iec_row_offsets) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_iec_partner_layers) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_iec_partner_cells) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_iec_areas) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_iec_j1) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_iec_j2) && released;
        layer.mtj_iec_row_count = 0;

        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_target_cells) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_row_offsets) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_areas) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_jeb) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_krot) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_dir_x) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_dir_y) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_eb_dir_z) && released;
        layer.mtj_eb_row_count = 0;

        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_target_cells) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_row_offsets) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_areas) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_ks) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_norm_x) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_norm_y) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_norm_z) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_vcma_coeff) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_vcma_barrier_idx) && released;
        released = free_tracked_mtj_ptr(ctx, layer.mtj_ipma_vcma_barrier_face) && released;
        layer.mtj_ipma_csr_src_ipma_index.clear();
        layer.mtj_ipma_csr_src_face_index.clear();
        layer.mtj_ipma_row_count = 0;
    }
    ctx.has_multilayer_mtj = false;
    return released;
}

static void free_layer_spatial_material_fields(Context &ctx, DeviceMultilayerLayer &layer) {
    auto free_f64 = [&ctx](double *&ptr) {
        if (ptr) {
            cudaFree(ptr);
            ptr = nullptr;
        }
    };
    free_f64(layer.ms_field);
    free_f64(layer.alpha_field);
    free_f64(layer.ku1_field);
    free_f64(layer.ku2_field);
    free_f64(layer.anisotropy_axis_x);
    free_f64(layer.anisotropy_axis_y);
    free_f64(layer.anisotropy_axis_z);
    free_f64(layer.dmi_vec_x);
    free_f64(layer.dmi_vec_y);
    free_f64(layer.dmi_vec_z);
    layer.dmi_vec_host.clear();
    layer.has_curvilinear_dmi = false;
    layer.dmi_interface_normal[0] = 0.0;
    layer.dmi_interface_normal[1] = 0.0;
    layer.dmi_interface_normal[2] = 1.0;
    free_f64(layer.exchange_face_xp);
    free_f64(layer.exchange_face_yp);
    free_f64(layer.exchange_face_zp);
    layer.has_exchange_faces = false;
}

static bool free_multilayer_plan_v2(Context &ctx) {
    context_destroy_multilayer_mtj_observables(ctx);
    context_destroy_multilayer_tier2_transport(ctx);
    context_destroy_multilayer_mtj_transport_and_circuit(ctx);
    if (ctx.multilayer_bb_partials) cudaFree(ctx.multilayer_bb_partials);
    if (ctx.multilayer_bb_scalars) cudaFree(ctx.multilayer_bb_scalars);
    if (ctx.multilayer_bb_host_pinned) cudaFreeHost(ctx.multilayer_bb_host_pinned);
    if (ctx.multilayer_scalar_partials) cudaFree(ctx.multilayer_scalar_partials);
    if (ctx.multilayer_scalar_results) cudaFree(ctx.multilayer_scalar_results);
    if (ctx.multilayer_scalar_host_pinned) cudaFreeHost(ctx.multilayer_scalar_host_pinned);
    ctx.multilayer_xy_periodic = false;
    ctx.multilayer_pending_endpoint_field_mask = 0;
    ctx.multilayer_bb_history_valid = false;
    ctx.multilayer_bb_evaluation_valid = false;
    ctx.multilayer_bb_partials = nullptr;
    ctx.multilayer_bb_scalars = nullptr;
    ctx.multilayer_bb_host_pinned = nullptr;
    ctx.multilayer_bb_partial_capacity = 0;
    ctx.multilayer_bb_host_pinned_capacity = 0;
    ctx.multilayer_scalar_partials = nullptr;
    ctx.multilayer_scalar_results = nullptr;
    ctx.multilayer_scalar_host_pinned = nullptr;
    ctx.multilayer_scalar_partial_capacity = 0;
    ctx.multilayer_scalar_layer_capacity = 0;
    free_multilayer_fft_workspaces(ctx);
    bool rotated_dmi_released = free_multilayer_mtj(ctx);
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        free_vector_field(layer.m);
        free_vector_field(layer.pre_step_m);
        free_vector_field(layer.h_ex);
        free_vector_field(layer.h_demag);
        free_vector_field(layer.h_dmi);
        rotated_dmi_released =
            free_tracked_vector_field(ctx, layer.h_rotated_dmi) && rotated_dmi_released;
        rotated_dmi_released =
            free_tracked_vector_field(ctx, layer.thermal_noise) && rotated_dmi_released;
        for (DeviceVectorField &ring_slot : layer.supervisor_ring_slots) {
            rotated_dmi_released =
                free_tracked_vector_field(ctx, ring_slot) && rotated_dmi_released;
        }
        layer.supervisor_ring_slots.clear();
        free_vector_field(layer.h_ani);
        free_vector_field(layer.tmp);
        free_vector_field(layer.k1);
        free_vector_field(layer.k2);
        free_vector_field(layer.k3);
        free_vector_field(layer.k4);
        free_device_push_map(ctx, layer.push_map);
        free_device_pull_csr_map(ctx, layer.pull_csr_map);
        if (layer.prescribed_mel.coefficients) {
            cudaFree(layer.prescribed_mel.coefficients);
            layer.prescribed_mel = {};
        }
        if (layer.active_mask) {
            cudaFree(layer.active_mask);
            layer.active_mask = nullptr;
        }
        free_layer_spatial_material_fields(ctx, layer);
        layer.active_mask_host.clear();
    }
    for (DeviceMultilayerTensorKernel &kernel : ctx.multilayer_kernels) {
        free_device_demag_kernel(ctx, kernel.tensor);
        free_device_pull_map(ctx, kernel.dst_pull_map);
    }
    if (rotated_dmi_released) {
        ctx.multilayer_layers.clear();
        ctx.has_multilayer_plan_v2 = false;
    } else {
        // Keep the layer records containing failed tracked frees alive so a
        // subsequent teardown or plan replacement can retry those pointers.
        ctx.gpu_workspace_accounting_valid = false;
        ctx.has_multilayer_plan_v2 = true;
    }
    ctx.multilayer_kernels.clear();
    return rotated_dmi_released;
}

static bool alloc_active_mask(Context &ctx) {
    if (!ctx.has_active_mask) {
        return true;
    }
    size_t bytes = ctx.cell_count * sizeof(uint8_t);
    cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&ctx.active_mask), bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(active_mask)", err);
        return false;
    }
    return true;
}

static void free_active_mask(Context &ctx) {
    if (ctx.active_mask) {
        cudaFree(ctx.active_mask);
        ctx.active_mask = nullptr;
    }
}

static bool alloc_frozen_mask(Context &ctx) {
    if (!ctx.has_frozen_mask) {
        return true;
    }
    const size_t bytes = ctx.cell_count * sizeof(uint8_t);
    const cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&ctx.frozen_mask), bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(frozen_mask)", err);
        return false;
    }
    return true;
}

static void free_frozen_mask(Context &ctx) {
    if (ctx.frozen_mask) {
        cudaFree(ctx.frozen_mask);
        ctx.frozen_mask = nullptr;
    }
    ctx.frozen_cell_count = 0;
}

static bool alloc_sot_active_mask(Context &ctx) {
    if (!ctx.has_sot_active_mask) {
        return true;
    }
    const size_t bytes = ctx.cell_count * sizeof(uint8_t);
    const cudaError_t err =
        cudaMalloc(reinterpret_cast<void **>(&ctx.sot_active_mask), bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(sot_active_mask)", err);
        return false;
    }
    return true;
}

static void free_sot_active_mask(Context &ctx) {
    if (ctx.sot_active_mask) {
        cudaFree(ctx.sot_active_mask);
        ctx.sot_active_mask = nullptr;
    }
}

static bool alloc_slonczewski_active_mask(Context &ctx) {
    if (!ctx.has_slonczewski_active_mask) {
        return true;
    }
    const size_t bytes = ctx.cell_count * sizeof(uint8_t);
    const cudaError_t err =
        cudaMalloc(reinterpret_cast<void **>(&ctx.slonczewski_active_mask), bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(slonczewski_active_mask)", err);
        return false;
    }
    return true;
}

static void free_slonczewski_active_mask(Context &ctx) {
    if (ctx.slonczewski_active_mask) {
        cudaFree(ctx.slonczewski_active_mask);
        ctx.slonczewski_active_mask = nullptr;
    }
}

static bool alloc_region_mask(Context &ctx) {
    if (!ctx.has_region_mask) {
        return true;
    }
    size_t bytes = ctx.cell_count * sizeof(uint32_t);
    cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&ctx.region_mask), bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(region_mask)", err);
        return false;
    }
    return true;
}

static void free_region_mask(Context &ctx) {
    if (ctx.region_mask) {
        cudaFree(ctx.region_mask);
        ctx.region_mask = nullptr;
    }
}

static void free_exchange_faces_and_material_fields(Context &ctx) {
    for (double **ptr : {&ctx.exchange_face_xp, &ctx.exchange_face_yp,
                         &ctx.exchange_face_zp, &ctx.ms_field, &ctx.alpha_field, &ctx.prescribed_mel.coefficients, &ctx.prescribed_mel_scratch}) {
        if (*ptr) {
            cudaFree(*ptr);
            *ptr = nullptr;
        }
    }
}

static bool alloc_reduction_scratch(Context &ctx) {
    const uint64_t adaptive_metric_blocks =
        (ctx.cell_count + 255ULL) / 256ULL;
    const uint64_t scratch_len = std::max<uint64_t>(
        uint64_t{4},
        std::max<uint64_t>(ctx.cell_count, uint64_t{3} * adaptive_metric_blocks));
    cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&ctx.reduction_scratch),
        scratch_len * sizeof(double));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(reduction_scratch)", err);
        return false;
    }
    ctx.reduction_scratch_len = scratch_len;
    err = cudaMalloc(reinterpret_cast<void **>(&ctx.reduction_scratch_aux),
        scratch_len * sizeof(double));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(reduction_scratch_aux)", err);
        cudaFree(ctx.reduction_scratch);
        ctx.reduction_scratch = nullptr;
        ctx.reduction_scratch_len = 0;
        return false;
    }
    ctx.reduction_scratch_aux_len = scratch_len;
    err = cudaMalloc(reinterpret_cast<void **>(&ctx.adaptive_policy_scratch),
        sizeof(AdaptiveDeviceControl));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(adaptive_policy_scratch)", err);
        cudaFree(ctx.reduction_scratch_aux);
        ctx.reduction_scratch_aux = nullptr;
        ctx.reduction_scratch_aux_len = 0;
        cudaFree(ctx.reduction_scratch);
        ctx.reduction_scratch = nullptr;
        ctx.reduction_scratch_len = 0;
        return false;
    }
    err = cudaMalloc(
        reinterpret_cast<void **>(&ctx.adaptive_batch_state),
        sizeof(AdaptiveDeviceBatchState));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(adaptive_batch_state)", err);
        cudaFree(ctx.adaptive_policy_scratch);
        ctx.adaptive_policy_scratch = nullptr;
        cudaFree(ctx.reduction_scratch_aux);
        ctx.reduction_scratch_aux = nullptr;
        ctx.reduction_scratch_aux_len = 0;
        cudaFree(ctx.reduction_scratch);
        ctx.reduction_scratch = nullptr;
        ctx.reduction_scratch_len = 0;
        return false;
    }
    err = cudaMalloc(
        reinterpret_cast<void **>(&ctx.adaptive_accepted_batch),
        ADAPTIVE_ACCEPTED_BATCH_CAPACITY * sizeof(AdaptiveDeviceControl));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(adaptive_accepted_batch)", err);
        cudaFree(ctx.adaptive_batch_state);
        ctx.adaptive_batch_state = nullptr;
        cudaFree(ctx.adaptive_policy_scratch);
        ctx.adaptive_policy_scratch = nullptr;
        cudaFree(ctx.reduction_scratch_aux);
        ctx.reduction_scratch_aux = nullptr;
        ctx.reduction_scratch_aux_len = 0;
        cudaFree(ctx.reduction_scratch);
        ctx.reduction_scratch = nullptr;
        ctx.reduction_scratch_len = 0;
        return false;
    }
    err = cudaMalloc(
        reinterpret_cast<void **>(&ctx.adaptive_attempt_trace_device),
        FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1 *
            sizeof(fullmag_fdm_adaptive_attempt_v1));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(adaptive_attempt_trace_device)", err);
        cudaFree(ctx.adaptive_accepted_batch);
        ctx.adaptive_accepted_batch = nullptr;
        cudaFree(ctx.adaptive_batch_state);
        ctx.adaptive_batch_state = nullptr;
        cudaFree(ctx.adaptive_policy_scratch);
        ctx.adaptive_policy_scratch = nullptr;
        cudaFree(ctx.reduction_scratch_aux);
        ctx.reduction_scratch_aux = nullptr;
        ctx.reduction_scratch_aux_len = 0;
        cudaFree(ctx.reduction_scratch);
        ctx.reduction_scratch = nullptr;
        ctx.reduction_scratch_len = 0;
        return false;
    }
    return true;
}

static void free_reduction_scratch(Context &ctx) {
    context_destroy_adaptive_step_graph(ctx);
    if (ctx.reduction_scratch) {
        cudaFree(ctx.reduction_scratch);
        ctx.reduction_scratch = nullptr;
    }
    ctx.reduction_scratch_len = 0;
    if (ctx.reduction_scratch_aux) {
        cudaFree(ctx.reduction_scratch_aux);
        ctx.reduction_scratch_aux = nullptr;
    }
    ctx.reduction_scratch_aux_len = 0;
    if (ctx.adaptive_policy_scratch) {
        cudaFree(ctx.adaptive_policy_scratch);
        ctx.adaptive_policy_scratch = nullptr;
    }
    if (ctx.adaptive_batch_state) {
        cudaFree(ctx.adaptive_batch_state);
        ctx.adaptive_batch_state = nullptr;
    }
    if (ctx.adaptive_accepted_batch) {
        cudaFree(ctx.adaptive_accepted_batch);
        ctx.adaptive_accepted_batch = nullptr;
    }
    if (ctx.adaptive_attempt_trace_device) {
        cudaFree(ctx.adaptive_attempt_trace_device);
        ctx.adaptive_attempt_trace_device = nullptr;
    }
}

static bool ensure_preview_download_scratch(Context &ctx, size_t required_bytes) {
    if (ctx.preview_download_scratch
        && ctx.preview_download_scratch_len_bytes >= required_bytes)
    {
        return true;
    }
    if (ctx.gpu_workspace_setup_complete) {
        ctx.last_error =
            "synchronous preview exceeds the setup-owned download workspace";
        return false;
    }
    if (ctx.preview_download_scratch) {
        cudaFree(ctx.preview_download_scratch);
        ctx.preview_download_scratch = nullptr;
        ctx.preview_download_scratch_len_bytes = 0;
    }
    cudaError_t err = cudaMalloc(&ctx.preview_download_scratch, required_bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(preview_download_scratch)", err);
        return false;
    }
    ctx.preview_download_scratch_len_bytes = required_bytes;
    return true;
}

static void free_preview_download_scratch(Context &ctx) {
    if (ctx.preview_download_scratch) {
        cudaFree(ctx.preview_download_scratch);
        ctx.preview_download_scratch = nullptr;
    }
    ctx.preview_download_scratch_len_bytes = 0;
}

static void destroy_async_snapshot_resources(AsyncFieldSnapshot &snapshot) {
    if (snapshot.receipt_token) {
        (void)snapshot.receipt_token->invalidate();
    }
    if (snapshot.pool) {
        bool work_complete = !snapshot.needs_wait;
        if (snapshot.needs_wait && !snapshot.done_event_recorded) {
            // Setup can fail after the ready event has been recorded but before
            // the completion event is recorded.  The pool slot's old done
            // event is then not evidence for this request, so drain only this
            // slot's dependency and I/O stream before making it reusable.
            const cudaError_t ready_error = snapshot.ready_event
                ? cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(snapshot.ready_event))
                : cudaSuccess;
            const cudaError_t stream_error = snapshot.stream
                ? cudaStreamSynchronize(reinterpret_cast<cudaStream_t>(snapshot.stream))
                : cudaSuccess;
            work_complete = ready_error == cudaSuccess && stream_error == cudaSuccess;
        }
        release_async_field_snapshot_pool_slot(
            *snapshot.pool,
            snapshot.pool_slot,
            work_complete);
    } else {
        // Defensive cleanup for a partially initialized legacy handle.  New
        // snapshots always lease a persistent pool slot and never enter this
        // branch after successful acquisition.
        if (snapshot.done_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(snapshot.done_event));
        }
        if (snapshot.staging_done_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(snapshot.staging_done_event));
        }
        if (snapshot.ready_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(snapshot.ready_event));
        }
        if (snapshot.stream) {
            cudaStreamDestroy(reinterpret_cast<cudaStream_t>(snapshot.stream));
        }
        if (snapshot.host_soa) {
            cudaFreeHost(snapshot.host_soa);
        }
        free_vector_field(snapshot.staging);
    }
    snapshot.host_soa = nullptr;
    snapshot.host_soa_len_bytes = 0;
    snapshot.component_count = 3;
    snapshot.stream = nullptr;
    snapshot.ready_event = nullptr;
    snapshot.staging_done_event = nullptr;
    snapshot.done_event = nullptr;
    snapshot.pool.reset();
    snapshot.receipt_token.reset();
    snapshot.pool_slot = kFdmAsyncFieldSnapshotPoolCapacity;
    snapshot.needs_wait = false;
    snapshot.done_event_recorded = false;
}

static void destroy_async_preview_resources(AsyncPreviewSnapshot &snapshot) {
    if (snapshot.receipt_token) {
        (void)snapshot.receipt_token->invalidate();
    }
    if (snapshot.pool) {
        bool work_complete = !snapshot.needs_wait;
        if (snapshot.needs_wait && !snapshot.done_event_recorded) {
            const cudaError_t ready_error = snapshot.ready_event
                ? cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(snapshot.ready_event))
                : cudaSuccess;
            const cudaError_t stream_error = snapshot.stream
                ? cudaStreamSynchronize(reinterpret_cast<cudaStream_t>(snapshot.stream))
                : cudaSuccess;
            work_complete = ready_error == cudaSuccess && stream_error == cudaSuccess;
        }
        release_async_preview_snapshot_pool_slot(
            *snapshot.pool,
            snapshot.pool_slot,
            work_complete);
    } else {
        if (snapshot.done_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(snapshot.done_event));
        }
        if (snapshot.staging_done_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(snapshot.staging_done_event));
        }
        if (snapshot.ready_event) {
            cudaEventDestroy(reinterpret_cast<cudaEvent_t>(snapshot.ready_event));
        }
        if (snapshot.stream) {
            cudaStreamDestroy(reinterpret_cast<cudaStream_t>(snapshot.stream));
        }
        if (snapshot.host_xyz) {
            cudaFreeHost(snapshot.host_xyz);
        }
        if (snapshot.device_xyz) {
            fullmag_fdm_untracked_cuda_free(snapshot.device_xyz);
        }
    }
    snapshot.pool.reset();
    snapshot.receipt_token.reset();
    snapshot.pool_slot = kFdmAsyncPreviewSnapshotPoolCapacity;
    snapshot.done_event = nullptr;
    snapshot.staging_done_event = nullptr;
    snapshot.ready_event = nullptr;
    snapshot.stream = nullptr;
    snapshot.host_xyz = nullptr;
    snapshot.device_xyz = nullptr;
    snapshot.host_xyz_len_bytes = 0;
    snapshot.needs_wait = false;
    snapshot.done_event_recorded = false;
}

template <typename InputScalar, typename OutputScalar>
__global__ void downsample_field_preview_kernel(
    const InputScalar *field_x,
    const InputScalar *field_y,
    const InputScalar *field_z,
    uint32_t full_x,
    uint32_t full_y,
    uint32_t full_z,
    uint32_t preview_x,
    uint32_t preview_y,
    uint32_t preview_z,
    uint32_t z_origin,
    uint32_t z_stride,
    OutputScalar *out_xyz)
{
    uint64_t preview_count =
        static_cast<uint64_t>(preview_x) * preview_y * preview_z;
    uint64_t preview_index =
        static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (preview_index >= preview_count) {
        return;
    }

    uint32_t px = static_cast<uint32_t>(preview_index % preview_x);
    uint32_t py = static_cast<uint32_t>((preview_index / preview_x) % preview_y);
    uint32_t pz = static_cast<uint32_t>(preview_index / (static_cast<uint64_t>(preview_x) * preview_y));

    uint32_t x_start = static_cast<uint32_t>((static_cast<uint64_t>(px) * full_x) / preview_x);
    uint32_t x_end = static_cast<uint32_t>((static_cast<uint64_t>(px + 1) * full_x) / preview_x);
    if (x_end <= x_start) x_end = x_start + 1;
    if (x_end > full_x) x_end = full_x;

    uint32_t y_start = static_cast<uint32_t>((static_cast<uint64_t>(py) * full_y) / preview_y);
    uint32_t y_end = static_cast<uint32_t>((static_cast<uint64_t>(py + 1) * full_y) / preview_y);
    if (y_end <= y_start) y_end = y_start + 1;
    if (y_end > full_y) y_end = full_y;

    uint32_t z_start = z_origin + pz * z_stride;
    if (z_start >= full_z) z_start = full_z - 1;
    uint32_t z_end = z_origin + (pz + 1) * z_stride;
    if (z_end <= z_start) z_end = z_start + 1;
    if (z_end > full_z) z_end = full_z;

    double accum_x = 0.0;
    double accum_y = 0.0;
    double accum_z = 0.0;
    double count = 0.0;

    for (uint32_t z = z_start; z < z_end; ++z) {
        for (uint32_t y = y_start; y < y_end; ++y) {
            for (uint32_t x = x_start; x < x_end; ++x) {
                uint64_t index =
                    (static_cast<uint64_t>(z) * full_y + y) * full_x + x;
                accum_x += static_cast<double>(field_x[index]);
                accum_y += static_cast<double>(field_y[index]);
                accum_z += static_cast<double>(field_z[index]);
                count += 1.0;
            }
        }
    }

    out_xyz[preview_index * 3 + 0] = static_cast<OutputScalar>(accum_x / count);
    out_xyz[preview_index * 3 + 1] = static_cast<OutputScalar>(accum_y / count);
    out_xyz[preview_index * 3 + 2] = static_cast<OutputScalar>(accum_z / count);
}

static bool prepare_single_grid_fft_plan(Context &ctx) {
    ctx.fft_half_nx = ctx.fft_nx / 2u + 1u;
    ctx.fft_cell_count =
        static_cast<uint64_t>(ctx.fft_nx) * ctx.fft_ny * ctx.fft_nz;
    ctx.fft_half_cell_count =
        static_cast<uint64_t>(ctx.fft_half_nx) * ctx.fft_ny * ctx.fft_nz;
    ctx.fft_real_stride = uint64_t{2} * ctx.fft_half_cell_count;

    const int rank = ctx.thin_film_2d_demag ? 2 : 3;
    int dims[3] = {};
    int real_nembed[3] = {};
    int complex_nembed[3] = {};
    const int real_pitch_x = static_cast<int>(uint64_t{2} * ctx.fft_half_nx);
    const int complex_pitch_x = static_cast<int>(ctx.fft_half_nx);
    if (ctx.thin_film_2d_demag) {
        dims[0] = static_cast<int>(ctx.fft_ny);
        dims[1] = static_cast<int>(ctx.fft_nx);
        real_nembed[0] = static_cast<int>(ctx.fft_ny);
        real_nembed[1] = real_pitch_x;
        complex_nembed[0] = static_cast<int>(ctx.fft_ny);
        complex_nembed[1] = complex_pitch_x;
    } else {
        dims[0] = static_cast<int>(ctx.fft_nz);
        dims[1] = static_cast<int>(ctx.fft_ny);
        dims[2] = static_cast<int>(ctx.fft_nx);
        real_nembed[0] = static_cast<int>(ctx.fft_nz);
        real_nembed[1] = static_cast<int>(ctx.fft_ny);
        real_nembed[2] = real_pitch_x;
        complex_nembed[0] = static_cast<int>(ctx.fft_nz);
        complex_nembed[1] = static_cast<int>(ctx.fft_ny);
        complex_nembed[2] = complex_pitch_x;
    }
    const int real_component_stride = static_cast<int>(ctx.fft_real_stride);
    const int complex_component_stride = static_cast<int>(ctx.fft_half_cell_count);
    const cufftType forward_transform = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
        ? CUFFT_D2Z : CUFFT_R2C;
    const cufftType inverse_transform = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
        ? CUFFT_Z2D : CUFFT_C2R;

    cufftResult status = cufftCreate(&ctx.fft_plan);
    if (status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftCreate(single-grid demag forward)", status);
        return false;
    }
    ctx.fft_plan_valid = true;
    status = cufftSetAutoAllocation(ctx.fft_plan, 0);
    if (status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftSetAutoAllocation(single-grid demag forward)", status);
        free_fft_workspace(ctx);
        return false;
    }
    size_t fwd_work_area_bytes = 0;
    status = cufftMakePlanMany(
        ctx.fft_plan,
        rank,
        dims,
        real_nembed,
        1,
        real_component_stride,
        complex_nembed,
        1,
        complex_component_stride,
        forward_transform,
        3,
        &fwd_work_area_bytes);
    if (status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftMakePlanMany(single-grid demag forward, batch=3)", status);
        free_fft_workspace(ctx);
        return false;
    }

    status = cufftCreate(&ctx.fft_plan_inv);
    if (status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftCreate(single-grid demag inverse)", status);
        free_fft_workspace(ctx);
        return false;
    }
    ctx.fft_plan_inv_valid = true;
    status = cufftSetAutoAllocation(ctx.fft_plan_inv, 0);
    if (status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftSetAutoAllocation(single-grid demag inverse)", status);
        free_fft_workspace(ctx);
        return false;
    }
    size_t inv_work_area_bytes = 0;
    status = cufftMakePlanMany(
        ctx.fft_plan_inv,
        rank,
        dims,
        complex_nembed,
        1,
        complex_component_stride,
        real_nembed,
        1,
        real_component_stride,
        inverse_transform,
        3,
        &inv_work_area_bytes);
    if (status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftMakePlanMany(single-grid demag inverse, batch=3)", status);
        free_fft_workspace(ctx);
        return false;
    }

    ctx.fft_work_area_bytes = static_cast<uint64_t>(
        std::max(fwd_work_area_bytes, inv_work_area_bytes));
    return true;
}

static bool alloc_fft_workspace(Context &ctx) {
    if (!ctx.enable_demag) return true;
    if (!ctx.fft_plan_valid || !ctx.fft_plan_inv_valid) {
        ctx.last_error = "single-grid demag FFT plans were not prepared during workspace preflight";
        return false;
    }

    const size_t complex_bytes = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
        ? sizeof(cufftDoubleComplex) : sizeof(cufftComplex);
    const size_t component_bytes = ctx.fft_half_cell_count * complex_bytes;
    cudaError_t status = cudaMalloc(&ctx.fft_x, 3 * component_bytes);
    if (status != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(fft_xyz)", status);
        return false;
    }
    auto *base = static_cast<unsigned char *>(ctx.fft_x);
    ctx.fft_y = base + component_bytes;
    ctx.fft_z = base + 2 * component_bytes;
    ctx.fft_component_stride = ctx.fft_half_cell_count;
    ctx.fft_components_share_allocation = true;

    if (ctx.fft_work_area_bytes > 0) {
        status = cudaMalloc(&ctx.fft_work_area, ctx.fft_work_area_bytes);
        if (status != cudaSuccess) {
            set_cuda_error(ctx, "cudaMalloc(fft_work_area)", status);
            return false;
        }
    }
    cufftResult fft_status = cufftSetWorkArea(ctx.fft_plan, ctx.fft_work_area);
    if (fft_status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftSetWorkArea(single-grid demag forward)", fft_status);
        return false;
    }
    fft_status = cufftSetWorkArea(ctx.fft_plan_inv, ctx.fft_work_area);
    if (fft_status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftSetWorkArea(single-grid demag inverse)", fft_status);
        return false;
    }
    fft_status = cufftSetStream(ctx.fft_plan, context_compute_stream(ctx));
    if (fft_status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftSetStream(single-grid demag forward)", fft_status);
        return false;
    }
    fft_status = cufftSetStream(ctx.fft_plan_inv, context_compute_stream(ctx));
    if (fft_status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftSetStream(single-grid demag inverse)", fft_status);
        return false;
    }
    return true;
}

static void free_fft_workspace(Context &ctx) {
    if (ctx.fft_workspace_bound_to_multilayer_cache) {
        unbind_multilayer_fft_workspace(ctx);
        return;
    }
    if (ctx.fft_plan_valid) {
        cufftDestroy(ctx.fft_plan);
        ctx.fft_plan = 0;
        ctx.fft_plan_valid = false;
    }
    if (ctx.fft_plan_inv_valid) {
        cufftDestroy(ctx.fft_plan_inv);
        ctx.fft_plan_inv = 0;
        ctx.fft_plan_inv_valid = false;
    }
    if (ctx.fft_work_area) {
        cudaFree(ctx.fft_work_area);
        ctx.fft_work_area = nullptr;
    }
    ctx.fft_work_area_bytes = 0;
    if (ctx.fft_components_share_allocation) {
        if (ctx.fft_x) { cudaFree(ctx.fft_x); }
        ctx.fft_x = nullptr;
        ctx.fft_y = nullptr;
        ctx.fft_z = nullptr;
    } else {
        if (ctx.fft_x) { cudaFree(ctx.fft_x); ctx.fft_x = nullptr; }
        if (ctx.fft_y) { cudaFree(ctx.fft_y); ctx.fft_y = nullptr; }
        if (ctx.fft_z) { cudaFree(ctx.fft_z); ctx.fft_z = nullptr; }
    }
    ctx.fft_half_nx = 0;
    ctx.fft_cell_count = 0;
    ctx.fft_half_cell_count = 0;
    ctx.fft_real_stride = 0;
    ctx.fft_component_stride = 0;
    ctx.fft_components_share_allocation = false;
}

static bool multilayer_fft_workspace_matches_grid(
    const DeviceMultilayerFftWorkspace &workspace,
    const fullmag_fdm_grid_desc &grid,
    uint64_t cell_count)
{
    return workspace.plan_valid &&
        workspace.plan_inv_valid &&
        workspace.fft_x != nullptr &&
        workspace.fft_y != nullptr &&
        workspace.fft_z != nullptr &&
        workspace.fft_grid.nx == grid.nx &&
        workspace.fft_grid.ny == grid.ny &&
        workspace.fft_grid.nz == grid.nz &&
        workspace.cell_count == cell_count;
}

static void bind_multilayer_fft_workspace(
    Context &ctx,
    DeviceMultilayerFftWorkspace &workspace)
{
    ctx.fft_nx = workspace.fft_grid.nx;
    ctx.fft_ny = workspace.fft_grid.ny;
    ctx.fft_nz = workspace.fft_grid.nz;
    ctx.fft_half_nx = workspace.half_nx;
    ctx.fft_cell_count = workspace.cell_count;
    ctx.fft_half_cell_count = workspace.half_cell_count;
    ctx.fft_real_stride = workspace.real_stride;
    ctx.fft_component_stride = workspace.component_stride;
    ctx.fft_x = workspace.fft_x;
    ctx.fft_y = workspace.fft_y;
    ctx.fft_z = workspace.fft_z;
    ctx.fft_work_area = workspace.work_area;
    ctx.fft_work_area_bytes = workspace.work_area_bytes;
    ctx.fft_plan = workspace.plan;
    ctx.fft_plan_inv = workspace.plan_inv;
    ctx.fft_plan_valid = workspace.plan_valid;
    ctx.fft_plan_inv_valid = workspace.plan_inv_valid;
    ctx.fft_components_share_allocation = workspace.components_share_allocation;
    ctx.thin_film_2d_demag = workspace.fft_grid.nz == 1;
    ctx.fft_workspace_bound_to_multilayer_cache = true;
}

static bool alloc_multilayer_fft_workspace(
    Context &ctx,
    DeviceMultilayerFftWorkspace &workspace,
    const fullmag_fdm_grid_desc &grid)
{
    workspace.fft_grid = grid;
    workspace.half_nx = grid.nx / 2u + 1u;
    workspace.cell_count = grid_cell_count(grid);
    workspace.half_cell_count =
        static_cast<uint64_t>(workspace.half_nx) * grid.ny * grid.nz;
    workspace.real_stride = uint64_t{2} * workspace.half_cell_count;

    if (workspace.cell_count > static_cast<uint64_t>(std::numeric_limits<int>::max()) ||
        workspace.real_stride > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        ctx.last_error = "multilayer demag FFT component stride exceeds cuFFT PlanMany limit";
        return false;
    }

    const bool thin_film = grid.nz == 1;
    const int rank = thin_film ? 2 : 3;
    int dims[3] = {};
    int real_nembed[3] = {};
    int complex_nembed[3] = {};
    const int real_pitch_x = static_cast<int>(uint64_t{2} * workspace.half_nx);
    const int complex_pitch_x = static_cast<int>(workspace.half_nx);
    if (thin_film) {
        dims[0] = static_cast<int>(grid.ny);
        dims[1] = static_cast<int>(grid.nx);
        real_nembed[0] = static_cast<int>(grid.ny);
        real_nembed[1] = real_pitch_x;
        complex_nembed[0] = static_cast<int>(grid.ny);
        complex_nembed[1] = complex_pitch_x;
    } else {
        dims[0] = static_cast<int>(grid.nz);
        dims[1] = static_cast<int>(grid.ny);
        dims[2] = static_cast<int>(grid.nx);
        real_nembed[0] = static_cast<int>(grid.nz);
        real_nembed[1] = static_cast<int>(grid.ny);
        real_nembed[2] = real_pitch_x;
        complex_nembed[0] = static_cast<int>(grid.nz);
        complex_nembed[1] = static_cast<int>(grid.ny);
        complex_nembed[2] = complex_pitch_x;
    }
    const int real_component_stride = static_cast<int>(workspace.real_stride);
    const int complex_component_stride = static_cast<int>(workspace.half_cell_count);
    const bool is_fp64 = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE;
    const cufftType forward_transform = is_fp64 ? CUFFT_D2Z : CUFFT_R2C;
    const cufftType inverse_transform = is_fp64 ? CUFFT_Z2D : CUFFT_C2R;
    const size_t complex_bytes = is_fp64 ? sizeof(cufftDoubleComplex) : sizeof(cufftComplex);
    const size_t component_bytes = static_cast<size_t>(workspace.half_cell_count) * complex_bytes;

    cudaError_t err = cudaMalloc(&workspace.fft_x, component_bytes * 3);
    if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(multilayer_fft_xyz)", err); return false; }
    auto *base = static_cast<unsigned char *>(workspace.fft_x);
    workspace.fft_y = base + component_bytes;
    workspace.fft_z = base + (2 * component_bytes);
    workspace.component_stride = workspace.half_cell_count;
    workspace.components_share_allocation = true;

    cufftResult fft_err = cufftCreate(&workspace.plan);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftCreate(multilayer D2Z, batch=3)" : "cufftCreate(multilayer R2C, batch=3)",
            fft_err);
        return false;
    }
    workspace.plan_valid = true;

    fft_err = cufftSetAutoAllocation(workspace.plan, 0);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftSetAutoAllocation(multilayer D2Z, batch=3)"
                    : "cufftSetAutoAllocation(multilayer R2C, batch=3)",
            fft_err);
        return false;
    }

    size_t fwd_work_area_bytes = 0;
    fft_err = cufftMakePlanMany(
        workspace.plan,
        rank,
        dims,
        real_nembed,
        1,
        real_component_stride,
        complex_nembed,
        1,
        complex_component_stride,
        forward_transform,
        3,
        &fwd_work_area_bytes);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftMakePlanMany(multilayer D2Z, batch=3)"
                    : "cufftMakePlanMany(multilayer R2C, batch=3)",
            fft_err);
        return false;
    }

    fft_err = cufftCreate(&workspace.plan_inv);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftCreate(multilayer Z2D, batch=3)" : "cufftCreate(multilayer C2R, batch=3)",
            fft_err);
        return false;
    }
    workspace.plan_inv_valid = true;

    fft_err = cufftSetAutoAllocation(workspace.plan_inv, 0);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftSetAutoAllocation(multilayer Z2D, batch=3)"
                    : "cufftSetAutoAllocation(multilayer C2R, batch=3)",
            fft_err);
        return false;
    }

    size_t inv_work_area_bytes = 0;
    fft_err = cufftMakePlanMany(
        workspace.plan_inv,
        rank,
        dims,
        complex_nembed,
        1,
        complex_component_stride,
        real_nembed,
        1,
        real_component_stride,
        inverse_transform,
        3,
        &inv_work_area_bytes);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftMakePlanMany(multilayer Z2D, batch=3)"
                    : "cufftMakePlanMany(multilayer C2R, batch=3)",
            fft_err);
        return false;
    }

    const size_t work_area_bytes = std::max(fwd_work_area_bytes, inv_work_area_bytes);
    workspace.work_area_bytes = static_cast<uint64_t>(work_area_bytes);
    if (work_area_bytes > 0) {
        err = cudaMalloc(&workspace.work_area, work_area_bytes);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(multilayer_fft_work_area)", err); return false; }
    }
    fft_err = cufftSetWorkArea(workspace.plan, workspace.work_area);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftSetWorkArea(multilayer D2Z, batch=3)"
                    : "cufftSetWorkArea(multilayer R2C, batch=3)",
            fft_err);
        return false;
    }
    fft_err = cufftSetWorkArea(workspace.plan_inv, workspace.work_area);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftSetWorkArea(multilayer Z2D, batch=3)"
                    : "cufftSetWorkArea(multilayer C2R, batch=3)",
            fft_err);
        return false;
    }
    cudaStream_t stream = context_compute_stream(ctx);
    fft_err = cufftSetStream(workspace.plan, stream);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftSetStream(multilayer D2Z, batch=3)"
                    : "cufftSetStream(multilayer R2C, batch=3)",
            fft_err);
        return false;
    }
    fft_err = cufftSetStream(workspace.plan_inv, stream);
    if (fft_err != CUFFT_SUCCESS) {
        set_cufft_error(
            ctx,
            is_fp64 ? "cufftSetStream(multilayer Z2D, batch=3)"
                    : "cufftSetStream(multilayer C2R, batch=3)",
            fft_err);
        return false;
    }

    return true;
}

static DeviceMultilayerFftWorkspace *ensure_multilayer_fft_workspace(
    Context &ctx,
    const fullmag_fdm_grid_desc &grid,
    uint64_t cell_count)
{
    for (DeviceMultilayerFftWorkspace &workspace : ctx.multilayer_fft_workspaces) {
        if (multilayer_fft_workspace_matches_grid(workspace, grid, cell_count)) {
            return &workspace;
        }
    }

    if (!ctx.fft_workspace_bound_to_multilayer_cache &&
        (ctx.fft_plan_valid ||
            ctx.fft_plan_inv_valid ||
            ctx.fft_x != nullptr ||
            ctx.fft_y != nullptr ||
            ctx.fft_z != nullptr ||
            ctx.fft_work_area != nullptr))
    {
        free_fft_workspace(ctx);
    }

    ctx.multilayer_fft_workspaces.emplace_back();
    DeviceMultilayerFftWorkspace &workspace = ctx.multilayer_fft_workspaces.back();
    if (!alloc_multilayer_fft_workspace(ctx, workspace, grid)) {
        free_multilayer_fft_workspace(ctx, workspace);
        ctx.multilayer_fft_workspaces.pop_back();
        return nullptr;
    }
    return &workspace;
}

/* ── Public context functions ── */

bool context_alloc_device(Context &ctx) {
    if (!context_create_compute_stream(ctx)) return false;
    if (!alloc_active_mask(ctx)) return false;
    if (!alloc_frozen_mask(ctx)) return false;
    if (ctx.has_frozen_mask && !alloc_vector_field(ctx, ctx.frozen_reference)) return false;
    if (!alloc_sot_active_mask(ctx)) return false;
    if (!alloc_slonczewski_active_mask(ctx)) return false;
    if (!alloc_region_mask(ctx)) return false;
    if (!alloc_reduction_scratch(ctx)) return false;
    if (!alloc_vector_field(ctx, ctx.m))    return false;
    if (!alloc_vector_field(ctx, ctx.h_ex)) return false;
    if (!alloc_vector_field(ctx, ctx.h_demag)) return false;
    if (!alloc_vector_field(ctx, ctx.h_demag_visual)) return false;
    if (!alloc_vector_field(ctx, ctx.h_eff_visual)) return false;
    if (!alloc_vector_field(ctx, ctx.h_ani)) return false;
    if (ctx.has_rotated_interfacial_dmi &&
        !alloc_vector_field(ctx, ctx.h_rotated_dmi)) return false;
    if (!alloc_energy_density(ctx)) return false;
    if (!alloc_vector_field(ctx, ctx.k1))   return false;
    if (!alloc_vector_field(ctx, ctx.tmp))  return false;
    // Every public step captures accepted magnetization before entering the
    // trial. This transaction buffer is therefore part of the setup-owned
    // workspace, never a first-step allocation.
    if (!alloc_vector_field(ctx, ctx.gpu_transport_pre_step_m)) return false;
    if (!alloc_vector_field(ctx, ctx.work)) return false;

    // DP45 / RK23 / RK4: allocate extra stage buffers as needed.
    // DP45 needs k2..k6 + k_fsal; RK23 needs k2, k3, k_fsal; RK4 needs k2, k3, k4.
    // We allocate the union of required buffers per integrator.
    if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_DP45
        || ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK23
        || ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK4) {
        if (!alloc_vector_field(ctx, ctx.k2)) return false;
        if (!alloc_vector_field(ctx, ctx.k3)) return false;
    }
    if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_DP45
        || ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK4) {
        if (!alloc_vector_field(ctx, ctx.k4)) return false;
    }
    if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_DP45) {
        if (!alloc_vector_field(ctx, ctx.k5)) return false;
        if (!alloc_vector_field(ctx, ctx.k6)) return false;
    }
    if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_DP45
        || ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK23) {
        if (!alloc_vector_field(ctx, ctx.k_fsal)) return false;
        // Checkpoint import swaps the accepted FSAL derivative atomically.
        // Its peer buffer is setup-owned so restore never allocates after
        // workspace accounting has been sealed.
        if (!alloc_vector_field(ctx, ctx.gpu_transport_pre_step_abm_f_n)) {
            return false;
        }
        ctx.fsal_valid = false;
    }

    // ABM3: allocate 3 history buffers
    if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_ABM3) {
        if (!alloc_vector_field(ctx, ctx.abm_f_n))  return false;
        if (!alloc_vector_field(ctx, ctx.abm_f_n1)) return false;
        if (!alloc_vector_field(ctx, ctx.abm_f_n2)) return false;
        if (!alloc_vector_field(ctx, ctx.gpu_transport_pre_step_abm_f_n)) {
            return false;
        }
        if (!alloc_vector_field(ctx, ctx.gpu_transport_pre_step_abm_f_n1)) {
            return false;
        }
        if (!alloc_vector_field(ctx, ctx.gpu_transport_pre_step_abm_f_n2)) {
            return false;
        }
        ctx.abm_startup = 0;
        ctx.abm_last_dt = 0.0;
    }

    if (!alloc_fft_workspace(ctx)) return false;
    if (!alloc_demag_kernel(ctx)) return false;
    if (ctx.enable_demag && !ctx.has_demag_tensor_kernel) {
        ctx.last_error =
            "FDM CUDA demag requires validated Newell tensor spectra; automatic native spectrum construction is unavailable";
        return false;
    }

    // Oersted static field buffer
    if (ctx.has_oersted_field) {
        if (!alloc_vector_field(ctx, ctx.h_oe_static)) return false;
    }

    // Per-step cached stochastic thermal field buffer (allocated only when T > 0)
    if (ctx.temperature > 0.0) {
        if (!alloc_vector_field(ctx, ctx.thermal_noise)) return false;
    }
    ctx.thermal_noise_cache_valid = false;

    // Zero out working buffers
    size_t bytes = ctx.cell_count * scalar_size(ctx.precision);
    cudaMemset(ctx.h_ex.x, 0, bytes);
    cudaMemset(ctx.h_ex.y, 0, bytes);
    cudaMemset(ctx.h_ex.z, 0, bytes);
    cudaMemset(ctx.h_demag.x, 0, bytes);
    cudaMemset(ctx.h_demag.y, 0, bytes);
    cudaMemset(ctx.h_demag.z, 0, bytes);
    cudaMemset(ctx.h_demag_visual.x, 0, bytes);
    cudaMemset(ctx.h_demag_visual.y, 0, bytes);
    cudaMemset(ctx.h_demag_visual.z, 0, bytes);
    cudaMemset(ctx.h_eff_visual.x, 0, bytes);
    cudaMemset(ctx.h_eff_visual.y, 0, bytes);
    cudaMemset(ctx.h_eff_visual.z, 0, bytes);
    cudaMemset(ctx.h_ani.x, 0, bytes);
    cudaMemset(ctx.h_ani.y, 0, bytes);
    cudaMemset(ctx.h_ani.z, 0, bytes);
    if (ctx.has_rotated_interfacial_dmi) {
        cudaMemset(ctx.h_rotated_dmi.x, 0, bytes);
        cudaMemset(ctx.h_rotated_dmi.y, 0, bytes);
        cudaMemset(ctx.h_rotated_dmi.z, 0, bytes);
    }
    cudaMemset(ctx.k1.x, 0, bytes);
    cudaMemset(ctx.k1.y, 0, bytes);
    cudaMemset(ctx.k1.z, 0, bytes);
    cudaMemset(ctx.tmp.x, 0, bytes);
    cudaMemset(ctx.tmp.y, 0, bytes);
    cudaMemset(ctx.tmp.z, 0, bytes);
    cudaMemset(ctx.work.x, 0, bytes);
    cudaMemset(ctx.work.y, 0, bytes);
    cudaMemset(ctx.work.z, 0, bytes);
    if (ctx.temperature > 0.0) {
        cudaMemset(ctx.thermal_noise.x, 0, bytes);
        cudaMemset(ctx.thermal_noise.y, 0, bytes);
        cudaMemset(ctx.thermal_noise.z, 0, bytes);
    }
    cudaMemset(ctx.energy_density, 0, bytes);

    if (!initialize_async_field_snapshot_pool(ctx)) return false;
    if (ctx.enable_async_preview_pool && !initialize_async_preview_snapshot_pool(ctx)) {
        destroy_async_field_snapshot_pool(ctx);
        return false;
    }
    if (!ensure_preview_download_scratch(
            ctx, ctx.cell_count * 3u * sizeof(double))) {
        destroy_async_preview_snapshot_pool(ctx);
        destroy_async_field_snapshot_pool(ctx);
        return false;
    }

    return true;
}

static bool copy_field_d2d_async(
    Context &ctx,
    DeviceVectorField &destination,
    const DeviceVectorField &source,
    size_t bytes,
    cudaStream_t stream)
{
    return fullmag_fdm_receipt_cuda_memcpy_async(
               ctx, destination.x, source.x, bytes,
               cudaMemcpyDeviceToDevice, stream) == cudaSuccess &&
        fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, destination.y, source.y, bytes,
            cudaMemcpyDeviceToDevice, stream) == cudaSuccess &&
        fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, destination.z, source.z, bytes,
            cudaMemcpyDeviceToDevice, stream) == cudaSuccess;
}

static void capture_pre_step_metadata(Context &ctx) {
    ctx.gpu_transport_pre_step_step_count = ctx.step_count;
    ctx.gpu_transport_pre_step_accepted_step_index = ctx.accepted_step_index;
    ctx.gpu_transport_pre_step_accepted_state_revision = ctx.accepted_state_revision;
    ctx.gpu_transport_pre_step_current_time = ctx.current_time;
    ctx.gpu_transport_pre_step_mechanical_grid = ctx.mechanical_grid;
    ctx.gpu_transport_pre_step_current_dt = ctx.current_dt;
    ctx.gpu_transport_pre_step_adaptive_has_previous_error =
        ctx.adaptive_has_previous_error;
    ctx.gpu_transport_pre_step_adaptive_previous_error = ctx.adaptive_previous_error;
    ctx.gpu_transport_pre_step_abm_startup = ctx.abm_startup;
    ctx.gpu_transport_pre_step_abm_last_dt = ctx.abm_last_dt;
}

static void restore_pre_step_metadata(Context &ctx) {
    ctx.step_count = ctx.gpu_transport_pre_step_step_count;
    ctx.accepted_step_index = ctx.gpu_transport_pre_step_accepted_step_index;
    ctx.accepted_state_revision = ctx.gpu_transport_pre_step_accepted_state_revision;
    ctx.current_time = ctx.gpu_transport_pre_step_current_time;
    ctx.mechanical_grid = ctx.gpu_transport_pre_step_mechanical_grid;
    ctx.current_dt = ctx.gpu_transport_pre_step_current_dt;
    ctx.trial_dt = 0.0;
    ctx.fsal_valid = false;
    ctx.fsal_pending = false;
    ctx.accepted_step_pending = false;
    ctx.adaptive_has_previous_error =
        ctx.gpu_transport_pre_step_adaptive_has_previous_error;
    ctx.adaptive_previous_error = ctx.gpu_transport_pre_step_adaptive_previous_error;
    ctx.abm_startup = ctx.gpu_transport_pre_step_abm_startup;
    ctx.abm_last_dt = ctx.gpu_transport_pre_step_abm_last_dt;
    ctx.thermal_noise_cache_valid = false;
}

bool context_capture_pre_step_state(Context &ctx) {
    ctx.elasto_pre_step_valid = false;
    if (ctx.has_multilayer_plan_v2) {
        const size_t scalar_bytes = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? sizeof(double) : sizeof(float);
        const cudaStream_t stream = context_compute_stream(ctx);
        uint64_t total_cells = 0;
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            if (layer.cell_count > std::numeric_limits<uint64_t>::max() - total_cells) {
                ctx.step_transaction_accounting_valid = false;
                ctx.last_error = "multilayer transaction cell count overflow";
                return false;
            }
            total_cells += layer.cell_count;
            const size_t bytes = static_cast<size_t>(layer.cell_count) * scalar_bytes;
            if (!copy_field_d2d_async(
                    ctx, layer.pre_step_m, layer.m, bytes, stream)) {
                ctx.step_transaction_accounting_valid = false;
                ctx.last_error = "failed to capture multilayer pre-step magnetization";
                return false;
            }
        }
        if (!context_capture_multilayer_mtj_pre_step_state(ctx)) {
            ctx.step_transaction_accounting_valid = false;
            return false;
        }
        // Multilayer integrators use the same compute stream.  Keeping the
        // snapshot asynchronous preserves ordering without adding a hot-loop
        // synchronization; the receipt or rollback boundary observes errors.
        ctx.multilayer_pre_step_m_valid = true;
        capture_pre_step_metadata(ctx);
        uint64_t payload_bytes = 0;
        if (!context_step_transaction_payload_bytes(
                total_cells, scalar_bytes, false, payload_bytes)) {
            ctx.step_transaction_accounting_valid = false;
        } else {
            (void)context_commit_step_transaction_capture_sample(ctx, payload_bytes);
        }
        return true;
    }
    if (ctx.cell_count == 0) return true;
    if (ctx.gpu_transport_pre_step_m.x == nullptr &&
        !alloc_vector_field(ctx, ctx.gpu_transport_pre_step_m)) {
        ctx.step_transaction_accounting_valid = false;
        return false;
    }
    if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_ABM3 &&
        ((ctx.gpu_transport_pre_step_abm_f_n.x == nullptr &&
          !alloc_vector_field(ctx, ctx.gpu_transport_pre_step_abm_f_n)) ||
         (ctx.gpu_transport_pre_step_abm_f_n1.x == nullptr &&
          !alloc_vector_field(ctx, ctx.gpu_transport_pre_step_abm_f_n1)) ||
         (ctx.gpu_transport_pre_step_abm_f_n2.x == nullptr &&
          !alloc_vector_field(ctx, ctx.gpu_transport_pre_step_abm_f_n2)))) {
        ctx.step_transaction_accounting_valid = false;
        return false;
    }
    const size_t scalar_bytes = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
        ? sizeof(double) : sizeof(float);
    const size_t bytes = static_cast<size_t>(ctx.cell_count) * scalar_bytes;
    const cudaStream_t stream = context_compute_stream(ctx);
    // Legacy fixed-step kernels still publish m on the default stream.  Order
    // that producer before the transaction-owned compute-stream snapshot.
    if (cudaStreamSynchronize(nullptr) != cudaSuccess ||
        cudaMemcpyAsync(ctx.gpu_transport_pre_step_m.x, ctx.m.x, bytes,
                        cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
        cudaMemcpyAsync(ctx.gpu_transport_pre_step_m.y, ctx.m.y, bytes,
                        cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
        cudaMemcpyAsync(ctx.gpu_transport_pre_step_m.z, ctx.m.z, bytes,
                        cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
        cudaStreamSynchronize(stream) != cudaSuccess) {
        ctx.step_transaction_accounting_valid = false;
        ctx.last_error = "failed to capture pre-step magnetization";
        return false;
    }
    ctx.gpu_transport_pre_step_m_valid = true;
    if (ctx.integrator == FULLMAG_FDM_INTEGRATOR_ABM3) {
        if (!copy_field_d2d_async(
                ctx, ctx.gpu_transport_pre_step_abm_f_n, ctx.abm_f_n, bytes, stream) ||
            !copy_field_d2d_async(
                ctx, ctx.gpu_transport_pre_step_abm_f_n1, ctx.abm_f_n1, bytes, stream) ||
            !copy_field_d2d_async(
                ctx, ctx.gpu_transport_pre_step_abm_f_n2, ctx.abm_f_n2, bytes, stream) ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            ctx.gpu_transport_pre_step_m_valid = false;
            ctx.step_transaction_accounting_valid = false;
            ctx.last_error = "failed to capture pre-step ABM history";
            return false;
        }
        ctx.gpu_transport_pre_step_abm_valid = true;
    }
    capture_pre_step_metadata(ctx);
    uint64_t step_transaction_capture_d2d_bytes = 0;
    if (!context_step_transaction_payload_bytes(
            ctx.cell_count, scalar_bytes,
            ctx.integrator == FULLMAG_FDM_INTEGRATOR_ABM3,
            step_transaction_capture_d2d_bytes)) {
        ctx.step_transaction_accounting_valid = false;
    } else {
        (void)context_commit_step_transaction_capture_sample(
            ctx, step_transaction_capture_d2d_bytes);
    }
    return true;
}

bool context_rollback_pre_step_state(Context &ctx) {
    if (ctx.step_transaction_rollback_sample_pending) {
        context_discard_step_transaction_rollback_sample(ctx);
    }
    if (ctx.has_multilayer_plan_v2) {
        if (!ctx.multilayer_pre_step_m_valid) {
            context_discard_step_transaction_rollback_sample(ctx);
            ctx.last_error = "multilayer pre-step magnetization snapshot is unavailable";
            return false;
        }
        const size_t scalar_bytes = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? sizeof(double) : sizeof(float);
        const cudaStream_t stream = context_compute_stream(ctx);
        const auto rollback_started_at = std::chrono::steady_clock::now();
        uint64_t total_cells = 0;
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            if (layer.cell_count > std::numeric_limits<uint64_t>::max() - total_cells) {
                context_discard_step_transaction_rollback_sample(ctx);
                ctx.last_error = "multilayer rollback cell count overflow";
                return false;
            }
            total_cells += layer.cell_count;
            const size_t bytes = static_cast<size_t>(layer.cell_count) * scalar_bytes;
            if (!copy_field_d2d_async(ctx, layer.m, layer.pre_step_m, bytes, stream)) {
                context_discard_step_transaction_rollback_sample(ctx);
                ctx.last_error = "failed to restore multilayer pre-step magnetization";
                return false;
            }
        }
        if (!context_rollback_multilayer_mtj_pre_step_state(ctx)) {
            context_discard_step_transaction_rollback_sample(ctx);
            return false;
        }
        if (cudaStreamSynchronize(stream) != cudaSuccess) {
            context_discard_step_transaction_rollback_sample(ctx);
            ctx.last_error = "failed to complete multilayer magnetization rollback";
            return false;
        }
        const auto rollback_finished_at = std::chrono::steady_clock::now();
        const uint64_t rollback_latency_ns = static_cast<uint64_t>(
            std::chrono::duration_cast<std::chrono::nanoseconds>(
                rollback_finished_at - rollback_started_at).count());
        uint64_t rollback_bytes = 0;
        if (!context_step_transaction_payload_bytes(
                total_cells, scalar_bytes, false, rollback_bytes)) {
            context_discard_step_transaction_rollback_sample(ctx);
        } else {
            (void)context_stage_step_transaction_rollback_sample(
                ctx, rollback_bytes, rollback_latency_ns);
        }
        ctx.multilayer_pre_step_m_valid = false;
        restore_pre_step_metadata(ctx);
        return true;
    }
    if (!ctx.gpu_transport_pre_step_m_valid) {
        context_discard_step_transaction_rollback_sample(ctx);
        ctx.last_error = "pre-step magnetization snapshot is unavailable";
        return false;
    }
    const size_t scalar_bytes = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
        ? sizeof(double) : sizeof(float);
    const size_t bytes = static_cast<size_t>(ctx.cell_count) * scalar_bytes;
    const cudaStream_t stream = context_compute_stream(ctx);
    const bool restored_abm_history = ctx.gpu_transport_pre_step_abm_valid;
    const auto rollback_started_at = std::chrono::steady_clock::now();
    // A rejected legacy fixed-step integrator can still have default-stream
    // writers in flight.  Complete those writers before restoring on the
    // dedicated compute stream.
    if (cudaStreamSynchronize(nullptr) != cudaSuccess) {
        context_discard_step_transaction_rollback_sample(ctx);
        ctx.last_error = "failed to order rejected integrator work before rollback";
        return false;
    }
    // A successful corrector may have advanced mechanics before the final
    // RHS, diagnostics, receipt or transport commit fails. Reuse its backup
    // and order both restores on the same stream before refreshing fields.
    const bool mechanics_restored = !ctx.elasto_pre_step_valid ||
        elastodynamics::elasto_restore_state_from_pre_step(ctx, stream);
    const cudaError_t copy_x = cudaMemcpyAsync(
        ctx.m.x, ctx.gpu_transport_pre_step_m.x, bytes,
        cudaMemcpyDeviceToDevice, stream);
    const cudaError_t copy_y = cudaMemcpyAsync(
        ctx.m.y, ctx.gpu_transport_pre_step_m.y, bytes,
        cudaMemcpyDeviceToDevice, stream);
    const cudaError_t copy_z = cudaMemcpyAsync(
        ctx.m.z, ctx.gpu_transport_pre_step_m.z, bytes,
        cudaMemcpyDeviceToDevice, stream);
    if (copy_x != cudaSuccess || copy_y != cudaSuccess || copy_z != cudaSuccess ||
        cudaStreamSynchronize(stream) != cudaSuccess) {
        context_discard_step_transaction_rollback_sample(ctx);
        ctx.last_error = "failed to restore bound transport pre-step magnetization";
        return false;
    }
    if (!mechanics_restored) {
        context_discard_step_transaction_rollback_sample(ctx);
        ctx.last_error = "failed to restore pre-step elastodynamics state";
        return false;
    }
    ctx.elasto_pre_step_valid = false;
    if (ctx.gpu_transport_pre_step_abm_valid &&
        (!copy_field_d2d_async(
             ctx, ctx.abm_f_n, ctx.gpu_transport_pre_step_abm_f_n, bytes, stream) ||
         !copy_field_d2d_async(
             ctx, ctx.abm_f_n1, ctx.gpu_transport_pre_step_abm_f_n1, bytes, stream) ||
         !copy_field_d2d_async(
             ctx, ctx.abm_f_n2, ctx.gpu_transport_pre_step_abm_f_n2, bytes, stream) ||
         cudaStreamSynchronize(stream) != cudaSuccess)) {
        context_discard_step_transaction_rollback_sample(ctx);
        ctx.last_error = "failed to restore pre-step ABM history";
        return false;
    }
    const auto rollback_finished_at = std::chrono::steady_clock::now();
    const uint64_t rollback_latency_ns = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::nanoseconds>(
            rollback_finished_at - rollback_started_at).count());
    uint64_t step_transaction_rollback_d2d_bytes = 0;
    if (!context_step_transaction_payload_bytes(
            ctx.cell_count, scalar_bytes, restored_abm_history,
            step_transaction_rollback_d2d_bytes)) {
        context_discard_step_transaction_rollback_sample(ctx);
    } else {
        (void)context_stage_step_transaction_rollback_sample(
            ctx, step_transaction_rollback_d2d_bytes, rollback_latency_ns);
    }
    ctx.gpu_transport_pre_step_m_valid = false;
    ctx.gpu_transport_pre_step_abm_valid = false;
    restore_pre_step_metadata(ctx);
    return true;
}

void context_discard_pre_step_state(Context &ctx) {
    ctx.elasto_pre_step_valid = false;
    ctx.gpu_transport_pre_step_m_valid = false;
    ctx.gpu_transport_pre_step_abm_valid = false;
    ctx.multilayer_pre_step_m_valid = false;
}

bool context_prepare_checkpoint_import_staging(
    Context &ctx, bool include_fsal, bool include_abm_history)
{
    const auto field_is_complete = [](const DeviceVectorField &field) {
        return field.x != nullptr && field.y != nullptr && field.z != nullptr;
    };
    if (!field_is_complete(ctx.gpu_transport_pre_step_m)) {
        ctx.last_error =
            "checkpoint import magnetization staging is unavailable after setup";
        return false;
    }
    if ((include_fsal || include_abm_history) &&
        !field_is_complete(ctx.gpu_transport_pre_step_abm_f_n)) {
        ctx.last_error =
            "checkpoint import derivative staging is unavailable after setup";
        return false;
    }
    if (include_abm_history &&
        (!field_is_complete(ctx.gpu_transport_pre_step_abm_f_n1) ||
         !field_is_complete(ctx.gpu_transport_pre_step_abm_f_n2))) {
        ctx.last_error =
            "checkpoint import ABM history staging is unavailable after setup";
        return false;
    }
    return true;
}

void context_commit_checkpoint_import_staging(
    Context &ctx, bool include_fsal, bool include_abm_history)
{
    std::swap(ctx.m, ctx.gpu_transport_pre_step_m);
    if (include_fsal) {
        std::swap(ctx.k_fsal, ctx.gpu_transport_pre_step_abm_f_n);
    }
    if (include_abm_history) {
        std::swap(ctx.abm_f_n, ctx.gpu_transport_pre_step_abm_f_n);
        std::swap(ctx.abm_f_n1, ctx.gpu_transport_pre_step_abm_f_n1);
        std::swap(ctx.abm_f_n2, ctx.gpu_transport_pre_step_abm_f_n2);
    }
    ctx.gpu_transport_pre_step_m_valid = false;
    ctx.gpu_transport_pre_step_abm_valid = false;
}

void context_free_device(Context &ctx) {
    release_distributed_fft_2d(ctx);
    elastodynamics::elasto_free_workspace(ctx);
    destroy_async_preview_snapshot_pool(ctx);
    destroy_async_field_snapshot_pool(ctx);
    context_destroy_compute_stream(ctx);
    (void)free_multilayer_plan_v2(ctx);
    if (ctx.single_layer_bb_partials) cudaFree(ctx.single_layer_bb_partials);
    if (ctx.single_layer_bb_scalars) cudaFree(ctx.single_layer_bb_scalars);
    free_vector_field(ctx.single_layer_ncg_dir);
    ctx.single_layer_bb_history_valid = false;
    ctx.single_layer_bb_evaluation_valid = false;
    ctx.single_layer_bb_partials = nullptr;
    ctx.single_layer_bb_scalars = nullptr;
    ctx.single_layer_bb_partial_capacity = 0;
    free_vector_field(ctx.m);
    free_vector_field(ctx.h_ex);
    free_vector_field(ctx.h_demag);
    free_vector_field(ctx.h_demag_visual);
    free_vector_field(ctx.h_eff_visual);
    free_vector_field(ctx.h_ani);
    (void)free_tracked_vector_field(ctx, ctx.h_rotated_dmi);
    free_energy_density(ctx);
    free_vector_field(ctx.k1);
    free_vector_field(ctx.tmp);
    free_vector_field(ctx.gpu_transport_pre_step_m);
    free_vector_field(ctx.gpu_transport_pre_step_abm_f_n);
    free_vector_field(ctx.gpu_transport_pre_step_abm_f_n1);
    free_vector_field(ctx.gpu_transport_pre_step_abm_f_n2);
    free_vector_field(ctx.work);
    // DP45 stage buffers
    free_vector_field(ctx.k2);
    free_vector_field(ctx.k3);
    free_vector_field(ctx.k4);
    free_vector_field(ctx.k5);
    free_vector_field(ctx.k6);
    free_vector_field(ctx.k_fsal);
    // ABM3 history buffers
    free_vector_field(ctx.abm_f_n);
    free_vector_field(ctx.abm_f_n1);
    free_vector_field(ctx.abm_f_n2);
    // Oersted static field
    free_vector_field(ctx.h_oe_static);
    ctx.h_oe_static_host_f64_x.clear();
    ctx.h_oe_static_host_f64_y.clear();
    ctx.h_oe_static_host_f64_z.clear();
    ctx.h_oe_static_host_f32_x.clear();
    ctx.h_oe_static_host_f32_y.clear();
    ctx.h_oe_static_host_f32_z.clear();
    ctx.h_oe_static_host_valid = false;
    // Cached per-step thermal noise field
    free_vector_field(ctx.thermal_noise);
    ctx.thermal_noise_cache_valid = false;
    // Hysteresis supervisor VRAM ring buffer slots
    for (DeviceVectorField &ring_slot : ctx.supervisor_ring_slots) {
        (void)free_tracked_vector_field(ctx, ring_slot);
    }
    ctx.supervisor_ring_slots.clear();
    ctx.supervisor_ring_slot_count = 0;
    // Regional time-domain field drives
    free_regional_field_drives(ctx);
    free_fft_workspace(ctx);
    free_demag_kernel(ctx);
    free_active_mask(ctx);
    free_frozen_mask(ctx);
    free_vector_field(ctx.frozen_reference);
    free_sot_active_mask(ctx);
    free_slonczewski_active_mask(ctx);
    free_region_mask(ctx);
    free_exchange_faces_and_material_fields(ctx);
    free_boundary_correction(ctx);
    free_reduction_scratch(ctx);
    free_preview_download_scratch(ctx);
    free_anisotropy_fields(ctx);
    free_cubic_anisotropy_fields(ctx);
}

bool context_upload_active_mask(Context &ctx, const uint8_t *mask, uint64_t len) {
    if (!ctx.has_active_mask) {
        return true;
    }
    if (!mask || len != ctx.cell_count) {
        ctx.last_error = "active_mask length mismatch";
        return false;
    }
    cudaError_t err = cudaMemcpy(
        ctx.active_mask,
        mask,
        ctx.cell_count * sizeof(uint8_t),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpy(active_mask)", err);
        return false;
    }
    return true;
}

bool context_upload_frozen_spins(
    Context &ctx,
    const uint8_t *mask,
    uint64_t mask_len,
    const double *reference_xyz,
    uint64_t reference_len)
{
    if (!ctx.has_frozen_mask) {
        return true;
    }
    if (!mask || mask_len != ctx.cell_count || !reference_xyz ||
        reference_len != 3 * ctx.cell_count) {
        ctx.last_error = "frozen_spins_cuda_abi_invalid: expected dense mask[cell_count] and f64 reference[3*cell_count]";
        return false;
    }
    cudaError_t err = cudaMemcpy(
        ctx.frozen_mask,
        mask,
        ctx.cell_count * sizeof(uint8_t),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpy(frozen_mask)", err);
        return false;
    }
    ctx.frozen_cell_count = 0;
    for (uint64_t index = 0; index < ctx.cell_count; ++index) {
        if (mask[index] != 0) ++ctx.frozen_cell_count;
    }

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        std::vector<double> x(ctx.cell_count), y(ctx.cell_count), z(ctx.cell_count);
        for (uint64_t index = 0; index < ctx.cell_count; ++index) {
            x[index] = reference_xyz[3 * index + 0];
            y[index] = reference_xyz[3 * index + 1];
            z[index] = reference_xyz[3 * index + 2];
        }
        if (cudaMemcpy(ctx.frozen_reference.x, x.data(), x.size() * sizeof(double), cudaMemcpyHostToDevice) != cudaSuccess ||
            cudaMemcpy(ctx.frozen_reference.y, y.data(), y.size() * sizeof(double), cudaMemcpyHostToDevice) != cudaSuccess ||
            cudaMemcpy(ctx.frozen_reference.z, z.data(), z.size() * sizeof(double), cudaMemcpyHostToDevice) != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemcpy(frozen_reference)", cudaGetLastError());
            return false;
        }
    } else {
        std::vector<float> x(ctx.cell_count), y(ctx.cell_count), z(ctx.cell_count);
        for (uint64_t index = 0; index < ctx.cell_count; ++index) {
            x[index] = static_cast<float>(reference_xyz[3 * index + 0]);
            y[index] = static_cast<float>(reference_xyz[3 * index + 1]);
            z[index] = static_cast<float>(reference_xyz[3 * index + 2]);
        }
        if (cudaMemcpy(ctx.frozen_reference.x, x.data(), x.size() * sizeof(float), cudaMemcpyHostToDevice) != cudaSuccess ||
            cudaMemcpy(ctx.frozen_reference.y, y.data(), y.size() * sizeof(float), cudaMemcpyHostToDevice) != cudaSuccess ||
            cudaMemcpy(ctx.frozen_reference.z, z.data(), z.size() * sizeof(float), cudaMemcpyHostToDevice) != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemcpy(frozen_reference)", cudaGetLastError());
            return false;
        }
    }
    return true;
}

bool context_upload_sot_active_mask(Context &ctx, const uint8_t *mask, uint64_t len) {
    if (!ctx.has_sot_active_mask) {
        return true;
    }
    if (!mask || len != ctx.cell_count) {
        ctx.last_error = "sot_active_mask length mismatch";
        return false;
    }
    const cudaError_t err = cudaMemcpy(
        ctx.sot_active_mask,
        mask,
        ctx.cell_count * sizeof(uint8_t),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpy(sot_active_mask)", err);
        return false;
    }
    return true;
}

bool context_upload_slonczewski_active_mask(Context &ctx, const uint8_t *mask, uint64_t len) {
    if (!ctx.has_slonczewski_active_mask) {
        return true;
    }
    if (!mask || len != ctx.cell_count) {
        ctx.last_error = "slonczewski_active_mask length mismatch";
        return false;
    }
    const cudaError_t err = cudaMemcpy(
        ctx.slonczewski_active_mask,
        mask,
        ctx.cell_count * sizeof(uint8_t),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpy(slonczewski_active_mask)", err);
        return false;
    }
    return true;
}

bool context_upload_region_mask(Context &ctx, const uint32_t *mask, uint64_t len) {
    if (!ctx.has_region_mask) {
        return true;
    }
    if (!mask || len != ctx.cell_count) {
        ctx.last_error = "region_mask length mismatch";
        return false;
    }
    cudaError_t err = cudaMemcpy(
        ctx.region_mask,
        mask,
        ctx.cell_count * sizeof(uint32_t),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpy(region_mask)", err);
        return false;
    }
    return true;
}

bool context_upload_exchange_faces(
    Context &ctx,
    const double *x_plus,
    const double *y_plus,
    const double *z_plus,
    uint64_t len)
{
    if (!ctx.has_exchange_faces) {
        return true;
    }
    if (!x_plus || !y_plus || !z_plus || len != ctx.cell_count) {
        ctx.last_error = "exchange face coefficients must provide three arrays of cell_count="
            + std::to_string(ctx.cell_count) + " values, got len=" + std::to_string(len);
        return false;
    }
    if (!upload_f64_array(ctx, ctx.exchange_face_xp, x_plus, len, "cudaMalloc(exchange_face_xp)") ||
        !upload_f64_array(ctx, ctx.exchange_face_yp, y_plus, len, "cudaMalloc(exchange_face_yp)") ||
        !upload_f64_array(ctx, ctx.exchange_face_zp, z_plus, len, "cudaMalloc(exchange_face_zp)")) {
        return false;
    }
    ctx.exchange_faces_host.assign(x_plus, x_plus + len);
    ctx.exchange_faces_host.insert(ctx.exchange_faces_host.end(), y_plus, y_plus + len);
    ctx.exchange_faces_host.insert(ctx.exchange_faces_host.end(), z_plus, z_plus + len);
    return true;
}

bool context_upload_prescribed_mel(Context &ctx, uint32_t layer, const double *forms, uint64_t count) {
    if (!forms || ctx.step_count != 0 || ctx.gpu_workspace_observed_step_count != 0 ||
        ctx.accepted_step_pending || (layer == UINT32_MAX) == ctx.has_multilayer_plan_v2 ||
        (layer != UINT32_MAX && layer >= ctx.multilayer_layers.size())) return false;
    const uint64_t cells = layer == UINT32_MAX ? ctx.cell_count : ctx.multilayer_layers[layer].cell_count;
    if ((count != 1 && count != cells) || count > SIZE_MAX / (7*sizeof(double))) return false;
    for (uint64_t k = 0; k < 7*count; ++k)
        if (!std::isfinite(forms[k])) return false;
    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;
    auto &field = layer == UINT32_MAX ? ctx.prescribed_mel : ctx.multilayer_layers[layer].prescribed_mel;
    // A replacement is published only after the new coefficients arrive intact.
    double *next = nullptr;
    if (!upload_f64_array(ctx, next, forms, 7*count, "prescribed magnetoelastic energy")) {
        if (next) cudaFree(next);
        if (setup_extension) context_mark_gpu_workspace_setup_complete(ctx);
        return false;
    }
    // A single scratch buffer serves all layers. Allocation happens only during setup.
    if (cells > (SIZE_MAX / sizeof(double) - 1) / 3) {
        cudaFree(next);
        if (setup_extension) context_mark_gpu_workspace_setup_complete(ctx);
        return false;
    }
    const uint64_t capacity = 3*cells + 1;
    if (capacity > ctx.prescribed_mel_scratch_len) {
        double *scratch = nullptr;
        cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&scratch), capacity*sizeof(double));
        if (err != cudaSuccess) {
            cudaFree(next);
            if (setup_extension) context_mark_gpu_workspace_setup_complete(ctx);
            set_cuda_error(ctx, "prescribed MEL workspace", err);
            return false;
        }
        if (ctx.prescribed_mel_scratch) cudaFree(ctx.prescribed_mel_scratch);
        ctx.prescribed_mel_scratch = scratch;
        ctx.prescribed_mel_scratch_len = capacity;
    }
    if (field.coefficients) cudaFree(field.coefficients);
    field.coefficients = next;
    field.count = count;
    ctx.has_magnetoelastic = true;
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

bool context_upload_material_fields(
    Context &ctx,
    const double *ms_field,
    const double *alpha_field,
    uint64_t len)
{
    if (len != ctx.cell_count) {
        ctx.last_error = "cellwise material fields must have cell_count="
            + std::to_string(ctx.cell_count) + " values, got " + std::to_string(len);
        return false;
    }
    if (ms_field &&
        !upload_f64_array(ctx, ctx.ms_field, ms_field, len, "cudaMalloc(ms_field)")) {
        return false;
    }
    if (alpha_field &&
        !upload_f64_array(ctx, ctx.alpha_field, alpha_field, len, "cudaMalloc(alpha_field)")) {
        return false;
    }
    return true;
}

bool context_upload_demag_kernel_spectra(
    Context &ctx,
    const double *kxx,
    const double *kyy,
    const double *kzz,
    const double *kxy,
    const double *kxz,
    const double *kyz,
    uint64_t len)
{
    if (!ctx.has_demag_tensor_kernel) {
        return true;
    }
    if (!kxx || !kyy || !kzz || !kxy || !kxz || !kyz || len != ctx.fft_cell_count * 2) {
        ctx.last_error = "demag kernel spectrum length mismatch";
        return false;
    }

    const uint64_t px = ctx.fft_nx;
    const uint64_t py = ctx.fft_ny;
    const uint64_t pz = ctx.fft_nz;
    const uint64_t sx = ctx.fft_half_nx;
    const uint64_t half_len = ctx.fft_half_cell_count * 2u;
    if (sx == 0 || half_len == 0 || sx > px) {
        ctx.last_error = "demag FFT half-spectrum dimensions uninitialized";
        return false;
    }
    // Extract the Hermitian half-spectrum (0 <= kx < px/2 + 1) from the full
    // complex spectrum supplied over the public C ABI.
    len = half_len;

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        std::vector<double> half_spectrum(len);
        auto upload = [&](void *dst, const double *full_src, const char *label) -> bool {
            for (uint64_t z = 0; z < pz; ++z) {
                for (uint64_t y = 0; y < py; ++y) {
                    const uint64_t src_row = (z * py + y) * px * 2u;
                    const uint64_t dst_row = (z * py + y) * sx * 2u;
                    std::memcpy(
                        half_spectrum.data() + dst_row,
                        full_src + src_row,
                        static_cast<size_t>(sx * 2u) * sizeof(double));
                }
            }
            const double *src = half_spectrum.data();
            cudaError_t err = cudaMemcpy(
                dst,
                src,
                len * sizeof(double),
                cudaMemcpyHostToDevice);
            if (err != cudaSuccess) {
                set_cuda_error(ctx, label, err);
                return false;
            }
            return true;
        };
        return upload(ctx.demag_kernel.xx, kxx, "cudaMemcpy(kern_xx)")
            && upload(ctx.demag_kernel.yy, kyy, "cudaMemcpy(kern_yy)")
            && upload(ctx.demag_kernel.zz, kzz, "cudaMemcpy(kern_zz)")
            && upload(ctx.demag_kernel.xy, kxy, "cudaMemcpy(kern_xy)")
            && upload(ctx.demag_kernel.xz, kxz, "cudaMemcpy(kern_xz)")
            && upload(ctx.demag_kernel.yz, kyz, "cudaMemcpy(kern_yz)");
    }

    std::vector<float> converted(len);
    auto convert_and_upload = [&](void *dst, const double *full_src, const char *label) -> bool {
        for (uint64_t z = 0; z < pz; ++z) {
            for (uint64_t y = 0; y < py; ++y) {
                const uint64_t src_row = (z * py + y) * px * 2u;
                const uint64_t dst_row = (z * py + y) * sx * 2u;
                for (uint64_t i = 0; i < sx * 2u; ++i) {
                    converted[dst_row + i] = static_cast<float>(full_src[src_row + i]);
                }
            }
        }
        cudaError_t err = cudaMemcpy(
            dst,
            converted.data(),
            len * sizeof(float),
            cudaMemcpyHostToDevice);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, label, err);
            return false;
        }
        return true;
    };

    return convert_and_upload(ctx.demag_kernel.xx, kxx, "cudaMemcpy(kern_xx)")
        && convert_and_upload(ctx.demag_kernel.yy, kyy, "cudaMemcpy(kern_yy)")
        && convert_and_upload(ctx.demag_kernel.zz, kzz, "cudaMemcpy(kern_zz)")
        && convert_and_upload(ctx.demag_kernel.xy, kxy, "cudaMemcpy(kern_xy)")
        && convert_and_upload(ctx.demag_kernel.xz, kxz, "cudaMemcpy(kern_xz)")
        && convert_and_upload(ctx.demag_kernel.yz, kyz, "cudaMemcpy(kern_yz)");
}

bool context_upload_multilayer_plan_v2(
    Context &ctx,
    const fullmag_fdm_multilayer_plan_desc_v2 &plan)
{
    if (!free_multilayer_plan_v2(ctx)) {
        ctx.last_error =
            "cannot replace multilayer plan while tracked rotated DMI allocations remain";
        return false;
    }
    ctx.has_multilayer_plan_v2 = true;
    ctx.multilayer_layers.reserve(plan.layer_count);
    ctx.multilayer_kernels.reserve(plan.kernel_count);

    auto fail = [&]() -> bool {
        free_multilayer_plan_v2(ctx);
        return false;
    };

    for (uint32_t i = 0; i < plan.layer_count; ++i) {
        const fullmag_fdm_layer_desc_v2 &src = plan.layers[i];
        ctx.multilayer_layers.emplace_back();
        DeviceMultilayerLayer &dst = ctx.multilayer_layers.back();
        dst.native_grid = src.native_grid;
        dst.convolution_grid = src.convolution_grid;
        dst.transfer_kind = src.transfer_kind;
        dst.layer_index = src.layer_index;
        dst.z_offset_cells = src.z_offset_cells;
        dst.material = src.material;
        dst.has_uniaxial_anisotropy = src.has_uniaxial_anisotropy != 0;
        dst.Ku1 = src.uniaxial_anisotropy_constant;
        dst.Ku2 = src.uniaxial_anisotropy_k2;
        dst.anisU[0] = src.anisotropy_axis[0];
        dst.anisU[1] = src.anisotropy_axis[1];
        dst.anisU[2] = src.anisotropy_axis[2];
        dst.has_cubic_anisotropy = src.has_cubic_anisotropy != 0;
        dst.Kc1 = src.cubic_Kc1;
        dst.Kc2 = src.cubic_Kc2;
        dst.Kc3 = src.cubic_Kc3;
        dst.cubic_axis1[0] = src.cubic_axis1[0];
        dst.cubic_axis1[1] = src.cubic_axis1[1];
        dst.cubic_axis1[2] = src.cubic_axis1[2];
        dst.cubic_axis2[0] = src.cubic_axis2[0];
        dst.cubic_axis2[1] = src.cubic_axis2[1];
        dst.cubic_axis2[2] = src.cubic_axis2[2];
        dst.cell_count = grid_cell_count(src.native_grid);
        dst.convolution_cell_count = grid_cell_count(src.convolution_grid);
        dst.has_active_mask = src.active_mask != nullptr;

        if (!alloc_vector_field_cells(ctx, dst.m, dst.cell_count, "multilayer_m")) {
            return fail();
        }
        if (!alloc_vector_field_cells(
                ctx, dst.pre_step_m, dst.cell_count, "multilayer_pre_step_m")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.h_ex, dst.cell_count, "multilayer_h_ex")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.h_demag, dst.cell_count, "multilayer_h_demag")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.h_dmi, dst.cell_count, "multilayer_h_dmi")) {
            return fail();
        }
        if (ctx.has_rotated_interfacial_dmi &&
            !alloc_vector_field_cells(
                ctx, dst.h_rotated_dmi, dst.cell_count, "multilayer_h_rotated_dmi")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.h_ani, dst.cell_count, "multilayer_h_ani")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.tmp, dst.cell_count, "multilayer_tmp")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.k1, dst.cell_count, "multilayer_k1")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.k2, dst.cell_count, "multilayer_k2")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.k3, dst.cell_count, "multilayer_k3")) {
            return fail();
        }
        if (!alloc_vector_field_cells(ctx, dst.k4, dst.cell_count, "multilayer_k4")) {
            return fail();
        }
        if (!upload_vector_field_aos_f64(
                ctx,
                dst.m,
                src.initial_magnetization_xyz,
                dst.cell_count,
                "cudaMemcpy(multilayer_m)"))
        {
            return fail();
        }
        const size_t layer_bytes = dst.cell_count * scalar_size(ctx.precision);
        cudaError_t zero_err = cudaMemset(dst.h_ex.x, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_ex.x)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_ex.y, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_ex.y)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_ex.z, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_ex.z)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_demag.x, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_demag.x)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_demag.y, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_demag.y)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_demag.z, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_demag.z)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_dmi.x, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_dmi.x)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_dmi.y, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_dmi.y)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_dmi.z, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_dmi.z)", zero_err);
            return fail();
        }
        if (ctx.has_rotated_interfacial_dmi) {
            zero_err = cudaMemset(dst.h_rotated_dmi.x, 0, layer_bytes);
            if (zero_err != cudaSuccess) {
                set_cuda_error(ctx, "cudaMemset(multilayer_h_rotated_dmi.x)", zero_err);
                return fail();
            }
            zero_err = cudaMemset(dst.h_rotated_dmi.y, 0, layer_bytes);
            if (zero_err != cudaSuccess) {
                set_cuda_error(ctx, "cudaMemset(multilayer_h_rotated_dmi.y)", zero_err);
                return fail();
            }
            zero_err = cudaMemset(dst.h_rotated_dmi.z, 0, layer_bytes);
            if (zero_err != cudaSuccess) {
                set_cuda_error(ctx, "cudaMemset(multilayer_h_rotated_dmi.z)", zero_err);
                return fail();
            }
        }
        zero_err = cudaMemset(dst.h_ani.x, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_ani.x)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_ani.y, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_ani.y)", zero_err);
            return fail();
        }
        zero_err = cudaMemset(dst.h_ani.z, 0, layer_bytes);
        if (zero_err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(multilayer_h_ani.z)", zero_err);
            return fail();
        }
        if (dst.has_active_mask) {
            dst.active_mask_host.assign(src.active_mask, src.active_mask + dst.cell_count);
            cudaError_t err = cudaMalloc(
                reinterpret_cast<void **>(&dst.active_mask),
                dst.cell_count * sizeof(uint8_t));
            if (err != cudaSuccess) {
                set_cuda_error(ctx, "cudaMalloc(multilayer_active_mask)", err);
                return fail();
            }
            err = cudaMemcpy(
                dst.active_mask,
                src.active_mask,
                dst.cell_count * sizeof(uint8_t),
                cudaMemcpyHostToDevice);
            if (err != cudaSuccess) {
                set_cuda_error(ctx, "cudaMemcpy(multilayer_active_mask)", err);
                return fail();
            }
        } else {
            dst.active_mask_host.clear();
        }
    }

    for (uint32_t i = 0; i < plan.kernel_count; ++i) {
        const fullmag_fdm_tensor_kernel_desc_v2 &src = plan.kernels[i];
        ctx.multilayer_kernels.emplace_back();
        DeviceMultilayerTensorKernel &dst = ctx.multilayer_kernels.back();
        dst.fft_grid = src.fft_grid;
        dst.dst_layer = src.dst_layer;
        dst.src_layer = src.src_layer;
        dst.z_shift_meters = src.z_shift_meters;
        dst.kernel_len = src.kernel_len;
        dst.fft_half_nx = src.fft_grid.nx / 2u + 1u;
        dst.half_kernel_len =
            static_cast<uint64_t>(dst.fft_half_nx) * src.fft_grid.ny * src.fft_grid.nz;

        if (!alloc_tensor_kernel_cells(
                ctx, dst.tensor, dst.half_kernel_len, "multilayer_kernel")) {
            return fail();
        }
        if (!upload_tensor_kernel_component_r2c(
                ctx, dst.tensor.xx, src.kernel_xx, dst.fft_grid,
                dst.fft_half_nx, dst.half_kernel_len,
                "cudaMemcpy(multilayer_kernel_xx)") ||
            !upload_tensor_kernel_component_r2c(
                ctx, dst.tensor.yy, src.kernel_yy, dst.fft_grid,
                dst.fft_half_nx, dst.half_kernel_len,
                "cudaMemcpy(multilayer_kernel_yy)") ||
            !upload_tensor_kernel_component_r2c(
                ctx, dst.tensor.zz, src.kernel_zz, dst.fft_grid,
                dst.fft_half_nx, dst.half_kernel_len,
                "cudaMemcpy(multilayer_kernel_zz)") ||
            !upload_tensor_kernel_component_r2c(
                ctx, dst.tensor.xy, src.kernel_xy, dst.fft_grid,
                dst.fft_half_nx, dst.half_kernel_len,
                "cudaMemcpy(multilayer_kernel_xy)") ||
            !upload_tensor_kernel_component_r2c(
                ctx, dst.tensor.xz, src.kernel_xz, dst.fft_grid,
                dst.fft_half_nx, dst.half_kernel_len,
                "cudaMemcpy(multilayer_kernel_xz)") ||
            !upload_tensor_kernel_component_r2c(
                ctx, dst.tensor.yz, src.kernel_yz, dst.fft_grid,
                dst.fft_half_nx, dst.half_kernel_len,
                "cudaMemcpy(multilayer_kernel_yz)"))
        {
            return fail();
        }
    }

    if (ctx.enable_demag && !ctx.multilayer_kernels.empty()) {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            if (!build_and_upload_push_map(ctx, layer)) {
                return fail();
            }
        }
        for (DeviceMultilayerTensorKernel &kernel : ctx.multilayer_kernels) {
            DeviceMultilayerLayer &dst_layer = ctx.multilayer_layers[kernel.dst_layer];
            if (!build_and_upload_kernel_pull_map(ctx, kernel, dst_layer)) {
                return fail();
            }
        }
    }

    return true;
}

static bool vector_field_is_complete(const DeviceVectorField &field) {
    return field.x != nullptr && field.y != nullptr && field.z != nullptr;
}

static bool vector_field_is_empty(const DeviceVectorField &field) {
    return field.x == nullptr && field.y == nullptr && field.z == nullptr;
}

static bool zero_vector_field(
    Context &ctx,
    DeviceVectorField &field,
    uint64_t cell_count,
    const char *label)
{
    if (!vector_field_is_complete(field)) {
        ctx.last_error = std::string(label) + " is incomplete";
        return false;
    }
    const size_t bytes = static_cast<size_t>(cell_count) * scalar_size(ctx.precision);
    const cudaError_t x_error = cudaMemset(field.x, 0, bytes);
    const cudaError_t y_error = x_error == cudaSuccess
        ? cudaMemset(field.y, 0, bytes) : x_error;
    const cudaError_t z_error = y_error == cudaSuccess
        ? cudaMemset(field.z, 0, bytes) : y_error;
    if (z_error != cudaSuccess) {
        set_cuda_error(ctx, label, z_error);
        return false;
    }
    return true;
}

static bool validate_rotated_dmi_workspace_extension(
    Context &ctx,
    uint64_t allocation_count_before,
    uint64_t allocation_bytes_before,
    uint64_t expected_fields,
    uint64_t expected_bytes)
{
    if (!ctx.gpu_workspace_setup_complete) {
        return true;
    }
    const bool baseline_was_current =
        allocation_count_before == ctx.gpu_workspace_setup_device_allocation_count &&
        allocation_bytes_before == ctx.gpu_workspace_setup_device_allocation_bytes;
    const bool monotonic =
        ctx.gpu_workspace_total_device_allocation_count >= allocation_count_before &&
        ctx.gpu_workspace_total_device_allocation_bytes >= allocation_bytes_before;
    const bool exact_extension = monotonic &&
        ctx.gpu_workspace_total_device_allocation_count - allocation_count_before ==
            expected_fields * 3 &&
        ctx.gpu_workspace_total_device_allocation_bytes - allocation_bytes_before ==
            expected_bytes;
    if (!baseline_was_current || !exact_extension ||
        ctx.gpu_workspace_observed_step_count != 0) {
        ctx.gpu_workspace_accounting_valid = false;
        ctx.last_error =
            "rotated DMI workspace extension violated setup accounting";
        return false;
    }
    ctx.gpu_workspace_setup_device_allocation_count =
        ctx.gpu_workspace_total_device_allocation_count;
    ctx.gpu_workspace_setup_device_allocation_bytes =
        ctx.gpu_workspace_total_device_allocation_bytes;
    return true;
}

static void reset_rotated_dmi_workspace_extension_baseline(Context &ctx) {
    if (!ctx.gpu_workspace_setup_complete) {
        return;
    }
    // A failed extension is not a successful setup, but its tracked
    // allocation attempts remain part of the monotonic total counters.  Move
    // the extension baseline forward only after every failed field has been
    // released; the next retry is then checked for its own exact delta.
    ctx.gpu_workspace_setup_device_allocation_count =
        ctx.gpu_workspace_total_device_allocation_count;
    ctx.gpu_workspace_setup_device_allocation_bytes =
        ctx.gpu_workspace_total_device_allocation_bytes;
}

bool context_ensure_rotated_dmi_workspace(Context &ctx) {
    if (!ctx.has_multilayer_plan_v2) {
        if (vector_field_is_complete(ctx.h_rotated_dmi)) {
            return true;
        }
        if (!vector_field_is_empty(ctx.h_rotated_dmi)) {
            ctx.last_error = "rotated DMI observable workspace is incomplete";
            return false;
        }
        const uint64_t allocation_count_before =
            ctx.gpu_workspace_total_device_allocation_count;
        const uint64_t allocation_bytes_before =
            ctx.gpu_workspace_total_device_allocation_bytes;
        if (!alloc_vector_field(ctx, ctx.h_rotated_dmi) ||
            !zero_vector_field(
                ctx, ctx.h_rotated_dmi, ctx.cell_count, "rotated DMI observable")) {
            if (free_tracked_vector_field(ctx, ctx.h_rotated_dmi)) {
                reset_rotated_dmi_workspace_extension_baseline(ctx);
            }
            return false;
        }
        uint64_t expected_bytes = 0;
        const uint64_t scalar_bytes = scalar_size(ctx.precision);
        if (!fullmag_fdm_checked_vector_bytes(
                ctx.cell_count, scalar_bytes, expected_bytes) ||
            !validate_rotated_dmi_workspace_extension(
                ctx,
                allocation_count_before,
                allocation_bytes_before,
                1,
                expected_bytes)) {
            if (free_tracked_vector_field(ctx, ctx.h_rotated_dmi)) {
                reset_rotated_dmi_workspace_extension_baseline(ctx);
            }
            if (ctx.last_error.empty()) {
                ctx.last_error = "rotated DMI workspace byte count overflow";
            }
            return false;
        }
        return true;
    }

    if (ctx.multilayer_layers.empty()) {
        ctx.last_error = "rotated DMI workspace requires uploaded multilayer layers";
        return false;
    }
    uint64_t expected_bytes = 0;
    uint64_t fields_to_allocate = 0;
    const uint64_t scalar_bytes = scalar_size(ctx.precision);
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (vector_field_is_complete(layer.h_rotated_dmi)) {
            continue;
        }
        if (!vector_field_is_empty(layer.h_rotated_dmi)) {
            ctx.last_error = "multilayer rotated DMI workspace is incomplete";
            return false;
        }
        ++fields_to_allocate;
        uint64_t layer_bytes = 0;
        if (!fullmag_fdm_checked_vector_bytes(
                layer.cell_count, scalar_bytes, layer_bytes) ||
            layer_bytes > std::numeric_limits<uint64_t>::max() - expected_bytes) {
            ctx.last_error = "multilayer rotated DMI workspace byte count overflows uint64_t";
            return false;
        }
        expected_bytes += layer_bytes;
    }
    if (fields_to_allocate == 0) {
        return true;
    }

    const uint64_t allocation_count_before =
        ctx.gpu_workspace_total_device_allocation_count;
    const uint64_t allocation_bytes_before =
        ctx.gpu_workspace_total_device_allocation_bytes;
    std::vector<DeviceMultilayerLayer *> allocated_layers;
    allocated_layers.reserve(static_cast<size_t>(fields_to_allocate));
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (!vector_field_is_empty(layer.h_rotated_dmi)) {
            continue;
        }
        if (!alloc_vector_field_cells(
                ctx,
                layer.h_rotated_dmi,
                layer.cell_count,
                "multilayer_h_rotated_dmi") ||
            !zero_vector_field(
                ctx,
                layer.h_rotated_dmi,
                layer.cell_count,
                "multilayer rotated DMI observable")) {
            bool cleanup_ok = free_tracked_vector_field(ctx, layer.h_rotated_dmi);
            for (DeviceMultilayerLayer *allocated : allocated_layers) {
                cleanup_ok =
                    free_tracked_vector_field(ctx, allocated->h_rotated_dmi) && cleanup_ok;
            }
            if (cleanup_ok) {
                reset_rotated_dmi_workspace_extension_baseline(ctx);
            }
            return false;
        }
        allocated_layers.push_back(&layer);
    }
    const bool valid = validate_rotated_dmi_workspace_extension(
        ctx,
        allocation_count_before,
        allocation_bytes_before,
        fields_to_allocate,
        expected_bytes);
    if (!valid) {
        bool cleanup_ok = true;
        for (DeviceMultilayerLayer *allocated : allocated_layers) {
            cleanup_ok =
                free_tracked_vector_field(ctx, allocated->h_rotated_dmi) && cleanup_ok;
        }
        if (cleanup_ok) {
            reset_rotated_dmi_workspace_extension_baseline(ctx);
        }
    }
    return valid;
}

template <typename T>
static bool alloc_and_upload_mtj_vec(
    Context &ctx,
    T *&dst,
    const std::vector<T> &host_data,
    const char *label)
{
    if (host_data.empty()) {
        dst = nullptr;
        return true;
    }
    const size_t bytes = host_data.size() * sizeof(T);
    const cudaError_t alloc_err = context_gpu_workspace_cuda_malloc(ctx, &dst, bytes);
    if (alloc_err != cudaSuccess) {
        set_cuda_error(ctx, label, alloc_err);
        return false;
    }
    const cudaError_t copy_err = fullmag_fdm_receipt_cuda_memcpy(
        ctx,
        const_cast<void *>(reinterpret_cast<const void *>(dst)),
        reinterpret_cast<const void *>(host_data.data()),
        bytes,
        cudaMemcpyHostToDevice);
    if (copy_err != cudaSuccess) {
        set_cuda_error(ctx, label, copy_err);
        return false;
    }
    return true;
}

static bool validate_mtj_prefix_v1(
    const fullmag_abi_prefix_v1 &prefix,
    uint32_t expected_min_size,
    std::string &error)
{
    if (prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
        prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
        prefix.struct_size < expected_min_size ||
        prefix.reserved_flags != 0 ||
        prefix.reserved0 != 0 ||
        (prefix.required_features & ~FULLMAG_MTJ_KNOWN_FEATURES_V1) != 0) {
        error = "mtj_multilayer_v1_abi_mismatch";
        return false;
    }
    return true;
}

bool context_configure_multilayer_mtj_v1(
    Context &ctx,
    const fullmag_fdm_mtj_iec_desc_v1 *iecs,
    uint32_t iec_count,
    const fullmag_fdm_mtj_eb_desc_v1 *ebs,
    uint32_t eb_count,
    const fullmag_fdm_mtj_ipma_desc_v1 *ipmas,
    uint32_t ipma_count,
    bool &out_abi_error,
    const double *pair_j1,
    const double *pair_j2)
{
    out_abi_error = false;
    if (!ctx.has_multilayer_plan_v2 || ctx.multilayer_layers.empty()) {
        ctx.last_error = "mtj_multilayer_v1 requires a prepared multilayer v2 handle";
        return false;
    }
    if ((iec_count != 0 && iecs == nullptr) ||
        (eb_count != 0 && ebs == nullptr) ||
        (ipma_count != 0 && ipmas == nullptr)) {
        out_abi_error = true;
        ctx.last_error = "mtj_multilayer_v1_abi_mismatch";
        return false;
    }

    const size_t layer_count = ctx.multilayer_layers.size();
    std::string abi_err;
    for (uint32_t i = 0; i < iec_count; ++i) {
        const auto &d = iecs[i];
        if (!validate_mtj_prefix_v1(
                d.base.prefix,
                static_cast<uint32_t>(sizeof(fullmag_mtj_interlayer_exchange_desc_v1)),
                abi_err) ||
            d.base.pointer_space != FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY ||
            d.base.reserved1 != 0) {
            out_abi_error = true;
            ctx.last_error = abi_err.empty() ? "mtj_multilayer_v1_abi_mismatch" : abi_err;
            return false;
        }
        if (d.lower_layer_index >= layer_count || d.upper_layer_index >= layer_count ||
            d.lower_layer_index == d.upper_layer_index) {
            ctx.last_error = "mtj_multilayer_v1 IEC layer indices invalid";
            return false;
        }
        if (!std::isfinite(d.base.j1_j_per_m2) || !std::isfinite(d.base.j2_j_per_m2)) {
            ctx.last_error = "mtj_multilayer_v1 IEC J1/J2 must be finite";
            return false;
        }
        if (d.base.pair_count > 0 &&
            (!d.base.lower_cell_or_node_ids || !d.base.upper_cell_or_node_ids ||
             !d.base.face_area_m2)) {
            out_abi_error = true;
            ctx.last_error = "mtj_multilayer_v1 IEC arrays must be non-null when pair_count > 0";
            return false;
        }
        const uint64_t l_cells = ctx.multilayer_layers[d.lower_layer_index].cell_count;
        const uint64_t u_cells = ctx.multilayer_layers[d.upper_layer_index].cell_count;
        for (uint32_t p = 0; p < d.base.pair_count; ++p) {
            const uint32_t cl = d.base.lower_cell_or_node_ids[p];
            const uint32_t cu = d.base.upper_cell_or_node_ids[p];
            const double area = d.base.face_area_m2[p];
            if (cl >= l_cells || cu >= u_cells || !std::isfinite(area) || area < 0.0) {
                ctx.last_error = "mtj_multilayer_v1 IEC cell index or area out of range";
                return false;
            }
        }
    }

    for (uint32_t i = 0; i < eb_count; ++i) {
        const auto &d = ebs[i];
        if (!validate_mtj_prefix_v1(
                d.base.prefix,
                static_cast<uint32_t>(sizeof(fullmag_mtj_exchange_bias_desc_v1)),
                abi_err) ||
            d.base.pointer_space != FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY ||
            d.base.reserved1 != 0 ||
            d.reserved0 != 0) {
            out_abi_error = true;
            ctx.last_error = abi_err.empty() ? "mtj_multilayer_v1_abi_mismatch" : abi_err;
            return false;
        }
        if (d.base.af_model != FULLMAG_MTJ_AF_MODEL_STATIC_UNIDIRECTIONAL) {
            ctx.last_error = "mtj_multilayer_v1 Slice M1.1 supports only static_unidirectional EB";
            return false;
        }
        if (d.target_layer_index >= layer_count ||
            !std::isfinite(d.base.j_eb_j_per_m2) || d.base.j_eb_j_per_m2 < 0.0 ||
            !std::isfinite(d.base.k_rot_j_per_m2) || d.base.k_rot_j_per_m2 < 0.0) {
            ctx.last_error = "mtj_multilayer_v1 EB target layer or constants invalid";
            return false;
        }
        const double norm = std::sqrt(
            d.base.direction_unit[0] * d.base.direction_unit[0] +
            d.base.direction_unit[1] * d.base.direction_unit[1] +
            d.base.direction_unit[2] * d.base.direction_unit[2]);
        if (!std::isfinite(norm) || norm <= 1.0e-12) {
            ctx.last_error = "mtj_multilayer_v1 EB direction_unit must be non-zero";
            return false;
        }
        if (d.base.face_count > 0 &&
            (!d.base.target_cell_or_node_ids || !d.base.face_area_m2)) {
            out_abi_error = true;
            ctx.last_error = "mtj_multilayer_v1 EB arrays must be non-null when face_count > 0";
            return false;
        }
        const uint64_t t_cells = ctx.multilayer_layers[d.target_layer_index].cell_count;
        for (uint32_t f = 0; f < d.base.face_count; ++f) {
            const uint32_t tc = d.base.target_cell_or_node_ids[f];
            const double area = d.base.face_area_m2[f];
            if (tc >= t_cells || !std::isfinite(area) || area < 0.0) {
                ctx.last_error = "mtj_multilayer_v1 EB cell index or area out of range";
                return false;
            }
        }
    }

    for (uint32_t i = 0; i < ipma_count; ++i) {
        const auto &d = ipmas[i];
        if (!validate_mtj_prefix_v1(
                d.base.prefix,
                static_cast<uint32_t>(sizeof(fullmag_mtj_interfacial_anisotropy_desc_v1)),
                abi_err) ||
            d.base.pointer_space != FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY ||
            d.base.reserved1 != 0 ||
            d.reserved0 != 0) {
            out_abi_error = true;
            ctx.last_error = abi_err.empty() ? "mtj_multilayer_v1_abi_mismatch" : abi_err;
            return false;
        }
        if (d.base.vcma_enabled > 1) {
            out_abi_error = true;
            ctx.last_error = "mtj_multilayer_v1 iPMA vcma_enabled must be 0 or 1";
            return false;
        }
        if (d.base.vcma_enabled != 0) {
            if (!std::isfinite(d.base.vcma_xi_j_per_v_m) ||
                !std::isfinite(d.base.barrier_thickness_m) ||
                !(d.base.barrier_thickness_m > 0.0)) {
                ctx.last_error = "mtj_multilayer_v1 iPMA VCMA requires finite vcma_xi and positive barrier_thickness_m";
                return false;
            }
        } else if (d.base.vcma_xi_j_per_v_m != 0.0) {
            ctx.last_error = "mtj_multilayer_v1 iPMA nonzero vcma_xi requires vcma_enabled=1";
            return false;
        }
        if (d.target_layer_index >= layer_count || !std::isfinite(d.base.k_s_j_per_m2)) {
            ctx.last_error = "mtj_multilayer_v1 iPMA target layer or k_s invalid";
            return false;
        }
        const double norm = std::sqrt(
            d.base.normal_unit[0] * d.base.normal_unit[0] +
            d.base.normal_unit[1] * d.base.normal_unit[1] +
            d.base.normal_unit[2] * d.base.normal_unit[2]);
        if (!std::isfinite(norm) || norm <= 1.0e-12) {
            ctx.last_error = "mtj_multilayer_v1 iPMA normal_unit must be non-zero";
            return false;
        }
        if (d.base.face_count > 0 &&
            (!d.base.target_cell_or_node_ids || !d.base.face_area_m2)) {
            out_abi_error = true;
            ctx.last_error = "mtj_multilayer_v1 iPMA arrays must be non-null when face_count > 0";
            return false;
        }
        const uint64_t t_cells = ctx.multilayer_layers[d.target_layer_index].cell_count;
        for (uint32_t f = 0; f < d.base.face_count; ++f) {
            const uint32_t tc = d.base.target_cell_or_node_ids[f];
            const double area = d.base.face_area_m2[f];
            if (tc >= t_cells || !std::isfinite(area) || area < 0.0) {
                ctx.last_error = "mtj_multilayer_v1 iPMA cell index or area out of range";
                return false;
            }
        }
    }

    if (iec_count == 0 && eb_count == 0 && ipma_count == 0) {
        ctx.last_error.clear();
        return true;
    }

    struct IecEntry {
        uint32_t partner_layer;
        uint32_t partner_cell;
        double area;
        double j1;
        double j2;
    };
    struct EbEntry {
        double area;
        double j_eb;
        double k_rot;
        double dir[3];
    };
    struct IpmaEntry {
        double area;
        double k_s;
        double norm[3];
        double vcma_coeff;
        uint32_t src_ipma_index;
        uint32_t src_face_index;
    };
    std::vector<std::map<uint32_t, std::vector<IecEntry>>> iec_csr(layer_count);
    std::vector<std::map<uint32_t, std::vector<EbEntry>>> eb_csr(layer_count);
    std::vector<std::map<uint32_t, std::vector<IpmaEntry>>> ipma_csr(layer_count);

    uint64_t iec_offset = 0;
    for (uint32_t i = 0; i < iec_count; ++i) {
        const auto &d = iecs[i];
        for (uint32_t p = 0; p < d.base.pair_count; ++p, ++iec_offset) {
            const double j1 = pair_j1 ? pair_j1[iec_offset] : d.base.j1_j_per_m2;
            const double j2 = pair_j2 ? pair_j2[iec_offset] : d.base.j2_j_per_m2;
            if (j1 == 0.0 && j2 == 0.0) continue;
            const uint32_t cl = d.base.lower_cell_or_node_ids[p];
            const uint32_t cu = d.base.upper_cell_or_node_ids[p];
            const double area = d.base.face_area_m2[p];
            iec_csr[d.lower_layer_index][cl].push_back(
                {d.upper_layer_index, cu, area, j1, j2});
            iec_csr[d.upper_layer_index][cu].push_back(
                {d.lower_layer_index, cl, area, j1, j2});
        }
    }
    for (uint32_t i = 0; i < eb_count; ++i) {
        const auto &d = ebs[i];
        if (d.base.j_eb_j_per_m2 == 0.0 && d.base.k_rot_j_per_m2 == 0.0) {
            continue;
        }
        const double norm = std::sqrt(
            d.base.direction_unit[0] * d.base.direction_unit[0] +
            d.base.direction_unit[1] * d.base.direction_unit[1] +
            d.base.direction_unit[2] * d.base.direction_unit[2]);
        const double dx = d.base.direction_unit[0] / norm;
        const double dy = d.base.direction_unit[1] / norm;
        const double dz = d.base.direction_unit[2] / norm;
        for (uint32_t f = 0; f < d.base.face_count; ++f) {
            eb_csr[d.target_layer_index][d.base.target_cell_or_node_ids[f]].push_back(
                {d.base.face_area_m2[f], d.base.j_eb_j_per_m2, d.base.k_rot_j_per_m2, {dx, dy, dz}});
        }
    }
    for (uint32_t i = 0; i < ipma_count; ++i) {
        const auto &d = ipmas[i];
        const bool vcma_active = (d.base.vcma_enabled != 0 && d.base.vcma_xi_j_per_v_m != 0.0);
        if (d.base.k_s_j_per_m2 == 0.0 && !vcma_active) {
            continue;
        }
        const double norm = std::sqrt(
            d.base.normal_unit[0] * d.base.normal_unit[0] +
            d.base.normal_unit[1] * d.base.normal_unit[1] +
            d.base.normal_unit[2] * d.base.normal_unit[2]);
        const double nx = d.base.normal_unit[0] / norm;
        const double ny = d.base.normal_unit[1] / norm;
        const double nz = d.base.normal_unit[2] / norm;
        const double vcma_coeff = vcma_active
            ? (d.base.vcma_xi_j_per_v_m / d.base.barrier_thickness_m)
            : 0.0;
        for (uint32_t f = 0; f < d.base.face_count; ++f) {
            ipma_csr[d.target_layer_index][d.base.target_cell_or_node_ids[f]].push_back(
                {d.base.face_area_m2[f], d.base.k_s_j_per_m2, {nx, ny, nz}, vcma_coeff, i, f});
        }
    }

    auto rollback_mtj = [&]() {
        if (free_multilayer_mtj(ctx)) {
            reset_rotated_dmi_workspace_extension_baseline(ctx);
        }
        return false;
    };

    std::vector<void *> h_mx(layer_count, nullptr);
    std::vector<void *> h_my(layer_count, nullptr);
    std::vector<void *> h_mz(layer_count, nullptr);
    std::vector<const uint8_t *> h_masks(layer_count, nullptr);
    for (size_t li = 0; li < layer_count; ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        h_mx[li] = layer.m.x;
        h_my[li] = layer.m.y;
        h_mz[li] = layer.m.z;
        h_masks[li] = layer.active_mask;
        if (!alloc_vector_field_cells(ctx, layer.h_mtj, layer.cell_count, "multilayer_h_mtj") ||
            !zero_vector_field(ctx, layer.h_mtj, layer.cell_count, "multilayer_h_mtj")) {
            return rollback_mtj();
        }
    }

    if (!alloc_and_upload_mtj_vec(ctx, ctx.mtj_layer_mx, h_mx, "mtj_layer_mx") ||
        !alloc_and_upload_mtj_vec(ctx, ctx.mtj_layer_my, h_my, "mtj_layer_my") ||
        !alloc_and_upload_mtj_vec(ctx, ctx.mtj_layer_mz, h_mz, "mtj_layer_mz") ||
        !alloc_and_upload_mtj_vec(ctx, ctx.mtj_layer_active_mask, h_masks, "mtj_layer_active_mask")) {
        return rollback_mtj();
    }

    constexpr uint64_t MTJ_ENERGY_PARTIALS_CAP = 1024;
    if (context_gpu_workspace_cuda_malloc(
            ctx, &ctx.mtj_energy_partials, MTJ_ENERGY_PARTIALS_CAP * sizeof(double)) !=
        cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(mtj_energy_partials)", cudaGetLastError());
        return rollback_mtj();
    }
    ctx.mtj_energy_partial_capacity = MTJ_ENERGY_PARTIALS_CAP;
    if (context_gpu_workspace_cuda_malloc(
            ctx, &ctx.mtj_layer_e_ex, layer_count * sizeof(double)) != cudaSuccess ||
        context_gpu_workspace_cuda_malloc(
            ctx, &ctx.mtj_layer_e_ani, layer_count * sizeof(double)) != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(mtj_layer_energies)", cudaGetLastError());
        return rollback_mtj();
    }

    for (size_t li = 0; li < layer_count; ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        if (!iec_csr[li].empty()) {
            std::vector<uint32_t> tcells;
            std::vector<uint32_t> roff(1, 0);
            std::vector<uint32_t> players;
            std::vector<uint32_t> pcells;
            std::vector<double> areas;
            std::vector<double> j1s;
            std::vector<double> j2s;
            for (const auto &kv : iec_csr[li]) {
                tcells.push_back(kv.first);
                for (const IecEntry &e : kv.second) {
                    players.push_back(e.partner_layer);
                    pcells.push_back(e.partner_cell);
                    areas.push_back(e.area);
                    j1s.push_back(e.j1);
                    j2s.push_back(e.j2);
                }
                roff.push_back(static_cast<uint32_t>(players.size()));
            }
            layer.mtj_iec_row_count = tcells.size();
            if (!alloc_and_upload_mtj_vec(ctx, layer.mtj_iec_target_cells, tcells, "mtj_iec_t") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_iec_row_offsets, roff, "mtj_iec_off") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_iec_partner_layers, players, "mtj_iec_pl") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_iec_partner_cells, pcells, "mtj_iec_pc") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_iec_areas, areas, "mtj_iec_area") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_iec_j1, j1s, "mtj_iec_j1") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_iec_j2, j2s, "mtj_iec_j2")) {
                return rollback_mtj();
            }
        }
        if (!eb_csr[li].empty()) {
            std::vector<uint32_t> tcells;
            std::vector<uint32_t> roff(1, 0);
            std::vector<double> areas, jebs, krots, dx, dy, dz;
            for (const auto &kv : eb_csr[li]) {
                tcells.push_back(kv.first);
                for (const EbEntry &e : kv.second) {
                    areas.push_back(e.area);
                    jebs.push_back(e.j_eb);
                    krots.push_back(e.k_rot);
                    dx.push_back(e.dir[0]);
                    dy.push_back(e.dir[1]);
                    dz.push_back(e.dir[2]);
                }
                roff.push_back(static_cast<uint32_t>(areas.size()));
            }
            layer.mtj_eb_row_count = tcells.size();
            if (!alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_target_cells, tcells, "mtj_eb_t") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_row_offsets, roff, "mtj_eb_off") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_areas, areas, "mtj_eb_area") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_jeb, jebs, "mtj_eb_jeb") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_krot, krots, "mtj_eb_krot") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_dir_x, dx, "mtj_eb_dx") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_dir_y, dy, "mtj_eb_dy") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_eb_dir_z, dz, "mtj_eb_dz")) {
                return rollback_mtj();
            }
        }
        if (!ipma_csr[li].empty()) {
            std::vector<uint32_t> tcells;
            std::vector<uint32_t> roff(1, 0);
            std::vector<double> areas, kss, nx, ny, nz, vcma_coeffs;
            std::vector<int32_t> vcma_bidx;
            std::vector<uint32_t> vcma_bface;
            layer.mtj_ipma_csr_src_ipma_index.clear();
            layer.mtj_ipma_csr_src_face_index.clear();
            for (const auto &kv : ipma_csr[li]) {
                tcells.push_back(kv.first);
                for (const IpmaEntry &e : kv.second) {
                    areas.push_back(e.area);
                    kss.push_back(e.k_s);
                    nx.push_back(e.norm[0]);
                    ny.push_back(e.norm[1]);
                    nz.push_back(e.norm[2]);
                    vcma_coeffs.push_back(e.vcma_coeff);
                    vcma_bidx.push_back(-1);
                    vcma_bface.push_back(0u);
                    layer.mtj_ipma_csr_src_ipma_index.push_back(e.src_ipma_index);
                    layer.mtj_ipma_csr_src_face_index.push_back(e.src_face_index);
                }
                roff.push_back(static_cast<uint32_t>(areas.size()));
            }
            layer.mtj_ipma_row_count = tcells.size();
            if (!alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_target_cells, tcells, "mtj_ipma_t") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_row_offsets, roff, "mtj_ipma_off") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_areas, areas, "mtj_ipma_area") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_ks, kss, "mtj_ipma_ks") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_norm_x, nx, "mtj_ipma_nx") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_norm_y, ny, "mtj_ipma_ny") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_norm_z, nz, "mtj_ipma_nz") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_vcma_coeff, vcma_coeffs, "mtj_ipma_vc") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_vcma_barrier_idx, vcma_bidx, "mtj_ipma_vbi") ||
                !alloc_and_upload_mtj_vec(ctx, layer.mtj_ipma_vcma_barrier_face, vcma_bface, "mtj_ipma_vbf")) {
                return rollback_mtj();
            }
        }
    }

    iec_offset = 0;
    for (uint32_t i = 0; i < iec_count; ++i) {
        const auto &d = iecs[i];
        DeviceMultilayerMtjIecInterface dev;
        if (pair_j1 && d.base.pair_count > 0) {
            const auto end = iec_offset + d.base.pair_count;
            const std::vector<double> j1(pair_j1 + iec_offset, pair_j1 + end);
            const std::vector<double> j2(pair_j2 + iec_offset, pair_j2 + end);
            if (!alloc_and_upload_mtj_vec(ctx, dev.pair_j1, j1, "mtj_iec_pair_j1") ||
                !alloc_and_upload_mtj_vec(ctx, dev.pair_j2, j2, "mtj_iec_pair_j2")) {
                ctx.mtj_iec_interfaces.push_back(dev);
                return rollback_mtj();
            }
            iec_offset = end;
        }
        dev.lower_layer_index = d.lower_layer_index;
        dev.upper_layer_index = d.upper_layer_index;
        dev.pair_count = d.base.pair_count;
        dev.j1 = d.base.j1_j_per_m2;
        dev.j2 = d.base.j2_j_per_m2;
        std::vector<uint32_t> lc(
            d.base.lower_cell_or_node_ids,
            d.base.lower_cell_or_node_ids + d.base.pair_count);
        std::vector<uint32_t> uc(
            d.base.upper_cell_or_node_ids,
            d.base.upper_cell_or_node_ids + d.base.pair_count);
        std::vector<double> areas(d.base.face_area_m2, d.base.face_area_m2 + d.base.pair_count);
        if (!alloc_and_upload_mtj_vec(ctx, dev.lower_cells, lc, "mtj_if_iec_l") ||
            !alloc_and_upload_mtj_vec(ctx, dev.upper_cells, uc, "mtj_if_iec_u") ||
            !alloc_and_upload_mtj_vec(ctx, dev.face_areas, areas, "mtj_if_iec_area")) {
            ctx.mtj_iec_interfaces.push_back(dev);
            return rollback_mtj();
        }
        ctx.mtj_iec_interfaces.push_back(dev);
    }

    for (uint32_t i = 0; i < eb_count; ++i) {
        const auto &d = ebs[i];
        DeviceMultilayerMtjEbInterface dev;
        dev.target_layer_index = d.target_layer_index;
        dev.face_count = d.base.face_count;
        dev.j_eb = d.base.j_eb_j_per_m2;
        dev.k_rot = d.base.k_rot_j_per_m2;
        const double norm = std::sqrt(
            d.base.direction_unit[0] * d.base.direction_unit[0] +
            d.base.direction_unit[1] * d.base.direction_unit[1] +
            d.base.direction_unit[2] * d.base.direction_unit[2]);
        dev.dir[0] = d.base.direction_unit[0] / norm;
        dev.dir[1] = d.base.direction_unit[1] / norm;
        dev.dir[2] = d.base.direction_unit[2] / norm;
        std::vector<uint32_t> tc(
            d.base.target_cell_or_node_ids,
            d.base.target_cell_or_node_ids + d.base.face_count);
        std::vector<double> areas(d.base.face_area_m2, d.base.face_area_m2 + d.base.face_count);
        if (!alloc_and_upload_mtj_vec(ctx, dev.target_cells, tc, "mtj_if_eb_t") ||
            !alloc_and_upload_mtj_vec(ctx, dev.face_areas, areas, "mtj_if_eb_area")) {
            ctx.mtj_eb_interfaces.push_back(dev);
            return rollback_mtj();
        }
        ctx.mtj_eb_interfaces.push_back(dev);
    }

    for (uint32_t i = 0; i < ipma_count; ++i) {
        const auto &d = ipmas[i];
        DeviceMultilayerMtjIpmaInterface dev;
        dev.target_layer_index = d.target_layer_index;
        dev.face_count = d.base.face_count;
        dev.k_s = d.base.k_s_j_per_m2;
        dev.vcma_enabled = (d.base.vcma_enabled != 0);
        dev.vcma_xi = d.base.vcma_xi_j_per_v_m;
        dev.barrier_thickness_m = d.base.barrier_thickness_m;
        dev.vcma_barrier_index = -1;
        dev.vcma_barrier_face_map = nullptr;
        const double norm = std::sqrt(
            d.base.normal_unit[0] * d.base.normal_unit[0] +
            d.base.normal_unit[1] * d.base.normal_unit[1] +
            d.base.normal_unit[2] * d.base.normal_unit[2]);
        dev.normal[0] = d.base.normal_unit[0] / norm;
        dev.normal[1] = d.base.normal_unit[1] / norm;
        dev.normal[2] = d.base.normal_unit[2] / norm;
        std::vector<uint32_t> tc(
            d.base.target_cell_or_node_ids,
            d.base.target_cell_or_node_ids + d.base.face_count);
        std::vector<double> areas(d.base.face_area_m2, d.base.face_area_m2 + d.base.face_count);
        if (!alloc_and_upload_mtj_vec(ctx, dev.target_cells, tc, "mtj_if_ipma_t") ||
            !alloc_and_upload_mtj_vec(ctx, dev.face_areas, areas, "mtj_if_ipma_area")) {
            ctx.mtj_ipma_interfaces.push_back(dev);
            return rollback_mtj();
        }
        ctx.mtj_ipma_interfaces.push_back(dev);
    }

    ctx.has_multilayer_mtj = true;
    if (ctx.gpu_workspace_setup_complete) {
        ctx.gpu_workspace_setup_device_allocation_count =
            ctx.gpu_workspace_total_device_allocation_count;
        ctx.gpu_workspace_setup_device_allocation_bytes =
            ctx.gpu_workspace_total_device_allocation_bytes;
    }
    context_invalidate_observables(ctx);
    ctx.last_error.clear();
    return true;
}

bool context_prepare_multilayer_fft_workspace_v2(Context &ctx) {
    if (!ctx.has_multilayer_plan_v2 || !ctx.enable_demag) {
        return true;
    }
    if (ctx.multilayer_kernels.empty()) {
        ctx.last_error = "multilayer FFT workspace requires at least one tensor kernel";
        return false;
    }

    for (const DeviceMultilayerTensorKernel &kernel : ctx.multilayer_kernels) {
        if (!context_prepare_multilayer_fft_workspace_for_kernel(ctx, kernel)) {
            return false;
        }
    }

    const DeviceMultilayerTensorKernel &first = ctx.multilayer_kernels.front();
    if (!context_prepare_multilayer_fft_workspace_for_kernel(ctx, first)) {
        return false;
    }
    return context_prepare_multilayer_batch_fft_workspace_v2(ctx);
}

static bool multilayer_grid_shape_matches(
    const fullmag_fdm_grid_desc &lhs,
    const fullmag_fdm_grid_desc &rhs)
{
    return lhs.nx == rhs.nx && lhs.ny == rhs.ny && lhs.nz == rhs.nz &&
        lhs.dx == rhs.dx && lhs.dy == rhs.dy && lhs.dz == rhs.dz;
}

static bool multilayer_grid_fits_fft(
    const fullmag_fdm_grid_desc &layer_grid,
    const fullmag_fdm_grid_desc &fft_grid)
{
    return layer_grid.nx <= fft_grid.nx &&
        layer_grid.ny <= fft_grid.ny &&
        layer_grid.nz <= fft_grid.nz &&
        layer_grid.dx == fft_grid.dx &&
        layer_grid.dy == fft_grid.dy &&
        layer_grid.dz == fft_grid.dz;
}

static bool multilayer_identity_grid_compatible(
    const fullmag_fdm_grid_desc &native_grid,
    const fullmag_fdm_grid_desc &conv_grid)
{
    return native_grid.nx == conv_grid.nx &&
        native_grid.ny == conv_grid.ny &&
        native_grid.nz == conv_grid.nz &&
        native_grid.dx == conv_grid.dx &&
        native_grid.dy == conv_grid.dy &&
        (native_grid.dz == conv_grid.dz ||
         (native_grid.nz == 1u && conv_grid.nz == 1u));
}

bool context_set_multilayer_layer_volume_transfer_v1(
    Context &ctx,
    uint32_t layer_index,
    const uint64_t *push_offsets,
    const uint64_t *push_indices,
    const double *push_weights,
    uint64_t push_cell_count,
    uint64_t push_entry_count,
    const uint64_t *pull_offsets,
    const uint64_t *pull_indices,
    const double *pull_weights,
    uint64_t pull_cell_count,
    uint64_t pull_entry_count)
{
    if (!ctx.has_multilayer_plan_v2 || layer_index >= ctx.multilayer_layers.size()) {
        ctx.last_error = "volume transfer requires a valid v2 multilayer layer index";
        return false;
    }
    DeviceMultilayerLayer &layer = ctx.multilayer_layers[layer_index];
    if (push_cell_count != layer.convolution_cell_count ||
        pull_cell_count != layer.cell_count ||
        push_offsets == nullptr || pull_offsets == nullptr ||
        (push_entry_count > 0 && (push_indices == nullptr || push_weights == nullptr)) ||
        (pull_entry_count > 0 && (pull_indices == nullptr || pull_weights == nullptr)))
    {
        ctx.last_error = "volume transfer CSR dimensions or pointers are invalid";
        return false;
    }

    std::vector<uint64_t> push_off(push_offsets, push_offsets + push_cell_count + 1);
    std::vector<uint64_t> push_idx(push_indices, push_indices + push_entry_count);
    std::vector<double> push_w(push_weights, push_weights + push_entry_count);
    std::vector<uint64_t> pull_off(pull_offsets, pull_offsets + pull_cell_count + 1);
    std::vector<uint64_t> pull_idx(pull_indices, pull_indices + pull_entry_count);
    std::vector<double> pull_w(pull_weights, pull_weights + pull_entry_count);

    free_device_push_map(ctx, layer.push_map);
    free_device_pull_csr_map(ctx, layer.pull_csr_map);

    layer.push_map.cell_count = push_cell_count;
    layer.push_map.entry_count = push_entry_count;
    layer.push_map.pre_normalized = true;
    layer.pull_csr_map.cell_count = pull_cell_count;
    layer.pull_csr_map.entry_count = pull_entry_count;
    layer.pull_csr_map.active = true;

    if (!upload_u64_array(ctx, layer.push_map.offsets, push_off, "cudaMemcpy(volume_push_offsets)") ||
        (push_entry_count > 0 && !upload_u64_array(ctx, layer.push_map.indices, push_idx, "cudaMemcpy(volume_push_indices)")) ||
        (push_entry_count > 0 && !upload_f64_vector(ctx, layer.push_map.weights, push_w, "cudaMemcpy(volume_push_weights)")) ||
        !upload_u64_array(ctx, layer.pull_csr_map.offsets, pull_off, "cudaMemcpy(volume_pull_offsets)") ||
        (pull_entry_count > 0 && !upload_u64_array(ctx, layer.pull_csr_map.indices, pull_idx, "cudaMemcpy(volume_pull_indices)")) ||
        (pull_entry_count > 0 && !upload_f64_vector(ctx, layer.pull_csr_map.weights, pull_w, "cudaMemcpy(volume_pull_weights)")))
    {
        free_device_push_map(ctx, layer.push_map);
        free_device_pull_csr_map(ctx, layer.pull_csr_map);
        return false;
    }

    return context_prepare_multilayer_batch_fft_workspace_v2(ctx);
}

bool context_prepare_multilayer_batch_fft_workspace_v2(Context &ctx) {
    if (!ctx.has_multilayer_plan_v2 || !ctx.enable_demag) {
        return true;
    }
    if (ctx.multilayer_layers.empty() || ctx.multilayer_kernels.empty()) {
        ctx.last_error =
            "D-07 batched multilayer workspace requires layers and tensor kernels";
        return false;
    }

    // Identity, centered-aligned, and exact volume-CSR push_pull layers sharing
    // a common convolution grid use the D-07 batched L-forward / L-inverse
    // half-spectrum workspace. Legacy non-CSR push_pull remains on pairwise.
    bool all_identity = true;
    for (const DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (layer.transfer_kind == FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED) {
            all_identity = false;
        } else if (layer.transfer_kind == FULLMAG_FDM_TRANSFER_PUSH_PULL &&
                   layer.push_map.pre_normalized && layer.pull_csr_map.active) {
            all_identity = false;
        } else if (layer.transfer_kind != FULLMAG_FDM_TRANSFER_IDENTITY) {
            return true;
        }
    }

    const uint64_t layer_count = ctx.multilayer_layers.size();
    if (layer_count > std::numeric_limits<uint32_t>::max()) {
        ctx.last_error = "D-07 batched multilayer layer count exceeds uint32";
        return false;
    }
    const uint64_t expected_kernel_count = layer_count * layer_count;
    if (ctx.multilayer_kernels.size() != expected_kernel_count) {
        ctx.last_error =
            "D-07 batched multilayer workspace requires exactly L^2 tensor kernels";
        return false;
    }

    const DeviceMultilayerLayer &first_layer = ctx.multilayer_layers.front();
    for (const DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (layer.transfer_kind == FULLMAG_FDM_TRANSFER_IDENTITY &&
            !multilayer_identity_grid_compatible(layer.native_grid, layer.convolution_grid))
        {
            if (all_identity) {
                ctx.last_error =
                    "D-07 batched multilayer workspace requires identity native/convolution grids";
                return false;
            }
            return true;
        }
        if (!multilayer_grid_shape_matches(layer.convolution_grid, first_layer.convolution_grid)) {
            if (all_identity) {
                ctx.last_error =
                    "D-07 batched multilayer workspace requires one common identity layer grid";
                return false;
            }
            return true;
        }
    }

    const fullmag_fdm_grid_desc &fft_grid = ctx.multilayer_kernels.front().fft_grid;
    const uint64_t fft_cell_count = grid_cell_count(fft_grid);
    const uint64_t half_nx = static_cast<uint64_t>(fft_grid.nx) / 2u + 1u;
    const uint64_t half_cell_count = half_nx * fft_grid.ny * fft_grid.nz;
    if (fft_cell_count == 0 || half_cell_count == 0 ||
        !multilayer_grid_fits_fft(first_layer.convolution_grid, fft_grid)) {
        ctx.last_error =
            "D-07 batched multilayer workspace requires a common padded FFT grid";
        return false;
    }
    for (const DeviceMultilayerTensorKernel &kernel : ctx.multilayer_kernels) {
        if (kernel.kernel_len != fft_cell_count ||
            kernel.half_kernel_len != half_cell_count ||
            !multilayer_grid_shape_matches(kernel.fft_grid, fft_grid) ||
            kernel.src_layer >= layer_count || kernel.dst_layer >= layer_count)
        {
            ctx.last_error =
                "D-07 batched multilayer workspace requires one common FFT grid and valid layer pairs";
            return false;
        }
    }

    if (ctx.multilayer_batch_layer_count == layer_count &&
        ctx.multilayer_batch_component_stride == half_cell_count &&
        ctx.multilayer_batch_layer_stride == half_cell_count * 3u &&
        ctx.multilayer_batch_source_fft_x != nullptr &&
        ctx.multilayer_batch_source_fft_y != nullptr &&
        ctx.multilayer_batch_source_fft_z != nullptr &&
        ctx.multilayer_batch_destination_fft_x != nullptr &&
        ctx.multilayer_batch_destination_fft_y != nullptr &&
        ctx.multilayer_batch_destination_fft_z != nullptr)
    {
        return true;
    }

    free_multilayer_batch_fft_buffers(ctx);
    if (half_cell_count > std::numeric_limits<uint64_t>::max() / 3u) {
        ctx.last_error = "D-07 batched multilayer layer stride overflows uint64";
        return false;
    }
    const uint64_t component_stride = half_cell_count;
    const uint64_t layer_stride = component_stride * 3u;
    if (layer_count > std::numeric_limits<uint64_t>::max() / layer_stride) {
        ctx.last_error = "D-07 batched multilayer spectrum size overflows uint64";
        return false;
    }
    const uint64_t allocation_element_count = layer_count * layer_stride;
    const size_t element_bytes = complex_size(ctx.precision);
    if (allocation_element_count > std::numeric_limits<size_t>::max() / element_bytes)
    {
        ctx.last_error = "D-07 batched multilayer spectrum allocation size overflows size_t";
        return false;
    }
    const size_t component_bytes = static_cast<size_t>(component_stride) * element_bytes;
    const size_t allocation_bytes = static_cast<size_t>(allocation_element_count) * element_bytes;

    void *source_allocation = nullptr;
    void *destination_allocation = nullptr;
    cudaError_t err = cudaMalloc(&source_allocation, allocation_bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMalloc(multilayer_batch_source_fft)", err);
        return false;
    }
    err = cudaMalloc(&destination_allocation, allocation_bytes);
    if (err != cudaSuccess) {
        cudaFree(source_allocation);
        set_cuda_error(ctx, "cudaMalloc(multilayer_batch_destination_fft)", err);
        return false;
    }

    auto component = [component_bytes](void *base, unsigned index) -> void * {
        return static_cast<void *>(
            static_cast<unsigned char *>(base) + component_bytes * index);
    };
    ctx.multilayer_batch_source_fft_x = source_allocation;
    ctx.multilayer_batch_source_fft_y = component(source_allocation, 1);
    ctx.multilayer_batch_source_fft_z = component(source_allocation, 2);
    ctx.multilayer_batch_destination_fft_x = destination_allocation;
    ctx.multilayer_batch_destination_fft_y = component(destination_allocation, 1);
    ctx.multilayer_batch_destination_fft_z = component(destination_allocation, 2);
    ctx.multilayer_batch_component_stride = component_stride;
    ctx.multilayer_batch_layer_stride = layer_stride;
    ctx.multilayer_batch_layer_count = static_cast<uint32_t>(layer_count);
    ctx.multilayer_batch_components_share_allocation = true;
    return true;
}

bool context_prepare_multilayer_fft_workspace_for_kernel(
    Context &ctx,
    const DeviceMultilayerTensorKernel &kernel)
{
    if (!ctx.has_multilayer_plan_v2 || !ctx.enable_demag) {
        return true;
    }

    if (kernel.kernel_len != grid_cell_count(kernel.fft_grid)) {
        ctx.last_error =
            "multilayer FFT workspace kernel length must match the tensor-kernel grid";
        return false;
    }

    if (!context_create_compute_stream(ctx)) {
        return false;
    }

    if (ctx.fft_workspace_bound_to_multilayer_cache &&
        ctx.fft_plan_valid &&
        ctx.fft_plan_inv_valid &&
        ctx.fft_x != nullptr &&
        ctx.fft_y != nullptr &&
        ctx.fft_z != nullptr &&
        ctx.fft_nx == kernel.fft_grid.nx &&
        ctx.fft_ny == kernel.fft_grid.ny &&
        ctx.fft_nz == kernel.fft_grid.nz &&
        ctx.fft_cell_count == kernel.kernel_len)
    {
        return true;
    }

    DeviceMultilayerFftWorkspace *workspace =
        ensure_multilayer_fft_workspace(ctx, kernel.fft_grid, kernel.kernel_len);
    if (!workspace) {
        return false;
    }
    bind_multilayer_fft_workspace(ctx, *workspace);
    return true;
}

/* ── Boundary correction upload ── */

static void free_anisotropy_fields(Context &ctx) {
    auto free_f64 = [&ctx](double *&ptr) {
        if (ptr) { cudaFree(ptr); ptr = nullptr; }
    };
    free_f64(ctx.ku1_field);
    free_f64(ctx.ku2_field);
    free_f64(ctx.anisotropy_axis_x);
    free_f64(ctx.anisotropy_axis_y);
    free_f64(ctx.anisotropy_axis_z);
    ctx.anisotropy_axis_host.clear();
    free_f64(ctx.dmi_vec_x);
    free_f64(ctx.dmi_vec_y);
    free_f64(ctx.dmi_vec_z);
    ctx.dmi_vec_host.clear();
    ctx.has_curvilinear_dmi = false;
    ctx.dmi_interface_normal[0] = 0.0;
    ctx.dmi_interface_normal[1] = 0.0;
    ctx.dmi_interface_normal[2] = 1.0;
    free_f64(ctx.vdw_a_par_field);
    free_f64(ctx.vdw_a_perp_field);
    free_f64(ctx.vdw_normal_x);
    free_f64(ctx.vdw_normal_y);
    free_f64(ctx.vdw_normal_z);
    free_f64(ctx.llb_tc_field);
    ctx.a_field_host.clear();
    ctx.vdw_a_perp_host.clear();
    ctx.vdw_normal_host.clear();
    ctx.llb_tc_host.clear();
    ctx.ms_field_override_host.clear();
    ctx.has_vdw_exchange = false;
    ctx.vdw_has_a_perp_scalar = false;
    ctx.vdw_a_perp_scalar = 0.0;
    ctx.vdw_has_uniform_normal = false;
    ctx.vdw_uniform_normal[0] = 0.0;
    ctx.vdw_uniform_normal[1] = 0.0;
    ctx.vdw_uniform_normal[2] = 1.0;
    ctx.vdw_min_axial_margin = 0.0;
    ctx.vdw_monotonic_all_nonnegative = true;
    ctx.allow_zero_ms = false;
    ctx.has_llb = false;
}

bool context_upload_anisotropy_fields(Context &ctx, const double *ku1, const double *ku2, uint64_t len) {
    if (!ctx.has_uniaxial_anisotropy || len != ctx.cell_count) {
        return true;
    }
    if (ku1) {
        if (!upload_f64_array(ctx, ctx.ku1_field, ku1, len, "cudaMalloc(ku1_field)")) return false;
    }
    if (ku2) {
        if (!upload_f64_array(ctx, ctx.ku2_field, ku2, len, "cudaMalloc(ku2_field)")) return false;
    }
    return true;
}

static bool normalize_anisotropy_axis_soa(
    Context &ctx,
    const double *axis_xyz,
    uint64_t cell_count,
    const double scalar_fallback[3],
    bool has_active_mask,
    const std::vector<uint8_t> &active_mask_host,
    const char *label_prefix,
    std::vector<double> &ax,
    std::vector<double> &ay,
    std::vector<double> &az,
    std::vector<double> *host_xyz_out)
{
    double fallback[3] = {scalar_fallback[0], scalar_fallback[1], scalar_fallback[2]};
    const double fb_norm = std::sqrt(
        fallback[0] * fallback[0] +
        fallback[1] * fallback[1] +
        fallback[2] * fallback[2]);
    if (std::isfinite(fb_norm) && fb_norm > 1.0e-12) {
        fallback[0] /= fb_norm;
        fallback[1] /= fb_norm;
        fallback[2] /= fb_norm;
    } else {
        fallback[0] = 0.0;
        fallback[1] = 0.0;
        fallback[2] = 1.0;
    }

    ax.resize(cell_count);
    ay.resize(cell_count);
    az.resize(cell_count);
    if (host_xyz_out != nullptr) {
        host_xyz_out->resize(cell_count * 3u);
    }
    for (uint64_t i = 0; i < cell_count; ++i) {
        const double ux = axis_xyz[3u * i + 0u];
        const double uy = axis_xyz[3u * i + 1u];
        const double uz = axis_xyz[3u * i + 2u];
        if (!std::isfinite(ux) || !std::isfinite(uy) || !std::isfinite(uz)) {
            ctx.last_error = std::string(label_prefix) + "_non_finite";
            return false;
        }
        const double norm = std::sqrt(ux * ux + uy * uy + uz * uz);
        if (!std::isfinite(norm)) {
            ctx.last_error = std::string(label_prefix) + "_norm_overflow";
            return false;
        }
        const bool is_active =
            !has_active_mask ||
            i >= active_mask_host.size() ||
            active_mask_host[i] != 0;
        if (norm <= 1.0e-12) {
            if (is_active) {
                ctx.last_error = std::string(label_prefix) + "_zero_on_active_cell";
                return false;
            }
            ax[i] = fallback[0];
            ay[i] = fallback[1];
            az[i] = fallback[2];
        } else {
            ax[i] = ux / norm;
            ay[i] = uy / norm;
            az[i] = uz / norm;
        }
        if (host_xyz_out != nullptr) {
            (*host_xyz_out)[3u * i + 0u] = ax[i];
            (*host_xyz_out)[3u * i + 1u] = ay[i];
            (*host_xyz_out)[3u * i + 2u] = az[i];
        }
    }
    return true;
}

bool context_upload_single_grid_anisotropy_axis_field(
    Context &ctx,
    const double *axis_xyz,
    uint64_t cell_count)
{
    if (!axis_xyz || cell_count == 0 || cell_count != ctx.cell_count) {
        ctx.last_error =
            "single_grid_anisotropy_axis_field requires non-null 3*cell_count array matching grid";
        return false;
    }
    std::vector<double> ax, ay, az, host_xyz;
    if (!normalize_anisotropy_axis_soa(
            ctx,
            axis_xyz,
            cell_count,
            ctx.anisU,
            ctx.has_active_mask,
            ctx.active_mask_host,
            "single_grid_anisotropy_axis_field",
            ax,
            ay,
            az,
            &host_xyz)) {
        return false;
    }

    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;
    double *next_x = nullptr;
    double *next_y = nullptr;
    double *next_z = nullptr;
    auto cleanup_next = [&]() {
        if (next_x) { cudaFree(next_x); next_x = nullptr; }
        if (next_y) { cudaFree(next_y); next_y = nullptr; }
        if (next_z) { cudaFree(next_z); next_z = nullptr; }
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
    };
    if (!upload_f64_array(ctx, next_x, ax.data(), cell_count, "cudaMalloc(anisotropy_axis_x)") ||
        !upload_f64_array(ctx, next_y, ay.data(), cell_count, "cudaMalloc(anisotropy_axis_y)") ||
        !upload_f64_array(ctx, next_z, az.data(), cell_count, "cudaMalloc(anisotropy_axis_z)")) {
        cleanup_next();
        return false;
    }

    if (ctx.anisotropy_axis_x) cudaFree(ctx.anisotropy_axis_x);
    if (ctx.anisotropy_axis_y) cudaFree(ctx.anisotropy_axis_y);
    if (ctx.anisotropy_axis_z) cudaFree(ctx.anisotropy_axis_z);
    ctx.anisotropy_axis_x = next_x;
    ctx.anisotropy_axis_y = next_y;
    ctx.anisotropy_axis_z = next_z;
    ctx.anisotropy_axis_host = std::move(host_xyz);
    ctx.has_uniaxial_anisotropy = true;
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

static bool validate_and_split_dmi_vector_field(
    Context &ctx,
    const double *dmi_vector_xyz,
    uint64_t cell_count,
    const char *label,
    std::vector<double> &dx,
    std::vector<double> &dy,
    std::vector<double> &dz,
    std::vector<double> &host_xyz)
{
    try {
        dx.resize(static_cast<size_t>(cell_count));
        dy.resize(static_cast<size_t>(cell_count));
        dz.resize(static_cast<size_t>(cell_count));
        host_xyz.resize(static_cast<size_t>(cell_count * 3u));
    } catch (const std::exception &ex) {
        ctx.last_error = std::string(label) + " host allocation failed: " + ex.what();
        return false;
    }
    for (uint64_t i = 0; i < cell_count; ++i) {
        const double vx = dmi_vector_xyz[3u * i + 0u];
        const double vy = dmi_vector_xyz[3u * i + 1u];
        const double vz = dmi_vector_xyz[3u * i + 2u];
        if (!std::isfinite(vx) || !std::isfinite(vy) || !std::isfinite(vz)) {
            ctx.last_error = std::string(label) + "_non_finite_component";
            return false;
        }
        dx[static_cast<size_t>(i)] = vx;
        dy[static_cast<size_t>(i)] = vy;
        dz[static_cast<size_t>(i)] = vz;
        host_xyz[static_cast<size_t>(3u * i + 0u)] = vx;
        host_xyz[static_cast<size_t>(3u * i + 1u)] = vy;
        host_xyz[static_cast<size_t>(3u * i + 2u)] = vz;
    }
    return true;
}

bool context_upload_single_grid_curvilinear_dmi(
    Context &ctx,
    bool has_uniform_normal,
    const double uniform_normal_xyz[3],
    const double *dmi_vector_xyz,
    uint64_t cell_count)
{
    double resolved_normal[3] = {0.0, 0.0, 1.0};
    if (has_uniform_normal) {
        if (!std::isfinite(uniform_normal_xyz[0]) ||
            !std::isfinite(uniform_normal_xyz[1]) ||
            !std::isfinite(uniform_normal_xyz[2])) {
            ctx.last_error = "degenerate_normal_field: single_grid_curvilinear_dmi non-finite normal";
            return false;
        }
        const double nrm = std::sqrt(
            uniform_normal_xyz[0] * uniform_normal_xyz[0] +
            uniform_normal_xyz[1] * uniform_normal_xyz[1] +
            uniform_normal_xyz[2] * uniform_normal_xyz[2]);
        if (!std::isfinite(nrm) || nrm <= 1e-8) {
            ctx.last_error = "degenerate_normal_field: single_grid_curvilinear_dmi zero-norm normal";
            return false;
        }
        resolved_normal[0] = uniform_normal_xyz[0] / nrm;
        resolved_normal[1] = uniform_normal_xyz[1] / nrm;
        resolved_normal[2] = uniform_normal_xyz[2] / nrm;
    }

    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;
    double *next_x = nullptr;
    double *next_y = nullptr;
    double *next_z = nullptr;
    std::vector<double> host_xyz;
    auto cleanup_next = [&]() {
        if (next_x) { cudaFree(next_x); next_x = nullptr; }
        if (next_y) { cudaFree(next_y); next_y = nullptr; }
        if (next_z) { cudaFree(next_z); next_z = nullptr; }
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
    };
    if (dmi_vector_xyz != nullptr) {
        if (cell_count == 0 || cell_count != ctx.cell_count) {
            ctx.last_error = "single_grid_curvilinear_dmi cell count mismatch";
            return false;
        }
        std::vector<double> dx, dy, dz;
        if (!validate_and_split_dmi_vector_field(
                ctx, dmi_vector_xyz, cell_count, "single_grid_curvilinear_dmi",
                dx, dy, dz, host_xyz)) {
            return false;
        }
        if (!upload_f64_array(ctx, next_x, dx.data(), cell_count, "cudaMalloc(dmi_vec_x)") ||
            !upload_f64_array(ctx, next_y, dy.data(), cell_count, "cudaMalloc(dmi_vec_y)") ||
            !upload_f64_array(ctx, next_z, dz.data(), cell_count, "cudaMalloc(dmi_vec_z)")) {
            cleanup_next();
            return false;
        }
    }

    if (ctx.dmi_vec_x) cudaFree(ctx.dmi_vec_x);
    if (ctx.dmi_vec_y) cudaFree(ctx.dmi_vec_y);
    if (ctx.dmi_vec_z) cudaFree(ctx.dmi_vec_z);
    ctx.dmi_vec_x = next_x;
    ctx.dmi_vec_y = next_y;
    ctx.dmi_vec_z = next_z;
    ctx.dmi_vec_host = std::move(host_xyz);
    ctx.dmi_interface_normal[0] = resolved_normal[0];
    ctx.dmi_interface_normal[1] = resolved_normal[1];
    ctx.dmi_interface_normal[2] = resolved_normal[2];
    const bool non_z_normal = has_uniform_normal && (
        std::abs(resolved_normal[0]) > 1e-12 ||
        std::abs(resolved_normal[1]) > 1e-12 ||
        std::abs(resolved_normal[2] - 1.0) > 1e-12);
    ctx.has_curvilinear_dmi = (next_x != nullptr) || non_z_normal;
    if (next_x != nullptr) {
        ctx.has_interfacial_dmi = true;
    }
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

bool context_upload_single_grid_vdw_thermo_llb_v1(
    Context &ctx,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 &desc)
{
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error =
            "vdw_thermo_llb_requires_fp64: vdW exchange, zero-Ms masking, and LLB require FP64 double precision";
        return false;
    }

    const uint64_t n = ctx.cell_count;
    if (n == 0) {
        ctx.last_error = "vdw_thermo_llb_v1 requires non-empty grid";
        return false;
    }

    const bool has_a_perp_scalar = desc.has_exchange_stiffness_perp != 0;
    const bool has_a_perp_field = desc.a_perp_field != nullptr;
    const bool has_normal_uniform = desc.has_exchange_normal != 0;
    const bool has_normal_field = desc.exchange_normal_xyz_field != nullptr;
    const bool want_vdw =
        has_a_perp_scalar || has_a_perp_field || has_normal_uniform || has_normal_field;
    const bool want_allow_zero_ms = desc.allow_zero_ms != 0;
    const bool want_llb = desc.enable_llb != 0;
    const bool has_tc_field = desc.tc_field != nullptr;
    const bool has_ms_override = desc.ms_field_override != nullptr;

    if ((desc.a_perp_field == nullptr) != (desc.a_perp_field_len == 0) ||
        (has_a_perp_field && desc.a_perp_field_len != n)) {
        ctx.last_error = "vdw_thermo_llb_v1 a_perp_field length mismatch";
        return false;
    }
    if ((desc.exchange_normal_xyz_field == nullptr) != (desc.exchange_normal_xyz_field_len == 0) ||
        (has_normal_field &&
         (n > std::numeric_limits<uint64_t>::max() / 3u ||
          desc.exchange_normal_xyz_field_len != n * 3u))) {
        ctx.last_error = "vdw_thermo_llb_v1 exchange_normal_xyz_field length mismatch";
        return false;
    }
    if ((desc.tc_field == nullptr) != (desc.tc_field_len == 0) ||
        (has_tc_field && desc.tc_field_len != n)) {
        ctx.last_error = "vdw_thermo_llb_v1 tc_field length mismatch";
        return false;
    }
    if ((desc.ms_field_override == nullptr) != (desc.ms_field_override_len == 0) ||
        (has_ms_override && desc.ms_field_override_len != n)) {
        ctx.last_error = "vdw_thermo_llb_v1 ms_field_override length mismatch";
        return false;
    }

    if (has_a_perp_scalar &&
        (!std::isfinite(desc.exchange_stiffness_perp) || desc.exchange_stiffness_perp < 0.0)) {
        ctx.last_error = "vdw_thermo_llb_v1 exchange_stiffness_perp must be finite and >= 0";
        return false;
    }
    if (has_a_perp_field) {
        for (uint64_t i = 0; i < n; ++i) {
            const double v = desc.a_perp_field[i];
            if (!std::isfinite(v) || v < 0.0) {
                ctx.last_error = "vdw_thermo_llb_v1 a_perp_field must be finite and >= 0";
                return false;
            }
        }
    }

    double resolved_normal[3] = {0.0, 0.0, 1.0};
    if (has_normal_uniform) {
        if (!std::isfinite(desc.exchange_normal_xyz[0]) ||
            !std::isfinite(desc.exchange_normal_xyz[1]) ||
            !std::isfinite(desc.exchange_normal_xyz[2])) {
            ctx.last_error = "vdw_thermo_llb_v1 exchange_normal_xyz contains non-finite values";
            return false;
        }
        const double nrm = std::sqrt(
            desc.exchange_normal_xyz[0] * desc.exchange_normal_xyz[0] +
            desc.exchange_normal_xyz[1] * desc.exchange_normal_xyz[1] +
            desc.exchange_normal_xyz[2] * desc.exchange_normal_xyz[2]);
        if (!std::isfinite(nrm) || nrm <= 1e-8) {
            ctx.last_error = "vdw_thermo_llb_v1 exchange_normal_xyz has near-zero norm";
            return false;
        }
        resolved_normal[0] = desc.exchange_normal_xyz[0] / nrm;
        resolved_normal[1] = desc.exchange_normal_xyz[1] / nrm;
        resolved_normal[2] = desc.exchange_normal_xyz[2] / nrm;
    }

    std::vector<double> nx_host, ny_host, nz_host, normal_interleaved;
    if (has_normal_field) {
        if (!normalize_anisotropy_axis_soa(
                ctx,
                desc.exchange_normal_xyz_field,
                n,
                resolved_normal,
                ctx.has_active_mask,
                ctx.active_mask_host,
                "vdw_exchange_normal",
                nx_host,
                ny_host,
                nz_host,
                &normal_interleaved)) {
            return false;
        }
    }

    const bool effective_allow_zero_ms = ctx.allow_zero_ms || want_allow_zero_ms;
    if (has_ms_override) {
        for (uint64_t i = 0; i < n; ++i) {
            const double v = desc.ms_field_override[i];
            const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
            if (!std::isfinite(v) || v < 0.0 || (!effective_allow_zero_ms && is_active && v == 0.0)) {
                ctx.last_error = effective_allow_zero_ms
                    ? "vdw_thermo_llb_v1 ms_field_override must be finite and >= 0"
                    : "vdw_thermo_llb_v1 ms_field_override must be finite and > 0 on active cells";
                return false;
            }
        }
    }

    double resolved_mu_at = desc.llb_mu_at_j_per_t;
    double resolved_m_reg = desc.llb_m_reg;
    if (want_llb) {
        if (!std::isfinite(desc.llb_temperature_k) || desc.llb_temperature_k < 0.0) {
            ctx.last_error = "vdw_thermo_llb_v1 llb_temperature_k must be finite and >= 0";
            return false;
        }
        if (!std::isfinite(desc.llb_spin_s) || desc.llb_spin_s <= 0.0) {
            ctx.last_error = "vdw_thermo_llb_v1 llb_spin_s must be finite and > 0";
            return false;
        }
        if (!std::isfinite(desc.llb_lambda_damp) || desc.llb_lambda_damp <= 0.0) {
            ctx.last_error = "vdw_thermo_llb_v1 llb_lambda_damp must be finite and > 0";
            return false;
        }
        if (resolved_mu_at == 0.0) {
            constexpr double kBohrMagneton = 9.2740100783e-24;
            resolved_mu_at = 2.0 * desc.llb_spin_s * kBohrMagneton;
        }
        if (!std::isfinite(resolved_mu_at) || resolved_mu_at <= 0.0) {
            ctx.last_error = "vdw_thermo_llb_v1 llb_mu_at_j_per_t must be finite and > 0";
            return false;
        }
        if (!std::isfinite(desc.llb_curie_temperature_k) || desc.llb_curie_temperature_k <= 0.0) {
            ctx.last_error = "vdw_thermo_llb_v1 llb_curie_temperature_k must be finite and > 0";
            return false;
        }
        if (resolved_m_reg == 0.0) {
            resolved_m_reg = 1.0e-12;
        }
        if (!std::isfinite(resolved_m_reg) || resolved_m_reg <= 0.0) {
            ctx.last_error = "vdw_thermo_llb_v1 llb_m_reg must be finite and > 0";
            return false;
        }
        if (has_tc_field) {
            for (uint64_t i = 0; i < n; ++i) {
                const double tc = desc.tc_field[i];
                const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                if (!std::isfinite(tc) || tc < 0.0 || (is_active && tc <= 0.0)) {
                    ctx.last_error = "vdw_thermo_llb_v1 tc_field must be finite and > 0 on active cells";
                    return false;
                }
            }
        }
    }

    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;

    double *next_a_par = nullptr;
    double *next_a_perp = nullptr;
    double *next_nx = nullptr;
    double *next_ny = nullptr;
    double *next_nz = nullptr;
    double *next_tc = nullptr;
    double *next_ms = nullptr;

    auto cleanup_next = [&]() {
        if (next_a_par) { cudaFree(next_a_par); next_a_par = nullptr; }
        if (next_a_perp) { cudaFree(next_a_perp); next_a_perp = nullptr; }
        if (next_nx) { cudaFree(next_nx); next_nx = nullptr; }
        if (next_ny) { cudaFree(next_ny); next_ny = nullptr; }
        if (next_nz) { cudaFree(next_nz); next_nz = nullptr; }
        if (next_tc) { cudaFree(next_tc); next_tc = nullptr; }
        if (next_ms) { cudaFree(next_ms); next_ms = nullptr; }
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
    };

    if (want_vdw && ctx.a_field_host.size() == n) {
        if (!upload_f64_array(ctx, next_a_par, ctx.a_field_host.data(), n, "cudaMalloc(vdw_a_par_field)")) {
            cleanup_next();
            return false;
        }
    }
    if (has_a_perp_field) {
        if (!upload_f64_array(ctx, next_a_perp, desc.a_perp_field, n, "cudaMalloc(vdw_a_perp_field)")) {
            cleanup_next();
            return false;
        }
    }
    if (has_normal_field) {
        if (!upload_f64_array(ctx, next_nx, nx_host.data(), n, "cudaMalloc(vdw_normal_x)") ||
            !upload_f64_array(ctx, next_ny, ny_host.data(), n, "cudaMalloc(vdw_normal_y)") ||
            !upload_f64_array(ctx, next_nz, nz_host.data(), n, "cudaMalloc(vdw_normal_z)")) {
            cleanup_next();
            return false;
        }
    }
    if (want_llb && has_tc_field) {
        if (!upload_f64_array(ctx, next_tc, desc.tc_field, n, "cudaMalloc(llb_tc_field)")) {
            cleanup_next();
            return false;
        }
    }
    if (has_ms_override) {
        if (!upload_f64_array(ctx, next_ms, desc.ms_field_override, n, "cudaMalloc(ms_field_override)")) {
            cleanup_next();
            return false;
        }
    }

    if (ctx.vdw_a_par_field) cudaFree(ctx.vdw_a_par_field);
    if (ctx.vdw_a_perp_field) cudaFree(ctx.vdw_a_perp_field);
    if (ctx.vdw_normal_x) cudaFree(ctx.vdw_normal_x);
    if (ctx.vdw_normal_y) cudaFree(ctx.vdw_normal_y);
    if (ctx.vdw_normal_z) cudaFree(ctx.vdw_normal_z);
    if (ctx.llb_tc_field) cudaFree(ctx.llb_tc_field);

    ctx.vdw_a_par_field = next_a_par;
    ctx.vdw_a_perp_field = next_a_perp;
    ctx.vdw_normal_x = next_nx;
    ctx.vdw_normal_y = next_ny;
    ctx.vdw_normal_z = next_nz;
    ctx.llb_tc_field = next_tc;

    if (has_ms_override) {
        if (ctx.ms_field) cudaFree(ctx.ms_field);
        ctx.ms_field = next_ms;
        ctx.ms_field_override_host.assign(desc.ms_field_override, desc.ms_field_override + n);
    }

    ctx.allow_zero_ms = effective_allow_zero_ms;
    ctx.has_vdw_exchange = want_vdw;
    ctx.vdw_has_a_perp_scalar = has_a_perp_scalar;
    ctx.vdw_a_perp_scalar = has_a_perp_scalar ? desc.exchange_stiffness_perp : ctx.A;
    ctx.vdw_has_uniform_normal = has_normal_uniform;
    ctx.vdw_uniform_normal[0] = resolved_normal[0];
    ctx.vdw_uniform_normal[1] = resolved_normal[1];
    ctx.vdw_uniform_normal[2] = resolved_normal[2];
    if (has_a_perp_field) {
        ctx.vdw_a_perp_host.assign(desc.a_perp_field, desc.a_perp_field + n);
    } else {
        ctx.vdw_a_perp_host.clear();
    }
    ctx.vdw_normal_host = std::move(normal_interleaved);

    if (want_vdw) {
        const double deltas[3] = {ctx.dx, ctx.dy, ctx.dz};
        double min_margin = std::numeric_limits<double>::infinity();
        bool visited = false;
        for (uint64_t i = 0; i < n; ++i) {
            if (ctx.has_active_mask && ctx.active_mask_host[i] == 0) continue;
            visited = true;
            const double a_par = (ctx.a_field_host.size() == n) ? ctx.a_field_host[i] : ctx.A;
            const double a_perp = has_a_perp_field
                ? desc.a_perp_field[i]
                : (has_a_perp_scalar ? desc.exchange_stiffness_perp : a_par);
            double nv[3] = {resolved_normal[0], resolved_normal[1], resolved_normal[2]};
            if (has_normal_field) {
                nv[0] = nx_host[i];
                nv[1] = ny_host[i];
                nv[2] = nz_host[i];
            } else if (!has_normal_uniform) {
                if (ctx.anisotropy_axis_host.size() == n * 3u) {
                    nv[0] = ctx.anisotropy_axis_host[3u * i + 0u];
                    nv[1] = ctx.anisotropy_axis_host[3u * i + 1u];
                    nv[2] = ctx.anisotropy_axis_host[3u * i + 2u];
                } else if (ctx.has_curvilinear_dmi) {
                    nv[0] = ctx.dmi_interface_normal[0];
                    nv[1] = ctx.dmi_interface_normal[1];
                    nv[2] = ctx.dmi_interface_normal[2];
                }
            }
            const double diff = a_perp - a_par;
            const double A_ten[3][3] = {
                {a_par + diff * nv[0] * nv[0], diff * nv[0] * nv[1], diff * nv[0] * nv[2]},
                {diff * nv[1] * nv[0], a_par + diff * nv[1] * nv[1], diff * nv[1] * nv[2]},
                {diff * nv[2] * nv[0], diff * nv[2] * nv[1], a_par + diff * nv[2] * nv[2]},
            };
            for (int axis = 0; axis < 3; ++axis) {
                double margin = A_ten[axis][axis];
                for (int other = 0; other < 3; ++other) {
                    if (other != axis) {
                        margin -= std::abs(A_ten[axis][other]) * (deltas[axis] / deltas[other]);
                    }
                }
                if (margin < min_margin) min_margin = margin;
            }
        }
        ctx.vdw_min_axial_margin = visited ? min_margin : 0.0;
        ctx.vdw_monotonic_all_nonnegative = (ctx.vdw_min_axial_margin >= -1.0e-18);
    } else {
        ctx.vdw_min_axial_margin = 0.0;
        ctx.vdw_monotonic_all_nonnegative = true;
    }

    ctx.has_llb = want_llb;
    if (want_llb) {
        ctx.llb_temperature_k = desc.llb_temperature_k;
        ctx.llb_spin_s = desc.llb_spin_s;
        ctx.llb_lambda_damp = desc.llb_lambda_damp;
        ctx.llb_mu_at_j_per_t = resolved_mu_at;
        ctx.llb_curie_temperature_k = desc.llb_curie_temperature_k;
        ctx.llb_m_reg = resolved_m_reg;
        ctx.llb_enable_thermal_noise = desc.llb_enable_thermal_noise != 0;
        ctx.llb_thermal_seed = desc.llb_thermal_seed;
        if (has_tc_field) {
            ctx.llb_tc_host.assign(desc.tc_field, desc.tc_field + n);
        } else {
            ctx.llb_tc_host.clear();
        }
    } else {
        ctx.llb_tc_host.clear();
    }

    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

bool context_upload_layer_curvilinear_dmi(
    Context &ctx,
    DeviceMultilayerLayer &layer,
    const fullmag_fdm_layer_curvilinear_dmi_v1 &spec)
{
    const uint64_t n = layer.cell_count;
    if (n == 0 || spec.cell_count != n) {
        ctx.last_error = "multilayer_curvilinear_dmi_cell_count_mismatch";
        return false;
    }
    double resolved_normal[3] = {0.0, 0.0, 1.0};
    const bool has_uniform = spec.has_uniform_normal != 0;
    if (has_uniform) {
        if (!std::isfinite(spec.uniform_normal_xyz[0]) ||
            !std::isfinite(spec.uniform_normal_xyz[1]) ||
            !std::isfinite(spec.uniform_normal_xyz[2])) {
            ctx.last_error = "degenerate_normal_field: multilayer_curvilinear_dmi non-finite normal";
            return false;
        }
        const double nrm = std::sqrt(
            spec.uniform_normal_xyz[0] * spec.uniform_normal_xyz[0] +
            spec.uniform_normal_xyz[1] * spec.uniform_normal_xyz[1] +
            spec.uniform_normal_xyz[2] * spec.uniform_normal_xyz[2]);
        if (!std::isfinite(nrm) || nrm <= 1e-8) {
            ctx.last_error = "degenerate_normal_field: multilayer_curvilinear_dmi zero-norm normal";
            return false;
        }
        resolved_normal[0] = spec.uniform_normal_xyz[0] / nrm;
        resolved_normal[1] = spec.uniform_normal_xyz[1] / nrm;
        resolved_normal[2] = spec.uniform_normal_xyz[2] / nrm;
    }

    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;
    double *next_x = nullptr;
    double *next_y = nullptr;
    double *next_z = nullptr;
    std::vector<double> host_xyz;
    auto cleanup_next = [&]() {
        if (next_x) { cudaFree(next_x); next_x = nullptr; }
        if (next_y) { cudaFree(next_y); next_y = nullptr; }
        if (next_z) { cudaFree(next_z); next_z = nullptr; }
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
    };
    if (spec.dmi_vector_xyz != nullptr) {
        if (spec.dmi_vector_len != n * 3u) {
            ctx.last_error = "multilayer_curvilinear_dmi_vector_length_mismatch";
            return false;
        }
        std::vector<double> dx, dy, dz;
        if (!validate_and_split_dmi_vector_field(
                ctx, spec.dmi_vector_xyz, n, "multilayer_curvilinear_dmi",
                dx, dy, dz, host_xyz)) {
            return false;
        }
        if (!upload_f64_array(ctx, next_x, dx.data(), n, "cudaMalloc(layer_dmi_vec_x)") ||
            !upload_f64_array(ctx, next_y, dy.data(), n, "cudaMalloc(layer_dmi_vec_y)") ||
            !upload_f64_array(ctx, next_z, dz.data(), n, "cudaMalloc(layer_dmi_vec_z)")) {
            cleanup_next();
            return false;
        }
    }

    if (layer.dmi_vec_x) cudaFree(layer.dmi_vec_x);
    if (layer.dmi_vec_y) cudaFree(layer.dmi_vec_y);
    if (layer.dmi_vec_z) cudaFree(layer.dmi_vec_z);
    layer.dmi_vec_x = next_x;
    layer.dmi_vec_y = next_y;
    layer.dmi_vec_z = next_z;
    layer.dmi_vec_host = std::move(host_xyz);
    layer.dmi_interface_normal[0] = resolved_normal[0];
    layer.dmi_interface_normal[1] = resolved_normal[1];
    layer.dmi_interface_normal[2] = resolved_normal[2];
    const bool non_z_normal = has_uniform && (
        std::abs(resolved_normal[0]) > 1e-12 ||
        std::abs(resolved_normal[1]) > 1e-12 ||
        std::abs(resolved_normal[2] - 1.0) > 1e-12);
    layer.has_curvilinear_dmi = (next_x != nullptr) || non_z_normal;
    if (next_x != nullptr) {
        ctx.has_interfacial_dmi = true;
    }
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

bool context_upload_layer_spatial_material_fields(
    Context &ctx,
    DeviceMultilayerLayer &layer,
    const fullmag_fdm_layer_spatial_material_v1 &spec)
{
    const uint64_t n = layer.cell_count;
    if (n == 0 || spec.cell_count != n) {
        ctx.last_error = "multilayer_spatial_material_cell_count_mismatch";
        return false;
    }
    const bool has_xp = spec.exchange_face_x_plus != nullptr;
    const bool has_yp = spec.exchange_face_y_plus != nullptr;
    const bool has_zp = spec.exchange_face_z_plus != nullptr;
    if ((has_xp || has_yp || has_zp) && !(has_xp && has_yp && has_zp)) {
        ctx.last_error =
            "multilayer_spatial_material_partial_exchange_face_pointers";
        return false;
    }
    const auto is_active_cell = [&](uint64_t i) -> bool {
        return !layer.has_active_mask ||
            i >= layer.active_mask_host.size() ||
            layer.active_mask_host[i] != 0;
    };

    if (spec.ms_field != nullptr) {
        for (uint64_t i = 0; i < n; ++i) {
            const double v = spec.ms_field[i];
            if (!std::isfinite(v) || v < 0.0 || (is_active_cell(i) && !(v > 0.0))) {
                ctx.last_error =
                    "multilayer_spatial_material_ms_field_must_be_finite_and_positive_on_active_cells";
                return false;
            }
        }
    }
    if (spec.alpha_field != nullptr) {
        for (uint64_t i = 0; i < n; ++i) {
            const double v = spec.alpha_field[i];
            if (!std::isfinite(v) || v < 0.0) {
                ctx.last_error =
                    "multilayer_spatial_material_alpha_field_must_be_finite_and_non_negative";
                return false;
            }
        }
    }
    if (spec.ku1_field != nullptr) {
        for (uint64_t i = 0; i < n; ++i) {
            if (!std::isfinite(spec.ku1_field[i])) {
                ctx.last_error = "multilayer_spatial_material_ku1_field_non_finite";
                return false;
            }
        }
    }
    if (spec.ku2_field != nullptr) {
        for (uint64_t i = 0; i < n; ++i) {
            if (!std::isfinite(spec.ku2_field[i])) {
                ctx.last_error = "multilayer_spatial_material_ku2_field_non_finite";
                return false;
            }
        }
    }

    std::vector<double> ax, ay, az;
    if (spec.anisotropy_axis_xyz != nullptr) {
        if (!normalize_anisotropy_axis_soa(
                ctx,
                spec.anisotropy_axis_xyz,
                n,
                layer.anisU,
                layer.has_active_mask,
                layer.active_mask_host,
                "multilayer_spatial_material_anisotropy_axis",
                ax,
                ay,
                az,
                nullptr)) {
            return false;
        }
    }

    if (spec.a_field != nullptr) {
        for (uint64_t i = 0; i < n; ++i) {
            const double v = spec.a_field[i];
            if (!std::isfinite(v) || v < 0.0) {
                ctx.last_error =
                    "multilayer_spatial_material_a_field_must_be_finite_and_non_negative";
                return false;
            }
        }
    }

    const double *src_fx = nullptr;
    const double *src_fy = nullptr;
    const double *src_fz = nullptr;
    std::vector<double> derived_fx, derived_fy, derived_fz;
    if (has_xp) {
        for (uint64_t i = 0; i < n; ++i) {
            if (!std::isfinite(spec.exchange_face_x_plus[i]) || spec.exchange_face_x_plus[i] < 0.0 ||
                !std::isfinite(spec.exchange_face_y_plus[i]) || spec.exchange_face_y_plus[i] < 0.0 ||
                !std::isfinite(spec.exchange_face_z_plus[i]) || spec.exchange_face_z_plus[i] < 0.0) {
                ctx.last_error =
                    "multilayer_spatial_material_exchange_faces_must_be_finite_and_non_negative";
                return false;
            }
        }
        src_fx = spec.exchange_face_x_plus;
        src_fy = spec.exchange_face_y_plus;
        src_fz = spec.exchange_face_z_plus;
    } else if (spec.a_field != nullptr) {
        derived_fx.assign(n, 0.0);
        derived_fy.assign(n, 0.0);
        derived_fz.assign(n, 0.0);
        const uint64_t nx = layer.native_grid.nx;
        const uint64_t ny = layer.native_grid.ny;
        const uint64_t nz = layer.native_grid.nz;
        const uint64_t plane = nx * ny;
        auto harmonic = [](double a, double b) -> double {
            return (a > 0.0 && b > 0.0) ? (2.0 * a * b / (a + b)) : 0.0;
        };
        for (uint64_t z = 0; z < nz; ++z) {
            for (uint64_t y = 0; y < ny; ++y) {
                for (uint64_t x = 0; x < nx; ++x) {
                    const uint64_t idx = z * plane + y * nx + x;
                    if (!is_active_cell(idx)) continue;
                    const double ai = spec.a_field[idx];
                    if (ai <= 0.0) continue;
                    if (x + 1u < nx) {
                        const uint64_t nb = idx + 1u;
                        if (is_active_cell(nb)) derived_fx[idx] = harmonic(ai, spec.a_field[nb]);
                    } else if (layer.periodic_x && nx > 1u) {
                        const uint64_t nb = idx + 1u - nx;
                        if (is_active_cell(nb)) derived_fx[idx] = harmonic(ai, spec.a_field[nb]);
                    }
                    if (y + 1u < ny) {
                        const uint64_t nb = idx + nx;
                        if (is_active_cell(nb)) derived_fy[idx] = harmonic(ai, spec.a_field[nb]);
                    } else if (layer.periodic_y && ny > 1u) {
                        const uint64_t nb = idx + nx - plane;
                        if (is_active_cell(nb)) derived_fy[idx] = harmonic(ai, spec.a_field[nb]);
                    }
                    if (z + 1u < nz) {
                        const uint64_t nb = idx + plane;
                        if (is_active_cell(nb)) derived_fz[idx] = harmonic(ai, spec.a_field[nb]);
                    }
                }
            }
        }
        src_fx = derived_fx.data();
        src_fy = derived_fy.data();
        src_fz = derived_fz.data();
    }

    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;

    double *next_ms = nullptr;
    double *next_alpha = nullptr;
    double *next_ku1 = nullptr;
    double *next_ku2 = nullptr;
    double *next_ax = nullptr;
    double *next_ay = nullptr;
    double *next_az = nullptr;
    double *next_fx = nullptr;
    double *next_fy = nullptr;
    double *next_fz = nullptr;
    auto cleanup_next = [&]() {
        for (double **ptr : {&next_ms, &next_alpha, &next_ku1, &next_ku2,
                             &next_ax, &next_ay, &next_az,
                             &next_fx, &next_fy, &next_fz}) {
            if (*ptr) {
                cudaFree(*ptr);
                *ptr = nullptr;
            }
        }
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
    };

    if (spec.ms_field != nullptr &&
        !upload_f64_array(ctx, next_ms, spec.ms_field, n, "cudaMalloc(layer_ms_field)")) {
        cleanup_next();
        return false;
    }
    if (spec.alpha_field != nullptr &&
        !upload_f64_array(ctx, next_alpha, spec.alpha_field, n, "cudaMalloc(layer_alpha_field)")) {
        cleanup_next();
        return false;
    }
    if (spec.ku1_field != nullptr &&
        !upload_f64_array(ctx, next_ku1, spec.ku1_field, n, "cudaMalloc(layer_ku1_field)")) {
        cleanup_next();
        return false;
    }
    if (spec.ku2_field != nullptr &&
        !upload_f64_array(ctx, next_ku2, spec.ku2_field, n, "cudaMalloc(layer_ku2_field)")) {
        cleanup_next();
        return false;
    }
    if (spec.anisotropy_axis_xyz != nullptr &&
        (!upload_f64_array(ctx, next_ax, ax.data(), n, "cudaMalloc(layer_anisotropy_axis_x)") ||
         !upload_f64_array(ctx, next_ay, ay.data(), n, "cudaMalloc(layer_anisotropy_axis_y)") ||
         !upload_f64_array(ctx, next_az, az.data(), n, "cudaMalloc(layer_anisotropy_axis_z)"))) {
        cleanup_next();
        return false;
    }
    if (src_fx != nullptr &&
        (!upload_f64_array(ctx, next_fx, src_fx, n, "cudaMalloc(layer_exchange_face_xp)") ||
         !upload_f64_array(ctx, next_fy, src_fy, n, "cudaMalloc(layer_exchange_face_yp)") ||
         !upload_f64_array(ctx, next_fz, src_fz, n, "cudaMalloc(layer_exchange_face_zp)"))) {
        cleanup_next();
        return false;
    }

    free_layer_spatial_material_fields(ctx, layer);
    layer.ms_field = next_ms;
    layer.alpha_field = next_alpha;
    layer.ku1_field = next_ku1;
    layer.ku2_field = next_ku2;
    layer.anisotropy_axis_x = next_ax;
    layer.anisotropy_axis_y = next_ay;
    layer.anisotropy_axis_z = next_az;
    layer.exchange_face_xp = next_fx;
    layer.exchange_face_yp = next_fy;
    layer.exchange_face_zp = next_fz;
    layer.has_exchange_faces = (next_fx != nullptr);
    if (next_ku1 != nullptr || next_ku2 != nullptr || next_ax != nullptr) {
        layer.has_uniaxial_anisotropy = true;
    }
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

bool context_configure_multilayer_thermal(
    Context &ctx,
    double temperature,
    uint64_t thermal_seed)
{
    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;
    auto rollback_layers = [&]() {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            (void)free_tracked_vector_field(ctx, layer.thermal_noise);
        }
    };

    if (temperature <= 0.0) {
        rollback_layers();
        ctx.temperature = 0.0;
        ctx.thermal_seed = 0;
        ctx.thermal_noise_cache_valid = false;
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
        return true;
    }

    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        const bool already_allocated =
            layer.thermal_noise.x != nullptr &&
            layer.thermal_noise.y != nullptr &&
            layer.thermal_noise.z != nullptr;
        if (!already_allocated) {
            (void)free_tracked_vector_field(ctx, layer.thermal_noise);
            if (!alloc_vector_field_cells(
                    ctx, layer.thermal_noise, layer.cell_count, "cudaMalloc(layer.thermal_noise)")) {
                rollback_layers();
                if (setup_extension) {
                    context_mark_gpu_workspace_setup_complete(ctx);
                }
                return false;
            }
        }
        const size_t bytes = static_cast<size_t>(layer.cell_count) * sizeof(double);
        cudaError_t err = cudaMemset(layer.thermal_noise.x, 0, bytes);
        if (err == cudaSuccess) err = cudaMemset(layer.thermal_noise.y, 0, bytes);
        if (err == cudaSuccess) err = cudaMemset(layer.thermal_noise.z, 0, bytes);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemset(layer.thermal_noise)", err);
            rollback_layers();
            if (setup_extension) {
                context_mark_gpu_workspace_setup_complete(ctx);
            }
            return false;
        }
    }

    ctx.temperature = temperature;
    ctx.thermal_seed = thermal_seed;
    ctx.thermal_noise_cache_valid = false;
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

bool context_supervisor_alloc_ring(Context &ctx, uint32_t slot_count) {
    if (slot_count == 0u) {
        return true;
    }
    if (slot_count > FULLMAG_FDM_SUPERVISOR_MAX_RING_SLOTS) {
        ctx.last_error = "supervisor_alloc_ring_v1 slot_count exceeds maximum";
        return false;
    }
    if (ctx.supervisor_ring_slot_count >= slot_count) {
        return true;
    }
    if (ctx.gpu_workspace_step_active || ctx.gpu_workspace_observed_step_count != 0) {
        ctx.last_error =
            "supervisor_alloc_ring_v1 must be called during setup before the first step";
        return false;
    }
    const bool setup_extension = ctx.gpu_workspace_setup_complete;
    const uint32_t previous_count = ctx.supervisor_ring_slot_count;

    if (ctx.has_multilayer_plan_v2) {
        if (ctx.multilayer_layers.empty()) {
            ctx.last_error = "supervisor_alloc_ring_v1 requires uploaded multilayer layers";
            return false;
        }
        auto rollback_multilayer_slots = [&]() {
            for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
                while (layer.supervisor_ring_slots.size() > previous_count) {
                    (void)free_tracked_vector_field(ctx, layer.supervisor_ring_slots.back());
                    layer.supervisor_ring_slots.pop_back();
                }
            }
            if (setup_extension) {
                context_mark_gpu_workspace_setup_complete(ctx);
            }
        };
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            layer.supervisor_ring_slots.resize(slot_count);
            for (uint32_t s = previous_count; s < slot_count; ++s) {
                if (!alloc_vector_field_cells(
                        ctx,
                        layer.supervisor_ring_slots[s],
                        layer.cell_count,
                        "cudaMalloc(layer.supervisor_ring_slot)") ||
                    !zero_vector_field(
                        ctx,
                        layer.supervisor_ring_slots[s],
                        layer.cell_count,
                        "multilayer supervisor ring slot")) {
                    rollback_multilayer_slots();
                    return false;
                }
            }
        }
        ctx.supervisor_ring_slot_count = slot_count;
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
        return true;
    }

    if (ctx.cell_count == 0) {
        ctx.last_error = "supervisor_alloc_ring_v1 requires a non-empty magnetic grid";
        return false;
    }
    auto rollback_single_slots = [&]() {
        while (ctx.supervisor_ring_slots.size() > previous_count) {
            (void)free_tracked_vector_field(ctx, ctx.supervisor_ring_slots.back());
            ctx.supervisor_ring_slots.pop_back();
        }
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
    };
    ctx.supervisor_ring_slots.resize(slot_count);
    for (uint32_t s = previous_count; s < slot_count; ++s) {
        if (!alloc_vector_field(ctx, ctx.supervisor_ring_slots[s]) ||
            !zero_vector_field(
                ctx,
                ctx.supervisor_ring_slots[s],
                ctx.cell_count,
                "supervisor ring slot")) {
            rollback_single_slots();
            return false;
        }
    }
    ctx.supervisor_ring_slot_count = slot_count;
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

bool context_supervisor_save_slot(Context &ctx, uint32_t slot) {
    if (slot >= ctx.supervisor_ring_slot_count) {
        ctx.last_error = "supervisor_save_slot_v1 slot out of bounds";
        return false;
    }
    const size_t elem_bytes = scalar_size(ctx.precision);
    const bool use_compute_stream =
        ctx.compute_stream != nullptr && ctx.compute_ready_event != nullptr;
    if (use_compute_stream &&
        !context_begin_compute_stream_work(ctx, "context_supervisor_save_slot")) {
        return false;
    }
    const cudaStream_t stream =
        use_compute_stream ? context_compute_stream(ctx) : nullptr;

    bool ok = true;
    if (ctx.has_multilayer_plan_v2) {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            const size_t bytes = static_cast<size_t>(layer.cell_count) * elem_bytes;
            if (slot >= layer.supervisor_ring_slots.size() ||
                !vector_field_is_complete(layer.supervisor_ring_slots[slot]) ||
                !copy_field_d2d_async(
                    ctx, layer.supervisor_ring_slots[slot], layer.m, bytes, stream)) {
                ctx.last_error = "supervisor_save_slot_v1 multilayer D2D copy failed";
                ok = false;
                break;
            }
        }
    } else {
        const size_t bytes = static_cast<size_t>(ctx.cell_count) * elem_bytes;
        if (slot >= ctx.supervisor_ring_slots.size() ||
            !vector_field_is_complete(ctx.supervisor_ring_slots[slot]) ||
            !copy_field_d2d_async(
                ctx, ctx.supervisor_ring_slots[slot], ctx.m, bytes, stream)) {
            ctx.last_error = "supervisor_save_slot_v1 single-grid D2D copy failed";
            ok = false;
        }
    }

    if (use_compute_stream &&
        !context_end_compute_stream_work(ctx, "context_supervisor_save_slot")) {
        return false;
    }
    return ok;
}

bool context_supervisor_restore_slot(Context &ctx, uint32_t slot) {
    if (slot >= ctx.supervisor_ring_slot_count) {
        ctx.last_error = "supervisor_restore_slot_v1 slot out of bounds";
        return false;
    }
    const size_t elem_bytes = scalar_size(ctx.precision);
    const bool use_compute_stream =
        ctx.compute_stream != nullptr && ctx.compute_ready_event != nullptr;
    if (use_compute_stream &&
        !context_begin_compute_stream_work(ctx, "context_supervisor_restore_slot")) {
        return false;
    }
    const cudaStream_t stream =
        use_compute_stream ? context_compute_stream(ctx) : nullptr;

    bool ok = true;
    if (ctx.has_multilayer_plan_v2) {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            const size_t bytes = static_cast<size_t>(layer.cell_count) * elem_bytes;
            if (slot >= layer.supervisor_ring_slots.size() ||
                !vector_field_is_complete(layer.supervisor_ring_slots[slot]) ||
                !copy_field_d2d_async(
                    ctx, layer.m, layer.supervisor_ring_slots[slot], bytes, stream)) {
                ctx.last_error = "supervisor_restore_slot_v1 multilayer D2D copy failed";
                ok = false;
                break;
            }
        }
    } else {
        const size_t bytes = static_cast<size_t>(ctx.cell_count) * elem_bytes;
        if (slot >= ctx.supervisor_ring_slots.size() ||
            !vector_field_is_complete(ctx.supervisor_ring_slots[slot]) ||
            !copy_field_d2d_async(
                ctx, ctx.m, ctx.supervisor_ring_slots[slot], bytes, stream)) {
            ctx.last_error = "supervisor_restore_slot_v1 single-grid D2D copy failed";
            ok = false;
        }
    }

    if (use_compute_stream &&
        !context_end_compute_stream_work(ctx, "context_supervisor_restore_slot")) {
        return false;
    }
    if (!ok) {
        return false;
    }

    context_reset_integrator_history(ctx);
    context_invalidate_observables(ctx);
    return true;
}

bool context_supervisor_prepare_thermal(Context &ctx) {
    if (ctx.has_multilayer_plan_v2) {
        if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
            ctx.last_error =
                "supervisor_prepare_thermal_v1 multilayer thermal requires FP64 double precision";
            return false;
        }
        bool all_allocated = !ctx.multilayer_layers.empty();
        for (const DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            if (!vector_field_is_complete(layer.thermal_noise)) {
                all_allocated = false;
                break;
            }
        }
        if (all_allocated) {
            return true;
        }
        if (ctx.gpu_workspace_step_active || ctx.gpu_workspace_observed_step_count != 0) {
            ctx.last_error =
                "supervisor_prepare_thermal_v1 must be called during setup before the first step";
            return false;
        }
        const bool setup_extension = ctx.gpu_workspace_setup_complete;
        std::vector<DeviceMultilayerLayer *> newly_allocated;
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            if (vector_field_is_complete(layer.thermal_noise)) {
                continue;
            }
            (void)free_tracked_vector_field(ctx, layer.thermal_noise);
            if (!alloc_vector_field_cells(
                    ctx,
                    layer.thermal_noise,
                    layer.cell_count,
                    "cudaMalloc(layer.thermal_noise)") ||
                !zero_vector_field(
                    ctx,
                    layer.thermal_noise,
                    layer.cell_count,
                    "multilayer thermal_noise")) {
                (void)free_tracked_vector_field(ctx, layer.thermal_noise);
                for (DeviceMultilayerLayer *prev : newly_allocated) {
                    (void)free_tracked_vector_field(ctx, prev->thermal_noise);
                }
                if (setup_extension) {
                    context_mark_gpu_workspace_setup_complete(ctx);
                }
                return false;
            }
            newly_allocated.push_back(&layer);
        }
        ctx.thermal_noise_cache_valid = false;
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
        return true;
    }

    if (ctx.cell_count == 0) {
        return true;
    }
    if (vector_field_is_complete(ctx.thermal_noise)) {
        return true;
    }
    if (ctx.gpu_workspace_step_active || ctx.gpu_workspace_observed_step_count != 0) {
        ctx.last_error =
            "supervisor_prepare_thermal_v1 must be called during setup before the first step";
        return false;
    }
    const bool setup_extension = ctx.gpu_workspace_setup_complete;
    (void)free_tracked_vector_field(ctx, ctx.thermal_noise);
    if (!alloc_vector_field(ctx, ctx.thermal_noise) ||
        !zero_vector_field(ctx, ctx.thermal_noise, ctx.cell_count, "thermal_noise")) {
        (void)free_tracked_vector_field(ctx, ctx.thermal_noise);
        if (setup_extension) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
        return false;
    }
    ctx.thermal_noise_cache_valid = false;
    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

static void free_cubic_anisotropy_fields(Context &ctx) {
    auto free_f64 = [&ctx](double *&ptr) {
        if (ptr) { cudaFree(ptr); ptr = nullptr; }
    };
    free_f64(ctx.kc1_field);
    free_f64(ctx.kc2_field);
    free_f64(ctx.kc3_field);
}

bool context_upload_cubic_anisotropy_fields(Context &ctx, const double *kc1, const double *kc2, const double *kc3, uint64_t len) {
    if (!ctx.has_cubic_anisotropy || len != ctx.cell_count) {
        return true;
    }
    if (kc1) {
        if (!upload_f64_array(ctx, ctx.kc1_field, kc1, len, "cudaMalloc(kc1_field)")) return false;
    }
    if (kc2) {
        if (!upload_f64_array(ctx, ctx.kc2_field, kc2, len, "cudaMalloc(kc2_field)")) return false;
    }
    if (kc3) {
        if (!upload_f64_array(ctx, ctx.kc3_field, kc3, len, "cudaMalloc(kc3_field)")) return false;
    }
    return true;
}

static void free_boundary_correction(Context &ctx) {
    auto free_f64 = [&ctx](double *&ptr) {
        if (ptr) { cudaFree(ptr); ptr = nullptr; }
    };
    free_f64(ctx.volume_fraction);
    free_f64(ctx.face_link_xp); free_f64(ctx.face_link_xm);
    free_f64(ctx.face_link_yp); free_f64(ctx.face_link_ym);
    free_f64(ctx.face_link_zp); free_f64(ctx.face_link_zm);
    free_f64(ctx.delta_xp); free_f64(ctx.delta_xm);
    free_f64(ctx.delta_yp); free_f64(ctx.delta_ym);
    free_f64(ctx.delta_zp); free_f64(ctx.delta_zm);
    if (ctx.demag_corr_target_idx) { cudaFree(ctx.demag_corr_target_idx); ctx.demag_corr_target_idx = nullptr; }
    if (ctx.demag_corr_source_idx) { cudaFree(ctx.demag_corr_source_idx); ctx.demag_corr_source_idx = nullptr; }
    if (ctx.demag_corr_tensor)     { cudaFree(ctx.demag_corr_tensor);     ctx.demag_corr_tensor = nullptr; }
    ctx.boundary_tier = 0;
    ctx.has_demag_boundary_corr = false;
}

static bool upload_f64_array(Context &ctx, double *&dst, const double *src,
                              uint64_t count, const char *label) {
    if (dst) {
        cudaFree(dst);
        dst = nullptr;
    }
    if (count == 0) {
        return true;
    }
    size_t bytes = count * sizeof(double);
    cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&dst), bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, label, err); return false; }
    err = cudaMemcpy(dst, src, bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, label, err); return false; }
    return true;
}

bool context_upload_boundary_correction(
    Context &ctx,
    uint8_t tier,
    double phi_floor,
    double delta_min,
    const double *volume_fraction,
    const double *face_link_xp, const double *face_link_xm,
    const double *face_link_yp, const double *face_link_ym,
    const double *face_link_zp, const double *face_link_zm,
    const double *delta_xp, const double *delta_xm,
    const double *delta_yp, const double *delta_ym,
    const double *delta_zp, const double *delta_zm,
    uint64_t cell_count)
{
    if (tier == 0 || cell_count != ctx.cell_count) {
        return true; // nothing to upload
    }
    if (!volume_fraction) {
        ctx.last_error = "boundary_correction: volume_fraction is required";
        return false;
    }

    ctx.boundary_tier = tier;
    ctx.phi_floor = (phi_floor > 0.0) ? phi_floor : 0.05;
    ctx.delta_min = (delta_min > 0.0) ? delta_min
                  : 0.1 * fmin(fmin(ctx.dx, ctx.dy), ctx.dz);

    uint64_t n = ctx.cell_count;
    if (!upload_f64_array(ctx, ctx.volume_fraction, volume_fraction, n, "cudaMalloc(volume_fraction)"))
        return false;

    // Face links (T0+T1)
    if (face_link_xp && face_link_xm && face_link_yp && face_link_ym
        && face_link_zp && face_link_zm)
    {
        if (!upload_f64_array(ctx, ctx.face_link_xp, face_link_xp, n, "face_link_xp")) return false;
        if (!upload_f64_array(ctx, ctx.face_link_xm, face_link_xm, n, "face_link_xm")) return false;
        if (!upload_f64_array(ctx, ctx.face_link_yp, face_link_yp, n, "face_link_yp")) return false;
        if (!upload_f64_array(ctx, ctx.face_link_ym, face_link_ym, n, "face_link_ym")) return false;
        if (!upload_f64_array(ctx, ctx.face_link_zp, face_link_zp, n, "face_link_zp")) return false;
        if (!upload_f64_array(ctx, ctx.face_link_zm, face_link_zm, n, "face_link_zm")) return false;
    }

    // Intersection distances (T1 only)
    if (tier >= 2 && delta_xp && delta_xm && delta_yp && delta_ym
        && delta_zp && delta_zm)
    {
        if (!upload_f64_array(ctx, ctx.delta_xp, delta_xp, n, "delta_xp")) return false;
        if (!upload_f64_array(ctx, ctx.delta_xm, delta_xm, n, "delta_xm")) return false;
        if (!upload_f64_array(ctx, ctx.delta_yp, delta_yp, n, "delta_yp")) return false;
        if (!upload_f64_array(ctx, ctx.delta_ym, delta_ym, n, "delta_ym")) return false;
        if (!upload_f64_array(ctx, ctx.delta_zp, delta_zp, n, "delta_zp")) return false;
        if (!upload_f64_array(ctx, ctx.delta_zm, delta_zm, n, "delta_zm")) return false;
    }

    return true;
}

bool context_upload_demag_boundary_corr(
    Context &ctx,
    const int32_t *target_idx,
    const int32_t *source_idx,
    const double *tensor,
    uint32_t target_count,
    uint32_t stencil_size)
{
    if (target_count == 0 || stencil_size == 0 || !target_idx || !source_idx || !tensor) {
        return true; // nothing to upload
    }

    ctx.demag_corr_target_count = target_count;
    ctx.demag_corr_stencil_size = stencil_size;

    // Target indices
    {
        size_t bytes = target_count * sizeof(int32_t);
        cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&ctx.demag_corr_target_idx), bytes);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(demag_target_idx)", err); return false; }
        err = cudaMemcpy(ctx.demag_corr_target_idx, target_idx, bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(demag_target_idx)", err); return false; }
    }

    // Source indices
    {
        size_t bytes = (uint64_t)target_count * stencil_size * sizeof(int32_t);
        cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&ctx.demag_corr_source_idx), bytes);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(demag_source_idx)", err); return false; }
        err = cudaMemcpy(ctx.demag_corr_source_idx, source_idx, bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(demag_source_idx)", err); return false; }
    }

    // Correction tensors (6 components per pair)
    {
        size_t bytes = (uint64_t)target_count * stencil_size * 6 * sizeof(double);
        cudaError_t err = cudaMalloc(reinterpret_cast<void **>(&ctx.demag_corr_tensor), bytes);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMalloc(demag_tensor)", err); return false; }
        err = cudaMemcpy(ctx.demag_corr_tensor, tensor, bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(demag_tensor)", err); return false; }
    }

    ctx.has_demag_boundary_corr = true;
    return true;
}

/* ── Oersted field precomputation (infinite cylinder, Ampère's law) ──
 *
 * For a z-axis cylinder carrying unit current I = 1 A:
 *   inside  (r < R):  H_phi = r / (2π R²)
 *   outside (r >= R):  H_phi = 1 / (2π r)
 *
 * H_x = -H_phi * sin(phi) = -H_phi * (y - cy) / r
 * H_y = +H_phi * cos(phi) = +H_phi * (x - cx) / r
 * H_z = 0
 *
 * For non-z axes we apply a rotation matrix.
 * The result is stored in h_oe_static for I=1A; at runtime it is scaled
 * by oersted_current * time_envelope(t).
 */
bool context_precompute_oersted_field(Context &ctx) {
    if (!ctx.has_oersted_cylinder) return true;

    uint64_t n = ctx.cell_count;
    double R = ctx.oersted_radius;
    const double center[3] = {
        ctx.oersted_center[0],
        ctx.oersted_center[1],
        ctx.oersted_center[2],
    };
    const double axis_norm = sqrt(
        ctx.oersted_axis[0] * ctx.oersted_axis[0]
        + ctx.oersted_axis[1] * ctx.oersted_axis[1]
        + ctx.oersted_axis[2] * ctx.oersted_axis[2]);

    if (R <= 0.0) {
        ctx.last_error = "oersted_radius must be positive";
        return false;
    }
    if (!isfinite(axis_norm) || axis_norm <= 1e-30) {
        ctx.last_error = "oersted_axis must be finite and nonzero";
        return false;
    }
    const double axis[3] = {
        ctx.oersted_axis[0] / axis_norm,
        ctx.oersted_axis[1] / axis_norm,
        ctx.oersted_axis[2] / axis_norm,
    };

    double inv_2pi = 1.0 / (2.0 * kFullmagPi);
    double R2 = R * R;

    // Compute on host in SoA layout
    std::vector<double> hx(n), hy(n), hz(n);

    for (uint64_t idx = 0; idx < n; ++idx) {
        uint64_t iz = idx / (ctx.ny * ctx.nx);
        uint64_t rem = idx - iz * ctx.ny * ctx.nx;
        uint64_t iy = rem / ctx.nx;
        uint64_t ix = rem - iy * ctx.nx;

        const double rel[3] = {
            (ix + 0.5) * ctx.dx - center[0],
            (iy + 0.5) * ctx.dy - center[1],
            (iz + 0.5) * ctx.dz - center[2],
        };
        const double axial = rel[0] * axis[0] + rel[1] * axis[1] + rel[2] * axis[2];
        const double radial[3] = {
            rel[0] - axial * axis[0],
            rel[1] - axial * axis[1],
            rel[2] - axial * axis[2],
        };
        const double r = sqrt(
            radial[0] * radial[0] + radial[1] * radial[1] + radial[2] * radial[2]);

        double H_phi;
        if (r < 1e-30) {
            // At exact center, field is zero (by symmetry)
            H_phi = 0.0;
        } else if (r < R) {
            // Inside: H_phi = I * r / (2 * pi * R^2)  for I = 1 A
            H_phi = inv_2pi * r / R2;
        } else {
            // Outside: H_phi = I / (2 * pi * r)  for I = 1 A
            H_phi = inv_2pi / r;
        }

        if (r < 1e-30) {
            hx[idx] = 0.0;
            hy[idx] = 0.0;
            hz[idx] = 0.0;
            continue;
        }
        const double rhat[3] = {radial[0] / r, radial[1] / r, radial[2] / r};
        const double phi_hat[3] = {
            axis[1] * rhat[2] - axis[2] * rhat[1],
            axis[2] * rhat[0] - axis[0] * rhat[2],
            axis[0] * rhat[1] - axis[1] * rhat[0],
        };
        hx[idx] = H_phi * phi_hat[0];
        hy[idx] = H_phi * phi_hat[1];
        hz[idx] = H_phi * phi_hat[2];
    }

    // Upload to device
    size_t bytes = n * scalar_size(ctx.precision);
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        cudaError_t err;
        err = cudaMemcpy(ctx.h_oe_static.x, hx.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(h_oe_x)", err); return false; }
        err = cudaMemcpy(ctx.h_oe_static.y, hy.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(h_oe_y)", err); return false; }
        err = cudaMemcpy(ctx.h_oe_static.z, hz.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(h_oe_z)", err); return false; }
        ctx.h_oe_static_host_f64_x = std::move(hx);
        ctx.h_oe_static_host_f64_y = std::move(hy);
        ctx.h_oe_static_host_f64_z = std::move(hz);
        ctx.h_oe_static_host_f32_x.clear();
        ctx.h_oe_static_host_f32_y.clear();
        ctx.h_oe_static_host_f32_z.clear();
    } else {
        // Convert to float and upload
        std::vector<float> hx_f(n), hy_f(n), hz_f(n);
        for (uint64_t i = 0; i < n; ++i) {
            hx_f[i] = static_cast<float>(hx[i]);
            hy_f[i] = static_cast<float>(hy[i]);
            hz_f[i] = static_cast<float>(hz[i]);
        }
        cudaError_t err;
        err = cudaMemcpy(ctx.h_oe_static.x, hx_f.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(h_oe_x)", err); return false; }
        err = cudaMemcpy(ctx.h_oe_static.y, hy_f.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(h_oe_y)", err); return false; }
        err = cudaMemcpy(ctx.h_oe_static.z, hz_f.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_cuda_error(ctx, "cudaMemcpy(h_oe_z)", err); return false; }
        ctx.h_oe_static_host_f32_x = std::move(hx_f);
        ctx.h_oe_static_host_f32_y = std::move(hy_f);
        ctx.h_oe_static_host_f32_z = std::move(hz_f);
        ctx.h_oe_static_host_f64_x.clear();
        ctx.h_oe_static_host_f64_y.clear();
        ctx.h_oe_static_host_f64_z.clear();
    }
    ctx.h_oe_static_host_valid = true;

    return true;
}

bool context_upload_oersted_field(Context &ctx, const double *field_xyz, uint64_t len) {
    if (!ctx.has_oersted_field || field_xyz == nullptr) {
        return true;
    }
    if (len != ctx.cell_count * 3u) {
        ctx.last_error = "oersted_field_len mismatch";
        return false;
    }
    return upload_cell_profile(ctx, field_xyz, len, "oersted_field");
}

bool context_mark_static_external_field_profile(
    Context &ctx,
    const double *field_xyz,
    uint64_t len)
{
    if (ctx.has_oersted_cylinder) {
        ctx.last_error =
            "static external field profile cannot be combined with OerstedCylinder";
        return false;
    }
    if (ctx.has_oersted_field) {
        ctx.last_error =
            "static external field profile cannot reuse an Oersted field profile";
        return false;
    }
    if (!field_xyz || len != ctx.cell_count * 3u) {
        ctx.last_error = "static external field profile requires a cell-wise field";
        return false;
    }
    const bool has_any_storage = ctx.h_oe_static.x != nullptr ||
        ctx.h_oe_static.y != nullptr || ctx.h_oe_static.z != nullptr;
    const bool has_complete_storage = ctx.h_oe_static.x != nullptr &&
        ctx.h_oe_static.y != nullptr && ctx.h_oe_static.z != nullptr;
    if (has_any_storage != has_complete_storage) {
        ctx.last_error = "static external field profile workspace is partially initialized";
        return false;
    }
    if (!has_complete_storage && ctx.gpu_workspace_setup_complete &&
        ctx.gpu_workspace_observed_step_count != 0) {
        ctx.last_error =
            "static external field profile requires setup-owned workspace before the first step";
        return false;
    }
    if (!upload_cell_profile(ctx, field_xyz, len, "static external field profile")) {
        return false;
    }
    ctx.has_static_external_field_profile = true;
    return true;
}

bool context_upload_regional_field_drives(
    Context &ctx,
    const fullmag_fdm_regional_field_drive_desc_v3 *drives,
    uint32_t drive_count)
{
    if (drive_count == 0) return true;
    if (drives == nullptr) {
        ctx.last_error = "regional field drives require a non-null descriptor array";
        return false;
    }
    if (ctx.regional_field_drive_count != 0 ||
        ctx.regional_field_drive_x != nullptr ||
        ctx.regional_field_drive_params != nullptr) {
        ctx.last_error = "regional field drives may be configured only once per backend";
        return false;
    }
    if (ctx.gpu_workspace_step_active ||
        (ctx.gpu_workspace_setup_complete &&
         ctx.gpu_workspace_observed_step_count != 0)) {
        ctx.last_error =
            "regional field drives must be configured before the first solver step";
        return false;
    }

    const uint64_t cell_count = ctx.cell_count;
    const uint64_t maximum = std::numeric_limits<uint64_t>::max();
    if (drive_count != 0 && cell_count > maximum / drive_count) {
        ctx.last_error = "regional field drive basis size overflows uint64_t";
        return false;
    }
    const uint64_t basis_count = static_cast<uint64_t>(drive_count) * cell_count;
    if (basis_count > maximum / 3u) {
        ctx.last_error = "regional field drive basis component count overflows uint64_t";
        return false;
    }
    std::vector<double> basis_x(basis_count, 0.0);
    std::vector<double> basis_y(basis_count, 0.0);
    std::vector<double> basis_z(basis_count, 0.0);
    std::vector<RegionalFieldDriveParams> params(drive_count);
    std::vector<double> piecewise_points;
    // HOST_MULTIPLIER drives, by slot: program, clock offset, reads t.
    std::vector<std::vector<double>> host_programs;
    std::vector<double> host_time_offsets;
    std::vector<bool> host_reads_t;

    for (uint32_t drive_index = 0; drive_index < drive_count; ++drive_index) {
        const auto &extended = drives[drive_index];
        const auto &entry = extended.drive;
        const auto &descriptor = entry.drive;
        if (descriptor.abi_version != FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3 ||
            descriptor.struct_size < sizeof(fullmag_fdm_regional_field_drive_desc_v3)) {
            ctx.last_error = "regional field drive descriptor ABI mismatch";
            return false;
        }
        if (descriptor.waveform != FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER &&
            (extended.time_program != nullptr || extended.time_program_len != 0)) {
            ctx.last_error = "only host-multiplier regional field drives carry a time program";
            return false;
        }
        if (descriptor.field_xyz == nullptr ||
            descriptor.field_len != cell_count * 3u) {
            ctx.last_error = "regional field drive field_len must equal 3 * cell_count";
            return false;
        }
        if (!std::isfinite(descriptor.stage_start_time_s) ||
            descriptor.stage_start_time_s < 0.0 ||
            !std::isfinite(entry.waveform_origin_time_s) ||
            entry.waveform_origin_time_s < 0.0 ||
            entry.waveform_origin_time_s > descriptor.stage_start_time_s ||
            !std::isfinite(descriptor.frequency_hz) ||
            !std::isfinite(descriptor.phase_rad) ||
            !std::isfinite(descriptor.offset) ||
            !std::isfinite(descriptor.t_on_s) ||
            !std::isfinite(descriptor.t_off_s) ||
            !std::isfinite(descriptor.cutoff_hz) ||
            !std::isfinite(descriptor.t0_s) ||
            !std::isfinite(descriptor.amplitude)) {
            ctx.last_error = "regional field drive descriptor contains non-finite parameters";
            return false;
        }

        if (descriptor.time_origin !=
                FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL &&
            descriptor.time_origin !=
                FULLMAG_FDM_REGIONAL_FIELD_DRIVE_ABSOLUTE) {
            ctx.last_error = "unknown regional field drive time origin";
            return false;
        }

        auto &resolved = params[drive_index];
        resolved.waveform = static_cast<int>(descriptor.waveform);
        // The integrator clock starts at zero for each segment. The kernel
        // evaluates t_solver - time_offset_s. Preserve the authored stage
        // origin for stage-local waveforms across resumed segments.
        resolved.time_offset_s =
            descriptor.time_origin == FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL
                ? entry.waveform_origin_time_s - descriptor.stage_start_time_s
                : -descriptor.stage_start_time_s;
        resolved.frequency_hz = descriptor.frequency_hz;
        resolved.phase_rad = descriptor.phase_rad;
        resolved.offset = descriptor.offset;
        resolved.t_on_s = descriptor.t_on_s;
        resolved.t_off_s = descriptor.t_off_s;
        resolved.cutoff_hz = descriptor.cutoff_hz;
        resolved.t0_s = descriptor.t0_s;
        resolved.amplitude = descriptor.amplitude;

        switch (descriptor.waveform) {
        case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_CONSTANT:
            if (descriptor.piecewise_point_count != 0 ||
                descriptor.piecewise_points != nullptr) {
                ctx.last_error =
                    "constant regional field drive cannot carry piecewise points";
                return false;
            }
            break;
        case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINUSOIDAL:
            if (descriptor.frequency_hz <= 0.0 ||
                descriptor.piecewise_point_count != 0 ||
                descriptor.piecewise_points != nullptr) {
                ctx.last_error = "invalid sinusoidal regional field drive parameters";
                return false;
            }
            break;
        case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE:
            if (descriptor.t_off_s <= descriptor.t_on_s ||
                descriptor.piecewise_point_count != 0 ||
                descriptor.piecewise_points != nullptr) {
                ctx.last_error = "invalid pulse regional field drive parameters";
                return false;
            }
            break;
        case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR: {
            if (descriptor.piecewise_points == nullptr ||
                descriptor.piecewise_point_count < 2) {
                ctx.last_error =
                    "piecewise regional field drive requires at least two points";
                return false;
            }
            if (piecewise_points.size() / 2u > maximum -
                    descriptor.piecewise_point_count) {
                ctx.last_error = "regional field drive piecewise point count overflows";
                return false;
            }
            resolved.point_offset = static_cast<uint64_t>(piecewise_points.size() / 2u);
            resolved.point_count = descriptor.piecewise_point_count;
            double prev_time_s = 0.0;
            for (uint64_t point = 0; point < descriptor.piecewise_point_count; ++point) {
                const double time_s = descriptor.piecewise_points[2u * point];
                const double value = descriptor.piecewise_points[2u * point + 1u];
                if (!std::isfinite(time_s) || !std::isfinite(value) ||
                    (point > 0 && time_s <= prev_time_s)) {
                    ctx.last_error =
                        "piecewise regional field drive times must be finite and strictly increasing";
                    return false;
                }
                prev_time_s = time_s;
                piecewise_points.push_back(time_s);
                piecewise_points.push_back(value);
            }
            break;
        }
        case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINC_PULSE:
            if (descriptor.cutoff_hz <= 0.0 || descriptor.t0_s < 0.0 ||
                descriptor.piecewise_point_count != 0 ||
                descriptor.piecewise_points != nullptr) {
                ctx.last_error = "invalid sinc regional field drive parameters";
                return false;
            }
            break;
        case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER: {
            const int reads_t = fullmag_time_expression_reads_t(
                extended.time_program, extended.time_program_len);
            if (reads_t < 0 || descriptor.piecewise_point_count != 0 ||
                descriptor.piecewise_points != nullptr) {
                ctx.last_error =
                    "host-multiplier regional field drive needs a well-formed time program and no piecewise points";
                return false;
            }
            if (host_programs.size() >= FULLMAG_FDM_MAX_HOST_MULTIPLIER_DRIVES) {
                ctx.last_error =
                    "mask_too_many_terms: more than 8 host-multiplier regional field drives";
                return false;
            }
            resolved.host_multiplier_slot = static_cast<int>(host_programs.size());
            host_programs.emplace_back(
                extended.time_program,
                extended.time_program + extended.time_program_len);
            host_time_offsets.push_back(resolved.time_offset_s);
            host_reads_t.push_back(reads_t == 1);
            break;
        }
        default:
            ctx.last_error = "unknown regional field drive waveform";
            return false;
        }

        const uint64_t basis_offset = static_cast<uint64_t>(drive_index) * cell_count;
        for (uint64_t cell = 0; cell < cell_count; ++cell) {
            const uint64_t source = 3u * cell;
            if (!std::isfinite(descriptor.field_xyz[source]) ||
                !std::isfinite(descriptor.field_xyz[source + 1u]) ||
                !std::isfinite(descriptor.field_xyz[source + 2u])) {
                ctx.last_error = "regional field drive basis contains non-finite values";
                return false;
            }
            basis_x[basis_offset + cell] = descriptor.field_xyz[source];
            basis_y[basis_offset + cell] = descriptor.field_xyz[source + 1u];
            basis_z[basis_offset + cell] = descriptor.field_xyz[source + 2u];
        }
    }

    if (piecewise_points.size() / 2u > maximum) {
        ctx.last_error = "regional field drive piecewise point count overflows";
        return false;
    }
    const size_t scalar_bytes = scalar_size(ctx.precision);
    if (basis_count > std::numeric_limits<size_t>::max() / scalar_bytes ||
        params.size() > std::numeric_limits<size_t>::max() / sizeof(RegionalFieldDriveParams) ||
        piecewise_points.size() > std::numeric_limits<size_t>::max() / sizeof(double)) {
        ctx.last_error = "regional field drive workspace byte count overflows size_t";
        return false;
    }

    void *basis_x_device = nullptr;
    void *basis_y_device = nullptr;
    void *basis_z_device = nullptr;
    RegionalFieldDriveParams *params_device = nullptr;
    double *points_device = nullptr;
    auto cleanup = [&]() {
        if (basis_x_device) cudaFree(basis_x_device);
        if (basis_y_device) cudaFree(basis_y_device);
        if (basis_z_device) cudaFree(basis_z_device);
        if (params_device) cudaFree(params_device);
        if (points_device) cudaFree(points_device);
    };

    const size_t basis_bytes = static_cast<size_t>(basis_count) * scalar_bytes;
    if (cudaMalloc(&basis_x_device, basis_bytes) != cudaSuccess ||
        cudaMalloc(&basis_y_device, basis_bytes) != cudaSuccess ||
        cudaMalloc(&basis_z_device, basis_bytes) != cudaSuccess ||
        cudaMalloc(&params_device,
                   params.size() * sizeof(RegionalFieldDriveParams)) != cudaSuccess) {
        if (ctx.last_error.empty()) {
            ctx.last_error = "regional field drive device allocation failed";
        }
        cleanup();
        return false;
    }
    if (!piecewise_points.empty() &&
        cudaMalloc(&points_device,
                   piecewise_points.size() * sizeof(double)) != cudaSuccess) {
        if (ctx.last_error.empty()) {
            ctx.last_error = "regional field drive piecewise allocation failed";
        }
        cleanup();
        return false;
    }

    auto copy_basis = [&](void *destination, const std::vector<double> &source,
                          const char *label) -> bool {
        if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
            const cudaError_t error = cudaMemcpy(
                destination, source.data(), basis_bytes, cudaMemcpyHostToDevice);
            if (error != cudaSuccess) set_cuda_error(ctx, label, error);
            return error == cudaSuccess;
        }
        std::vector<float> converted(source.size());
        for (size_t index = 0; index < source.size(); ++index) {
            converted[index] = static_cast<float>(source[index]);
        }
        const cudaError_t error = cudaMemcpy(
            destination, converted.data(), basis_bytes, cudaMemcpyHostToDevice);
        if (error != cudaSuccess) set_cuda_error(ctx, label, error);
        return error == cudaSuccess;
    };
    if (!copy_basis(basis_x_device, basis_x, "regional field drive basis x") ||
        !copy_basis(basis_y_device, basis_y, "regional field drive basis y") ||
        !copy_basis(basis_z_device, basis_z, "regional field drive basis z")) {
        cleanup();
        return false;
    }
    const cudaError_t params_error = cudaMemcpy(
        params_device, params.data(),
        params.size() * sizeof(RegionalFieldDriveParams),
        cudaMemcpyHostToDevice);
    if (params_error != cudaSuccess) {
        set_cuda_error(ctx, "regional field drive parameters", params_error);
        cleanup();
        return false;
    }
    const cudaError_t points_error = points_device != nullptr
        ? cudaMemcpy(
            points_device, piecewise_points.data(),
            piecewise_points.size() * sizeof(double),
            cudaMemcpyHostToDevice)
        : cudaSuccess;
    if (points_error != cudaSuccess) {
        set_cuda_error(ctx, "regional field drive piecewise points", points_error);
        cleanup();
        return false;
    }

    ctx.regional_field_drive_x = basis_x_device;
    ctx.regional_field_drive_y = basis_y_device;
    ctx.regional_field_drive_z = basis_z_device;
    ctx.regional_field_drive_params = params_device;
    ctx.regional_field_drive_points = points_device;
    ctx.regional_field_drive_count = drive_count;
    ctx.regional_field_drive_time_dependent = std::any_of(
        params.begin(), params.end(), [&](const RegionalFieldDriveParams &drive) {
            if (drive.waveform == FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER) {
                return static_cast<bool>(
                    host_reads_t[static_cast<size_t>(drive.host_multiplier_slot)]);
            }
            return drive.waveform != FULLMAG_FDM_REGIONAL_FIELD_DRIVE_CONSTANT;
        });
    ctx.regional_field_drive_has_discontinuity = std::any_of(
        params.begin(), params.end(), [&](const RegionalFieldDriveParams &drive) {
            return drive.waveform == FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE ||
                drive.waveform == FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER;
        });
    ctx.regional_field_drive_point_count = static_cast<uint64_t>(piecewise_points.size() / 2u);
    // Resolve once during binding. No extra drive scan or device transfer
    // is required to select the exact endpoint of a clipped interval.
    auto &edges = ctx.regional_pulse_edges_s;
    edges.clear();
    for (const auto &drive : params) {
        if (drive.waveform != FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE) continue;
        edges.push_back(drive.t_on_s + drive.time_offset_s);
        edges.push_back(drive.t_off_s + drive.time_offset_s);
    }
    std::sort(edges.begin(), edges.end());
    ctx.regional_field_drive_params_host = std::move(params);
    ctx.regional_field_drive_points_host = std::move(piecewise_points);
    ctx.regional_field_drive_host_programs = std::move(host_programs);
    ctx.regional_field_drive_host_time_offsets = std::move(host_time_offsets);
    return true;
}

bool context_upload_regional_field_drives(
    Context &ctx,
    const fullmag_fdm_regional_field_drive_desc_v2 *drives,
    uint32_t drive_count)
{
    if (drive_count != 0 && drives == nullptr) {
        ctx.last_error = "regional field drives require a non-null descriptor array";
        return false;
    }
    std::vector<fullmag_fdm_regional_field_drive_desc_v3> upgraded;
    upgraded.reserve(drive_count);
    for (uint32_t index = 0; index < drive_count; ++index) {
        const auto &entry = drives[index];
        if (entry.drive.abi_version != FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V2 ||
            entry.drive.struct_size < sizeof(fullmag_fdm_regional_field_drive_desc_v2)) {
            ctx.last_error = "regional field drive descriptor ABI mismatch";
            return false;
        }
        if (entry.drive.waveform == FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER) {
            ctx.last_error = "host-multiplier regional field drives need descriptor v3";
            return false;
        }
        fullmag_fdm_regional_field_drive_desc_v3 extended{};
        extended.drive = entry;
        extended.drive.drive.abi_version = FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3;
        extended.drive.drive.struct_size = sizeof(extended);
        upgraded.push_back(extended);
    }
    return context_upload_regional_field_drives(ctx, upgraded.data(), drive_count);
}

static double regional_field_drive_host_stable_sinc(double x) {
    const double ax = std::fabs(x);
    if (ax <= 1.0e-4) {
        const double x2 = x * x;
        return 1.0 - x2 / 6.0 + x2 * x2 / 120.0;
    }
    return std::sin(x) / x;
}

static double evaluate_regional_field_drive_host_multiplier(
    const RegionalFieldDriveParams &params,
    const std::vector<double> &piecewise_points,
    const RegionalFieldDriveHostMultipliers &host,
    double evaluation_time_s)
{
    constexpr double two_pi = 6.283185307179586476925286766559;
    const double time_s = evaluation_time_s - params.time_offset_s;
    switch (params.waveform) {
    case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_CONSTANT:
        return 1.0;
    case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINUSOIDAL:
        return params.offset + std::sin(
            two_pi * params.frequency_hz * time_s + params.phase_rad);
    case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE:
        if (host.pulse_left_limit) {
            return time_s > params.t_on_s && time_s <= params.t_off_s ? 1.0 : 0.0;
        }
        return time_s >= params.t_on_s && time_s < params.t_off_s ? 1.0 : 0.0;
    case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR: {
        if (piecewise_points.empty() || params.point_count == 0) return 0.0;
        const uint64_t first = 2u * params.point_offset;
        const uint64_t last = first + 2u * (params.point_count - 1u);
        if (last + 1u >= piecewise_points.size()) return 0.0;
        if (time_s <= piecewise_points[first]) return piecewise_points[first + 1u];
        if (time_s >= piecewise_points[last]) return piecewise_points[last + 1u];
        uint64_t lo = 0;
        uint64_t hi = params.point_count - 1u;
        while (lo + 1u < hi) {
            const uint64_t mid = lo + (hi - lo) / 2u;
            if (piecewise_points[first + 2u * mid] <= time_s) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        const uint64_t lower = first + 2u * lo;
        const uint64_t upper = first + 2u * hi;
        const double u = (time_s - piecewise_points[lower]) /
            (piecewise_points[upper] - piecewise_points[lower]);
        return piecewise_points[lower + 1u] + u *
            (piecewise_points[upper + 1u] - piecewise_points[lower + 1u]);
    }
    case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINC_PULSE:
        return params.amplitude * regional_field_drive_host_stable_sinc(
            two_pi * params.cutoff_hz * (time_s - params.t0_s));
    case FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER:
        return host.value[params.host_multiplier_slot];
    default:
        return 0.0;
    }
}

RegionalFieldDriveHostMultipliers context_regional_field_drive_host_multipliers(
    Context &ctx,
    double evaluation_time_s)
{
    RegionalFieldDriveHostMultipliers host;
    host.pulse_left_limit = ctx.regional_pulse_left_limit ? 1u : 0u;
    const size_t count = ctx.regional_field_drive_host_programs.size();
    for (size_t slot = 0; slot < count; ++slot) {
        const auto &program = ctx.regional_field_drive_host_programs[slot];
        const double local_time_s =
            evaluation_time_s - ctx.regional_field_drive_host_time_offsets[slot];
        const double value = fullmag_time_expression_eval(
            program.data(), static_cast<uint64_t>(program.size()), local_time_s);
        if (!std::isfinite(value)) {
            if (ctx.last_error.empty()) {
                char message[256];
                std::snprintf(
                    message, sizeof(message),
                    "mask_expression_non_finite: host-multiplier drive slot %zu at local time %.17g s gives %g",
                    slot, local_time_s, value);
                ctx.last_error = message;
            }
            continue;
        }
        host.value[slot] = value;
    }
    const uint32_t drive_count = static_cast<uint32_t>(
        std::min<size_t>(
            ctx.regional_field_drive_params_host.size(),
            kMaxPrecomputedRegionalDriveMultipliers));
    for (uint32_t drive = 0; drive < drive_count; ++drive) {
        host.precomputed[drive] = evaluate_regional_field_drive_host_multiplier(
            ctx.regional_field_drive_params_host[drive],
            ctx.regional_field_drive_points_host,
            host,
            evaluation_time_s);
    }
    host.precomputed_count = drive_count;
    return host;
}

bool context_upload_regional_field_drives(
    Context &ctx,
    const fullmag_fdm_regional_field_drive_desc_v1 *drives,
    uint32_t drive_count)
{
    if (drive_count != 0 && drives == nullptr) {
        ctx.last_error = "regional field drives require a non-null descriptor array";
        return false;
    }
    std::vector<fullmag_fdm_regional_field_drive_desc_v2> upgraded;
    upgraded.reserve(drive_count);
    for (uint32_t index = 0; index < drive_count; ++index) {
        const auto &legacy = drives[index];
        if (legacy.abi_version != FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V1 ||
            legacy.struct_size < sizeof(fullmag_fdm_regional_field_drive_desc_v1)) {
            ctx.last_error = "regional field drive descriptor ABI mismatch";
            return false;
        }
        fullmag_fdm_regional_field_drive_desc_v2 entry{};
        entry.drive = legacy;
        entry.drive.abi_version = FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V2;
        entry.drive.struct_size = sizeof(entry);
        entry.waveform_origin_time_s = legacy.stage_start_time_s;
        upgraded.push_back(entry);
    }
    return context_upload_regional_field_drives(ctx, upgraded.data(), drive_count);
}

template <typename HostScalar>
static bool context_upload_magnetization_impl(Context &ctx, const HostScalar *m_xyz, uint64_t len) {
    uint64_t n = ctx.cell_count;
    if (!m_xyz || len != n * 3) {
        ctx.last_error = "magnetization length mismatch";
        return false;
    }

    size_t bytes = n * scalar_size(ctx.precision);
    auto upload_component = [&](void *dst, const void *src, const char *label) -> bool {
        cudaError_t err = cudaMemcpy(dst, src, bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, label, err);
            return false;
        }
        return true;
    };

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        std::vector<double> hx(n), hy(n), hz(n);
        for (uint64_t i = 0; i < n; i++) {
            bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
            hx[i] = is_active ? static_cast<double>(m_xyz[3 * i + 0]) : 0.0;
            hy[i] = is_active ? static_cast<double>(m_xyz[3 * i + 1]) : 0.0;
            hz[i] = is_active ? static_cast<double>(m_xyz[3 * i + 2]) : 0.0;
        }
        const bool uploaded = upload_component(ctx.m.x, hx.data(), "cudaMemcpy(m.x)")
            && upload_component(ctx.m.y, hy.data(), "cudaMemcpy(m.y)")
            && upload_component(ctx.m.z, hz.data(), "cudaMemcpy(m.z)");
        if (uploaded) context_reset_integrator_history(ctx);
        return uploaded;
    }

    std::vector<float> hx(n), hy(n), hz(n);
    for (uint64_t i = 0; i < n; i++) {
        bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
        hx[i] = is_active ? static_cast<float>(m_xyz[3 * i + 0]) : 0.0f;
        hy[i] = is_active ? static_cast<float>(m_xyz[3 * i + 1]) : 0.0f;
        hz[i] = is_active ? static_cast<float>(m_xyz[3 * i + 2]) : 0.0f;
    }
    const bool uploaded = upload_component(ctx.m.x, hx.data(), "cudaMemcpy(m.x)")
        && upload_component(ctx.m.y, hy.data(), "cudaMemcpy(m.y)")
        && upload_component(ctx.m.z, hz.data(), "cudaMemcpy(m.z)");
    if (uploaded) context_reset_integrator_history(ctx);
    return uploaded;
}

bool context_upload_magnetization_f64(Context &ctx, const double *m_xyz, uint64_t len) {
    return context_upload_magnetization_impl(ctx, m_xyz, len);
}

bool context_upload_magnetization_f32(Context &ctx, const float *m_xyz, uint64_t len) {
    return context_upload_magnetization_impl(ctx, m_xyz, len);
}

template <typename HostScalar>
static bool context_upload_layer_magnetization_impl(
    Context &ctx,
    uint32_t layer_index,
    const HostScalar *m_xyz,
    uint64_t len)
{
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = "per-layer magnetization upload requires a staged v2 multilayer plan";
        return false;
    }
    if (layer_index >= ctx.multilayer_layers.size()) {
        ctx.last_error = "layer_index out of range";
        return false;
    }

    DeviceMultilayerLayer &layer = ctx.multilayer_layers[layer_index];
    if (!m_xyz || len != layer.cell_count * 3) {
        ctx.last_error = "layer magnetization length mismatch";
        return false;
    }

    const bool uploaded = upload_vector_field_aos_host(
        ctx,
        layer.m,
        m_xyz,
        layer.cell_count,
        "cudaMemcpy(multilayer_layer_m)");
    if (uploaded) {
        context_reset_integrator_history(ctx);
        context_invalidate_observables(ctx);
    }
    return uploaded;
}

bool context_upload_layer_magnetization_f64(
    Context &ctx,
    uint32_t layer_index,
    const double *m_xyz,
    uint64_t len)
{
    return context_upload_layer_magnetization_impl(ctx, layer_index, m_xyz, len);
}

bool context_upload_layer_magnetization_f32(
    Context &ctx,
    uint32_t layer_index,
    const float *m_xyz,
    uint64_t len)
{
    return context_upload_layer_magnetization_impl(ctx, layer_index, m_xyz, len);
}

// H_ext is the uniform input plus its optional spatial profile. Oersted and
// time-dependent drive fields are separate observables. Use the same device
// precision as H_eff and the idle RHS scratch of the non-stepping handle.
template <typename Scalar>
__global__ void static_probe_external_field_kernel(
    uint64_t count, const uint8_t *active, Scalar hx, Scalar hy, Scalar hz,
    DeviceVectorField profile, DeviceVectorField out)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= count) return;
    if (profile.x != nullptr) {
        hx += static_cast<const Scalar *>(profile.x)[i];
        hy += static_cast<const Scalar *>(profile.y)[i];
        hz += static_cast<const Scalar *>(profile.z)[i];
    }
    const bool magnetic = active == nullptr || active[i] != 0;
    static_cast<Scalar *>(out.x)[i] = magnetic ? hx : Scalar{};
    static_cast<Scalar *>(out.y)[i] = magnetic ? hy : Scalar{};
    static_cast<Scalar *>(out.z)[i] = magnetic ? hz : Scalar{};
}

template <typename Scalar>
static bool static_probe_external_field(Context &ctx) {
    const unsigned blocks = static_cast<unsigned>((ctx.cell_count + 255) / 256);
    static_probe_external_field_kernel<Scalar><<<blocks, 256>>>(
        ctx.cell_count, ctx.has_active_mask ? ctx.active_mask : nullptr,
        ctx.has_external_field ? static_cast<Scalar>(ctx.external_field[0]) : Scalar{},
        ctx.has_external_field ? static_cast<Scalar>(ctx.external_field[1]) : Scalar{},
        ctx.has_external_field ? static_cast<Scalar>(ctx.external_field[2]) : Scalar{},
        ctx.has_static_external_field_profile ? ctx.h_oe_static : DeviceVectorField{},
        ctx.k1);
    const cudaError_t err = cudaGetLastError();
    if (err == cudaSuccess) return true;
    set_cuda_error(ctx, "static_probe_external_field", err);
    return false;
}

template <typename HostScalar>
static bool context_download_field_impl(
    Context &ctx,
    fullmag_fdm_observable observable,
    HostScalar *out_xyz,
    uint64_t out_len)
{
    uint64_t n = ctx.cell_count;
    if (!out_xyz || out_len != n * 3) {
        return false;
    }

    if (observable == FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI &&
        ctx.has_rotated_interfacial_dmi) {
        const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_rotated_interfacial_dmi_field_fp64(ctx)
            : launch_rotated_interfacial_dmi_field_fp32(ctx);
        if (!ok) return false;
    }
    if (observable == FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI &&
        !ctx.has_rotated_interfacial_dmi) {
        std::fill(out_xyz, out_xyz + (n * 3u), static_cast<HostScalar>(0.0));
        return true;
    }

    uint64_t required_mask = 0;
    switch (observable) {
        case FULLMAG_FDM_OBSERVABLE_H_EX:
            required_mask = OBSERVABLE_ENDPOINT_H_EX; break;
        case FULLMAG_FDM_OBSERVABLE_H_DEMAG:
            required_mask = ctx.static_field_probe
                ? OBSERVABLE_ENDPOINT_H_DEMAG : OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ANI:
            required_mask = OBSERVABLE_ENDPOINT_H_ANI; break;
        case FULLMAG_FDM_OBSERVABLE_H_EFF:
            required_mask = ctx.static_field_probe
                ? OBSERVABLE_ENDPOINT_H_EFF : OBSERVABLE_ENDPOINT_H_EFF_VISUAL;
            break;
        default:
            break;
    }
    if (required_mask != 0 &&
        !context_ensure_observable_fields(ctx, required_mask)) return false;

    const DeviceVectorField *field;
    switch (observable) {
        case FULLMAG_FDM_OBSERVABLE_M: field = &ctx.m; break;
        case FULLMAG_FDM_OBSERVABLE_H_EX: field = &ctx.h_ex; break;
        case FULLMAG_FDM_OBSERVABLE_H_DEMAG:
            if (ctx.static_field_probe) {
                field = &ctx.h_demag;
                break;
            }
            if (ctx.h_demag_visual.x == nullptr || ctx.h_demag_visual.y == nullptr ||
                ctx.h_demag_visual.z == nullptr) {
                ctx.last_error = "demag_visual_buffer_unavailable";
                return false;
            }
            field = &ctx.h_demag_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ANI: field = &ctx.h_ani; break;
        case FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI:
            field = &ctx.h_rotated_dmi; break;
        case FULLMAG_FDM_OBSERVABLE_H_EFF:
            field = ctx.static_field_probe ? &ctx.work : &ctx.h_eff_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_OE: {
            if (ctx.has_static_external_field_profile) {
                std::fill(out_xyz, out_xyz + (n * 3u), static_cast<HostScalar>(0.0));
                return true;
            }
            const double scale = oersted_field_scale(ctx, ctx.current_time);
            std::fill(out_xyz, out_xyz + (n * 3u), static_cast<HostScalar>(0.0));
            if (!ctx.has_oersted_field || scale == 0.0) {
                return true;
            }
            if (ctx.h_oe_static_host_valid) {
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE &&
                    ctx.h_oe_static_host_f64_x.size() == n) {
                    for (uint64_t i = 0; i < n; ++i) {
                        const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                        if (!is_active) continue;
                        out_xyz[3 * i + 0] = static_cast<HostScalar>(scale * ctx.h_oe_static_host_f64_x[i]);
                        out_xyz[3 * i + 1] = static_cast<HostScalar>(scale * ctx.h_oe_static_host_f64_y[i]);
                        out_xyz[3 * i + 2] = static_cast<HostScalar>(scale * ctx.h_oe_static_host_f64_z[i]);
                    }
                    return true;
                }
                if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE &&
                    ctx.h_oe_static_host_f32_x.size() == n) {
                    for (uint64_t i = 0; i < n; ++i) {
                        const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                        if (!is_active) continue;
                        out_xyz[3 * i + 0] = static_cast<HostScalar>(scale * static_cast<double>(ctx.h_oe_static_host_f32_x[i]));
                        out_xyz[3 * i + 1] = static_cast<HostScalar>(scale * static_cast<double>(ctx.h_oe_static_host_f32_y[i]));
                        out_xyz[3 * i + 2] = static_cast<HostScalar>(scale * static_cast<double>(ctx.h_oe_static_host_f32_z[i]));
                    }
                    return true;
                }
            }
            const DeviceVectorField *oe_field = &ctx.h_oe_static;
            if (oe_field->x == nullptr || oe_field->y == nullptr || oe_field->z == nullptr) {
                return true;
            }
            auto copy_components = [&](auto tag) -> bool {
                using DeviceScalar = decltype(tag);
                std::vector<DeviceScalar> hx(n), hy(n), hz(n);
                size_t bytes = n * sizeof(DeviceScalar);
                cudaError_t err = cudaMemcpy(hx.data(), oe_field->x, bytes, cudaMemcpyDeviceToHost);
                if (err != cudaSuccess) {
                    set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(h_oe.x)", err);
                    return false;
                }
                err = cudaMemcpy(hy.data(), oe_field->y, bytes, cudaMemcpyDeviceToHost);
                if (err != cudaSuccess) {
                    set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(h_oe.y)", err);
                    return false;
                }
                err = cudaMemcpy(hz.data(), oe_field->z, bytes, cudaMemcpyDeviceToHost);
                if (err != cudaSuccess) {
                    set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(h_oe.z)", err);
                    return false;
                }
                for (uint64_t i = 0; i < n; i++) {
                    const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                    if (!is_active) {
                        continue;
                    }
                    out_xyz[3 * i + 0] = static_cast<HostScalar>(scale * static_cast<double>(hx[i]));
                    out_xyz[3 * i + 1] = static_cast<HostScalar>(scale * static_cast<double>(hy[i]));
                    out_xyz[3 * i + 2] = static_cast<HostScalar>(scale * static_cast<double>(hz[i]));
                }
                return true;
            };
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                return copy_components(double{0.0});
            }
            return copy_components(float{0.0f});
        }
        case FULLMAG_FDM_OBSERVABLE_H_EXT: {
            if (ctx.static_field_probe) {
                const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
                    ? static_probe_external_field<double>(ctx)
                    : static_probe_external_field<float>(ctx);
                if (!ok) return false;
                field = &ctx.k1;
                break;
            }
            if (ctx.has_static_external_field_profile) {
                if (ctx.h_oe_static_host_valid) {
                    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE &&
                        ctx.h_oe_static_host_f64_x.size() == n) {
                        for (uint64_t i = 0; i < n; ++i) {
                            const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                            out_xyz[3u * i + 0] = is_active
                                ? static_cast<HostScalar>(ctx.external_field[0] + ctx.h_oe_static_host_f64_x[i])
                                : static_cast<HostScalar>(0.0);
                            out_xyz[3u * i + 1] = is_active
                                ? static_cast<HostScalar>(ctx.external_field[1] + ctx.h_oe_static_host_f64_y[i])
                                : static_cast<HostScalar>(0.0);
                            out_xyz[3u * i + 2] = is_active
                                ? static_cast<HostScalar>(ctx.external_field[2] + ctx.h_oe_static_host_f64_z[i])
                                : static_cast<HostScalar>(0.0);
                        }
                        return true;
                    }
                    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE &&
                        ctx.h_oe_static_host_f32_x.size() == n) {
                        for (uint64_t i = 0; i < n; ++i) {
                            const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                            out_xyz[3u * i + 0] = is_active
                                ? static_cast<HostScalar>(ctx.external_field[0] + static_cast<double>(ctx.h_oe_static_host_f32_x[i]))
                                : static_cast<HostScalar>(0.0);
                            out_xyz[3u * i + 1] = is_active
                                ? static_cast<HostScalar>(ctx.external_field[1] + static_cast<double>(ctx.h_oe_static_host_f32_y[i]))
                                : static_cast<HostScalar>(0.0);
                            out_xyz[3u * i + 2] = is_active
                                ? static_cast<HostScalar>(ctx.external_field[2] + static_cast<double>(ctx.h_oe_static_host_f32_z[i]))
                                : static_cast<HostScalar>(0.0);
                        }
                        return true;
                    }
                }
                const DeviceVectorField *profile = &ctx.h_oe_static;
                auto copy_profile = [&](auto tag) -> bool {
                    using DeviceScalar = decltype(tag);
                    std::vector<DeviceScalar> hx(n), hy(n), hz(n);
                    size_t bytes = n * sizeof(DeviceScalar);
                    cudaError_t err = cudaMemcpy(hx.data(), profile->x, bytes, cudaMemcpyDeviceToHost);
                    if (err != cudaSuccess) { set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(h_ext_profile.x)", err); return false; }
                    err = cudaMemcpy(hy.data(), profile->y, bytes, cudaMemcpyDeviceToHost);
                    if (err != cudaSuccess) { set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(h_ext_profile.y)", err); return false; }
                    err = cudaMemcpy(hz.data(), profile->z, bytes, cudaMemcpyDeviceToHost);
                    if (err != cudaSuccess) { set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(h_ext_profile.z)", err); return false; }
                    for (uint64_t i = 0; i < n; ++i) {
                        const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                        out_xyz[3u * i + 0] = is_active
                            ? static_cast<HostScalar>(ctx.external_field[0] + static_cast<double>(hx[i]))
                            : static_cast<HostScalar>(0.0);
                        out_xyz[3u * i + 1] = is_active
                            ? static_cast<HostScalar>(ctx.external_field[1] + static_cast<double>(hy[i]))
                            : static_cast<HostScalar>(0.0);
                        out_xyz[3u * i + 2] = is_active
                            ? static_cast<HostScalar>(ctx.external_field[2] + static_cast<double>(hz[i]))
                            : static_cast<HostScalar>(0.0);
                    }
                    return true;
                };
                return ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
                    ? copy_profile(double{0.0})
                    : copy_profile(float{0.0f});
            }
            for (uint64_t i = 0; i < n; i++) {
                bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                out_xyz[3 * i + 0] = (ctx.has_external_field && is_active)
                    ? static_cast<HostScalar>(ctx.external_field[0])
                    : static_cast<HostScalar>(0.0);
                out_xyz[3 * i + 1] = (ctx.has_external_field && is_active)
                    ? static_cast<HostScalar>(ctx.external_field[1])
                    : static_cast<HostScalar>(0.0);
                out_xyz[3 * i + 2] = (ctx.has_external_field && is_active)
                    ? static_cast<HostScalar>(ctx.external_field[2])
                    : static_cast<HostScalar>(0.0);
            }
            return true;
        }
        default:
            return false;
    }

    auto copy_components = [&](auto tag) -> bool {
        using DeviceScalar = decltype(tag);
        std::vector<DeviceScalar> hx(n), hy(n), hz(n);
        size_t bytes = n * sizeof(DeviceScalar);
        cudaError_t err = cudaMemcpy(hx.data(), field->x, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(field.x)", err);
            return false;
        }
        err = cudaMemcpy(hy.data(), field->y, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(field.y)", err);
            return false;
        }
        err = cudaMemcpy(hz.data(), field->z, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(const_cast<Context &>(ctx), "cudaMemcpy(field.z)", err);
            return false;
        }
        for (uint64_t i = 0; i < n; i++) {
            out_xyz[3 * i + 0] = static_cast<HostScalar>(hx[i]);
            out_xyz[3 * i + 1] = static_cast<HostScalar>(hy[i]);
            out_xyz[3 * i + 2] = static_cast<HostScalar>(hz[i]);
        }
        return true;
    };

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        return copy_components(double{});
    }
    return copy_components(float{});
}

bool context_download_field_f64(
    Context &ctx,
    fullmag_fdm_observable observable,
    double *out_xyz,
    uint64_t out_len)
{
    return context_download_field_impl(ctx, observable, out_xyz, out_len);
}

bool context_download_field_f32(
    Context &ctx,
    fullmag_fdm_observable observable,
    float *out_xyz,
    uint64_t out_len)
{
    return context_download_field_impl(ctx, observable, out_xyz, out_len);
}

static bool is_energy_density_observable(fullmag_fdm_observable observable) {
    return (observable >= FULLMAG_FDM_OBSERVABLE_EDEN_EX &&
            observable <= FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL) ||
        observable == FULLMAG_FDM_OBSERVABLE_EDEN_ROTATED_DMI;
}

template <typename HostScalar>
static bool context_download_scalar_impl(
    Context &ctx,
    fullmag_fdm_observable observable,
    HostScalar *out_values,
    uint64_t out_len)
{
    if (!out_values || out_len != ctx.cell_count) {
        ctx.last_error = "scalar_out_len_mismatch";
        return false;
    }
    if (!is_energy_density_observable(observable)) {
        ctx.last_error = "unsupported scalar observable";
        return false;
    }
    if (!context_refresh_energy_density_observable(ctx, observable)) {
        return false;
    }

    const size_t bytes = ctx.cell_count * scalar_size(ctx.precision);
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        std::vector<double> values(ctx.cell_count);
        cudaError_t err = cudaMemcpy(
            values.data(), ctx.energy_density, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemcpy(energy_density)", err);
            return false;
        }
        for (uint64_t index = 0; index < ctx.cell_count; ++index) {
            out_values[index] = static_cast<HostScalar>(values[index]);
        }
    } else {
        std::vector<float> values(ctx.cell_count);
        cudaError_t err = cudaMemcpy(
            values.data(), ctx.energy_density, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemcpy(energy_density)", err);
            return false;
        }
        for (uint64_t index = 0; index < ctx.cell_count; ++index) {
            out_values[index] = static_cast<HostScalar>(values[index]);
        }
    }
    return true;
}

bool context_download_scalar_f64(
    Context &ctx,
    fullmag_fdm_observable observable,
    double *out_values,
    uint64_t out_len)
{
    return context_download_scalar_impl(ctx, observable, out_values, out_len);
}

bool context_download_scalar_f32(
    Context &ctx,
    fullmag_fdm_observable observable,
    float *out_values,
    uint64_t out_len)
{
    return context_download_scalar_impl(ctx, observable, out_values, out_len);
}

static bool context_refresh_multilayer_exchange_observable(Context &ctx)
{
    if (!ctx.enable_exchange) {
        return true;
    }
    ctx.last_error.clear();
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        launch_multilayer_exchange_field_fp64(ctx);
    } else {
        launch_multilayer_exchange_field_fp32(ctx);
    }
    return ctx.last_error.empty();
}

template <typename HostScalar>
static bool context_download_layer_field_impl(
    Context &ctx,
    uint32_t layer_index,
    fullmag_fdm_observable observable,
    HostScalar *out_xyz,
    uint64_t out_len)
{
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = "per-layer field copy requires a staged v2 multilayer plan";
        return false;
    }
    if (layer_index >= ctx.multilayer_layers.size()) {
        ctx.last_error = "layer_index out of range";
        return false;
    }

    const DeviceMultilayerLayer &layer = ctx.multilayer_layers[layer_index];
    if (!out_xyz || out_len != layer.cell_count * 3) {
        ctx.last_error = "layer out_len mismatch";
        return false;
    }

    if (observable == FULLMAG_FDM_OBSERVABLE_H_EX
        && !context_refresh_multilayer_exchange_observable(ctx))
    {
        return false;
    }
    if (observable == FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI &&
        !ctx.has_rotated_interfacial_dmi) {
        std::fill(out_xyz, out_xyz + (layer.cell_count * 3u), static_cast<HostScalar>(0.0));
        return true;
    }
    if (observable == FULLMAG_FDM_OBSERVABLE_H_DMI ||
        observable == FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI) {
        const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_dmi_field_fp64(ctx)
            : launch_multilayer_dmi_field_fp32(ctx);
        if (!ok) {
            return false;
        }
    }
    if (observable == FULLMAG_FDM_OBSERVABLE_H_ANI) {
        const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_anisotropy_field_fp64(ctx)
            : launch_multilayer_anisotropy_field_fp32(ctx);
        if (!ok) {
            return false;
        }
    }
    if (observable == FULLMAG_FDM_OBSERVABLE_H_OE) {
        if (ctx.mtj_oersted == nullptr || layer.h_oersted.x == nullptr ||
            layer.h_oersted.y == nullptr || layer.h_oersted.z == nullptr) {
            std::fill(out_xyz, out_xyz + (layer.cell_count * 3u), static_cast<HostScalar>(0.0));
            return true;
        }
        if (ctx.step_count == 0 && ctx.mtj_transport != nullptr &&
            ctx.mtj_circuit != nullptr && ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
            if (!launch_multilayer_mtj_stage_eval_fp64(ctx, ctx.current_time, 0.0, 0u) ||
                !launch_multilayer_oersted_fp64(ctx)) {
                return false;
            }
        }
    }
    if (observable == FULLMAG_FDM_OBSERVABLE_H_EFF) {
        if (!context_refresh_multilayer_exchange_observable(ctx)) {
            return false;
        }
        const bool dmi_ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_dmi_field_fp64(ctx)
            : launch_multilayer_dmi_field_fp32(ctx);
        if (!dmi_ok) {
            return false;
        }
        const bool anisotropy_ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_anisotropy_field_fp64(ctx)
            : launch_multilayer_anisotropy_field_fp32(ctx);
        if (!anisotropy_ok) {
            return false;
        }
        if (ctx.mtj_transport != nullptr && ctx.mtj_circuit != nullptr &&
            ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE && ctx.step_count == 0) {
            if (!launch_multilayer_mtj_stage_eval_fp64(ctx, ctx.current_time, 0.0, 0u)) {
                return false;
            }
            if (ctx.mtj_oersted != nullptr && !launch_multilayer_oersted_fp64(ctx)) {
                return false;
            }
        }
        if (ctx.has_multilayer_mtj) {
            const bool mtj_ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
                ? launch_multilayer_mtj_field_fp64(ctx)
                : launch_multilayer_mtj_field_fp32(ctx);
            if (!mtj_ok) {
                return false;
            }
        }
        const bool effective_ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_effective_field_fp64(ctx)
            : launch_multilayer_effective_field_fp32(ctx);
        if (!effective_ok) {
            return false;
        }
    }

    if (observable == FULLMAG_FDM_OBSERVABLE_H_EXT) {
        const uint64_t n = layer.cell_count;
        std::vector<uint8_t> active_mask;
        if (layer.has_active_mask) {
            active_mask.resize(n);
            cudaError_t err = cudaMemcpy(
                active_mask.data(),
                layer.active_mask,
                static_cast<size_t>(n) * sizeof(uint8_t),
                cudaMemcpyDeviceToHost);
            if (err != cudaSuccess) {
                set_cuda_error(ctx, "cudaMemcpy(multilayer_layer_h_ext_active_mask)", err);
                return false;
            }
        }
        for (uint64_t i = 0; i < n; ++i) {
            const bool is_active = !layer.has_active_mask || active_mask[i] != 0;
            out_xyz[i * 3 + 0] = (ctx.has_external_field && is_active)
                ? static_cast<HostScalar>(ctx.external_field[0])
                : HostScalar{};
            out_xyz[i * 3 + 1] = (ctx.has_external_field && is_active)
                ? static_cast<HostScalar>(ctx.external_field[1])
                : HostScalar{};
            out_xyz[i * 3 + 2] = (ctx.has_external_field && is_active)
                ? static_cast<HostScalar>(ctx.external_field[2])
                : HostScalar{};
        }
        return true;
    }

    const DeviceVectorField *field = nullptr;
    switch (observable) {
        case FULLMAG_FDM_OBSERVABLE_M:
            field = &layer.m;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EX:
            field = &layer.h_ex;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_DEMAG:
            field = &layer.h_demag;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_DMI:
            field = &layer.h_dmi;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI:
            field = &layer.h_rotated_dmi;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ANI:
            field = &layer.h_ani;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_OE:
            field = &layer.h_oersted;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EFF:
            field = &layer.tmp;
            break;
        default:
            ctx.last_error = "unsupported multilayer layer observable";
            return false;
    }

    auto copy_components = [&](auto tag) -> bool {
        using DeviceScalar = decltype(tag);
        const uint64_t n = layer.cell_count;
        std::vector<DeviceScalar> hx(n), hy(n), hz(n);
        const size_t bytes = static_cast<size_t>(n) * sizeof(DeviceScalar);
        cudaError_t err = cudaMemcpy(hx.data(), field->x, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemcpy(multilayer_layer_field.x)", err);
            return false;
        }
        err = cudaMemcpy(hy.data(), field->y, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemcpy(multilayer_layer_field.y)", err);
            return false;
        }
        err = cudaMemcpy(hz.data(), field->z, bytes, cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMemcpy(multilayer_layer_field.z)", err);
            return false;
        }
        for (uint64_t i = 0; i < n; ++i) {
            out_xyz[i * 3 + 0] = static_cast<HostScalar>(hx[i]);
            out_xyz[i * 3 + 1] = static_cast<HostScalar>(hy[i]);
            out_xyz[i * 3 + 2] = static_cast<HostScalar>(hz[i]);
        }
        return true;
    };

    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        return copy_components(double{});
    }
    return copy_components(float{});
}

bool context_download_layer_field_f64(
    Context &ctx,
    uint32_t layer_index,
    fullmag_fdm_observable observable,
    double *out_xyz,
    uint64_t out_len)
{
    return context_download_layer_field_impl(ctx, layer_index, observable, out_xyz, out_len);
}

bool context_download_layer_field_f32(
    Context &ctx,
    uint32_t layer_index,
    fullmag_fdm_observable observable,
    float *out_xyz,
    uint64_t out_len)
{
    return context_download_layer_field_impl(ctx, layer_index, observable, out_xyz, out_len);
}

template <typename HostScalar>
static bool context_download_field_preview_impl(
    Context &ctx,
    fullmag_fdm_observable observable,
    uint32_t preview_nx,
    uint32_t preview_ny,
    uint32_t preview_nz,
    uint32_t z_origin,
    uint32_t z_stride,
    HostScalar *out_xyz,
    uint64_t out_len)
{
    if (!out_xyz || preview_nx == 0 || preview_ny == 0 || preview_nz == 0 || z_stride == 0) {
        return false;
    }

    if (observable == FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI &&
        ctx.has_rotated_interfacial_dmi) {
        const bool ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_rotated_interfacial_dmi_field_fp64(ctx)
            : launch_rotated_interfacial_dmi_field_fp32(ctx);
        if (!ok) return false;
    }

    uint64_t preview_count = static_cast<uint64_t>(preview_nx) * preview_ny * preview_nz;
    if (out_len != preview_count * 3 || z_origin >= ctx.nz) {
        return false;
    }
    if (observable == FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI &&
        !ctx.has_rotated_interfacial_dmi) {
        std::fill(
            out_xyz,
            out_xyz + (preview_count * 3u),
            static_cast<HostScalar>(0.0));
        return true;
    }

    if (preview_nx == ctx.nx && preview_ny == ctx.ny && preview_nz == ctx.nz
        && z_origin == 0 && z_stride == 1)
    {
        return context_download_field_impl(ctx, observable, out_xyz, out_len);
    }

    uint64_t required_mask = 0;
    switch (observable) {
        case FULLMAG_FDM_OBSERVABLE_H_EX:
            required_mask = OBSERVABLE_ENDPOINT_H_EX; break;
        case FULLMAG_FDM_OBSERVABLE_H_DEMAG:
            required_mask = OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL; break;
        case FULLMAG_FDM_OBSERVABLE_H_ANI:
            required_mask = OBSERVABLE_ENDPOINT_H_ANI; break;
        case FULLMAG_FDM_OBSERVABLE_H_EFF:
            required_mask = OBSERVABLE_ENDPOINT_H_EFF_VISUAL; break;
        default:
            break;
    }
    if (required_mask != 0 &&
        !context_ensure_observable_fields(ctx, required_mask)) return false;

    const DeviceVectorField *field = nullptr;
    switch (observable) {
        case FULLMAG_FDM_OBSERVABLE_M:
            field = &ctx.m;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EX:
            field = &ctx.h_ex;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_DEMAG:
            if (ctx.h_demag_visual.x == nullptr || ctx.h_demag_visual.y == nullptr ||
                ctx.h_demag_visual.z == nullptr) {
                ctx.last_error = "demag_visual_buffer_unavailable";
                return false;
            }
            field = &ctx.h_demag_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ANI:
            field = &ctx.h_ani;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI:
            field = &ctx.h_rotated_dmi;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EFF:
            field = &ctx.h_eff_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_OE:
            if (!ctx.has_oersted_field) {
                for (uint64_t i = 0; i < preview_count * 3u; ++i) {
                    out_xyz[i] = static_cast<HostScalar>(0.0);
                }
                return true;
            }
            field = &ctx.h_oe_static;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EXT: {
            if (ctx.has_static_external_field_profile) {
                const DeviceVectorField *profile = &ctx.h_oe_static;
                auto copy_profile_preview = [&](auto tag) -> bool {
                    using DeviceScalar = decltype(tag);
                    const DeviceScalar *hx_ptr = nullptr;
                    const DeviceScalar *hy_ptr = nullptr;
                    const DeviceScalar *hz_ptr = nullptr;
                    std::vector<DeviceScalar> hx, hy, hz;
                    if constexpr (std::is_same_v<DeviceScalar, double>) {
                        if (ctx.h_oe_static_host_valid &&
                            ctx.h_oe_static_host_f64_x.size() == ctx.cell_count) {
                            hx_ptr = ctx.h_oe_static_host_f64_x.data();
                            hy_ptr = ctx.h_oe_static_host_f64_y.data();
                            hz_ptr = ctx.h_oe_static_host_f64_z.data();
                        }
                    } else {
                        if (ctx.h_oe_static_host_valid &&
                            ctx.h_oe_static_host_f32_x.size() == ctx.cell_count) {
                            hx_ptr = ctx.h_oe_static_host_f32_x.data();
                            hy_ptr = ctx.h_oe_static_host_f32_y.data();
                            hz_ptr = ctx.h_oe_static_host_f32_z.data();
                        }
                    }
                    if (hx_ptr == nullptr) {
                        hx.resize(ctx.cell_count);
                        hy.resize(ctx.cell_count);
                        hz.resize(ctx.cell_count);
                        size_t bytes = ctx.cell_count * sizeof(DeviceScalar);
                        cudaError_t err = cudaMemcpy(hx.data(), profile->x, bytes, cudaMemcpyDeviceToHost);
                        if (err != cudaSuccess) {
                            set_cuda_error(ctx, "cudaMemcpy(h_ext_profile_preview.x)", err);
                            return false;
                        }
                        err = cudaMemcpy(hy.data(), profile->y, bytes, cudaMemcpyDeviceToHost);
                        if (err != cudaSuccess) {
                            set_cuda_error(ctx, "cudaMemcpy(h_ext_profile_preview.y)", err);
                            return false;
                        }
                        err = cudaMemcpy(hz.data(), profile->z, bytes, cudaMemcpyDeviceToHost);
                        if (err != cudaSuccess) {
                            set_cuda_error(ctx, "cudaMemcpy(h_ext_profile_preview.z)", err);
                            return false;
                        }
                        hx_ptr = hx.data();
                        hy_ptr = hy.data();
                        hz_ptr = hz.data();
                    }
                    for (uint32_t pz = 0; pz < preview_nz; ++pz) {
                        uint32_t z_start = z_origin + pz * z_stride;
                        if (z_start >= ctx.nz) z_start = ctx.nz - 1;
                        uint32_t z_end = z_origin + (pz + 1) * z_stride;
                        if (z_end <= z_start) z_end = z_start + 1;
                        if (z_end > ctx.nz) z_end = ctx.nz;
                        for (uint32_t py = 0; py < preview_ny; ++py) {
                            uint32_t y_start = static_cast<uint32_t>(
                                (static_cast<uint64_t>(py) * ctx.ny) / preview_ny);
                            uint32_t y_end = static_cast<uint32_t>(
                                (static_cast<uint64_t>(py + 1) * ctx.ny) / preview_ny);
                            if (y_end <= y_start) y_end = y_start + 1;
                            if (y_end > ctx.ny) y_end = ctx.ny;
                            for (uint32_t px = 0; px < preview_nx; ++px) {
                                uint32_t x_start = static_cast<uint32_t>(
                                    (static_cast<uint64_t>(px) * ctx.nx) / preview_nx);
                                uint32_t x_end = static_cast<uint32_t>(
                                    (static_cast<uint64_t>(px + 1) * ctx.nx) / preview_nx);
                                if (x_end <= x_start) x_end = x_start + 1;
                                if (x_end > ctx.nx) x_end = ctx.nx;

                                double profile_x = 0.0;
                                double profile_y = 0.0;
                                double profile_z = 0.0;
                                double active_count = 0.0;
                                double count = 0.0;
                                for (uint32_t z = z_start; z < z_end; ++z) {
                                    for (uint32_t y = y_start; y < y_end; ++y) {
                                        for (uint32_t x = x_start; x < x_end; ++x) {
                                            uint64_t index =
                                                (static_cast<uint64_t>(z) * ctx.ny + y) * ctx.nx + x;
                                            bool is_active =
                                                !ctx.has_active_mask || ctx.active_mask_host[index] != 0;
                                            if (is_active) {
                                                profile_x += static_cast<double>(hx_ptr[index]);
                                                profile_y += static_cast<double>(hy_ptr[index]);
                                                profile_z += static_cast<double>(hz_ptr[index]);
                                                active_count += 1.0;
                                            }
                                            count += 1.0;
                                        }
                                    }
                                }
                                uint64_t preview_index =
                                    (static_cast<uint64_t>(pz) * preview_ny + py) * preview_nx + px;
                                double active_scale = count > 0.0 ? active_count / count : 0.0;
                                out_xyz[preview_index * 3 + 0] = static_cast<HostScalar>(
                                    ctx.external_field[0] * active_scale + profile_x / (count > 0.0 ? count : 1.0));
                                out_xyz[preview_index * 3 + 1] = static_cast<HostScalar>(
                                    ctx.external_field[1] * active_scale + profile_y / (count > 0.0 ? count : 1.0));
                                out_xyz[preview_index * 3 + 2] = static_cast<HostScalar>(
                                    ctx.external_field[2] * active_scale + profile_z / (count > 0.0 ? count : 1.0));
                            }
                        }
                    }
                    return true;
                };
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                    return copy_profile_preview(double{0.0});
                }
                return copy_profile_preview(float{0.0f});
            }
            for (uint32_t pz = 0; pz < preview_nz; ++pz) {
                uint32_t z_start = z_origin + pz * z_stride;
                if (z_start >= ctx.nz) z_start = ctx.nz - 1;
                uint32_t z_end = z_origin + (pz + 1) * z_stride;
                if (z_end <= z_start) z_end = z_start + 1;
                if (z_end > ctx.nz) z_end = ctx.nz;
                for (uint32_t py = 0; py < preview_ny; ++py) {
                    uint32_t y_start = static_cast<uint32_t>(
                        (static_cast<uint64_t>(py) * ctx.ny) / preview_ny);
                    uint32_t y_end = static_cast<uint32_t>(
                        (static_cast<uint64_t>(py + 1) * ctx.ny) / preview_ny);
                    if (y_end <= y_start) y_end = y_start + 1;
                    if (y_end > ctx.ny) y_end = ctx.ny;
                    for (uint32_t px = 0; px < preview_nx; ++px) {
                        uint32_t x_start = static_cast<uint32_t>(
                            (static_cast<uint64_t>(px) * ctx.nx) / preview_nx);
                        uint32_t x_end = static_cast<uint32_t>(
                            (static_cast<uint64_t>(px + 1) * ctx.nx) / preview_nx);
                        if (x_end <= x_start) x_end = x_start + 1;
                        if (x_end > ctx.nx) x_end = ctx.nx;

                        double active_count = 0.0;
                        double count = 0.0;
                        for (uint32_t z = z_start; z < z_end; ++z) {
                            for (uint32_t y = y_start; y < y_end; ++y) {
                                for (uint32_t x = x_start; x < x_end; ++x) {
                                    uint64_t index =
                                        (static_cast<uint64_t>(z) * ctx.ny + y) * ctx.nx + x;
                                    bool is_active =
                                        !ctx.has_active_mask || ctx.active_mask_host[index] != 0;
                                    active_count += is_active ? 1.0 : 0.0;
                                    count += 1.0;
                                }
                            }
                        }

                        uint64_t preview_index =
                            (static_cast<uint64_t>(pz) * preview_ny + py) * preview_nx + px;
                        double scale =
                            (ctx.has_external_field && count > 0.0) ? (active_count / count) : 0.0;
                        out_xyz[preview_index * 3 + 0] =
                            static_cast<HostScalar>(ctx.external_field[0] * scale);
                        out_xyz[preview_index * 3 + 1] =
                            static_cast<HostScalar>(ctx.external_field[1] * scale);
                        out_xyz[preview_index * 3 + 2] =
                            static_cast<HostScalar>(ctx.external_field[2] * scale);
                    }
                }
            }
            return true;
        }
        default:
            return false;
    }

    if (!ensure_preview_download_scratch(ctx, preview_count * 3 * sizeof(HostScalar))) {
        return false;
    }
    auto *device_out = reinterpret_cast<HostScalar *>(ctx.preview_download_scratch);

    constexpr uint32_t threads_per_block = 256;
    uint32_t blocks =
        static_cast<uint32_t>((preview_count + threads_per_block - 1) / threads_per_block);
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        downsample_field_preview_kernel<double, HostScalar><<<blocks, threads_per_block>>>(
            reinterpret_cast<const double *>(field->x),
            reinterpret_cast<const double *>(field->y),
            reinterpret_cast<const double *>(field->z),
            ctx.nx,
            ctx.ny,
            ctx.nz,
            preview_nx,
            preview_ny,
            preview_nz,
            z_origin,
            z_stride,
            device_out);
    } else {
        downsample_field_preview_kernel<float, HostScalar><<<blocks, threads_per_block>>>(
            reinterpret_cast<const float *>(field->x),
            reinterpret_cast<const float *>(field->y),
            reinterpret_cast<const float *>(field->z),
            ctx.nx,
            ctx.ny,
            ctx.nz,
            preview_nx,
            preview_ny,
            preview_nz,
            z_origin,
            z_stride,
            device_out);
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "downsample_field_preview_kernel", err);
        return false;
    }
    err = cudaMemcpy(
        out_xyz,
        device_out,
        preview_count * 3 * sizeof(HostScalar),
        cudaMemcpyDeviceToHost);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaMemcpy(preview_out)", err);
        return false;
    }

    if (observable == FULLMAG_FDM_OBSERVABLE_H_OE) {
        const double scale = oersted_field_scale(ctx, ctx.current_time);
        for (uint64_t i = 0; i < preview_count * 3u; ++i) {
            out_xyz[i] = static_cast<HostScalar>(static_cast<double>(out_xyz[i]) * scale);
        }
    }

    return true;
}

bool context_download_field_preview_f64(
    Context &ctx,
    fullmag_fdm_observable observable,
    uint32_t preview_nx,
    uint32_t preview_ny,
    uint32_t preview_nz,
    uint32_t z_origin,
    uint32_t z_stride,
    double *out_xyz,
    uint64_t out_len)
{
    return context_download_field_preview_impl(
        ctx,
        observable,
        preview_nx,
        preview_ny,
        preview_nz,
        z_origin,
        z_stride,
        out_xyz,
        out_len);
}

bool context_download_field_preview_f32(
    Context &ctx,
    fullmag_fdm_observable observable,
    uint32_t preview_nx,
    uint32_t preview_ny,
    uint32_t preview_nz,
    uint32_t z_origin,
    uint32_t z_stride,
    float *out_xyz,
    uint64_t out_len)
{
    return context_download_field_preview_impl(
        ctx,
        observable,
        preview_nx,
        preview_ny,
        preview_nz,
        z_origin,
        z_stride,
        out_xyz,
        out_len);
}

AsyncFieldSnapshot *context_begin_async_field_snapshot(
    Context &ctx,
    fullmag_fdm_observable observable)
{
    ++ctx.endpoint_field_cache.field_snapshot_request_count;
    auto *snapshot = new (std::nothrow) AsyncFieldSnapshot();
    if (snapshot == nullptr) {
        ctx.last_error = "failed to allocate async field snapshot";
        return nullptr;
    }
    snapshot->precision = ctx.precision;
    snapshot->cell_count = ctx.cell_count;
    snapshot->telemetry_cache = &ctx.endpoint_field_cache;
    snapshot->telemetry_started_ns = steady_clock_now_ns();
    const bool scalar_observable = is_energy_density_observable(observable);
    snapshot->component_count = scalar_observable ? 1u : 3u;
    snapshot->host_soa_len_bytes =
        ctx.cell_count * snapshot->component_count * scalar_size(ctx.precision);

    std::size_t pool_slot = kFdmAsyncFieldSnapshotPoolCapacity;
    std::string pool_error;
    if (!acquire_async_field_snapshot_pool_slot(ctx, pool_slot, pool_error)) {
        ctx.last_error = pool_error;
        delete snapshot;
        return nullptr;
    }
    snapshot->pool = ctx.async_field_snapshot_pool;
    snapshot->pool_slot = pool_slot;
    const auto &slot = snapshot->pool->slots[pool_slot];
    snapshot->staging = slot.staging;
    snapshot->host_soa = slot.host_soa;
    snapshot->stream = slot.stream;
    snapshot->ready_event = slot.ready_event;
    snapshot->staging_done_event = slot.staging_done_event;
    snapshot->done_event = slot.done_event;

    auto fail = [&](const char *label, cudaError_t err) -> AsyncFieldSnapshot * {
        ctx.last_error = std::string(label) + ": " + cudaGetErrorString(err);
        destroy_async_snapshot_resources(*snapshot);
        delete snapshot;
        return nullptr;
    };

    auto fail_message = [&](const std::string &message) -> AsyncFieldSnapshot * {
        ctx.last_error = message;
        destroy_async_snapshot_resources(*snapshot);
        delete snapshot;
        return nullptr;
    };

    const size_t component_bytes = ctx.cell_count * scalar_size(ctx.precision);
    cudaError_t err = cudaSuccess;
    cudaStream_t io_stream = reinterpret_cast<cudaStream_t>(snapshot->stream);
    cudaEvent_t ready_event = reinterpret_cast<cudaEvent_t>(snapshot->ready_event);
    cudaEvent_t staging_done_event = reinterpret_cast<cudaEvent_t>(snapshot->staging_done_event);
    cudaEvent_t done_event = reinterpret_cast<cudaEvent_t>(snapshot->done_event);

    const DeviceVectorField *field = nullptr;
    if (scalar_observable) {
        if (!context_refresh_energy_density_observable(ctx, observable)) {
            return fail_message(
                ctx.last_error.empty() ? "failed to refresh scalar snapshot" : ctx.last_error);
        }
    } else switch (observable) {
        case FULLMAG_FDM_OBSERVABLE_M:
            field = &ctx.m;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EX:
            if (!context_ensure_observable_fields(
                    ctx, OBSERVABLE_ENDPOINT_H_EX)) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_ex snapshot"
                                           : ctx.last_error);
            }
            field = &ctx.h_ex;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_DEMAG:
            if (!context_ensure_observable_fields(
                    ctx, OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL)) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_demag snapshot"
                                           : ctx.last_error);
            }
            if (ctx.h_demag_visual.x == nullptr || ctx.h_demag_visual.y == nullptr ||
                ctx.h_demag_visual.z == nullptr) {
                return fail_message("demag_visual_buffer_unavailable");
            }
            field = &ctx.h_demag_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ANI:
            if (!context_ensure_observable_fields(
                    ctx, OBSERVABLE_ENDPOINT_H_ANI)) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_ani snapshot"
                                           : ctx.last_error);
            }
            field = &ctx.h_ani;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI:
            if (!ctx.has_rotated_interfacial_dmi) {
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                    std::fill(
                        reinterpret_cast<double *>(snapshot->host_soa),
                        reinterpret_cast<double *>(snapshot->host_soa)
                            + (ctx.cell_count * 3u),
                        0.0);
                } else {
                    std::fill(
                        reinterpret_cast<float *>(snapshot->host_soa),
                        reinterpret_cast<float *>(snapshot->host_soa)
                            + (ctx.cell_count * 3u),
                        0.0f);
                }
                snapshot->needs_wait = false;
                return snapshot;
            }
            if (!(ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
                    ? launch_rotated_interfacial_dmi_field_fp64(ctx)
                    : launch_rotated_interfacial_dmi_field_fp32(ctx))) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_rotated_dmi snapshot"
                                           : ctx.last_error);
            }
            field = &ctx.h_rotated_dmi;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EFF:
            if (!context_ensure_observable_fields(
                    ctx, OBSERVABLE_ENDPOINT_H_EFF_VISUAL)) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_eff snapshot" : ctx.last_error);
            }
            field = &ctx.h_eff_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_OE:
            if (ctx.has_static_external_field_profile || !ctx.has_oersted_field) {
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                    auto *host = reinterpret_cast<double *>(snapshot->host_soa);
                    std::fill(host, host + (ctx.cell_count * 3u), 0.0);
                } else {
                    auto *host = reinterpret_cast<float *>(snapshot->host_soa);
                    std::fill(host, host + (ctx.cell_count * 3u), 0.0f);
                }
                snapshot->needs_wait = false;
                return snapshot;
            }
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                auto *host = reinterpret_cast<double *>(snapshot->host_soa);
                const double scale = oersted_field_scale(ctx, ctx.current_time);
                if (scale == 0.0) {
                    std::fill(host, host + (ctx.cell_count * 3u), 0.0);
                    snapshot->needs_wait = false;
                    return snapshot;
                }
                if (ctx.h_oe_static_host_valid &&
                    ctx.h_oe_static_host_f64_x.size() == ctx.cell_count) {
                    for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                        const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                        host[i] = is_active ? ctx.h_oe_static_host_f64_x[i] * scale : 0.0;
                        host[ctx.cell_count + i] =
                            is_active ? ctx.h_oe_static_host_f64_y[i] * scale : 0.0;
                        host[(ctx.cell_count * 2u) + i] =
                            is_active ? ctx.h_oe_static_host_f64_z[i] * scale : 0.0;
                    }
                    snapshot->needs_wait = false;
                    return snapshot;
                }
                // Fallback if h_oe_static was populated directly on device: stream into
                // pinned host_soa asynchronously on io_stream without temporary vectors.
                err = cudaMemcpyAsync(host, ctx.h_oe_static.x, component_bytes,
                                      cudaMemcpyDeviceToHost, io_stream);
                if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_oe_x)", err);
                err = cudaMemcpyAsync(host + ctx.cell_count, ctx.h_oe_static.y, component_bytes,
                                      cudaMemcpyDeviceToHost, io_stream);
                if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_oe_y)", err);
                err = cudaMemcpyAsync(host + (ctx.cell_count * 2u), ctx.h_oe_static.z, component_bytes,
                                      cudaMemcpyDeviceToHost, io_stream);
                if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_oe_z)", err);
                err = cudaStreamSynchronize(io_stream);
                if (err != cudaSuccess) return fail("cudaStreamSynchronize(snapshot.h_oe)", err);
                for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                    const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                    host[i] = is_active ? host[i] * scale : 0.0;
                    host[ctx.cell_count + i] =
                        is_active ? host[ctx.cell_count + i] * scale : 0.0;
                    host[(ctx.cell_count * 2u) + i] =
                        is_active ? host[(ctx.cell_count * 2u) + i] * scale : 0.0;
                }
            } else {
                auto *host = reinterpret_cast<float *>(snapshot->host_soa);
                const float scale = static_cast<float>(oersted_field_scale(ctx, ctx.current_time));
                if (scale == 0.0f) {
                    std::fill(host, host + (ctx.cell_count * 3u), 0.0f);
                    snapshot->needs_wait = false;
                    return snapshot;
                }
                if (ctx.h_oe_static_host_valid &&
                    ctx.h_oe_static_host_f32_x.size() == ctx.cell_count) {
                    for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                        const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                        host[i] = is_active ? ctx.h_oe_static_host_f32_x[i] * scale : 0.0f;
                        host[ctx.cell_count + i] =
                            is_active ? ctx.h_oe_static_host_f32_y[i] * scale : 0.0f;
                        host[(ctx.cell_count * 2u) + i] =
                            is_active ? ctx.h_oe_static_host_f32_z[i] * scale : 0.0f;
                    }
                    snapshot->needs_wait = false;
                    return snapshot;
                }
                err = cudaMemcpyAsync(host, ctx.h_oe_static.x, component_bytes,
                                      cudaMemcpyDeviceToHost, io_stream);
                if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_oe_x)", err);
                err = cudaMemcpyAsync(host + ctx.cell_count, ctx.h_oe_static.y, component_bytes,
                                      cudaMemcpyDeviceToHost, io_stream);
                if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_oe_y)", err);
                err = cudaMemcpyAsync(host + (ctx.cell_count * 2u), ctx.h_oe_static.z, component_bytes,
                                      cudaMemcpyDeviceToHost, io_stream);
                if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_oe_z)", err);
                err = cudaStreamSynchronize(io_stream);
                if (err != cudaSuccess) return fail("cudaStreamSynchronize(snapshot.h_oe)", err);
                for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                    const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                    host[i] = is_active ? host[i] * scale : 0.0f;
                    host[ctx.cell_count + i] =
                        is_active ? host[ctx.cell_count + i] * scale : 0.0f;
                    host[(ctx.cell_count * 2u) + i] =
                        is_active ? host[(ctx.cell_count * 2u) + i] * scale : 0.0f;
                }
            }
            snapshot->needs_wait = false;
            return snapshot;
        case FULLMAG_FDM_OBSERVABLE_H_EXT:
            if (ctx.has_static_external_field_profile) {
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                    auto *host = reinterpret_cast<double *>(snapshot->host_soa);
                    if (ctx.h_oe_static_host_valid &&
                        ctx.h_oe_static_host_f64_x.size() == ctx.cell_count) {
                        for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                            const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                            host[i] = is_active ? ctx.external_field[0] + ctx.h_oe_static_host_f64_x[i] : 0.0;
                            host[ctx.cell_count + i] =
                                is_active ? ctx.external_field[1] + ctx.h_oe_static_host_f64_y[i] : 0.0;
                            host[(ctx.cell_count * 2u) + i] =
                                is_active ? ctx.external_field[2] + ctx.h_oe_static_host_f64_z[i] : 0.0;
                        }
                        snapshot->needs_wait = false;
                        return snapshot;
                    }
                    err = cudaMemcpyAsync(host, ctx.h_oe_static.x, component_bytes,
                                          cudaMemcpyDeviceToHost, io_stream);
                    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_ext_profile_x)", err);
                    err = cudaMemcpyAsync(host + ctx.cell_count, ctx.h_oe_static.y, component_bytes,
                                          cudaMemcpyDeviceToHost, io_stream);
                    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_ext_profile_y)", err);
                    err = cudaMemcpyAsync(host + (ctx.cell_count * 2u), ctx.h_oe_static.z, component_bytes,
                                          cudaMemcpyDeviceToHost, io_stream);
                    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_ext_profile_z)", err);
                    err = cudaStreamSynchronize(io_stream);
                    if (err != cudaSuccess) return fail("cudaStreamSynchronize(snapshot.h_ext_profile)", err);
                    for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                        const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                        host[i] = is_active ? ctx.external_field[0] + host[i] : 0.0;
                        host[ctx.cell_count + i] =
                            is_active ? ctx.external_field[1] + host[ctx.cell_count + i] : 0.0;
                        host[(ctx.cell_count * 2u) + i] =
                            is_active ? ctx.external_field[2] + host[(ctx.cell_count * 2u) + i] : 0.0;
                    }
                } else {
                    auto *host = reinterpret_cast<float *>(snapshot->host_soa);
                    if (ctx.h_oe_static_host_valid &&
                        ctx.h_oe_static_host_f32_x.size() == ctx.cell_count) {
                        for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                            const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                            host[i] = is_active
                                ? static_cast<float>(ctx.external_field[0]) + ctx.h_oe_static_host_f32_x[i]
                                : 0.0f;
                            host[ctx.cell_count + i] = is_active
                                ? static_cast<float>(ctx.external_field[1]) + ctx.h_oe_static_host_f32_y[i]
                                : 0.0f;
                            host[(ctx.cell_count * 2u) + i] = is_active
                                ? static_cast<float>(ctx.external_field[2]) + ctx.h_oe_static_host_f32_z[i]
                                : 0.0f;
                        }
                        snapshot->needs_wait = false;
                        return snapshot;
                    }
                    err = cudaMemcpyAsync(host, ctx.h_oe_static.x, component_bytes,
                                          cudaMemcpyDeviceToHost, io_stream);
                    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_ext_profile_x)", err);
                    err = cudaMemcpyAsync(host + ctx.cell_count, ctx.h_oe_static.y, component_bytes,
                                          cudaMemcpyDeviceToHost, io_stream);
                    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_ext_profile_y)", err);
                    err = cudaMemcpyAsync(host + (ctx.cell_count * 2u), ctx.h_oe_static.z, component_bytes,
                                          cudaMemcpyDeviceToHost, io_stream);
                    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.h_ext_profile_z)", err);
                    err = cudaStreamSynchronize(io_stream);
                    if (err != cudaSuccess) return fail("cudaStreamSynchronize(snapshot.h_ext_profile)", err);
                    for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                        const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                        host[i] = is_active ? static_cast<float>(ctx.external_field[0]) + host[i] : 0.0f;
                        host[ctx.cell_count + i] =
                            is_active ? static_cast<float>(ctx.external_field[1]) + host[ctx.cell_count + i] : 0.0f;
                        host[(ctx.cell_count * 2u) + i] =
                            is_active ? static_cast<float>(ctx.external_field[2]) + host[(ctx.cell_count * 2u) + i] : 0.0f;
                    }
                }
                snapshot->needs_wait = false;
                return snapshot;
            }
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                auto *host = reinterpret_cast<double *>(snapshot->host_soa);
                for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                    const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                    host[i] = (ctx.has_external_field && is_active) ? ctx.external_field[0] : 0.0;
                    host[ctx.cell_count + i] =
                        (ctx.has_external_field && is_active) ? ctx.external_field[1] : 0.0;
                    host[(ctx.cell_count * 2u) + i] =
                        (ctx.has_external_field && is_active) ? ctx.external_field[2] : 0.0;
                }
            } else {
                auto *host = reinterpret_cast<float *>(snapshot->host_soa);
                for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                    const bool is_active = !ctx.has_active_mask || ctx.active_mask_host[i] != 0;
                    host[i] = (ctx.has_external_field && is_active)
                        ? static_cast<float>(ctx.external_field[0])
                        : 0.0f;
                    host[ctx.cell_count + i] = (ctx.has_external_field && is_active)
                        ? static_cast<float>(ctx.external_field[1])
                        : 0.0f;
                    host[(ctx.cell_count * 2u) + i] = (ctx.has_external_field && is_active)
                        ? static_cast<float>(ctx.external_field[2])
                        : 0.0f;
                }
            }
            snapshot->needs_wait = false;
            return snapshot;
        default:
            return fail_message("unsupported async snapshot observable");
    }

    err = cudaEventRecord(ready_event, nullptr);
    if (err != cudaSuccess) return fail("cudaEventRecord(snapshot.ready_event)", err);
    // From this point onward the leased slot may have work in flight.  A
    // failure must retire it until the completion event is observable.
    snapshot->needs_wait = true;

    err = cudaStreamWaitEvent(io_stream, ready_event, 0);
    if (err != cudaSuccess) return fail("cudaStreamWaitEvent(snapshot.ready_event)", err);

    const void *source_x = scalar_observable
        ? ctx.energy_density
        : field->x;
    err = cudaMemcpyAsync(
        snapshot->staging.x, source_x, component_bytes, cudaMemcpyDeviceToDevice, io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.x)", err);
    if (!scalar_observable) {
        err = cudaMemcpyAsync(
            snapshot->staging.y, field->y, component_bytes, cudaMemcpyDeviceToDevice, io_stream);
        if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.y)", err);
        err = cudaMemcpyAsync(
            snapshot->staging.z, field->z, component_bytes, cudaMemcpyDeviceToDevice, io_stream);
        if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.z)", err);
    }

    err = cudaEventRecord(staging_done_event, io_stream);
    if (err != cudaSuccess) return fail("cudaEventRecord(snapshot.staging_done_event)", err);

    auto *host_bytes = static_cast<unsigned char *>(snapshot->host_soa);
    err = cudaMemcpyAsync(
        host_bytes,
        snapshot->staging.x,
        component_bytes,
        cudaMemcpyDeviceToHost,
        io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.host_x)", err);
    if (!scalar_observable) {
        err = cudaMemcpyAsync(
            host_bytes + component_bytes,
            snapshot->staging.y,
            component_bytes,
            cudaMemcpyDeviceToHost,
            io_stream);
        if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.host_y)", err);
        err = cudaMemcpyAsync(
            host_bytes + (component_bytes * 2u),
            snapshot->staging.z,
            component_bytes,
            cudaMemcpyDeviceToHost,
            io_stream);
        if (err != cudaSuccess) return fail("cudaMemcpyAsync(snapshot.host_z)", err);
    }

    err = cudaEventRecord(done_event, io_stream);
    if (err != cudaSuccess) return fail("cudaEventRecord(snapshot.done_event)", err);
    snapshot->done_event_recorded = true;
    snapshot->receipt_token = std::make_shared<AsyncTransferReceiptToken>(
        ctx.execution_receipt,
        false,
        snapshot->host_soa_len_bytes,
        ReceiptTransferCadence::Observation);

    return snapshot;
}

bool context_wait_async_field_snapshot(
    AsyncFieldSnapshot &snapshot,
    const void **out_data,
    uint64_t &out_len_bytes,
    fullmag_fdm_snapshot_desc &out_desc,
    std::string &error)
{
    if (out_data == nullptr) {
        error = "async snapshot output pointer is null";
        return false;
    }

    const bool completed_device_to_host = snapshot.needs_wait;
    if (snapshot.needs_wait) {
        cudaError_t err =
            cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(snapshot.done_event));
        if (err != cudaSuccess) {
            error = std::string("cudaEventSynchronize(snapshot.done_event): ")
                + cudaGetErrorString(err);
            return false;
        }
        snapshot.needs_wait = false;
    }

    *out_data = snapshot.host_soa;
    out_len_bytes = static_cast<uint64_t>(snapshot.host_soa_len_bytes);
    if (snapshot.telemetry_cache != nullptr && snapshot.telemetry_started_ns != 0) {
        const uint64_t elapsed_ns = steady_clock_now_ns() - snapshot.telemetry_started_ns;
        auto &cache = *snapshot.telemetry_cache;
        cache.field_snapshot_latency_total_ns += elapsed_ns;
        cache.field_snapshot_latency_max_ns =
            std::max(cache.field_snapshot_latency_max_ns, elapsed_ns);
        snapshot.telemetry_started_ns = 0;
    }
    out_desc.cell_count = snapshot.cell_count;
    out_desc.component_count = snapshot.component_count;
    out_desc.scalar_bytes =
        snapshot.precision == FULLMAG_FDM_PRECISION_SINGLE ? 4u : 8u;
    out_desc.scalar_type =
        snapshot.precision == FULLMAG_FDM_PRECISION_SINGLE
            ? FULLMAG_FDM_SNAPSHOT_SCALAR_F32
            : FULLMAG_FDM_SNAPSHOT_SCALAR_F64;
    if (completed_device_to_host && snapshot.receipt_token) {
        (void)snapshot.receipt_token->complete();
    }
    return true;
}

void context_destroy_async_field_snapshot(AsyncFieldSnapshot *snapshot) {
    if (snapshot == nullptr) {
        return;
    }
    destroy_async_snapshot_resources(*snapshot);
    delete snapshot;
}

AsyncPreviewSnapshot *context_begin_async_preview_snapshot(
    Context &ctx,
    fullmag_fdm_observable observable,
    uint32_t preview_nx,
    uint32_t preview_ny,
    uint32_t preview_nz,
    uint32_t z_origin,
    uint32_t z_stride)
{
    if (!ctx.enable_async_preview_pool) {
        ctx.last_error = "asynchronous preview pool disabled at CUDA FDM setup";
        return nullptr;
    }
    if (preview_nx == 0 || preview_ny == 0 || preview_nz == 0 || z_stride == 0 || z_origin >= ctx.nz) {
        ctx.last_error = "invalid preview snapshot dimensions";
        return nullptr;
    }

    auto *snapshot = new (std::nothrow) AsyncPreviewSnapshot();
    if (snapshot == nullptr) {
        ctx.last_error = "failed to allocate async preview snapshot";
        return nullptr;
    }
    snapshot->precision = ctx.precision;
    snapshot->preview_count = static_cast<uint64_t>(preview_nx) * preview_ny * preview_nz;
    snapshot->host_xyz_len_bytes = snapshot->preview_count * 3u * scalar_size(ctx.precision);

    std::size_t pool_slot = kFdmAsyncPreviewSnapshotPoolCapacity;
    std::string pool_error;
    if (!acquire_async_preview_snapshot_pool_slot(
            ctx,
            snapshot->preview_count,
            pool_slot,
            pool_error)) {
        ctx.last_error = pool_error;
        delete snapshot;
        return nullptr;
    }
    snapshot->pool = ctx.async_preview_snapshot_pool;
    snapshot->pool_slot = pool_slot;
    const auto &slot = snapshot->pool->slots[pool_slot];
    snapshot->device_xyz = slot.device_xyz;
    snapshot->host_xyz = slot.host_xyz;
    snapshot->stream = slot.stream;
    snapshot->ready_event = slot.ready_event;
    snapshot->staging_done_event = slot.staging_done_event;
    snapshot->done_event = slot.done_event;

    auto fail = [&](const char *label, cudaError_t err) -> AsyncPreviewSnapshot * {
        ctx.last_error = std::string(label) + ": " + cudaGetErrorString(err);
        destroy_async_preview_resources(*snapshot);
        delete snapshot;
        return nullptr;
    };

    auto fail_message = [&](const std::string &message) -> AsyncPreviewSnapshot * {
        ctx.last_error = message;
        destroy_async_preview_resources(*snapshot);
        delete snapshot;
        return nullptr;
    };

    cudaError_t err = cudaSuccess;
    cudaStream_t io_stream = reinterpret_cast<cudaStream_t>(snapshot->stream);
    cudaEvent_t ready_event = reinterpret_cast<cudaEvent_t>(snapshot->ready_event);
    cudaEvent_t staging_done_event = reinterpret_cast<cudaEvent_t>(snapshot->staging_done_event);
    cudaEvent_t done_event = reinterpret_cast<cudaEvent_t>(snapshot->done_event);

    const DeviceVectorField *field = nullptr;
    switch (observable) {
        case FULLMAG_FDM_OBSERVABLE_M:
            field = &ctx.m;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EX:
            field = &ctx.h_ex;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_DEMAG:
            if (!context_ensure_observable_fields(
                    ctx, OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL)) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_demag preview snapshot"
                                           : ctx.last_error);
            }
            if (ctx.h_demag_visual.x == nullptr || ctx.h_demag_visual.y == nullptr ||
                ctx.h_demag_visual.z == nullptr) {
                return fail_message("demag_visual_buffer_unavailable");
            }
            field = &ctx.h_demag_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ANI:
            if (!context_ensure_observable_fields(
                    ctx, OBSERVABLE_ENDPOINT_H_ANI)) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_ani preview snapshot"
                                           : ctx.last_error);
            }
            field = &ctx.h_ani;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI:
            if (!ctx.has_rotated_interfacial_dmi) {
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                    std::fill(
                        reinterpret_cast<double *>(snapshot->host_xyz),
                        reinterpret_cast<double *>(snapshot->host_xyz)
                            + (snapshot->preview_count * 3u),
                        0.0);
                } else {
                    std::fill(
                        reinterpret_cast<float *>(snapshot->host_xyz),
                        reinterpret_cast<float *>(snapshot->host_xyz)
                            + (snapshot->preview_count * 3u),
                        0.0f);
                }
                snapshot->needs_wait = false;
                return snapshot;
            }
            if (!(ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
                    ? launch_rotated_interfacial_dmi_field_fp64(ctx)
                    : launch_rotated_interfacial_dmi_field_fp32(ctx))) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_rotated_dmi preview snapshot"
                                           : ctx.last_error);
            }
            field = &ctx.h_rotated_dmi;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_EFF:
            if (!context_ensure_observable_fields(
                    ctx, OBSERVABLE_ENDPOINT_H_EFF_VISUAL)) {
                return fail_message(
                    ctx.last_error.empty() ? "failed to refresh H_eff preview snapshot" : ctx.last_error);
            }
            field = &ctx.h_eff_visual;
            break;
        case FULLMAG_FDM_OBSERVABLE_H_OE:
            if (!ctx.has_oersted_field) {
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                    std::fill(
                        reinterpret_cast<double *>(snapshot->host_xyz),
                        reinterpret_cast<double *>(snapshot->host_xyz)
                            + (snapshot->preview_count * 3u),
                        0.0);
                } else {
                    std::fill(
                        reinterpret_cast<float *>(snapshot->host_xyz),
                        reinterpret_cast<float *>(snapshot->host_xyz)
                            + (snapshot->preview_count * 3u),
                        0.0f);
                }
                snapshot->needs_wait = false;
                return snapshot;
            }
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                if (!context_download_field_preview_f64(
                        ctx,
                        observable,
                        preview_nx,
                        preview_ny,
                        preview_nz,
                        z_origin,
                        z_stride,
                        reinterpret_cast<double *>(snapshot->host_xyz),
                        snapshot->preview_count * 3u))
                {
                    return fail_message(
                        ctx.last_error.empty() ? "failed to build async preview for H_OE"
                                               : ctx.last_error);
                }
            } else {
                if (!context_download_field_preview_f32(
                        ctx,
                        observable,
                        preview_nx,
                        preview_ny,
                        preview_nz,
                        z_origin,
                        z_stride,
                        reinterpret_cast<float *>(snapshot->host_xyz),
                        snapshot->preview_count * 3u))
                {
                    return fail_message(
                        ctx.last_error.empty() ? "failed to build async preview for H_OE"
                                               : ctx.last_error);
                }
            }
            snapshot->needs_wait = false;
            return snapshot;
        case FULLMAG_FDM_OBSERVABLE_H_EXT:
            break;
        default:
            return fail_message("unsupported async preview observable");
    }

    if (observable == FULLMAG_FDM_OBSERVABLE_H_EXT) {
        if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
            auto *out_xyz = reinterpret_cast<double *>(snapshot->host_xyz);
            for (uint32_t pz = 0; pz < preview_nz; ++pz) {
                uint32_t z_start = z_origin + pz * z_stride;
                if (z_start >= ctx.nz) z_start = ctx.nz - 1;
                uint32_t z_end = z_origin + (pz + 1) * z_stride;
                if (z_end <= z_start) z_end = z_start + 1;
                if (z_end > ctx.nz) z_end = ctx.nz;
                for (uint32_t py = 0; py < preview_ny; ++py) {
                    uint32_t y_start = static_cast<uint32_t>(
                        (static_cast<uint64_t>(py) * ctx.ny) / preview_ny);
                    uint32_t y_end = static_cast<uint32_t>(
                        (static_cast<uint64_t>(py + 1) * ctx.ny) / preview_ny);
                    if (y_end <= y_start) y_end = y_start + 1;
                    if (y_end > ctx.ny) y_end = ctx.ny;
                    for (uint32_t px = 0; px < preview_nx; ++px) {
                        uint32_t x_start = static_cast<uint32_t>(
                            (static_cast<uint64_t>(px) * ctx.nx) / preview_nx);
                        uint32_t x_end = static_cast<uint32_t>(
                            (static_cast<uint64_t>(px + 1) * ctx.nx) / preview_nx);
                        if (x_end <= x_start) x_end = x_start + 1;
                        if (x_end > ctx.nx) x_end = ctx.nx;

                        double active_count = 0.0;
                        double count = 0.0;
                        for (uint32_t z = z_start; z < z_end; ++z) {
                            for (uint32_t y = y_start; y < y_end; ++y) {
                                for (uint32_t x = x_start; x < x_end; ++x) {
                                    uint64_t index =
                                        (static_cast<uint64_t>(z) * ctx.ny + y) * ctx.nx + x;
                                    bool is_active =
                                        !ctx.has_active_mask || ctx.active_mask_host[index] != 0;
                                    active_count += is_active ? 1.0 : 0.0;
                                    count += 1.0;
                                }
                            }
                        }

                        uint64_t preview_index =
                            (static_cast<uint64_t>(pz) * preview_ny + py) * preview_nx + px;
                        double scale =
                            (ctx.has_external_field && count > 0.0) ? (active_count / count) : 0.0;
                        out_xyz[preview_index * 3 + 0] = ctx.external_field[0] * scale;
                        out_xyz[preview_index * 3 + 1] = ctx.external_field[1] * scale;
                        out_xyz[preview_index * 3 + 2] = ctx.external_field[2] * scale;
                    }
                }
            }
        } else {
            auto *out_xyz = reinterpret_cast<float *>(snapshot->host_xyz);
            for (uint32_t pz = 0; pz < preview_nz; ++pz) {
                uint32_t z_start = z_origin + pz * z_stride;
                if (z_start >= ctx.nz) z_start = ctx.nz - 1;
                uint32_t z_end = z_origin + (pz + 1) * z_stride;
                if (z_end <= z_start) z_end = z_start + 1;
                if (z_end > ctx.nz) z_end = ctx.nz;
                for (uint32_t py = 0; py < preview_ny; ++py) {
                    uint32_t y_start = static_cast<uint32_t>(
                        (static_cast<uint64_t>(py) * ctx.ny) / preview_ny);
                    uint32_t y_end = static_cast<uint32_t>(
                        (static_cast<uint64_t>(py + 1) * ctx.ny) / preview_ny);
                    if (y_end <= y_start) y_end = y_start + 1;
                    if (y_end > ctx.ny) y_end = ctx.ny;
                    for (uint32_t px = 0; px < preview_nx; ++px) {
                        uint32_t x_start = static_cast<uint32_t>(
                            (static_cast<uint64_t>(px) * ctx.nx) / preview_nx);
                        uint32_t x_end = static_cast<uint32_t>(
                            (static_cast<uint64_t>(px + 1) * ctx.nx) / preview_nx);
                        if (x_end <= x_start) x_end = x_start + 1;
                        if (x_end > ctx.nx) x_end = ctx.nx;

                        double active_count = 0.0;
                        double count = 0.0;
                        for (uint32_t z = z_start; z < z_end; ++z) {
                            for (uint32_t y = y_start; y < y_end; ++y) {
                                for (uint32_t x = x_start; x < x_end; ++x) {
                                    uint64_t index =
                                        (static_cast<uint64_t>(z) * ctx.ny + y) * ctx.nx + x;
                                    bool is_active =
                                        !ctx.has_active_mask || ctx.active_mask_host[index] != 0;
                                    active_count += is_active ? 1.0 : 0.0;
                                    count += 1.0;
                                }
                            }
                        }

                        uint64_t preview_index =
                            (static_cast<uint64_t>(pz) * preview_ny + py) * preview_nx + px;
                        double scale =
                            (ctx.has_external_field && count > 0.0) ? (active_count / count) : 0.0;
                        out_xyz[preview_index * 3 + 0] =
                            static_cast<float>(ctx.external_field[0] * scale);
                        out_xyz[preview_index * 3 + 1] =
                            static_cast<float>(ctx.external_field[1] * scale);
                        out_xyz[preview_index * 3 + 2] =
                            static_cast<float>(ctx.external_field[2] * scale);
                    }
                }
            }
        }
        snapshot->needs_wait = false;
        return snapshot;
    }

    err = cudaEventRecord(ready_event, nullptr);
    if (err != cudaSuccess) return fail("cudaEventRecord(preview_snapshot.ready_event)", err);
    snapshot->needs_wait = true;

    err = cudaStreamWaitEvent(io_stream, ready_event, 0);
    if (err != cudaSuccess) return fail("cudaStreamWaitEvent(preview_snapshot.ready_event)", err);

    constexpr uint32_t threads_per_block = 256;
    uint32_t blocks = static_cast<uint32_t>(
        (snapshot->preview_count + threads_per_block - 1) / threads_per_block);
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        downsample_field_preview_kernel<double, double><<<blocks, threads_per_block, 0, io_stream>>>(
            reinterpret_cast<const double *>(field->x),
            reinterpret_cast<const double *>(field->y),
            reinterpret_cast<const double *>(field->z),
            ctx.nx,
            ctx.ny,
            ctx.nz,
            preview_nx,
            preview_ny,
            preview_nz,
            z_origin,
            z_stride,
            reinterpret_cast<double *>(snapshot->device_xyz));
    } else {
        downsample_field_preview_kernel<float, float><<<blocks, threads_per_block, 0, io_stream>>>(
            reinterpret_cast<const float *>(field->x),
            reinterpret_cast<const float *>(field->y),
            reinterpret_cast<const float *>(field->z),
            ctx.nx,
            ctx.ny,
            ctx.nz,
            preview_nx,
            preview_ny,
            preview_nz,
            z_origin,
            z_stride,
            reinterpret_cast<float *>(snapshot->device_xyz));
    }

    err = cudaGetLastError();
    if (err != cudaSuccess) {
        return fail("downsample_field_preview_kernel(async)", err);
    }

    err = cudaEventRecord(staging_done_event, io_stream);
    if (err != cudaSuccess) return fail("cudaEventRecord(preview_snapshot.staging_done_event)", err);

    err = cudaMemcpyAsync(
        snapshot->host_xyz,
        snapshot->device_xyz,
        snapshot->host_xyz_len_bytes,
        cudaMemcpyDeviceToHost,
        io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpyAsync(preview_snapshot.host_xyz)", err);

    err = cudaEventRecord(done_event, io_stream);
    if (err != cudaSuccess) return fail("cudaEventRecord(preview_snapshot.done_event)", err);
    snapshot->done_event_recorded = true;
    snapshot->receipt_token = std::make_shared<AsyncTransferReceiptToken>(
        ctx.execution_receipt,
        false,
        snapshot->host_xyz_len_bytes,
        ReceiptTransferCadence::Observation);

    return snapshot;
}

bool context_wait_async_preview_snapshot(
    AsyncPreviewSnapshot &snapshot,
    const void **out_data,
    uint64_t &out_len_bytes,
    fullmag_fdm_snapshot_desc &out_desc,
    std::string &error)
{
    if (out_data == nullptr) {
        error = "async preview snapshot output pointer is null";
        return false;
    }

    const bool completed_device_to_host = snapshot.needs_wait;
    if (snapshot.needs_wait) {
        cudaError_t err =
            cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(snapshot.done_event));
        if (err != cudaSuccess) {
            error = std::string("cudaEventSynchronize(preview_snapshot.done_event): ")
                + cudaGetErrorString(err);
            return false;
        }
        snapshot.needs_wait = false;
    }

    *out_data = snapshot.host_xyz;
    out_len_bytes = static_cast<uint64_t>(snapshot.host_xyz_len_bytes);
    out_desc.cell_count = snapshot.preview_count;
    out_desc.component_count = 3;
    out_desc.scalar_bytes =
        snapshot.precision == FULLMAG_FDM_PRECISION_SINGLE ? 4u : 8u;
    out_desc.scalar_type =
        snapshot.precision == FULLMAG_FDM_PRECISION_SINGLE
            ? FULLMAG_FDM_SNAPSHOT_SCALAR_F32
            : FULLMAG_FDM_SNAPSHOT_SCALAR_F64;
    if (completed_device_to_host && snapshot.receipt_token) {
        (void)snapshot.receipt_token->complete();
    }
    return true;
}

void context_destroy_async_preview_snapshot(AsyncPreviewSnapshot *snapshot) {
    if (snapshot == nullptr) {
        return;
    }
    destroy_async_preview_resources(*snapshot);
    delete snapshot;
}

bool context_query_device_info(Context &ctx) {
    int device;
    cudaError_t err = cudaGetDevice(&device);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaGetDevice", err);
        return false;
    }

    cudaDeviceProp props;
    err = cudaGetDeviceProperties(&props, device);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "cudaGetDeviceProperties", err);
        return false;
    }

    std::memset(&ctx.device_info_cache, 0, sizeof(ctx.device_info_cache));
    std::strncpy(ctx.device_info_cache.name, props.name,
                 sizeof(ctx.device_info_cache.name) - 1);
    ctx.device_info_cache.compute_capability_major = props.major;
    ctx.device_info_cache.compute_capability_minor = props.minor;

    int driver_ver = 0, runtime_ver = 0;
    cudaDriverGetVersion(&driver_ver);
    cudaRuntimeGetVersion(&runtime_ver);
    ctx.device_info_cache.driver_version  = driver_ver;
    ctx.device_info_cache.runtime_version = runtime_ver;
    ctx.device_info_valid = true;

    return true;
}

bool context_refresh_observables(Context &ctx) {
    return context_ensure_observable_fields(ctx, OBSERVABLE_ENDPOINT_ALL_FIELDS);
}

bool context_ensure_observable_fields(Context &ctx, uint64_t required_mask) {
    auto &cache = ctx.endpoint_field_cache;
    ++cache.refresh_request_count;
    context_prepare_endpoint_cache_identity(ctx);
    const uint64_t supported_mask = OBSERVABLE_ENDPOINT_ALL_FIELDS;
    if ((required_mask & ~supported_mask) != 0) {
        ctx.last_error = "unsupported endpoint observable field mask";
        return false;
    }
    if (context_endpoint_fields_are_fresh(ctx, required_mask)) {
        ++cache.refresh_cache_hit_count;
        return true;
    }

    ++cache.refresh_execution_count;
    uint64_t expanded_mask = required_mask;
    if ((expanded_mask & OBSERVABLE_ENDPOINT_H_EFF) != 0) {
        expanded_mask |= OBSERVABLE_ENDPOINT_CORE_FIELDS;
    }
    if ((expanded_mask & OBSERVABLE_ENDPOINT_H_EFF_VISUAL) != 0) {
        expanded_mask |= OBSERVABLE_ENDPOINT_CORE_FIELDS |
            OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL;
    }
    if (!ctx.demag_z_slab_active &&
        (expanded_mask & OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL) != 0) {
        expanded_mask |= OBSERVABLE_ENDPOINT_H_DEMAG;
    }
    const uint64_t needed = expanded_mask & ~cache.valid_field_mask;
    uint64_t published = needed;
    const double evaluation_time =
        ctx.accepted_step_pending ? ctx.pending_time : ctx.current_time;
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        if ((needed & OBSERVABLE_ENDPOINT_H_EX) != 0 && ctx.enable_exchange) {
            launch_exchange_field_fp64(ctx);
        }
        if ((needed & OBSERVABLE_ENDPOINT_H_DEMAG) != 0 && ctx.enable_demag) {
            launch_demag_field_fp64(ctx);
            if (!ctx.demag_z_slab_active) {
                published |= OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL;
            }
        }
        if (ctx.demag_z_slab_active &&
            (needed & OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL) != 0 &&
            ctx.enable_demag) {
            if (!launch_demag_visual_full_grid_fp64(ctx)) return false;
        }
        if ((needed & OBSERVABLE_ENDPOINT_H_ANI) != 0 &&
            !launch_anisotropy_observable(ctx)) return false;
        if ((needed & OBSERVABLE_ENDPOINT_H_EFF) != 0) {
            launch_effective_field_fp64(ctx, evaluation_time);
        }
    } else {
        if ((needed & OBSERVABLE_ENDPOINT_H_EX) != 0 && ctx.enable_exchange) {
            launch_exchange_field_fp32(ctx);
        }
        if ((needed & OBSERVABLE_ENDPOINT_H_DEMAG) != 0 && ctx.enable_demag) {
            launch_demag_field_fp32(ctx);
            if (!ctx.demag_z_slab_active) {
                published |= OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL;
            }
        }
        if (ctx.demag_z_slab_active &&
            (needed & OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL) != 0 &&
            ctx.enable_demag) {
            if (!launch_demag_visual_full_grid_fp32(ctx)) return false;
        }
        if ((needed & OBSERVABLE_ENDPOINT_H_ANI) != 0 &&
            !launch_anisotropy_observable(ctx)) return false;
        if ((needed & OBSERVABLE_ENDPOINT_H_EFF) != 0) {
            launch_effective_field_fp32(ctx, evaluation_time);
        }
    }
    if ((needed & OBSERVABLE_ENDPOINT_H_EFF_VISUAL) != 0 &&
        !context_refresh_effective_field_visual(ctx)) {
        return false;
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "context_refresh_observables", err);
        return false;
    }
    context_publish_endpoint_fields(ctx, published);
    return true;
}

void context_invalidate_observables(Context &ctx) {
    context_clear_endpoint_cache(ctx);
}

bool context_refresh_demag_observable(Context &ctx) {
    return context_ensure_observable_fields(
        ctx, OBSERVABLE_ENDPOINT_H_DEMAG | OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL);
}

static bool launch_anisotropy_observable(Context &ctx) {
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        launch_anisotropy_field_fp64(ctx);
    } else {
        launch_anisotropy_field_fp32(ctx);
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_anisotropy_observable", err);
        return false;
    }
    return true;
}

bool context_refresh_energy_density_observable(
    Context &ctx,
    fullmag_fdm_observable observable)
{
    if (!is_energy_density_observable(observable)) {
        ctx.last_error = "unsupported energy density observable";
        return false;
    }

    ctx.last_error.clear();
    const bool wants_total = observable == FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL;
    const bool wants_exchange =
        wants_total || observable == FULLMAG_FDM_OBSERVABLE_EDEN_EX;
    const bool wants_demag =
        wants_total || observable == FULLMAG_FDM_OBSERVABLE_EDEN_DEMAG;
    const bool wants_anisotropy =
        wants_total || observable == FULLMAG_FDM_OBSERVABLE_EDEN_ANI;

    uint64_t required_mask = 0;
    if (wants_exchange && ctx.enable_exchange) {
        required_mask |= OBSERVABLE_ENDPOINT_H_EX;
    }
    if (wants_demag && ctx.enable_demag) {
        required_mask |= OBSERVABLE_ENDPOINT_H_DEMAG;
    }
    if (wants_anisotropy &&
        (ctx.has_uniaxial_anisotropy || ctx.has_cubic_anisotropy)) {
        required_mask |= OBSERVABLE_ENDPOINT_H_ANI;
    }

    const uint64_t refresh_exec_before =
        ctx.endpoint_field_cache.refresh_execution_count;
    if (required_mask != 0 &&
        !context_ensure_observable_fields(ctx, required_mask)) {
        return false;
    }

    // launch_energy_density_observable calls context_begin_compute_stream_work,
    // which GPU-orders default-stream producers (exchange/anisotropy) before the
    // energy-density kernel on ctx.compute_stream without stalling the default stream.
    if (!launch_energy_density_observable(ctx, observable)) {
        return false;
    }
    if (ctx.endpoint_field_cache.refresh_execution_count != refresh_exec_before) {
        const cudaError_t err = cudaStreamSynchronize(context_compute_stream(ctx));
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaStreamSynchronize(energy_density)", err);
            return false;
        }
    }
    return true;
}

} // namespace fdm
} // namespace fullmag
