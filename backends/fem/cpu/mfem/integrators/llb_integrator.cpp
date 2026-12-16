/*
 * Native FEM CPU Brillouin-Landau LLB integrator source contract.
 *
 * This source owns validation of LLB plan fields, Brillouin-Landau longitudinal
 * restoring field evaluation, and singularity-free R^3 LLB RHS evaluation on
 * CPU AoS fields. It does not own RK stage orchestration, GPU kernel launches,
 * or C ABI entrypoints.
 */

#include "cpu/mfem/integrators/llb_integrator.hpp"

#include "context.hpp"
#include "core/llb_math.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag::fem {

bool validate_llb_plan_fields(const Context &ctx, std::string &error)
{
    const LlbRuntimeState &llb = ctx.llb;
    if (!llb.enabled) {
        return true;
    }
    if (ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
        error = "FEM Brillouin-Landau LLB requires FP64 precision (precision=double); FP32 is unsupported";
        return false;
    }
    if (ctx.thermal_brown.temperature > 0.0) {
        error = "FEM Brillouin-Landau LLB cannot be combined with classical LLG Brown thermal noise; use llb_enable_thermal_noise instead";
        return false;
    }
    if (!std::isfinite(llb.temperature_k) || llb.temperature_k < 0.0) {
        error = "LLB temperature_k must be finite and >= 0";
        return false;
    }
    if (!std::isfinite(llb.spin_s) || llb.spin_s <= 0.0) {
        error = "LLB spin_s must be finite and > 0";
        return false;
    }
    if (!std::isfinite(llb.lambda_damp) || llb.lambda_damp <= 0.0) {
        error = "LLB lambda_damp must be finite and > 0";
        return false;
    }
    if (!std::isfinite(llb.mu_at_j_per_t) || llb.mu_at_j_per_t <= 0.0) {
        error = "LLB mu_at_j_per_t must be finite and > 0";
        return false;
    }
    if (!std::isfinite(llb.curie_temperature_k) || llb.curie_temperature_k <= 0.0) {
        error = "LLB curie_temperature_k must be finite and > 0";
        return false;
    }
    if (!std::isfinite(llb.m_reg) || llb.m_reg <= 0.0) {
        error = "LLB m_reg must be finite and > 0";
        return false;
    }
    if (!llb.tc_field.empty()) {
        if (llb.tc_field.size() != static_cast<size_t>(ctx.mesh.n_nodes)) {
            error = "LLB tc_field length " + std::to_string(llb.tc_field.size()) +
                " does not match n_nodes=" + std::to_string(ctx.mesh.n_nodes);
            return false;
        }
        const bool use_magnetic_mask =
            !ctx.mesh.magnetic_node_mask.empty() &&
            ctx.mesh.magnetic_node_mask.size() == llb.tc_field.size();
        for (size_t i = 0; i < llb.tc_field.size(); ++i) {
            const double tc_i = llb.tc_field[i];
            const bool is_magnetic = !use_magnetic_mask || ctx.mesh.magnetic_node_mask[i] != 0u;
            if (!std::isfinite(tc_i) || tc_i < 0.0 || (is_magnetic && tc_i <= 0.0)) {
                error = "LLB tc_field contains invalid value " + std::to_string(tc_i) +
                    " at index " + std::to_string(i) +
                    (is_magnetic ? " (must be finite and > 0 on magnetic nodes)"
                                 : " (must be finite and >= 0 on non-magnetic nodes)");
                return false;
            }
        }
    }
    if (!ctx.material_fields.Ms_element_field.empty()) {
        error = "FEM Brillouin-Landau LLB does not support element-DG0 Ms_element_field; use scalar Ms or nodal Ms_field";
        return false;
    }
    return true;
}

void add_llb_longitudinal_field_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_eff_xyz)
{
    const LlbRuntimeState &llb = ctx.llb;
    if (!llb.enabled) {
        return;
    }
    const size_t n = m_xyz.size() / 3u;
    if (h_eff_xyz.size() < n * 3u) {
        return;
    }
    const bool use_magnetic_mask = !ctx.mesh.magnetic_node_mask.empty();
    const bool allow_zero_ms = ctx.material_fields.allow_zero_ms;
    const double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
    const auto &ms_field = ctx.material_fields.Ms_field;

    for (size_t i = 0; i < n; ++i) {
        if (use_magnetic_mask && ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        if (allow_zero_ms) {
            const double ms_i = scalar_field_value(ms_field, i, uniform_ms);
            if (!(ms_i > 0.0)) {
                continue;
            }
        }
        const size_t base = i * 3u;
        const double mx = m_xyz[base + 0];
        const double my = m_xyz[base + 1];
        const double mz = m_xyz[base + 2];
        const double m_norm = std::sqrt(mx * mx + my * my + mz * mz);
        const double tc_i = scalar_field_value(llb.tc_field, i, llb.curie_temperature_k);
        const double coeff = llb_math::longitudinal_field_coeff(
            llb.spin_s,
            llb.mu_at_j_per_t,
            llb.temperature_k,
            tc_i,
            m_norm);
        h_eff_xyz[base + 0] += coeff * mx;
        h_eff_xyz[base + 1] += coeff * my;
        h_eff_xyz[base + 2] += coeff * mz;
    }
}

void llb_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    const std::vector<double> &h_eff_xyz,
    double dt_seconds,
    uint64_t step_index,
    std::vector<double> &rhs_xyz,
    double &max_rhs)
{
    const LlbRuntimeState &llb = ctx.llb;
    const size_t n = m_xyz.size() / 3u;
    rhs_xyz.resize(m_xyz.size());
    max_rhs = 0.0;

    const bool use_magnetic_mask = !ctx.mesh.magnetic_node_mask.empty();
    if (use_magnetic_mask && ctx.mesh.magnetic_node_mask.size() != n) {
        std::fill(rhs_xyz.begin(), rhs_xyz.end(), 0.0);
        max_rhs = std::numeric_limits<double>::infinity();
        return;
    }

    const double gamma0 = ctx.material_fields.material.gyromagnetic_ratio;
    const double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
    const auto &ms_field = ctx.material_fields.Ms_field;
    const bool allow_zero_ms = ctx.material_fields.allow_zero_ms;
    const auto &volumes = !ctx.integration_weights.mfem_lumped_mass.empty()
        ? ctx.integration_weights.mfem_lumped_mass
        : ctx.mesh.node_volumes;
    const bool has_periodic =
        !ctx.mesh.periodic_reduced_node.empty() &&
        ctx.mesh.periodic_reduced_node.size() == n;
    const bool precession_enabled = ctx.base_plan.precession_enabled;

    for (size_t i = 0; i < n; ++i) {
        const size_t base = i * 3u;
        if (use_magnetic_mask && ctx.mesh.magnetic_node_mask[i] == 0u) {
            rhs_xyz[base + 0] = 0.0;
            rhs_xyz[base + 1] = 0.0;
            rhs_xyz[base + 2] = 0.0;
            continue;
        }
        const double ms_i = scalar_field_value(ms_field, i, uniform_ms);
        if (allow_zero_ms && !(ms_i > 0.0)) {
            rhs_xyz[base + 0] = 0.0;
            rhs_xyz[base + 1] = 0.0;
            rhs_xyz[base + 2] = 0.0;
            continue;
        }
        const double tc_i = scalar_field_value(llb.tc_field, i, llb.curie_temperature_k);
        const double vol_i = (i < volumes.size()) ? volumes[i] : 0.0;
        const uint64_t noise_key = has_periodic
            ? static_cast<uint64_t>(ctx.mesh.periodic_reduced_node[i])
            : static_cast<uint64_t>(i);

        double rx = 0.0;
        double ry = 0.0;
        double rz = 0.0;
        llb_math::evaluate_llb_node_rhs(
            m_xyz[base + 0], m_xyz[base + 1], m_xyz[base + 2],
            h_eff_xyz[base + 0], h_eff_xyz[base + 1], h_eff_xyz[base + 2],
            gamma0,
            llb.lambda_damp,
            llb.temperature_k,
            tc_i,
            llb.m_reg,
            precession_enabled,
            llb.enable_thermal_noise,
            ms_i,
            vol_i,
            dt_seconds,
            llb.thermal_seed,
            step_index,
            noise_key,
            rx, ry, rz);

        rhs_xyz[base + 0] = rx;
        rhs_xyz[base + 1] = ry;
        rhs_xyz[base + 2] = rz;
        max_rhs = std::max(max_rhs, vector_norm3(rx, ry, rz));
    }
}

} // namespace fullmag::fem
