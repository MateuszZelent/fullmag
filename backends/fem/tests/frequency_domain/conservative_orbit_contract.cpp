#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <vector>

namespace {

enum class FieldKind { larmor, cubic, uniaxial_cubic };

struct FieldData {
    FieldKind kind = FieldKind::larmor;
    double field_z_a_per_m = 2000.0;
    double cubic_strength = 0.4;
};

bool evaluate_field(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto *field = static_cast<FieldData *>(user_context);
    if (field == nullptr || phase_rad == nullptr || magnetization_aos == nullptr ||
        effective_field_aos == nullptr) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "test field received null input");
        }
        return false;
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        if (!std::isfinite(phase_rad[phase])) {
            if (error_message != nullptr && error_capacity != 0u) {
                std::snprintf(error_message, error_capacity, "test field received invalid phase");
            }
            return false;
        }
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t offset = 3u * (phase * spin_count + spin);
            for (std::size_t component = 0u; component < 3u; ++component) {
                const double m = magnetization_aos[offset + component];
                if (field->kind == FieldKind::larmor) {
                    effective_field_aos[offset + component] =
                        component == 2u ? field->field_z_a_per_m : 0.0;
                } else if (field->kind == FieldKind::cubic) {
                    effective_field_aos[offset + component] =
                        (component == 2u ? 1.0 : 0.0) -
                        2.0 * field->cubic_strength * m * (1.0 - m * m);
                } else {
                    const double mz = magnetization_aos[offset + 2u];
                    effective_field_aos[offset + component] = component == 2u
                        ? field->field_z_a_per_m - 2.0 * field->cubic_strength *
                            mz * (1.0 - mz * mz)
                        : 0.0;
                }
            }
        }
    }
    return true;
}

std::vector<double> cone_seed(std::size_t phase_count, double angle_rad)
{
    constexpr double two_pi = 6.283185307179586476925286766559;
    std::vector<double> seed(phase_count * 3u);
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        const double phase_rad = two_pi * static_cast<double>(phase) /
            static_cast<double>(phase_count);
        seed[3u * phase] = std::sin(angle_rad) * std::cos(phase_rad);
        seed[3u * phase + 1u] = std::sin(angle_rad) * std::sin(phase_rad);
        seed[3u * phase + 2u] = std::cos(angle_rad);
    }
    return seed;
}

bool check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "conservative_orbit_contract: %s\n", message);
    }
    return condition;
}

bool close_to(double actual, double expected, double relative_tolerance)
{
    const double scale = std::max(std::abs(actual), std::abs(expected));
    return std::abs(actual - expected) <= relative_tolerance * scale;
}

bool larmor_cone_is_recovered(double target_angle_rad, bool near_antipode = false)
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 48u;
    const double angle_rad = near_antipode ? target_angle_rad : 2.443460952792061;
    constexpr double gamma0 = 2.21e5;
    constexpr double field_z = 2000.0;
    constexpr double spin_action = 3.0e-26;
    std::vector<double> seed = cone_seed(phase_count, angle_rad);
    // Radial drift within the input tolerance must not change the chart radius.
    if (near_antipode) {
        for (auto &value : seed) value *= 1.0 + 5.0e-11;
    }
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action_weight[1] = {spin_action};
    FieldData field{};
    field.kind = FieldKind::larmor;
    field.field_z_a_per_m = field_z;

    ConservativeOrbitProblem problem{};
    problem.spin_count = 1u;
    problem.seed_phase_count = phase_count;
    problem.harmonics = 2u;
    problem.seed_m_aos = seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = action_weight;
    problem.gamma0_m_per_a_s = gamma0;
    problem.frequency_seed_rad_s = 0.96 * gamma0 * field_z;
    const double expected_action = spin_action * (1.0 - std::cos(target_angle_rad));
    problem.target_action_j_s = near_antipode ? 0.0 : expected_action;
    problem.residual_rtol = near_antipode ? 1.0e-8 : 1.0e-9;
    problem.field = ConservativeOrbitFieldCallback{nullptr, evaluate_field};
    problem.field.user_context = &field;

    ConservativeOrbitResult result{};
    char error[512]{};
    const ConservativeOrbitStatus status = solve_conservative_orbit(
        problem, &result, error, sizeof(error));
    bool passed = true;
    const auto expected = cone_seed(phase_count, target_angle_rad);
    passed &= check(status == ConservativeOrbitStatus::success, error);
    passed &= check(close_to(result.angular_frequency_rad_s, gamma0 * field_z, 1.0e-10),
                    "Larmor angular frequency must equal gamma0*H in SI");
    passed &= check(close_to(
        result.action_j_s, expected_action, 1.0e-10),
        "large-angle cone must retain the exact spin action");
    passed &= check(result.relative_llg_residual < (near_antipode ? 1.0e-8 : 1.0e-10),
                    "accepted Larmor cone must pass the independent full LLG residual");
    passed &= check(result.sampled_m_aos.size() == seed.size(),
                    "result must reconstruct magnetization on the original seed grid");
    if (result.sampled_m_aos.size() == seed.size()) {
        double maximum_difference = 0.0;
        for (std::size_t index = 0u; index < seed.size(); ++index) {
            maximum_difference = std::max(
                maximum_difference, std::abs(result.sampled_m_aos[index] - expected[index]));
        }
        passed &= check(maximum_difference < 1.0e-9,
                        "reconstructed samples must match the requested Larmor cone");
    }
    return passed;
}

bool small_larmor_cones_enforce_relative_action_and_frequency()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 64u;
    constexpr double angle_rad = 1.0e-11;
    constexpr double gamma0 = 1.0;
    constexpr double field_z = 1.0;
    constexpr double spin_action = 3.0e-26;
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action_weight[1] = {spin_action};
    FieldData field{};
    field.kind = FieldKind::larmor;
    field.field_z_a_per_m = field_z;
    const std::vector<double> seed = cone_seed(phase_count, angle_rad);

    const auto solve_case = [&](double target_factor, double frequency_seed) {
        ConservativeOrbitProblem problem{};
        problem.spin_count = 1u;
        problem.seed_phase_count = phase_count;
        problem.harmonics = 2u;
        problem.seed_m_aos = seed.data();
        problem.reference_m_aos = reference;
        problem.spin_action_j_s = action_weight;
        problem.gamma0_m_per_a_s = gamma0;
        problem.frequency_seed_rad_s = frequency_seed;
        // 1-cos(theta) rounds to zero for this cone; the half-angle form
        // retains the requested nonzero action in FP64.
        problem.target_action_j_s = spin_action *
            (2.0 * std::sin(0.5 * angle_rad) * std::sin(0.5 * angle_rad)) * target_factor;
        problem.residual_rtol = 1.0e-8;
        problem.field = ConservativeOrbitFieldCallback{nullptr, evaluate_field};
        problem.field.user_context = &field;

        ConservativeOrbitResult result{};
        char error[512]{};
        const ConservativeOrbitStatus status = solve_conservative_orbit(
            problem, &result, error, sizeof(error));
        bool passed = true;
        passed &= check(status == ConservativeOrbitStatus::success, error);
        passed &= check(std::isfinite(result.action_j_s) &&
                        std::abs(result.action_j_s / problem.target_action_j_s - 1.0) < 1.0e-8,
            "small-cone action must satisfy a relative target constraint");
        passed &= check(close_to(result.angular_frequency_rad_s,
                                 gamma0 * field_z, 1.0e-10),
            "small-cone frequency must be corrected independently of its absolute residual");
        passed &= check(result.relative_llg_residual <= problem.residual_rtol,
            "small-cone result must retain its independent full-LLG certificate");
        if (result.sampled_m_aos.size() != phase_count * 3u) {
            return check(false, "small-cone result must preserve the seed phase layout");
        }
        const double normalized_action = problem.target_action_j_s / spin_action;
        const double expected_transverse = std::sqrt(
            normalized_action * (2.0 - normalized_action));
        double transverse_rms_sq = 0.0;
        for (std::size_t phase = 0u; phase < result.seed_phase_count; ++phase) {
            const double x = result.sampled_m_aos[3u * phase];
            const double y = result.sampled_m_aos[3u * phase + 1u];
            transverse_rms_sq += x * x + y * y;
        }
        const double transverse_rms = std::sqrt(
            transverse_rms_sq / static_cast<double>(result.seed_phase_count));
        passed &= check(std::abs(transverse_rms / expected_transverse - 1.0) < 1.0e-8,
            "small-cone output must preserve the relative target amplitude");
        return passed;
    };

    return solve_case(4.0, 1.0) && solve_case(1.0, 0.96);
}

bool small_volume_cannot_hide_local_fourfold_error()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phases = 64u;
    const auto cone = cone_seed(phases, std::acos(-1.0) / 4.0);
    std::vector<double> seed(6u * phases);
    for (std::size_t i = 0u; i < phases; ++i) {
        for (std::size_t spin = 0u; spin < 2u; ++spin) {
            std::copy_n(cone.data() + 3u * i, 3u, seed.data() + 6u * i + 3u * spin);
        }
    }
    const double reference[] = {0., 0., 1., 0., 0., 1.};
    const double weights[] = {3.e-26, 3.e-50};
    FieldData field{};
    field.field_z_a_per_m = 1.0;
    ConservativeOrbitProblem problem{};
    problem.spin_count = 2u;
    problem.seed_phase_count = phases;
    problem.harmonics = 1u;
    problem.seed_m_aos = seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = weights;
    problem.gamma0_m_per_a_s = 1.0;
    problem.frequency_seed_rad_s = 1.0;
    problem.field.user_context = &field;
    problem.field.evaluate_batch = [](
        void *ctx, std::size_t count, std::size_t n, const double *t, const double *m,
        double *h, char *error, std::size_t capacity) noexcept {
        if (n != 2u || !evaluate_field(ctx, count, n, t, m, h, error, capacity)) {
            return false;
        }
        // Potential -Re[(m_x + i m_y)^4] / 20 on the second spin only.
        // On this cone its in-plane field rotates at -3 omega, outside K=1.
        for (std::size_t i = 0u; i < count; ++i) {
            const auto o = 6u * i + 3u;
            const double x = m[o], y = m[o + 1u];
            h[o] = 0.2 * x * (x * x - 3.0 * y * y);
            h[o + 1u] = 0.2 * y * (y * y - 3.0 * x * x);
        }
        return true;
    };
    ConservativeOrbitResult result{};
    char error[512]{};
    const auto status = solve_conservative_orbit(problem, &result, error, sizeof(error));
    return check(status == ConservativeOrbitStatus::residual_rejected &&
                     !result.certified && result.projected_residual < 1.e-10 &&
                     result.relative_llg_residual > 0.09,
                 "a tiny magnetic volume hid a local fourfold LLG defect");
}

bool truncated_cubic_orbit_is_rejected()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 48u;
    constexpr double angle_rad = 1.047197551196598; // 60 degrees
    const std::vector<double> seed = cone_seed(phase_count, angle_rad);
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action_weight[1] = {1.0};
    FieldData field{};
    field.kind = FieldKind::cubic;
    field.cubic_strength = 0.4;

    ConservativeOrbitProblem problem{};
    problem.spin_count = 1u;
    problem.seed_phase_count = phase_count;
    problem.harmonics = 2u;
    problem.seed_m_aos = seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = action_weight;
    problem.gamma0_m_per_a_s = 1.0;
    problem.frequency_seed_rad_s = 1.0;
    problem.residual_rtol = 1.0e-8;
    problem.field = ConservativeOrbitFieldCallback{nullptr, evaluate_field};
    problem.field.user_context = &field;

    ConservativeOrbitResult result{};
    char error[512]{};
    const ConservativeOrbitStatus status = solve_conservative_orbit(
        problem, &result, error, sizeof(error));
    bool passed = true;
    passed &= check(status == ConservativeOrbitStatus::residual_rejected,
                    "K=2 cubic candidate must be rejected by full LLG validation");
    passed &= check(result.projected_residual <= 1.0e-10,
                    "K=2 false-convergence case must pass the projected balance residual");
    passed &= check(result.relative_llg_residual > problem.residual_rtol,
                    "independent full LLG residual must expose the truncated orbit error");
    passed &= check(std::strstr(error, "unprojected LLG residual") != nullptr,
                    "rejection must identify the independent LLG residual");
    return passed;
}

fullmag::fem::fd::ConservativeOrbitPhysicsFingerprint test_physics_fingerprint()
{
    fullmag::fem::fd::ConservativeOrbitPhysicsFingerprint fingerprint{};
    for (std::size_t index = 0u; index < fingerprint.size(); ++index) {
        fingerprint[index] = static_cast<std::uint8_t>(index + 1u);
    }
    return fingerprint;
}

double projected_action_normalized(const std::vector<double> &coefficients)
{
    constexpr std::size_t spin_count = 1u;
    constexpr std::size_t harmonics = 2u;
    double action = 0.0;
    for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
        const std::size_t cosine_mode = 2u * harmonic - 1u;
        const std::size_t sine_mode = 2u * harmonic;
        const double q1_cosine = coefficients[(cosine_mode * spin_count) * 2u];
        const double q1_sine = coefficients[(sine_mode * spin_count) * 2u];
        const double q2_cosine = coefficients[(cosine_mode * spin_count) * 2u + 1u];
        const double q2_sine = coefficients[(sine_mode * spin_count) * 2u + 1u];
        action += static_cast<double>(harmonic) *
            (q1_cosine * q2_sine - q1_sine * q2_cosine);
    }
    return action;
}

double palc_hyperplane_error(
    const fullmag::fem::fd::ConservativeOrbitResult &previous,
    const fullmag::fem::fd::ConservativeOrbitResult &current,
    const fullmag::fem::fd::ConservativeOrbitResult &candidate,
    double arclength_step,
    double frequency_reference,
    double action_scale)
{
    if (previous.q_coefficients_aos.size() != current.q_coefficients_aos.size() ||
        current.q_coefficients_aos.size() != candidate.q_coefficients_aos.size()) {
        return std::numeric_limits<double>::infinity();
    }
    std::vector<double> secant(current.q_coefficients_aos.size(), 0.0);
    double norm_sq = 0.0;
    for (std::size_t index = 0u; index < secant.size(); ++index) {
        secant[index] = current.q_coefficients_aos[index] - previous.q_coefficients_aos[index];
        norm_sq += secant[index] * secant[index];
    }
    const double frequency_delta =
        (current.angular_frequency_rad_s - previous.angular_frequency_rad_s) /
        frequency_reference;
    const double action_delta =
        (current.action_j_s - previous.action_j_s) / action_scale;
    norm_sq += frequency_delta * frequency_delta + action_delta * action_delta;
    if (!std::isfinite(norm_sq) || norm_sq <= 0.0) {
        return std::numeric_limits<double>::infinity();
    }
    const double inverse_norm = 1.0 / std::sqrt(norm_sq);
    double hyperplane = 0.0;
    for (std::size_t index = 0u; index < secant.size(); ++index) {
        const double tangent = secant[index] * inverse_norm;
        const double predictor = current.q_coefficients_aos[index] +
            arclength_step * tangent;
        hyperplane += tangent * (candidate.q_coefficients_aos[index] - predictor);
    }
    const double tangent_frequency = frequency_delta * inverse_norm;
    const double predictor_frequency = current.angular_frequency_rad_s / frequency_reference +
        arclength_step * tangent_frequency;
    hyperplane += tangent_frequency *
        (candidate.angular_frequency_rad_s / frequency_reference - predictor_frequency);
    const double tangent_action = action_delta * inverse_norm;
    const double predictor_action = current.action_j_s / action_scale +
        arclength_step * tangent_action;
    hyperplane += tangent_action *
        (candidate.action_j_s / action_scale - predictor_action);
    return hyperplane;
}

bool finite_angle_nonlinear_macrospin_continues_through_fold()
{
    using namespace fullmag::fem::fd;
    constexpr std::size_t phase_count = 64u;
    constexpr double gamma0 = 1.0;
    constexpr double field_z = 2.0;
    constexpr double cubic_strength = 0.4;
    constexpr double spin_action = 3.0e-26;
    constexpr double first_angle = 0.698131700797732; // 40 degrees
    constexpr double second_angle = 0.872664625997165; // 50 degrees
    constexpr double step = 0.16;
    const double reference[3] = {0.0, 0.0, 1.0};
    const double action_weight[1] = {spin_action};
    const auto fingerprint = test_physics_fingerprint();
    FieldData field{};
    field.kind = FieldKind::uniaxial_cubic;
    field.field_z_a_per_m = field_z;
    field.cubic_strength = cubic_strength;

    const std::vector<double> base_seed = cone_seed(phase_count, second_angle);
    ConservativeOrbitProblem problem{};
    problem.spin_count = 1u;
    problem.seed_phase_count = phase_count;
    problem.harmonics = 2u;
    problem.seed_m_aos = base_seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = action_weight;
    problem.gamma0_m_per_a_s = gamma0;
    problem.frequency_seed_rad_s = gamma0 * field_z;
    problem.residual_rtol = 1.0e-8;
    problem.physics_fingerprint = fingerprint;
    problem.field = ConservativeOrbitFieldCallback{nullptr, evaluate_field};
    problem.field.user_context = &field;

    auto solve_anchor = [&](double angle, ConservativeOrbitResult &result) {
        const std::vector<double> seed = cone_seed(phase_count, angle);
        ConservativeOrbitProblem fixed_action_problem = problem;
        fixed_action_problem.seed_m_aos = seed.data();
        fixed_action_problem.target_action_j_s = spin_action * (1.0 - std::cos(angle));
        char error[512]{};
        const ConservativeOrbitStatus status = solve_conservative_orbit(
            fixed_action_problem, &result, error, sizeof(error));
        return check(status == ConservativeOrbitStatus::success, error) && result.certified;
    };

    ConservativeOrbitResult previous{};
    ConservativeOrbitResult current{};
    bool passed = solve_anchor(first_angle, previous);
    passed &= solve_anchor(second_angle, current);
    if (!previous.certified || !current.certified) {
        return false;
    }
    passed &= check(previous.angular_frequency_rad_s > current.angular_frequency_rad_s,
                    "analytic nonlinear macrospin branch must approach its frequency minimum");

    ConservativeOrbitResult mismatched_anchor = current;
    mismatched_anchor.physics_fingerprint[0] ^= 0x80u;
    ConservativeOrbitResult rejected{};
    char error[512]{};
    const ConservativeOrbitStatus mismatch_status = correct_conservative_orbit_palc(
        problem, previous, mismatched_anchor, step, &rejected, error, sizeof(error));
    passed &= check(mismatch_status == ConservativeOrbitStatus::invalid_input &&
                        !rejected.retryable_palc_failure,
                    "PALC must reject an anchor with a different physics fingerprint");

    for (bool negative_projected : {false, true}) {
        auto bad = current;
        if (negative_projected) bad.projected_residual = -1.0;
        else bad.relative_llg_residual = -1.0;
        const auto status = correct_conservative_orbit_palc(
            problem, previous, bad, step, &rejected, error, sizeof(error));
        passed &= check(status == ConservativeOrbitStatus::invalid_input &&
                        !rejected.retryable_palc_failure && !rejected.certified,
                        "PALC must reject negative anchor residual norms");
    }

    auto quarter_turn = [](ConservativeOrbitResult orbit) {
        // Shift the same orbit by pi/2 in both the Fourier and sample bases.
        for (std::size_t harmonic = 1u; harmonic <= orbit.harmonics; ++harmonic) {
            for (std::size_t component = 0u; component < 2u; ++component) {
                double &cosine = orbit.q_coefficients_aos[2u * (2u * harmonic - 1u) + component];
                double &sine = orbit.q_coefficients_aos[2u * (2u * harmonic) + component];
                for (std::size_t turn = 0u; turn < harmonic % 4u; ++turn) {
                    const double old_cosine = cosine;
                    cosine = sine;
                    sine = -old_cosine;
                }
            }
        }
        auto &samples = orbit.sampled_m_aos;
        std::rotate(samples.begin(), samples.begin() + samples.size() / 4u, samples.end());
        return orbit;
    };
    for (const auto &same : {current, quarter_turn(current)}) {
        const auto status = correct_conservative_orbit_palc(
            problem, same, current, step, &rejected, error, sizeof(error));
        passed &= check(status == ConservativeOrbitStatus::invalid_input &&
                            !rejected.retryable_palc_failure && !rejected.certified,
                        "PALC must reject duplicate anchors modulo the phase gauge");
    }

    // Near the same cone a spurious O(sqrt(epsilon)) phase shift can
    // dominate the secant even though the next requested step is macroscopic.
    ConservativeOrbitResult nearby{};
    if (!solve_anchor(second_angle - 1.0e-8, nearby)) return false;
    for (const auto &start : {nearby, quarter_turn(nearby)}) {
        ConservativeOrbitResult continued{};
        const auto status = correct_conservative_orbit_palc(
            problem, start, current, step, &continued, error, sizeof(error));
        if (status != ConservativeOrbitStatus::success) {
            passed &= check(false, error);
            continue;
        }
        const double defect = palc_hyperplane_error(
            nearby, current, continued, step, problem.frequency_seed_rad_s, spin_action);
        std::fprintf(stderr, "conservative_orbit_contract: close-anchor step defect %.12e\n",
                     defect);
        passed &= check(continued.certified && std::abs(defect) < 1.0e-8,
                        "phase alignment must preserve the physical short secant");
    }

    // On this finite-angle branch such a step rounds away in the predictor.
    // An absolute hyperplane tolerance alone would certify the current point again.
    const auto unresolved = correct_conservative_orbit_palc(
        problem, previous, current, 0x1p-80, &rejected, error, sizeof(error));
    passed &= check(unresolved != ConservativeOrbitStatus::success && !rejected.certified,
                    "an unresolved PALC step cannot certify another conservative orbit");

    const auto excessive_step = correct_conservative_orbit_palc(
        problem, previous, current, 1.0e4, &rejected, error, sizeof(error));
    passed &= check(excessive_step == ConservativeOrbitStatus::nonlinear_solve_failed &&
                        rejected.retryable_palc_failure && !rejected.certified,
                    "an out-of-domain frequency predictor must permit a shorter PALC step");

    ConservativeOrbitResult after_fold{};
    error[0] = '\0';
    const ConservativeOrbitStatus first_status = correct_conservative_orbit_palc(
        problem, previous, current, step, &after_fold, error, sizeof(error));
    passed &= check(first_status == ConservativeOrbitStatus::success, error);
    if (first_status != ConservativeOrbitStatus::success) {
        return false;
    }
    passed &= check(std::abs(palc_hyperplane_error(
        previous, current, after_fold, step,
        problem.frequency_seed_rad_s, spin_action)) < 1.0e-8,
        "first nonlinear result must satisfy the exact PALC hyperplane");

    ConservativeOrbitResult beyond_fold{};
    error[0] = '\0';
    const ConservativeOrbitStatus second_status = correct_conservative_orbit_palc(
        problem, current, after_fold, step, &beyond_fold, error, sizeof(error));
    passed &= check(second_status == ConservativeOrbitStatus::success, error);
    if (second_status != ConservativeOrbitStatus::success) {
        return false;
    }
    passed &= check(std::abs(palc_hyperplane_error(
        current, after_fold, beyond_fold, step,
        problem.frequency_seed_rad_s, spin_action)) < 1.0e-8,
        "second nonlinear result must satisfy the exact PALC hyperplane");

    auto check_exact_macrospin = [&](const ConservativeOrbitResult &result) {
        const double angle = std::acos(std::clamp(
            1.0 - result.action_j_s / spin_action, -1.0, 1.0));
        const double mz = std::cos(angle);
        const double expected_frequency = gamma0 * (
            field_z - 2.0 * cubic_strength * mz * (1.0 - mz * mz));
        bool ok = true;
        ok &= check(result.relative_llg_residual < 1.0e-8,
                    "PALC orbit must pass independent nonlinear full LLG validation");
        ok &= check(close_to(result.angular_frequency_rad_s, expected_frequency, 1.0e-8),
                    "PALC frequency must match the analytic finite-angle macrospin family");
        ok &= check(close_to(
            projected_action_normalized(result.q_coefficients_aos),
            result.action_j_s / spin_action, 1.0e-8),
            "dense PALC action must match the projected nonlinear action");
        const std::vector<double> expected = cone_seed(result.seed_phase_count, angle);
        if (result.sampled_m_aos.size() != expected.size()) {
            return check(false, "PALC must reconstruct the finite-angle orbit samples");
        }
        double maximum_difference = 0.0;
        for (std::size_t index = 0u; index < expected.size(); ++index) {
            maximum_difference = std::max(
                maximum_difference,
                std::abs(result.sampled_m_aos[index] - expected[index]));
        }
        ok &= check(maximum_difference < 1.0e-7,
                    "PALC magnetization must reconstruct the analytic finite-angle orbit");
        return ok;
    };
    passed &= check_exact_macrospin(after_fold);
    passed &= check_exact_macrospin(beyond_fold);
    const double turning_angle = std::acos(1.0 / std::sqrt(3.0));
    const double after_fold_angle = std::acos(std::clamp(
        1.0 - after_fold.action_j_s / spin_action, -1.0, 1.0));
    passed &= check(after_fold_angle > turning_angle,
                    "PALC predictor/corrector must pass the analytic frequency turning point");
    passed &= check(beyond_fold.action_j_s > after_fold.action_j_s &&
                    beyond_fold.angular_frequency_rad_s > after_fold.angular_frequency_rad_s,
                    "continuation beyond the fold must increase action and frequency");

    // The absolute angular separation can be well below 1e-12 for small cones
    // while still spanning millions of FP64 spacings of a Fourier coefficient.
    field.kind = FieldKind::larmor;
    constexpr double tiny_angle = 1.0e-5;
    constexpr double separation = 5.0e-13;
    auto larmor = problem;
    larmor.physics_fingerprint[1] ^= 0x80u;
    ConservativeOrbitResult small[2];
    for (std::size_t i = 0u; i < 2u; ++i) {
        const auto seed = cone_seed(phase_count, tiny_angle + i * separation);
        ConservativeOrbitProblem fixed = larmor;
        fixed.seed_m_aos = seed.data();
        const auto status = solve_conservative_orbit(fixed, &small[i], error, sizeof(error));
        if (status != ConservativeOrbitStatus::success) return check(false, error);
    }
    ConservativeOrbitResult resolved{};
    const auto resolved_status = correct_conservative_orbit_palc(
        larmor, small[0], small[1], 1.0e-7, &resolved, error, sizeof(error));
    passed &= check(resolved_status == ConservativeOrbitStatus::success, error);
    passed &= check(resolved.certified && resolved.action_j_s > small[1].action_j_s &&
                        close_to(resolved.angular_frequency_rad_s, gamma0 * field_z, 1.0e-10),
                    "a small but resolved physical secant must continue along the Larmor family");
    return passed;
}

} // namespace

int main()
{
    const bool frequency_fit_ok = larmor_cone_is_recovered(2.443460952792061);
    const bool antipode_ok = larmor_cone_is_recovered(std::acos(-1.0) - 0.001, true);
    const bool shape_correction_ok = larmor_cone_is_recovered(2.356194490192345);
    const bool small_cone_constraints_ok =
        small_larmor_cones_enforce_relative_action_and_frequency();
    const bool cubic_rejection_ok = truncated_cubic_orbit_is_rejected();
    const bool palc_turning_point_ok = finite_angle_nonlinear_macrospin_continues_through_fold();
    return frequency_fit_ok && antipode_ok && shape_correction_ok &&
        small_cone_constraints_ok && cubic_rejection_ok &&
        small_volume_cannot_hide_local_fourfold_error() &&
        palc_turning_point_ok ? 0 : 1;
}
