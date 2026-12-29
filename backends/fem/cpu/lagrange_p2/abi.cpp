#include "fullmag_fem_lagrange_p2.h"
#include "lagrange_p2.hpp"

#include <algorithm>
#include <cstdio>

namespace p2 = fullmag::fem::lagrange_p2;

int fullmag_fem_lagrange_available_v1(void)
{
    return p2::available() ? 1 : 0;
}

int fullmag_fem_lagrange_solve_v1(
    const fullmag_fem_lagrange_request_v1 *req,
    fullmag_fem_lagrange_diagnostics_v1 *diag,
    double *m_out, double *dm_out, char error[128])
{
    using Status = fullmag::fem::frequency_domain::FrequencyDomainStatus;
    if (!req || !diag || !error || !m_out || req->struct_size != sizeof(*req)
        || diag->struct_size != sizeof(*diag) || (req->frequency_hz != 0 && !dm_out)) {
        if (error) std::snprintf(error, 128, "invalid Lagrange P2 ABI size or missing output");
        return static_cast<int>(Status::validation_error);
    }
    p2::Input input;
    input.max_steps = req->max_steps;
    input.max_refinements = req->max_refinements;
    input.nodes = req->nodes;
    input.cells = req->cells;
    input.exterior_faces = req->exterior_faces;
    input.budget_bytes = req->budget_bytes;
    input.xyz_m = req->xyz_m;
    input.m = req->m;
    input.tet10 = req->tet10;
    input.magnetic_cell = req->magnetic_cell;
    input.dirichlet = req->dirichlet;
    input.exterior_tri6 = req->exterior_tri6;
    input.robin_beta_per_m = req->robin_beta_per_m;
    input.ms = req->ms;
    input.exchange = req->exchange;
    input.gamma_b = req->gamma_b;
    input.alpha = req->alpha;
    std::copy_n(req->bias_t, 3, input.bias_t.begin());
    std::copy_n(req->drive_t, 3, input.drive_t.begin());
    input.frequency_hz = req->frequency_hz;
    input.torque_tolerance_apm = req->torque_tolerance_apm;
    input.rf_rtol = req->rf_rtol;
    input.poisson_rtol = req->poisson_rtol;
    input.user = req->user;
    input.cancel = req->cancel;
    input.progress = req->progress;
    p2::Output output;
    const auto status = p2::solve(input, output, error);
    if (status != Status::ok) return static_cast<int>(status);
    if (output.m.size() != req->nodes * 3 ||
        (req->frequency_hz > 0 && output.dm.size() != output.m.size())) {
        std::snprintf(error, 128, "incomplete Lagrange P2 output");
        return static_cast<int>(Status::operator_error);
    }
    std::copy(output.m.begin(), output.m.end(), m_out);
    if (req->frequency_hz > 0) {
        for (std::size_t i = 0; i < output.dm.size(); ++i) {
            dm_out[2*i] = output.dm[i].real();
            dm_out[2*i+1] = output.dm[i].imag();
        }
    }
    diag->steps = output.steps;
    diag->refinements = output.refinements;
    diag->mass_iterations = output.mass_iterations;
    diag->active_nodes = output.active_nodes;
    diag->free_potential = output.free_potential;
    diag->mixed_dofs = output.mixed_dofs;
    diag->peak_estimate_bytes = output.peak_estimate_bytes;
    diag->factor_bytes = output.factor_bytes;
    diag->factor_count = output.factor_count;
    diag->energy_exchange_j = output.energy_exchange_j;
    diag->energy_demag_j = output.energy_demag_j;
    diag->energy_zeeman_j = output.energy_zeeman_j;
    diag->volume_m3 = output.volume_m3;
    diag->torque_apm = output.torque_apm;
    diag->initial_torque_apm = output.initial_torque_apm;
    diag->initial_static_residual = output.initial_static_residual;
    diag->mass_residual = output.mass_residual;
    diag->static_residual = output.static_residual;
    diag->poisson_residual = output.poisson_residual;
    diag->rf_residual = output.rf_residual;
    diag->rf_rhs_norm = output.rf_rhs_norm;
    for (int i = 0; i < 3; ++i) {
        diag->mean_m[i] = output.mean_m[i];
        diag->mean_dm[i][0] = output.mean_dm[i].real();
        diag->mean_dm[i][1] = output.mean_dm[i].imag();
    }
    return 0;
}
