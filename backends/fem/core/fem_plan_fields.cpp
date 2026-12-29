/*
 * FEM plan-fields core source contract.
 *
 * This source owns base native FEM plan validation, scalar base-plan runtime
 * import, and mesh cardinality import into FemMeshRuntimeState: magnetization
 * fe_order policy, timestep, hmax, precision, airbox factor, and explicit
 * integrator selection. It does not import mesh geometry, material fields, state vectors, field buffers, runtime devices, or interactions.
 */

#include "core/fem_plan_fields.hpp"

#include "context.hpp"

#include <cmath>
#include <limits>
#include <string>

namespace fullmag::fem {

namespace {

bool is_supported_integrator(fullmag_fem_integrator integrator) {
    switch (integrator) {
        case FULLMAG_FEM_INTEGRATOR_HEUN:
        case FULLMAG_FEM_INTEGRATOR_RK4:
        case FULLMAG_FEM_INTEGRATOR_RK23_BS:
        case FULLMAG_FEM_INTEGRATOR_RK45_DP54:
            return true;
        default:
            return false;
    }
}

bool validate_quadratic_plan(
    const Context &ctx, const fullmag_fem_plan_desc &plan, std::string &error)
{
    if (!plan.mfem_device_string || std::string(plan.mfem_device_string) != "cpu" ||
        plan.gpu_device_index != -1 || plan.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED ||
        ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE ||
        plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
        error = "P2 magnetization requires explicit CPU execution and double precision";
        return false;
    }
    if (plan.use_consistent_mass != 0) {
        error = "P2 magnetization requires lumped mass in the positive Bernstein basis";
        return false;
    }
    if (plan.enable_demag &&
        plan.demag_realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET &&
        plan.demag_realization != FULLMAG_FEM_DEMAG_AIRBOX_ROBIN) {
        error = "P2 magnetization requires Dirichlet or Robin airbox demagnetization";
        return false;
    }
    const bool spatial_material =
        plan.ms_field_len || plan.a_field_len || plan.alpha_field_len ||
        plan.ku_field_len || plan.ku2_field_len || plan.anisotropy_axis_x_field_len ||
        plan.anisotropy_axis_y_field_len || plan.anisotropy_axis_z_field_len ||
        plan.kc1_field_len ||
        plan.kc2_field_len || plan.kc3_field_len;
    if (plan.ms_element_field_len || plan.a_element_field_len) {
        const auto count = plan.mesh.cell_types_len;
        if (!plan.mesh.geometry_edges_len || !plan.mesh.cell_markers ||
            plan.mesh.cell_markers_len != count || !plan.ms_element_field || !plan.a_element_field ||
            plan.ms_element_field_len != count || plan.a_element_field_len != count) {
            error = "Mapped DG0 requires both complete cell fields and explicit markers";
            return false;
        }
        // Validate the values after the mesh and material spans are imported.
        // Never index a borrowed span until its descriptor is validated.
    }
    if (plan.has_interfacial_dmi || plan.has_bulk_dmi || ctx.dmi.rotated_interfacial_enabled ||
        plan.dind_field_len || plan.dbulk_field_len) {
        error = "P2 magnetization does not support DMI";
        return false;
    }
    if (spatial_material || plan.has_uniaxial_anisotropy || plan.has_cubic_anisotropy ||
        plan.has_zhang_li_stt || plan.has_slonczewski_stt || plan.has_prescribed_sot ||
        plan.has_oersted_cylinder || plan.oersted_field_len || plan.has_magnetoelastic ||
        plan.temperature != 0.0 || plan.regional_field_drive_count ||
        plan.frozen_mask_len || plan.frozen_reference_len || ctx.llb.enabled ||
        ctx.material_fields.allow_zero_ms || ctx.material_fields.has_exchange_stiffness_perp ||
        ctx.material_fields.has_exchange_normal || !ctx.material_fields.A_perp_field.empty() ||
        !ctx.material_fields.exchange_normal_x_field.empty()) {
        error = "P2 magnetization requires scalar or mapped DG0 material, exchange, uniform field and airbox demagnetization";
        return false;
    }
    return true;
}

} // namespace

bool initialize_base_plan_fields(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error) {
    if (plan.mesh.abi_version != FULLMAG_FEM_MESH_DESC_ABI_VERSION ||
        plan.mesh.struct_size != sizeof(fullmag_fem_mesh_desc)) {
        error = "FEM mesh descriptor ABI version/size mismatch";
        return false;
    }
    if (plan.mesh.nodes_xyz_len == 0 || plan.mesh.nodes_xyz_len % 3u != 0u) {
        error = "FEM mesh must contain at least one node";
        return false;
    }
    if (plan.mesh.cell_types_len == 0) {
        error = "FEM mesh must contain at least one cell";
        return false;
    }
    if (plan.mesh.nodes_xyz_len / 3u > std::numeric_limits<uint32_t>::max() ||
        plan.mesh.cell_types_len > std::numeric_limits<uint32_t>::max() ||
        plan.mesh.facet_types_len > std::numeric_limits<uint32_t>::max()) {
        error = "FEM mesh cardinality exceeds native 32-bit runtime limits";
        return false;
    }
    if (plan.mesh.nodes_xyz == nullptr) {
        error = "FEM mesh nodes pointer is null";
        return false;
    }
    if (plan.mesh.cell_types == nullptr || plan.mesh.cell_offsets == nullptr ||
        plan.mesh.cell_nodes == nullptr) {
        error = "FEM mesh typed cell connectivity pointer is null";
        return false;
    }
    if (plan.dt_seconds <= 0.0) {
        error = "FEM time step must be positive";
        return false;
    }
    if (plan.fe_order != 1u && plan.fe_order != 2u) {
        error = "native FEM magnetization requires fe_order = 1 or 2. Requested fe_order = " +
                std::to_string(plan.fe_order);
        return false;
    }
    if (plan.fe_order == 2u && !validate_quadratic_plan(ctx, plan, error)) {
        return false;
    }
    if (plan.mesh.geometry_edges || plan.mesh.geometry_edges_len ||
        plan.mesh.geometry_points_m || plan.mesh.geometry_points_m_len) {
        // The mapped P1 and P2 lanes share the same restricted material/device
        // contract. Geometry order never selects the order of magnetization.
        if (plan.fe_order == 1u && !validate_quadratic_plan(ctx, plan, error)) {
            error = "Mapped CPU magnetization shares the P2 restrictions. " + error;
            return false;
        }
        const auto &material = plan.material;
        const bool constant_beta = plan.robin_beta_mode == 1 || plan.robin_beta_mode == 2 ||
            (plan.robin_beta_mode == 3 && std::isfinite(plan.robin_beta_factor) &&
             plan.robin_beta_factor > 0.);
        if (plan.enable_exchange != 1 || plan.has_external_field != 1 ||
            plan.enable_demag != 1 || plan.field_refresh.has_demag_interval_s ||
            plan.mel_strain_len || plan.stt_active_node_mask_len || plan.stt_active_element_mask_len ||
            plan.sot_active_node_mask_len || !std::isfinite(material.saturation_magnetisation) ||
            !(material.saturation_magnetisation > 0.) ||
            !std::isfinite(material.exchange_stiffness) || !(material.exchange_stiffness > 0.) ||
            !std::isfinite(plan.external_field_am[0]) || !std::isfinite(plan.external_field_am[1]) ||
            !std::isfinite(plan.external_field_am[2]) ||
            (plan.demag_realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN && !constant_beta)) {
            error = "Mapped CPU requires positive material defaults, a uniform field and fresh "
                    "Dirichlet or constant Robin airbox Poisson. fallback=none";
            return false;
        }
    }
    if (!is_supported_integrator(plan.integrator)) {
        error = "native FEM plan requested an unsupported explicit RK integrator";
        return false;
    }

    ctx.mesh.n_nodes = static_cast<uint32_t>(plan.mesh.nodes_xyz_len / 3u);
    ctx.mesh.n_elements = static_cast<uint32_t>(plan.mesh.cell_types_len);
    ctx.mesh.n_boundary_faces = static_cast<uint32_t>(plan.mesh.facet_types_len);
    ctx.base_plan.fe_order = plan.fe_order;
    ctx.base_plan.hmax = plan.hmax;
    ctx.base_plan.dt_seconds = plan.dt_seconds;
    ctx.adaptive_dt.current_dt = plan.dt_seconds;
    ctx.base_plan.air_box_factor = plan.air_box_factor;
    ctx.base_plan.precision = plan.precision;
    ctx.base_plan.integrator = plan.integrator;
    ctx.base_plan.precession_enabled =
        plan.has_precession_enabled == 0 ? true : plan.precession_enabled != 0;
    return true;
}

} // namespace fullmag::fem
