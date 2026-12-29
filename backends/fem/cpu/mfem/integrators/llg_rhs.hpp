#pragma once

#include <cstdint>
#include <vector>

namespace fullmag::fem {

/*
 * Normalize an AOS magnetization field in-place.
 *
 * The buffer is laid out as `[mx0,my0,mz0,mx1,...]`. Zero vectors are left
 * unchanged so callers can preserve nonmagnetic or intentionally empty nodes
 * until the explicit magnetic-node mask is applied.
 */
void normalize_aos_field(std::vector<double> &m_xyz);

/*
 * Compute the reduced-magnetization LLG right-hand side for one AOS state.
 *
 * The effective field `h_xyz` is in A/m and the caller supplies the already
 * configured `gamma_mu0`-style factor used by the native FEM runtime. For each
 * node the implementation evaluates
 *
 *   dm/dt = -gamma/(1+alpha_i^2) [p m x H + alpha_i m x (m x H)]
 *
 * where `p` is 1 when `precession_enabled` is true and 0 for pure damping
 * relaxation. Optional per-node damping is read from `alpha_field`. When
 * `magnetic_node_mask` is non-empty, inactive nodes receive a zero RHS and
 * are excluded from `max_rhs`; an empty mask means that every node is active.
 * The function returns the largest active-node RHS vector norm through
 * `max_rhs`.
 */
void llg_rhs_aos(
    const std::vector<double> &m_xyz,
    const std::vector<double> &h_xyz,
    double gamma,
    double alpha,
    const std::vector<double> *alpha_field,
    bool precession_enabled,
    std::vector<double> &rhs_xyz,
    double &max_rhs,
    const std::vector<uint8_t> *magnetic_node_mask = nullptr,
    bool compute_max = true);

/*
 * Zero an AOS vector field on nodes marked nonmagnetic.
 *
 * Empty masks are treated as fully magnetic. The helper is shared by Heun/RK
 * staging so direct torques and LLG RHS terms never advance nonmagnetic nodes.
 *
 * It does not compose H_eff, evaluate interaction fields, advance time, or own
 * step metrics.
 */
void zero_non_magnetic_nodes_aos(
    std::vector<double> &field_xyz,
    const std::vector<uint8_t> &magnetic_node_mask);

} // namespace fullmag::fem
