#pragma once

#include "fullmag_fem.h"

#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;
namespace relaxation { struct EnergyDifference; }

// Local to one CPU PG-BB iteration. No optimizer state is committed by a retry.
class PgbbRawGradientRestart {
public:
    PgbbRawGradientRestart(bool preconditioned, double initial_step)
        : eligible_(preconditioned), initial_step_(initial_step) {}

    void record_changed_rejection(
        const relaxation::EnergyDifference &difference,
        double armijo_increment_rhs_j);

    bool try_raw_gradient_restart(
        const Context &ctx,
        const std::vector<double> &previous_m,
        const std::vector<double> &gradient,
        std::vector<double> &direction,
        double &direction_dot_gradient,
        double &trial_step,
        uint32_t &backtracks);

    bool restarted() const { return restarted_; }

private:
    bool eligible_;
    double initial_step_;
    bool saw_changed_ = false;
    bool restarted_ = false;
};

int run_projected_gradient_bb_step(
    Context &ctx,
    fullmag_fem_step_stats &out_stats,
    std::string &error);

} // namespace fullmag::fem
