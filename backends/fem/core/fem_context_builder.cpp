/*
 * FEM Context builder source contract.
 *
 * This source owns the construction sequence for a native FEM Context from the
 * C ABI plan. It composes core plan import, interaction plan import, runtime
 * setup, device metadata, demag initialization, initial effective-field refresh,
 * and GPU-state bootstrap. It does not own the individual import helpers,
 * runtime lifecycle internals, device policy, integrator stage mechanics, or
 * interaction physics.
 */

#include "core/fem_context_builder.hpp"

#include "context.hpp"
#include "core/fem_field_buffers.hpp"
#include "core/fem_material_fields.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_mesh.hpp"
#include "core/fem_plan_fields.hpp"
#include "core/fem_state.hpp"
#include "cpu/mfem/interactions/anisotropy.hpp"
#include "cpu/mfem/interactions/demag.hpp"
#include "cpu/mfem/interactions/dmi.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/exchange.hpp"
#include "cpu/mfem/interactions/frozen_spins.hpp"
#include "cpu/mfem/interactions/magnetoelastic.hpp"
#include "cpu/mfem/interactions/oersted.hpp"
#include "cpu/mfem/interactions/stt.hpp"
#include "cpu/mfem/interactions/sot.hpp"
#include "cpu/mfem/interactions/thermal_brown.hpp"
#include "cpu/mfem/interactions/zeeman.hpp"
#include "cpu/mfem/integrators/adaptive_dt.hpp"
#include "cpu/mfem/integrators/llb_integrator.hpp"
#include "cpu/mfem/integrators/rk_step_transaction.hpp"
#include "cpu/mfem/runtime/aos_field.hpp"
#include "cpu/mfem/runtime/field_refresh.hpp"
#include "gpu/cuda/runtime/gpu_state_runtime.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/stage_completion.hpp"
#include "fem_memory_trace.hpp"

#include <cmath>
#include <cstdlib>
#include <memory>
#include <new>

namespace fullmag::fem {

bool build_context_from_plan(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error,
    const uint32_t *canonical_boundary_marker)
{
    fem_memory_trace_phase("builder:enter");
    bool release_free_heap_after_setup = true;
    if (!resolve_fem_malloc_trim_enabled(
            std::getenv(kFemMallocTrimEnv), release_free_heap_after_setup, error)) {
        return false;
    }
    if (!initialize_base_plan_fields(ctx, plan, error)) {
        return false;
    }
    if (!initialize_field_refresh_plan_fields(ctx, plan.field_refresh, error)) {
        return false;
    }
    if (!validate_relax_stop_config(plan.relax_stop, error)) {
        return false;
    }
    initialize_stage_completion_state(ctx, plan.relax_stop);
    initialize_exchange_plan_fields(ctx, plan);
    initialize_demag_plan_fields(ctx, plan);
#if FULLMAG_HAS_MFEM_STACK
    if (canonical_boundary_marker != nullptr) {
        ctx.poisson_demag.boundary_marker = static_cast<int64_t>(*canonical_boundary_marker);
    }
#else
    (void)canonical_boundary_marker;
#endif
    initialize_zeeman_plan_fields(ctx, plan);
    if (!copy_regional_field_drive_plan(ctx, plan, error)) {
        return false;
    }
    if (!initialize_magnetic_mesh_plan_fields(ctx, plan, canonical_boundary_marker, error)) {
        return false;
    }
    fem_memory_trace_phase("builder:mesh_imported");
    fem_memory_trace_stat("builder:mesh_imported", "nodes", ctx.mesh.n_nodes);
    fem_memory_trace_stat("builder:mesh_imported", "elements", ctx.mesh.n_elements);
    if (!validate_supported_physics_topology(ctx, plan, error)) {
        return false;
    }
    const bool is_elastic_only = is_elastic_only_plan(plan, ctx.dmi.rotated_interfacial_enabled);
    if (is_elastic_only) {
        ctx.mesh.magnetic_element_mask.assign(static_cast<size_t>(ctx.mesh.n_elements), 0u);
        ctx.mesh.magnetic_node_mask.assign(static_cast<size_t>(ctx.mesh.n_nodes), 0u);
    } else {
        initialize_magnetic_masks(ctx);
        if (!validate_magnetic_mesh_has_active_region(ctx, error)) {
            return false;
        }
    }

    initialize_anisotropy_plan_fields(ctx, plan);
    initialize_dmi_plan_fields(ctx, plan);
    if (!validate_material_field_spans(plan, error)) {
        return false;
    }
    initialize_material_plan_fields(ctx, plan);
    if (!initialize_stt_plan_fields(ctx, plan, error)) {
        return false;
    }
    if (!initialize_sot_plan_fields(ctx, plan, error)) {
        return false;
    }

    initialize_mfem_device_plan_fields(ctx, plan);

    if (!validate_material_fields(ctx, error)) {
        return false;
    }
    if (!ctx.mesh.geometry_edges.empty() && !ctx.material_fields.Ms_element_field.empty()) {
        const auto &ms = ctx.material_fields.Ms_element_field;
        const auto &a = ctx.material_fields.A_element_field;
        if (ms.size() != ctx.mesh.cell_markers.size() || a.size() != ms.size()) {
            error = "Mapped DG0 material extent mismatch";
            return false;
        }
        for (std::size_t e = 0; e < ms.size(); ++e) {
            const bool active = ctx.mesh.cell_markers[e] != 0;
            if (!std::isfinite(ms[e]) || !std::isfinite(a[e]) ||
                (active ? !(ms[e] > 0. && a[e] > 0.) : ms[e] != 0. || a[e] != 0.)) {
                error = "Mapped DG0 requires positive Ms and A in magnetic cells and zeros in air";
                return false;
            }
        }
    }

    if (!initialize_material_runtime(ctx, error)) {
        return false;
    }

    if (!normalize_anisotropy_axes(ctx, error)) {
        return false;
    }

    if (!initialize_adaptive_dt_plan_fields(ctx, plan, error)) {
        return false;
    }

#if FULLMAG_HAS_MFEM_STACK
    PreparedMfemMagnetization prepared;
    if (plan.fe_order == 2u && !prepare_quadratic_magnetization(ctx, prepared, error)) {
        return false;
    }
#else
    if (!ctx.mesh.geometry_edges.empty()) {
        error = "Mapped magnetic FEM requires the native MFEM stack. fallback=none";
        return false;
    }
    if (plan.fe_order == 2u) {
        error = "P2 magnetization requires the native MFEM stack";
        return false;
    }
#endif
    if (!initialize_state_plan_fields(ctx, plan, error)) {
        return false;
    }
    if (!initialize_frozen_spins_plan_fields(ctx, plan, error)) {
        return false;
    }
    if (ctx.frozen_spins.enabled()) {
        ctx.frozen_spins.project_onto_reference(ctx.state.m_xyz);
    }
    if (!std::isfinite(plan.stage_start_time_s) || plan.stage_start_time_s < 0.0) {
        error = "stage_start_time_s must be finite and non-negative";
        return false;
    }
    ctx.state.current_time = plan.stage_start_time_s;

    // P1 thermal noise needs vertex dual volumes at startup. P2 publishes
    // magnetic row sums directly from the assembled Bernstein mass matrix.
    if (plan.fe_order == 1u && !compute_node_volumes(ctx, &error)) return false;

    initialize_uniform_zeeman_field(ctx);
    initialize_context_field_buffers(ctx);

    if (!initialize_oersted_plan_fields(ctx, plan, error)) {
        return false;
    }

    initialize_thermal_brown_plan_fields(ctx, plan);

    if (!validate_llb_plan_fields(ctx, error)) {
        return false;
    }

    context_populate_device_info(ctx);
    if (!ctx.mesh.scalar_potential_tie_pairs.empty() && ctx.demag.enabled &&
        (ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
         ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE)) {
#if FULLMAG_HAS_MFEM_STACK
        const bool has_device_hypre_poisson =
            ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON;
#else
        const bool has_device_hypre_poisson = false;
#endif
        if (!has_device_hypre_poisson) {
            error =
                "touching_split_interface scalar-potential tie demag on FEM GPU requires gpu_demag_mode=DEVICE_HYPRE_POISSON; fallback=none";
            return false;
        }
    }

    initialize_magnetoelastic_plan_fields(ctx, plan);

    if (!validate_elementwise_ms_runtime_support(ctx, error)) {
        return false;
    }
    if (!ctx.base_plan.precession_enabled && has_relax_stop_criteria(ctx) &&
        !validate_elementwise_ms_relaxation_support(ctx, error)) {
        return false;
    }

    if (!validate_periodic_plan_compatibility(ctx, error)) {
        return false;
    }

    fem_memory_trace_phase("builder:plan_fields_ready");
#if FULLMAG_HAS_MFEM_STACK
    const bool mfem_ready = plan.fe_order == 2u
        ? context_initialize_mfem(ctx, error, &prepared)
        : context_initialize_mfem(ctx, error);
    if (!mfem_ready) {
        return false;
    }
    fem_memory_trace_phase("builder:mfem_ready");
    // Mixed P1 uses MFEM's assembled magnetic mass row sums as the canonical
    // nodal integration weights. Project the drive only after that publication
    // so the basis is both topology-safe and normalized on the same weights.
    if (!project_regional_field_drive_bases(ctx, error)) {
        return false;
    }
    if (!is_elastic_only) {
        if (!initialize_demag_runtime(ctx, error)) {
            return false;
        }
        fem_memory_trace_phase("builder:demag_runtime_ready");
        if (!refresh_initial_effective_field_from_plan(ctx, plan, error)) {
            return false;
        }
    }
    context_populate_device_info(ctx);
    if (!ctx.mesh.scalar_potential_tie_pairs.empty() && ctx.demag.enabled &&
        (ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
         ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE)) {
#if FULLMAG_HAS_MFEM_STACK
        const bool has_device_hypre_poisson =
            ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON;
#else
        const bool has_device_hypre_poisson = false;
#endif
        if (!has_device_hypre_poisson) {
            error =
                "touching_split_interface scalar-potential tie demag on FEM GPU requires gpu_demag_mode=DEVICE_HYPRE_POISSON; fallback=none";
            return false;
        }
    }
#else
    if (!project_regional_field_drive_bases(ctx, error)) {
        return false;
    }
#endif
    if (!initialize_context_gpu_state(ctx, error)) {
        return false;
    }
    fem_memory_trace_phase("builder:gpu_state_ready");
    rk_step_transaction_reset_workspace(ctx.stepper.workspace);
    ctx.stepper.workspace.attempt_checkpoint.reset();
    if (ctx.adaptive_dt.enabled &&
        (ctx.base_plan.integrator == FULLMAG_FEM_INTEGRATOR_RK23_BS ||
         ctx.base_plan.integrator == FULLMAG_FEM_INTEGRATOR_RK45_DP54)) {
        try {
            ctx.stepper.workspace.attempt_checkpoint =
                std::make_unique<RkAttemptCacheSnapshot>(ctx, false);
            ctx.stepper.transaction_telemetry.attempt_cache_allocation_count += 1;
        } catch (const std::bad_alloc &) {
            error = "RK attempt cache checkpoint allocation failed during setup";
            return false;
        }
        if (!ctx.stepper.workspace.attempt_checkpoint->prepare(error)) {
            return false;
        }
    }
    try {
        rk_step_transaction_prepare_workspace(ctx);
    } catch (const std::bad_alloc &) {
        error = "RK step transaction journal allocation failed during setup";
        return false;
    }
    fem_memory_trace_phase("builder:done");
    if (release_free_heap_after_setup) {
        // Freed setup temporaries stay resident in glibc arenas until trimmed.
        fem_release_free_heap("setup");
    }
    return true;
}

} // namespace fullmag::fem
