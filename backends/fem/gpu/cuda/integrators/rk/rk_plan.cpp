/*
 * GPU CUDA RK planning source contract.
 *
 * This source owns GPU RK planning helpers, device-resident readiness checks,
 * STT thickness fallback geometry, and GPU-side plan metadata for stage
 * execution. It does not own Context construction, CPU explicit RK stages, MFEM runtime lifecycle, interaction physics, or C ABI entrypoints.
 */

#include "gpu/cuda/integrators/rk/rk.hpp"

#include "context.hpp"
#include "gpu/cuda/demag_poisson/poisson.hpp"
#include "gpu/cuda/exchange/exchange_plan.hpp"
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include "gpu/cuda/transport/tunnel_barrier_robin_gpu.hpp"
#include "gpu/cuda/transport/tier2_spin_transport_gpu.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <limits>

namespace fullmag::fem {

namespace {

bool has_local_field_operator(const Context &ctx)
{
    return ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled ||
        ctx.dmi.bulk_enabled ||
        ctx.zeeman.has_external_field ||
        ctx.anisotropy.uniaxial_enabled || ctx.anisotropy.cubic_enabled ||
        ctx.magnetoelastic.enabled || gpu_mechanics_is_active(ctx) ||
        ctx.oersted.has_cylinder || ctx.oersted.has_explicit_field ||
        ctx.oersted.has_scaled_basis_field ||
        (ctx.tunnel_transport.enabled && ctx.tunnel_transport.oersted_enabled) ||
        ctx.thermal_brown.temperature > 0.0 ||
        ctx.llb.enabled;
}

bool has_direct_torque_operator(const Context &ctx)
{
    return ctx.stt.slonczewski_enabled || ctx.stt.zhang_li_enabled || ctx.sot.enabled ||
           gpu_mechanics_has_barnett_direct_torque(ctx) ||
           (ctx.tunnel_transport.enabled && ctx.tunnel_transport.interface_stt_enabled) ||
           (ctx.tier2_spin_transport.enabled && ctx.tier2_spin_transport.apply_torque_in_rk);
}

// The linear-solve bit follows the realization the device Poisson workspace
// resolved, not the requested Krylov policy (docs/physics/0997).
uint64_t demag_linear_solve_operator(const Context &ctx)
{
    return gpu_demag_is_direct(gpu_demag_poisson_linear_solver(ctx))
        ? FEM_GPU_OPERATOR_DIRECT_SOLVE
        : FEM_GPU_OPERATOR_PRECONDITIONER;
}

} // namespace

uint64_t gpu_rk_required_operator_mask(const Context &ctx)
{
    uint64_t mask =
        FEM_GPU_OPERATOR_LLG_RHS |
        FEM_GPU_OPERATOR_RK_STEPPER |
        FEM_GPU_OPERATOR_REDUCTIONS;
    if (ctx.exchange.enabled) {
        mask |= FEM_GPU_OPERATOR_EXCHANGE;
    }
    if (has_local_field_operator(ctx)) {
        mask |= FEM_GPU_OPERATOR_LOCAL_FIELDS;
    }
    if (has_direct_torque_operator(ctx)) {
        mask |= FEM_GPU_OPERATOR_DIRECT_TORQUES;
    }
    if (ctx.demag.enabled) {
        mask |=
            FEM_GPU_OPERATOR_DEMAG_RHS |
            FEM_GPU_OPERATOR_DEMAG_SOLVE |
            FEM_GPU_OPERATOR_DEMAG_RECOVERY |
            demag_linear_solve_operator(ctx);
    }
    if (gpu_mechanics_is_active(ctx)) {
        mask |= gpu_mechanics_required_operator_mask(ctx);
    }
    return mask;
}

uint32_t gpu_rk_stage_count(fullmag_fem_integrator integrator)
{
    return gpu_state_stage_count(integrator);
}

double gpu_rk_resolve_slonczewski_thickness(const Context &ctx)
{
    if (ctx.stt.free_layer_thickness > 0.0 &&
        std::isfinite(ctx.stt.free_layer_thickness)) {
        return ctx.stt.free_layer_thickness;
    }

    const double jx = ctx.stt.current_density_am2[0];
    const double jy = ctx.stt.current_density_am2[1];
    const double jz = ctx.stt.current_density_am2[2];
    const double j_norm = std::sqrt(jx * jx + jy * jy + jz * jz);
    const size_t expected_coord_len = static_cast<size_t>(ctx.mesh.n_nodes) * 3u;
    if (!(j_norm > 0.0) || !std::isfinite(j_norm) ||
        ctx.mesh.nodes_xyz.size() != expected_coord_len) {
        return 0.0;
    }

    const double ax = jx / j_norm;
    const double ay = jy / j_norm;
    const double az = jz / j_norm;
    const double hmax_floor =
        ctx.base_plan.hmax > 0.0 && std::isfinite(ctx.base_plan.hmax) ? ctx.base_plan.hmax : 1.0e-30;
    const double *coords_ptr = ctx.mesh.nodes_xyz.empty() ? nullptr : ctx.mesh.nodes_xyz.data();
    const uint8_t *mask_ptr =
        ctx.mesh.magnetic_node_mask.empty() ? nullptr : ctx.mesh.magnetic_node_mask.data();
    const double first_x = expected_coord_len >= 3u ? ctx.mesh.nodes_xyz[0u] : 0.0;
    const double first_y = expected_coord_len >= 3u ? ctx.mesh.nodes_xyz[1u] : 0.0;
    const double first_z = expected_coord_len >= 3u ? ctx.mesh.nodes_xyz[2u] : 0.0;
    const double last_x = expected_coord_len >= 3u ? ctx.mesh.nodes_xyz[expected_coord_len - 3u] : 0.0;
    const double last_y = expected_coord_len >= 3u ? ctx.mesh.nodes_xyz[expected_coord_len - 2u] : 0.0;
    const double last_z = expected_coord_len >= 3u ? ctx.mesh.nodes_xyz[expected_coord_len - 1u] : 0.0;

    auto &cache = ctx.gpu_state.device.slonczewski_thickness_cache;
    if (cache.valid &&
        cache.mesh_nodes == ctx.mesh.n_nodes &&
        cache.coords_ptr == coords_ptr &&
        cache.coords_len == expected_coord_len &&
        cache.mask_ptr == mask_ptr &&
        cache.mask_len == ctx.mesh.magnetic_node_mask.size() &&
        cache.first_coord_x == first_x &&
        cache.first_coord_y == first_y &&
        cache.first_coord_z == first_z &&
        cache.last_coord_x == last_x &&
        cache.last_coord_y == last_y &&
        cache.last_coord_z == last_z &&
        cache.hmax == hmax_floor &&
        cache.axis_x == ax &&
        cache.axis_y == ay &&
        cache.axis_z == az) {
        return cache.thickness;
    }

    double min_proj = std::numeric_limits<double>::infinity();
    double max_proj = -std::numeric_limits<double>::infinity();
    bool any = false;
    for (size_t node = 0; node < static_cast<size_t>(ctx.mesh.n_nodes); ++node) {
        if (!ctx.mesh.magnetic_node_mask.empty() && ctx.mesh.magnetic_node_mask[node] == 0u) {
            continue;
        }
        const size_t base = node * 3u;
        const double proj =
            ctx.mesh.nodes_xyz[base + 0u] * ax +
            ctx.mesh.nodes_xyz[base + 1u] * ay +
            ctx.mesh.nodes_xyz[base + 2u] * az;
        if (!std::isfinite(proj)) {
            return 0.0;
        }
        min_proj = std::min(min_proj, proj);
        max_proj = std::max(max_proj, proj);
        any = true;
    }

    const double resolved = !any
        ? std::max(hmax_floor, 1.0e-30)
        : std::max(max_proj - min_proj, std::max(hmax_floor, 1.0e-30));
    cache.valid = true;
    cache.mesh_nodes = ctx.mesh.n_nodes;
    cache.coords_ptr = coords_ptr;
    cache.coords_len = expected_coord_len;
    cache.mask_ptr = mask_ptr;
    cache.mask_len = ctx.mesh.magnetic_node_mask.size();
    cache.first_coord_x = first_x;
    cache.first_coord_y = first_y;
    cache.first_coord_z = first_z;
    cache.last_coord_x = last_x;
    cache.last_coord_y = last_y;
    cache.last_coord_z = last_z;
    cache.hmax = hmax_floor;
    cache.axis_x = ax;
    cache.axis_y = ay;
    cache.axis_z = az;
    cache.thickness = resolved;
    cache.compute_count += 1;
    return resolved;
}

GpuRkPlan gpu_rk_plan_device_resident(const Context &ctx, std::string &reason)
{
    GpuRkPlan plan{};
    plan.stage_count = gpu_rk_stage_count(ctx.base_plan.integrator);
    plan.required_operator_mask = gpu_rk_required_operator_mask(ctx);
    plan.resolved_unknown_operator_mask = plan.required_operator_mask;

    if (!ctx.mesh.geometry_edges.empty() || !ctx.mesh.geometry_points_m.empty()) {
        reason = "Mapped FEM GPU RK requires qualified operators for the entire stage. fallback=none";
        return plan;
    }
    if (ctx.frozen_spins.enabled() &&
        (ctx.gpu_state.device.mesh_regions.frozen_mask == nullptr ||
         ctx.gpu_state.device.mesh_regions.frozen_node_count != ctx.mesh.n_nodes)) {
        reason = "GPU RK frozen spins requires canonical target-node mask on device";
        return plan;
    }
    if (!ctx.gpu_state.device.lifecycle.allocated) {
        reason = "GPU RK device-resident path requires allocated FemGpuState";
        return plan;
    }
    if (ctx.gpu_state.device.lifecycle.node_count != ctx.mesh.n_nodes ||
        ctx.gpu_state.device.lifecycle.dof_len != static_cast<uint64_t>(ctx.mesh.n_nodes) * 3ull) {
        reason = "GPU RK device-resident path requires FemGpuState dimensions to match Context";
        return plan;
    }
    if (ctx.stt.slonczewski_enabled && !ctx.stt.active_node_mask.empty() &&
        (ctx.gpu_state.device.mesh_regions.stt_active_node_mask == nullptr ||
         ctx.gpu_state.device.mesh_regions.stt_active_node_count != ctx.mesh.n_nodes)) {
        reason = "GPU RK Slonczewski STT requires the canonical target-node mask on device";
        return plan;
    }
    if ((ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled) &&
        (!ctx.gpu_state.device.dmi_csr.interfacial.uploaded ||
            ctx.gpu_state.device.dmi_csr.interfacial.rows !=
                static_cast<uint64_t>(ctx.mesh.n_nodes))) {
        reason = "GPU RK device-resident path requires device-resident CSR operator for interfacial DMI";
        return plan;
    }
    if (ctx.dmi.bulk_enabled &&
        (!ctx.gpu_state.device.dmi_csr.bulk.uploaded ||
            ctx.gpu_state.device.dmi_csr.bulk.rows !=
                static_cast<uint64_t>(ctx.mesh.n_nodes))) {
        reason = "GPU RK device-resident path requires device-resident CSR operator for bulk DMI";
        return plan;
    }
    if (ctx.magnetoelastic.enabled && !gpu_mechanics_is_active(ctx)) {
        const uint64_t per_node_strain_len = static_cast<uint64_t>(ctx.mesh.n_nodes) * 6ull;
        if (ctx.magnetoelastic.uniform_strain && ctx.magnetoelastic.strain_voigt.size() < 6u) {
            reason = "GPU RK device-resident path requires magnetoelastic strain data";
            return plan;
        }
        if (!ctx.magnetoelastic.uniform_strain &&
            static_cast<uint64_t>(ctx.magnetoelastic.strain_voigt.size()) != per_node_strain_len) {
            reason = "GPU RK device-resident path requires 6 magnetoelastic strain Voigt values per node";
            return plan;
        }
        if (!ctx.magnetoelastic.uniform_strain &&
            (!ctx.gpu_state.device.magnetoelastic.strain_uploaded ||
                ctx.gpu_state.device.magnetoelastic.strain_voigt_len != per_node_strain_len)) {
            reason = "GPU RK device-resident path requires device-resident per-node magnetoelastic strain";
            return plan;
        }
    }
    if (gpu_mechanics_is_active(ctx) &&
        (ctx.gpu_state.device.fields.h_mel.x == nullptr ||
         ctx.gpu_state.device.fields.h_mel.y == nullptr ||
         ctx.gpu_state.device.fields.h_mel.z == nullptr)) {
        reason = "GPU RK device-resident bidirectional mechanics requires device H_mel buffers";
        return plan;
    }
    if (gpu_mechanics_has_barnett_direct_torque(ctx) &&
        !ctx.material_fields.alpha_field.empty() &&
        ctx.gpu_state.device.materials.alpha == nullptr) {
        reason = "GPU RK Barnett torque requires device-resident alpha when alpha_field is set";
        return plan;
    }
    if ((ctx.oersted.has_cylinder || ctx.oersted.has_explicit_field ||
         ctx.oersted.has_scaled_basis_field) &&
        ctx.oersted.h_xyz.empty()) {
        reason = "GPU RK device-resident path requires precomputed Oersted field data";
        return plan;
    }
    if (ctx.oersted.has_scaled_basis_field &&
        (ctx.oersted.h_basis_per_ampere_xyz.empty() ||
         ctx.gpu_state.device.fields.h_oe_basis_per_ampere.x == nullptr)) {
        reason = "GPU RK device-resident path requires uploaded Oersted scaled basis field";
        return plan;
    }
    if (ctx.thermal_brown.temperature > 0.0 && ctx.thermal_brown.seed == 0) {
        reason = "GPU RK device-resident path requires deterministic thermal seed for device thermal field";
        return plan;
    }
    if (ctx.llb.enabled) {
        if (ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
            reason = "GPU RK Brillouin-Landau LLB requires FP64 precision";
            return plan;
        }
        if (!ctx.gpu_state.device.materials.tc_uploaded ||
            ctx.gpu_state.device.materials.tc == nullptr ||
            ctx.gpu_state.device.materials.ms == nullptr) {
            reason = "GPU RK Brillouin-Landau LLB requires uploaded device Tc and Ms fields";
            return plan;
        }
        if (ctx.llb.enable_thermal_noise && ctx.llb.thermal_seed == 0) {
            reason = "GPU RK stochastic LLB requires a non-zero deterministic thermal_seed";
            return plan;
        }
    }
    if (ctx.thermal_brown.temperature > 0.0 &&
        ctx.material_fields.runtime.has_value() &&
        (!ctx.gpu_state.device.mesh_metrics.ms_weighted_node_volumes_uploaded ||
         ctx.gpu_state.device.mesh_metrics.ms_weighted_node_volumes == nullptr)) {
        reason = "GPU RK device-resident path requires uploaded variational Ms-weighted nodal moments";
        return plan;
    }
    if (ctx.stt.zhang_li_enabled &&
        (!ctx.gpu_state.device.mesh_geometry.uploaded ||
            ctx.gpu_state.device.mesh_geometry.element_count != ctx.mesh.n_elements)) {
        reason = "GPU RK device-resident path requires device-resident mesh geometry for Zhang-Li STT";
        return plan;
    }
    if (ctx.stt.zhang_li_enabled && !ctx.stt.active_element_mask.empty() &&
        (ctx.gpu_state.device.mesh_regions.stt_active_element_mask == nullptr ||
            ctx.gpu_state.device.mesh_regions.stt_active_element_count != ctx.mesh.n_elements)) {
        reason = "GPU RK Zhang-Li STT requires the canonical target-element mask on device";
        return plan;
    }
    if (ctx.stt.slonczewski_enabled && gpu_rk_resolve_slonczewski_thickness(ctx) <= 0.0) {
        reason = "GPU RK device-resident path requires explicit or geometry-derived Slonczewski free-layer thickness";
        return plan;
    }
    if (ctx.sot.enabled) {
        if (ctx.gpu_state.device.materials.ms == nullptr ||
            ctx.gpu_state.device.materials.alpha == nullptr) {
            reason = "GPU RK prescribed SOT requires device-resident Ms and alpha";
            return plan;
        }
        if (!ctx.sot.active_node_mask.empty() &&
            (ctx.gpu_state.device.mesh_regions.sot_active_node_mask == nullptr ||
                ctx.gpu_state.device.mesh_regions.sot_active_node_count !=
                    static_cast<uint64_t>(ctx.mesh.n_nodes))) {
            reason = "GPU RK prescribed SOT requires the canonical target-node mask on device";
            return plan;
        }
    }
    if (ctx.tunnel_transport.enabled && !gpu_tunnel_transport_ready(ctx)) {
        reason = "GPU RK device-resident MTJ tunnel transport requires initialized CUDA + cuDSS tunnel transport resources";
        return plan;
    }
    if (ctx.tier2_spin_transport.enabled && !gpu_tier2_spin_transport_ready(ctx)) {
        reason = "GPU RK device-resident Tier-2 spin transport requires initialized CUDA + cuDSS resources";
        return plan;
    }
    if (ctx.frozen_spins.enabled()) {
        if (ctx.gpu_state.device.mesh_regions.frozen_mask == nullptr ||
            ctx.gpu_state.device.mesh_regions.frozen_node_count != static_cast<uint64_t>(ctx.mesh.n_nodes)) {
            reason = "GPU RK device-resident path requires uploaded frozen spins mask on device";
            return plan;
        }
    }
    const bool integrator_supported =
        ctx.base_plan.integrator == FULLMAG_FEM_INTEGRATOR_HEUN ||
        ctx.base_plan.integrator == FULLMAG_FEM_INTEGRATOR_RK4 ||
        ctx.base_plan.integrator == FULLMAG_FEM_INTEGRATOR_RK23_BS ||
        ctx.base_plan.integrator == FULLMAG_FEM_INTEGRATOR_RK45_DP54;
    if (!integrator_supported) {
        reason = "GPU RK device-resident path currently supports Heun, RK4, RK23, and RK45 only";
        return plan;
    }

    std::string exchange_reason;
    if (ctx.exchange.enabled) {
        const auto exchange_plan = gpu_exchange_plan_stage_exchange(ctx, exchange_reason);
        plan.stage_exchange_device_resident = exchange_plan.stage_exchange_device_resident;
        plan.exchange_operator_mode = exchange_plan.operator_mode;
    } else {
        plan.stage_exchange_device_resident = true;
        plan.exchange_operator_mode = "disabled";
    }
    if (ctx.demag.enabled) {
#if FULLMAG_HAS_MFEM_STACK
        if (ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_HYBRID_CPU_POISSON) {
            plan.demag_operator_mode = "hybrid_cpu_poisson";
            plan.hypre_execution_policy = "host";
            plan.demag_residency = "host_device_roundtrip";
            plan.execution_class = FemGpuExecutionClass::HybridCpuPoisson;
        } else {
            plan.demag_operator_mode = gpu_demag_poisson_operator_mode(ctx);
            plan.hypre_execution_policy = gpu_demag_poisson_hypre_policy(ctx);
            plan.demag_residency = gpu_demag_poisson_ready(ctx) ? "device" : "unavailable";
            plan.uses_gpu_poisson = gpu_demag_poisson_ready(ctx);
            if (!plan.uses_gpu_poisson) {
                reason = "GPU RK strict demag requires device_hypre_poisson workspace";
                return plan;
            }
        }
#else
        reason = "GPU RK demag requires MFEM stack";
        return plan;
#endif
    }
    if (ctx.exchange.enabled && !plan.stage_exchange_device_resident) {
#if FULLMAG_HAS_CUDA_RUNTIME
    plan.uses_cuda_kernels = true;
    plan.allows_exchange_host_sync = true;
    reason =
        "GPU RK device-resident path has CUDA kernel call sites but is not enabled "
        "until stage H_ex is recomputed device-resident (" + exchange_reason +
        ") and CUDA/MFEM parity is verified";
#else
    reason = exchange_reason;
#endif
    return plan;
    }

    plan.enabled = true;
    plan.uses_cuda_kernels = true;
    plan.allows_exchange_host_sync = false;
    const uint64_t hybrid_host_mask =
        plan.execution_class == FemGpuExecutionClass::HybridCpuPoisson
        ? FEM_GPU_OPERATOR_DEMAG_RHS |
            FEM_GPU_OPERATOR_DEMAG_SOLVE |
            FEM_GPU_OPERATOR_DEMAG_RECOVERY |
            FEM_GPU_OPERATOR_PRECONDITIONER
        : 0;
    plan.resolved_host_operator_mask = hybrid_host_mask;
    plan.resolved_device_operator_mask = plan.required_operator_mask & ~hybrid_host_mask;
    plan.resolved_unknown_operator_mask = 0;
    if (plan.execution_class == FemGpuExecutionClass::Unknown) {
        plan.execution_class = FemGpuExecutionClass::DeviceResident;
    }
    reason.clear();
    return plan;
}

bool gpu_rk_plan_is_strict_device_resident(
    const GpuRkPlan &plan,
    std::string &reason)
{
    if (!plan.enabled) {
        if (reason.empty()) {
            reason = "strict FEM GPU execution plan is disabled";
        }
        return false;
    }
    if (plan.execution_class == FemGpuExecutionClass::HybridCpuPoisson) {
        reason = "strict FEM GPU execution rejects explicit hybrid_cpu_poisson compatibility mode";
        return false;
    }
    if (plan.execution_class != FemGpuExecutionClass::DeviceResident) {
        reason = "strict FEM GPU execution requires device_resident execution class";
        return false;
    }
    if (plan.resolved_unknown_operator_mask != 0) {
        reason = "strict FEM GPU execution has unresolved required operators";
        return false;
    }
    if (plan.resolved_host_operator_mask != 0) {
        reason = "strict FEM GPU execution rejects host operator apply or preconditioner";
        return false;
    }
    if (plan.required_operator_mask == 0 ||
        plan.resolved_device_operator_mask != plan.required_operator_mask) {
        reason = "strict FEM GPU execution requires every required operator on device";
        return false;
    }
    reason.clear();
    return true;
}

bool gpu_rk_strict_transfer_audit_is_clean(
    const fullmag_fem_transfer_audit &transfer,
    std::string &reason)
{
    if (transfer.hot_loop_compute_h2d_bytes != 0 ||
        transfer.hot_loop_compute_d2h_bytes != 0 ||
        transfer.hot_loop_compute_host_sync_count != 0) {
        reason = "strict FEM GPU execution rejected hot-loop compute host transfer or synchronization";
        return false;
    }
    reason.clear();
    return true;
}

#if !FULLMAG_HAS_CUDA_RUNTIME
bool gpu_rk_device_resident_step(
    Context &ctx,
    const ExplicitTableau &tableau,
    double dt_seconds,
    fullmag_fem_step_stats &stats,
    std::string &reason)
{
    (void)ctx;
    (void)tableau;
    (void)dt_seconds;
    stats = {};
    reason = "GPU RK device-resident step requires CUDA runtime support";
    return false;
}

#endif

} // namespace fullmag::fem
