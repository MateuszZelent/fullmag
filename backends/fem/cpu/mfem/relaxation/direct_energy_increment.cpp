#include "cpu/mfem/relaxation/direct_energy_increment.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/interactions/demag.hpp"
#include "cpu/mfem/interactions/exchange_runtime.hpp"
#include "cpu/mfem/interactions/anisotropy_cubic.hpp"
#include "cpu/mfem/interactions/anisotropy_uniaxial.hpp"
#include "cpu/mfem/interactions/demag_poisson_energy.hpp"
#include "cpu/mfem/interactions/demag_poisson_error_bound.hpp"
#include "cpu/mfem/interactions/demag_poisson_runtime.hpp"
#include "cpu/mfem/interactions/exchange_bias.hpp"
#include "cpu/mfem/interactions/exchange_energy_difference.hpp"
#include "cpu/mfem/interactions/interfacial_anisotropy.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/interactions/zeeman_energy.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#include "cpu/mfem/relaxation/compensated_increment.hpp"
#include "cpu/mfem/relaxation/relaxation_math.hpp"
#include "cpu/mfem/runtime/snapshot.hpp"
#include "fem_common.hpp"
#include "src/armijo_failure.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <iomanip>
#include <limits>
#include <sstream>
#include <vector>

namespace fullmag::fem {

namespace {

// A P1 upload may retain a norm defect of eight epsilons. Squaring uses just
// over sixteen, the rest covers the rounded norm, products and sums.
double base_norm_budget()
{
    return relaxation::reduction_roundoff_bound(24u);
}

struct FrozenSphereChord {
    bool active = false;
    // mu0 ||Ms v||_L2 upper bounds for v = s, the longitudinal displacement z
    // and s - z, in J per (A m^1/2) of residual norm. Zero without demag.
    double step_work = 0.0;
    double longitudinal_work = 0.0;
    double tangent_work = 0.0;
    double base_error_norm = 0.0;
    double correction = 0.0;
    double linear = 0.0;
    double scale = 0.0;
    double correction_error = 0.0;
    double linear_error = 0.0;
};

double largest_magnetic_ms(const Context &ctx, size_t nodes)
{
    const auto &material = ctx.material_fields;
    double peak = 0.0;
    if (material.runtime && material.runtime->has_elementwise_ms()) {
        const auto &mask = ctx.mesh.magnetic_element_mask;
        for (size_t element = 0; element < ctx.mesh.n_elements; ++element) {
            if (mask.empty() || (element < mask.size() && mask[element] != 0u)) {
                peak = std::max(peak, material.runtime->realization().ms_a_per_m(element));
            }
        }
        return peak;
    }
    const auto &mask = ctx.mesh.magnetic_node_mask;
    for (size_t node = 0; node < nodes; ++node) {
        if (mask.empty() || mask[node] != 0u) {
            peak = std::max(peak, scalar_field_value(
                material.Ms_field, node, material.material.saturation_magnetisation));
        }
    }
    return peak;
}

// Work error of the constrained increment caused by the three field solves:
// mu0 | b(s).(e_m + e_t)/2 - b(z).e_0 |, bounded term by term.
double poisson_increment_error(
    const FrozenSphereChord &chord,
    double base_error_norm,
    double trial_error_norm)
{
    return 0.5 * chord.step_work * (base_error_norm + trial_error_norm) +
        chord.longitudinal_work * chord.base_error_norm;
}

// Each moving coefficient has a frozen Lagrange multiplier. Compute the
// tangent and curvature work locally, without cancelling two global sums.
// Keep the polarized constraint independently for the complete energy.
FrozenSphereChord unit_sphere_chord_correction(
    const Context &ctx,
    const std::vector<double> &m,
    const std::vector<double> &trial,
    const std::vector<double> &field,
    double base_error_norm,
    std::string &error)
{
    const auto &mask = ctx.mesh.magnetic_node_mask;
    const auto nodes = m.size() / 3u;
    if (m.empty() || m.size() % 3u != 0u || trial.size() != m.size() ||
        field.size() != m.size() || (!mask.empty() && mask.size() != nodes) ||
        ctx.exchange.mfem.use_consistent_mass) {
        error = "CPU unit-sphere chord requires matching lumped controls";
        return {};
    }
    const auto &material = ctx.material_fields;
    const bool dg0 = material.runtime && material.runtime->has_elementwise_ms();
    std::vector<double> dg0_weights;
    if (dg0) {
        dg0_weights = material.runtime->ms_weighted_nodal_mass();
    }
    const auto &mass = dg0 ? dg0_weights : ctx.integration_weights.mfem_lumped_mass;
    if (mass.size() != nodes) {
        error = "CPU unit-sphere moment weight size mismatch";
        return {};
    }
    const bool demag = ctx.demag.enabled;
    const auto &volumes = ctx.integration_weights.mfem_lumped_mass;
    double peak_ms = 0.0;
    if (demag) {
        peak_ms = largest_magnetic_ms(ctx, nodes);
        if (volumes.size() != nodes || !std::isfinite(peak_ms)) {
            error = "CPU unit-sphere Poisson bound requires nodal volumes and finite Ms";
            return {};
        }
    }
    double step_sum = 0.0, longitudinal_sum = 0.0, tangent_sum = 0.0;
    const double base_bound = base_norm_budget();
    const double trial_bound = relaxation::reduction_roundoff_bound(16u);
    relaxation::CompensatedIncrement correction, linear, scale;
    for (size_t node = 0; node < nodes; ++node) {
        const size_t i = 3u * node;
        if ((!mask.empty() && !mask[node]) ||
            (m[i] == trial[i] && m[i + 1u] == trial[i + 1u] && m[i + 2u] == trial[i + 2u])) {
            continue;
        }
        const double ms = scalar_field_value(
            material.Ms_field, node, material.material.saturation_magnetisation);
        if (material.allow_zero_ms && ms == 0.0) {
            continue;
        }
        const double w = kMu0 * (dg0 ? mass[node] : ms * mass[node]);
        if (!std::isfinite(w) || (material.allow_zero_ms ? w < 0.0 : w <= 0.0) ||
            (!dg0 && (!(ms > 0.0) || !(mass[node] > 0.0)))) {
            error = "CPU unit-sphere moment weight invalid at control " + std::to_string(node);
            return {};
        }
        double mm = 0.0, tt = 0.0, mh = 0.0, mh_abs = 0.0;
        for (size_t j = i; j < i + 3u; ++j) {
            mm += m[j] * m[j];
            tt += trial[j] * trial[j];
            mh += m[j] * field[j];
            mh_abs += std::abs(m[j] * field[j]);
        }
        if (!std::isfinite(mm) || !std::isfinite(tt) || !std::isfinite(mh_abs) ||
            std::abs(mm - 1.0) > base_bound || std::abs(tt - 1.0) > trial_bound) {
            error = "CPU unit-sphere input invalid at control " + std::to_string(node);
            return {};
        }
        const double q = mh / mm;
        if (demag) {
            // z = m (|t|^2 - |m|^2) / (2 |m|^2), polarized to keep its sign.
            double polar = 0.0;
            for (size_t j = i; j < i + 3u; ++j) {
                polar += 0.5 * (m[j] + trial[j]) * (trial[j] - m[j]);
            }
            const double ratio = polar / mm;
            double ss = 0.0, vv = 0.0;
            for (size_t j = i; j < i + 3u; ++j) {
                const double s = trial[j] - m[j];
                const double tangent = s - ratio * m[j];
                ss += s * s;
                vv += tangent * tangent;
            }
            step_sum += volumes[node] * ss;
            longitudinal_sum += volumes[node] * polar * ratio;
            tangent_sum += volumes[node] * vv;
        }
        for (size_t j = i; j < i + 3u; ++j) {
            const double s = trial[j] - m[j];
            const double ws = w * s;
            const double tangent = std::fma(q, m[j], -field[j]);
            linear.add(ws * std::fma(0.5 * q, s, tangent));
            correction.add(ws * (q * (0.5 * (m[j] + trial[j]))));
            scale.add(std::abs(ws) * (std::abs(field[j]) +
                (mh_abs / mm) * (std::abs(m[j]) + 0.5 * std::abs(s))));
        }
    }
    FrozenSphereChord result;
    result.active = true;
    result.correction = correction.value();
    result.linear = linear.value();
    result.scale = scale.value() + scale.roundoff();
    // Two three-component dots, division, weights, step and local work.
    const double local_error = relaxation::reduction_roundoff_bound(24u) * result.scale;
    result.correction_error = local_error + correction.roundoff();
    result.linear_error = local_error + linear.roundoff();
    if (demag) {
        // Nonnegative shape functions with unit sum give
        // ||Ms v||_L2^2 <= max(Ms)^2 sum_i V_i |v_i|^2 for P1 and Bernstein P2.
        const double scale_ms = kMu0 * peak_ms *
            (1.0 + relaxation::reduction_roundoff_bound(nodes + 32u));
        // The local projections lose at most a few ulps of |s|.
        const double lost = relaxation::reduction_roundoff_bound(32u) * std::sqrt(step_sum);
        result.step_work = scale_ms * std::sqrt(step_sum);
        result.longitudinal_work = scale_ms * (std::sqrt(longitudinal_sum) + lost);
        result.tangent_work = scale_ms * (std::sqrt(tangent_sum) + lost);
        result.base_error_norm = base_error_norm;
        result.linear_error += result.tangent_work * base_error_norm;
    }
    if (!std::isfinite(result.correction) || !std::isfinite(result.linear) ||
        !std::isfinite(result.correction_error) || !std::isfinite(result.linear_error)) {
        error = "CPU unit-sphere chord is non-finite";
        return {};
    }
    return result;
}

relaxation::EnergyDifference direct_energy_difference(
    Context &ctx,
    const char *algorithm_name,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const std::vector<double> &previous_h_demag,
    const fullmag_fem_step_stats &current_stats,
    const fullmag_fem_step_stats &trial_stats,
    const FrozenSphereChord &correction,
    double base_error_norm,
    std::string &error)
{
    if (ctx.tunnel_transport.enabled && ctx.tunnel_transport.interface_stt_enabled) {
        error = std::string(algorithm_name) +
            " rejects non-conservative MTJ interface-STT tunnel transport in conservative minimization";
        relaxation::EnergyDifference invalid{};
        invalid.delta_joules = invalid.absolute_term_sum_joules =
            invalid.roundoff_bound_joules = std::numeric_limits<double>::quiet_NaN();
        return invalid;
    }
    if (ctx.tier2_spin_transport.enabled && ctx.tier2_spin_transport.apply_torque_in_rk) {
        error = std::string(algorithm_name) +
            " rejects non-conservative Tier-2 Valet-Fert spin torque in conservative minimization";
        relaxation::EnergyDifference invalid{};
        invalid.delta_joules = invalid.absolute_term_sum_joules =
            invalid.roundoff_bound_joules = std::numeric_limits<double>::quiet_NaN();
        return invalid;
    }
    if (ctx.interfacial_anisotropy.enabled &&
        ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        error = std::string(algorithm_name) +
            " rejects non-variational m-dependent VCMA interfacial anisotropy in conservative minimization";
        relaxation::EnergyDifference invalid{};
        invalid.delta_joules = invalid.absolute_term_sum_joules =
            invalid.roundoff_bound_joules = std::numeric_limits<double>::quiet_NaN();
        return invalid;
    }
    const auto demag = demag_poisson_energy_difference_from_endpoint_fields(
        ctx, previous_m, trial_m, previous_h_demag, ctx.demag.h_xyz, correction.active);
    const auto zeeman = zeeman_energy_difference_from_field(
        ctx, previous_m, trial_m, correction.active);
    const auto uniaxial = uniaxial_anisotropy_energy_difference(ctx, previous_m, trial_m);
    const auto exchange = exchange_energy_difference(
        ctx, previous_m, trial_m, true, error, correction.active);
    const auto iec = interlayer_exchange_energy_difference(ctx, previous_m, trial_m);
    const auto eb = exchange_bias_energy_difference(ctx, previous_m, trial_m);
    const auto ipma = interfacial_anisotropy_energy_difference(ctx, previous_m, trial_m);
    double current_cubic_energy = 0.0;
    double trial_cubic_energy = 0.0;
    std::vector<double> cubic_field_scratch;
    compute_cubic_anisotropy_field(
        ctx, previous_m, cubic_field_scratch, &current_cubic_energy);
    compute_cubic_anisotropy_field(
        ctx, trial_m, cubic_field_scratch, &trial_cubic_energy);
    relaxation::EnergyDifference result;
    if (!std::isfinite(demag.delta_joules) || !std::isfinite(zeeman.delta_joules) ||
        !std::isfinite(uniaxial.delta_joules) || !std::isfinite(exchange.delta_joules) ||
        !std::isfinite(demag.absolute_term_sum_joules) ||
        !std::isfinite(zeeman.absolute_term_sum_joules) ||
        !std::isfinite(uniaxial.absolute_term_sum_joules) ||
        !std::isfinite(exchange.absolute_term_sum_joules) ||
        !std::isfinite(demag.roundoff_bound_joules) ||
        !std::isfinite(zeeman.roundoff_bound_joules) ||
        !std::isfinite(uniaxial.roundoff_bound_joules) ||
        !std::isfinite(exchange.roundoff_bound_joules) ||
        !std::isfinite(current_cubic_energy) || !std::isfinite(trial_cubic_energy)) {
        if (error.empty()) {
            error = std::string(algorithm_name) +
                " direct energy difference is non-finite";
        }
        result.delta_joules = result.absolute_term_sum_joules =
            result.roundoff_bound_joules = std::numeric_limits<double>::quiet_NaN();
        return result;
    }
    double residual_delta = 0.0;
    double residual_operand_abs = 0.0;
    const auto accumulate_residual = [&](double base, double trial) {
        residual_delta += trial - base;
        residual_operand_abs += std::abs(base) + std::abs(trial);
    };
    accumulate_residual(
        current_stats.drive_energy_joules,
        trial_stats.drive_energy_joules);
    accumulate_residual(
        current_stats.dmi_energy_joules,
        trial_stats.dmi_energy_joules);
#if FULLMAG_HAS_MFEM_STACK
    if (ctx.cpu_mechanics != nullptr && ctx.cpu_mechanics->active &&
        ctx.cpu_mechanics->mode == kFemMechModeQuasistatic) {
        double delta_mech = 0.0;
        double operand_mech = 0.0;
        if (!compute_cpu_mechanics_primal_dual_increment(
                ctx, previous_m, trial_m, delta_mech, operand_mech, error)) {
            result.delta_joules = result.absolute_term_sum_joules =
                result.roundoff_bound_joules = std::numeric_limits<double>::quiet_NaN();
            return result;
        }
        residual_delta += delta_mech;
        residual_operand_abs += operand_mech +
            std::abs(current_stats.magnetoelastic_energy_joules) +
            std::abs(trial_stats.magnetoelastic_energy_joules);
    } else
#endif
    {
        accumulate_residual(
            current_stats.magnetoelastic_energy_joules,
            trial_stats.magnetoelastic_energy_joules);
    }
    accumulate_residual(current_cubic_energy, trial_cubic_energy);
    if (!std::isfinite(residual_delta) || !std::isfinite(residual_operand_abs)) {
        error = std::string(algorithm_name) +
            " residual energy difference is non-finite";
        result.delta_joules = result.absolute_term_sum_joules =
            result.roundoff_bound_joules = std::numeric_limits<double>::quiet_NaN();
        return result;
    }
    result.absolute_term_sum_joules = demag.absolute_term_sum_joules +
        zeeman.absolute_term_sum_joules + uniaxial.absolute_term_sum_joules +
        exchange.absolute_term_sum_joules +
        iec.absolute_term_sum_joules + eb.absolute_term_sum_joules +
        ipma.absolute_term_sum_joules + residual_operand_abs;
    result.roundoff_bound_joules = demag.roundoff_bound_joules +
        zeeman.roundoff_bound_joules + uniaxial.roundoff_bound_joules +
        exchange.roundoff_bound_joules +
        relaxation::reduction_roundoff_bound(iec.scalar_term_count) * iec.absolute_term_sum_joules +
        relaxation::reduction_roundoff_bound(eb.scalar_term_count) * eb.absolute_term_sum_joules +
        relaxation::reduction_roundoff_bound(ipma.scalar_term_count) * ipma.absolute_term_sum_joules +
        relaxation::reduction_roundoff_bound(8u) * residual_operand_abs;
    if (correction.active) {
        // Preserve the unrounded lower register between the two readouts.
        // Each physical term contributes once, including endpoint residuals.
        relaxation::CompensatedIncrement total;
        for (double term : {demag.delta_joules, zeeman.delta_joules, uniaxial.delta_joules,
                            exchange.delta_joules, iec.delta_joules, eb.delta_joules,
                            ipma.delta_joules, residual_delta}) {
            total.add(term);
        }
        result.unit_sphere_frozen_q = true;
        result.ambient_delta_joules = total.value();
        result.constraint_correction_joules = correction.correction;
        total.add(correction.correction);
        result.delta_joules = total.value();
        result.absolute_term_sum_joules += correction.scale;
        result.roundoff_bound_joules += total.roundoff() + correction.correction_error +
            relaxation::kArmijoCoefficient * correction.linear_error;
        if (ctx.demag.enabled) {
            // ctx holds the trial solve here. A missing norm is not finite
            // and fails the evaluation below instead of passing unbounded.
            result.poisson_error_bound_joules = poisson_increment_error(
                correction, base_error_norm, published_demag_poisson_error_norm(ctx));
            result.roundoff_bound_joules += result.poisson_error_bound_joules;
        }
    } else {
        result.delta_joules = demag.delta_joules + zeeman.delta_joules +
            uniaxial.delta_joules + exchange.delta_joules +
            iec.delta_joules + eb.delta_joules + ipma.delta_joules + residual_delta;
    }
    if (!std::isfinite(result.delta_joules) || !std::isfinite(result.ambient_delta_joules) ||
        !std::isfinite(result.absolute_term_sum_joules) ||
        !std::isfinite(result.roundoff_bound_joules)) {
        error = std::string(algorithm_name) +
            " composed energy difference is non-finite";
        result.delta_joules = result.absolute_term_sum_joules =
            result.roundoff_bound_joules = std::numeric_limits<double>::quiet_NaN();
    }
    return result;
}

void evaluate_refined_armijo(
    Context &ctx,
    const char *algorithm_name,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const relaxation::EnergyDifference &ordinary_difference,
    const FrozenSphereChord &correction,
    double armijo_rhs_joules,
    DirectMinimizerArmijoResult &result,
    fullmag_fem_step_stats &profile_stats,
    std::string &error)
{
    if (!ctx.demag.enabled) {
        return;
    }
    const double ordinary_rtol = ctx.demag.solver.relative_tolerance;
    const double refinement_floor = 16.0 * std::numeric_limits<double>::epsilon();
    const double refined_rtol = std::max(refinement_floor, ordinary_rtol * 0.1);
    if (!std::isfinite(ordinary_rtol) || !std::isfinite(refined_rtol) ||
        ordinary_rtol <= refined_rtol) {
        return;
    }

    const bool airbox = ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN ||
        ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    double *target_rtol = &ctx.demag.solver.relative_tolerance;
    if (airbox) {
#if FULLMAG_HAS_MFEM_STACK
        if (ctx.poisson_demag.periodic_reduced_ready || ctx.poisson_demag.tie_reduced_ready) {
            // Reduced solvers cannot honor a temporary full-operator target.
            return;
        }
        target_rtol = &ctx.poisson_demag.armijo_relative_tolerance;
#else
        // The dependency-free facade has no Poisson operator to refine.
        return;
#endif
    }
    const auto refined_snapshot = [&](const std::vector<double> &m,
                                      fullmag_fem_step_stats &stats,
                                      const char *label) {
        // Never change a published Airbox dependency, even for one snapshot.
        double &target = *target_rtol;
        struct RestoreTarget {
            double &slot;
            double saved;
            ~RestoreTarget() { slot = saved; }
        } restore{target, target};
        target = refined_rtol;
        return relaxation::upload_and_snapshot(ctx, m, stats, algorithm_name, label, error);
    };
    fullmag_fem_step_stats refined_current_stats{};
    fullmag_fem_step_stats refined_trial_stats{};
    std::vector<double> refined_previous_h_demag;
    double refined_previous_error_norm = 0.0;
    const int current_status = refined_snapshot(
        previous_m, refined_current_stats, "Armijo refinement current");
    if (current_status == FULLMAG_FEM_OK) {
        refined_previous_h_demag = ctx.demag.h_xyz;
        refined_previous_error_norm = published_demag_poisson_error_norm(ctx);
    }
    if (current_status != FULLMAG_FEM_OK) {
        result.outcome = DirectMinimizerArmijoOutcome::SnapshotFailure;
        return;
    }
    relaxation::accumulate_relaxation_profile_sample(
        profile_stats, refined_current_stats);
    if (ctx.interrupt.step_interrupted) {
        result.outcome = DirectMinimizerArmijoOutcome::Interrupted;
        return;
    }
    const int trial_status = refined_snapshot(
        trial_m, refined_trial_stats, "Armijo refinement trial");
    if (trial_status != FULLMAG_FEM_OK) {
        result.outcome = DirectMinimizerArmijoOutcome::SnapshotFailure;
        return;
    }
    relaxation::accumulate_relaxation_profile_sample(
        profile_stats, refined_trial_stats);
    if (ctx.interrupt.step_interrupted) {
        result.outcome = DirectMinimizerArmijoOutcome::Interrupted;
        return;
    }
    const auto refined_difference = direct_energy_difference(
        ctx,
        algorithm_name,
        previous_m,
        trial_m,
        refined_previous_h_demag,
        refined_current_stats,
        refined_trial_stats,
        correction,
        refined_previous_error_norm,
        error);
    if (!error.empty() || ctx.interrupt.step_interrupted) {
        result.outcome = ctx.interrupt.step_interrupted
            ? DirectMinimizerArmijoOutcome::Interrupted
            : DirectMinimizerArmijoOutcome::EvaluationFailure;
        return;
    }
    const bool accepted = relaxation::strict_armijo_difference_refinement_accepts(
        ordinary_difference, refined_difference, armijo_rhs_joules);
    if (accepted) {
        result.outcome = DirectMinimizerArmijoOutcome::AcceptedRefined;
        result.accepted_difference = refined_difference;
        result.accepted_stats = refined_trial_stats;
    }
}

} // namespace

CpuArmijoChordModel cpu_minimizer_chord(
    const Context &ctx,
    const std::vector<double> &base_m)
{
    CpuArmijoChordModel stored;
    const auto &mask = ctx.mesh.magnetic_node_mask;
    const size_t nodes = base_m.size() / 3u;
    if (ctx.exchange.mfem.use_consistent_mass || base_m.empty() || base_m.size() % 3u != 0u ||
        (!mask.empty() && mask.size() != nodes) ||
        // A field held between refreshes does not belong to the trial state.
        (ctx.demag.enabled &&
         (ctx.demag.field_refresh.has_demag_interval_s != 0 ||
          ctx.integration_weights.mfem_lumped_mass.size() != nodes ||
          !demag_poisson_error_norm_available(ctx)))) {
        return stored;
    }
    for (size_t node = 0; node < nodes; ++node) {
        if (!mask.empty() && mask[node] == 0u) {
            continue;
        }
        const double *m = base_m.data() + 3u * node;
        // An admissible P2 handoff can be off the sphere by up to 1e-8.
        // Its first accepted step uses the stored chord and normalizes it.
        if (!(std::abs(m[0] * m[0] + m[1] * m[1] + m[2] * m[2] - 1.0) <= base_norm_budget())) {
            return stored;
        }
    }
    return {CpuArmijoChord::UnitSphere,
            ctx.demag.enabled ? published_demag_poisson_error_norm(ctx) : 0.0};
}

DirectMinimizerArmijoResult direct_minimizer_armijo_evaluate(
    Context &ctx,
    const char *algorithm_name,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const std::vector<double> &previous_h_demag,
    const fullmag_fem_step_stats &current_stats,
    const fullmag_fem_step_stats &trial_stats,
    fullmag_fem_step_stats &profile_stats,
    double armijo_linear_increment_j,
    std::string &error,
    const std::vector<double> *unit_sphere_field,
    double base_poisson_error_norm)
{
    DirectMinimizerArmijoResult result;
    FrozenSphereChord correction;
    if (unit_sphere_field != nullptr) {
        correction = unit_sphere_chord_correction(
            ctx, previous_m, trial_m, *unit_sphere_field, base_poisson_error_norm, error);
        if (!error.empty()) {
            result.outcome = DirectMinimizerArmijoOutcome::EvaluationFailure;
            return result;
        }
        armijo_linear_increment_j = correction.linear;
        if (std::abs(armijo_linear_increment_j) <= correction.linear_error) {
            // Unresolved sign: neither a descent certificate nor a restart trigger.
            armijo_linear_increment_j = 0.0;
        }
    }
    result.direct_difference = direct_energy_difference(
        ctx,
        algorithm_name,
        previous_m,
        trial_m,
        previous_h_demag,
        current_stats,
        trial_stats,
        correction,
        base_poisson_error_norm,
        error);
    if (!error.empty() || ctx.interrupt.step_interrupted) {
        result.outcome = ctx.interrupt.step_interrupted
            ? DirectMinimizerArmijoOutcome::Interrupted
            : DirectMinimizerArmijoOutcome::EvaluationFailure;
        return result;
    }
    result.armijo_increment_rhs_j =
        relaxation::kArmijoCoefficient * armijo_linear_increment_j;
    const auto decision =
        std::isfinite(armijo_linear_increment_j) &&
            armijo_linear_increment_j < 0.0 &&
            std::isfinite(result.armijo_increment_rhs_j) &&
            (unit_sphere_field == nullptr || result.armijo_increment_rhs_j < 0.0)
        ? relaxation::strict_armijo_difference_decision(
              result.direct_difference, result.armijo_increment_rhs_j)
        : relaxation::ArmijoDifferenceDecision::Reject;
    if (decision == relaxation::ArmijoDifferenceDecision::Accept) {
        result.outcome = DirectMinimizerArmijoOutcome::AcceptedOrdinary;
        result.accepted_difference = result.direct_difference;
        result.accepted_stats = trial_stats;
        return result;
    }
    if (decision == relaxation::ArmijoDifferenceDecision::Refine) {
        evaluate_refined_armijo(
            ctx,
            algorithm_name,
            previous_m,
            trial_m,
            result.direct_difference,
            correction,
            result.armijo_increment_rhs_j,
            result,
            profile_stats,
            error);
    }
    return result;
}

CpuArmijoFailure cpu_armijo_failure_summary(
    const Context &ctx,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const relaxation::EnergyDifference &difference,
    double increment_rhs_j,
    double current_torque_apm,
    double step_size)
{
    const auto *mask = ctx.mesh.magnetic_node_mask.empty()
        ? nullptr : ctx.mesh.magnetic_node_mask.data();
    const bool unchanged = relaxation::all_active_magnetic_dofs_bitwise_unchanged(
        previous_m.data(), trial_m.data(), mask, previous_m.size() / 3u);
    std::ostringstream out;
    out << relaxation::armijo_failure_summary(
        "cpu", ctx.state.step_count, unchanged, difference, increment_rhs_j);
    out << std::scientific << std::setprecision(17)
        << " current_torque_apm=" << current_torque_apm
        << " last_trial_step=" << step_size;
    if (ctx.stage_completion.relax_stop.has_torque_tolerance_apm != 0) {
        out << " torque_tolerance_apm="
            << ctx.stage_completion.relax_stop.torque_tolerance_apm;
    }
    if (difference.unit_sphere_frozen_q) {
        out << " chord=unit_sphere_frozen_q poisson_error_bound_j="
            << difference.poisson_error_bound_joules;
    }
    if (unchanged) {
        out << " trial_evaluated=false";
    } else if (increment_rhs_j > 0.0 && !ctx.frozen_spins.enabled()) {
        // Replay only the zero-step normalization. This never updates Context.
        const auto normalized = relaxation::retracted_step(ctx, previous_m, previous_m, 0.0);
        std::size_t changed = 0;
        for (std::size_t node = 0; node < previous_m.size() / 3u; ++node) {
            const auto offset = 3u * node;
            if ((!mask || mask[node]) && std::memcmp(
                    normalized.data() + offset, previous_m.data() + offset,
                    3u * sizeof(double)) != 0) {
                ++changed;
            }
        }
        out << " renormalized_nodes=" << changed;
    }
    return {!unchanged, out.str()};
}

bool direct_minimizer_armijo_accepts(
    Context &ctx,
    const char *algorithm_name,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const std::vector<double> &previous_h_demag,
    const std::vector<double> &previous_h_eff,
    const fullmag_fem_step_stats &current_stats,
    fullmag_fem_step_stats &trial_stats,
    fullmag_fem_step_stats &profile_stats,
    relaxation::EnergyDifference &direct_difference,
    relaxation::EnergyDifference &accepted_difference,
    double &armijo_increment_rhs_j,
    std::string &error,
    const CpuArmijoChordModel &chord)
{
    // The unit-sphere model forms its own increment and ignores this value.
    const double chord_increment = chord.unit_sphere()
        ? 0.0
        : relaxation::representable_chord_energy_linear_increment(
              ctx, previous_m, trial_m, previous_h_eff).value;
    const auto result = direct_minimizer_armijo_evaluate(
        ctx,
        algorithm_name,
        previous_m,
        trial_m,
        previous_h_demag,
        current_stats,
        trial_stats,
        profile_stats,
        chord_increment,
        error,
        chord.unit_sphere() ? &previous_h_eff : nullptr,
        chord.base_poisson_error_norm);
    direct_difference = result.direct_difference;
    accepted_difference = result.accepted_difference;
    armijo_increment_rhs_j = result.armijo_increment_rhs_j;
    if (result.accepted()) {
        trial_stats = result.accepted_stats;
        return true;
    }
    return false;
}

bool mapped_dg0_handoff_controls_valid(
    const Context &ctx, const std::vector<double> &m, std::string &error)
{
    const auto &active = ctx.mesh.magnetic_node_mask;
    if (active.empty() || m.size() != 3*active.size()) {
        error = "Mapped DG0 handoff requires the full magnetic field";
        return false;
    }
    for (std::size_t i = 0; i < active.size(); ++i) {
        const auto *v = m.data()+3*i;
        const double norm2 = v[0]*v[0] + v[1]*v[1] + v[2]*v[2];
        if (active[i] ? !(std::abs(norm2-1.) <= base_norm_budget())
                      : (v[0] != 0. || v[1] != 0. || v[2] != 0.)) {
            error = "Mapped DG0 handoff requires unit controls within roundoff, zero in air";
            return false;
        }
    }
    return true;
}

bool mapped_dg0_stationarity(
    Context &ctx, double &torque, double &upper, std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK
    std::vector<double> moments;
    if (!mapped_dg0_magnetic_measures(ctx, moments, error)) return false;
    const auto &m = ctx.state.m_xyz;
    if (!mapped_dg0_handoff_controls_valid(ctx, m, error)) return false;
    DemagFieldUpdateDecision decision{};
    if (!plan_demag_field_update(ctx, decision, error)) return false;
    if (decision.action != DemagFieldUpdateAction::FreshPoissonSolve) {
        error = "Mapped DG0 handoff requires a fresh Poisson solve";
        return false;
    }
    // A previous or tangent solve must never certify the uploaded field.
    const ScopedPoissonErrorNorm error_norm(ctx.poisson_demag);
    ctx.poisson_demag.last_residual_dual_norm = std::numeric_limits<double>::quiet_NaN();
    if (!context_refresh_exchange_field_mfem(ctx, error)) return false;
    const auto chord = cpu_minimizer_chord(ctx, m);
    const auto &field = ctx.effective_field.h_xyz;
    const double residual = chord.base_poisson_error_norm;
    if (!chord.unit_sphere() || !std::isfinite(residual) || residual < 0. ||
        field.size() != m.size()) {
        std::ostringstream diagnosis;
        diagnosis << "Mapped DG0 handoff requires unit controls and a fresh certified Poisson residual"
                  << " (P" << ctx.base_plan.fe_order << ", unit_sphere=" << chord.unit_sphere()
                  << ", field_values=" << field.size() << '/' << m.size()
                  << ", bound_rows=" << ctx.poisson_demag.error_inverse_diagonal.size()
                  << ", residual_dual_norm=" << std::setprecision(17)
                  << published_demag_poisson_error_norm(ctx) << ')';
        error = diagnosis.str();
        return false;
    }
    const double peak_ms = largest_magnetic_ms(ctx, moments.size());
    torque = upper = 0.;
    for (std::size_t i = 0; i < moments.size(); ++i) {
        if (!moments[i]) continue;
        const auto *v = m.data()+3*i;
        const auto *h = field.data()+3*i;
        const double t = std::hypot(v[1]*h[2]-v[2]*h[1], v[2]*h[0]-v[0]*h[2],
                                    v[0]*h[1]-v[1]*h[0]);
        // Cauchy-Schwarz, 0 <= B_i <= 1, W_i = integral(Ms B_i).
        // Bound each control before maximizing, including shared interfaces.
        const double bound = t + std::hypot(v[0], v[1], v[2])*
                                     std::sqrt(peak_ms/moments[i])*residual;
        if (!std::isfinite(bound)) {
            error = "Mapped DG0 torque or its error bound is non-finite";
            return false;
        }
        torque = std::max(torque, t);
        upper = std::max(upper, bound);
    }
    return true;
#else
    (void)ctx;
    (void)torque;
    (void)upper;
    error = "Mapped DG0 stationarity requires the native MFEM stack";
    return false;
#endif
}

} // namespace fullmag::fem
