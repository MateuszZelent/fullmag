#pragma once

#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"

#include <cstddef>
#include <complex>
#include <limits>
#include <vector>

namespace fullmag::fem::nonlinear::gpu {

struct Workspace;

using HillHostComplex = std::complex<double>;

struct HillHostCandidate {
    HillHostComplex raw_mu{};
    HillHostComplex principal_mu{};
    double relative_residual = std::numeric_limits<double>::infinity();
    double outer_fraction = std::numeric_limits<double>::infinity();
    double harmonic_centroid = std::numeric_limits<double>::infinity();
    double harmonic_second_moment = std::numeric_limits<double>::infinity();
    std::vector<HillHostComplex> vector;
};

struct HillSpectrum {
    std::size_t dimension = 0u;
    std::size_t dof = 0u;
    std::size_t harmonics = 0u;
    std::size_t phase_root_count = 0u;
    bool periodic_cell_bloch = false;
    std::vector<HillHostCandidate> raw_candidates;
    std::vector<HillHostCandidate> unique_candidates;
    bool phase_isolated = false;
    HillHostComplex phase_eigenvalue{};
    double phase_band_loss = std::numeric_limits<double>::infinity();
    double phase_residual = std::numeric_limits<double>::infinity();
};

std::vector<std::size_t> select_gpu_hill_mode_indices(
    const std::vector<Complex64> &eigenvalues,
    const std::vector<std::size_t> &valid_indices,
    const std::vector<std::size_t> &centered_indices,
    std::size_t requested, double omega, double replica_shift_rtol,
    bool forced_growth_cut);

void order_gpu_hill_spectrum(HillSpectrum &spectrum, double omega);

std::vector<std::size_t> match_gpu_hill_spectra(
    const HillSpectrum &coarse, const HillSpectrum &refined,
    std::size_t count, double omega, double &maximum_error);

void launch_periodic_cell_tangent_directions(
    Workspace &workspace, const double *e1, const double *e2,
    std::size_t phases, std::size_t spins, std::size_t first_direction,
    std::size_t directions, Complex64 *delta_m);

void launch_periodic_cell_generator_chunk(
    Workspace &workspace, const double *magnetization, const double *field,
    const Complex64 *delta_m, const Complex64 *delta_h,
    const double *e1, const double *e2, const double *alpha,
    std::size_t phases, std::size_t spins, std::size_t dof,
    std::size_t first_direction, std::size_t directions, double gamma,
    Complex64 *generators);

void launch_periodic_cell_tangent_connection(
    Workspace &workspace, const double *connection,
    std::size_t phases, std::size_t spins, std::size_t dof,
    Complex64 *generators);

void launch_periodic_cell_hill_matrix(
    Workspace &workspace, const Complex64 *generators,
    const double *phase_rad, std::size_t phases, std::size_t dof,
    std::size_t harmonics, double omega, Complex64 *matrix);

void solve_fp64_hill_xgeev(
    Workspace &workspace, int dimension, Complex64 *matrix,
    Complex64 *eigenvalues, Complex64 *eigenvectors, int *info,
    std::size_t host_workspace_byte_limit);

} // namespace fullmag::fem::nonlinear::gpu
