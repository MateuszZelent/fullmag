#ifndef FULLMAG_FEM_LAGRANGE_P2_H
#define FULLMAG_FEM_LAGRANGE_P2_H

#include "fullmag_fem.h"
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

// All arrays and callbacks are borrowed synchronously for the duration of solve.
// xyz_m, m and m_out have nodes*3 entries. RF also requires nodes*3 interleaved
// complex pairs at dm_out. Connectivity is Tet10 (cells) and Tri6 (exterior_faces).
// Supply a nodes-long Dirichlet mask or positively weighted Robin faces.
typedef struct fullmag_fem_lagrange_request_v1 {
    uint32_t struct_size;
    uint32_t max_steps;
    uint32_t max_refinements;
    uint64_t nodes;
    uint64_t cells;
    uint64_t exterior_faces;
    uint64_t budget_bytes;
    const double *xyz_m;
    const double *m;
    const uint32_t *tet10;
    const uint8_t *magnetic_cell;
    const uint8_t *dirichlet;
    const uint32_t *exterior_tri6;
    double robin_beta_per_m;
    double ms;
    double exchange;
    double gamma_b;
    double alpha;
    double bias_t[3];
    double drive_t[3];
    double frequency_hz;
    double torque_tolerance_apm;
    double rf_rtol;
    double poisson_rtol;
    void *user;
    bool (*cancel)(void *);
    void (*progress)(void *, uint32_t, double, double, const double *, double, double, double);
} fullmag_fem_lagrange_request_v1;

typedef struct fullmag_fem_lagrange_diagnostics_v1 {
    uint32_t struct_size;
    uint32_t steps;
    uint32_t refinements;
    uint32_t mass_iterations;
    uint64_t active_nodes;
    uint64_t free_potential;
    uint64_t mixed_dofs;
    uint64_t peak_estimate_bytes;
    uint64_t factor_bytes;
    uint64_t factor_count;
    double energy_exchange_j;
    double energy_demag_j;
    double energy_zeeman_j;
    double volume_m3;
    double torque_apm;
    double initial_torque_apm;
    double initial_static_residual;
    double mass_residual;
    double static_residual;
    double poisson_residual;
    double rf_residual;
    double rf_rhs_norm;
    double mean_m[3];
    double mean_dm[3][2];
} fullmag_fem_lagrange_diagnostics_v1;

FULLMAG_FEM_API int fullmag_fem_lagrange_available_v1(void);
FULLMAG_FEM_API int fullmag_fem_lagrange_solve_v1(
    const fullmag_fem_lagrange_request_v1 *req,
    fullmag_fem_lagrange_diagnostics_v1 *diag,
    double *m_out, double *dm_out, char error[128]);

#ifdef __cplusplus
}
#endif
#endif
