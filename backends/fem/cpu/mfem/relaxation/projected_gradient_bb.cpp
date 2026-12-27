/*
 * Native FEM projected-gradient BB relaxation.
 *
 * Owns one accepted production minimizer step over the current MFEM Context:
 * tangent-gradient assembly from native H_eff snapshots, Armijo backtracking,
 * sphere retraction, and BB1/BB2 step-size update.
 */

#include "cpu/mfem/relaxation/projected_gradient_bb.hpp"

#include "context.hpp"
#include "cpu/mfem/relaxation/direct_energy_increment.hpp"
#include "cpu/mfem/relaxation/relaxation_math.hpp"
#include "cpu/mfem/runtime/snapshot.hpp"
#include "cpu/mfem/runtime/stage_completion.hpp"
#include "cpu/mfem/runtime/state_io.hpp"
#include "fem_common.hpp"
#include "src/relaxation_numerics.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <iomanip>
#include <limits>
#include <sstream>
#include <vector>

namespace fullmag::fem {

namespace {

std::string format_projected_gradient_bb_scalar(double value)
{
    std::ostringstream out;
    out << std::scientific << std::setprecision(17) << value;
    return out.str();
}

void update_bb_step_size(
    const Context &ctx,
    FemRelaxationRuntimeState &state,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const std::vector<double> &previous_gradient,
    const std::vector<double> &trial_gradient)
{
    const double invalid_metric = std::numeric_limits<double>::quiet_NaN();
    double s_dot_s = invalid_metric;
    double s_dot_y = invalid_metric;
    double y_dot_y = invalid_metric;
    std::vector<double> transported_step;
    std::vector<double> transported_gradient_difference;
    if (relaxation::transported_bb_secant(
            ctx,
            previous_m,
            trial_m,
            previous_gradient,
            trial_gradient,
            transported_step,
            transported_gradient_difference) &&
        previous_gradient.size() == trial_gradient.size() &&
        previous_m.size() == previous_gradient.size() &&
        previous_m.size() % 3u == 0u) {
        const size_t nodes = previous_m.size() / 3u;
        const bool dg0_lumped = ctx.material_fields.runtime &&
            ctx.material_fields.runtime->has_elementwise_ms() &&
            !ctx.exchange.mfem.use_consistent_mass;
        std::vector<double> dg0_w_ms;
        if (dg0_lumped) {
            dg0_w_ms = ctx.material_fields.runtime->ms_weighted_nodal_mass();
        }
        if ((dg0_lumped ? dg0_w_ms.size() : ctx.integration_weights.mfem_lumped_mass.size()) == nodes &&
            (ctx.mesh.magnetic_node_mask.empty() ||
             ctx.mesh.magnetic_node_mask.size() == nodes)) {
            s_dot_s = 0.0;
            s_dot_y = 0.0;
            y_dot_y = 0.0;
            for (size_t node = 0; node < nodes; ++node) {
                if (!ctx.mesh.magnetic_node_mask.empty() &&
                    ctx.mesh.magnetic_node_mask[node] == 0u) {
                    continue;
                }
                if (ctx.frozen_spins.enabled()) {
                    const auto &mask = ctx.frozen_spins.mask();
                    if (node < mask.size() && mask[node] != 0u) {
                        continue;
                    }
                }
                double moment_weight = 0.0;
                if (dg0_lumped) {
                    moment_weight = dg0_w_ms[node];
                    if (!std::isfinite(moment_weight) ||
                        (ctx.material_fields.allow_zero_ms ? moment_weight < 0.0 : moment_weight <= 0.0)) {
                        s_dot_s = invalid_metric;
                        s_dot_y = invalid_metric;
                        y_dot_y = invalid_metric;
                        break;
                    }
                } else {
                    const double mass = ctx.integration_weights.mfem_lumped_mass[node];
                    if (!std::isfinite(mass) || mass <= 0.0) {
                        s_dot_s = invalid_metric;
                        s_dot_y = invalid_metric;
                        y_dot_y = invalid_metric;
                        break;
                    }
                    const double ms = scalar_field_value(
                        ctx.material_fields.Ms_field,
                        node,
                        ctx.material_fields.material.saturation_magnetisation);
                    if (!std::isfinite(ms) ||
                        (ctx.material_fields.allow_zero_ms ? ms < 0.0 : ms <= 0.0)) {
                        s_dot_s = invalid_metric;
                        s_dot_y = invalid_metric;
                        y_dot_y = invalid_metric;
                        break;
                    }
                    moment_weight = ms * mass;
                }
                const double energy_weight = kMu0 * moment_weight;
                const size_t base = node * 3u;
                for (size_t component = 0; component < 3u; ++component) {
                    const size_t idx = base + component;
                    const double s = transported_step[idx];
                    const double y = transported_gradient_difference[idx];
                    s_dot_s += energy_weight * s * s;
                    s_dot_y += energy_weight * s * y;
                    y_dot_y += energy_weight * y * y;
                }
            }
        }
    }

    const relaxation::BbStepDecision decision = relaxation::bb_step_decision(
        s_dot_s,
        s_dot_y,
        y_dot_y,
        trial_m.size(),
        state.use_bb1,
        state.reset_consecutive,
        relaxation::kDefaultStepSize,
        relaxation::kMinStepSize,
        relaxation::kMaxStepSize);
    state.reset_consecutive = decision.reset_consecutive;
    state.step_size = decision.step_size;
    state.use_bb1 = !state.use_bb1;
}

} // namespace

void PgbbRawGradientRestart::record_changed_rejection(
    const relaxation::EnergyDifference &difference,
    double armijo_increment_rhs_j)
{
    saw_changed_ = true;
    // A scaled zero is ambiguous. A later positive chord must never hide
    // an invalid interval or a rejected trial that already predicted descent.
    const double delta = difference.delta_joules;
    const double bound = difference.roundoff_bound_joules;
    eligible_ = eligible_ && std::isfinite(armijo_increment_rhs_j) &&
        armijo_increment_rhs_j > 0.0 && std::isfinite(delta + bound) &&
        std::isfinite(delta - bound) && bound >= 0.0 &&
        std::isfinite(difference.absolute_term_sum_joules) &&
        difference.absolute_term_sum_joules >= 0.0;
}

bool PgbbRawGradientRestart::try_raw_gradient_restart(
    const Context &ctx,
    const std::vector<double> &previous_m,
    const std::vector<double> &gradient,
    std::vector<double> &direction,
    double &direction_dot_gradient,
    double &trial_step,
    uint32_t &backtracks)
{
    if (!eligible_ || !saw_changed_ || restarted_ ||
        backtracks != relaxation::kProjectedGradientMaxBacktracks) {
        return false;
    }
    auto raw = relaxation::negative_field(gradient);
    if (raw == direction) {
        return false;
    }
    const double slope = relaxation::energy_weighted_dot_fields(ctx, raw, gradient);
    if (!std::isfinite(slope) || slope >= 0.0) {
        return false;
    }
    // The last rejected trial may still be installed in ctx.state.
    const double step = relaxation::pgbb_angle_limited_step(
        ctx, previous_m, raw, initial_step_);
    if (!std::isfinite(step) || step <= 0.0) {
        return false;
    }
    direction.swap(raw);
    direction_dot_gradient = slope;
    trial_step = step;
    backtracks = 0;
    restarted_ = true;
    return true;
}

int run_projected_gradient_bb_step(
    Context &ctx,
    fullmag_fem_step_stats &out_stats,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK
    const int lane_status =
        relaxation::ensure_cpu_mfem_relaxation_lane(ctx, "projected-gradient BB", error);
    if (lane_status != FULLMAG_FEM_OK) {
        return lane_status;
    }

    fullmag_fem_step_stats current_stats{};
    const int current_snapshot_status = relaxation::take_pgbb_accepted_stats(ctx, current_stats)
        ? FULLMAG_FEM_OK : relaxation::fresh_line_search_snapshot(
        ctx,
        current_stats,
        "projected-gradient BB",
        "current",
        error);
    if (current_snapshot_status != FULLMAG_FEM_OK) {
        return current_snapshot_status;
    }
    if (!relaxation::validate_relaxation_state_fields(
            ctx,
            "projected-gradient BB",
            error)) {
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    if (!relaxation::validate_relaxation_step_energy(
            current_stats,
            "projected-gradient BB",
            "current",
            error)) {
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    // Establish the sphere contract before a stage can report convergence.
    // The stored-coordinate alternative cannot certify this mapped Poisson solve.
    const bool mapped = !ctx.mesh.geometry_edges.empty();
    CpuArmijoChordModel mapped_chord{};
    if (mapped) {
        mapped_chord = cpu_minimizer_chord(ctx, ctx.state.m_xyz);
        if (!mapped_chord.unit_sphere()) {
            error = "Mapped PG-BB requires unit controls and a finite Poisson error bound. "
                    "Check state norms and airbox coercivity. fallback=none";
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
    }
    fullmag_fem_step_stats profile_stats{};
    relaxation::accumulate_relaxation_profile_sample(profile_stats, current_stats);
    if (complete_stage_from_current_stats(ctx, current_stats)) {
        out_stats = current_stats;
        out_stats.dt_seconds = 0.0;
        return FULLMAG_FEM_OK;
    }
    if (relaxation_torque_confirmation_pending(ctx, current_stats.max_torque_Apm)) {
        out_stats = current_stats;
        out_stats.dt_seconds = 0.0;
        out_stats.max_rhs_amplitude = 0.0;
        update_stage_completion_from_stats(ctx, out_stats);
        return FULLMAG_FEM_OK;
    }

    std::vector<double> previous_m;
    std::vector<double> previous_h_demag;
    std::vector<double> previous_h_eff;
    {
        ScopedPhaseTimer timer(&profile_stats.relaxation_state_copy_wall_time_ns);
        previous_m = ctx.state.m_xyz;
        previous_h_demag = ctx.demag.h_xyz;
        previous_h_eff = ctx.effective_field.h_xyz;
    }
    const auto chord = mapped ? mapped_chord : cpu_minimizer_chord(ctx, previous_m);
    std::vector<double> previous_gradient;
    double g_norm_sq = 0.0;
    bool current_gradient_valid = false;
    {
        ScopedPhaseTimer timer(&profile_stats.relaxation_gradient_wall_time_ns);
        relaxation::tangent_gradient_from_field(
            ctx,
            previous_m,
            ctx.effective_field.h_xyz,
            previous_gradient);
        if (ctx.frozen_spins.enabled()) {
            ctx.frozen_spins.zero_frozen_rhs(previous_gradient);
        }
        current_gradient_valid = relaxation::validate_tangent_gradient_field(
            ctx,
            previous_gradient,
            "projected-gradient BB",
            "current",
            g_norm_sq,
            error);
    }
    if (!current_gradient_valid) {
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    if (g_norm_sq == 0.0) {
        relaxation::finish_degenerate_gradient_relaxation_step(
            ctx,
            current_stats,
            out_stats,
            g_norm_sq);
        return FULLMAG_FEM_OK;
    }

    double trial_step =
        relaxation::sanitized_relaxation_step_size(ctx.relaxation.step_size);
    std::vector<double> preconditioned_gradient;
    bool used_exchange_preconditioner = false;
    if (!relaxation::exchange_mass_preconditioned_gradient(
            ctx,
            previous_m,
            previous_gradient,
            trial_step,
            preconditioned_gradient,
            error,
            &profile_stats.relaxation_preconditioner_wall_time_ns,
            &profile_stats.relaxation_preconditioner_cache_hits,
            &profile_stats.relaxation_preconditioner_cache_misses,
            &used_exchange_preconditioner)) {
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    std::vector<double> descent_direction =
        relaxation::negative_field(preconditioned_gradient);
    double direction_dot_gradient = 0.0;
    {
        ScopedPhaseTimer timer(&profile_stats.relaxation_metric_wall_time_ns);
        direction_dot_gradient =
            relaxation::energy_weighted_dot_fields(ctx, descent_direction, previous_gradient);
    }
    if (!std::isfinite(direction_dot_gradient) || direction_dot_gradient >= 0.0) {
        used_exchange_preconditioner = false;
        descent_direction = relaxation::negative_field(previous_gradient);
        direction_dot_gradient =
            relaxation::energy_weighted_dot_fields(
                ctx,
                descent_direction,
                previous_gradient);
    }
    if (!std::isfinite(direction_dot_gradient) || direction_dot_gradient >= 0.0) {
        error =
            "projected-gradient BB relaxation produced a non-finite or non-descent direction";
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    // Keep the original proposal for a possible raw-gradient restart.
    PgbbRawGradientRestart restart(used_exchange_preconditioner, trial_step);
    {
        ScopedPhaseTimer timer(&profile_stats.relaxation_metric_wall_time_ns);
        trial_step = relaxation::pgbb_angle_limited_step(
            ctx, previous_m, descent_direction, trial_step);
    }
    if (!std::isfinite(trial_step) || trial_step <= 0.0) {
        error = "projected-gradient BB could not bound the trial rotation";
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    fullmag_fem_step_stats trial_stats{};
    std::vector<double> trial_m;
    int status = FULLMAG_FEM_OK;
    uint32_t backtracks = 0;
    bool line_search_accepted = false;
    relaxation::EnergyDifference last_direct_difference;
    relaxation::EnergyDifference accepted_direct_difference;
    double accepted_armijo_increment_rhs_j = 0.0;
    double last_armijo_increment_rhs_j = 0.0;
    bool every_permitted_trial_unchanged = true;
    bool refined_evaluation = false;
    while (true) {
        {
            ScopedPhaseTimer timer(&profile_stats.relaxation_retraction_wall_time_ns);
            relaxation::retracted_step_into(
                ctx,
                previous_m,
                descent_direction,
                trial_step,
                trial_m,
                chord.unit_sphere());
            if (ctx.frozen_spins.enabled()) {
                ctx.frozen_spins.project_onto_reference(trial_m);
            }
        }
        const uint8_t *magnetic_node_mask =
            ctx.mesh.magnetic_node_mask.empty()
                ? nullptr
                : ctx.mesh.magnetic_node_mask.data();
        const bool trial_unchanged =
            relaxation::all_active_magnetic_dofs_bitwise_unchanged(
                previous_m.data(),
                trial_m.data(),
                magnetic_node_mask,
                previous_m.size() / 3u);
        every_permitted_trial_unchanged =
            every_permitted_trial_unchanged && trial_unchanged;
        bool armijo = false;
        if (!trial_unchanged) {
            trial_stats = {};
            status = relaxation::upload_and_snapshot(
                ctx,
                trial_m,
                trial_stats,
                "projected-gradient BB",
                "trial",
                error);
            if (status != FULLMAG_FEM_OK) {
                const std::string trial_error = error;
                return relaxation::restore_previous_relaxation_state(
                    ctx,
                    previous_m,
                    "projected-gradient BB",
                    "failed trial snapshot",
                    status,
                    trial_error,
                    error);
            }
            relaxation::accumulate_relaxation_profile_sample(profile_stats, trial_stats);
            {
                ScopedPhaseTimer timer(
                    &profile_stats.relaxation_line_search_wall_time_ns);
                const auto demag_calls_before_armijo = ctx.demag.call_count;
                armijo = direct_minimizer_armijo_accepts(
                    ctx,
                    "projected-gradient BB",
                    previous_m,
                    trial_m,
                    previous_h_demag,
                    previous_h_eff,
                    current_stats,
                    trial_stats,
                    profile_stats,
                    last_direct_difference,
                    accepted_direct_difference,
                    last_armijo_increment_rhs_j,
                    error,
                    chord);
                refined_evaluation = refined_evaluation ||
                    ctx.demag.call_count != demag_calls_before_armijo;
            }
            if (!error.empty() || ctx.interrupt.step_interrupted) {
                const bool interrupted = ctx.interrupt.step_interrupted;
                const std::string difference_error = error.empty()
                    ? "projected-gradient BB direct energy difference interrupted"
                    : error;
                return relaxation::restore_previous_relaxation_state(
                    ctx,
                    previous_m,
                    "projected-gradient BB",
                    "direct trial energy-difference failure",
                    interrupted ? FULLMAG_FEM_ERR_INTERRUPTED : FULLMAG_FEM_ERR_INTERNAL,
                    difference_error,
                    error);
            }
            if (armijo) {
                accepted_armijo_increment_rhs_j =
                    last_armijo_increment_rhs_j;
            } else {
                restart.record_changed_rejection(
                    last_direct_difference, last_armijo_increment_rhs_j);
            }
        }
        if (armijo) {
            line_search_accepted = true;
            break;
        }
        ++profile_stats.rejected_attempts;
        if (backtracks >= relaxation::kProjectedGradientMaxBacktracks) {
            // Every trial retracts from previous_m and uses the saved accepted
            // fields. upload_and_snapshot starts each Poisson solve from zero.
            if (!ctx.interrupt.step_interrupted && restart.try_raw_gradient_restart(
                    ctx, previous_m, previous_gradient, descent_direction, direction_dot_gradient,
                    trial_step, backtracks)) {
                last_direct_difference = {};
                last_armijo_increment_rhs_j = 0.0;
                continue;
            }
            break;
        }
        trial_step *= 0.5;
        backtracks += 1;
    }
    if (status != FULLMAG_FEM_OK) {
        return status;
    }
    if (!line_search_accepted) {
        if (every_permitted_trial_unchanged) {
            out_stats = current_stats;
            out_stats.dt_seconds = 0.0;
            out_stats.max_rhs_amplitude = 0.0;
            out_stats.rejected_attempts = profile_stats.rejected_attempts;
            out_stats.rhs_evaluations = profile_stats.rhs_evaluations;
            relaxation::publish_representability_stationary_completion(ctx);
            return FULLMAG_FEM_OK;
        }
        const uint32_t total_backtracks = backtracks +
            (restart.restarted() ? relaxation::kProjectedGradientMaxBacktracks : 0u);
        auto failure = cpu_armijo_failure_summary(
            ctx, previous_m, trial_m, last_direct_difference,
            last_armijo_increment_rhs_j, current_stats.max_torque_Apm, trial_step);
        if (restart.restarted()) {
            failure.message += " raw_gradient_restart=1 rejected_attempts=" +
                std::to_string(profile_stats.rejected_attempts);
        }
        if (!failure.evaluated) {
            return relaxation::restore_after_failed_line_search(
                ctx, previous_m, "projected-gradient BB", total_backtracks, failure.message, error);
        }
        const double armijo_rhs =
            current_stats.total_energy_joules + last_armijo_increment_rhs_j;
        const std::string diagnostics =
            failure.message + " current_energy_j=" +
            format_projected_gradient_bb_scalar(current_stats.total_energy_joules) +
            " last_trial_energy_j=" +
            format_projected_gradient_bb_scalar(trial_stats.total_energy_joules) +
            " armijo_rhs_j=" + format_projected_gradient_bb_scalar(armijo_rhs) +
            " direct_delta_j=" +
            format_projected_gradient_bb_scalar(last_direct_difference.delta_joules) +
            " direct_roundoff_bound_j=" +
            format_projected_gradient_bb_scalar(last_direct_difference.roundoff_bound_joules) +
            " direct_upper_j=" +
            format_projected_gradient_bb_scalar(
                last_direct_difference.delta_joules +
                last_direct_difference.roundoff_bound_joules) +
            " armijo_increment_rhs_j=" + format_projected_gradient_bb_scalar(
                last_armijo_increment_rhs_j) +
            " direction_dot_gradient=" +
            format_projected_gradient_bb_scalar(direction_dot_gradient) +
            " gradient_norm_sq=" + format_projected_gradient_bb_scalar(g_norm_sq);
        return relaxation::restore_after_failed_line_search(
            ctx,
            previous_m,
            "projected-gradient BB",
            total_backtracks,
            diagnostics,
            error);
    }

    std::vector<double> trial_gradient;
    double trial_g_norm_sq = 0.0;
    bool accepted_gradient_valid = false;
    {
        ScopedPhaseTimer timer(&profile_stats.relaxation_gradient_wall_time_ns);
        relaxation::tangent_gradient_from_field(
            ctx,
            trial_m,
            ctx.effective_field.h_xyz,
            trial_gradient);
        if (ctx.frozen_spins.enabled()) {
            ctx.frozen_spins.zero_frozen_rhs(trial_gradient);
        }
        accepted_gradient_valid = relaxation::validate_tangent_gradient_field(
            ctx,
            trial_gradient,
            "projected-gradient BB",
            "accepted",
            trial_g_norm_sq,
            error);
    }
    if (!accepted_gradient_valid) {
        const std::string gradient_error = error;
        return relaxation::restore_previous_relaxation_state(
            ctx,
            previous_m,
            "projected-gradient BB",
            "accepted-gradient validation failure",
            FULLMAG_FEM_ERR_INTERNAL,
            gradient_error,
            error);
    }
    {
        ScopedPhaseTimer timer(&profile_stats.relaxation_update_wall_time_ns);
        update_bb_step_size(
            ctx,
            ctx.relaxation,
            previous_m,
            trial_m,
            previous_gradient,
            trial_gradient);
    }

    const double accepted_energy_delta_upper_j =
        accepted_direct_difference.delta_joules +
        accepted_direct_difference.roundoff_bound_joules;
    const double armijo_increment_rhs_j = accepted_armijo_increment_rhs_j;
    if (!std::isfinite(accepted_energy_delta_upper_j) ||
        !std::isfinite(armijo_increment_rhs_j) ||
        !(accepted_energy_delta_upper_j <= armijo_increment_rhs_j &&
          armijo_increment_rhs_j <= 0.0)) {
        const std::string proof_error =
            "projected-gradient BB accepted Armijo proof is invalid";
        return relaxation::restore_previous_relaxation_state(
            ctx,
            previous_m,
            "projected-gradient BB",
            "accepted Armijo proof validation failure",
            FULLMAG_FEM_ERR_INTERNAL,
            proof_error,
            error);
    }
    relaxation::finish_accepted_relaxation_step(
        ctx,
        trial_stats,
        profile_stats,
        out_stats,
        trial_step);
    ctx.relaxation.accepted_energy_proof.available = true;
    ctx.relaxation.accepted_energy_proof.delta_j =
        accepted_direct_difference.delta_joules;
    ctx.relaxation.accepted_energy_proof.roundoff_bound_j =
        accepted_direct_difference.roundoff_bound_joules;
    ctx.relaxation.accepted_energy_proof.delta_upper_j =
        accepted_energy_delta_upper_j;
    ctx.relaxation.accepted_energy_proof.armijo_rhs_j = armijo_increment_rhs_j;
    relaxation::publish_accepted_gradient_completion(ctx, trial_g_norm_sq);
    relaxation::publish_pgbb_accepted_stats(ctx, refined_evaluation);
    return FULLMAG_FEM_OK;
#else
    (void)ctx;
    (void)out_stats;
    error =
        "projected-gradient BB relaxation requires FULLMAG_USE_MFEM_STACK=ON";
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

} // namespace fullmag::fem
