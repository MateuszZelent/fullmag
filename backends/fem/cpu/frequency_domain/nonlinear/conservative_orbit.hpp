#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace fullmag::fem::fd {

using ConservativeOrbitPhysicsFingerprint = std::array<std::uint8_t, 32>;

enum class ConservativeOrbitStatus {
    success,
    invalid_input,
    callback_failed,
    nonlinear_solve_failed,
    residual_rejected,
};

// A batch contains arbitrary phase points and all active spins at each point.
// Magnetization and field use phase-major AoS-3 layout [phase][spin][xyz].
// The callback may couple any spins in the batch and must return the full
// effective field in A/m for every supplied magnetization in SI.
struct ConservativeOrbitFieldCallback {
    void *user_context = nullptr;
    bool (*evaluate_batch)(
        void *user_context,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *magnetization_aos,
        double *effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

// Inputs are cell/nodal spins in phase-major AoS-3 layout.  Seed phases are
// uniformly spaced on [0, 2*pi), beginning at zero.  Zero phase_samples and
// validation_samples select the Python-reference defaults.  A zero target
// action derives the action from the Fourier-projected seed.
struct ConservativeOrbitProblem {
    std::size_t spin_count = 0;
    std::size_t seed_phase_count = 0;
    std::size_t harmonics = 0;
    std::size_t phase_samples = 0;
    std::size_t validation_samples = 0;
    std::size_t max_iterations = 100;
    const double *seed_m_aos = nullptr;
    const double *reference_m_aos = nullptr;
    const double *spin_action_j_s = nullptr;
    double gamma0_m_per_a_s = 0.0;
    double frequency_seed_rad_s = 0.0;
    double target_action_j_s = 0.0;
    double residual_rtol = 1.0e-8;
    // SHA-256 of the fixed Hamiltonian, mesh/material state, and wavevector.
    // Required by PALC to prevent mixing anchors from different problems.
    ConservativeOrbitPhysicsFingerprint physics_fingerprint{};
    ConservativeOrbitFieldCallback field{};
};

struct ConservativeOrbitResult {
    bool certified = false;
    // True only when a failed PALC correction may be retried at a smaller
    // pseudo-arclength step without changing the fixed problem or chart.
    bool retryable_palc_failure = false;
    std::size_t spin_count = 0;
    std::size_t seed_phase_count = 0;
    double angular_frequency_rad_s = 0.0;
    double frequency_reference_rad_s = 0.0;
    double action_j_s = 0.0;
    // Maximum of the action-weighted RMS and the peak pointwise full LLG
    // defects, checked on a separate phase grid.
    double relative_llg_residual = 0.0;
    // Infinity norm of the normalized projected HBM, phase, and action rows.
    // For fixed-action solves the action row is relative to the target action;
    // PALC substitutes its dimensionless pseudo-arclength hyperplane row.
    // This solver metric is separate from the independent full-LLG residual.
    double projected_residual = 0.0;
    double unfolding_parameter = 0.0;
    ConservativeOrbitPhysicsFingerprint physics_fingerprint{};
    std::size_t harmonics = 0;
    std::size_t phase_samples = 0;
    std::size_t validation_samples = 0;

    // [Fourier mode][spin][Q1,Q2], with modes 0, cos(1), sin(1), ... .
    // The sqrt(2)-normalized real Fourier basis is used.
    std::vector<double> q_coefficients_aos;
    // Full reconstructed magnetization at the original seed phases, with the
    // same [phase][spin][xyz] layout as ConservativeOrbitProblem::seed_m_aos.
    std::vector<double> sampled_m_aos;
    std::vector<double> reference_m_aos;
    // Per spin: [e1.x,e1.y,e1.z,e2.x,e2.y,e2.z].
    std::vector<double> tangent_frame_xyz;
};

ConservativeOrbitStatus solve_conservative_orbit(
    const ConservativeOrbitProblem &problem,
    ConservativeOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

// Corrects one predictor on the conservative Tier 2A branch. Both anchors
// must be positively certified results of the same fixed Hamiltonian,
// discretization, chart, phase layout, and Fourier convention. Their phase
// gauges are aligned by a Fourier shift before forming the oriented secant.
// The positive arclength step advances from current_anchor in the direction
// previous_anchor -> current_anchor. problem.physics_fingerprint must be the
// same nonzero SHA-256 value as both anchors. out_result must not alias either
// anchor. The action target in problem is ignored for this PALC correction.
ConservativeOrbitStatus correct_conservative_orbit_palc(
    const ConservativeOrbitProblem &problem,
    const ConservativeOrbitResult &previous_anchor,
    const ConservativeOrbitResult &current_anchor,
    double arclength_step,
    ConservativeOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

} // namespace fullmag::fem::fd
