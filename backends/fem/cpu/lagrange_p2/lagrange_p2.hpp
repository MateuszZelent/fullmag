#pragma once

#include "frequency_domain/frequency_domain_contract.hpp"

#include <array>
#include <complex>
#include <cstdint>
#include <vector>

namespace fullmag::fem::lagrange_p2 {

// The caller owns a certified conforming affine or curved Q2 mesh with a positive Jacobian
// throughout each cell. The full coordinate map is shared by m and phi.
// Tet10 order: v0 v1 v2 v3 e01 e02 e03 e12 e13 e23. All xyz fields are
// node-major, including a zero magnetization at nonmagnetic nodes.
struct Input {
    std::uint64_t nodes = 0, cells = 0;
    const double *xyz_m = nullptr;
    const double *m = nullptr;
    const std::uint32_t *tet10 = nullptr;
    const std::uint8_t *magnetic_cell = nullptr;
    // Provide either a binary Dirichlet mask on the full nodes, or all
    // exterior Robin faces v0 v1 v2 e01 e02 e12 with a positive beta.
    const std::uint8_t *dirichlet = nullptr;
    double robin_beta_per_m = 0.;
    std::uint64_t exterior_faces = 0;
    const std::uint32_t *exterior_tri6 = nullptr;

    double ms = 0.;         // A/m
    double exchange = 0.;   // J/m
    double gamma_b = 0.;    // rad/(T s), positive
    double alpha = 0.;
    std::array<double,3> bias_t{}, drive_t{};
    // Zero for tangent Newton. A positive value requests a single
    // driven response from the supplied, independently checked equilibrium.
    double frequency_hz = 0.;
    double torque_tolerance_apm = .001;
    double rf_rtol = 1.e-9;
    double poisson_rtol = 2.e-12;
    std::uint32_t max_steps = 40, max_refinements = 10;
    std::uint64_t budget_bytes = 0;

    bool (*cancel)(void *) = nullptr;
    // mean_m points to the three volume averages for this iterate, valid during this call.
    void (*progress)(void *, std::uint32_t step, double torque_apm, double residual,
                     const double *mean_m, double exchange_j, double demag_j, double zeeman_j) = nullptr;
    void *user = nullptr;
};

struct Output {
    std::vector<double> m;
    std::vector<std::complex<double>> dm;
    std::uint64_t active_nodes = 0, free_potential = 0, mixed_dofs = 0;
    std::uint64_t peak_estimate_bytes = 0, factor_bytes = 0, factor_count = 0;
    std::uint32_t steps = 0, refinements = 0, mass_iterations = 0;
    double energy_exchange_j = 0., energy_demag_j = 0., energy_zeeman_j = 0.;
    double volume_m3 = 0., torque_apm = 0.;
    double initial_torque_apm = 0., initial_static_residual = 0., mass_residual = 0.;
    double static_residual = 0., poisson_residual = 0., rf_residual = 0., rf_rhs_norm = 0.;
    std::array<double,3> mean_m{};
    std::array<std::complex<double>,3> mean_dm{};
};

bool available() noexcept;

// 0700, eq-rf-lagrange-equilibrium through eq-rf-lagrange-driven.
// Only successful calls publish fields. The input must not alias output storage.
frequency_domain::FrequencyDomainStatus solve(const Input &input, Output &output,
                                               char error[128]) noexcept;

} // namespace fullmag::fem::lagrange_p2
