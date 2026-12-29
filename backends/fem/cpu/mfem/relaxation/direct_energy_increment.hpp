#pragma once

#include "fullmag_fem.h"
#include "src/relaxation_numerics.hpp"

#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

enum class CpuArmijoChord { Stored, UnitSphere };

// Chord model of one line search, fixed at its accepted base state.
struct CpuArmijoChordModel {
    CpuArmijoChord geometry = CpuArmijoChord::Stored;
    // ||r||_(D^-1) of the solve behind the base field (A m^1/2).
    double base_poisson_error_norm = 0.0;

    bool unit_sphere() const { return geometry == CpuArmijoChord::UnitSphere; }
};

// Call after the base snapshot. UnitSphere needs lumped mass, a base state on
// the sphere within rounding and, with demag, a bound for the Poisson error.
CpuArmijoChordModel cpu_minimizer_chord(
    const Context &ctx,
    const std::vector<double> &base_m);

enum class DirectMinimizerArmijoOutcome {
    Rejected,
    AcceptedOrdinary,
    AcceptedRefined,
    Interrupted,
    SnapshotFailure,
    EvaluationFailure,
};

struct DirectMinimizerArmijoResult {
    DirectMinimizerArmijoOutcome outcome =
        DirectMinimizerArmijoOutcome::Rejected;
    relaxation::EnergyDifference direct_difference{};
    relaxation::EnergyDifference accepted_difference{};
    fullmag_fem_step_stats accepted_stats{};
    double armijo_increment_rhs_j = 0.0;

    bool accepted() const
    {
        return outcome == DirectMinimizerArmijoOutcome::AcceptedOrdinary ||
            outcome == DirectMinimizerArmijoOutcome::AcceptedRefined;
    }
};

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
    const std::vector<double> *unit_sphere_field = nullptr,
    double base_poisson_error_norm = 0.0);

struct CpuArmijoFailure {
    bool evaluated;
    std::string message;
};

CpuArmijoFailure cpu_armijo_failure_summary(
    const Context &ctx,
    const std::vector<double> &previous_m,
    const std::vector<double> &trial_m,
    const relaxation::EnergyDifference &difference,
    double increment_rhs_j,
    double current_torque_apm,
    double step_size);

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
    const CpuArmijoChordModel &chord = {});

bool mapped_dg0_handoff_controls_valid(
    const Context &ctx, const std::vector<double> &m, std::string &error);

bool mapped_dg0_stationarity(
    Context &ctx, double &torque, double &upper, std::string &error);

} // namespace fullmag::fem
