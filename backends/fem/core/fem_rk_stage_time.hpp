#pragma once

#include "context.hpp"
#include "cpu/mfem/interactions/sot.hpp"

namespace fullmag::fem {

// A caller clips a step with (edge - start). Re-adding that rounded
// difference can land on the wrong side of an authored pulse edge. Retain
// the edge itself for c=1 and for the accepted clock when the difference
// matches exactly. Other times retain their ordinary floating-point values.
inline double rk_stage_time(const Context &ctx, double dt, double c = 1.0)
{
    const double start = ctx.state.current_time;
    if (c == 1.0 && dt > 0.0) {
        double sot_event = 0.0;
        if (ctx.sot.enabled &&
            next_sot_envelope_event_time(ctx.sot, start, dt, ctx.zeeman.stage_start_time_s, sot_event) &&
            dt == sot_event - start) {
            return sot_event;
        }
        for (const auto &drive : ctx.zeeman.regional_drives) {
            if (drive.waveform.kind != FULLMAG_FEM_TIME_PULSE) continue;
            const double origin = drive.time_origin == FULLMAG_FEM_TIME_STAGE_LOCAL
                ? ctx.zeeman.stage_start_time_s : 0.0;
            const auto &pulse = drive.waveform.parameters.pulse;
            const double on = origin + pulse.t_on_s;
            const double off = origin + pulse.t_off_s;
            if (on > start && dt == on - start) return on;
            if (off > start && dt == off - start) return off;
        }
    }
    const double evaluation = start + c * dt;
    if (c > 0.0 && c < 1.0 && evaluation > start && evaluation == start + dt) {
        return rk_stage_time(ctx, dt);
    }
    return evaluation;
}

// Only interior RHS samples need this extra check. For a one-ULP
// interval the computed midpoint may coincide with either boundary.
inline bool rk_incoming_stage(const Context &ctx, double dt, double c)
{
    if (c == 1.0) return true;
    if (ctx.zeeman.regional_drives.empty() && !ctx.sot.enabled) return false;
    const double start = ctx.state.current_time;
    const double evaluation = start + c * dt;
    return evaluation > start && evaluation == start + dt;
}

} // namespace fullmag::fem
