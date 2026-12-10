#pragma once

#include <cstddef>
#include <vector>

namespace fullmag::fem::fd {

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
    ConservativeOrbitFieldCallback field{};
};

struct ConservativeOrbitResult {
    double angular_frequency_rad_s = 0.0;
    double action_j_s = 0.0;
    double relative_llg_residual = 0.0;
    double projected_residual = 0.0;
    double unfolding_parameter = 0.0;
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

} // namespace fullmag::fem::fd
