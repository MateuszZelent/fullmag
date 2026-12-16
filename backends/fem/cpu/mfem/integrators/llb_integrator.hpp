#pragma once

/*
 * Native FEM CPU Brillouin-Landau LLB runtime state and AoS operators.
 *
 * Owns LLB configuration storage, plan validation, longitudinal molecular
 * field accumulation H_parallel(m, T, Tc(r)), and singularity-free R^3
 * LLB RHS evaluation (including optional Evans FDT stochastic noise).
 */

#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

struct LlbRuntimeState {
    bool enabled = false;
    double temperature_k = 0.0;
    double spin_s = 1.5;
    double lambda_damp = 0.0;
    double mu_at_j_per_t = 0.0;
    double curie_temperature_k = 0.0;
    double m_reg = 1.0e-12;
    bool enable_thermal_noise = false;
    uint64_t thermal_seed = 0u;
    std::vector<double> tc_field;
};

/* Validate LLB parameters, Tc field extent/positivity, FP64 requirement,
 * and mutual exclusion with classical Brown thermal noise. */
bool validate_llb_plan_fields(const Context &ctx, std::string &error);

/* Add Brillouin-Landau longitudinal field H_parallel(m, T, Tc(r)) into h_eff_xyz. */
void add_llb_longitudinal_field_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_eff_xyz);

/* Evaluate singularity-free R^3 LLB RHS from already-composed h_eff_xyz. */
void llb_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    const std::vector<double> &h_eff_xyz,
    double dt_seconds,
    uint64_t step_index,
    std::vector<double> &rhs_xyz,
    double &max_rhs);

} // namespace fullmag::fem
