#pragma once

#include "fullmag_fem.h"

#include <string>
#include <vector>

namespace fullmag::fem {

/*
 * Zeeman time-dependence value owner. This module owns descriptor copying and
 * stage-time evaluation. It does not own regional target selection, field
 * projection, or effective-field composition.
 */

struct OwnedTimeDependence {
    uint32_t kind = FULLMAG_FEM_TIME_CONSTANT;
    fullmag_fem_time_dependence_parameters parameters{};
    std::vector<fullmag_fem_time_point> points;
    /* FULLMAG_FEM_TIME_HOST_EXPRESSION: fullmag_time_expr.v1 words. */
    std::vector<double> time_program;
};

bool copy_time_dependence(
    const fullmag_fem_time_dependence_desc &source,
    OwnedTimeDependence &destination,
    std::string &error);

// Incoming RK endpoint samples the left limit at pulse edges. The absolute
// clock keeps stage-local edges on the same timeline as the event scheduler.
double evaluate_time_dependence(
    const OwnedTimeDependence &waveform, double time_s,
    double origin_s = 0.0, bool incoming = false);

} // namespace fullmag::fem
