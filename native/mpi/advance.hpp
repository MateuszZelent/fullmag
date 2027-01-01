#pragma once

#include "solve.hpp"
#include <algorithm>
#include <cmath>

namespace fullmag::mpi::solve {
enum class Attempt { accepted, retry, failed };

// The solver's collective controller chooses every substep. Output times are
// independent of the adaptive step sequence and are reached exactly.
template<class Step>
bool advance_sample(const Input &in, double target, double &time, double &next_dt,
                    Step step, std::string &error) {
    for (int attempts = 0; attempts < 100000; ++attempts) {
        const double remaining = target - time;
        if (!(remaining > 0) || !std::isfinite(remaining)) {
            error = "invalid output time interval";
            return false;
        }
        const double dt = in.adaptive ? std::min(next_dt, remaining) : remaining;
        const bool bounded = in.adaptive && dt == remaining && dt < in.dt_min;
        if (!(dt > 0 && time + dt > time)) {
            error = "time step does not advance floating-point time";
            return false;
        }
        const auto result = step(dt, bounded, next_dt);
        if (result == Attempt::failed) {
            if (error.empty()) error = "collective LLG step failed";
            return false;
        }
        if (result == Attempt::retry) {
            if (!in.adaptive || bounded || !(next_dt > 0 && next_dt < dt)) {
                error = "adaptive step cannot be reduced";
                return false;
            }
            continue;
        }
        if (dt == remaining || time == target) {
            time = target;
            return true;
        }
    }
    error = "adaptive attempt limit exceeded";
    return false;
}
} // namespace fullmag::mpi::solve
