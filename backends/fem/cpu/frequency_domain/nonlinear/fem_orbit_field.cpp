#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/interactions/demag.hpp"
#include "cpu/mfem/interactions/demag_poisson_rhs.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/local_anisotropy_jacobian.hpp"
#include "cpu/mfem/interactions/periodic_potential_classes.hpp"
#include "cpu/mfem/interactions/sot.hpp"
#include "cpu/mfem/interactions/stt_slonczewski.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"
#include "frequency_domain/floquet_dynamic_demag_k.hpp"

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <limits>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem::nonlinear {

FemOrbitField::FemOrbitField(Context &context) : context_(context) {}

bool FemOrbitField::prepare(std::string &error) {
    auto &ctx = context_;
    autonomous_prepared_ = false;
    autonomous_reference_current_a_per_m2_ = 0.0;
    periodic_bloch_operator_ready_ = false;
    periodic_cell_ = false;
    if (!ctx.mfem_context.ready || mfem_device_requests_gpu(ctx) ||
        ctx.mfem_context.selected_device_index >= 0 ||
        ctx.base_plan.fe_order != 1 || ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
        error = "Conservative FEM orbit requires an initialized FEM CPU P1 FP64 context";
        return false;
    }
    const auto &material = ctx.material_fields.material;
    const auto nonzero = [](double value) { return value != 0.0; };
    if (!ctx.base_plan.precession_enabled || material.damping != 0.0 ||
        std::any_of(ctx.material_fields.alpha_field.begin(), ctx.material_fields.alpha_field.end(), nonzero)) {
        error = "Conservative FEM orbit requires precession and zero Gilbert damping";
        return false;
    }
    if (!ctx.zeeman.regional_drives.empty() || ctx.stt.zhang_li_enabled ||
        ctx.stt.slonczewski_enabled || ctx.sot.enabled || ctx.thermal_brown.temperature != 0.0 ||
        ctx.oersted.has_cylinder || ctx.oersted.has_explicit_field ||
        ctx.oersted.has_scaled_basis_field || ctx.oersted.has_stage_callback ||
        ctx.stage_transport.has_stage_callback || ctx.tunnel_transport.enabled ||
        ctx.tier2_spin_transport.enabled ||
        ctx.magnetoelastic.enabled || ctx.cpu_mechanics != nullptr || ctx.gpu_mechanics != nullptr) {
        error = "Conservative FEM orbit requires static magnetic fields and disabled transport and magnetomechanics";
        return false;
    }
    if (ctx.interfacial_anisotropy.enabled &&
        ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        error = "Conservative FEM orbit requires a variational interfacial anisotropy";
        return false;
    }
    if (ctx.frozen_spins.enabled() || !ctx.mesh.periodic_node_pairs.empty()) {
        error = "FEM orbit constraints for frozen or periodic nodes are unavailable";
        return false;
    }
    if (!std::isfinite(material.gyromagnetic_ratio) || material.gyromagnetic_ratio <= 0.0) {
        error = "Conservative FEM orbit requires a positive finite gyromagnetic ratio";
        return false;
    }

    std::vector<double> nodal_ms_mass;
    if (!compute_ms_weighted_nodal_mass(ctx, nodal_ms_mass, error)) {
        return false;
    }
    const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
    if (nodal_ms_mass.size() != nodes || ctx.mesh.magnetic_node_mask.size() != nodes ||
        ctx.state.m_xyz.size() != 3 * nodes) {
        error = "Conservative FEM orbit needs consistent magnetization and mass layouts";
        return false;
    }

    constexpr double mu0 = 1.2566370614359173e-6;
    magnetic_nodes_.clear();
    orbit_nodes_.clear();
    orbit_spin_index_by_node_.assign(nodes, std::numeric_limits<std::size_t>::max());
    weights_.clear();
    for (std::size_t i = 0; i < nodes; ++i) {
        if (ctx.mesh.magnetic_node_mask[i] == 0) {
            continue;
        }
        const double weight = mu0 * nodal_ms_mass[i] / material.gyromagnetic_ratio;
        if (!std::isfinite(weight) || weight <= 0.0) {
            error = "Conservative FEM orbit requires a positive Ms-weighted mass at every magnetic node";
            return false;
        }
        magnetic_nodes_.push_back(i);
        orbit_spin_index_by_node_[i] = orbit_nodes_.size();
        orbit_nodes_.push_back(i);
        weights_.push_back(weight);
    }
    if (magnetic_nodes_.empty()) {
        error = "Conservative FEM orbit needs at least one magnetic node";
        return false;
    }
#ifdef MFEM_USE_MPI
    // Keep MPI ownership with the shared FEM lifecycle when SNES is the first
    // PETSc operation, including Zeeman-only runs that skip a Hypre solve.
    ensure_mpi_initialized();
#endif
    reference_m_xyz_ = ctx.state.m_xyz;
    m_full_ = reference_m_xyz_;
    return true;
}

bool FemOrbitField::prepare_driven(std::string &error) {
    return prepare_driven_impl(error, false);
}

bool FemOrbitField::prepare_driven_impl(std::string &error, bool allow_static_current_torque) {
    auto &ctx = context_;
    autonomous_prepared_ = false;
    autonomous_reference_current_a_per_m2_ = 0.0;
    periodic_bloch_operator_ready_ = false;
    periodic_cell_ = false;
    if (!ctx.mfem_context.ready || mfem_device_requests_gpu(ctx) ||
        ctx.mfem_context.selected_device_index >= 0 ||
        ctx.base_plan.fe_order != 1 || ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
        error = "Driven FEM orbit requires an initialized FEM CPU P1 FP64 context";
        return false;
    }
    const auto &material = ctx.material_fields.material;
    if (!ctx.base_plan.precession_enabled || !std::isfinite(material.damping) || material.damping < 0.0) {
        error = "Driven FEM orbit requires precession and finite non-negative Gilbert damping";
        return false;
    }
    if (!ctx.material_fields.alpha_field.empty() &&
        ctx.material_fields.alpha_field.size() != static_cast<std::size_t>(ctx.mesh.n_nodes)) {
        error = "Driven FEM orbit nodal Gilbert damping does not match the mesh";
        return false;
    }
    if (!ctx.zeeman.regional_drives.empty() || ctx.zeeman.h_drive_materialized ||
        std::any_of(ctx.zeeman.h_drive_xyz.begin(), ctx.zeeman.h_drive_xyz.end(),
                    [](double value) { return value != 0.0; }) ||
        ctx.stt.zhang_li_enabled ||
        (!allow_static_current_torque && (ctx.stt.slonczewski_enabled || ctx.sot.enabled)) ||
        ctx.thermal_brown.temperature != 0.0 || ctx.oersted.has_cylinder ||
        ctx.oersted.has_explicit_field || ctx.oersted.has_scaled_basis_field ||
        ctx.oersted.has_stage_callback || ctx.stage_transport.has_stage_callback ||
        ctx.tunnel_transport.enabled || ctx.tier2_spin_transport.enabled ||
        ctx.magnetoelastic.enabled || ctx.cpu_mechanics != nullptr || ctx.gpu_mechanics != nullptr) {
        error = "Driven FEM orbit accepts only the request RF drive; extra drives, torques, and magnetomechanics are unavailable";
        return false;
    }
    if (ctx.interfacial_anisotropy.enabled &&
        ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        error = "Driven FEM orbit requires a variational interfacial anisotropy";
        return false;
    }
    if (ctx.frozen_spins.enabled()) {
        error = "Driven FEM orbit constraints for frozen spins are unavailable";
        return false;
    }
    if (!std::isfinite(material.gyromagnetic_ratio) || material.gyromagnetic_ratio <= 0.0) {
        error = "Driven FEM orbit requires a positive finite gyromagnetic ratio";
        return false;
    }

    std::vector<double> nodal_ms_mass;
    if (!compute_ms_weighted_nodal_mass(ctx, nodal_ms_mass, error)) {
        return false;
    }
    const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
    if (nodal_ms_mass.size() != nodes || ctx.mesh.magnetic_node_mask.size() != nodes ||
        ctx.state.m_xyz.size() != 3 * nodes) {
        error = "Driven FEM orbit needs consistent magnetization and mass layouts";
        return false;
    }

    constexpr double mu0 = 1.2566370614359173e-6;
    magnetic_nodes_.clear();
    orbit_nodes_.clear();
    orbit_spin_index_by_node_.assign(nodes, std::numeric_limits<std::size_t>::max());
    weights_.clear();
    alpha_by_spin_.clear();
    const bool has_periodic_pairs = !ctx.mesh.periodic_node_pairs.empty();
    const auto &anisotropy = ctx.anisotropy;
    const bool check_easy_axes = has_periodic_pairs && anisotropy.uniaxial_enabled &&
        (!anisotropy.uniaxial_axis_x_field.empty() ||
         !anisotropy.uniaxial_axis_y_field.empty() ||
         !anisotropy.uniaxial_axis_z_field.empty());
    if (check_easy_axes && (anisotropy.uniaxial_axis_x_field.size() != nodes ||
                            anisotropy.uniaxial_axis_y_field.size() != nodes ||
                            anisotropy.uniaxial_axis_z_field.size() != nodes)) {
        error = "Driven FEM periodic orbit anisotropy axis fields must match the mesh";
        return false;
    }
    const std::size_t class_count = has_periodic_pairs
        ? static_cast<std::size_t>(ctx.mesh.periodic_reduced_node_count) : nodes;
    if (has_periodic_pairs &&
        (ctx.mesh.periodic_reduced_node.size() != nodes ||
         ctx.mesh.periodic_representative_nodes.size() != class_count ||
         class_count == 0u || ctx.mesh.periodic_map_revision == 0u ||
         ctx.mesh.periodic_node_pairs.size() % 2u != 0u)) {
        error = "Driven FEM periodic orbit requires a complete, revisioned period-pair class map";
        return false;
    }
    std::vector<std::uint8_t> class_is_magnetic(class_count, 0u);
    std::vector<double> class_weight(class_count, 0.0);
    std::vector<double> class_alpha(class_count, 0.0);
    std::vector<std::size_t> class_to_spin(class_count, std::numeric_limits<std::size_t>::max());
    bool has_damped_active_spin = false;
    std::vector<std::size_t> class_representative(class_count);
    for (std::size_t c = 0; c < class_count; ++c) {
        class_representative[c] = has_periodic_pairs
            ? static_cast<std::size_t>(ctx.mesh.periodic_representative_nodes[c]) : c;
        if (class_representative[c] >= nodes) {
            error = "Driven FEM periodic orbit representative is outside the mesh";
            return false;
        }
    }
    if (has_periodic_pairs) {
        const auto check_field_size = [&](const std::vector<double> &field, const char *label) {
            if (!field.empty() && field.size() != nodes) {
                error = std::string("Driven FEM periodic orbit ") + label + " does not match the mesh";
                return false;
            }
            return true;
        };
        if (!check_field_size(ctx.material_fields.Ms_field, "Ms_field") ||
            (anisotropy.uniaxial_enabled &&
             (!check_field_size(ctx.material_fields.Ku_field, "Ku_field") ||
              !check_field_size(ctx.material_fields.Ku2_field, "Ku2_field"))) ||
            (anisotropy.cubic_enabled &&
             (!check_field_size(ctx.material_fields.Kc1_field, "Kc1_field") ||
              !check_field_size(ctx.material_fields.Kc2_field, "Kc2_field") ||
              !check_field_size(ctx.material_fields.Kc3_field, "Kc3_field")))) {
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
    for (std::size_t i = 0; i < nodes; ++i) {
        std::size_t c = i;
        if (has_periodic_pairs) {
            c = static_cast<std::size_t>(ctx.mesh.periodic_reduced_node[i]);
            if (c >= class_count) {
                error = "Driven FEM periodic orbit node class is outside the class map";
                return false;
            }
        }
        const bool active = ctx.mesh.magnetic_node_mask[i] != 0u;
        if (active) {
            if (has_periodic_pairs) {
                const std::size_t rep = class_representative[c];
                if (!periodic_scalar_consistent(ctx.material_fields.Ms_field, i, rep, "Ms_field") ||
                    (anisotropy.uniaxial_enabled &&
                     (!periodic_scalar_consistent(ctx.material_fields.Ku_field, i, rep, "Ku_field") ||
                      !periodic_scalar_consistent(ctx.material_fields.Ku2_field, i, rep, "Ku2_field"))) ||
                    (anisotropy.cubic_enabled &&
                     (!periodic_scalar_consistent(ctx.material_fields.Kc1_field, i, rep, "Kc1_field") ||
                      !periodic_scalar_consistent(ctx.material_fields.Kc2_field, i, rep, "Kc2_field") ||
                      !periodic_scalar_consistent(ctx.material_fields.Kc3_field, i, rep, "Kc3_field")))) {
                    return false;
                }
            }
            if (check_easy_axes && i != class_representative[c] &&
                (scalar_field_value(ctx.material_fields.Ku_field, i, anisotropy.uniaxial_Ku) != 0.0 ||
                 scalar_field_value(ctx.material_fields.Ku2_field, i, anisotropy.uniaxial_Ku2) != 0.0)) {
                const auto axis = local_anisotropy::easy_axis(ctx, i);
                const auto ref = local_anisotropy::easy_axis(ctx, class_representative[c]);
                // Both uniaxial terms are even in m.u, hence u and -u agree.
                const double sign = local_anisotropy::dot_array3(axis, ref) < 0.0 ? -1.0 : 1.0;
                for (std::size_t j = 0; j < 3; ++j) {
                    if (!(std::abs(axis[j] - sign * ref[j]) <= 1e-12)) {
                        error = "Driven FEM periodic orbit has an inconsistent easy axis within a node class";
                        return false;
                    }
                }
            }
            const double alpha = ctx.material_fields.alpha_field.empty()
                ? material.damping : ctx.material_fields.alpha_field[i];
            if (!std::isfinite(alpha) || alpha < 0.0) {
                error = "Driven FEM orbit requires finite non-negative alpha at every magnetic node";
                return false;
            }
            const double weight = mu0 * nodal_ms_mass[i] / material.gyromagnetic_ratio;
            if (!std::isfinite(weight) || weight <= 0.0) {
                error = "Driven FEM orbit requires positive Ms-weighted mass at every magnetic node";
                return false;
            }
            magnetic_nodes_.push_back(i);
            if (class_is_magnetic[c] == 0u) {
                class_is_magnetic[c] = 1u;
                class_alpha[c] = alpha;
                class_weight[c] = weight;
            } else {
                const double scale = std::max({1.0, std::abs(class_alpha[c]), std::abs(alpha)});
                if (std::abs(class_alpha[c] - alpha) > 256.0 *
                        std::numeric_limits<double>::epsilon() * scale) {
                    error = "Driven FEM periodic orbit has inconsistent Gilbert alpha within a node class";
                    return false;
                }
                class_weight[c] += weight;
            }
            if (!std::isfinite(class_weight[c])) {
                error = "Driven FEM periodic orbit class action overflowed";
                return false;
            }
        } else if (class_is_magnetic[c] != 0u) {
            error = "Driven FEM periodic orbit period-pair class mixes magnetic and air nodes";
            return false;
        }
    }
    if (has_periodic_pairs) {
        for (std::size_t i = 0; i < nodes; ++i) {
            const std::size_t c = static_cast<std::size_t>(ctx.mesh.periodic_reduced_node[i]);
            if ((ctx.mesh.magnetic_node_mask[i] != 0u) != (class_is_magnetic[c] != 0u)) {
                error = "Driven FEM periodic orbit period-pair class mixes magnetic and air nodes";
                return false;
            }
        }
    }
    for (std::size_t c = 0; c < class_count; ++c) {
        if (class_is_magnetic[c] == 0u) {
            continue;
        }
        const std::size_t representative = class_representative[c];
        if (ctx.mesh.magnetic_node_mask[representative] == 0u ||
            (has_periodic_pairs &&
             ctx.mesh.periodic_reduced_node[representative] != c)) {
            error = "Driven FEM periodic orbit representative is not an active member of its node class";
            return false;
        }
        const std::size_t spin = orbit_nodes_.size();
        class_to_spin[c] = spin;
        orbit_nodes_.push_back(representative);
        weights_.push_back(class_weight[c]);
        alpha_by_spin_.push_back(class_alpha[c]);
        has_damped_active_spin = has_damped_active_spin || class_alpha[c] > 0.0;
    }
    for (std::size_t i = 0; i < nodes; ++i) {
        if (ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const std::size_t c = has_periodic_pairs
            ? static_cast<std::size_t>(ctx.mesh.periodic_reduced_node[i]) : i;
        if (c >= class_to_spin.size() ||
            class_to_spin[c] == std::numeric_limits<std::size_t>::max()) {
            error = "Driven FEM periodic orbit magnetic node has no active class";
            return false;
        }
        orbit_spin_index_by_node_[i] = class_to_spin[c];
    }
    if (magnetic_nodes_.empty() || orbit_nodes_.empty()) {
        error = "Driven FEM orbit needs at least one magnetic node";
        return false;
    }
    if (!has_damped_active_spin) {
        error = "Driven FEM orbit requires positive Gilbert damping on at least one active magnetic node";
        return false;
    }
    periodic_cell_ = has_periodic_pairs;
#ifdef MFEM_USE_MPI
    ensure_mpi_initialized();
#endif
    reference_m_xyz_ = ctx.state.m_xyz;
    m_full_ = reference_m_xyz_;
    return true;
}

bool FemOrbitField::prepare_autonomous(std::string &error) {
    auto &ctx = context_;
    autonomous_prepared_ = false;
    autonomous_reference_current_a_per_m2_ = 0.0;
    periodic_bloch_operator_ready_ = false;
    periodic_cell_ = false;

    const bool has_cpp = ctx.stt.slonczewski_enabled;
    const bool has_sot = ctx.sot.enabled;
    if (has_cpp == has_sot || ctx.stt.zhang_li_enabled) {
        error = "Autonomous FEM orbit requires exactly one CPP-v2 or prescribed-SOT-v1 source";
        return false;
    }
    if (!ctx.mesh.periodic_node_pairs.empty()) {
        error = "Autonomous FEM orbit does not support periodic boundary conditions";
        return false;
    }
    if (!ctx.material_fields.Ms_element_field.empty()) {
        error = "Autonomous FEM orbit requires nodal or scalar Ms consistent with current torque evaluation";
        return false;
    }
    if (ctx.interfacial_anisotropy.enabled &&
        ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        error = "Autonomous FEM orbit requires a variational static effective field";
        return false;
    }
    if (ctx.exchange.mfem.use_consistent_mass) {
        error = "Autonomous FEM orbit requires lumped exchange mass";
        return false;
    }

    double reference_current = 0.0;
    if (has_cpp) {
        if (ctx.stt.formula_version != FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V2 ||
            ctx.stt.realization_version !=
                FULLMAG_FEM_STT_REALIZATION_SLONCZEWSKI_THIN_LAYER_V1) {
            error = "Autonomous FEM orbit supports only canonical CPP-v2 thin-layer torque";
            return false;
        }
        if (!(ctx.stt.free_layer_thickness > 0.0) ||
            !std::isfinite(ctx.stt.free_layer_thickness)) {
            error = "Autonomous FEM CPP-v2 requires a positive explicit free-layer thickness";
            return false;
        }

        const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
        const auto elements = static_cast<std::size_t>(ctx.mesh.n_elements);
        const auto &active_nodes = ctx.stt.active_node_mask;
        const auto &active_elements = ctx.stt.active_element_mask;
        if (active_nodes.empty() != active_elements.empty()) {
            error = "Autonomous FEM CPP active-node and active-element masks must be both explicit or both implicit";
            return false;
        }
        if (!active_nodes.empty()) {
            if (active_nodes.size() != nodes || active_elements.size() != elements ||
                ctx.mesh.magnetic_node_mask.size() != nodes ||
                ctx.mesh.magnetic_element_mask.size() != elements ||
                ctx.mesh.cell_offsets.size() != elements + 1u) {
                error = "Autonomous FEM CPP active masks or mesh topology have inconsistent dimensions";
                return false;
            }
            std::vector<std::uint8_t> selected_vertex(nodes, 0u);
            bool has_selected_element = false;
            for (std::size_t node = 0u; node < nodes; ++node) {
                if (active_nodes[node] > 1u) {
                    error = "Autonomous FEM CPP active-node mask must contain only zero or one";
                    return false;
                }
            }
            for (std::size_t element = 0u; element < elements; ++element) {
                if (active_elements[element] > 1u) {
                    error = "Autonomous FEM CPP active-element mask must contain only zero or one";
                    return false;
                }
                if (active_elements[element] == 0u) {
                    continue;
                }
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
        }

        const auto &current = ctx.stt.current_density_am2;
        const auto &normal = ctx.stt.stack_normal;
        const double normal_norm = std::hypot(normal[0], normal[1], normal[2]);
        const double current_norm = std::hypot(current[0], current[1], current[2]);
        if (!std::isfinite(normal_norm) || normal_norm <= 1e-30 ||
            !std::isfinite(current_norm) || current_norm == 0.0) {
            error = "Autonomous FEM CPP current and stack normal must be finite and nonzero";
            return false;
        }
        // Form J - (J.n)n componentwise. The difference of squared norms
        // loses transverse components below sqrt(eps) and rejects some
        // exactly collinear oblique currents with a spurious O(sqrt(eps)).
        std::array<double, 3> axis{};
        double projection = 0.0;
        for (std::size_t k = 0u; k < axis.size(); ++k) {
            axis[k] = normal[k] / normal_norm;
            projection += current[k] * axis[k];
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
    } else {
        if (ctx.sot.formula_version != FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1 ||
            ctx.sot.envelope_kind != FULLMAG_FEM_TIME_CONSTANT ||
            ctx.sot.envelope_value != 1.0 || !std::isfinite(ctx.sot.current_density_am2) ||
            ctx.sot.current_density_am2 == 0.0 || !std::isfinite(ctx.sot.thickness) ||
            !(ctx.sot.thickness > 0.0)) {
            error = "Autonomous FEM orbit supports only signed, nonzero prescribed-SOT-v1 with unit constant envelope";
            return false;
        }
        if (!ctx.sot.active_node_mask.empty()) {
            const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
            if (ctx.sot.active_node_mask.size() != nodes ||
                ctx.mesh.magnetic_node_mask.size() != nodes) {
                error = "Autonomous FEM SOT active-node mask must match the FEM node count";
                return false;
            }
            bool selected = false;
            for (std::size_t node = 0u; node < nodes; ++node) {
                const auto value = ctx.sot.active_node_mask[node];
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
        }
        reference_current = ctx.sot.current_density_am2;
    }

    if (ctx.zeeman.h_drive_materialized ||
        std::any_of(ctx.zeeman.h_drive_xyz.begin(), ctx.zeeman.h_drive_xyz.end(),
                    [](double value) { return value != 0.0; })) {
        error = "Autonomous FEM orbit does not accept additional time-dependent or RF field perturbations";
        return false;
    }
    if (!prepare_driven_impl(error, true)) {
        return false;
    }
    if (alpha_by_spin_.empty() ||
        std::any_of(alpha_by_spin_.begin(), alpha_by_spin_.end(),
                    [](double alpha) { return !std::isfinite(alpha) || alpha <= 0.0; })) {
        error = "Autonomous FEM orbit requires positive finite Gilbert alpha on every active magnetic spin";
        return false;
    }

    const auto full_size = 3u * static_cast<std::size_t>(ctx.mesh.n_nodes);
    torque_m_full_.assign(full_size, 0.0);
    torque_rhs_full_.assign(full_size, 0.0);
    autonomous_reference_current_a_per_m2_ = reference_current;
    autonomous_prepared_ = true;
    return true;
}

bool FemOrbitField::evaluate_current_torque_batch(
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double current_density_a_per_m2,
    double *direct_torque_aos,
    std::string &error)
{
    if (!autonomous_prepared_ || phase_count == 0u || spin_count == 0u ||
        spin_count != orbit_nodes_.size() ||
        phase_rad == nullptr || magnetization_aos == nullptr || direct_torque_aos == nullptr ||
        !std::isfinite(current_density_a_per_m2) ||
        autonomous_reference_current_a_per_m2_ == 0.0) {
        error = "Autonomous FEM torque batch received invalid state, current, or buffer dimensions";
        return false;
    }
    if (spin_count > std::numeric_limits<std::size_t>::max() / 3u) {
        error = "Autonomous FEM torque batch spin count overflows its AoS layout";
        return false;
    }
    const std::size_t active_stride = 3u * spin_count;
    const std::size_t node_count = static_cast<std::size_t>(context_.mesh.n_nodes);
    if (node_count > std::numeric_limits<std::size_t>::max() / 3u ||
        phase_count > std::numeric_limits<std::size_t>::max() / active_stride ||
        torque_m_full_.size() != 3u * node_count || torque_rhs_full_.size() != 3u * node_count) {
        error = "Autonomous FEM torque batch dimensions overflow or do not match prepared workspace";
        return false;
    }
    const double scale = current_density_a_per_m2 / autonomous_reference_current_a_per_m2_;
    if (!std::isfinite(scale)) {
        error = "Autonomous FEM trial-current scale is not finite";
        return false;
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        std::fill(torque_rhs_full_.begin(), torque_rhs_full_.end(), 0.0);
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const auto node = orbit_nodes_[spin];
            if (node >= node_count) {
                error = "Autonomous FEM torque spin map contains a node outside the mesh";
                return false;
            }
            std::copy_n(magnetization_aos + phase * active_stride + 3u * spin, 3u,
                        torque_m_full_.data() + 3u * node);
        }
        double max_rhs = 0.0;
        if (context_.stt.slonczewski_enabled) {
            add_slonczewski_stt_rhs_aos(context_, torque_m_full_, torque_rhs_full_);
        } else {
            add_sot_rhs_aos(context_, torque_m_full_, torque_rhs_full_, max_rhs, 0.0, 0.0);
        }
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const auto node = orbit_nodes_[spin];
            for (std::size_t component = 0u; component < 3u; ++component) {
                direct_torque_aos[phase * active_stride + 3u * spin + component] =
                    scale * torque_rhs_full_[3u * node + component];
            }
        }
    }
    return true;
}

namespace {
using BlochComplex = std::complex<double>;
constexpr double kBlochMu0 = 1.2566370614359173e-6;

bool finite_complex(const BlochComplex &value) noexcept {
    return std::isfinite(value.real()) && std::isfinite(value.imag());
}

bool factor_hermitian_positive_definite(
    std::vector<BlochComplex> &matrix, std::size_t n, std::string &error)
{
    if (n == 0u || matrix.size() != n * n) {
        error = "periodic Bloch Ms mass has inconsistent dimensions";
        return false;
    }
    double scale = 0.0;
    double defect = 0.0;
    for (std::size_t i = 0u; i < n; ++i) {
        for (std::size_t j = 0u; j < n; ++j) {
            const BlochComplex value = matrix[i * n + j];
            if (!finite_complex(value)) {
                error = "periodic Bloch Ms mass contains a non-finite entry";
                return false;
            }
            scale = std::max(scale, std::abs(value));
            defect = std::max(defect,
                std::abs(value - std::conj(matrix[j * n + i])));
        }
    }
    if (!(scale > 0.0) || defect > 1.0e-10 * scale) {
        error = "periodic Bloch Ms mass is not Hermitian to assembly tolerance";
        return false;
    }
    for (std::size_t i = 0u; i < n; ++i) {
        if (std::abs(matrix[i * n + i].imag()) > 1.0e-10 * scale) {
            error = "periodic Bloch Ms mass has a complex diagonal";
            return false;
        }
        for (std::size_t j = i + 1u; j < n; ++j) {
            const BlochComplex average = 0.5 *
                (matrix[i * n + j] + std::conj(matrix[j * n + i]));
            matrix[i * n + j] = average;
            matrix[j * n + i] = std::conj(average);
        }
    }
    for (std::size_t i = 0u; i < n; ++i) {
        for (std::size_t j = 0u; j <= i; ++j) {
            BlochComplex value = matrix[i * n + j];
            for (std::size_t k = 0u; k < j; ++k) {
                value -= matrix[i * n + k] * std::conj(matrix[j * n + k]);
            }
            if (i == j) {
                const double diagonal_scale = std::max(scale, std::abs(value.real()));
                if (std::abs(value.imag()) > 1.0e-10 * diagonal_scale ||
                    !std::isfinite(value.real()) || value.real() <= 0.0) {
                    error = "periodic Bloch Ms mass is not positive definite";
                    return false;
                }
                matrix[i * n + i] = std::sqrt(value.real());
            } else {
                const BlochComplex diagonal = matrix[j * n + j];
                if (!finite_complex(diagonal) || diagonal.real() <= 0.0 ||
                    diagonal.imag() != 0.0) {
                    error = "periodic Bloch Ms mass Cholesky pivot is invalid";
                    return false;
                }
                matrix[i * n + j] = value / diagonal.real();
            }
        }
        for (std::size_t j = i + 1u; j < n; ++j) {
            matrix[i * n + j] = BlochComplex{};
        }
    }
    return true;
}

bool solve_hermitian_factor(
    const std::vector<BlochComplex> &factor,
    std::size_t n,
    std::vector<BlochComplex> &work,
    std::string &error)
{
    if (n == 0u || factor.size() != n * n || work.size() != n) {
        error = "periodic Bloch Ms solve received inconsistent dimensions";
        return false;
    }
    for (std::size_t i = 0u; i < n; ++i) {
        for (std::size_t j = 0u; j < i; ++j) {
            work[i] -= factor[i * n + j] * work[j];
        }
        const double diagonal = factor[i * n + i].real();
        if (!finite_complex(work[i]) || !std::isfinite(diagonal) || diagonal <= 0.0) {
            error = "periodic Bloch Ms forward solve failed";
            return false;
        }
        work[i] /= diagonal;
    }
    for (std::size_t reverse = 0u; reverse < n; ++reverse) {
        const std::size_t i = n - 1u - reverse;
        for (std::size_t j = i + 1u; j < n; ++j) {
            work[i] -= std::conj(factor[j * n + i]) * work[j];
        }
        const double diagonal = factor[i * n + i].real();
        if (!finite_complex(work[i]) || !std::isfinite(diagonal) || diagonal <= 0.0) {
            error = "periodic Bloch Ms backward solve failed";
            return false;
        }
        work[i] /= diagonal;
    }
    if (!std::all_of(work.begin(), work.end(), finite_complex)) {
        error = "periodic Bloch Ms solve produced a non-finite result";
        return false;
    }
    return true;
}

#if FULLMAG_HAS_MFEM_STACK
// The periodic source already owns the Gamma Poisson solve. The map from
// magnetization to demag field is linear for a fixed mesh and material.
// Apply it to one Cartesian basis vector per magnetic class. No subtraction
// of two large total fields, and no new Poisson solve per Hill column/phase.
bool prepare_periodic_gamma_demag(
    Context &ctx,
    const std::vector<std::size_t> &spin_index_by_node,
    const std::vector<std::size_t> &representatives,
    std::vector<BlochComplex> &field,
    std::string &error)
{
    const auto stride = 3u * representatives.size();
    std::vector<double> direction(3u * spin_index_by_node.size());
    std::vector<double> response(direction.size());
    field.resize(stride * stride);
    for (std::size_t column = 0u; column < stride; ++column) {
        if (poll_interrupt(ctx)) {
            error = "periodic Gamma demag interrupted during field assembly";
            return false;
        }
        std::fill(direction.begin(), direction.end(), 0.0);
        for (std::size_t node = 0u; node < spin_index_by_node.size(); ++node) {
            if (spin_index_by_node[node] == column / 3u) {
                direction[3u * node + column % 3u] = 1.0;
            }
        }
        double energy = 0.0;
        if (!compute_fresh_demag_field_for_magnetization(
                ctx, direction, response, energy, true, nullptr, error) ||
            response.size() != direction.size()) {
            if (error.empty()) {
                error = poll_interrupt(ctx) ? "periodic Gamma demag interrupted" :
                    "periodic Gamma demag could not apply the source Poisson operator";
            }
            return false;
        }
        for (std::size_t row = 0u; row < stride; ++row) {
            const auto node = representatives[row / 3u];
            const double value = response[3u * node + row % 3u];
            if (!std::isfinite(value)) {
                error = "periodic Gamma demag field column is non-finite";
                return false;
            }
            field[row * stride + column] = value;
        }
    }
    return true;
}

bool prepare_periodic_bloch_demag(
    Context &ctx,
    const std::vector<std::size_t> &spin_index_by_node,
    std::size_t spin_count,
    const std::vector<BlochComplex> &node_phase,
    const double q_xyz_rad_per_m[3],
    std::vector<BlochComplex> &field,
    std::string &error)
{
    using namespace fullmag::fem::frequency_domain;
    const auto &poisson = ctx.poisson_demag;
    const auto *full_poisson = poisson.poisson_bc_op;
    auto *potential_space = poisson.potential_fes;
    const std::size_t node_count = node_phase.size();
    if (ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET ||
        !poisson.ready || !poisson.periodic_reduced_ready || poisson.ess_tdof_list.empty() ||
        !ctx.mesh.scalar_potential_tie_pairs.empty() || full_poisson == nullptr ||
        !full_poisson->Finalized() || potential_space == nullptr ||
        full_poisson->Height() != potential_space->GetTrueVSize() ||
        full_poisson->Width() != potential_space->GetTrueVSize()) {
        error = "nonzero-Q driven Bloch demag requires the source's periodic Dirichlet airbox";
        return false;
    }
    const auto full_potential_count = static_cast<std::size_t>(full_poisson->Height());
    // Match the static field recovery for the uniform-Ms realization.
    const auto &nodal_ms = ctx.material_fields.Ms_field;
    const auto &element_ms = ctx.material_fields.Ms_element_field;
    if ((!nodal_ms.empty() && nodal_ms.size() != node_count) ||
        (!element_ms.empty() && element_ms.size() != ctx.mesh.magnetic_element_mask.size())) {
        error = "periodic Bloch demag material layout disagrees with the source mesh";
        return false;
    }
    double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
    if (!nodal_ms.empty()) {
        const auto first_spin = std::find(spin_index_by_node.begin(), spin_index_by_node.end(), 0u);
        if (first_spin == spin_index_by_node.end()) {
            error = "periodic Bloch demag has no source magnetic representative";
            return false;
        }
        uniform_ms = nodal_ms[static_cast<std::size_t>(first_spin - spin_index_by_node.begin())];
    } else if (!element_ms.empty()) {
        const auto &mask = ctx.mesh.magnetic_element_mask;
        const auto first_element = std::find(mask.begin(), mask.end(), 1u);
        if (first_element == mask.end()) {
            error = "periodic Bloch demag has no source magnetic element";
            return false;
        }
        uniform_ms = element_ms[static_cast<std::size_t>(first_element - mask.begin())];
    }
    const auto matches_ms = [uniform_ms](double value) {
        return std::abs(value - uniform_ms) <= 1.0e-12 * uniform_ms;
    };
    if (!std::isfinite(uniform_ms) || uniform_ms <= 0.0) {
        error = "periodic Bloch demag requires positive finite Ms";
        return false;
    }
    for (std::size_t node = 0u; node < nodal_ms.size(); ++node) {
        if (spin_index_by_node[node] < spin_count && !matches_ms(nodal_ms[node])) {
            error = "periodic Bloch demag requires uniform nodal Ms";
            return false;
        }
    }
    for (std::size_t element = 0u; element < element_ms.size(); ++element) {
        if (ctx.mesh.magnetic_element_mask[element] != 0u && !matches_ms(element_ms[element])) {
            error = "periodic Bloch demag requires uniform element Ms";
            return false;
        }
    }

    const auto &mesh = *potential_space->GetMesh();
    const auto *node_class = ctx.mesh.periodic_reduced_node.data();
    const auto class_count = ctx.mesh.periodic_reduced_node_count;
    std::vector<std::array<double, 3>> vertex_translation, potential_translation;
    std::vector<std::uint32_t> potential_class;
    std::uint64_t potential_class_count = 0u;
    if (!build_periodic_vertex_translations_from_mesh(mesh, node_class, class_count,
            ctx.mesh.periodic_node_pairs.data(), ctx.mesh.periodic_node_pairs.size(),
            vertex_translation, error) ||
        !build_periodic_potential_dof_classes(mesh, *potential_space, node_class, class_count,
            vertex_translation, potential_class, potential_translation, potential_class_count, error)) {
        return false;
    }
    if (potential_class != poisson.periodic_potential_reduced_dof ||
        potential_class_count != poisson.periodic_potential_reduced_dof_count ||
        potential_class.size() != full_potential_count ||
        potential_translation.size() != full_potential_count) {
        error = "periodic Bloch demag potential class map differs from its source";
        return false;
    }
    const auto inactive = std::numeric_limits<std::size_t>::max();
    std::vector<bool> essential(potential_class_count, false);
    for (const int dof : poisson.ess_tdof_list) {
        if (dof < 0 || static_cast<std::size_t>(dof) >= full_potential_count) {
            error = "periodic Bloch demag has an invalid source Dirichlet DOF";
            return false;
        }
        essential[potential_class[static_cast<std::size_t>(dof)]] = true;
    }
    std::vector<std::size_t> free_by_class(essential.size(), inactive);
    std::size_t free_count = 0u;
    for (std::size_t cls = 0u; cls < essential.size(); ++cls) {
        if (!essential[cls]) {
            free_by_class[cls] = free_count++;
        }
    }
    if (free_count == 0u || free_count > 1024u) {
        error = "periodic Bloch demag requires 1..1024 free potential classes";
        return false;
    }
    std::vector<std::size_t> potential_dof(full_potential_count);
    std::vector<BlochComplex> potential_phase(full_potential_count);
    for (std::size_t dof = 0u; dof < full_potential_count; ++dof) {
        potential_dof[dof] = free_by_class[potential_class[dof]];
        double angle = 0.0;
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            angle += q_xyz_rad_per_m[axis] * potential_translation[dof][axis];
        }
        if (!std::isfinite(angle)) {
            error = "periodic Bloch demag potential phase is not finite";
            return false;
        }
        potential_phase[dof] = std::exp(BlochComplex(0.0, -angle));
    }

    const auto *row_offset = full_poisson->GetI();
    const auto *column_index = full_poisson->GetJ();
    const auto *entries = full_poisson->GetData();
    std::vector<BlochComplex> reduced_poisson(free_count * free_count);
    for (std::size_t row = 0u; row < full_potential_count; ++row) {
        const auto i = potential_dof[row];
        if (i == inactive) {
            continue;
        }
        for (int entry = row_offset[row]; entry < row_offset[row + 1u]; ++entry) {
            const auto column = static_cast<std::size_t>(column_index[entry]);
            if (column >= full_potential_count || !std::isfinite(entries[entry])) {
                error = "periodic Bloch demag Poisson matrix has an invalid CSR entry";
                return false;
            }
            const auto j = potential_dof[column];
            if (j != inactive) {
                reduced_poisson[i * free_count + j] +=
                    std::conj(potential_phase[row]) * entries[entry] * potential_phase[column];
            }
        }
    }
    double poisson_scale = 0.0;
    for (std::size_t i = 0u; i < free_count; ++i) {
        poisson_scale = std::max(poisson_scale, reduced_poisson[i * free_count + i].real());
    }
    if (!std::isfinite(poisson_scale) || poisson_scale <= 0.0) {
        error = "periodic Bloch demag reduced Poisson matrix has invalid scale";
        return false;
    }

    const auto magnetic_dofs = 3u * spin_count;
    std::vector<BlochComplex> charge(free_count * magnetic_dofs);
    std::vector<double> trial_m(3u * node_count);
    for (std::size_t column = 0u; column < magnetic_dofs; ++column) {
        if (poll_interrupt(ctx)) {
            error = "periodic Bloch demag interrupted during Poisson source assembly";
            return false;
        }
        for (std::size_t part = 0u; part < 2u; ++part) {
            std::fill(trial_m.begin(), trial_m.end(), 0.0);
            bool nonzero = false;
            for (std::size_t node = 0u; node < node_count; ++node) {
                if (spin_index_by_node[node] == column / 3u) {
                    const auto value = part == 0u ? node_phase[node].real() : node_phase[node].imag();
                    trial_m[3u * node + column % 3u] = value;
                    nonzero = nonzero || value != 0.0;
                }
            }
            // Untranslated spins have no imaginary source. A small nonzero
            // Bloch phase must still contribute, even arbitrarily close to Gamma.
            if (!nonzero) continue;
            mfem::Vector *full_charge = nullptr;
            if (!assemble_demag_poisson_rhs(ctx, trial_m, full_charge, error) ||
                full_charge == nullptr || full_charge->Size() != full_poisson->Height()) {
                if (error.empty()) {
                    error = "periodic Bloch demag could not assemble the source Poisson RHS";
                }
                return false;
            }
            for (std::size_t dof = 0u; dof < full_potential_count; ++dof) {
                if (potential_dof[dof] == inactive) {
                    continue;
                }
                const double value = (*full_charge)[static_cast<int>(dof)];
                charge[potential_dof[dof] * magnetic_dofs + column] +=
                    std::conj(potential_phase[dof]) *
                        (part == 0u ? BlochComplex(value, 0.0) : BlochComplex(0.0, value));
            }
        }
    }
    std::vector<BlochComplex> adjoint(magnetic_dofs * free_count);
    for (std::size_t i = 0u; i < free_count; ++i) {
        for (std::size_t j = 0u; j < magnetic_dofs; ++j) {
            adjoint[j * free_count + i] = std::conj(charge[i * magnetic_dofs + j]);
        }
    }

    FloquetDynamicDemagKProblem problem;
    problem.q_dof_count = magnetic_dofs;
    problem.phi_dof_count = free_count;
    problem.a_qphi_row_major = adjoint.data();
    problem.a_qphi_value_count = adjoint.size();
    problem.a_phiq_row_major = charge.data();
    problem.a_phiq_value_count = charge.size();
    problem.p_row_major = reduced_poisson.data();
    problem.p_value_count = reduced_poisson.size();
    std::copy_n(q_xyz_rad_per_m, 3u, problem.k_rad_per_m);
    problem.pivot_tolerance = 1.0e-14 * poisson_scale;
    const auto split_stride = 2u * magnetic_dofs;
    std::vector<double> schur(split_stride * split_stride);
    FloquetDynamicDemagKDiagnostics diagnostics;
    if (build_floquet_dynamic_demag_k_real_split(problem, schur.data(), schur.size(),
                                              &diagnostics) != FrequencyDomainStatus::ok ||
        !diagnostics.potential_solve_certified || diagnostics.certified_rhs_count != magnetic_dofs ||
        diagnostics.max_abs_hermitian_residual >
            1.0e-10 * std::max(diagnostics.max_abs_schur_entry, 1.0e-300)) {
        error = std::string("periodic Bloch demag failed Poisson or Hermiticity certification: ") +
            diagnostics.error_message;
        return false;
    }

    if (poll_interrupt(ctx)) {
        error = "periodic Bloch demag interrupted after Poisson factorization";
        return false;
    }

    std::vector<double> nodal_mass;
    if (!compute_ms_weighted_nodal_mass(ctx, nodal_mass, error) ||
        nodal_mass.size() != node_count) {
        if (error.empty()) {
            error = "periodic Bloch demag could not recover the source lumped Ms mass";
        }
        return false;
    }
    std::vector<double> spin_mass(spin_count, 0.0);
    for (std::size_t node = 0u; node < node_count; ++node) {
        if (spin_index_by_node[node] < spin_count) {
            spin_mass[spin_index_by_node[node]] += nodal_mass[node];
        }
    }
    field.resize(magnetic_dofs * magnetic_dofs);
    for (std::size_t i = 0u; i < magnetic_dofs; ++i) {
        const double mass = spin_mass[i / 3u];
        if (!std::isfinite(mass) || mass <= 0.0) {
            error = "periodic Bloch demag magnetic class mass is not finite and positive";
            return false;
        }
        for (std::size_t j = 0u; j < magnetic_dofs; ++j) {
            field[i * magnetic_dofs + j] = BlochComplex(
                schur[i * split_stride + j],
                schur[(i + magnetic_dofs) * split_stride + j]) / mass;
        }
    }
    return true;
}
#endif

} // namespace

bool FemOrbitField::prepare_periodic_cell_bloch(
    const double q_xyz_rad_per_m[3], std::string &error)
{
    autonomous_prepared_ = false;
    autonomous_reference_current_a_per_m2_ = 0.0;
    auto &ctx = context_;
    periodic_bloch_operator_ready_ = false;
    periodic_bloch_exchange_.clear();
    periodic_gamma_difference_ = false;
    periodic_demag_derivative_.clear();
    if (!periodic_cell_ || q_xyz_rad_per_m == nullptr ||
        ctx.mesh.periodic_node_pairs.empty() ||
        ctx.mesh.periodic_node_pairs.size() % 2u != 0u ||
        ctx.mesh.periodic_reduced_node.size() != ctx.mesh.n_nodes ||
        ctx.mesh.nodes_xyz.size() != 3u * static_cast<std::size_t>(ctx.mesh.n_nodes)) {
        error = "periodic-cell Bloch Floquet requires a complete P1 period-pair mesh";
        return false;
    }
    for (std::size_t axis = 0u; axis < 3u; ++axis) {
        if (!std::isfinite(q_xyz_rad_per_m[axis])) {
            error = "periodic-cell Bloch Q must be a finite signed Cartesian vector in rad/m";
            return false;
        }
        periodic_bloch_q_xyz_rad_per_m_[axis] = q_xyz_rad_per_m[axis];
    }

    const auto &nodes = ctx.mesh.nodes_xyz;
    std::array<double, 3> coordinate_min{
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity()};
    std::array<double, 3> coordinate_max{
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity()};
    for (std::size_t node = 0u; node < ctx.mesh.n_nodes; ++node) {
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            const double coordinate = nodes[3u * node + axis];
            if (!std::isfinite(coordinate)) {
                error = "periodic-cell Bloch mesh coordinates contain a non-finite value";
                return false;
            }
            coordinate_min[axis] = std::min(coordinate_min[axis], coordinate);
            coordinate_max[axis] = std::max(coordinate_max[axis], coordinate);
        }
    }
    double geometry_scale = 0.0;
    for (std::size_t axis = 0u; axis < 3u; ++axis) {
        geometry_scale = std::max(geometry_scale,
            coordinate_max[axis] - coordinate_min[axis]);
    }
    std::vector<std::array<double, 3>> translation_basis;
    for (std::size_t pair = 0u; pair < ctx.mesh.periodic_node_pairs.size(); pair += 2u) {
        const std::size_t a = ctx.mesh.periodic_node_pairs[pair];
        const std::size_t b = ctx.mesh.periodic_node_pairs[pair + 1u];
        if (a >= ctx.mesh.n_nodes || b >= ctx.mesh.n_nodes ||
            ctx.mesh.periodic_reduced_node[a] != ctx.mesh.periodic_reduced_node[b]) {
            error = "periodic-cell Bloch period-pair references an invalid node class";
            return false;
        }
        std::array<double, 3> vector{};
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            vector[axis] = nodes[3u * b + axis] - nodes[3u * a + axis];
        }
        for (const auto &basis : translation_basis) {
            double projection = 0.0;
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                projection += vector[axis] * basis[axis];
            }
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                vector[axis] -= projection * basis[axis];
            }
        }
        const double length = std::sqrt(vector[0] * vector[0] +
            vector[1] * vector[1] + vector[2] * vector[2]);
        if (length > 1.0e-12 * std::max(geometry_scale, 1.0e-12)) {
            for (double &value : vector) {
                value /= length;
            }
            translation_basis.push_back(vector);
        }
    }
    if (translation_basis.empty()) {
        error = "periodic-cell Bloch mesh has no nonzero period-pair translation";
        return false;
    }
    const double q_norm = std::hypot(
        q_xyz_rad_per_m[0], q_xyz_rad_per_m[1], q_xyz_rad_per_m[2]);
    if (!std::isfinite(q_norm)) {
        error = "periodic-cell Bloch Q norm is non-finite";
        return false;
    }
    double q_projection[3]{0.0, 0.0, 0.0};
    for (const auto &basis : translation_basis) {
        double projection = 0.0;
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            projection += q_xyz_rad_per_m[axis] * basis[axis];
        }
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            q_projection[axis] += projection * basis[axis];
        }
    }
    const double q_residual_norm = std::hypot(
        q_xyz_rad_per_m[0] - q_projection[0],
        q_xyz_rad_per_m[1] - q_projection[1],
        q_xyz_rad_per_m[2] - q_projection[2]);
    if (!std::isfinite(q_residual_norm) ||
        q_residual_norm > 1.0e-10 * q_norm + 1.0e-14) {
        error = "periodic-cell Bloch Q has a component outside the period-pair translation span";
        return false;
    }
    const bool q_zero = q_norm == 0.0;
    const bool unsupported_nonlocal = ctx.dmi.interfacial_enabled ||
        ctx.dmi.rotated_interfacial_enabled || ctx.dmi.bulk_enabled ||
        ctx.interlayer_exchange.enabled || ctx.exchange_bias.enabled ||
        ctx.interfacial_anisotropy.enabled;
    if (!q_zero && unsupported_nonlocal) {
        error = "nonzero-Q periodic-cell Floquet does not support DMI, interlayer exchange, exchange bias or interfacial anisotropy";
        return false;
    }
    if (!q_zero && ctx.demag.enabled && translation_basis.size() >= 3u) {
        error = "periodic Bloch demag requires an open outer Dirichlet boundary";
        return false;
    }
    const bool gamma_poisson = ctx.demag.enabled &&
        ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET &&
        ctx.poisson_demag.periodic_reduced_ready;
    periodic_gamma_difference_ = q_zero &&
        (unsupported_nonlocal || (ctx.demag.enabled && !gamma_poisson));
    if (periodic_gamma_difference_ || (!ctx.exchange.enabled && !ctx.demag.enabled)) {
        periodic_bloch_operator_ready_ = true;
        return true;
    }
#if !FULLMAG_HAS_MFEM_STACK
    error = "periodic-cell Bloch fields require the native MFEM stack";
    periodic_bloch_operator_ready_ = false;
    return false;
#else
    const std::size_t node_count = static_cast<std::size_t>(ctx.mesh.n_nodes);
    const std::size_t spin_count = orbit_nodes_.size();
    if (spin_count == 0u || spin_count > 256u ||
        ctx.mesh.periodic_representative_nodes.size() !=
            static_cast<std::size_t>(ctx.mesh.periodic_reduced_node_count)) {
        error = "periodic-cell Bloch P1 operator exceeds the certified tangent dimension or has an invalid class map";
        periodic_bloch_operator_ready_ = false;
        return false;
    }
    std::vector<BlochComplex> node_phase(node_count, BlochComplex(1.0, 0.0));
    for (std::size_t node = 0u; node < node_count; ++node) {
        const std::size_t class_index = ctx.mesh.periodic_reduced_node[node];
        if (class_index >= ctx.mesh.periodic_representative_nodes.size()) {
            error = "periodic-cell Bloch node class is outside the representative map";
            periodic_bloch_operator_ready_ = false;
            return false;
        }
        const std::size_t representative =
            ctx.mesh.periodic_representative_nodes[class_index];
        if (representative >= node_count) {
            error = "periodic Bloch node representative is outside the source mesh";
            periodic_bloch_operator_ready_ = false;
            return false;
        }
        double phase = 0.0;
        for (std::size_t axis = 0u; axis < 3u; ++axis) {
            phase += q_xyz_rad_per_m[axis] *
                (nodes[3u * node + axis] - nodes[3u * representative + axis]);
        }
        if (!std::isfinite(phase)) {
            error = "periodic-cell Bloch nodal phase is non-finite";
            periodic_bloch_operator_ready_ = false;
            return false;
        }
        node_phase[node] = std::exp(BlochComplex(0.0, -phase));
    }
    if (ctx.demag.enabled) {
        const bool ok = q_zero
            ? prepare_periodic_gamma_demag(ctx, orbit_spin_index_by_node_, orbit_nodes_,
                                           periodic_demag_derivative_, error)
            : prepare_periodic_bloch_demag(ctx, orbit_spin_index_by_node_, spin_count,
                                           node_phase, q_xyz_rad_per_m, periodic_demag_derivative_, error);
        if (!ok) return false;
    }
    if (!ctx.exchange.enabled) {
        periodic_bloch_operator_ready_ = true;
        return true;
    }
    auto *exchange_form = static_cast<mfem::BilinearForm *>(ctx.exchange.mfem.exchange_form);
    auto *mass_form = static_cast<mfem::BilinearForm *>(ctx.exchange.mfem.mass_form);
    if (exchange_form == nullptr ||
        (ctx.exchange.mfem.use_consistent_mass && mass_form == nullptr)) {
        error = "periodic-cell Bloch exchange requires the source handle's assembled P1 stiffness and selected Ms mass forms";
        periodic_bloch_operator_ready_ = false;
        return false;
    }
    const mfem::SparseMatrix &stiffness = exchange_form->SpMat();
    if (stiffness.Height() != static_cast<int>(node_count) ||
        stiffness.Width() != static_cast<int>(node_count)) {
        error = "periodic-cell Bloch P1 stiffness dimensions do not match the mesh nodes";
        periodic_bloch_operator_ready_ = false;
        return false;
    }
    const auto project_sparse_form = [&](const mfem::SparseMatrix &source,
                                         std::vector<BlochComplex> &projected) {
        if (source.Height() != static_cast<int>(node_count) ||
            source.Width() != static_cast<int>(node_count)) {
            error = "periodic-cell Bloch P1 form dimensions do not match the mesh nodes";
            return false;
        }
        const int *row_offsets = source.GetI();
        const int *columns = source.GetJ();
        const double *values = source.GetData();
        if (row_offsets == nullptr || columns == nullptr || values == nullptr) {
            error = "periodic-cell Bloch P1 form has no assembled CSR data";
            return false;
        }
        projected.assign(spin_count * spin_count, BlochComplex{});
        for (std::size_t row = 0u; row < node_count; ++row) {
            const std::size_t row_spin = orbit_spin_index_by_node_[row];
            if (row_spin >= spin_count) {
                continue;
            }
            for (int entry = row_offsets[row]; entry < row_offsets[row + 1u]; ++entry) {
                const int column = columns[entry];
                if (column < 0 || static_cast<std::size_t>(column) >= node_count ||
                    !std::isfinite(values[entry])) {
                    error = "periodic-cell Bloch P1 form CSR contains an invalid entry";
                    return false;
                }
                const std::size_t col_spin =
                    orbit_spin_index_by_node_[static_cast<std::size_t>(column)];
                if (col_spin >= spin_count) {
                    continue;
                }
                projected[row_spin * spin_count + col_spin] +=
                    std::conj(node_phase[row]) * values[entry] *
                    node_phase[static_cast<std::size_t>(column)];
            }
        }
        double scale = 0.0;
        double defect = 0.0;
        for (std::size_t i = 0u; i < spin_count; ++i) {
            for (std::size_t j = 0u; j < spin_count; ++j) {
                const auto value = projected[i * spin_count + j];
                scale = std::max(scale, std::abs(value));
                defect = std::max(defect, std::abs(value -
                    std::conj(projected[j * spin_count + i])));
            }
        }
        if (!std::isfinite(scale) || defect > 1.0e-10 * std::max(scale, 1.0e-300)) {
            error = "periodic-cell Bloch P1 form lost Hermitian symmetry under C(Q) projection";
            return false;
        }
        for (std::size_t i = 0u; i < spin_count; ++i) {
            for (std::size_t j = i + 1u; j < spin_count; ++j) {
                const BlochComplex average = 0.5 *
                    (projected[i * spin_count + j] +
                     std::conj(projected[j * spin_count + i]));
                projected[i * spin_count + j] = average;
                projected[j * spin_count + i] = std::conj(average);
            }
            projected[i * spin_count + i] =
                BlochComplex(projected[i * spin_count + i].real(), 0.0);
        }
        return true;
    };
    if (!project_sparse_form(stiffness, periodic_bloch_exchange_)) {
        return false;
    }
    // K_Q and M_Q do not depend on the orbital phase or on the tangent
    // direction. Solve once for the columns of the field map without forming
    // an explicit inverse. Lumped mass needs only a real row scaling.
    if (ctx.exchange.mfem.use_consistent_mass) {
        std::vector<BlochComplex> factor;
        if (!project_sparse_form(mass_form->SpMat(), factor) ||
            !factor_hermitian_positive_definite(factor, spin_count, error)) {
            return false;
        }
        std::vector<BlochComplex> column(spin_count);
        for (std::size_t j = 0; j < spin_count; ++j) {
            for (std::size_t i = 0; i < spin_count; ++i) {
                column[i] = periodic_bloch_exchange_[i * spin_count + j];
            }
            if (!solve_hermitian_factor(factor, spin_count, column, error)) {
                return false;
            }
            for (std::size_t i = 0; i < spin_count; ++i) {
                periodic_bloch_exchange_[i * spin_count + j] = (-2.0 / kBlochMu0) * column[i];
            }
        }
    } else {
        std::vector<double> nodal_ms_mass;
        if (!compute_ms_weighted_nodal_mass(ctx, nodal_ms_mass, error) ||
            nodal_ms_mass.size() != node_count) {
            if (error.empty()) {
                error = "periodic-cell Bloch requires the source P1 Ms-weighted lumped mass";
            }
            return false;
        }
        std::vector<double> class_mass(spin_count, 0.0);
        for (const auto node : magnetic_nodes_) {
            const double value = nodal_ms_mass[node];
            if (!std::isfinite(value) || value <= 0.0) {
                error = "periodic-cell Bloch P1 Ms-weighted lumped mass is invalid";
                return false;
            }
            class_mass[orbit_spin_index_by_node_[node]] += value;
        }
        for (std::size_t i = 0; i < spin_count; ++i) {
            if (!(class_mass[i] > 0.0) || !std::isfinite(class_mass[i])) {
                error = "periodic-cell Bloch lumped class mass is invalid";
                return false;
            }
            const double scale = (-2.0 / kBlochMu0) / class_mass[i];
            for (std::size_t j = 0; j < spin_count; ++j) {
                periodic_bloch_exchange_[i * spin_count + j] *= scale;
            }
        }
    }
    if (!std::all_of(periodic_bloch_exchange_.begin(), periodic_bloch_exchange_.end(),
                     finite_complex)) {
        error = "periodic-cell Bloch exchange field map has non-finite entries";
        return false;
    }
    periodic_bloch_operator_ready_ = true;
    return true;
#endif
}

bool FemOrbitField::evaluate_periodic_cell_bloch(
    const double q_xyz_rad_per_m[3],
    std::size_t phase_count,
    const double *phase_rad,
    const double *base_magnetization_aos,
    const std::complex<double> *delta_magnetization_aos,
    std::complex<double> *delta_effective_field_aos,
    std::string &error)
{
    const std::size_t spin_count = orbit_nodes_.size();
    if (!periodic_bloch_operator_ready_ || q_xyz_rad_per_m == nullptr ||
        phase_rad == nullptr || base_magnetization_aos == nullptr ||
        delta_magnetization_aos == nullptr || delta_effective_field_aos == nullptr ||
        phase_count == 0u || spin_count == 0u ||
        phase_count > std::numeric_limits<std::size_t>::max() / spin_count / 3u) {
        error = "periodic-cell Bloch field received invalid or unprepared buffers";
        return false;
    }
    for (std::size_t axis = 0u; axis < 3u; ++axis) {
        if (q_xyz_rad_per_m[axis] != periodic_bloch_q_xyz_rad_per_m_[axis]) {
            error = "periodic-cell Bloch field Q differs from its prepared signed Q vector";
            return false;
        }
    }
    const std::size_t value_count = phase_count * spin_count * 3u;
    const std::size_t stride = spin_count * 3u;
    std::fill_n(delta_effective_field_aos, value_count, BlochComplex{});
    if (!periodic_gamma_difference_ && context_.exchange.enabled &&
        periodic_bloch_exchange_.size() != spin_count * spin_count) {
        error = "periodic-cell Bloch exchange field map is not prepared";
        return false;
    }
    if (!periodic_gamma_difference_ && context_.demag.enabled &&
        periodic_demag_derivative_.size() != stride * stride) {
        error = "periodic-cell Bloch demag field map is not prepared";
        return false;
    }
    std::vector<double> plus, minus, h_plus, h_minus;
    if (periodic_gamma_difference_) {
        plus.resize(stride);
        minus.resize(stride);
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        if (!std::isfinite(phase_rad[phase])) {
            error = "periodic-cell Bloch phase grid contains a non-finite value";
            return false;
        }
        const auto *base = base_magnetization_aos + phase * stride;
        const auto *delta = delta_magnetization_aos + phase * stride;
        auto *dh = delta_effective_field_aos + phase * stride;
        for (std::size_t i = 0u; i < stride; ++i) {
            if (!std::isfinite(base[i]) || !finite_complex(delta[i])) {
                error = "periodic-cell Bloch base orbit or perturbation is non-finite";
                return false;
            }
        }
        if (periodic_gamma_difference_) {
            // At Gamma, additional nonlocal fields can use the full periodic
            // provider. Normalize the probe so the step is independent of the
            // amplitude and phase of the complex eigenvector.
            constexpr double step = 1.0e-5;
            for (int part = 0; part < 2; ++part) {
                const auto direction = [&](std::size_t i) {
                    return part == 0 ? delta[i].real() : delta[i].imag();
                };
                double scale = 0.0;
                for (std::size_t i = 0; i < stride; ++i) {
                    scale = std::max(scale, std::abs(direction(i)));
                }
                if (scale == 0.0) {
                    continue;
                }
                for (std::size_t i = 0; i < stride; ++i) {
                    const double increment = step * (direction(i) / scale);
                    plus[i] = base[i] + increment;
                    minus[i] = base[i] - increment;
                }
                if (!evaluate(plus, h_plus, error) || !evaluate(minus, h_minus, error)) {
                    return false;
                }
                for (std::size_t i = 0; i < stride; ++i) {
                    const double derivative = ((h_plus[i] - h_minus[i]) / (2.0 * step)) * scale;
                    dh[i] += part == 0 ? BlochComplex(derivative, 0.0)
                                       : BlochComplex(0.0, derivative);
                }
            }
        } else {
            // A nodal dH/dm commutes with the phase lift. The constant bias
            // and prescribed RF have zero field derivative. Their contribution
            // to delta-m cross H is accounted for by the Gilbert operator.
            for (std::size_t source = 0; source < spin_count; ++source) {
                const auto *dm = delta + 3u * source;
                if (dm[0] == BlochComplex{} && dm[1] == BlochComplex{} && dm[2] == BlochComplex{}) {
                    continue;
                }
                if (context_.exchange.enabled) {
                    for (std::size_t target = 0; target < spin_count; ++target) {
                        const auto entry = periodic_bloch_exchange_[target * spin_count + source];
                        for (std::size_t j = 0; j < 3; ++j) {
                            dh[3u * target + j] += entry * dm[j];
                        }
                    }
                }
                // The Poisson derivative includes all Cartesian couplings.
                // A Hill column generally has only one active source spin.
                if (!periodic_demag_derivative_.empty()) {
                    for (std::size_t row = 0u; row < stride; ++row) {
                        const auto *block = periodic_demag_derivative_.data() + row * stride + 3u * source;
                        dh[row] += block[0] * dm[0] + block[1] * dm[1] + block[2] * dm[2];
                    }
                }
                if (!context_.anisotropy.uniaxial_enabled && !context_.anisotropy.cubic_enabled) {
                    continue;
                }
                const auto node = orbit_nodes_[source];
                const auto *m = base + 3u * source;
                const std::array<double, 3> state{m[0], m[1], m[2]};
                local_anisotropy::Matrix3 jacobian{};
                std::array<double, 3> h_ani{};
                local_anisotropy::add_uniaxial_anisotropy_jacobian(
                    context_, state, node, jacobian, h_ani);
                local_anisotropy::add_cubic_anisotropy_jacobian(
                    context_, state, node, jacobian, h_ani);
                for (std::size_t i = 0; i < 3; ++i) {
                    for (std::size_t j = 0; j < 3; ++j) {
                        dh[3u * source + i] += jacobian[i][j] * dm[j];
                    }
                }
            }
        }
        if (!std::all_of(dh, dh + stride, finite_complex)) {
            error = "periodic-cell Bloch field derivative is non-finite";
            return false;
        }
    }
    return true;
}

bool FemOrbitField::evaluate(
    const std::vector<double> &m_active, std::vector<double> &h_active, std::string &error) {
    if (magnetic_nodes_.empty() || orbit_nodes_.empty() || m_full_.empty() ||
        m_active.size() != 3u * orbit_nodes_.size()) {
        error = "FEM orbit magnetization must match the prepared periodic representative ordering";
        return false;
    }
    for (std::size_t i = 0; i < magnetic_nodes_.size(); ++i) {
        const std::size_t node = magnetic_nodes_[i];
        const std::size_t spin = orbit_spin_index_by_node_[node];
        if (spin >= orbit_nodes_.size()) {
            error = "FEM orbit magnetic node is missing its periodic representative";
            return false;
        }
        std::copy_n(m_active.data() + 3u * spin, 3u, m_full_.data() + 3u * node);
    }
    if (!compute_effective_fields_for_magnetization(
            context_, m_full_, 0.0, h_exchange_, h_demag_, h_full_,
            nullptr, nullptr, true, nullptr, error, 0, DemagFieldEvaluation::Fresh)) {
        if (error.empty()) {
            error = "Conservative FEM field evaluation interrupted";
        }
        return false;
    }
    h_active.resize(3u * orbit_nodes_.size());
    for (std::size_t i = 0; i < orbit_nodes_.size(); ++i) {
        std::copy_n(h_full_.data() + 3u * orbit_nodes_[i], 3u, h_active.data() + 3u * i);
    }
    return true;
}

} // namespace fullmag::fem::nonlinear
