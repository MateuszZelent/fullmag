/*
 * State I/O runtime source contract.
 *
 * This source owns C ABI magnetization read/write, GPU-host sync around state
 * access, observable field copies, and local cache invalidation on state write. It does not compute fields, advance integrators, own snapshots, or publish step metrics.
 */

#include "cpu/mfem/runtime/state_io.hpp"

#include "context.hpp"
#include "core/fem_field_buffers.hpp"
#include "cpu/mfem/relaxation/direct_energy_increment.hpp"
#include "cpu/mfem/integrators/rk_explicit.hpp"
#include "cpu/mfem/interactions/demag_poisson_hypre.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/sot.hpp"
#include "cpu/mfem/interactions/stt.hpp"
#include "gpu/cuda/integrators/rk/rk_direct_torques.hpp"
#include "cpu/mfem/runtime/accepted_control.hpp"
#include "cpu/mfem/runtime/aos_field.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/demag_fem_bem/fem_bem_dispatch.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"
#include "gpu/cuda/transport/tunnel_barrier_robin_gpu.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

#include <algorithm>
#include <cmath>
#include <cstring>
#include <exception>
#include <limits>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem {

namespace {

#if FULLMAG_HAS_MFEM_STACK
bool strict_gpu_demag_upload_path(const Context &ctx)
{
    return ctx.gpu_state.device.lifecycle.allocated &&
        (ctx.poisson_demag.gpu_demag_mode ==
             FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
         ctx.poisson_demag.gpu_demag_mode ==
             FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM ||
         (ctx.tunnel_transport.enabled && ctx.tunnel_transport.gpu != nullptr));
}
#endif

const std::vector<double> *effective_field_source(const Context &ctx, uint64_t expected_len)
{
    return (!ctx.effective_field.h_visual_xyz.empty() &&
            ctx.effective_field.h_visual_xyz.size() == static_cast<size_t>(expected_len))
               ? &ctx.effective_field.h_visual_xyz
               : &ctx.effective_field.h_xyz;
}

const std::vector<double> *full_domain_visual_field_source(
    const Context &ctx,
    fullmag_fem_observable observable,
    uint64_t expected_len)
{
    if (observable == FULLMAG_FEM_OBSERVABLE_H_DEMAG &&
        ctx.demag.h_visual_xyz.size() == static_cast<size_t>(expected_len)) {
        return &ctx.demag.h_visual_xyz;
    }
    if (observable == FULLMAG_FEM_OBSERVABLE_H_EFF &&
        ctx.effective_field.h_visual_xyz.size() == static_cast<size_t>(expected_len)) {
        return &ctx.effective_field.h_visual_xyz;
    }
    return nullptr;
}

bool can_use_packed_gpu_transfer(const Context &ctx)
{
    const auto &gpu = ctx.gpu_state.device;
    return ctx.gpu_state.cuda.compute_stream != nullptr &&
        (gpu.lifecycle.dof_len == 0 ||
            (gpu.packed_field_download.aos_device != nullptr &&
             gpu.packed_field_download.dof_len == gpu.lifecycle.dof_len));
}

bool all_regional_drives_constant(const Context &ctx)
{
    return !ctx.zeeman.regional_drives.empty() &&
        std::all_of(
            ctx.zeeman.regional_drives.begin(),
            ctx.zeeman.regional_drives.end(),
            [](const RegionalFieldDriveRuntime &drive) {
                return drive.waveform.kind == FULLMAG_FEM_TIME_CONSTANT;
            });
}

const std::vector<double> *fresh_static_gpu_observable_host_source(
    const Context &ctx,
    fullmag_fem_observable observable,
    uint64_t expected_len)
{
    const size_t expected_size = static_cast<size_t>(expected_len);
    switch (observable) {
        case FULLMAG_FEM_OBSERVABLE_H_EXT:
            if (ctx.zeeman.has_external_field &&
                ctx.zeeman.h_ext_xyz.size() == expected_size) {
                return &ctx.zeeman.h_ext_xyz;
            }
            return nullptr;
        case FULLMAG_FEM_OBSERVABLE_H_OE:
            if (ctx.oersted.has_stage_callback) {
                return nullptr;
            }
            if (ctx.oersted.has_explicit_field &&
                ctx.oersted.h_xyz.size() == expected_size) {
                return &ctx.oersted.h_xyz;
            }
            if (ctx.oersted.has_cylinder &&
                ctx.oersted.time_dep_kind == 0u &&
                ctx.oersted.materialized_valid &&
                ctx.oersted.h_xyz.size() == expected_size) {
                return &ctx.oersted.h_xyz;
            }
            return nullptr;
        case FULLMAG_FEM_OBSERVABLE_H_DRIVE:
            if (all_regional_drives_constant(ctx) &&
                ctx.zeeman.regional_drives.size() ==
                    ctx.gpu_state.device.fields.regional_drive_count) {
                if (!ctx.zeeman.h_drive_materialized ||
                    ctx.zeeman.last_materialized_revision != ctx.zeeman.regional_drive_revision ||
                    ctx.zeeman.h_drive_xyz.size() != expected_size) {
                    materialize_regional_field_drive(
                        const_cast<Context &>(ctx),
                        ctx.state.current_time);
                }
                if (ctx.zeeman.h_drive_materialized &&
                    ctx.zeeman.h_drive_xyz.size() == expected_size) {
                    return &ctx.zeeman.h_drive_xyz;
                }
            }
            return nullptr;
        default:
            return nullptr;
    }
}

bool static_gpu_observable_is_disabled_zero(
    const Context &ctx,
    fullmag_fem_observable observable)
{
    switch (observable) {
        case FULLMAG_FEM_OBSERVABLE_H_EXT:
            return !ctx.zeeman.has_external_field;
        case FULLMAG_FEM_OBSERVABLE_H_DRIVE:
            return ctx.zeeman.regional_drives.empty() &&
                ctx.gpu_state.device.fields.regional_drive_count == 0u;
        case FULLMAG_FEM_OBSERVABLE_H_OE:
            return !ctx.oersted.has_cylinder &&
                !ctx.oersted.has_explicit_field &&
                !ctx.oersted.has_stage_callback;
        default:
            return false;
    }
}

int copy_torque_observable_f64(
    const Context &ctx,
    double *out_xyz,
    uint64_t out_len,
    std::string &error)
{
    const uint64_t expected_len = static_cast<uint64_t>(ctx.mesh.magnetization_dof_count()) * 3ull;
    if (ctx.state.m_xyz.size() != static_cast<size_t>(expected_len)) {
        error = "magnetization field has not been computed yet";
        return FULLMAG_FEM_ERR_INVALID;
    }

    const std::vector<double> *h_source = nullptr;
    if (ctx.gpu_state.device.lifecycle.allocated) {
        if (!ctx.gpu_state.device.fields.accepted_observables_valid) {
            error = "GPU accepted-endpoint observable cache is invalid; refresh a snapshot before reading torque";
            return FULLMAG_FEM_ERR_INVALID;
        }
        auto &gpu_h_eff = ctx.gpu_state.device.host_download_scratch;
        const bool downloaded = can_use_packed_gpu_transfer(ctx)
            ? gpu_state_download_component_aos_packed(
                  const_cast<FemGpuState &>(ctx.gpu_state.device),
                  ctx.gpu_state.device.fields.h_eff,
                  gpu_h_eff,
                  const_cast<TransferAudit &>(ctx.transfer_audit.audit),
                  ctx.gpu_state.cuda.compute_stream,
                  "H_eff",
                  error)
            : gpu_state_download_component_aos(
                  const_cast<FemGpuState &>(ctx.gpu_state.device),
                  ctx.gpu_state.device.fields.h_eff,
                  gpu_h_eff,
                  const_cast<TransferAudit &>(ctx.transfer_audit.audit),
                  "H_eff",
                  error);
        if (!downloaded) {
            error = std::string("GPU component download failed: ") + error;
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        h_source = &gpu_h_eff;
    } else {
        h_source = effective_field_source(ctx, expected_len);
    }

    if (h_source == nullptr || h_source->size() != static_cast<size_t>(expected_len)) {
        error = "effective field has not been computed yet";
        return FULLMAG_FEM_ERR_INVALID;
    }

    constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
    for (uint64_t i = 0; i < ctx.mesh.magnetization_dof_count(); ++i) {
        const size_t base = static_cast<size_t>(3ull * i);
        const double alpha = scalar_field_value(
            ctx.material_fields.alpha_field,
            static_cast<size_t>(i),
            ctx.material_fields.material.damping);
        const double scale = -1.0 / (1.0 + alpha * alpha);
        const double mx = ctx.state.m_xyz[base + 0];
        const double my = ctx.state.m_xyz[base + 1];
        const double mz = ctx.state.m_xyz[base + 2];
        const double bx = kMu0 * (*h_source)[base + 0];
        const double by = kMu0 * (*h_source)[base + 1];
        const double bz = kMu0 * (*h_source)[base + 2];
        const double mxbx = my * bz - mz * by;
        const double mxby = mz * bx - mx * bz;
        const double mxbz = mx * by - my * bx;
        const double mxmxbx = my * mxbz - mz * mxby;
        const double mxmxby = mz * mxbx - mx * mxbz;
        const double mxmxbz = mx * mxby - my * mxbx;
        out_xyz[base + 0] = scale * (mxbx + alpha * mxmxbx);
        out_xyz[base + 1] = scale * (mxby + alpha * mxmxby);
        out_xyz[base + 2] = scale * (mxbz + alpha * mxmxbz);
    }
    (void)out_len;
    return FULLMAG_FEM_OK;
}

#if FULLMAG_HAS_MFEM_STACK
#if FULLMAG_HAS_CUDA_RUNTIME
// Strict GPU Poisson demag solves into the device true-DOF vector
// gpu.demag_poisson.poisson_solution; the host gf_potential is never written
// on that lane.  Export the device solution that H_demag was recovered from.
int copy_gpu_poisson_demag_phi_f64(
    const Context &ctx,
    double *out,
    uint64_t out_len,
    std::string &error)
{
    const auto &poisson = ctx.gpu_state.device.demag_poisson;
    const uint64_t rows = poisson.scalar_dof_count;
    if (poisson.poisson_solution == nullptr || rows == 0) {
        error = "GPU Poisson demag scalar potential has not been allocated";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const cudaError_t sync_status = cudaStreamSynchronize(
        reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream));
    std::vector<double> true_dofs(static_cast<size_t>(rows));
    const cudaError_t copy_status = sync_status != cudaSuccess
        ? sync_status
        : cudaMemcpy(
              true_dofs.data(),
              poisson.poisson_solution,
              sizeof(double) * static_cast<size_t>(rows),
              cudaMemcpyDeviceToHost);
    if (copy_status != cudaSuccess) {
        error = std::string("GPU Poisson demag scalar-potential download failed: ") +
            cudaGetErrorString(copy_status);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    record_device_to_host(ctx.transfer_audit.audit, sizeof(double) * rows);

    const auto &mesh = ctx.mesh;
    if (mesh.periodic_reduced_node.size() == static_cast<size_t>(out_len) &&
        ((!ctx.poisson_demag.periodic_potential_reduced_dof.empty() &&
          ctx.poisson_demag.periodic_potential_reduced_dof_count == rows) ||
         mesh.periodic_reduced_node_count == rows)) {
        // Periodic P1 or P2 lane: by the golden invariant, vertex classes occupy
        // [0, mesh.periodic_reduced_node_count) inside reduced potential true_dofs.
        for (uint64_t node = 0; node < out_len; ++node) {
            const uint32_t reduced = mesh.periodic_reduced_node[static_cast<size_t>(node)];
            if (reduced >= rows) {
                error = "GPU Poisson demag periodic scalar-potential lift map is invalid";
                return FULLMAG_FEM_ERR_INVALID;
            }
            out[node] = true_dofs[reduced];
        }
        return FULLMAG_FEM_OK;
    }
    if (mesh.scalar_potential_tie_reduced_node.size() == static_cast<size_t>(out_len) &&
        mesh.scalar_potential_tie_reduced_node_count == rows) {
        // Split-interface tie lane: node-class-reduced P1 potential, lifted to mesh nodes.
        for (uint64_t node = 0; node < out_len; ++node) {
            const uint32_t reduced =
                mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(node)];
            if (reduced >= rows) {
                error = "GPU Poisson demag scalar-potential tie lift map is invalid";
                return FULLMAG_FEM_ERR_INVALID;
            }
            out[node] = true_dofs[reduced];
        }
        return FULLMAG_FEM_OK;
    }
    auto *potential_fes = ctx.poisson_demag.potential_fes;
    if (potential_fes == nullptr ||
        static_cast<uint64_t>(potential_fes->GetTrueVSize()) != rows) {
        error = "GPU Poisson demag scalar potential does not match the potential space: rows=" +
            std::to_string(rows);
        return FULLMAG_FEM_ERR_INVALID;
    }
    mfem::Vector solution(true_dofs.data(), static_cast<int>(rows));
    mfem::GridFunction potential(potential_fes);
    potential.SetFromTrueDofs(solution);
    mfem::Vector nodal_values;
    potential.GetNodalValues(nodal_values);
    if (nodal_values.Size() != static_cast<int>(out_len)) {
        error = "GPU Poisson demag scalar-potential nodal projection size mismatch";
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::memcpy(
        out,
        audited_host_read(nodal_values),
        static_cast<size_t>(sizeof(double) * out_len));
    return FULLMAG_FEM_OK;
}
#endif

int copy_demag_phi_observable_f64(
    const Context &ctx,
    double *out,
    uint64_t out_len,
    std::string &error)
{
    if (!ctx.demag.enabled) {
        error = "demag scalar potential requested but demag is disabled";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const uint64_t expected_len = static_cast<uint64_t>(ctx.mesh.magnetization_dof_count());
    if (out_len != expected_len) {
        error = "demag scalar-potential output length mismatch";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.gpu_state.device.lifecycle.allocated &&
        ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON) {
#if FULLMAG_HAS_CUDA_RUNTIME
        return copy_gpu_poisson_demag_phi_f64(ctx, out, out_len, error);
#else
        error = "GPU Poisson demag scalar potential requires the CUDA runtime";
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }
    if (ctx.demag.realization == FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER) {
        const auto *workspace = ctx.demag_fem_bem.workspace;
        if (workspace == nullptr || workspace->potential_fes == nullptr ||
            workspace->total_potential == nullptr) {
            error = "Fredkin-Koehler demag scalar potential has not been initialized";
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (workspace->total_potential->Size() != workspace->potential_fes->GetTrueVSize()) {
            error = "Fredkin-Koehler demag scalar-potential true-DOF size mismatch";
            return FULLMAG_FEM_ERR_INVALID;
        }

        // FEM/BEM stores the solved potential in true-DOF ordering.  Export
        // the corresponding mesh-node values through the observable ABI.
        mfem::GridFunction potential(workspace->potential_fes.get());
        potential.SetFromTrueDofs(*workspace->total_potential);
        mfem::Vector nodal_values;
        potential.GetNodalValues(nodal_values);
        if (nodal_values.Size() != static_cast<int>(expected_len)) {
            error = "Fredkin-Koehler demag scalar-potential nodal projection size mismatch";
            return FULLMAG_FEM_ERR_INVALID;
        }
        // Vector::Read() returns the device pointer once MFEM runs on CUDA;
        // the host memcpy below needs the host mirror.
        std::memcpy(
            out,
            audited_host_read(nodal_values),
            static_cast<size_t>(sizeof(double) * out_len));
        record_device_to_host(ctx.transfer_audit.audit, sizeof(double) * out_len);
        return FULLMAG_FEM_OK;
    }
    auto *potential = static_cast<mfem::GridFunction *>(ctx.poisson_demag.gf_potential);
    if (potential == nullptr) {
        error = "demag scalar potential has not been initialized";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (potential->Size() == static_cast<int>(expected_len)) {
        const double *source = audited_host_read(*potential);
        std::memcpy(out, source, static_cast<size_t>(sizeof(double) * out_len));
    } else {
        // P1 demag_phi is a mesh-vertex observable. The nonperiodic production
        // solve may use a P2 scalar-potential space with edge DOFs, so export
        // its values at the P1 state/mesh vertices instead of leaking the
        // solver's true-DOF layout through the snapshot ABI.
        mfem::Vector nodal_values;
        potential->GetNodalValues(nodal_values);
        if (nodal_values.Size() != static_cast<int>(expected_len)) {
            error = "demag scalar-potential nodal projection size mismatch: expected " +
                    std::to_string(expected_len) + " but projection has " +
                    std::to_string(nodal_values.Size()) + " values";
            return FULLMAG_FEM_ERR_INVALID;
        }
        // GetNodalValues may leave the projection device-resident on CUDA;
        // read the host mirror, never Vector::Read(), before the host memcpy.
        std::memcpy(
            out,
            audited_host_read(nodal_values),
            static_cast<size_t>(sizeof(double) * out_len));
    }
    record_device_to_host(ctx.transfer_audit.audit, sizeof(double) * out_len);
    return FULLMAG_FEM_OK;
}
#endif

} // namespace

bool context_sync_gpu_magnetization_to_host(Context &ctx, std::string &error)
{
    if (!ctx.gpu_state.device.lifecycle.allocated ||
        ctx.gpu_state.device.residency.source_of_truth != FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH ||
        ctx.gpu_state.device.residency.host_state != FemGpuSyncState::HostStale) {
        return true;
    }
    const bool downloaded = can_use_packed_gpu_transfer(ctx)
        ? gpu_state_download_magnetization_aos_packed(
              ctx.gpu_state.device,
              ctx.state.m_xyz,
              ctx.transfer_audit.audit,
              ctx.gpu_state.cuda.compute_stream,
              error)
        : gpu_state_download_magnetization_aos(
              ctx.gpu_state.device,
              ctx.state.m_xyz,
              ctx.transfer_audit.audit,
              error);
    if (!downloaded) {
        error = "GPU magnetization readback failed: " + error;
        return false;
    }
    return true;
}

int context_copy_field_f64(
    Context &ctx,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len,
    std::string &error)
{
    if (out_xyz == nullptr) {
        error = "output field buffer pointer is null";
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (observable == FULLMAG_FEM_OBSERVABLE_DEMAG_PHI) {
#if FULLMAG_HAS_MFEM_STACK
        return copy_demag_phi_observable_f64(ctx, out_xyz, out_len, error);
#else
        error = "demag scalar potential requires the MFEM stack";
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }

    const uint64_t expected_len = static_cast<uint64_t>(ctx.mesh.magnetization_dof_count()) * 3ull;
    if (out_len != expected_len) {
        error = "output field length mismatch";
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (observable == FULLMAG_FEM_OBSERVABLE_TORQUE) {
        return copy_torque_observable_f64(ctx, out_xyz, out_len, error);
    }

    if (observable == FULLMAG_FEM_OBSERVABLE_TORQUE_STT ||
        observable == FULLMAG_FEM_OBSERVABLE_TORQUE_SOT) {
        const bool prescribed_sot = observable == FULLMAG_FEM_OBSERVABLE_TORQUE_SOT;
        if (prescribed_sot ? !ctx.sot.enabled
                           : !(ctx.stt.slonczewski_enabled || ctx.stt.zhang_li_enabled)) {
            error = "requested direct spin torque is disabled";
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        std::vector<double> values;
        if (ctx.gpu_state.device.lifecycle.allocated) {
#if FULLMAG_HAS_CUDA_RUNTIME
            if (!gpu_copy_direct_spin_torque(ctx, prescribed_sot, values, error)) {
                return FULLMAG_FEM_ERR_INTERNAL;
            }
#else
            error = "GPU direct spin torque requires CUDA runtime support";
            return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
        } else {
            if (ctx.state.m_xyz.size() != expected_len) {
                error = "direct spin torque requires an accepted magnetization";
                return FULLMAG_FEM_ERR_INVALID;
            }
            values.resize(expected_len, 0.0);
            double max_rhs = 0.0;
            if (prescribed_sot) {
                add_sot_rhs_aos(ctx, ctx.state.m_xyz, values, max_rhs,
                    ctx.state.current_time, ctx.zeeman.stage_start_time_s);
            } else {
                add_stt_rhs_aos(ctx, ctx.state.m_xyz, values, max_rhs);
            }
            ctx.frozen_spins.zero_frozen_rhs(values);
        }
        if (values.size() != expected_len) {
            error = "direct spin torque field length mismatch";
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        std::copy(values.begin(), values.end(), out_xyz);
        return FULLMAG_FEM_OK;
    }

    if (const auto *visual_source =
            full_domain_visual_field_source(ctx, observable, expected_len)) {
        const uint64_t bytes = sizeof(double) * out_len;
        record_device_to_host(ctx.transfer_audit.audit, bytes);
        std::memcpy(out_xyz, visual_source->data(), static_cast<size_t>(bytes));
        return FULLMAG_FEM_OK;
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {

        const FemGpuComponentField *gpu_field = nullptr;
        const char *label = nullptr;
        switch (observable) {
            case FULLMAG_FEM_OBSERVABLE_H_EX:
                gpu_field = &ctx.gpu_state.device.fields.h_ex;
                label = "H_ex";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_DEMAG:
                gpu_field = &ctx.gpu_state.device.fields.h_demag;
                label = "H_demag";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_EXT:
                gpu_field = &ctx.gpu_state.device.fields.h_ext;
                label = "H_ext";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_DRIVE:
                gpu_field = &ctx.gpu_state.device.fields.h_drive;
                label = "H_drive";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_ANI:
                gpu_field = &ctx.gpu_state.device.fields.h_ani;
                label = "H_ani";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC:
                gpu_field = &ctx.gpu_state.device.fields.h_cubic_ani;
                label = "H_cubic_ani";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_DMI:
                gpu_field = &ctx.gpu_state.device.fields.h_dmi;
                label = "H_dmi";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_DMI_BULK:
                gpu_field = &ctx.gpu_state.device.fields.h_bulk_dmi;
                label = "H_bulk_dmi";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_OE:
                gpu_field = &ctx.gpu_state.device.fields.h_oe;
                label = "H_oe";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_THERM:
                gpu_field = &ctx.gpu_state.device.fields.h_therm;
                label = "H_therm";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_MEL:
                gpu_field = &ctx.gpu_state.device.fields.h_mel;
                label = "H_mel";
                break;
            case FULLMAG_FEM_OBSERVABLE_H_EFF:
                gpu_field = &ctx.gpu_state.device.fields.h_eff;
                label = "H_eff";
                break;
            default:
                break;
        }

        if (gpu_field != nullptr) {
            if (!ctx.gpu_state.device.fields.accepted_observables_valid) {
                error = "GPU accepted-endpoint observable cache is invalid; refresh a snapshot before reading fields";
                return FULLMAG_FEM_ERR_INVALID;
            }
            if (const auto *static_host =
                    fresh_static_gpu_observable_host_source(ctx, observable, out_len)) {
                std::memcpy(
                    out_xyz,
                    static_host->data(),
                    static_cast<size_t>(sizeof(double) * out_len));
                return FULLMAG_FEM_OK;
            }
            if (static_gpu_observable_is_disabled_zero(ctx, observable)) {
                std::memset(out_xyz, 0, static_cast<size_t>(sizeof(double) * out_len));
                return FULLMAG_FEM_OK;
            }
            auto &tmp = ctx.gpu_state.device.host_download_scratch;
            const bool downloaded = can_use_packed_gpu_transfer(ctx)
                ? gpu_state_download_component_aos_packed(
                      const_cast<FemGpuState &>(ctx.gpu_state.device),
                      *gpu_field,
                      tmp,
                      const_cast<TransferAudit &>(ctx.transfer_audit.audit),
                      ctx.gpu_state.cuda.compute_stream,
                      label,
                      error)
                : gpu_state_download_component_aos(
                      const_cast<FemGpuState &>(ctx.gpu_state.device),
                      *gpu_field,
                      tmp,
                      const_cast<TransferAudit &>(ctx.transfer_audit.audit),
                      label,
                      error);
            if (!downloaded) {
                error = std::string("GPU component download failed: ") + error;
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            if (tmp.size() != static_cast<size_t>(out_len)) {
                error = "GPU component download returned mismatched length";
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            std::memcpy(out_xyz, tmp.data(), static_cast<size_t>(sizeof(double) * out_len));
            return FULLMAG_FEM_OK;
        }
    }

    const std::vector<double> *source = nullptr;
    switch (observable) {
        case FULLMAG_FEM_OBSERVABLE_M:
            source = &ctx.state.m_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_EX:
            source = &ctx.exchange.h_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_DEMAG:
            // Prefer full-domain visual version (includes airbox stray field)
            // when available; fall back to LLG-zeroed version.
            source = (!ctx.demag.h_visual_xyz.empty() &&
                      ctx.demag.h_visual_xyz.size() == static_cast<size_t>(expected_len))
                         ? &ctx.demag.h_visual_xyz
                         : &ctx.demag.h_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_EXT:
            source = &ctx.zeeman.h_ext_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_DRIVE:
            materialize_regional_field_drive(const_cast<Context &>(ctx), ctx.state.current_time);
            source = &ctx.zeeman.h_drive_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_EFF:
            // Prefer full-domain visual version (includes airbox stray field)
            // when available; fall back to LLG-zeroed version.
            source = effective_field_source(ctx, expected_len);
            break;
        case FULLMAG_FEM_OBSERVABLE_H_ANI:
            source = &ctx.anisotropy.h_uniaxial_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_DMI:
            source = &ctx.dmi.h_interfacial_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_MEL:
            source = &ctx.magnetoelastic.h_xyz;
            break;
        // F-12 fix: added observables for cubic anisotropy, bulk DMI, Oersted, thermal
        case FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC:
            source = &ctx.anisotropy.h_cubic_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_DMI_BULK:
            source = &ctx.dmi.h_bulk_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_OE:
            materialize_oersted_field(
                const_cast<Context &>(ctx), ctx.state.current_time);
            source = &ctx.oersted.h_xyz;
            break;
        case FULLMAG_FEM_OBSERVABLE_H_THERM:
            source = &ctx.thermal_brown.h_xyz;
            break;
        default:
            error = "unsupported FEM observable";
            return FULLMAG_FEM_ERR_INVALID;
    }

    if (source == nullptr || source->size() != static_cast<size_t>(out_len)) {
        // Report an error instead of silently returning zeros when the field
        // has not been computed or has a mismatched size.
        if (source == nullptr || source->empty()) {
            error = "requested field has not been computed yet";
        } else {
            error = "field size mismatch: expected " +
                    std::to_string(out_len) + " but field has " +
                    std::to_string(source->size()) + " elements";
        }
        return FULLMAG_FEM_ERR_INVALID;
    }

    const uint64_t bytes = sizeof(double) * out_len;
    record_device_to_host(ctx.transfer_audit.audit, bytes);
    std::memcpy(out_xyz, source->data(), static_cast<size_t>(bytes));
    return FULLMAG_FEM_OK;
}

int context_copy_linearization_field_f64(
    const Context &ctx,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len,
    std::string &error)
{
    if (out_xyz == nullptr) {
        error = "linearization field output buffer pointer is null";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const uint64_t expected_len = static_cast<uint64_t>(ctx.mesh.magnetization_dof_count()) * 3ull;
    if (out_len != expected_len) {
        error = "linearization field output length mismatch";
        return FULLMAG_FEM_ERR_INVALID;
    }

    const std::vector<double> *source = nullptr;
    const FemGpuComponentField *gpu_field = nullptr;
    const char *label = nullptr;
    switch (observable) {
        case FULLMAG_FEM_OBSERVABLE_H_EX:
            source = &ctx.exchange.h_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_ex;
            label = "linearization_H_ex";
            break;
        case FULLMAG_FEM_OBSERVABLE_H_DEMAG:
            source = &ctx.demag.h_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_demag;
            label = "linearization_H_demag";
            break;
        case FULLMAG_FEM_OBSERVABLE_H_EXT:
            source = &ctx.zeeman.h_ext_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_ext;
            label = "linearization_H_ext";
            break;
        case FULLMAG_FEM_OBSERVABLE_H_ANI:
            source = &ctx.anisotropy.h_uniaxial_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_ani;
            label = "linearization_H_anisotropy";
            break;
        case FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC:
            source = &ctx.anisotropy.h_cubic_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_cubic_ani;
            label = "linearization_H_cubic_anisotropy";
            break;
        case FULLMAG_FEM_OBSERVABLE_H_DMI:
            source = &ctx.dmi.h_interfacial_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_dmi;
            label = "linearization_H_dmi";
            break;
        case FULLMAG_FEM_OBSERVABLE_H_DMI_BULK:
            source = &ctx.dmi.h_bulk_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_bulk_dmi;
            label = "linearization_H_bulk_dmi";
            break;
        case FULLMAG_FEM_OBSERVABLE_H_EFF:
            source = &ctx.effective_field.h_xyz;
            gpu_field = &ctx.gpu_state.device.fields.h_eff;
            label = "linearization_H_eff";
            break;
        default:
            error = "linearization field copy supports only H_ex, H_demag, H_ext, H_ani, H_ani_cubic, H_dmi, H_dmi_bulk, and H_eff";
            return FULLMAG_FEM_ERR_INVALID;
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
        if (!ctx.gpu_state.device.fields.accepted_observables_valid) {
            error = "GPU accepted-endpoint observable cache is invalid; refresh a snapshot before reading linearization fields";
            return FULLMAG_FEM_ERR_INVALID;
        }
        auto &tmp = ctx.gpu_state.device.host_download_scratch;
        const bool downloaded = can_use_packed_gpu_transfer(ctx)
            ? gpu_state_download_component_aos_packed(
                  const_cast<FemGpuState &>(ctx.gpu_state.device),
                  *gpu_field,
                  tmp,
                  const_cast<TransferAudit &>(ctx.transfer_audit.audit),
                  ctx.gpu_state.cuda.compute_stream,
                  label,
                  error)
            : gpu_state_download_component_aos(
                  const_cast<FemGpuState &>(ctx.gpu_state.device),
                  *gpu_field,
                  tmp,
                  const_cast<TransferAudit &>(ctx.transfer_audit.audit),
                  label,
                  error);
        if (!downloaded) {
            error = std::string("GPU linearization field download failed: ") + error;
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        if (tmp.size() != static_cast<size_t>(out_len)) {
            error = "GPU linearization field download returned mismatched length";
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        std::memcpy(out_xyz, tmp.data(), static_cast<size_t>(sizeof(double) * out_len));
        return FULLMAG_FEM_OK;
    }
    if (source == nullptr || source->size() != static_cast<size_t>(out_len)) {
        error = "linearization field has not been computed yet";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const uint64_t bytes = sizeof(double) * out_len;
    record_device_to_host(ctx.transfer_audit.audit, bytes);
    std::memcpy(out_xyz, source->data(), static_cast<size_t>(bytes));
    return FULLMAG_FEM_OK;
}

namespace {

bool supports_accepted_state(const Context &ctx, bool has_control, std::string &error)
{
    if (ctx.base_plan.fe_order == 2u) {
        error = "P2 magnetization does not support LLG controller recovery";
        return false;
    }
    const auto integrator = ctx.base_plan.integrator;
    const bool adaptive = ctx.adaptive_dt.enabled;
    const bool thermal = ctx.thermal_brown.temperature > 0.0;
    if (ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE ||
        (adaptive ? integrator != FULLMAG_FEM_INTEGRATOR_RK23_BS
                  : integrator != FULLMAG_FEM_INTEGRATOR_HEUN && integrator != FULLMAG_FEM_INTEGRATOR_RK4) ||
        !(ctx.base_plan.dt_seconds > 0.0) || !std::isfinite(ctx.base_plan.dt_seconds) ||
        (thermal && (adaptive || !ctx.thermal_brown.seed)) || ctx.llb.enabled) {
        error = "accepted-state recovery requires FP64 fixed Heun/RK4 with an explicit seed for noise or deterministic adaptive RK23";
        return false;
    }
    if (accepted_control::extended(ctx) && (!has_control || has_relax_stop_criteria(ctx))) {
        error = "this time-domain stage requires the complete accepted control record and no Relax stop policy";
        return false;
    }
    if (ctx.demag.enabled && (ctx.demag.field_refresh.has_demag_interval_s ||
        (ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_ROBIN &&
         ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET))) {
        error = "accepted-state recovery requires a fresh Robin or Dirichlet demag field at each evaluation";
        return false;
    }
    if (ctx.frozen_spins.enabled() || ctx.mesh.periodic_reduced_node_count != 0 ||
        ctx.oersted.has_cylinder ||
        ctx.oersted.has_explicit_field || ctx.oersted.has_scaled_basis_field ||
        ctx.oersted.has_stage_callback || ctx.stage_transport.has_stage_callback ||
        ctx.tunnel_transport.enabled || ctx.tier2_spin_transport.enabled ||
        ctx.stt.zhang_li_enabled || ctx.stt.slonczewski_enabled || ctx.sot.enabled ||
        ctx.magnetoelastic.enabled || ctx.cpu_mechanics != nullptr ||
        ctx.gpu_mechanics != nullptr || ctx.interlayer_exchange.enabled ||
        ctx.exchange_bias.enabled || ctx.interfacial_anisotropy.enabled) {
        error = "accepted-state recovery is unsupported with stateful interactions, constraints, or stage callbacks";
        return false;
    }
    return true;
}

int restore_accepted_state(
    Context &ctx,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s,
    const accepted_control::TimeRecord *control,
    std::string &error)
{
    if (!supports_accepted_state(ctx, control != nullptr, error)) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (m_xyz == nullptr) {
        error = "accepted-state restore received a null magnetization pointer";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.mesh.n_nodes > std::numeric_limits<uint64_t>::max() / 3u ||
        len != static_cast<uint64_t>(ctx.mesh.n_nodes) * 3u) {
        error = "accepted-state restore magnetization length mismatch";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (accepted_step == 0 || !std::isfinite(accepted_time_s) ||
        !std::isfinite(waveform_origin_time_s) || accepted_time_s <= ctx.state.current_time ||
        waveform_origin_time_s < 0.0 || waveform_origin_time_s > accepted_time_s) {
        error = "accepted-state restore requires a positive step and finite forward time with a valid waveform origin";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.state.step_count != 0) {
        error = "accepted-state restore requires a fresh backend before its first accepted step";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (waveform_origin_time_s != ctx.zeeman.stage_start_time_s) {
        error = "accepted-state restore waveform origin does not match the initialized stage";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!ctx.mesh.magnetic_node_mask.empty() &&
        ctx.mesh.magnetic_node_mask.size() != static_cast<size_t>(ctx.mesh.n_nodes)) {
        error = "accepted-state restore magnetic-node mask size mismatch";
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    std::vector<double> restored_m(m_xyz, m_xyz + static_cast<size_t>(len));
    // Accepted nodes can be 8 epsilon from unit length: the step normalization
    // skips smaller errors. Leave room for a different rounding of the norm.
    constexpr double unit_roundoff_budget = 16.0 * std::numeric_limits<double>::epsilon();
    for (size_t node = 0; node < static_cast<size_t>(ctx.mesh.n_nodes); ++node) {
        const size_t base = node * 3u;
        const double x = restored_m[base];
        const double y = restored_m[base + 1u];
        const double z = restored_m[base + 2u];
        if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z)) {
            error = "accepted-state restore magnetization contains non-finite values";
            return FULLMAG_FEM_ERR_INVALID;
        }
        const bool active = ctx.mesh.magnetic_node_mask.empty() ||
            ctx.mesh.magnetic_node_mask[node] != 0u;
        if (active && std::abs(vector_norm3(x, y, z) - 1.0) > unit_roundoff_budget) {
            error = "accepted-state restore requires bit-preserving unit magnetization on active nodes";
            return FULLMAG_FEM_ERR_INVALID;
        }
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
        const bool uploaded = can_use_packed_gpu_transfer(ctx)
            ? gpu_state_upload_magnetization_aos_packed(
                  ctx.gpu_state.device, restored_m.data(), len, ctx.transfer_audit.audit,
                  ctx.gpu_state.cuda.compute_stream, error)
            : gpu_state_upload_magnetization_aos(
                  ctx.gpu_state.device, restored_m.data(), len, ctx.transfer_audit.audit, error);
        if (!uploaded) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    } else {
        record_host_to_device(ctx.transfer_audit.audit, sizeof(double) * len);
    }

    ctx.state.m_xyz = std::move(restored_m);
    ctx.state.step_count = accepted_step;
    ctx.state.current_time = accepted_time_s;
    ctx.zeeman.stage_start_time_s = waveform_origin_time_s;
    ctx.zeeman.regional_drive_revision += 1u;
    ctx.zeeman.h_drive_materialized = false;
    ctx.relaxation.cached_current_stats_valid = false;
    ctx.relaxation.tangent_plane_prev_direction_xyz.clear();
    ctx.stepper.workspace.fsal_valid = false;
    ctx.adaptive_dt.prev_error_norm = 1.0;
    ctx.adaptive_dt.has_prev_error_norm = false;
    ctx.demag.cache_valid = false;
    ctx.demag.last_refresh_time = -1.0;
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.gpu_state.device.rk.endpoint_valid = false;
    ctx.gpu_state.device.rk.endpoint_consumed = true;
    ctx.gpu_state.device.rk.endpoint_operator_signature = 0;
    ctx.gpu_state.device.fields.accepted_observables_valid = false;
    if (control != nullptr) {
        accepted_control::install(ctx, control->state);
        if (ctx.adaptive_dt.enabled) {
            ctx.adaptive_dt.prev_error_norm = control->prev_error_norm.real();
            ctx.adaptive_dt.has_prev_error_norm = control->has_prev_error_norm.integer() != 0;
        }
        // The next Brown draw belongs to interval_offset + accepted_step.
        ctx.thermal_brown.raw_draw_valid = false;
        ctx.thermal_brown.accepted_interval_index = UINT64_MAX;
        ctx.thermal_brown.last_refresh_time = -1.0;
        ctx.thermal_brown.last_refresh_dt = -1.0;
        ctx.gpu_state.device.fields.h_therm_cache_valid = false;
    }
    return FULLMAG_FEM_OK;
}

} // namespace

int context_restore_accepted_state_v1(
    Context &ctx,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s,
    std::string &error)
{
    if (has_relax_stop_criteria(ctx)) {
        error = "accepted-state V1 cannot restore Relax without the accepted control history required by V2";
        return FULLMAG_FEM_ERR_INVALID;
    }
    return restore_accepted_state(
        ctx, m_xyz, len, accepted_step, accepted_time_s, waveform_origin_time_s, nullptr, error);
}

#if FULLMAG_HAS_MFEM_STACK
namespace {

using accepted_control::Word;

struct CpuPoissonHeader {
    Word step;
    Word potential_dofs;
    Word derivative_size;
};

mfem::Vector *checkpoint_iterate(Context &ctx)
{
    if (!ctx.demag.enabled || ctx.gpu_state.device.lifecycle.allocated ||
        ctx.state.step_count == 0 || has_relax_stop_criteria(ctx)) {
        return nullptr;
    }
    return accepted_poisson_solution(ctx);
}

} // namespace
#endif

int context_export_cpu_poisson_v1(
    Context &ctx,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written,
    std::string &error)
{
    if (written != nullptr) {
        *written = 0;
    }
#if FULLMAG_HAS_MFEM_STACK
    const auto *solution = checkpoint_iterate(ctx);
    const auto &ws = ctx.stepper.workspace;
    if (written == nullptr || solution == nullptr || solution->Size() <= 0 ||
        (ws.fsal_valid && ws.k[0].size() != ctx.state.m_xyz.size())) {
        error = "CPU Poisson checkpoint requires the accepted iterate and a valid derivative size";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const size_t count = static_cast<size_t>(solution->Size());
    const size_t derivative = ws.fsal_valid ? ws.k[0].size() : 0;
    const uint64_t size = sizeof(CpuPoissonHeader) + (count + derivative) * sizeof(Word);
    if (out == nullptr && capacity == 0) {
        *written = size;
        return FULLMAG_FEM_OK;
    }
    if (out == nullptr || capacity < size) {
        error = "CPU Poisson checkpoint buffer is too small";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const CpuPoissonHeader header{
        Word::integer(ctx.state.step_count), Word::integer(count), Word::integer(derivative)};
    std::memcpy(out, &header, sizeof(header));
    const auto *potential = audited_host_read(*solution);
    for (size_t i = 0; i < count + derivative; ++i) {
        const double entry = i < count ? potential[i] : ws.k[0][i - count];
        if (!std::isfinite(entry)) {
            error = "cannot save a non-finite CPU Poisson record";
            return FULLMAG_FEM_ERR_INVALID;
        }
        const Word value = Word::real(entry);
        std::memcpy(out + sizeof(header) + i * sizeof(Word), &value, sizeof(value));
    }
    *written = size;
    return FULLMAG_FEM_OK;
#else
    (void)ctx;
    (void)out;
    (void)capacity;
    error = "CPU Poisson checkpoints require MFEM";
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int context_restore_cpu_poisson_v1(
    Context &ctx,
    const uint8_t *data,
    uint64_t len,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK
    auto *solution = checkpoint_iterate(ctx);
    CpuPoissonHeader header{};
    if (solution == nullptr || solution->Size() <= 0 || data == nullptr || len < sizeof(header)) {
        error = "CPU Poisson restore requires an initialized solve and a complete checkpoint";
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::memcpy(&header, data, sizeof(header));
    const size_t count = static_cast<size_t>(solution->Size());
    const uint64_t derivative = header.derivative_size.integer();
    const auto &tableau = tableau_for_integrator(ctx.base_plan.integrator);
    if (header.step.integer() != ctx.state.step_count || header.potential_dofs.integer() != count ||
        (derivative != 0 && (!tableau.fsal || derivative != ctx.state.m_xyz.size())) ||
        len != sizeof(header) + (count + derivative) * sizeof(Word)) {
        error = "CPU Poisson checkpoint has the wrong step or vector size";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto read = [&](size_t i) {
        Word value{};
        std::memcpy(&value, data + sizeof(header) + i * sizeof(Word), sizeof(value));
        return value.real();
    };
    for (size_t i = 0; i < count + derivative; ++i) {
        if (!std::isfinite(read(i))) {
            error = "CPU Poisson checkpoint contains a non-finite value";
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    auto &ws = ctx.stepper.workspace;
    if (derivative != 0) {
        try {
            stepper_workspace_allocate(ws, ctx.state.m_xyz.size(), tableau.stages);
        } catch (const std::exception &e) {
            error = std::string("cannot restore the RK workspace: ") + e.what();
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        for (size_t i = 0; i < derivative; ++i) {
            ws.k[0][i] = read(count + i);
        }
    }
    ws.fsal_valid = derivative != 0;
    auto *potential = audited_host_write(*solution);
    for (size_t i = 0; i < count; ++i) {
        potential[i] = read(i);
    }
    return FULLMAG_FEM_OK;
#else
    (void)ctx;
    (void)data;
    (void)len;
    error = "CPU Poisson checkpoints require MFEM";
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int context_export_accepted_control_v1(
    const Context &ctx,
    uint64_t accepted_step,
    double accepted_time_s,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written,
    std::string &error)
{
    if (written != nullptr) {
        *written = 0;
    }
    const size_t size = accepted_control::record_size(ctx);
    if (written == nullptr || out == nullptr || capacity < size) {
        error = "accepted control export requires a sufficiently large output buffer and a written length";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!supports_accepted_state(ctx, true, error)) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (accepted_step == 0 || accepted_step != ctx.state.step_count ||
        !std::isfinite(accepted_time_s) || accepted_time_s <= 0.0 || accepted_time_s != ctx.state.current_time) {
        error = "accepted control export requires the current accepted step and absolute time";
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto record = accepted_control::capture_time(ctx);
    if (!accepted_control::valid_time(record, ctx, record.state.binding)) {
        error = "accepted control history is incomplete or invalid";
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::memcpy(out, &record, size);
    *written = size;
    return FULLMAG_FEM_OK;
}

int context_restore_accepted_state_v2(
    Context &ctx,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s,
    const uint8_t *control,
    uint64_t control_len,
    std::string &error)
{
    if (control == nullptr || control_len != accepted_control::record_size(ctx)) {
        error = "accepted-state V2 requires the complete native control record";
        return FULLMAG_FEM_ERR_INVALID;
    }
    accepted_control::TimeRecord record{};
    std::memcpy(&record, control, static_cast<size_t>(control_len));
    const auto expected = accepted_control::binding(ctx, accepted_step, accepted_time_s, waveform_origin_time_s);
    if (!accepted_control::valid_time(record, ctx, expected)) {
        error = "accepted-state V2 control record is invalid or does not match the step, time, or stage policy";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!ctx.adaptive_dt.enabled && record.state.tightenings.integer() == 0 &&
        record.state.dt_s.real() != ctx.base_plan.dt_seconds) {
        error = "accepted-state V2 fixed timestep does not match the initialized plan";
        return FULLMAG_FEM_ERR_INVALID;
    }
    return restore_accepted_state(
        ctx, m_xyz, len, accepted_step, accepted_time_s, waveform_origin_time_s, &record, error);
}

int context_upload_magnetization_f64(
    Context &ctx,
    const double *m_xyz,
    uint64_t len,
    std::string &error)
{
    if (m_xyz == nullptr) {
        error = "input magnetization pointer is null";
        return FULLMAG_FEM_ERR_INVALID;
    }

    const uint64_t expected_len = static_cast<uint64_t>(ctx.mesh.magnetization_dof_count()) * 3ull;
    if (len != expected_len) {
        error = "input magnetization length mismatch";
        return FULLMAG_FEM_ERR_INVALID;
    }

    std::vector<double> uploaded_m(m_xyz, m_xyz + static_cast<size_t>(len));
    if (!project_static_periodic_aos_checked(ctx, uploaded_m, error)) {
        error = "upload_magnetization: periodic projection failed: " + error;
        return FULLMAG_FEM_ERR_INVALID;
    }
    // The RF basis and stationarity evidence must use exactly the supplied
    // coefficients on both P1 and P2, also for a single uniform material.
    // Keep initial texture preparation separate from this exact handoff.
    const bool valid = !ctx.mesh.geometry_edges.empty()
        ? mapped_dg0_handoff_controls_valid(ctx, uploaded_m, error)
        : (ctx.base_plan.fe_order == 2u
            ? validate_p2_magnetization_input(ctx, uploaded_m, error)
            : normalize_active_magnetization_aos(ctx, uploaded_m, error));
    if (!valid) {
        error = "upload_magnetization: " + error;
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.gpu_state.device.lifecycle.allocated) {
        const bool uploaded = can_use_packed_gpu_transfer(ctx)
            ? gpu_state_upload_magnetization_aos_packed(
                  ctx.gpu_state.device,
                  uploaded_m.data(),
                  static_cast<uint64_t>(uploaded_m.size()),
                  ctx.transfer_audit.audit,
                  ctx.gpu_state.cuda.compute_stream,
                  error)
            : gpu_state_upload_magnetization_aos(
                  ctx.gpu_state.device,
                  uploaded_m.data(),
                  static_cast<uint64_t>(uploaded_m.size()),
                  ctx.transfer_audit.audit,
                  error);
        if (!uploaded) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    } else {
        record_host_to_device(ctx.transfer_audit.audit, sizeof(double) * len);
    }
    ctx.state.m_xyz = std::move(uploaded_m);
    ctx.relaxation.cached_current_stats_valid = false;
    ctx.relaxation.tangent_plane_prev_direction_xyz.clear();
    ctx.stepper.workspace.fsal_valid = false;
    ctx.adaptive_dt.prev_error_norm = 1.0;
    ctx.adaptive_dt.has_prev_error_norm = false;
    ctx.demag.cache_valid = false;
    ctx.demag.last_refresh_time = -1.0;
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.tunnel_transport.has_valid_solution = false;
    ctx.tunnel_transport.unit_potential_valid = false;
    if (ctx.tunnel_transport.gpu != nullptr &&
        !gpu_tunnel_transport_invalidate_solution(ctx, error)) {
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    gpu_demag_fem_bem_predictor_invalidate(ctx);

#if FULLMAG_HAS_MFEM_STACK
    if (ctx.demag_fem_bem.workspace != nullptr) {
        ctx.demag_fem_bem.workspace->fresh_initial_guess_required = true;
    }
    if (strict_gpu_demag_upload_path(ctx)) {
        ctx.thermal_brown.sigma = 0.0;
        std::fill(ctx.thermal_brown.h_xyz.begin(), ctx.thermal_brown.h_xyz.end(), 0.0);
        ctx.thermal_brown.last_refresh_time = -1.0;
        ctx.thermal_brown.last_refresh_dt = -1.0;
        return FULLMAG_FEM_OK;
    }

    // FND-004 fix: delegate H_eff assembly to compute_effective_fields_for_magnetization
    // so that all terms (exchange, demag, external, anisotropy, cubic anisotropy,
    // interfacial DMI, bulk DMI, Oersted, magnetoelastic) are included after upload.
    // Thermal noise is intentionally excluded because it is refreshed in the RHS path.
    if (!ctx.mfem_context.ready) {
        if (ctx.exchange.enabled || ctx.demag.enabled || ctx.anisotropy.uniaxial_enabled ||
            ctx.anisotropy.cubic_enabled || ctx.dmi.interfacial_enabled ||
            ctx.dmi.rotated_interfacial_enabled ||
            ctx.dmi.bulk_enabled || ctx.oersted.has_cylinder || ctx.oersted.has_explicit_field ||
            ctx.magnetoelastic.enabled || ctx.stt.zhang_li_enabled ||
            ctx.stt.slonczewski_enabled || ctx.thermal_brown.temperature > 0.0 ||
            ctx.llb.enabled) {
            error = "upload_magnetization: MFEM context is not initialized for enabled field terms";
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fill_zero_vector_field(ctx.exchange.h_xyz, ctx.mesh.magnetization_dof_count());
        fill_zero_vector_field(ctx.demag.h_xyz, ctx.mesh.magnetization_dof_count());
        if (ctx.zeeman.has_external_field) {
            if (ctx.zeeman.h_ext_xyz.size() != ctx.state.m_xyz.size()) {
                error = "upload_magnetization: external field size mismatch";
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            ctx.effective_field.h_xyz = ctx.zeeman.h_ext_xyz;
        } else {
            fill_zero_vector_field(ctx.effective_field.h_xyz, ctx.mesh.magnetization_dof_count());
        }
        if (!project_static_periodic_aos_checked(
                ctx, ctx.effective_field.h_xyz, error)) {
            error = "upload_magnetization: effective-field periodic projection failed: " + error;
            return FULLMAG_FEM_ERR_INVALID;
        }
    } else {
        std::string heff_error;
        if (!compute_effective_fields_for_magnetization(
                ctx,
                ctx.state.m_xyz,
                ctx.state.current_time,
                ctx.exchange.h_xyz,
                ctx.demag.h_xyz,
                ctx.effective_field.h_xyz,
                nullptr,   // exchange_energy - not needed on upload
                nullptr,   // demag_energy - not needed on upload
                false,     // allow_interrupt
                nullptr,   // timings
                heff_error)) {
            error = "upload_magnetization: H_eff refresh failed: " + heff_error;
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }
#else
    if (!ctx.exchange.enabled) {
        fill_zero_vector_field(ctx.exchange.h_xyz, ctx.mesh.magnetization_dof_count());
    }
    if (!ctx.demag.enabled) {
        fill_zero_vector_field(ctx.demag.h_xyz, ctx.mesh.magnetization_dof_count());
    }
    // Non-MFEM fallback: compose H_eff from available cached fields.
    if (ctx.zeeman.has_external_field) {
        ctx.effective_field.h_xyz = ctx.zeeman.h_ext_xyz;
        for (size_t i = 0; i < ctx.effective_field.h_xyz.size(); ++i) {
            ctx.effective_field.h_xyz[i] += ctx.exchange.h_xyz[i] + ctx.demag.h_xyz[i];
        }
    } else {
        ctx.effective_field.h_xyz = ctx.exchange.h_xyz;
        for (size_t i = 0; i < ctx.effective_field.h_xyz.size(); ++i) {
            ctx.effective_field.h_xyz[i] += ctx.demag.h_xyz[i];
        }
    }
#endif

    // Thermal noise is refreshed in the RHS/effective-field path, not on upload.
    ctx.thermal_brown.sigma = 0.0;
    std::fill(ctx.thermal_brown.h_xyz.begin(), ctx.thermal_brown.h_xyz.end(), 0.0);
    ctx.thermal_brown.last_refresh_time = -1.0;
    ctx.thermal_brown.last_refresh_dt = -1.0;

    if (ctx.gpu_state.device.lifecycle.allocated) {
        if (!gpu_state_upload_effective_fields_aos(
                ctx.gpu_state.device,
                ctx.exchange.h_xyz.data(),
                ctx.demag.h_xyz.data(),
                ctx.zeeman.h_ext_xyz.data(),
                ctx.effective_field.h_xyz.data(),
                static_cast<uint64_t>(ctx.effective_field.h_xyz.size()),
                ctx.transfer_audit.audit,
                error)) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        if (!gpu_state_upload_local_vector_fields_aos(
                ctx.gpu_state.device,
                ctx.anisotropy.h_uniaxial_xyz.data(),
                ctx.anisotropy.h_cubic_xyz.data(),
                ctx.dmi.h_interfacial_xyz.data(),
                ctx.dmi.h_bulk_xyz.data(),
                ctx.oersted.h_basis_per_ampere_xyz.data(),
                ctx.oersted.h_xyz.data(),
                ctx.thermal_brown.h_xyz.data(),
                ctx.magnetoelastic.h_xyz.data(),
                static_cast<uint64_t>(ctx.effective_field.h_xyz.size()),
                ctx.transfer_audit.audit,
                error)) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }

    return FULLMAG_FEM_OK;
}

} // namespace fullmag::fem
