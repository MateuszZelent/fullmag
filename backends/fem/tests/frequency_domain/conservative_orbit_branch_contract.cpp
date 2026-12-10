#include "cpu/frequency_domain/nonlinear/conservative_orbit_branch.hpp"

#include <array>
#include <cmath>
#include <cstdio>

namespace {

using namespace fullmag::fem::fd;

constexpr double kTau = 6.2831853071795864769;
constexpr double kField = 2.0;
constexpr double kGamma = 3.0;
constexpr std::size_t kPhases = 24u;

struct Witness {
    std::size_t field_evaluations = 0u;
    std::size_t published = 0u;
    double previous_action = 0.0;
    bool cancelled = false;
};

bool check(bool expression, const char *reason)
{
    if (!expression) {
        std::fprintf(stderr, "conservative_orbit_branch_contract: %s\n", reason);
    }
    return expression;
}

bool field_callback(
    void *context, std::size_t phase_count, std::size_t spin_count,
    const double *, const double *, double *output, char *, std::size_t) noexcept
{
    auto &witness = *static_cast<Witness *>(context);
    ++witness.field_evaluations;
    for (std::size_t spin = 0u; spin < phase_count * spin_count; ++spin) {
        output[3u * spin] = 0.0;
        output[3u * spin + 1u] = 0.0;
        output[3u * spin + 2u] = kField;
    }
    return true;
}

bool cancel_requested(void *context) noexcept
{
    return static_cast<Witness *>(context)->cancelled;
}

ConservativeOrbitBranchDecision accept_point(
    void *context,
    const ConservativeOrbitBranchPoint &point,
    const ConservativeOrbitResult &orbit,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto &witness = *static_cast<Witness *>(context);
    const bool anchor = point.point_index < 2u;
    if (point.point_index != witness.published || !orbit.certified ||
        orbit.action_j_s <= witness.previous_action ||
        std::abs(orbit.angular_frequency_rad_s - kGamma * kField) > 1.0e-9 ||
        (anchor ? point.accepted_arc_step != 0.0 :
            point.accepted_arc_step <= 0.0 ||
            point.kind != ConservativeOrbitBranchPointKind::palc_corrector)) {
        std::snprintf(error_message, error_capacity, "invalid certified branch point");
        return ConservativeOrbitBranchDecision::callback_error;
    }
    witness.previous_action = orbit.action_j_s;
    ++witness.published;
    return point.point_index == 3u && point.caller_may_complete
        ? ConservativeOrbitBranchDecision::complete_at_point
        : ConservativeOrbitBranchDecision::continue_branch;
}

bool run_branch_contract()
{
    std::array<double, 3u * kPhases> seed{};
    constexpr double angle = 0.6;
    for (std::size_t phase = 0u; phase < kPhases; ++phase) {
        const double tau = kTau * static_cast<double>(phase) / static_cast<double>(kPhases);
        seed[3u * phase] = std::sin(angle) * std::cos(tau);
        seed[3u * phase + 1u] = std::sin(angle) * std::sin(tau);
        seed[3u * phase + 2u] = std::cos(angle);
    }
    const double reference[3] = {0.0, 0.0, 1.0};
    const double weights[1] = {1.0};
    Witness witness{};
    ConservativeOrbitProblem problem{};
    problem.spin_count = 1u;
    problem.seed_phase_count = kPhases;
    problem.harmonics = 2u;
    problem.seed_m_aos = seed.data();
    problem.reference_m_aos = reference;
    problem.spin_action_j_s = weights;
    problem.gamma0_m_per_a_s = kGamma;
    problem.frequency_seed_rad_s = kGamma * kField * 0.95;
    problem.physics_fingerprint[0] = 0x7Fu;
    problem.field = ConservativeOrbitFieldCallback{&witness, field_callback};

    ConservativeOrbitBranchPolicy policy{};
    policy.second_action_j_s = 1.0 - std::cos(0.65);
    const ConservativeOrbitBranchCallbacks callbacks{
        &witness, cancel_requested, accept_point};

    const auto traced = continue_conservative_orbit_branch(problem, policy, callbacks);
    bool passed = check(traced.status == ConservativeOrbitBranchStatus::completed,
                        traced.message.data());
    passed &= check(traced.accepted_point_count == 4u && witness.published == 4u,
                    "the result must count exactly the accepted callback points");
    passed &= check(traced.accepted_palc_step_count == 2u,
                    "the two seeds must be distinct from accepted PALC steps");
    passed &= check(traced.last_accepted_arc_step > 0.0 && traced.retry_count == 0u,
                    "the simple Larmor branch must accept both proposed correctors");

    witness = Witness{};
    witness.cancelled = true;
    const auto cancelled = continue_conservative_orbit_branch(problem, policy, callbacks);
    passed &= check(cancelled.status == ConservativeOrbitBranchStatus::cancelled &&
                    witness.field_evaluations == 0u && witness.published == 0u,
                    "cancellation before work must leave the field and artifact untouched");
    return passed;
}

} // namespace

int main()
{
    return run_branch_contract() ? 0 : 1;
}
