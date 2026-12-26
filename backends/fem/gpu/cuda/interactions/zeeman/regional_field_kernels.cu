#include "gpu/cuda/interactions/zeeman/regional_field_kernels.cuh"
#include "gpu/cuda/interactions/zeeman/time_dependence_device.cuh"

#include "context.hpp"
#include "cpu/mfem/interactions/zeeman_time_dependence.hpp"
#include "gpu/cuda/state/device_memory.hpp"

#include <cuda_runtime.h>

#include <cmath>
#include <cstdio>
#include <limits>
#include <vector>

namespace fullmag::fem {

namespace {

constexpr int kBlockSize = 256;
constexpr uint64_t kMaxHostPrecomputedRegionalDrives = 64u;

struct RegionalFieldDrivePrecomputedMultipliers {
    double value[kMaxHostPrecomputedRegionalDrives];
};

bool cuda_ok(cudaError_t rc, const char *operation, std::string &error)
{
    if (rc == cudaSuccess) return true;
    error = std::string(operation) + " failed: " + cudaGetErrorString(rc);
    return false;
}

template <bool UsePrecomputed>
__global__ void materialize_regional_field_kernel(
    const RegionalFieldDriveDeviceDesc *descs,
    uint64_t drive_count,
    const double *basis_x,
    const double *basis_y,
    const double *basis_z,
    const double *point_times,
    const double *point_values,
    RegionalFieldDriveHostMultipliers host_multipliers,
    RegionalFieldDrivePrecomputedMultipliers precomputed_multipliers,
    uint64_t node_count,
    double evaluation_time_s,
    double stage_start_time_s,
    bool incoming,
    bool accumulate_into_h_eff,
    double *h_drive_x,
    double *h_drive_y,
    double *h_drive_z,
    double *h_eff_x,
    double *h_eff_y,
    double *h_eff_z)
{
    const uint64_t node = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (node >= node_count) return;
    double hx = 0.0;
    double hy = 0.0;
    double hz = 0.0;
    for (uint64_t drive = 0; drive < drive_count; ++drive) {
        const double multiplier = UsePrecomputed
            ? precomputed_multipliers.value[drive]
            : evaluate_device_time_dependence(
                  descs[drive], point_times, point_values, host_multipliers,
                  evaluation_time_s, stage_start_time_s, incoming);
        const uint64_t index = drive * node_count + node;
        hx += multiplier * basis_x[index];
        hy += multiplier * basis_y[index];
        hz += multiplier * basis_z[index];
    }
    h_drive_x[node] = hx;
    h_drive_y[node] = hy;
    h_drive_z[node] = hz;
    if (accumulate_into_h_eff) {
        h_eff_x[node] += hx;
        h_eff_y[node] += hy;
        h_eff_z[node] += hz;
    }
}

RegionalFieldDriveDeviceDesc pack_waveform(
    const RegionalFieldDriveRuntime &drive,
    uint64_t point_offset,
    uint64_t host_slot)
{
    RegionalFieldDriveDeviceDesc packed{};
    packed.kind = drive.waveform.kind;
    packed.time_origin = drive.time_origin;
    packed.point_offset = point_offset;
    packed.point_count = drive.waveform.points.size();
    switch (drive.waveform.kind) {
    case FULLMAG_FEM_TIME_HOST_EXPRESSION:
        packed.point_offset = host_slot;
        break;
    case FULLMAG_FEM_TIME_SINUSOIDAL:
        packed.p0 = drive.waveform.parameters.sinusoidal.frequency_hz;
        packed.p1 = drive.waveform.parameters.sinusoidal.phase_rad;
        packed.p2 = drive.waveform.parameters.sinusoidal.offset;
        break;
    case FULLMAG_FEM_TIME_PULSE:
        packed.p0 = drive.waveform.parameters.pulse.t_on_s;
        packed.p1 = drive.waveform.parameters.pulse.t_off_s;
        break;
    case FULLMAG_FEM_TIME_SINC_PULSE:
        packed.p0 = drive.waveform.parameters.sinc_pulse.cutoff_hz;
        packed.p1 = drive.waveform.parameters.sinc_pulse.t0_s;
        packed.p2 = drive.waveform.parameters.sinc_pulse.amplitude;
        break;
    default:
        break;
    }
    return packed;
}

} // namespace

void gpu_regional_field_drive_destroy(FemGpuFieldBufferDeviceState &fields)
{
    gpu_device_free_component(fields.regional_drive_basis);
    gpu_device_free_bytes(reinterpret_cast<void *&>(fields.regional_drive_descs));
    gpu_device_free_double(fields.regional_drive_point_times);
    gpu_device_free_double(fields.regional_drive_point_values);
    fields.regional_drive_count = 0;
    fields.regional_drive_point_count = 0;
    fields.regional_drive_device_bytes = 0;
    fields.h_drive_zeroed = false;
}

bool gpu_regional_field_drive_upload(Context &ctx, std::string &error)
{
    auto &gpu = ctx.gpu_state.device;
    auto &fields = gpu.fields;
    if (!gpu.lifecycle.allocated) return true;

    const uint64_t drive_count = ctx.zeeman.regional_drives.size();
    const uint64_t node_count = gpu.lifecycle.node_count;
    const size_t field_bytes = static_cast<size_t>(node_count) * sizeof(double);
    if (drive_count == 0) {
        if (!cuda_ok(cudaMemset(fields.h_drive.x, 0, field_bytes), "clear uploaded H_drive x", error) ||
            !cuda_ok(cudaMemset(fields.h_drive.y, 0, field_bytes), "clear uploaded H_drive y", error) ||
            !cuda_ok(cudaMemset(fields.h_drive.z, 0, field_bytes), "clear uploaded H_drive z", error)) {
            return false;
        }
        const uint64_t old_bytes = fields.regional_drive_device_bytes;
        gpu_regional_field_drive_destroy(fields);
        if (old_bytes <= gpu.lifecycle.device_bytes) gpu.lifecycle.device_bytes -= old_bytes;
        fields.h_drive_zeroed = true;
        gpu.regional_drive_cache.valid = false;
        gpu.regional_drive_cache.all_constant = false;
        gpu.regional_drive_cache.descs_ptr = nullptr;
        gpu.regional_drive_cache.drive_count = 0;
        gpu.regional_drive_cache.cached_nodes = 0;
        gpu.regional_drive_cache.upload_generation += 1u;
        return true;
    }

    if (node_count != 0 && drive_count > std::numeric_limits<uint64_t>::max() / node_count) {
        error = "regional field drive GPU basis size overflow";
        return false;
    }
    const uint64_t basis_count = drive_count * node_count;
    std::vector<double> basis_x(basis_count), basis_y(basis_count), basis_z(basis_count);
    std::vector<RegionalFieldDriveDeviceDesc> descs;
    std::vector<double> point_times;
    std::vector<double> point_values;
    descs.reserve(drive_count);
    uint64_t host_slots = 0;
    bool all_constant = true;
    for (uint64_t drive_index = 0; drive_index < drive_count; ++drive_index) {
        const auto &drive = ctx.zeeman.regional_drives[drive_index];
        if (drive.waveform.kind != FULLMAG_FEM_TIME_CONSTANT) {
            all_constant = false;
        }
        if (drive.basis_h_xyz.size() != node_count * 3u) {
            error = "regional field drive GPU upload received an invalid projected basis length";
            return false;
        }
        const bool host_expression = drive.waveform.kind == FULLMAG_FEM_TIME_HOST_EXPRESSION;
        if (host_expression && host_slots >= FULLMAG_FEM_MAX_HOST_EXPRESSION_DRIVES) {
            error = "mask_too_many_terms: the FEM GPU lane takes at most " +
                std::to_string(FULLMAG_FEM_MAX_HOST_EXPRESSION_DRIVES) +
                " host-expression drives (mask terms) per stage";
            return false;
        }
        descs.push_back(pack_waveform(drive, point_times.size(), host_slots));
        if (host_expression) ++host_slots;
        for (const auto &point : drive.waveform.points) {
            point_times.push_back(point.time_s);
            point_values.push_back(point.value);
        }
        for (uint64_t node = 0; node < node_count; ++node) {
            const uint64_t packed = drive_index * node_count + node;
            basis_x[packed] = drive.basis_h_xyz[3u * node];
            basis_y[packed] = drive.basis_h_xyz[3u * node + 1u];
            basis_z[packed] = drive.basis_h_xyz[3u * node + 2u];
        }
    }

    // Allocate and populate new device buffers before releasing the previously
    // committed regional-drive buffers so any failure leaves GPU state intact.
    FemGpuComponentField new_basis{};
    RegionalFieldDriveDeviceDesc *new_descs = nullptr;
    double *new_point_times = nullptr;
    double *new_point_values = nullptr;
    auto free_drive_buffers = [](FemGpuComponentField &basis,
                                 RegionalFieldDriveDeviceDesc *&drive_descs,
                                 double *&times,
                                 double *&values) {
        gpu_device_free_component(basis);
        gpu_device_free_bytes(reinterpret_cast<void *&>(drive_descs));
        gpu_device_free_double(times);
        gpu_device_free_double(values);
    };

    uint64_t new_bytes = 0;
    if (!gpu_device_allocate_double(new_basis.x, basis_count, new_bytes, error) ||
        !gpu_device_allocate_double(new_basis.y, basis_count, new_bytes, error) ||
        !gpu_device_allocate_double(new_basis.z, basis_count, new_bytes, error) ||
        !gpu_device_allocate_bytes(reinterpret_cast<void **>(&new_descs),
            descs.size() * sizeof(RegionalFieldDriveDeviceDesc), new_bytes, error) ||
        (!point_times.empty() &&
            (!gpu_device_allocate_double(new_point_times, point_times.size(), new_bytes, error) ||
             !gpu_device_allocate_double(new_point_values, point_values.size(), new_bytes, error)))) {
        free_drive_buffers(new_basis, new_descs, new_point_times, new_point_values);
        return false;
    }
    const auto copy = [&](void *dst, const void *src, size_t size, const char *label) {
        return size == 0 || cuda_ok(cudaMemcpy(dst, src, size, cudaMemcpyHostToDevice), label, error);
    };
    if (!copy(new_basis.x, basis_x.data(), basis_x.size() * sizeof(double), "upload drive basis x") ||
        !copy(new_basis.y, basis_y.data(), basis_y.size() * sizeof(double), "upload drive basis y") ||
        !copy(new_basis.z, basis_z.data(), basis_z.size() * sizeof(double), "upload drive basis z") ||
        !copy(new_descs, descs.data(), descs.size() * sizeof(RegionalFieldDriveDeviceDesc), "upload drive descriptors") ||
        !copy(new_point_times, point_times.data(), point_times.size() * sizeof(double), "upload drive PWL times") ||
        !copy(new_point_values, point_values.data(), point_values.size() * sizeof(double), "upload drive PWL values")) {
        free_drive_buffers(new_basis, new_descs, new_point_times, new_point_values);
        return false;
    }

    FemGpuComponentField old_basis = fields.regional_drive_basis;
    RegionalFieldDriveDeviceDesc *old_descs = fields.regional_drive_descs;
    double *old_point_times = fields.regional_drive_point_times;
    double *old_point_values = fields.regional_drive_point_values;
    const uint64_t old_count = fields.regional_drive_count;
    const uint64_t old_point_count = fields.regional_drive_point_count;
    const uint64_t old_bytes = fields.regional_drive_device_bytes;
    const bool old_zeroed = fields.h_drive_zeroed;
    const auto old_cache = gpu.regional_drive_cache;

    fields.regional_drive_basis = new_basis;
    fields.regional_drive_descs = new_descs;
    fields.regional_drive_point_times = new_point_times;
    fields.regional_drive_point_values = new_point_values;
    fields.regional_drive_count = drive_count;
    fields.regional_drive_point_count = point_times.size();
    fields.regional_drive_device_bytes = new_bytes;
    fields.h_drive_zeroed = false;
    gpu.regional_drive_cache.valid = false;
    gpu.regional_drive_cache.all_constant = all_constant;
    gpu.regional_drive_cache.descs_ptr = new_descs;
    gpu.regional_drive_cache.drive_count = drive_count;
    gpu.regional_drive_cache.cached_nodes = node_count;
    gpu.regional_drive_cache.upload_generation += 1u;

    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    if (!gpu_regional_field_drive_materialize_and_accumulate(
            ctx, stream, static_cast<int>(node_count), ctx.state.current_time, false, error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "synchronize initial H_drive materialization", error)) {
        fields.regional_drive_basis = old_basis;
        fields.regional_drive_descs = old_descs;
        fields.regional_drive_point_times = old_point_times;
        fields.regional_drive_point_values = old_point_values;
        fields.regional_drive_count = old_count;
        fields.regional_drive_point_count = old_point_count;
        fields.regional_drive_device_bytes = old_bytes;
        fields.h_drive_zeroed = old_zeroed;
        gpu.regional_drive_cache = old_cache;
        free_drive_buffers(new_basis, new_descs, new_point_times, new_point_values);
        return false;
    }

    free_drive_buffers(old_basis, old_descs, old_point_times, old_point_values);
    if (old_bytes <= gpu.lifecycle.device_bytes) {
        gpu.lifecycle.device_bytes -= old_bytes;
    } else {
        gpu.lifecycle.device_bytes = 0;
    }
    gpu.lifecycle.device_bytes += new_bytes;
    return true;
}

bool gpu_regional_field_drive_materialize_and_accumulate(
    Context &ctx,
    cudaStream_t stream,
    int node_count,
    double evaluation_time_s,
    bool accumulate_into_h_eff,
    std::string &error,
    bool incoming)
{
    auto &gpu = ctx.gpu_state.device;
    auto &fields = gpu.fields;
    auto &cache = gpu.regional_drive_cache;
    if (fields.regional_drive_count == 0) {
        cache.valid = false;
        if (fields.h_drive_zeroed) {
            return true;
        }
        const size_t field_bytes =
            node_count > 0 ? static_cast<size_t>(node_count) * sizeof(double) : 0u;
        const bool ok =
            cuda_ok(cudaMemsetAsync(fields.h_drive.x, 0, field_bytes, stream),
                    "clear H_drive x", error) &&
            cuda_ok(cudaMemsetAsync(fields.h_drive.y, 0, field_bytes, stream),
                    "clear H_drive y", error) &&
            cuda_ok(cudaMemsetAsync(fields.h_drive.z, 0, field_bytes, stream),
                    "clear H_drive z", error);
        if (ok) {
            fields.h_drive_zeroed = true;
        }
        return ok;
    }
    if (node_count <= 0) {
        return true;
    }

    const uint64_t u_node_count = static_cast<uint64_t>(node_count);
    const bool cache_matches_upload =
        cache.valid &&
        !fields.h_drive_zeroed &&
        cache.descs_ptr == fields.regional_drive_descs &&
        cache.drive_count == fields.regional_drive_count &&
        cache.cached_nodes == u_node_count;
    if (!incoming && !accumulate_into_h_eff &&
        cache_matches_upload &&
        (cache.all_constant ||
         (cache.stage_start_time_s == ctx.zeeman.stage_start_time_s &&
          cache.evaluation_time_s == evaluation_time_s))) {
        return true;
    }

    fields.h_drive_zeroed = false;
    RegionalFieldDriveHostMultipliers host_multipliers{};
    RegionalFieldDrivePrecomputedMultipliers precomputed_multipliers{};
    const bool use_host_precomputed =
        ctx.zeeman.regional_drives.size() == fields.regional_drive_count &&
        fields.regional_drive_count <= kMaxHostPrecomputedRegionalDrives;
    bool all_constant = (ctx.zeeman.regional_drives.size() == fields.regional_drive_count);
    uint64_t host_slot = 0;

    if (use_host_precomputed) {
        // Evaluate every drive's time dependence once on the host instead of
        // repeating sin/sinc/PWL scans on every mesh node.
        for (uint64_t drive_index = 0; drive_index < fields.regional_drive_count; ++drive_index) {
            const auto &drive = ctx.zeeman.regional_drives[static_cast<size_t>(drive_index)];
            if (drive.waveform.kind != FULLMAG_FEM_TIME_CONSTANT) {
                all_constant = false;
            }
            const double time = drive.time_origin == FULLMAG_FEM_TIME_STAGE_LOCAL
                ? evaluation_time_s - ctx.zeeman.stage_start_time_s : evaluation_time_s;
            const double value =
                (drive.waveform.kind == FULLMAG_FEM_TIME_PIECEWISE_LINEAR &&
                 drive.waveform.points.empty())
                    ? 0.0
                    : evaluate_time_dependence(drive.waveform, evaluation_time_s,
                          drive.time_origin == FULLMAG_FEM_TIME_STAGE_LOCAL
                              ? ctx.zeeman.stage_start_time_s : 0.0, incoming);
            if (drive.waveform.kind == FULLMAG_FEM_TIME_HOST_EXPRESSION) {
                if (host_slot >= FULLMAG_FEM_MAX_HOST_EXPRESSION_DRIVES) {
                    error = "regional field drive host-expression slots exceed the uploaded count";
                    return false;
                }
                if (!std::isfinite(value)) {
                    char text[160];
                    std::snprintf(text, sizeof(text),
                        "mask_expression_non_finite: host-expression drive %llu gives a non-finite "
                        "time factor at time function argument %.9e s",
                        static_cast<unsigned long long>(host_slot), time);
                    error = text;
                    return false;
                }
                host_multipliers.value[host_slot++] = value;
            }
            precomputed_multipliers.value[drive_index] = value;
        }
    } else {
        for (const auto &drive : ctx.zeeman.regional_drives) {
            if (drive.waveform.kind != FULLMAG_FEM_TIME_CONSTANT) {
                all_constant = false;
            }
            if (drive.waveform.kind != FULLMAG_FEM_TIME_HOST_EXPRESSION) continue;
            if (host_slot >= FULLMAG_FEM_MAX_HOST_EXPRESSION_DRIVES) {
                error = "regional field drive host-expression slots exceed the uploaded count";
                return false;
            }
            const double time = drive.time_origin == FULLMAG_FEM_TIME_STAGE_LOCAL
                ? evaluation_time_s - ctx.zeeman.stage_start_time_s : evaluation_time_s;
            const double value = evaluate_time_dependence(drive.waveform, time);
            if (!std::isfinite(value)) {
                char text[160];
                std::snprintf(text, sizeof(text),
                    "mask_expression_non_finite: host-expression drive %llu gives a non-finite "
                    "time factor at time function argument %.9e s",
                    static_cast<unsigned long long>(host_slot), time);
                error = text;
                return false;
            }
            host_multipliers.value[host_slot++] = value;
        }
    }

    const int blocks = (node_count + kBlockSize - 1) / kBlockSize;
    if (use_host_precomputed) {
        materialize_regional_field_kernel<true><<<blocks, kBlockSize, 0, stream>>>(
            fields.regional_drive_descs,
            fields.regional_drive_count,
            fields.regional_drive_basis.x,
            fields.regional_drive_basis.y,
            fields.regional_drive_basis.z,
            fields.regional_drive_point_times,
            fields.regional_drive_point_values,
            host_multipliers,
            precomputed_multipliers,
            u_node_count,
            evaluation_time_s,
            ctx.zeeman.stage_start_time_s,
            incoming,
            accumulate_into_h_eff,
            fields.h_drive.x,
            fields.h_drive.y,
            fields.h_drive.z,
            fields.h_eff.x,
            fields.h_eff.y,
            fields.h_eff.z);
    } else {
        materialize_regional_field_kernel<false><<<blocks, kBlockSize, 0, stream>>>(
            fields.regional_drive_descs,
            fields.regional_drive_count,
            fields.regional_drive_basis.x,
            fields.regional_drive_basis.y,
            fields.regional_drive_basis.z,
            fields.regional_drive_point_times,
            fields.regional_drive_point_values,
            host_multipliers,
            precomputed_multipliers,
            u_node_count,
            evaluation_time_s,
            ctx.zeeman.stage_start_time_s,
            incoming,
            accumulate_into_h_eff,
            fields.h_drive.x,
            fields.h_drive.y,
            fields.h_drive.z,
            fields.h_eff.x,
            fields.h_eff.y,
            fields.h_eff.z);
    }
    if (!cuda_ok(cudaPeekAtLastError(), "launch regional field drive kernel", error)) {
        return false;
    }
    // An incoming sample must never be reused as a right-sided observation.
    cache.valid = !incoming;
    cache.all_constant = all_constant;
    cache.descs_ptr = fields.regional_drive_descs;
    cache.drive_count = fields.regional_drive_count;
    cache.cached_nodes = u_node_count;
    cache.stage_start_time_s = ctx.zeeman.stage_start_time_s;
    cache.evaluation_time_s = evaluation_time_s;
    cache.kernel_launches += 1u;
    return true;
}

} // namespace fullmag::fem
