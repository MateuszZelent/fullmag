/*
 * Native FEM hysteresis supervisor runtime source contract.
 *
 * This source owns CPU and GPU runtime operations for the Hysteresis
 * Supervisor: setup-time ring-buffer allocation, async D2D / memcpy slot
 * save & restore, deterministic Philox-4x32-10 + low-k periodic transverse
 * perturbation, thermal pre-allocation, in-place thermal toggling, and
 * zero-allocation integrator switching. It does not own exported C ABI
 * entrypoint plumbing or RK/relaxation solver loops.
 */

#include "cpu/mfem/runtime/hysteresis_supervisor.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/demag_poisson/demag_predictor.hpp"
#include "gpu/cuda/relaxation/relaxation_state.hpp"
#include "gpu/cuda/runtime/execution_receipt.hpp"
#include "gpu/cuda/state/device_memory.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"
#if FULLMAG_HAS_MFEM_STACK
#include "cpu/mfem/interactions/demag_fem_bem_workspace.hpp"
#include "gpu/cuda/demag_fem_bem/fem_bem_dispatch.hpp"
#endif
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/kernels/supervisor_perturb.hpp"
#include <cuda_runtime.h>
#endif

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <random>

namespace fullmag::fem {

namespace {

constexpr uint32_t kPhiloxM0 = 0xD2511F53u;
constexpr uint32_t kPhiloxM1 = 0xCD9E8D57u;
constexpr uint32_t kPhiloxW0 = 0x9E3779B9u;
constexpr uint32_t kPhiloxW1 = 0xBB67AE85u;
constexpr uint32_t kSupervisorCellDomainTag = 0x53555052u; // "SUPR"
constexpr uint32_t kSupervisorModeDomainTag = 0x4D4F4445u; // "MODE"
constexpr double kInvTwoPow32 = 1.0 / 4294967296.0;
constexpr double kTwoPiExact = 2.0 * kPi;

struct Philox4x32 {
    uint32_t v0;
    uint32_t v1;
    uint32_t v2;
    uint32_t v3;
};

inline Philox4x32 philox4x32_10_host(
    uint32_t c0,
    uint32_t c1,
    uint32_t c2,
    uint32_t c3,
    uint32_t k0,
    uint32_t k1)
{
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

void compute_magnetic_bbox(
    const Context &ctx,
    double out_min[3],
    double out_span[3],
    bool &out_valid)
{
    out_min[0] = out_min[1] = out_min[2] = 0.0;
    out_span[0] = out_span[1] = out_span[2] = 0.0;
    out_valid = false;
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    if (n_nodes == 0 || ctx.mesh.nodes_xyz.size() != n_nodes * 3u) {
        return;
    }

    double lo[3] = {
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
    };
    double hi[3] = {
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
    };
    bool any = false;
    for (size_t i = 0; i < n_nodes; ++i) {
        if (!ctx.mesh.magnetic_node_mask.empty() &&
            ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const size_t base = i * 3u;
        for (int a = 0; a < 3; ++a) {
            const double c = ctx.mesh.nodes_xyz[base + static_cast<size_t>(a)];
            if (std::isfinite(c)) {
                lo[a] = std::min(lo[a], c);
                hi[a] = std::max(hi[a], c);
            }
        }
        any = true;
    }
    if (!any) {
        for (size_t i = 0; i < n_nodes; ++i) {
            const size_t base = i * 3u;
            for (int a = 0; a < 3; ++a) {
                const double c = ctx.mesh.nodes_xyz[base + static_cast<size_t>(a)];
                if (std::isfinite(c)) {
                    lo[a] = std::min(lo[a], c);
                    hi[a] = std::max(hi[a], c);
                }
            }
            any = true;
        }
    }
    if (!any) {
        return;
    }
    for (int a = 0; a < 3; ++a) {
        if (std::isfinite(lo[a]) && std::isfinite(hi[a]) && hi[a] >= lo[a]) {
            out_min[a] = lo[a];
            out_span[a] = hi[a] - lo[a];
        }
    }
    out_valid = true;
}

void invalidate_fem_solver_caches(Context &ctx)
{
    ctx.relaxation.step_size = 1.0e-6;
    ctx.relaxation.use_bb1 = true;
    ctx.relaxation.reset_consecutive = 0;
    ctx.relaxation.accepted_steps = 0;
    ctx.relaxation.accepted_energy_proof = {};
    ctx.relaxation.nonlinear_cg_direction.clear();
    ctx.relaxation.tangent_plane_prev_direction_xyz.clear();
    ctx.relaxation.cached_current_stats_valid = false;
    ctx.relaxation.cached_current_stats_step = 0;
    ctx.relaxation.cached_current_stats_time = 0.0;
    ctx.relaxation.cached_current_stats = {};
    ctx.relaxation.pgbb_accepted_guard.valid = false;

    gpu_relax_note_external_state_change(ctx.gpu_state.device.relaxation);
    ctx.gpu_state.device.relaxation.nonlinear_cg_direction_valid = false;
    gpu_relax_reset_step_diagnostics(ctx.gpu_state.device.relaxation);

    ctx.demag.cache_valid = false;
    ctx.demag.last_refresh_time = -1.0;
    ctx.stepper.workspace.fsal_valid = false;
    ctx.stepper.workspace.endpoint_telemetry = {};
    ctx.adaptive_dt.prev_error_norm = 1.0;
    ctx.adaptive_dt.has_prev_error_norm = false;

    ctx.gpu_state.device.fields.accepted_observables_valid = false;
    ctx.gpu_state.device.fields.accepted_observables_step = 0;
    ctx.gpu_state.device.fields.h_therm_cache_valid = false;
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_time_seconds = 0.0;
    ctx.gpu_state.device.rk.fsal_operator_signature = 0;
    ctx.gpu_state.device.rk.endpoint_valid = false;
    ctx.gpu_state.device.rk.endpoint_consumed = true;
    ctx.gpu_state.device.rk.endpoint_operator_signature = 0;

    gpu_demag_predictor_invalidate(ctx.gpu_state.device.demag_poisson.predictor);
    ctx.gpu_state.device.demag_predictor_invalidation_epoch += 1u;
#if FULLMAG_HAS_MFEM_STACK
    gpu_demag_fem_bem_predictor_invalidate(ctx);
    ctx.poisson_demag.fresh_initial_guess_required =
        ctx.demag.enabled && ctx.gpu_state.device.lifecycle.allocated;
    if (auto *fem_bem_workspace = demag_fem_bem_workspace(ctx)) {
        fem_bem_workspace->fresh_initial_guess_required = true;
    }
#endif
}

} // namespace

int supervisor_alloc_ring(Context &ctx, uint32_t slot_count, std::string &error)
{
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        error = "fullmag_fem_backend_supervisor_alloc_ring_v1 cannot run during an active GPU step attempt";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (slot_count > FULLMAG_FEM_SUPERVISOR_MAX_RING_SLOTS) {
        error = "fullmag_fem_backend_supervisor_alloc_ring_v1 slot_count exceeds maximum";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (slot_count == 0u) {
        return FULLMAG_FEM_OK;
    }

    const uint64_t node_count = static_cast<uint64_t>(ctx.mesh.n_nodes);
    if (node_count == 0u) {
        error = "fullmag_fem_backend_supervisor_alloc_ring_v1 requires a non-empty mesh";
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (!ctx.supervisor.bbox_valid) {
        compute_magnetic_bbox(
            ctx,
            ctx.supervisor.bbox_min,
            ctx.supervisor.bbox_span,
            ctx.supervisor.bbox_valid);
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
#if FULLMAG_HAS_CUDA_RUNTIME
        auto &gpu = ctx.gpu_state.device;
        auto &sup = gpu.supervisor;
        for (int a = 0; a < 3; ++a) {
            sup.bbox_min[a] = ctx.supervisor.bbox_min[a];
            sup.bbox_span[a] = ctx.supervisor.bbox_span[a];
        }
        sup.bbox_valid = ctx.supervisor.bbox_valid;

        const bool slots_ready = sup.ring_slots.size() >= static_cast<size_t>(slot_count);
        const bool coords_ready =
            gpu.mesh_geometry.nodes_xyz != nullptr ||
            sup.nodes_xyz != nullptr ||
            ctx.mesh.nodes_xyz.empty();
        if (slots_ready && coords_ready) {
            return FULLMAG_FEM_OK;
        }
        if (ctx.state.step_count != 0u) {
            error = "fullmag_fem_backend_supervisor_alloc_ring_v1 must be called during setup before the first step";
            return FULLMAG_FEM_ERR_INVALID;
        }

        const size_t previous_slots = sup.ring_slots.size();
        uint64_t added_bytes = 0u;
        bool allocated_coords = false;
        auto rollback_gpu = [&]() {
            while (sup.ring_slots.size() > previous_slots) {
                gpu_device_free_component(sup.ring_slots.back());
                sup.ring_slots.pop_back();
            }
            if (allocated_coords) {
                gpu_device_free_double(sup.nodes_xyz);
            }
        };

        if (!slots_ready) {
            sup.ring_slots.resize(slot_count);
            for (size_t s = previous_slots; s < static_cast<size_t>(slot_count); ++s) {
                if (!gpu_device_allocate_component(
                        sup.ring_slots[s], node_count, added_bytes, error) ||
                    !gpu_device_zero_component(sup.ring_slots[s], node_count, error)) {
                    rollback_gpu();
                    return FULLMAG_FEM_ERR_INTERNAL;
                }
            }
        }

        if (!coords_ready) {
            const uint64_t coords_len = static_cast<uint64_t>(ctx.mesh.nodes_xyz.size());
            if (!gpu_device_allocate_double(sup.nodes_xyz, coords_len, added_bytes, error)) {
                rollback_gpu();
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            allocated_coords = true;
            const size_t coords_bytes = static_cast<size_t>(coords_len) * sizeof(double);
            const cudaError_t rc = cudaMemcpy(
                sup.nodes_xyz,
                ctx.mesh.nodes_xyz.data(),
                coords_bytes,
                cudaMemcpyHostToDevice);
            if (rc != cudaSuccess) {
                error = std::string("cudaMemcpy supervisor nodes_xyz failed: ") +
                    cudaGetErrorString(rc);
                rollback_gpu();
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            record_host_to_device(ctx.transfer_audit.audit, static_cast<uint64_t>(coords_bytes));
        }

        sup.node_count = node_count;
        sup.device_bytes += added_bytes;
        gpu.lifecycle.device_bytes += added_bytes;
        return FULLMAG_FEM_OK;
#else
        error = "FEM GPU supervisor ring allocation requires CUDA runtime support";
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }

    // FEM CPU host ring buffer pre-allocation.
    const size_t dof_len = static_cast<size_t>(node_count) * 3u;
    if (ctx.supervisor.ring_slots.size() >= static_cast<size_t>(slot_count)) {
        return FULLMAG_FEM_OK;
    }
    if (ctx.state.step_count != 0u) {
        error = "fullmag_fem_backend_supervisor_alloc_ring_v1 must be called during setup before the first step";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const size_t previous_slots = ctx.supervisor.ring_slots.size();
    ctx.supervisor.ring_slots.resize(slot_count);
    for (size_t s = previous_slots; s < static_cast<size_t>(slot_count); ++s) {
        ctx.supervisor.ring_slots[s].assign(dof_len, 0.0);
    }
    return FULLMAG_FEM_OK;
}

int supervisor_save_slot(Context &ctx, uint32_t slot, std::string &error)
{
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        error = "fullmag_fem_backend_supervisor_save_slot_v1 cannot run during an active GPU step attempt";
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
#if FULLMAG_HAS_CUDA_RUNTIME
        auto &gpu = ctx.gpu_state.device;
        if (slot >= gpu.supervisor.ring_slots.size()) {
            error = "fullmag_fem_backend_supervisor_save_slot_v1 slot out of bounds";
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (gpu.residency.source_of_truth != FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH &&
            gpu.residency.device_state != FemGpuSyncState::DeviceClean) {
            error = "fullmag_fem_backend_supervisor_save_slot_v1 requires device-clean magnetization";
            return FULLMAG_FEM_ERR_INVALID;
        }
        size_t bytes = 0;
        if (!gpu_device_checked_node_bytes(gpu.lifecycle.node_count, bytes, error)) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        auto &dst = gpu.supervisor.ring_slots[slot];
        const auto &src = gpu.magnetization.m;
        if (dst.x == nullptr || dst.y == nullptr || dst.z == nullptr ||
            src.x == nullptr || src.y == nullptr || src.z == nullptr) {
            error = "fullmag_fem_backend_supervisor_save_slot_v1 encountered unallocated device component";
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
        cudaError_t rc = cudaMemcpyAsync(dst.x, src.x, bytes, cudaMemcpyDeviceToDevice, stream);
        if (rc == cudaSuccess) {
            rc = cudaMemcpyAsync(dst.y, src.y, bytes, cudaMemcpyDeviceToDevice, stream);
        }
        if (rc == cudaSuccess) {
            rc = cudaMemcpyAsync(dst.z, src.z, bytes, cudaMemcpyDeviceToDevice, stream);
        }
        if (rc != cudaSuccess) {
            error = std::string("supervisor_save_slot_v1 D2D cudaMemcpyAsync failed: ") +
                cudaGetErrorString(rc);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        return FULLMAG_FEM_OK;
#else
        error = "FEM GPU supervisor save_slot requires CUDA runtime support";
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }

    if (slot >= ctx.supervisor.ring_slots.size()) {
        error = "fullmag_fem_backend_supervisor_save_slot_v1 slot out of bounds";
        return FULLMAG_FEM_ERR_INVALID;
    }
    auto &dst = ctx.supervisor.ring_slots[slot];
    if (dst.size() != ctx.state.m_xyz.size()) {
        error = "fullmag_fem_backend_supervisor_save_slot_v1 host slot size mismatch";
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    if (!ctx.state.m_xyz.empty()) {
        std::memcpy(dst.data(), ctx.state.m_xyz.data(), dst.size() * sizeof(double));
    }
    return FULLMAG_FEM_OK;
}

int supervisor_restore_slot(Context &ctx, uint32_t slot, std::string &error)
{
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        error = "fullmag_fem_backend_supervisor_restore_slot_v1 cannot run during an active GPU step attempt";
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
#if FULLMAG_HAS_CUDA_RUNTIME
        auto &gpu = ctx.gpu_state.device;
        if (slot >= gpu.supervisor.ring_slots.size()) {
            error = "fullmag_fem_backend_supervisor_restore_slot_v1 slot out of bounds";
            return FULLMAG_FEM_ERR_INVALID;
        }
        size_t bytes = 0;
        if (!gpu_device_checked_node_bytes(gpu.lifecycle.node_count, bytes, error)) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        auto &dst = gpu.magnetization.m;
        const auto &src = gpu.supervisor.ring_slots[slot];
        if (dst.x == nullptr || dst.y == nullptr || dst.z == nullptr ||
            src.x == nullptr || src.y == nullptr || src.z == nullptr) {
            error = "fullmag_fem_backend_supervisor_restore_slot_v1 encountered unallocated device component";
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
        gpu_rk_forget_demag_field(gpu.rk);
        cudaError_t rc = cudaMemcpyAsync(dst.x, src.x, bytes, cudaMemcpyDeviceToDevice, stream);
        if (rc == cudaSuccess) {
            rc = cudaMemcpyAsync(dst.y, src.y, bytes, cudaMemcpyDeviceToDevice, stream);
        }
        if (rc == cudaSuccess) {
            rc = cudaMemcpyAsync(dst.z, src.z, bytes, cudaMemcpyDeviceToDevice, stream);
        }
        if (rc != cudaSuccess) {
            error = std::string("supervisor_restore_slot_v1 D2D cudaMemcpyAsync failed: ") +
                cudaGetErrorString(rc);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        gpu.residency.source_of_truth = FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH;
        gpu.residency.device_state = FemGpuSyncState::DeviceClean;
        gpu.residency.host_state = FemGpuSyncState::HostStale;
        invalidate_fem_solver_caches(ctx);
        return FULLMAG_FEM_OK;
#else
        error = "FEM GPU supervisor restore_slot requires CUDA runtime support";
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }

    if (slot >= ctx.supervisor.ring_slots.size()) {
        error = "fullmag_fem_backend_supervisor_restore_slot_v1 slot out of bounds";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto &src = ctx.supervisor.ring_slots[slot];
    if (src.size() != ctx.state.m_xyz.size()) {
        error = "fullmag_fem_backend_supervisor_restore_slot_v1 host slot size mismatch";
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    if (!src.empty()) {
        std::memcpy(ctx.state.m_xyz.data(), src.data(), src.size() * sizeof(double));
    }
    invalidate_fem_solver_caches(ctx);
    return FULLMAG_FEM_OK;
}

int supervisor_perturb(
    Context &ctx,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed,
    std::string &error)
{
    if (!std::isfinite(angle_rad) || angle_rad < 0.0) {
        error = "fullmag_fem_backend_supervisor_perturb_v1 requires finite non-negative angle_rad";
        return FULLMAG_FEM_ERR_INVALID;
    }
    constexpr uint32_t kAllowedFlags =
        FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE |
        FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC;
    if ((mode_flags & ~kAllowedFlags) != 0u) {
        error = "fullmag_fem_backend_supervisor_perturb_v1 received unknown mode_flags bits";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        error = "fullmag_fem_backend_supervisor_perturb_v1 cannot run during an active GPU step attempt";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (angle_rad == 0.0 || mode_flags == 0u) {
        return FULLMAG_FEM_OK;
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
#if FULLMAG_HAS_CUDA_RUNTIME
        auto &gpu = ctx.gpu_state.device;
        if (gpu.residency.source_of_truth != FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH &&
            gpu.residency.device_state != FemGpuSyncState::DeviceClean) {
            error = "fullmag_fem_backend_supervisor_perturb_v1 requires device-clean magnetization";
            return FULLMAG_FEM_ERR_INVALID;
        }
        const bool wants_lowk =
            (mode_flags & FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC) != 0u;
        const double *d_nodes_xyz = gpu.mesh_geometry.nodes_xyz != nullptr
            ? gpu.mesh_geometry.nodes_xyz
            : gpu.supervisor.nodes_xyz;
        if (wants_lowk && d_nodes_xyz == nullptr) {
            error = "fullmag_fem_backend_supervisor_perturb_v1 low-k mode requires setup upload via supervisor_alloc_ring_v1";
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (wants_lowk && !gpu.supervisor.bbox_valid) {
            compute_magnetic_bbox(
                ctx,
                gpu.supervisor.bbox_min,
                gpu.supervisor.bbox_span,
                gpu.supervisor.bbox_valid);
        }
        cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
        gpu_rk_forget_demag_field(gpu.rk);
        fullmag_cuda_fem_supervisor_perturb(
            gpu.magnetization.m.x,
            gpu.magnetization.m.y,
            gpu.magnetization.m.z,
            wants_lowk ? d_nodes_xyz : nullptr,
            gpu.mesh_regions.magnetic_node_mask,
            ctx.frozen_spins.enabled() ? gpu.mesh_regions.frozen_mask : nullptr,
            ctx.material_fields.allow_zero_ms
                ? gpu.mesh_regions.active_nonzero_ms_node_mask
                : nullptr,
            gpu.materials.ms,
            gpu.mesh_regions.has_periodic_reduced_nodes
                ? gpu.mesh_regions.periodic_reduced_node
                : nullptr,
            gpu.lifecycle.node_count,
            gpu.supervisor.bbox_min[0],
            gpu.supervisor.bbox_min[1],
            gpu.supervisor.bbox_min[2],
            gpu.supervisor.bbox_span[0],
            gpu.supervisor.bbox_span[1],
            gpu.supervisor.bbox_span[2],
            angle_rad,
            mode_flags,
            seed,
            stream);
        const cudaError_t rc = cudaGetLastError();
        if (rc != cudaSuccess) {
            error = std::string("fem_supervisor_perturb_kernel launch failed: ") +
                cudaGetErrorString(rc);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        gpu.residency.source_of_truth = FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH;
        gpu.residency.device_state = FemGpuSyncState::DeviceClean;
        gpu.residency.host_state = FemGpuSyncState::HostStale;
        invalidate_fem_solver_caches(ctx);
        return FULLMAG_FEM_OK;
#else
        error = "FEM GPU supervisor perturb requires CUDA runtime support";
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }

    // FEM CPU host implementation (bit-identical Philox-4x32-10 + vertex low-k modes).
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    if (ctx.state.m_xyz.size() != n_nodes * 3u) {
        error = "fullmag_fem_backend_supervisor_perturb_v1 magnetization length mismatch";
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    const bool has_rand =
        (mode_flags & FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE) != 0u;
    const bool has_lowk =
        (mode_flags & FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC) != 0u;
    if (has_lowk && !ctx.supervisor.bbox_valid) {
        compute_magnetic_bbox(
            ctx,
            ctx.supervisor.bbox_min,
            ctx.supervisor.bbox_span,
            ctx.supervisor.bbox_valid);
    }

    const uint32_t key0 = static_cast<uint32_t>(seed);
    const uint32_t key1 = static_cast<uint32_t>(seed >> 32);
    const Philox4x32 mode_rng = philox4x32_10_host(
        0xFFFFFFFFu,
        0xFFFFFFFFu,
        0u,
        kSupervisorModeDomainTag,
        key0,
        key1);
    const double phi_x = (static_cast<double>(mode_rng.v0) + 0.5) * (kTwoPiExact * kInvTwoPow32);
    const double phi_y = (static_cast<double>(mode_rng.v1) + 0.5) * (kTwoPiExact * kInvTwoPow32);
    const double phi_z = (static_cast<double>(mode_rng.v2) + 0.5) * (kTwoPiExact * kInvTwoPow32);

    const bool has_mag_mask = ctx.mesh.magnetic_node_mask.size() == n_nodes;
    const bool has_frozen = ctx.frozen_spins.enabled() && ctx.frozen_spins.mask().size() == n_nodes;
    const bool has_ms_field = ctx.material_fields.Ms_field.size() == n_nodes;
    const double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
    const bool has_periodic = ctx.mesh.periodic_reduced_node.size() == n_nodes;
    const bool has_coords = ctx.mesh.nodes_xyz.size() == n_nodes * 3u;

    const double min_x = ctx.supervisor.bbox_min[0];
    const double min_y = ctx.supervisor.bbox_min[1];
    const double min_z = ctx.supervisor.bbox_min[2];
    const double span_x = ctx.supervisor.bbox_span[0];
    const double span_y = ctx.supervisor.bbox_span[1];
    const double span_z = ctx.supervisor.bbox_span[2];

    #ifdef _OPENMP
    #pragma omp parallel for schedule(static)
    #endif
    for (std::ptrdiff_t idx_s = 0; idx_s < static_cast<std::ptrdiff_t>(n_nodes); ++idx_s) {
        const size_t idx = static_cast<size_t>(idx_s);
        if (has_mag_mask && ctx.mesh.magnetic_node_mask[idx] == 0u) continue;
        if (has_frozen && ctx.frozen_spins.mask()[idx] != 0u) continue;
        const double ms_i = has_ms_field ? ctx.material_fields.Ms_field[idx] : uniform_ms;
        if (!(ms_i > 0.0)) continue;

        const size_t base = idx * 3u;
        double vx = ctx.state.m_xyz[base + 0u];
        double vy = ctx.state.m_xyz[base + 1u];
        double vz = ctx.state.m_xyz[base + 2u];
        const double norm2 = vx * vx + vy * vy + vz * vz;
        if (!(norm2 > 0.0)) continue;
        const double inv_norm = 1.0 / std::sqrt(norm2);
        vx *= inv_norm;
        vy *= inv_norm;
        vz *= inv_norm;

        double rand1 = 0.0;
        double rand2 = 0.0;
        if (has_rand) {
            const uint64_t rng_idx = has_periodic
                ? static_cast<uint64_t>(ctx.mesh.periodic_reduced_node[idx])
                : static_cast<uint64_t>(idx);
            const Philox4x32 r = philox4x32_10_host(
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
        if (has_lowk && has_coords) {
            const double x = ctx.mesh.nodes_xyz[base + 0u];
            const double y = ctx.mesh.nodes_xyz[base + 1u];
            const double z = ctx.mesh.nodes_xyz[base + 2u];
            int active_axes = 0;
            if (span_x > 1.0e-18) {
                const double fx = (x - min_x) / span_x;
                const double arg = kTwoPiExact * fx + phi_x;
                mode1 += std::cos(arg);
                mode2 += std::sin(arg);
                ++active_axes;
            }
            if (span_y > 1.0e-18) {
                const double fy = (y - min_y) / span_y;
                const double arg = kTwoPiExact * fy + phi_y;
                mode1 += std::cos(arg);
                mode2 += std::sin(arg);
                ++active_axes;
            }
            if (active_axes == 0 && span_z > 1.0e-18) {
                const double fz = (z - min_z) / span_z;
                const double arg = kTwoPiExact * fz + phi_z;
                mode1 += std::cos(arg);
                mode2 += std::sin(arg);
                active_axes = 1;
            }
            if (active_axes > 1) {
                const double scale = 1.0 / std::sqrt(static_cast<double>(active_axes));
                mode1 *= scale;
                mode2 *= scale;
            }
            // Blend uniform k=0 coherent transverse tilt (zero exchange stiffness)
            // with k=2*pi/L periodic spatial seed.
            const double k0_1 = (phi_z < 0.5 * kTwoPiExact) ? 1.0 : -1.0;
            const double k0_2 = std::sin(phi_z);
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
        if (std::fabs(vz) < 0.9) {
            const double inv1 = 1.0 / std::sqrt(vx * vx + vy * vy);
            e1x = -vy * inv1;
            e1y = vx * inv1;
            e1z = 0.0;
        } else {
            const double inv1 = 1.0 / std::sqrt(vy * vy + vz * vz);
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
        if (!(p_norm2 > 0.0)) continue;
        const double p_inv = 1.0 / std::sqrt(p_norm2);
        ctx.state.m_xyz[base + 0u] = px * p_inv;
        ctx.state.m_xyz[base + 1u] = py * p_inv;
        ctx.state.m_xyz[base + 2u] = pz * p_inv;
    }

    invalidate_fem_solver_caches(ctx);
    return FULLMAG_FEM_OK;
}

int supervisor_prepare_thermal(Context &ctx, std::string &error)
{
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        error = "fullmag_fem_backend_supervisor_prepare_thermal_v1 cannot run during an active GPU step attempt";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.llb.enabled) {
        error = "fullmag_fem_backend_supervisor_prepare_thermal_v1 is unsupported when LLB is active";
        return FULLMAG_FEM_ERR_INVALID;
    }

    const size_t dof_len = static_cast<size_t>(ctx.mesh.n_nodes) * 3u;
    if (ctx.thermal_brown.h_xyz.size() != dof_len ||
        ctx.thermal_brown.xi_xyz.size() != dof_len) {
        if (ctx.state.step_count != 0u) {
            error = "fullmag_fem_backend_supervisor_prepare_thermal_v1 must be called during setup before the first step";
            return FULLMAG_FEM_ERR_INVALID;
        }
        ctx.thermal_brown.h_xyz.assign(dof_len, 0.0);
        ctx.thermal_brown.xi_xyz.assign(dof_len, 0.0);
    }
    ctx.thermal_brown.raw_draw_valid = false;
    ctx.thermal_brown.accepted_interval_index = UINT64_MAX;

    if (ctx.gpu_state.device.lifecycle.allocated) {
#if FULLMAG_HAS_CUDA_RUNTIME
        auto &gpu = ctx.gpu_state.device;
        if (gpu.materials.ms == nullptr ||
            gpu.materials.alpha == nullptr ||
            gpu.mesh_metrics.node_volumes == nullptr ||
            gpu.fields.h_therm.x == nullptr ||
            gpu.fields.h_therm.y == nullptr ||
            gpu.fields.h_therm.z == nullptr) {
            error = "FEM GPU supervisor_prepare_thermal_v1 requires allocated device Ms, alpha, node_volumes, and h_therm buffers";
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        if (ctx.material_fields.runtime.has_value() &&
            (!gpu.mesh_metrics.ms_weighted_node_volumes_uploaded ||
             gpu.mesh_metrics.ms_weighted_node_volumes == nullptr)) {
            if (ctx.state.step_count != 0u) {
                error = "FEM GPU supervisor_prepare_thermal_v1 cannot upload Ms-weighted moments after stepping starts";
                return FULLMAG_FEM_ERR_INVALID;
            }
            const auto ms_weighted_mass =
                ctx.material_fields.runtime->ms_weighted_nodal_mass();
            if (!gpu_state_upload_ms_weighted_node_volumes(
                    gpu,
                    ms_weighted_mass.empty() ? nullptr : ms_weighted_mass.data(),
                    static_cast<uint64_t>(ms_weighted_mass.size()),
                    ctx.transfer_audit.audit,
                    error)) {
                return FULLMAG_FEM_ERR_INTERNAL;
            }
        }
        if (!gpu_device_zero_component(gpu.fields.h_therm, gpu.lifecycle.node_count, error)) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        gpu.fields.h_therm_cache_valid = false;
#else
        error = "FEM GPU supervisor_prepare_thermal_v1 requires CUDA runtime support";
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }

    return FULLMAG_FEM_OK;
}

int supervisor_set_thermal(
    Context &ctx,
    double temperature_k,
    uint64_t thermal_seed,
    std::string &error)
{
    if (!std::isfinite(temperature_k) || temperature_k < 0.0) {
        error = "fullmag_fem_backend_set_thermal_v1 requires finite non-negative temperature_k";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        error = "fullmag_fem_backend_set_thermal_v1 cannot run during an active GPU step attempt";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.llb.enabled) {
        error = "fullmag_fem_backend_set_thermal_v1 is unsupported when LLB is active";
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (temperature_k == 0.0) {
        ctx.thermal_brown.temperature = 0.0;
        ctx.thermal_brown.seed = 0;
        ctx.thermal_brown.sigma = 0.0;
        ctx.thermal_brown.raw_draw_valid = false;
        ctx.thermal_brown.accepted_interval_index = UINT64_MAX;
        ctx.thermal_brown.last_refresh_time = -1.0;
        ctx.thermal_brown.last_refresh_dt = -1.0;
        if (!ctx.thermal_brown.h_xyz.empty()) {
            std::fill(ctx.thermal_brown.h_xyz.begin(), ctx.thermal_brown.h_xyz.end(), 0.0);
        }
        invalidate_fem_solver_caches(ctx);
        return FULLMAG_FEM_OK;
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
        const auto &gpu = ctx.gpu_state.device;
        if (gpu.materials.ms == nullptr ||
            gpu.materials.alpha == nullptr ||
            gpu.mesh_metrics.node_volumes == nullptr ||
            gpu.fields.h_therm.x == nullptr ||
            gpu.fields.h_therm.y == nullptr ||
            gpu.fields.h_therm.z == nullptr) {
            error = "fullmag_fem_backend_set_thermal_v1 requires pre-allocated GPU thermal buffers (call supervisor_prepare_thermal_v1 at setup)";
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (ctx.material_fields.runtime.has_value() &&
            (!gpu.mesh_metrics.ms_weighted_node_volumes_uploaded ||
             gpu.mesh_metrics.ms_weighted_node_volumes == nullptr)) {
            error = "fullmag_fem_backend_set_thermal_v1 requires setup-uploaded variational Ms-weighted nodal moments (call supervisor_prepare_thermal_v1 at setup)";
            return FULLMAG_FEM_ERR_INVALID;
        }
    } else {
        const size_t dof_len = static_cast<size_t>(ctx.mesh.n_nodes) * 3u;
        if (ctx.thermal_brown.h_xyz.size() != dof_len ||
            ctx.thermal_brown.xi_xyz.size() != dof_len) {
            error = "fullmag_fem_backend_set_thermal_v1 requires pre-allocated CPU thermal buffers (call supervisor_prepare_thermal_v1 at setup)";
            return FULLMAG_FEM_ERR_INVALID;
        }
    }

    uint64_t resolved_seed = thermal_seed;
    if (resolved_seed == 0u) {
        std::random_device entropy;
        resolved_seed =
            (static_cast<uint64_t>(entropy()) << 32) ^ static_cast<uint64_t>(entropy());
        if (resolved_seed == 0u) {
            resolved_seed = 1u;
        }
    }

    ctx.thermal_brown.temperature = temperature_k;
    ctx.thermal_brown.seed = resolved_seed;
    ctx.thermal_brown.sigma = 0.0;
    ctx.thermal_brown.raw_draw_valid = false;
    ctx.thermal_brown.accepted_interval_index = UINT64_MAX;
    ctx.thermal_brown.last_refresh_time = -1.0;
    ctx.thermal_brown.last_refresh_dt = -1.0;
    invalidate_fem_solver_caches(ctx);
    return FULLMAG_FEM_OK;
}

int supervisor_set_integrator(
    Context &ctx,
    fullmag_fem_integrator integrator,
    std::string &error)
{
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        error = "fullmag_fem_backend_set_integrator_v1 cannot run during an active GPU step attempt";
        return FULLMAG_FEM_ERR_INVALID;
    }
    switch (integrator) {
        case FULLMAG_FEM_INTEGRATOR_HEUN:
        case FULLMAG_FEM_INTEGRATOR_RK4:
        case FULLMAG_FEM_INTEGRATOR_RK23_BS:
        case FULLMAG_FEM_INTEGRATOR_RK45_DP54:
            break;
        default:
            error = "fullmag_fem_backend_set_integrator_v1 received unknown integrator";
            return FULLMAG_FEM_ERR_INVALID;
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
        const auto &gpu = ctx.gpu_state.device;
        const uint32_t needed_stages = gpu_state_stage_count(integrator);
        if (needed_stages > FEM_GPU_MAX_RK_STAGES) {
            error = "fullmag_fem_backend_set_integrator_v1 stage count exceeds GPU workspace limit";
            return FULLMAG_FEM_ERR_INVALID;
        }
        for (uint32_t s = 0; s < needed_stages; ++s) {
            const auto &k = gpu.rk.k[s];
            if (k.x == nullptr || k.y == nullptr || k.z == nullptr) {
                error = "fullmag_fem_backend_set_integrator_v1 target integrator stage buffers were not pre-allocated at setup";
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
    }

    const bool target_supports_adaptive =
        integrator == FULLMAG_FEM_INTEGRATOR_RK23_BS ||
        integrator == FULLMAG_FEM_INTEGRATOR_RK45_DP54;
    if (!target_supports_adaptive) {
        if (!ctx.supervisor.has_saved_adaptive_dt_enabled) {
            ctx.supervisor.saved_adaptive_dt_enabled = ctx.adaptive_dt.enabled;
            ctx.supervisor.has_saved_adaptive_dt_enabled = true;
        }
        ctx.adaptive_dt.enabled = false;
    } else if (ctx.supervisor.has_saved_adaptive_dt_enabled) {
        ctx.adaptive_dt.enabled = ctx.supervisor.saved_adaptive_dt_enabled;
        ctx.supervisor.has_saved_adaptive_dt_enabled = false;
    }
    if (ctx.base_plan.integrator != integrator) {
        ctx.base_plan.integrator = integrator;
        invalidate_fem_solver_caches(ctx);
    }
    return FULLMAG_FEM_OK;
}

} // namespace fullmag::fem
