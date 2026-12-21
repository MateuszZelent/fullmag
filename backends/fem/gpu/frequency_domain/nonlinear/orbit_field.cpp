#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_material_fields.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/orbit_field.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/orbit_field_linear.cuh"
#include "gpu/frequency_domain/nonlinear/orbit_field_linear.hpp"
#include "cpu/mfem/interactions/local_anisotropy_jacobian.hpp"
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/cuda/runtime/gpu_state_runtime.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <exception>
#include <limits>
#include <memory>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem::nonlinear::gpu {
namespace {
constexpr double kMu0 = 1.2566370614359172953850573533118e-6;

const std::vector<std::size_t> &empty_indices() noexcept
{
    static const std::vector<std::size_t> value;
    return value;
}
const std::vector<double> &empty_doubles() noexcept
{
    static const std::vector<double> value;
    return value;
}

bool finite_values(const double *data, std::size_t count)
{
    return data != nullptr && std::all_of(data, data + count, [](double x) { return std::isfinite(x); });
}

bool checked_mesh_extent(std::size_t nodes, std::size_t &values)
{
    if (nodes == 0u || nodes > std::numeric_limits<std::uint32_t>::max() ||
        nodes > std::numeric_limits<std::size_t>::max() / 3u) {
        return false;
    }
    values = nodes * 3u;
    return true;
}

bool validate_cpp_active_masks(const Context &ctx, std::string &error)
{
    const auto &active_nodes = ctx.stt.active_node_mask;
    const auto &active_elements = ctx.stt.active_element_mask;
    if (active_nodes.empty() != active_elements.empty()) {
        error = "Autonomous FEM CPP active-node and active-element masks must be both explicit or both implicit";
        return false;
    }
    if (active_nodes.empty()) return true;

    const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
    const auto elements = static_cast<std::size_t>(ctx.mesh.n_elements);
    if (active_nodes.size() != nodes || active_elements.size() != elements ||
        ctx.mesh.magnetic_node_mask.size() != nodes ||
        ctx.mesh.magnetic_element_mask.size() != elements ||
        ctx.mesh.cell_offsets.size() != elements + 1u) {
        error = "Autonomous FEM CPP active masks or mesh topology have inconsistent dimensions";
        return false;
    }
    std::vector<std::uint8_t> selected_vertex(nodes, 0u);
    bool has_selected_element = false;
    for (const auto value : active_nodes) {
        if (value > 1u) {
            error = "Autonomous FEM CPP active-node mask must contain only zero or one";
            return false;
        }
    }
    for (std::size_t element = 0u; element < elements; ++element) {
        if (active_elements[element] > 1u) {
            error = "Autonomous FEM CPP active-element mask must contain only zero or one";
            return false;
        }
        if (active_elements[element] == 0u) continue;
        if (ctx.mesh.magnetic_element_mask[element] == 0u) {
            error = "Autonomous FEM CPP active-element mask selects a non-magnetic element";
            return false;
        }
        has_selected_element = true;
        const auto begin = static_cast<std::size_t>(ctx.mesh.cell_offsets[element]);
        const auto end = static_cast<std::size_t>(ctx.mesh.cell_offsets[element + 1u]);
        if (end < begin || end > ctx.mesh.cell_nodes.size()) {
            error = "Autonomous FEM CPP active-element topology has invalid node offsets";
            return false;
        }
        for (std::size_t offset = begin; offset < end; ++offset) {
            const auto node = static_cast<std::size_t>(ctx.mesh.cell_nodes[offset]);
            if (node >= nodes || ctx.mesh.magnetic_node_mask[node] == 0u) {
                error = "Autonomous FEM CPP active magnetic element has an invalid or non-magnetic vertex";
                return false;
            }
            selected_vertex[node] = 1u;
        }
    }
    if (!has_selected_element) {
        error = "Autonomous FEM CPP active-element mask must select at least one magnetic element";
        return false;
    }
    if (selected_vertex != active_nodes) {
        error = "Autonomous FEM CPP active-node mask must exactly equal the selected-element vertex union";
        return false;
    }
    return true;
}

bool validate_sot_active_mask(const Context &ctx, std::string &error)
{
    const auto &active_nodes = ctx.sot.active_node_mask;
    if (active_nodes.empty()) return true;
    const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
    if (active_nodes.size() != nodes || ctx.mesh.magnetic_node_mask.size() != nodes) {
        error = "Autonomous FEM SOT active-node mask must match the FEM node count";
        return false;
    }
    bool selected = false;
    for (std::size_t node = 0u; node < nodes; ++node) {
        const auto value = active_nodes[node];
        if (value > 1u || (value != 0u && ctx.mesh.magnetic_node_mask[node] == 0u)) {
            error = "Autonomous FEM SOT active-node mask must be binary and magnetic-only";
            return false;
        }
        selected = selected || value != 0u;
    }
    if (!selected) {
        error = "Autonomous FEM SOT active-node mask must select at least one magnetic node";
        return false;
    }
    return true;
}

bool validate_autonomous_torque(Context &ctx, double &reference_current, std::string &error)
{
    const bool has_cpp = ctx.stt.slonczewski_enabled;
    const bool has_sot = ctx.sot.enabled;
    if (has_cpp == has_sot || ctx.stt.zhang_li_enabled) {
        error = "Autonomous FEM orbit requires exactly one CPP-v2 or prescribed-SOT-v1 source";
        return false;
    }
    if (!ctx.mesh.periodic_node_pairs.empty()) {
        error = "Autonomous FEM GPU orbit supports only finite Q=0 meshes";
        return false;
    }
    if (!ctx.material_fields.Ms_element_field.empty()) {
        error = "Autonomous FEM GPU orbit requires nodal or scalar Ms for current torque";
        return false;
    }
    if (ctx.exchange.mfem.use_consistent_mass) {
        error = "Autonomous FEM GPU orbit requires lumped P1 exchange mass";
        return false;
    }

    if (has_cpp) {
        if (ctx.stt.formula_version != FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V2 ||
            ctx.stt.realization_version != FULLMAG_FEM_STT_REALIZATION_SLONCZEWSKI_THIN_LAYER_V1) {
            error = "Autonomous FEM GPU supports only canonical CPP-v2 thin-layer torque";
            return false;
        }
        if (!std::isfinite(ctx.stt.free_layer_thickness) || !(ctx.stt.free_layer_thickness > 0.0) ||
            !std::isfinite(ctx.stt.lambda) || ctx.stt.lambda < 1.0 ||
            !std::isfinite(ctx.stt.degree) || ctx.stt.degree <= 0.0 || ctx.stt.degree > 1.0 ||
            !std::isfinite(ctx.stt.epsilon_prime)) {
            error = "Autonomous FEM CPP torque parameters are outside the canonical finite range";
            return false;
        }
        double polarization_norm = 0.0;
        for (const double value : ctx.stt.spin_polarization) {
            if (!std::isfinite(value)) {
                error = "Autonomous FEM CPP polarization must be finite";
                return false;
            }
            polarization_norm = std::hypot(polarization_norm, value);
        }
        if (!std::isfinite(polarization_norm) ||
            std::abs(polarization_norm - 1.0) > 256.0 * std::numeric_limits<double>::epsilon()) {
            error = "Autonomous FEM CPP polarization must be normalized";
            return false;
        }
        if (!validate_cpp_active_masks(ctx, error)) return false;

        const auto &current = ctx.stt.current_density_am2;
        const auto &normal = ctx.stt.stack_normal;
        double normal_norm = 0.0;
        double current_norm = 0.0;
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            if (!std::isfinite(normal[axis]) || !std::isfinite(current[axis])) {
                error = "Autonomous FEM CPP current and stack normal must be finite";
                return false;
            }
            normal_norm = std::hypot(normal_norm, normal[axis]);
            current_norm = std::hypot(current_norm, current[axis]);
        }
        if (!std::isfinite(normal_norm) || normal_norm <= 1.0e-30 ||
            !std::isfinite(current_norm) || current_norm == 0.0) {
            error = "Autonomous FEM CPP current and stack normal must be nonzero";
            return false;
        }
        double projection = 0.0;
        std::array<double, 3> axis{};
        for (std::size_t component = 0u; component < axis.size(); ++component) {
            axis[component] = normal[component] / normal_norm;
            projection += current[component] * axis[component];
        }
        const double transverse = std::hypot(
            current[0] - projection * axis[0], current[1] - projection * axis[1],
            current[2] - projection * axis[2]);
        if (!std::isfinite(projection) || projection == 0.0 || !std::isfinite(transverse) ||
            transverse > 64.0 * std::numeric_limits<double>::epsilon() * current_norm) {
            error = "Autonomous FEM CPP current must equal signed J0 times the normalized stack normal";
            return false;
        }
        reference_current = projection;
        return true;
    }

    if (ctx.sot.formula_version != FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1 ||
        ctx.sot.envelope_kind != FULLMAG_FEM_TIME_CONSTANT || ctx.sot.envelope_value != 1.0 ||
        !std::isfinite(ctx.sot.current_density_am2) || ctx.sot.current_density_am2 == 0.0 ||
        !std::isfinite(ctx.sot.xi_dl) || !std::isfinite(ctx.sot.xi_fl) ||
        !std::isfinite(ctx.sot.thickness) || !(ctx.sot.thickness > 0.0)) {
        error = "Autonomous FEM GPU supports only signed prescribed-SOT-v1 with unit constant envelope";
        return false;
    }
    double sigma_norm = 0.0;
    for (const double value : ctx.sot.sigma) {
        if (!std::isfinite(value)) {
            error = "Autonomous FEM SOT polarization must be finite";
            return false;
        }
        sigma_norm = std::hypot(sigma_norm, value);
    }
    if (!std::isfinite(sigma_norm) ||
        std::abs(sigma_norm - 1.0) > 256.0 * std::numeric_limits<double>::epsilon()) {
        error = "Autonomous FEM SOT polarization must be normalized";
        return false;
    }
    if (!validate_sot_active_mask(ctx, error)) return false;
    reference_current = ctx.sot.current_density_am2;
    return true;
}

} // namespace

struct OrbitField::Impl {
    enum class Mode { conservative, driven, autonomous };

    Context *context = nullptr;
    Workspace *workspace = nullptr;
    OrbitFieldView view{};
    bool prepared = false;
    bool autonomous_prepared = false;
    bool periodic_cell = false;
    bool periodic_bloch_ready = false;
    double autonomous_reference_current = 0.0;
    std::array<double, 3> prepared_q{};

    std::vector<std::size_t> magnetic_nodes;
    std::vector<std::size_t> orbit_nodes;
    std::vector<std::size_t> orbit_spin_index_by_node;
    std::vector<double> weights;
    std::vector<double> alpha_by_spin;
    std::vector<double> reference_full;

    Buffer<std::uint32_t> spin_to_node_buffer;
    Buffer<std::uint32_t> node_to_spin_buffer;
    Buffer<double> spin_weights_buffer;
    Buffer<double> inverse_exchange_ms_mass_buffer;
    Buffer<double> reference_compact_buffer;
    Buffer<double> reference_full_buffer;
    std::unique_ptr<OrbitFieldLinearOps> linear_ops;
    Buffer<double> bloch_delta_real, bloch_delta_imag, bloch_dh_real, bloch_dh_imag;
    std::size_t bloch_scratch_capacity = 0u;

    Impl(Context &ctx, Workspace &ws) : context(&ctx), workspace(&ws) {}

    void reset() noexcept
    {
        prepared = false;
        autonomous_prepared = false;
        periodic_cell = false;
        periodic_bloch_ready = false;
        autonomous_reference_current = 0.0;
        prepared_q = {};
        view = {};
        magnetic_nodes.clear();
        orbit_nodes.clear();
        orbit_spin_index_by_node.clear();
        weights.clear();
        alpha_by_spin.clear();
        reference_full.clear();
        spin_to_node_buffer = Buffer<std::uint32_t>{};
        node_to_spin_buffer = Buffer<std::uint32_t>{};
        spin_weights_buffer = Buffer<double>{};
        inverse_exchange_ms_mass_buffer = Buffer<double>{};
        reference_compact_buffer = Buffer<double>{};
        reference_full_buffer = Buffer<double>{};
        linear_ops.reset();
        bloch_delta_real = Buffer<double>{};
        bloch_delta_imag = Buffer<double>{};
        bloch_dh_real = Buffer<double>{};
        bloch_dh_imag = Buffer<double>{};
        bloch_scratch_capacity = 0u;
    }

    bool validate_and_bind(Mode mode, std::string &error)
    {
        reset();
        auto &ctx = *context;
        auto &gpu = ctx.gpu_state.device;
        const bool has_periodic_mesh = !ctx.mesh.periodic_node_pairs.empty();
        const bool periodic = mode == Mode::driven && has_periodic_mesh;
        double prepared_reference_current = 0.0;
        if (mode == Mode::autonomous &&
            !validate_autonomous_torque(ctx, prepared_reference_current, error)) {
            return false;
        }
        std::size_t full_values = 0u;
        if (!ctx.mfem_context.ready || !mfem_device_requests_gpu(ctx) ||
            ctx.mfem_context.selected_device_index < 0 ||
            ctx.mfem_context.selected_device_index != workspace->stats().device_ordinal ||
            ctx.base_plan.fe_order != 1u || ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
            error = "FEM GPU orbit requires an initialized selected-device P1 FP64 GPU context";
            return false;
        }
        if (!checked_mesh_extent(static_cast<std::size_t>(ctx.mesh.n_nodes), full_values) ||
            ctx.mesh.magnetic_node_mask.size() != static_cast<std::size_t>(ctx.mesh.n_nodes) ||
            ctx.state.m_xyz.size() != full_values) {
            error = "FEM GPU orbit requires consistent P1 mesh, magnetic mask, and magnetization extents";
            return false;
        }
        if (!ctx.base_plan.precession_enabled ||
            !std::isfinite(ctx.material_fields.material.gyromagnetic_ratio) ||
            ctx.material_fields.material.gyromagnetic_ratio <= 0.0) {
            error = "FEM GPU orbit requires precession and a positive finite gyromagnetic ratio";
            return false;
        }
        const auto &material = ctx.material_fields.material;
        const auto valid_node_field = [nodes = static_cast<std::size_t>(ctx.mesh.n_nodes)](
                                          const std::vector<double> &field) {
            return field.empty() ||
                (field.size() == nodes &&
                 std::all_of(field.begin(), field.end(), [](double x) { return std::isfinite(x); }));
        };
        if (!std::isfinite(material.saturation_magnetisation) || material.saturation_magnetisation <= 0.0 ||
            !valid_node_field(ctx.material_fields.Ms_field) ||
            !valid_node_field(ctx.material_fields.A_field) ||
            !valid_node_field(ctx.material_fields.alpha_field) ||
            !valid_node_field(ctx.material_fields.Ku_field) ||
            !valid_node_field(ctx.material_fields.Ku2_field) ||
            !valid_node_field(ctx.material_fields.Kc1_field) ||
            !valid_node_field(ctx.material_fields.Kc2_field) ||
            !valid_node_field(ctx.material_fields.Kc3_field)) {
            error = "FEM GPU orbit requires finite scalar and node-wise P1 material fields with exact mesh extents";
            return false;
        }
        if (mode == Mode::conservative) {
            if (!std::isfinite(material.damping) || material.damping != 0.0 ||
                std::any_of(ctx.material_fields.alpha_field.begin(), ctx.material_fields.alpha_field.end(),
                            [](double x) { return !std::isfinite(x) || x != 0.0; })) {
                error = "Conservative FEM GPU orbit requires zero Gilbert damping at every magnetic node";
                return false;
            }
        } else if (!std::isfinite(material.damping) || material.damping < 0.0 ||
                   (!ctx.material_fields.alpha_field.empty() &&
                    ctx.material_fields.alpha_field.size() != static_cast<std::size_t>(ctx.mesh.n_nodes)) ||
                   std::any_of(ctx.material_fields.alpha_field.begin(), ctx.material_fields.alpha_field.end(),
                               [](double x) { return !std::isfinite(x) || x < 0.0; })) {
            error = "Driven FEM GPU orbit requires finite non-negative nodal Gilbert damping";
            return false;
        }
        const auto drive_extent = static_cast<std::size_t>(ctx.mesh.n_nodes) * 3u;
        const bool materialized_drive_is_invalid = ctx.zeeman.h_drive_materialized &&
            (ctx.zeeman.h_drive_xyz.size() != drive_extent ||
             !finite_values(ctx.zeeman.h_drive_xyz.data(), ctx.zeeman.h_drive_xyz.size()));
        const bool materialized_drive_is_nonzero = ctx.zeeman.h_drive_materialized &&
            std::any_of(ctx.zeeman.h_drive_xyz.begin(), ctx.zeeman.h_drive_xyz.end(),
                        [](double x) { return x != 0.0; });
        const bool current_torque_is_not_allowed = mode != Mode::autonomous &&
            (ctx.stt.slonczewski_enabled || ctx.sot.enabled);
        if (!ctx.zeeman.regional_drives.empty() || materialized_drive_is_invalid ||
            materialized_drive_is_nonzero || (mode == Mode::autonomous && ctx.zeeman.h_drive_materialized) ||
            ctx.stt.zhang_li_enabled || current_torque_is_not_allowed || ctx.thermal_brown.temperature != 0.0 ||
            ctx.oersted.has_cylinder || ctx.oersted.has_explicit_field ||
            ctx.oersted.has_scaled_basis_field || ctx.oersted.has_stage_callback ||
            ctx.stage_transport.has_stage_callback || ctx.tunnel_transport.enabled ||
            ctx.tier2_spin_transport.enabled || ctx.magnetoelastic.enabled ||
            (ctx.cpu_mechanics != nullptr && ctx.cpu_mechanics->active) || gpu_mechanics_is_active(ctx) ||
            ctx.interlayer_exchange.enabled || ctx.exchange_bias.enabled ||
            ctx.interfacial_anisotropy.enabled || ctx.dmi.interfacial_enabled ||
            ctx.dmi.rotated_interfacial_enabled || ctx.dmi.bulk_enabled) {
            error = "FEM GPU orbit supports static Zeeman, exchange, local uniaxial/cubic anisotropy, and P2 airbox demag only";
            return false;
        }
        if (ctx.demag.enabled && (mode == Mode::conservative ||
            ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET)) {
            error = "FEM GPU autonomous or driven orbit requires Dirichlet airbox P2 demag";
            return false;
        }
        if (ctx.frozen_spins.enabled() ||
            ((mode == Mode::conservative || mode == Mode::autonomous) && has_periodic_mesh)) {
            error = "FEM GPU orbit constraints for frozen or periodic nodes are unavailable in this finite operator";
            return false;
        }
        if (!ctx.material_fields.Ms_element_field.empty() &&
            (ctx.anisotropy.uniaxial_enabled || ctx.anisotropy.cubic_enabled)) {
            error = "FEM GPU local anisotropy requires nodal or scalar Ms, not elementwise Ms";
            return false;
        }
        if (!finite_values(ctx.state.m_xyz.data(), ctx.state.m_xyz.size()) ||
            (ctx.zeeman.has_external_field &&
             !std::all_of(ctx.zeeman.external_field_am.begin(), ctx.zeeman.external_field_am.end(),
                          [](double x) { return std::isfinite(x); }))) {
            error = "FEM GPU orbit reference magnetization or static field is non-finite";
            return false;
        }

        const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
        std::vector<double> nodal_ms_mass;
        if (!compute_ms_weighted_nodal_mass(ctx, nodal_ms_mass, error) || nodal_ms_mass.size() != nodes) {
            if (error.empty()) error = "FEM GPU orbit could not assemble positive P1 Ms-weighted nodal masses";
            return false;
        }
        magnetic_nodes.clear();
        orbit_nodes.clear();
        orbit_spin_index_by_node.assign(nodes, std::numeric_limits<std::size_t>::max());
        std::vector<std::uint32_t> spin_to_node;
        std::vector<std::uint32_t> node_to_spin(nodes, UINT32_MAX);
        weights.clear();
        alpha_by_spin.clear();

        std::vector<double> inverse_exchange_ms_mass(nodes, 0.0);
        if (ctx.exchange.enabled && !periodic) {
            const bool has_elementwise_ms = !ctx.material_fields.Ms_element_field.empty();
            const auto &volume_mass = ctx.integration_weights.mfem_lumped_mass;
            if (!has_elementwise_ms && volume_mass.size() != nodes) {
                error = "FEM GPU exchange requires the MFEM P1 lumped-volume mass matching the mesh";
                return false;
            }
            for (std::size_t node = 0; node < nodes; ++node) {
                if (ctx.mesh.magnetic_node_mask[node] == 0u) continue;
                double row_mass = nodal_ms_mass[node];
                if (!has_elementwise_ms) {
                    const double ms = ctx.material_fields.Ms_field.empty()
                        ? material.saturation_magnetisation : ctx.material_fields.Ms_field[node];
                    row_mass = ms * volume_mass[node];
                }
                if (!std::isfinite(row_mass) || row_mass <= 0.0 || !std::isfinite(1.0 / row_mass)) {
                    error = "FEM GPU exchange requires a positive finite CPU-equivalent Ms lumped row mass";
                    return false;
                }
                inverse_exchange_ms_mass[node] = 1.0 / row_mass;
            }
        }

        const bool has_periodic_pairs = periodic;
        const std::size_t class_count = has_periodic_pairs
            ? static_cast<std::size_t>(ctx.mesh.periodic_reduced_node_count) : nodes;
        if (has_periodic_pairs &&
            (ctx.mesh.periodic_reduced_node.size() != nodes ||
             ctx.mesh.periodic_representative_nodes.size() != class_count || class_count == 0u ||
             ctx.mesh.periodic_map_revision == 0u || ctx.mesh.periodic_node_pairs.size() % 2u != 0u ||
             ctx.mesh.nodes_xyz.size() != 3u * nodes)) {
            error = "Driven FEM periodic orbit requires a complete, revisioned period-pair class map";
            return false;
        }
        std::vector<std::size_t> representative(class_count);
        std::vector<std::size_t> class_to_spin(class_count, std::numeric_limits<std::size_t>::max());
        std::vector<std::uint8_t> class_is_magnetic(class_count, 0u);
        std::vector<double> class_weight(class_count, 0.0), class_alpha(class_count, 0.0);
        const auto &anisotropy = ctx.anisotropy;
        const bool check_easy_axes = has_periodic_pairs && anisotropy.uniaxial_enabled &&
            (!anisotropy.uniaxial_axis_x_field.empty() || !anisotropy.uniaxial_axis_y_field.empty() ||
             !anisotropy.uniaxial_axis_z_field.empty());
        if (check_easy_axes && (anisotropy.uniaxial_axis_x_field.size() != nodes ||
                                anisotropy.uniaxial_axis_y_field.size() != nodes ||
                                anisotropy.uniaxial_axis_z_field.size() != nodes)) {
            error = "Driven FEM periodic orbit anisotropy axis fields must match the mesh";
            return false;
        }
        for (std::size_t cls = 0; cls < class_count; ++cls) {
            representative[cls] = has_periodic_pairs
                ? static_cast<std::size_t>(ctx.mesh.periodic_representative_nodes[cls]) : cls;
            if (representative[cls] >= nodes) {
                error = "Driven FEM periodic orbit representative is outside the mesh";
                return false;
            }
        }
        const auto periodic_scalar_consistent = [&](const std::vector<double> &field,
                                                    std::size_t node_index,
                                                    std::size_t rep_index,
                                                    const char *label) -> bool {
            if (field.empty() || node_index == rep_index) return true;
            const double val = field[node_index];
            const double ref = field[rep_index];
            const double scale = std::max({1.0, std::abs(val), std::abs(ref)});
            if (!std::isfinite(val) || !std::isfinite(ref) ||
                std::abs(val - ref) > 256.0 * std::numeric_limits<double>::epsilon() * scale) {
                error = std::string("Driven FEM periodic orbit has inconsistent ") + label +
                    " within a node class";
                return false;
            }
            return true;
        };
        for (std::size_t node = 0; node < nodes; ++node) {
            const auto cls = has_periodic_pairs
                ? static_cast<std::size_t>(ctx.mesh.periodic_reduced_node[node]) : node;
            if (cls >= class_count) {
                error = "Driven FEM periodic orbit node class is outside the class map";
                return false;
            }
            const bool active = ctx.mesh.magnetic_node_mask[node] != 0u;
            if (active) {
                if (has_periodic_pairs) {
                    const std::size_t rep = representative[cls];
                    if (!periodic_scalar_consistent(ctx.material_fields.Ms_field, node, rep, "Ms_field") ||
                        (anisotropy.uniaxial_enabled &&
                         (!periodic_scalar_consistent(ctx.material_fields.Ku_field, node, rep, "Ku_field") ||
                          !periodic_scalar_consistent(ctx.material_fields.Ku2_field, node, rep, "Ku2_field"))) ||
                        (anisotropy.cubic_enabled &&
                         (!periodic_scalar_consistent(ctx.material_fields.Kc1_field, node, rep, "Kc1_field") ||
                          !periodic_scalar_consistent(ctx.material_fields.Kc2_field, node, rep, "Kc2_field") ||
                          !periodic_scalar_consistent(ctx.material_fields.Kc3_field, node, rep, "Kc3_field")))) {
                        return false;
                    }
                }
                const double alpha = ctx.material_fields.alpha_field.empty()
                    ? material.damping : ctx.material_fields.alpha_field[node];
                const double weight = kMu0 * nodal_ms_mass[node] / material.gyromagnetic_ratio;
                if (!std::isfinite(alpha) || alpha < 0.0 ||
                    (mode == Mode::autonomous && alpha <= 0.0) ||
                    !std::isfinite(weight) || weight <= 0.0) {
                    error = mode == Mode::autonomous
                        ? "Autonomous FEM GPU orbit requires positive alpha and Ms-weighted mass at every active node"
                        : "Driven FEM orbit requires finite damping and positive Ms-weighted mass at each active node";
                    return false;
                }
                if (check_easy_axes && node != representative[cls] &&
                    (scalar_field_value(ctx.material_fields.Ku_field, node, anisotropy.uniaxial_Ku) != 0.0 ||
                     scalar_field_value(ctx.material_fields.Ku2_field, node, anisotropy.uniaxial_Ku2) != 0.0)) {
                    const auto axis = local_anisotropy::easy_axis(ctx, node);
                    const auto ref = local_anisotropy::easy_axis(ctx, representative[cls]);
                    const double sign = local_anisotropy::dot_array3(axis, ref) < 0.0 ? -1.0 : 1.0;
                    for (std::size_t c = 0; c < 3u; ++c) {
                        if (std::abs(axis[c] - sign * ref[c]) > 1.0e-12) {
                            error = "Driven FEM periodic orbit has inconsistent uniaxial axes within a node class";
                            return false;
                        }
                    }
                }
                magnetic_nodes.push_back(node);
                if (class_is_magnetic[cls] == 0u) {
                    class_is_magnetic[cls] = 1u;
                    class_alpha[cls] = alpha;
                } else {
                    const double scale = std::max({1.0, std::abs(class_alpha[cls]), std::abs(alpha)});
                    if (std::abs(class_alpha[cls] - alpha) > 256.0 *
                        std::numeric_limits<double>::epsilon() * scale) {
                        error = "Driven FEM periodic orbit has inconsistent Gilbert alpha within a node class";
                        return false;
                    }
                }
                class_weight[cls] += weight;
                if (!std::isfinite(class_weight[cls])) {
                    error = "Driven FEM periodic orbit class action overflowed";
                    return false;
                }
            }
        }
        if (has_periodic_pairs) {
            for (std::size_t node = 0; node < nodes; ++node) {
                const auto cls = static_cast<std::size_t>(ctx.mesh.periodic_reduced_node[node]);
                if ((ctx.mesh.magnetic_node_mask[node] != 0u) != (class_is_magnetic[cls] != 0u)) {
                    error = "Driven FEM periodic orbit period-pair class mixes magnetic and air nodes";
                    return false;
                }
            }
        }
        bool has_damped_spin = false;
        for (std::size_t cls = 0; cls < class_count; ++cls) {
            if (!class_is_magnetic[cls]) continue;
            const auto rep = representative[cls];
            if (ctx.mesh.magnetic_node_mask[rep] == 0u ||
                (has_periodic_pairs && ctx.mesh.periodic_reduced_node[rep] != cls)) {
                error = "Driven FEM periodic orbit representative is not an active member of its node class";
                return false;
            }
            class_to_spin[cls] = orbit_nodes.size();
            orbit_nodes.push_back(rep);
            spin_to_node.push_back(static_cast<std::uint32_t>(rep));
            weights.push_back(class_weight[cls]);
            alpha_by_spin.push_back(class_alpha[cls]);
            has_damped_spin = has_damped_spin || class_alpha[cls] > 0.0;
        }
        for (std::size_t node = 0; node < nodes; ++node) {
            if (ctx.mesh.magnetic_node_mask[node] == 0u) continue;
            const auto cls = has_periodic_pairs
                ? static_cast<std::size_t>(ctx.mesh.periodic_reduced_node[node]) : node;
            const auto spin = class_to_spin[cls];
            if (spin == std::numeric_limits<std::size_t>::max() || spin >= UINT32_MAX) {
                error = "Driven FEM periodic orbit magnetic node has no valid compact spin";
                return false;
            }
            orbit_spin_index_by_node[node] = spin;
            node_to_spin[node] = static_cast<std::uint32_t>(spin);
        }
        if (magnetic_nodes.empty() || orbit_nodes.empty()) {
            error = "FEM GPU orbit needs at least one magnetic P1 spin";
            return false;
        }
        if (mode == Mode::driven && !has_damped_spin) {
            error = "Driven FEM GPU orbit requires positive Gilbert damping on an active spin";
            return false;
        }
        if (mode == Mode::autonomous && !has_damped_spin) {
            error = "Autonomous FEM GPU orbit requires positive Gilbert damping on every active spin";
            return false;
        }
        if (spin_to_node.size() >= UINT32_MAX) {
            error = "FEM GPU orbit spin count exceeds the supported 32-bit device map";
            return false;
        }

        if (gpu.mesh_regions.node_count != ctx.mesh.n_nodes || gpu.mesh_regions.magnetic_node_mask == nullptr) {
            error = "FEM GPU orbit requires an uploaded device magnetic-node mask";
            return false;
        }
        if (mode == Mode::autonomous) {
            const bool cpp = ctx.stt.slonczewski_enabled;
            const auto *device_mask = cpp ? gpu.mesh_regions.stt_active_node_mask
                                          : gpu.mesh_regions.sot_active_node_mask;
            const auto device_count = cpp ? gpu.mesh_regions.stt_active_node_count
                                          : gpu.mesh_regions.sot_active_node_count;
            const auto &host_mask = cpp ? ctx.stt.active_node_mask : ctx.sot.active_node_mask;
            if ((host_mask.empty() && (device_mask != nullptr || device_count != 0u)) ||
                (!host_mask.empty() && (device_mask == nullptr || device_count != ctx.mesh.n_nodes))) {
                error = "Autonomous FEM GPU current-torque device mask does not match the validated host mask";
                return false;
            }
        }
        if (ctx.exchange.enabled && !periodic &&
            (ctx.exchange.mfem.use_consistent_mass ||
             !ctx.gpu_state.legacy_exchange.legacy_sparse_metadata_ready ||
              !ctx.gpu_state.legacy_exchange.lumped_mass_ready || !gpu.legacy_exchange.uploaded ||
              gpu.legacy_exchange.rows != ctx.mesh.n_nodes || gpu.legacy_exchange.cols != ctx.mesh.n_nodes ||
              gpu.legacy_exchange.csr_row_offsets == nullptr || gpu.legacy_exchange.csr_col_indices == nullptr ||
              gpu.legacy_exchange.csr_values == nullptr || gpu.materials.ms == nullptr ||
              gpu.materials.node_count != ctx.mesh.n_nodes)) {
            error = "FEM GPU nonlinear orbit requires the uploaded lumped-mass CSR exchange operator and device Ms";
            return false;
        }
        if (gpu.materials.ms == nullptr || gpu.materials.alpha == nullptr ||
            gpu.materials.node_count != ctx.mesh.n_nodes) {
            error = "FEM GPU orbit requires device-resident Ms and Gilbert damping";
            return false;
        }
        if (ctx.anisotropy.uniaxial_enabled &&
            (gpu.materials.ku == nullptr || gpu.materials.ku2 == nullptr ||
             gpu.materials.anisotropy_axis_x == nullptr || gpu.materials.anisotropy_axis_y == nullptr ||
             gpu.materials.anisotropy_axis_z == nullptr)) {
            error = "FEM GPU uniaxial anisotropy requires device Ku, Ku2, and easy-axis arrays";
            return false;
        }
        if (ctx.anisotropy.cubic_enabled &&
            (gpu.materials.kc1 == nullptr || gpu.materials.kc2 == nullptr || gpu.materials.kc3 == nullptr)) {
            error = "FEM GPU cubic anisotropy requires device Kc1/Kc2/Kc3 arrays";
            return false;
        }
        if (ctx.zeeman.has_external_field && !finite_values(ctx.zeeman.external_field_am.data(), 3u)) {
            error = "FEM GPU static Zeeman field is non-finite";
            return false;
        }

        std::vector<double> reference_compact(checked_product(orbit_nodes.size(), 3u));
        reference_full = ctx.state.m_xyz;
        for (std::size_t spin = 0; spin < orbit_nodes.size(); ++spin) {
            const auto node = orbit_nodes[spin];
            std::copy_n(reference_full.data() + 3u * node, 3u, reference_compact.data() + 3u * spin);
        }
        if (ctx.exchange.enabled && !periodic) {
            const bool element_ms = !ctx.material_fields.Ms_element_field.empty();
            const auto &volume_mass = ctx.integration_weights.mfem_lumped_mass;
            for (const auto node : magnetic_nodes) {
                const double row_mass = element_ms ? nodal_ms_mass[node] :
                    (ctx.material_fields.Ms_field.empty() ? material.saturation_magnetisation :
                     ctx.material_fields.Ms_field[node]) * volume_mass[node];
                if (!std::isfinite(row_mass) || row_mass <= 0.0) {
                    error = "FEM GPU finite exchange source row mass is invalid";
                    return false;
                }
                inverse_exchange_ms_mass[node] = 1.0 / row_mass;
            }
        }

        auto &ws = *workspace;
        spin_to_node_buffer = Buffer<std::uint32_t>(ws, spin_to_node.size());
        node_to_spin_buffer = Buffer<std::uint32_t>(ws, node_to_spin.size());
        spin_weights_buffer = Buffer<double>(ws, weights.size());
        if (ctx.exchange.enabled && !periodic)
            inverse_exchange_ms_mass_buffer = Buffer<double>(ws, inverse_exchange_ms_mass.size());
        reference_compact_buffer = Buffer<double>(ws, reference_compact.size());
        reference_full_buffer = Buffer<double>(ws, reference_full.size());
        spin_to_node_buffer.upload(spin_to_node.data(), spin_to_node.size());
        node_to_spin_buffer.upload(node_to_spin.data(), node_to_spin.size());
        spin_weights_buffer.upload(weights.data(), weights.size());
        if (ctx.exchange.enabled && !periodic)
            inverse_exchange_ms_mass_buffer.upload(inverse_exchange_ms_mass.data(), inverse_exchange_ms_mass.size());
        reference_compact_buffer.upload(reference_compact.data(), reference_compact.size());
        reference_full_buffer.upload(reference_full.data(), reference_full.size());

        view = {};
        view.full_node_count = nodes;
        view.spin_count = orbit_nodes.size();
        if (mode == Mode::autonomous) {
            view.current_active_node_mask = ctx.stt.slonczewski_enabled
                ? gpu.mesh_regions.stt_active_node_mask : gpu.mesh_regions.sot_active_node_mask;
        }
        view.spin_to_node = spin_to_node_buffer.data();
        view.node_to_spin = node_to_spin_buffer.data();
        view.magnetic_node_mask = gpu.mesh_regions.magnetic_node_mask;
        if (!periodic) {
            view.exchange = {gpu.legacy_exchange.rows, gpu.legacy_exchange.nnz,
                gpu.legacy_exchange.csr_row_offsets, gpu.legacy_exchange.csr_col_indices,
                gpu.legacy_exchange.csr_values};
            view.inverse_exchange_ms_mass = inverse_exchange_ms_mass_buffer.data();
        }
        view.saturation_magnetisation = gpu.materials.ms;
        view.gilbert_damping = gpu.materials.alpha;
        view.spin_weights_j_s = spin_weights_buffer.data();
        view.reference_m_xyz = reference_compact_buffer.data();
        view.reference_full_m_xyz = reference_full_buffer.data();
        // The device runtime always allocates these arrays and zero-fills an
        // absent nodal realization. Keep null in the view for absent fields so
        // the kernels use the scalar coefficients from the plan, matching CPU.
        view.uniaxial_ku = ctx.material_fields.Ku_field.empty() ? nullptr : gpu.materials.ku;
        view.uniaxial_ku2 = ctx.material_fields.Ku2_field.empty() ? nullptr : gpu.materials.ku2;
        view.uniaxial_axis_x = gpu.materials.anisotropy_axis_x;
        view.uniaxial_axis_y = gpu.materials.anisotropy_axis_y;
        view.uniaxial_axis_z = gpu.materials.anisotropy_axis_z;
        view.cubic_kc1 = ctx.material_fields.Kc1_field.empty() ? nullptr : gpu.materials.kc1;
        view.cubic_kc2 = ctx.material_fields.Kc2_field.empty() ? nullptr : gpu.materials.kc2;
        view.cubic_kc3 = ctx.material_fields.Kc3_field.empty() ? nullptr : gpu.materials.kc3;
        view.gamma0_m_per_a_s = material.gyromagnetic_ratio;
        view.uniform_ms_a_per_m = material.saturation_magnetisation;
        view.uniform_alpha = material.damping;
        view.uniform_ku_j_per_m3 = ctx.anisotropy.uniaxial_Ku;
        view.uniform_ku2_j_per_m3 = ctx.anisotropy.uniaxial_Ku2;
        view.uniform_kc1_j_per_m3 = ctx.anisotropy.cubic_Kc1;
        view.uniform_kc2_j_per_m3 = ctx.anisotropy.cubic_Kc2;
        view.uniform_kc3_j_per_m3 = ctx.anisotropy.cubic_Kc3;
        if (ctx.zeeman.has_external_field)
            std::copy(ctx.zeeman.external_field_am.begin(), ctx.zeeman.external_field_am.end(), view.external_h_xyz_a_per_m);
        std::copy(ctx.anisotropy.uniaxial_axis.begin(), ctx.anisotropy.uniaxial_axis.end(), view.uniaxial_axis);
        std::copy(ctx.anisotropy.cubic_axis1.begin(), ctx.anisotropy.cubic_axis1.end(), view.cubic_axis1);
        std::copy(ctx.anisotropy.cubic_axis2.begin(), ctx.anisotropy.cubic_axis2.end(), view.cubic_axis2);
        if (mode == Mode::autonomous) {
            view.flags |= orbit_field_dc_torque;
            if (ctx.stt.slonczewski_enabled) {
                view.flags |= orbit_field_cpp_torque;
                std::copy(ctx.stt.spin_polarization.begin(), ctx.stt.spin_polarization.end(),
                          view.torque_axis_xyz);
                view.cpp_lambda = ctx.stt.lambda;
                view.cpp_degree = ctx.stt.degree;
                view.cpp_epsilon_prime = ctx.stt.epsilon_prime;
                view.cpp_thickness_m = ctx.stt.free_layer_thickness;
            } else {
                view.flags |= orbit_field_sot_torque;
                std::copy(ctx.sot.sigma.begin(), ctx.sot.sigma.end(), view.torque_axis_xyz);
                view.sot_xi_dl = ctx.sot.xi_dl;
                view.sot_xi_fl = ctx.sot.xi_fl;
                view.sot_thickness_m = ctx.sot.thickness;
            }
        }
        if (ctx.exchange.enabled && !periodic) view.flags |= orbit_field_exchange;
        if (ctx.anisotropy.uniaxial_enabled) view.flags |= orbit_field_uniaxial;
        if (ctx.anisotropy.cubic_enabled) view.flags |= orbit_field_cubic;
        if (ctx.demag.enabled) view.flags |= orbit_field_demag;
        if (periodic) view.flags |= orbit_field_periodic_cell;
        prepared = true;
        autonomous_prepared = mode == Mode::autonomous;
        autonomous_reference_current = mode == Mode::autonomous ? prepared_reference_current : 0.0;
        periodic_cell = periodic;
        if (mode != Mode::conservative) {
            linear_ops = std::make_unique<OrbitFieldLinearOps>(ws, orbit_nodes.size());
            if (!linear_ops->prepare_base(ctx, periodic_cell, nodal_ms_mass, magnetic_nodes, orbit_nodes,
                                          orbit_spin_index_by_node, error)) {
                reset();
                return false;
            }
        }
        return true;
    }
};

OrbitField::OrbitField(Context &context, Workspace &workspace)
    : impl_(new Impl(context, workspace)) {}
OrbitField::~OrbitField() { delete impl_; }
OrbitField::OrbitField(OrbitField &&other) noexcept : impl_(std::exchange(other.impl_, nullptr)) {}
OrbitField &OrbitField::operator=(OrbitField &&other) noexcept
{
    if (this != &other) {
        delete impl_;
        impl_ = std::exchange(other.impl_, nullptr);
    }
    return *this;
}

bool OrbitField::prepare(std::string &error)
{
    if (impl_ == nullptr) { error = "FEM GPU orbit field is moved from"; return false; }
    try { return impl_->validate_and_bind(Impl::Mode::conservative, error); }
    catch (const std::exception &e) { impl_->reset(); error = e.what(); return false; }
}
bool OrbitField::prepare_driven(std::string &error)
{
    if (impl_ == nullptr) { error = "FEM GPU orbit field is moved from"; return false; }
    try { return impl_->validate_and_bind(Impl::Mode::driven, error); }
    catch (const std::exception &e) { impl_->reset(); error = e.what(); return false; }
}
bool OrbitField::prepare_autonomous(std::string &error)
{
    error.clear();
    if (impl_ == nullptr) { error = "FEM GPU orbit field is moved from"; return false; }
    try {
        if (!impl_->validate_and_bind(Impl::Mode::autonomous, error)) {
            impl_->reset();
            return false;
        }
        return true;
    } catch (const std::exception &e) {
        impl_->reset();
        error = e.what();
        return false;
    }
}
bool OrbitField::prepare_periodic_cell_bloch(const double q[3], std::string &error)
{
    error.clear();
    if (impl_ == nullptr) {
        error = "FEM GPU orbit field is moved from";
        return false;
    }
    impl_->periodic_bloch_ready = false;
    impl_->prepared_q = {};
    impl_->view.flags &= ~static_cast<std::uint32_t>(orbit_field_periodic_demag);
    if (q == nullptr || !finite_values(q, 3u)) {
        error = "FEM GPU periodic-cell Bloch preparation received an invalid Q vector";
        return false;
    }
    if (!impl_->prepared || !impl_->periodic_cell || !impl_->linear_ops ||
        impl_->orbit_nodes.empty()) {
        error = "FEM GPU Bloch preparation requires a successfully prepared periodic driven field";
        return false;
    }
    auto &ctx = *impl_->context;
    const auto &nodes = ctx.mesh.nodes_xyz;
    const auto node_count = static_cast<std::size_t>(ctx.mesh.n_nodes);
    if (nodes.size() != 3u * node_count || ctx.mesh.periodic_node_pairs.empty() ||
        ctx.mesh.periodic_node_pairs.size() % 2u != 0u ||
        ctx.mesh.periodic_reduced_node.size() != node_count) {
        error = "FEM GPU Bloch preparation requires the complete source P1 period-pair mesh";
        return false;
    }
    std::array<double, 3> lower{
        std::numeric_limits<double>::infinity(), std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity()};
    std::array<double, 3> upper{
        -std::numeric_limits<double>::infinity(), -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity()};
    for (std::size_t node = 0; node < node_count; ++node) {
        for (std::size_t axis = 0; axis < 3u; ++axis) {
            const double x = nodes[3u * node + axis];
            if (!std::isfinite(x)) {
                error = "FEM GPU Bloch mesh coordinates contain a non-finite value";
                return false;
            }
            lower[axis] = std::min(lower[axis], x);
            upper[axis] = std::max(upper[axis], x);
        }
    }
    double geometry_scale = 0.0;
    for (std::size_t axis = 0; axis < 3u; ++axis)
        geometry_scale = std::max(geometry_scale, upper[axis] - lower[axis]);
    std::vector<std::array<double, 3>> translation_basis;
    for (std::size_t pair = 0; pair < ctx.mesh.periodic_node_pairs.size(); pair += 2u) {
        const auto a = static_cast<std::size_t>(ctx.mesh.periodic_node_pairs[pair]);
        const auto b = static_cast<std::size_t>(ctx.mesh.periodic_node_pairs[pair + 1u]);
        if (a >= node_count || b >= node_count || a == b ||
            ctx.mesh.periodic_reduced_node[a] != ctx.mesh.periodic_reduced_node[b]) {
            error = "FEM GPU Bloch period-pair references an invalid node class";
            return false;
        }
        std::array<double, 3> v{};
        for (std::size_t axis = 0; axis < 3u; ++axis)
            v[axis] = nodes[3u * b + axis] - nodes[3u * a + axis];
        for (const auto &basis : translation_basis) {
            double projection = 0.0;
            for (std::size_t axis = 0; axis < 3u; ++axis) projection += v[axis] * basis[axis];
            for (std::size_t axis = 0; axis < 3u; ++axis) v[axis] -= projection * basis[axis];
        }
        const double length = std::hypot(v[0], v[1], v[2]);
        if (length > 1.0e-12 * std::max(geometry_scale, 1.0e-12)) {
            for (double &x : v) x /= length;
            translation_basis.push_back(v);
        }
    }
    if (translation_basis.empty()) {
        error = "FEM GPU periodic-cell mesh has no nonzero period-pair translation";
        return false;
    }
    const double q_norm = std::hypot(q[0], q[1], q[2]);
    double q_projected[3]{0.0, 0.0, 0.0};
    for (const auto &basis : translation_basis) {
        double projection = 0.0;
        for (std::size_t axis = 0; axis < 3u; ++axis) projection += q[axis] * basis[axis];
        for (std::size_t axis = 0; axis < 3u; ++axis) q_projected[axis] += projection * basis[axis];
    }
    const double q_residual = std::hypot(q[0] - q_projected[0], q[1] - q_projected[1], q[2] - q_projected[2]);
    if (!std::isfinite(q_norm) || !std::isfinite(q_residual) ||
        q_residual > 1.0e-10 * q_norm + 1.0e-14) {
        error = "FEM GPU signed Bloch Q has a component outside the period-pair translation span";
        return false;
    }
    const bool q_zero = q_norm == 0.0;
    const bool unsupported_nonlocal = ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled ||
        ctx.dmi.bulk_enabled || ctx.interlayer_exchange.enabled || ctx.exchange_bias.enabled ||
        ctx.interfacial_anisotropy.enabled;
    if (!q_zero && unsupported_nonlocal) {
        error = "nonzero-Q GPU Floquet does not support DMI, interlayer exchange, exchange bias, or interfacial anisotropy";
        return false;
    }
    if (!q_zero && ctx.demag.enabled && translation_basis.size() >= 3u) {
        error = "periodic GPU Bloch demag requires an open outer Dirichlet boundary";
        return false;
    }
    try {
        if (!impl_->linear_ops->prepare_periodic_bloch(ctx, impl_->orbit_spin_index_by_node, q, error)) {
            impl_->workspace->synchronize_noexcept();
            impl_->periodic_bloch_ready = false;
            return false;
        }
        impl_->workspace->synchronize();
        impl_->prepared_q = {q[0], q[1], q[2]};
        impl_->periodic_bloch_ready = true;
        impl_->view.flags |= orbit_field_periodic_cell;
        if (ctx.demag.enabled) impl_->view.flags |= orbit_field_periodic_demag;
        return true;
    } catch (const std::exception &e) {
        impl_->workspace->synchronize_noexcept();
        impl_->periodic_bloch_ready = false;
        error = e.what();
        return false;
    }
}

std::size_t OrbitField::spin_count() const noexcept { return impl_ != nullptr ? impl_->orbit_nodes.size() : 0u; }
const std::vector<std::size_t> &OrbitField::magnetic_nodes() const noexcept { return impl_ != nullptr ? impl_->magnetic_nodes : empty_indices(); }
const std::vector<std::size_t> &OrbitField::orbit_nodes() const noexcept { return impl_ != nullptr ? impl_->orbit_nodes : empty_indices(); }
const std::vector<std::size_t> &OrbitField::orbit_spin_index_by_node() const noexcept { return impl_ != nullptr ? impl_->orbit_spin_index_by_node : empty_indices(); }
const std::vector<double> &OrbitField::spin_weights_j_s() const noexcept { return impl_ != nullptr ? impl_->weights : empty_doubles(); }
const std::vector<double> &OrbitField::alpha_by_spin() const noexcept { return impl_ != nullptr ? impl_->alpha_by_spin : empty_doubles(); }
const std::vector<double> &OrbitField::reference_m_xyz() const noexcept { return impl_ != nullptr ? impl_->reference_full : empty_doubles(); }
bool OrbitField::has_periodic_cell() const noexcept { return impl_ != nullptr && impl_->periodic_cell; }
bool OrbitField::uses_periodic_bloch_demag() const noexcept
{
    return impl_ != nullptr && impl_->periodic_bloch_ready && impl_->linear_ops &&
        impl_->linear_ops->has_periodic_demag() &&
        (impl_->prepared_q[0] != 0.0 || impl_->prepared_q[1] != 0.0 || impl_->prepared_q[2] != 0.0);
}
bool OrbitField::periodic_cell_q_matches(const double q[3]) const noexcept
{
    return impl_ != nullptr && impl_->periodic_bloch_ready && q != nullptr &&
        finite_values(q, 3u) && q[0] == impl_->prepared_q[0] &&
        q[1] == impl_->prepared_q[1] && q[2] == impl_->prepared_q[2];
}
std::uint64_t OrbitField::poisson_rhs_count() const noexcept
{
    return impl_ != nullptr && impl_->linear_ops ? impl_->linear_ops->poisson_rhs_count() : 0u;
}
double OrbitField::poisson_max_relative_residual() const noexcept
{
    return impl_ != nullptr && impl_->linear_ops ? impl_->linear_ops->poisson_max_relative_residual() : 0.0;
}
std::uint32_t OrbitField::poisson_solver_mask() const noexcept
{
    return impl_ != nullptr && impl_->linear_ops ? impl_->linear_ops->poisson_solver_mask() : 0u;
}
double OrbitField::autonomous_reference_current_a_per_m2() const noexcept { return impl_ != nullptr ? impl_->autonomous_reference_current : 0.0; }
const double *OrbitField::spin_weights_j_s_device() const noexcept { return impl_ != nullptr && impl_->prepared ? impl_->view.spin_weights_j_s : nullptr; }
const double *OrbitField::reference_m_xyz_device() const noexcept { return impl_ != nullptr && impl_->prepared ? impl_->view.reference_m_xyz : nullptr; }
OrbitFieldView OrbitField::device_view() const noexcept { return impl_ != nullptr ? impl_->view : OrbitFieldView{}; }
Workspace &OrbitField::workspace()
{
    if (impl_ == nullptr || impl_->workspace == nullptr) {
        throw std::runtime_error("FEM GPU orbit field workspace requested from a moved-from object");
    }
    return *impl_->workspace;
}

void OrbitField::evaluate_batch(
    const double *m, std::size_t phases, double *h, double *tau, double current)
{
    if (impl_ == nullptr || !impl_->prepared || m == nullptr || h == nullptr || phases == 0u ||
        !std::isfinite(current) ||
        ((impl_->view.flags & orbit_field_dc_torque) != 0u && tau == nullptr)) {
        throw std::runtime_error("FEM GPU orbit field batch received invalid or unprepared inputs");
    }
    try {
        (void)checked_product(checked_product(phases, impl_->view.spin_count), 3u);
        orbit_field_launch_batch(impl_->view, m, phases, h, tau, current, *impl_->workspace);
        if (impl_->linear_ops) impl_->linear_ops->add_base_field(m, phases, h);
    } catch (...) {
        impl_->workspace->synchronize_noexcept();
        throw;
    }
}

void OrbitField::evaluate_jvp_batch(
    const double *m, const double *dm, std::size_t phases, std::size_t directions,
    double *dh, double *dtau, double current)
{
    if (impl_ == nullptr || !impl_->prepared || m == nullptr || dm == nullptr || dh == nullptr ||
        phases == 0u || directions == 0u || !std::isfinite(current) ||
        ((impl_->view.flags & orbit_field_dc_torque) != 0u && dtau == nullptr)) {
        throw std::runtime_error("FEM GPU orbit field JVP received invalid or unprepared inputs");
    }
    try {
        (void)checked_product(checked_product(checked_product(phases, directions), impl_->view.spin_count), 3u);
        orbit_field_launch_jvp_batch(impl_->view, m, dm, phases, directions, dh, dtau, current, *impl_->workspace);
        if (impl_->linear_ops) impl_->linear_ops->add_base_jvp(m, dm, phases, directions, dh);
    } catch (...) {
        impl_->workspace->synchronize_noexcept();
        throw;
    }
}

void OrbitField::evaluate_periodic_cell_bloch_jvp_batch(
    const double *base_m, const Complex64 *delta_m, std::size_t phases,
    std::size_t directions, Complex64 *delta_h)
{
    if (impl_ == nullptr || !impl_->prepared || !impl_->periodic_bloch_ready ||
        !impl_->linear_ops || base_m == nullptr || delta_m == nullptr || delta_h == nullptr ||
        phases == 0u || directions == 0u) {
        throw std::runtime_error("FEM GPU periodic-cell Bloch JVP requires valid buffers and a prepared Q operator");
    }
    const auto columns = checked_product(phases, directions);
    const auto values = checked_product(checked_product(columns, impl_->view.spin_count), 3u);
    if (values > impl_->bloch_scratch_capacity) {
        impl_->bloch_delta_real = Buffer<double>(*impl_->workspace, values);
        impl_->bloch_delta_imag = Buffer<double>(*impl_->workspace, values);
        impl_->bloch_dh_real = Buffer<double>(*impl_->workspace, values);
        impl_->bloch_dh_imag = Buffer<double>(*impl_->workspace, values);
        impl_->bloch_scratch_capacity = values;
    }
    try {
        linear_cuda::split_complex(delta_m, values,
            impl_->bloch_delta_real.data(), impl_->bloch_delta_imag.data(), *impl_->workspace);
        OrbitFieldView local_view = impl_->view;
        local_view.flags &= ~static_cast<std::uint32_t>(orbit_field_exchange);
        orbit_field_launch_jvp_batch(local_view, base_m, impl_->bloch_delta_real.data(),
            phases, directions, impl_->bloch_dh_real.data(), nullptr, 0.0, *impl_->workspace);
        orbit_field_launch_jvp_batch(local_view, base_m, impl_->bloch_delta_imag.data(),
            phases, directions, impl_->bloch_dh_imag.data(), nullptr, 0.0, *impl_->workspace);
        const double q[3] = {impl_->prepared_q[0], impl_->prepared_q[1], impl_->prepared_q[2]};
        if (!impl_->linear_ops->periodic_q_matches(q)) {
            throw std::runtime_error("FEM GPU Bloch field Q differs from the prepared linear operator");
        }
        if (q[0] == 0.0 && q[1] == 0.0 && q[2] == 0.0) {
            impl_->linear_ops->add_base_jvp(base_m, impl_->bloch_delta_real.data(),
                phases, directions, impl_->bloch_dh_real.data());
            impl_->linear_ops->add_base_jvp(base_m, impl_->bloch_delta_imag.data(),
                phases, directions, impl_->bloch_dh_imag.data());
        }
        linear_cuda::combine_complex(impl_->bloch_dh_real.data(), impl_->bloch_dh_imag.data(),
                                     values, delta_h, *impl_->workspace);
        if (!(q[0] == 0.0 && q[1] == 0.0 && q[2] == 0.0)) {
            impl_->linear_ops->add_periodic_bloch_jvp(delta_m, phases, directions, delta_h);
        }
    } catch (...) {
        impl_->workspace->synchronize_noexcept();
        throw;
    }
}

} // namespace fullmag::fem::nonlinear::gpu
