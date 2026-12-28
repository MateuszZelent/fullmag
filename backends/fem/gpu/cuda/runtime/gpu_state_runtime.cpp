/*
 * GPU CUDA state-runtime source contract.
 *
 * This source owns GPU-state bootstrap, runtime coefficient upload, host-resident
 * fallback metadata, and teardown coordination when bootstrap fails. It does not choose MFEM devices, assemble exchange operators, execute RK stages, or own state I/O.
 */

#include "gpu/cuda/runtime/gpu_state_runtime.hpp"

#include "context.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include "gpu/cuda/demag_poisson/poisson.hpp"
#include "gpu/cuda/interactions/dmi/dmi_csr_operator.hpp"
#include "gpu/cuda/reductions/object_average.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include "gpu/cuda/interactions/zeeman/regional_field_kernels.cuh"
#include "gpu/cuda/transfer/snapshot_pool.hpp"

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <vector>

namespace fullmag::fem {

bool gpu_state_requires_tetrahedral_mesh_geometry(const Context &ctx)
{
    return ctx.stt.zhang_li_enabled;
}

namespace {

bool gpu_bootstrap_failed(Context &ctx, std::string &error) {
    const std::string preserved_error = error;
#if FULLMAG_HAS_MFEM_STACK
    context_destroy_mfem(ctx);
#endif
    gpu_state_destroy(ctx.gpu_state.device);
    gpu_performance_reset(ctx.gpu_state.performance_counters);
    error = preserved_error;
    return false;
}

} // namespace

bool initialize_context_gpu_state(Context &ctx, std::string &error) {
    bool allocate_gpu_state = false;
#if FULLMAG_HAS_CUDA_RUNTIME
    allocate_gpu_state = ctx.mfem_device.device_info_cache.is_gpu_enabled != 0;
#endif
    gpu_performance_reset(ctx.gpu_state.performance_counters);
    // The operator-only CUDA qualification is independent of stage admission.
    // In particular, P1 magnetization does not imply a straight-sided mesh.
    if ((!ctx.mesh.geometry_edges.empty() || !ctx.mesh.geometry_points_m.empty()) &&
        (ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
         ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE)) {
        error = "Mapped FEM GPU stages are not qualified. fallback=none";
        return gpu_bootstrap_failed(ctx, error);
    }
    if (allocate_gpu_state && ctx.base_plan.fe_order == 2u) {
        error = "P2 magnetization is only available on the CPU";
        return gpu_bootstrap_failed(ctx, error);
    }
    // The host lane also publishes residency metadata through this entry point.
    if (!gpu_state_initialize(
            ctx.gpu_state.device,
            ctx.mesh.magnetization_dof_count(),
            ctx.base_plan.integrator,
            allocate_gpu_state,
            ctx.demag.enabled,
            ctx.state.m_xyz.data(),
            static_cast<uint64_t>(ctx.state.m_xyz.size()),
            ctx.transfer_audit.audit,
            error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (ctx.gpu_state.device.lifecycle.allocated) {
        const uint64_t element_count = ctx.material_fields.runtime.has_value()
            ? static_cast<uint64_t>(ctx.material_fields.runtime->realization().element_count())
            : static_cast<uint64_t>(ctx.mesh.n_elements);
        if (!prepare_membership_shape(
                ctx.gpu_state.device.reductions.object_average,
                ctx.mesh.n_nodes,
                element_count,
                ctx.transfer_audit.audit,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    }
    gpu_performance_configure(
        ctx.gpu_state.performance_counters,
        allocate_gpu_state,
        allocate_gpu_state
            ? FULLMAG_FEM_GPU_EXECUTION_UNKNOWN
            : FULLMAG_FEM_GPU_EXECUTION_CPU,
        0u,
        static_cast<uint32_t>(ctx.base_plan.integrator),
        allocate_gpu_state ? ctx.mfem_device.gpu_device_index : -1);
#if FULLMAG_HAS_CUDA_RUNTIME
    if (ctx.gpu_state.device.lifecycle.allocated) {
        ctx.gpu_state.cuda.snapshot_pool = std::make_shared<FemGpuSnapshotPoolState>();
        if (!initialize_gpu_snapshot_pool(
                *ctx.gpu_state.cuda.snapshot_pool,
                ctx.gpu_state.device.lifecycle.node_count,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    }
#endif
#if FULLMAG_HAS_MFEM_STACK
    if ((ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
         ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) &&
        !ctx.gpu_state.device.lifecycle.allocated) {
        error =
            "strict FEM GPU demag requires an MFEM GPU device before FemGpuState demag buffers can be allocated";
        return gpu_bootstrap_failed(ctx, error);
    }
#endif
    std::vector<double> dg0_effective_ms;
    const double *upload_ms_ptr = ctx.material_fields.Ms_field.data();
    uint64_t upload_ms_len = static_cast<uint64_t>(ctx.material_fields.Ms_field.size());
    if (ctx.gpu_state.device.lifecycle.allocated && ctx.material_fields.runtime &&
        ctx.material_fields.runtime->has_elementwise_ms() &&
        !ctx.exchange.mfem.use_consistent_mass) {
        const auto w_ms = ctx.material_fields.runtime->ms_weighted_nodal_mass();
        const auto &volumes = !ctx.integration_weights.mfem_lumped_mass.empty()
            ? ctx.integration_weights.mfem_lumped_mass
            : ctx.mesh.node_volumes;
        const auto controls = ctx.gpu_state.device.lifecycle.node_count;
        if (!controls || w_ms.size() != controls || volumes.size() != controls) {
            error = "FEM GPU DG0 moment and volume counts must match magnetic controls. fallback=none";
            return gpu_bootstrap_failed(ctx, error);
        }
        dg0_effective_ms.assign(controls, ctx.material_fields.material.saturation_magnetisation);
        for (size_t i = 0; i < controls; ++i) {
            if (volumes[i] > 0.0) {
                dg0_effective_ms[i] = w_ms[i] > 0.0 ? (w_ms[i] / volumes[i]) : 0.0;
            }
        }
        upload_ms_ptr = dg0_effective_ms.data();
        upload_ms_len = controls;
    }
    if (!gpu_state_upload_runtime_coefficients(
            ctx.gpu_state.device,
            ctx.mesh.node_volumes.data(),
            static_cast<uint64_t>(ctx.mesh.node_volumes.size()),
            upload_ms_ptr,
            upload_ms_len,
            ctx.material_fields.material.saturation_magnetisation,
            ctx.material_fields.A_field.data(),
            static_cast<uint64_t>(ctx.material_fields.A_field.size()),
            ctx.material_fields.material.exchange_stiffness,
            ctx.material_fields.alpha_field.data(),
            static_cast<uint64_t>(ctx.material_fields.alpha_field.size()),
            ctx.material_fields.material.damping,
            ctx.material_fields.Ku_field.data(),
            static_cast<uint64_t>(ctx.material_fields.Ku_field.size()),
            ctx.material_fields.Ku2_field.data(),
            static_cast<uint64_t>(ctx.material_fields.Ku2_field.size()),
            ctx.anisotropy.uniaxial_axis_x_field.data(),
            static_cast<uint64_t>(ctx.anisotropy.uniaxial_axis_x_field.size()),
            ctx.anisotropy.uniaxial_axis[0],
            ctx.anisotropy.uniaxial_axis_y_field.data(),
            static_cast<uint64_t>(ctx.anisotropy.uniaxial_axis_y_field.size()),
            ctx.anisotropy.uniaxial_axis[1],
            ctx.anisotropy.uniaxial_axis_z_field.data(),
            static_cast<uint64_t>(ctx.anisotropy.uniaxial_axis_z_field.size()),
            ctx.anisotropy.uniaxial_axis[2],
            ctx.material_fields.Dind_field.data(),
            static_cast<uint64_t>(ctx.material_fields.Dind_field.size()),
            ctx.material_fields.Dbulk_field.data(),
            static_cast<uint64_t>(ctx.material_fields.Dbulk_field.size()),
            ctx.material_fields.Kc1_field.data(),
            static_cast<uint64_t>(ctx.material_fields.Kc1_field.size()),
            ctx.material_fields.Kc2_field.data(),
            static_cast<uint64_t>(ctx.material_fields.Kc2_field.size()),
            ctx.material_fields.Kc3_field.data(),
            static_cast<uint64_t>(ctx.material_fields.Kc3_field.size()),
            ctx.mesh.magnetic_node_mask.data(),
            static_cast<uint64_t>(ctx.mesh.magnetic_node_mask.size()),
            ctx.mesh.periodic_reduced_node.data(),
            static_cast<uint64_t>(ctx.mesh.periodic_reduced_node.size()),
            ctx.mesh.periodic_representative_nodes.data(),
            static_cast<uint64_t>(ctx.mesh.periodic_representative_nodes.size()),
            ctx.transfer_audit.audit,
            error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (ctx.gpu_state.device.lifecycle.allocated &&
        ctx.material_fields.runtime.has_value()) {
        const auto ms_weighted_mass =
            ctx.material_fields.runtime->ms_weighted_nodal_mass();
        if (!gpu_state_upload_ms_weighted_node_volumes(
                ctx.gpu_state.device,
                ms_weighted_mass.empty() ? nullptr : ms_weighted_mass.data(),
                static_cast<uint64_t>(ms_weighted_mass.size()),
                ctx.transfer_audit.audit,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    }
    if (ctx.gpu_state.device.lifecycle.allocated && ctx.llb.enabled) {
        if (!gpu_state_upload_llb_tc_field(
                ctx.gpu_state.device,
                ctx.llb.tc_field.empty() ? nullptr : ctx.llb.tc_field.data(),
                static_cast<uint64_t>(ctx.llb.tc_field.size()),
                ctx.llb.curie_temperature_k,
                ctx.transfer_audit.audit,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    }
    if (ctx.gpu_state.device.lifecycle.allocated && ctx.material_fields.allow_zero_ms) {
        const size_t n = static_cast<size_t>(ctx.mesh.n_nodes);
        std::vector<uint8_t> active_nonzero_ms(n, 0u);
        const double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
        for (size_t i = 0; i < n; ++i) {
            const bool is_mag = ctx.mesh.magnetic_node_mask.empty() ||
                ctx.mesh.magnetic_node_mask[i] != 0u;
            const bool is_frozen = ctx.frozen_spins.enabled() &&
                i < ctx.frozen_spins.mask().size() &&
                ctx.frozen_spins.mask()[i] != 0u;
            const double ms_i = (i < ctx.material_fields.Ms_field.size())
                ? ctx.material_fields.Ms_field[i]
                : uniform_ms;
            if (is_mag && !is_frozen && ms_i > 0.0) {
                active_nonzero_ms[i] = 1u;
            }
        }
        if (!gpu_state_upload_active_nonzero_ms_mask(
                ctx.gpu_state.device,
                active_nonzero_ms.data(),
                static_cast<uint64_t>(active_nonzero_ms.size()),
                ctx.transfer_audit.audit,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    }
    // Keep Slonczewski STT and prescribed SOT target-node masks in independent
    // device slots so enabling both modules never aliases one mask onto the
    // other.
    if (!gpu_state_upload_stt_target_mask(
            ctx.gpu_state.device,
            ctx.stt.active_node_mask.empty() ? nullptr : ctx.stt.active_node_mask.data(),
            static_cast<uint64_t>(ctx.stt.active_node_mask.size()),
            ctx.transfer_audit.audit,
            error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (!gpu_state_upload_sot_target_mask(
            ctx.gpu_state.device,
            ctx.sot.active_node_mask.empty() ? nullptr : ctx.sot.active_node_mask.data(),
            static_cast<uint64_t>(ctx.sot.active_node_mask.size()),
            ctx.transfer_audit.audit,
            error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (!gpu_state_upload_stt_element_mask(
            ctx.gpu_state.device,
            ctx.stt.active_element_mask.empty() ? nullptr : ctx.stt.active_element_mask.data(),
            static_cast<uint64_t>(ctx.stt.active_element_mask.size()),
            static_cast<uint64_t>(ctx.mesh.n_elements),
            ctx.transfer_audit.audit,
            error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (ctx.frozen_spins.enabled()) {
        if (!gpu_state_upload_frozen_spins(
                ctx.gpu_state.device,
                ctx.mesh.magnetic_node_mask.data(),
                static_cast<uint64_t>(ctx.mesh.magnetic_node_mask.size()),
                ctx.frozen_spins.mask().data(),
                static_cast<uint64_t>(ctx.frozen_spins.mask().size()),
                ctx.frozen_spins.reference().data(),
                static_cast<uint64_t>(ctx.frozen_spins.reference().size()),
                ctx.transfer_audit.audit,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    } else {
        if (!gpu_state_upload_frozen_spins(
                ctx.gpu_state.device,
                nullptr,
                0,
                nullptr,
                0,
                nullptr,
                0,
                ctx.transfer_audit.audit,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    }
    if (ctx.magnetoelastic.enabled && !ctx.magnetoelastic.uniform_strain &&
        !ctx.magnetoelastic.strain_voigt.empty()) {
        if (!gpu_state_upload_magnetoelastic_strain(
                ctx.gpu_state.device,
                ctx.magnetoelastic.strain_voigt.data(),
                static_cast<uint64_t>(ctx.magnetoelastic.strain_voigt.size()),
                ctx.transfer_audit.audit,
                error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
    }
    if (gpu_state_requires_tetrahedral_mesh_geometry(ctx) &&
        !gpu_state_upload_mesh_geometry(
            ctx.gpu_state.device,
            ctx.mesh.nodes_xyz.data(),
            static_cast<uint64_t>(ctx.mesh.nodes_xyz.size()),
            ctx.mesh.cell_nodes.data(),
            static_cast<uint64_t>(ctx.mesh.cell_nodes.size()),
            ctx.mesh.magnetic_element_mask.data(),
            static_cast<uint64_t>(ctx.mesh.magnetic_element_mask.size()),
            ctx.transfer_audit.audit,
            error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
#if FULLMAG_HAS_MFEM_STACK
    if (!context_upload_mfem_exchange_to_gpu_state(ctx, error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (!context_upload_mfem_dmi_to_gpu_state(ctx, error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (!gpu_demag_poisson_initialize(ctx, error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
    if (ctx.gpu_state.device.lifecycle.allocated) {
        bool &always_solve = ctx.gpu_state.device.rk.demag_always_solve;
        if (!resolve_demag_diagnostic_flag(
                kDemagAlwaysSolveEnv, std::getenv(kDemagAlwaysSolveEnv), always_solve, error)) {
            return gpu_bootstrap_failed(ctx, error);
        }
        if (always_solve) {
            std::fprintf(
                stderr,
                "fullmag: %s is on: FEM GPU RK steps never keep the current demagnetizing field\n",
                kDemagAlwaysSolveEnv);
        }
    }
#endif
    if (!gpu_state_upload_effective_fields_aos(
            ctx.gpu_state.device,
            ctx.exchange.h_xyz.data(),
            ctx.demag.h_xyz.data(),
            ctx.zeeman.h_ext_xyz.data(),
            ctx.effective_field.h_xyz.data(),
            static_cast<uint64_t>(ctx.effective_field.h_xyz.size()),
            ctx.transfer_audit.audit,
            error)) {
        return gpu_bootstrap_failed(ctx, error);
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
        return gpu_bootstrap_failed(ctx, error);
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_regional_field_drive_upload(ctx, error)) {
        return gpu_bootstrap_failed(ctx, error);
    }
#endif
    return true;
}

void set_gpu_step_profile(Context &ctx, bool enabled)
{
    auto &timings = ctx.gpu_state.rk_phase_timings;
    timings.override_configured = true;
    timings.override_enabled = enabled;
    timings.configured = false;
}

} // namespace fullmag::fem
