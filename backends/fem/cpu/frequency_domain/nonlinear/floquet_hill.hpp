#pragma once

#include <array>
#include <complex>
#include <cstddef>
#include <vector>

namespace fullmag::fem::nonlinear {

namespace detail {
// Basis-invariant mismatch between two equal-dimensional complex subspaces.
// This internal helper is also exercised by the native Floquet contract test.
double floquet_hill_subspace_mismatch(
    const std::vector<std::vector<std::complex<double>>> &left_basis,
    const std::vector<std::vector<std::complex<double>>> &right_basis);
} // namespace detail

enum class FloquetHillOrbitKind {
    conservative_2a,
    driven_2b,
    auto_oscillator_2c,
};

enum class FloquetHillStatus {
    success,
    invalid_input,
    callback_failed,
    cancelled,
    eigenproblem_failed,
    residual_rejected,
    convergence_rejected,
};

// The field provider borrows phase-major real vectors with layout
// [phase][spin][global xyz]. It returns the conservative H_eff in A/m and
// must not advance or otherwise mutate the physical state. The modulation
// argument is reserved for a spatially dispersive TW provider; the full-volume
// FEM reference path accepts exactly Q=0.
struct FloquetHillFieldCallback {
    void *user_context = nullptr;
    bool (*evaluate_batch)(
        void *user_context,
        double modulation_q_rad_per_m,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *magnetization_aos,
        double *effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
    // DC 2C only. Return H_eff [A/m] and the separately Gilbert-converted
    // tangent torque [1/s] for the accepted current. No external phase input.
    bool (*evaluate_dc_batch)(
        void *user_context,
        double current_density_a_per_m2,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *magnetization_aos,
        double *effective_field_aos,
        double *torque_s_inv_aos,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

struct FloquetHillBlochFieldCallback {
    void *user_context = nullptr;
    bool (*evaluate_batch)(
        void *user_context,
        double modulation_q_rad_per_m,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const std::complex<double> *magnetization_aos,
        std::complex<double> *effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

struct FloquetHillPeriodicCellBlochFieldCallback {
    void *user_context = nullptr;
    bool (*evaluate_batch)(
        void *user_context,
        const double modulation_q_xyz_rad_per_m[3],
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *base_magnetization_aos,
        const std::complex<double> *delta_magnetization_aos,
        std::complex<double> *delta_effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

struct FloquetHillProblem {
    std::size_t spin_count = 0;
    std::size_t phase_count = 0;
    std::size_t hill_harmonics = 0;
    std::size_t num_exponents = 0;

    // A uniform grid on [0, 2*pi), with no repeated endpoint. The orbit is
    // the complete saved 2A/2B/2C period, not Fourier coefficients or a seed.
    const double *phase_rad = nullptr;
    const double *orbit_m_aos = nullptr; // [phase][spin][xyz], dimensionless
    const double *alpha_by_spin = nullptr;

    double gamma0_m_per_a_s = 0.0;
    double angular_frequency_rad_s = 0.0;
    FloquetHillOrbitKind orbit_kind = FloquetHillOrbitKind::conservative_2a;
    double current_density_a_per_m2 = 0.0;

    // Laboratory-frame RF quadratures, in A/m. Exactly zero for 2A and 2C.
    std::array<double, 3> drive_cos_a_per_m_xyz{};
    std::array<double, 3> drive_sin_a_per_m_xyz{};

    // Independent certification tolerances. The orbit tolerance is applied
    // to the recomputed full Gilbert residual, not trusted from a source-stage
    // receipt. Hill and replica tolerances are relative dimensionless errors.
    double orbit_residual_rtol = 1.0e-8;
    double hill_residual_rtol = 1.0e-8;
    double replica_convergence_rtol = 1.0e-3;
    double replica_shift_rtol = 1.0e-3;
    double max_outer_harmonic_fraction = 0.2;
    double goldstone_multiplier_tol = 1.0e-5;
    double field_difference_step = 1.0e-5;
    // Only the finite 2A FEM binding can certify that H is affine in
    // Cartesian spin coordinates. Generic callbacks keep the small step.
    bool affine_2a_field = false;

    double field_probe_step() const noexcept {
        return affine_2a_field ? 1.0 : field_difference_step;
    }

    void *interrupt_user_context = nullptr;
    bool (*should_interrupt)(void *user_context) noexcept = nullptr;
    FloquetHillFieldCallback field{};

    // Fixed-Q traveling-wave Bloch mode. This route uses a genuinely complex
    // periodic perturbation and a sideband-aware field callback. At fixed Q,
    // K/K+1 comparison is on raw exponents/vectors; no same-Q Floquet replica
    // shift or conjugate partner is assumed.
    bool fixed_q_bloch = false;
    double modulation_q_rad_per_m = 0.0;
    FloquetHillBlochFieldCallback bloch_field{};

    // Independent spatial Bloch vector for a forced 2B periodic unit cell.
    // The same signed Q is applied to every temporal harmonic. Unlike the TW
    // route above, this route uses principal Floquet exponents and certifies
    // temporal replicas at the same Q.
    bool periodic_cell_bloch = false;
    std::array<double, 3> periodic_cell_modulation_q_xyz_rad_per_m{};
    FloquetHillPeriodicCellBlochFieldCallback periodic_cell_bloch_field{};
};

struct FloquetHillResult {
    bool certified = false;
    bool orbit_residual_valid = false;
    bool hill_residual_valid = false;
    bool replica_convergence_valid = false;
    bool replica_shift_valid = false;
    bool goldstone_checked = false;
    bool goldstone_valid = false;

    std::size_t phase_count = 0;
    std::size_t operator_phase_count = 0;
    std::size_t spin_count = 0;
    std::size_t hill_harmonics = 0;
    std::size_t refinement_hill_harmonics = 0;
    std::size_t exponent_count = 0;
    std::size_t complex_matrix_dimension = 0;
    std::size_t field_sample_count = 0;

    double maximum_unit_norm_error = 0.0;
    // Maximum of the unweighted grid and the pointwise full LLG(S) defects
    // of the saved orbit, before any perturbations are evaluated.
    double relative_gilbert_residual = 0.0;
    double maximum_hill_relative_residual = 0.0;
    double spectrum_refinement_relative_error = 0.0;
    double replica_shift_relative_error = 0.0;
    double maximum_outer_harmonic_fraction = 0.0;
    // -1 when no autonomous 2A Goldstone check is applicable.
    double goldstone_multiplier_distance = -1.0;

    // Legacy Q=0 and periodic-cell forced-2B results use the principal Floquet
    // strip [-omega/2, omega/2). Fixed-Q TW-Bloch-S2 2A results retain raw
    // exponents because temporal sideband shifts change physical Q when k0 is
    // nonzero. Multipliers are exp(2*pi*mu/omega) in all routes.
    std::vector<std::complex<double>> exponents_s_inv;
    std::vector<std::complex<double>> multipliers;
};

// On certification rejection after spectrum assembly, out_result receives
// the measured diagnostic fields with certified=false. The public C ABI remains
// transactional and copies its output buffers only on success.
FloquetHillStatus solve_floquet_hill(
    const FloquetHillProblem &problem,
    FloquetHillResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

} // namespace fullmag::fem::nonlinear
