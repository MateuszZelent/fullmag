#include "cpu/mfem/relaxation/direct_energy_increment.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/anisotropy_cubic.hpp"
#include "cpu/mfem/interactions/anisotropy_uniaxial.hpp"
#include "cpu/mfem/interactions/demag_poisson_energy.hpp"
#include "cpu/mfem/interactions/exchange_bias.hpp"
#include "cpu/mfem/interactions/exchange_energy_difference.hpp"
#include "cpu/mfem/interactions/interfacial_anisotropy.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/interactions/zeeman_energy.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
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

relaxation::EnergyDifference direct_energy_difference(
    Context &ctx,
    const char *algorithm_name,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const std::vector<double> &previous_h_demag,
    const fullmag_fem_step_stats &current_stats,
    const fullmag_fem_step_stats &trial_stats,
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
        ctx, previous_m, trial_m, previous_h_demag, ctx.demag.h_xyz);
    const auto zeeman = zeeman_energy_difference_from_field(ctx, previous_m, trial_m);
    const auto uniaxial = uniaxial_anisotropy_energy_difference(ctx, previous_m, trial_m);
    const auto exchange = exchange_energy_difference(
        ctx, previous_m, trial_m, true, error);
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
    result.delta_joules = demag.delta_joules + zeeman.delta_joules +
        uniaxial.delta_joules + exchange.delta_joules +
        iec.delta_joules + eb.delta_joules + ipma.delta_joules + residual_delta;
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
    if (!std::isfinite(result.delta_joules) ||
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
    const int current_status = refined_snapshot(
        previous_m, refined_current_stats, "Armijo refinement current");
    if (current_status == FULLMAG_FEM_OK) {
        refined_previous_h_demag = ctx.demag.h_xyz;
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
    std::string &error)
{
    DirectMinimizerArmijoResult result;
    result.direct_difference = direct_energy_difference(
        ctx,
        algorithm_name,
        previous_m,
        trial_m,
        previous_h_demag,
        current_stats,
        trial_stats,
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
            std::isfinite(result.armijo_increment_rhs_j)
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
    std::string &error)
{
    const auto chord_increment =
        relaxation::representable_chord_energy_linear_increment(
            ctx, previous_m, trial_m, previous_h_eff);
    const auto result = direct_minimizer_armijo_evaluate(
        ctx,
        algorithm_name,
        previous_m,
        trial_m,
        previous_h_demag,
        current_stats,
        trial_stats,
        profile_stats,
        chord_increment.value,
        error);
    direct_difference = result.direct_difference;
    accepted_difference = result.accepted_difference;
    armijo_increment_rhs_j = result.armijo_increment_rhs_j;
    if (result.accepted()) {
        trial_stats = result.accepted_stats;
        return true;
    }
    return false;
}

} // namespace fullmag::fem
