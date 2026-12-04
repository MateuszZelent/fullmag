#pragma once

#include <cmath>

#ifdef __CUDACC__
#define FULLMAG_FEM_BDR_HD __host__ __device__
#else
#define FULLMAG_FEM_BDR_HD
#endif

namespace fullmag::fem::transport {

struct BdrConductanceEval {
    double g_chord = 0.0;
    double g_diff = 0.0;
};

// Matches FDM canonical eval_bdr_conductance in
// backends/fdm/gpu/cuda/transport/charge/multilayer_tunnel_solver.cuh.
FULLMAG_FEM_BDR_HD inline BdrConductanceEval eval_bdr_conductance(
    double g_p,
    double g_ap,
    double v_half,
    double c1_p,
    double c2_p,
    double c1_ap,
    double c2_ap,
    double cos_theta,
    double v) noexcept
{
    const double c = cos_theta < -1.0 ? -1.0 : (cos_theta > 1.0 ? 1.0 : cos_theta);
    const double w_p = 0.5 * (1.0 + c);
    const double w_ap = 0.5 * (1.0 - c);

    const double gp = g_p * (1.0 + c1_p * v + c2_p * v * v);
    const double dgp = g_p * (c1_p + 2.0 * c2_p * v);
    const double gap = g_ap * (1.0 + c1_ap * v + c2_ap * v * v);
    const double dgap = g_ap * (c1_ap + 2.0 * c2_ap * v);

    double g = 0.0;
    double dg_dv = 0.0;
    if (v_half <= 0.0) {
        g = gp * w_p + gap * w_ap;
        dg_dv = dgp * w_p + dgap * w_ap;
    } else {
        const double inv_vh2 = 1.0 / (v_half * v_half);
        const double inv_denom = 1.0 / (1.0 + v * v * inv_vh2);
        const double dinv_denom = -2.0 * v * inv_vh2 * inv_denom * inv_denom;
        const double delta = gp - gap;
        const double ddelta = dgp - dgap;
        g = gap + delta * inv_denom * w_p;
        dg_dv = dgap + (ddelta * inv_denom + delta * dinv_denom) * w_p;
    }

    return BdrConductanceEval{g, g + v * dg_dv};
}

} // namespace fullmag::fem::transport
