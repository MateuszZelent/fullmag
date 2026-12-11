#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <cmath>

namespace fullmag::fem::nonlinear {

FemOrbitField::FemOrbitField(Context &context) : context_(context) {}

bool FemOrbitField::prepare(std::string &error) {
    auto &ctx = context_;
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
    auto &ctx = context_;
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
        ctx.stt.zhang_li_enabled || ctx.stt.slonczewski_enabled || ctx.sot.enabled ||
        ctx.thermal_brown.temperature != 0.0 || ctx.oersted.has_cylinder ||
        ctx.oersted.has_explicit_field || ctx.oersted.has_scaled_basis_field ||
        ctx.oersted.has_stage_callback || ctx.stage_transport.has_stage_callback ||
        ctx.tunnel_transport.enabled || ctx.tier2_spin_transport.enabled ||
        ctx.magnetoelastic.enabled || ctx.cpu_mechanics != nullptr || ctx.gpu_mechanics != nullptr) {
        error = "Driven FEM orbit accepts only the request RF drive; extra drives, torques, and magnetomechanics are unavailable";
        return false;
    }
    if (ctx.frozen_spins.enabled() || !ctx.mesh.periodic_node_pairs.empty()) {
        error = "Driven FEM orbit constraints for frozen or periodic nodes are unavailable";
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
    weights_.clear();
    alpha_by_spin_.clear();
    bool has_damped_active_spin = false;
    for (std::size_t i = 0; i < nodes; ++i) {
        if (ctx.mesh.magnetic_node_mask[i] == 0) {
            continue;
        }
        const double weight = mu0 * nodal_ms_mass[i] / material.gyromagnetic_ratio;
        const double alpha = ctx.material_fields.alpha_field.empty()
            ? material.damping : ctx.material_fields.alpha_field[i];
        if (!std::isfinite(weight) || weight <= 0.0 || !std::isfinite(alpha) || alpha < 0.0) {
            error = "Driven FEM orbit requires positive Ms-weighted mass and finite non-negative alpha at every magnetic node";
            return false;
        }
        magnetic_nodes_.push_back(i);
        weights_.push_back(weight);
        alpha_by_spin_.push_back(alpha);
        has_damped_active_spin = has_damped_active_spin || alpha > 0.0;
    }
    if (magnetic_nodes_.empty()) {
        error = "Driven FEM orbit needs at least one magnetic node";
        return false;
    }
    if (!has_damped_active_spin) {
        error = "Driven FEM orbit requires positive Gilbert damping on at least one active magnetic node";
        return false;
    }
#ifdef MFEM_USE_MPI
    ensure_mpi_initialized();
#endif
    reference_m_xyz_ = ctx.state.m_xyz;
    m_full_ = reference_m_xyz_;
    return true;
}

bool FemOrbitField::evaluate(
    const std::vector<double> &m_active, std::vector<double> &h_active, std::string &error) {
    if (magnetic_nodes_.empty() || m_full_.empty() || m_active.size() != 3 * magnetic_nodes_.size()) {
        error = "FEM orbit magnetization must match the prepared magnetic node ordering";
        return false;
    }
    for (std::size_t i = 0; i < magnetic_nodes_.size(); ++i) {
        std::copy_n(m_active.data() + 3 * i, 3, m_full_.data() + 3 * magnetic_nodes_[i]);
    }
    if (!compute_effective_fields_for_magnetization(
            context_, m_full_, 0.0, h_exchange_, h_demag_, h_full_,
            nullptr, nullptr, true, nullptr, error, 0, DemagFieldEvaluation::Fresh)) {
        if (error.empty()) {
            error = "Conservative FEM field evaluation interrupted";
        }
        return false;
    }
    h_active.resize(m_active.size());
    for (std::size_t i = 0; i < magnetic_nodes_.size(); ++i) {
        std::copy_n(h_full_.data() + 3 * magnetic_nodes_[i], 3, h_active.data() + 3 * i);
    }
    return true;
}

} // namespace fullmag::fem::nonlinear
