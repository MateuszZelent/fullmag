// CPU PG-BB and NCG chord oracles. No field solve or device is required.
#include "cpu/mfem/interactions/exchange_energy_difference.hpp"
#include "cpu/mfem/interactions/demag_poisson_error_bound.hpp"
#include "cpu/mfem/relaxation/compensated_increment.hpp"
#include "context.hpp"
#include "cpu/mfem/relaxation/direct_energy_increment.hpp"
#include "cpu/mfem/relaxation/relaxation_math.hpp"
#include "fem_common.hpp"

#include <mfem.hpp>

#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <stdexcept>
#include <string>
#include <vector>

namespace {

using namespace fullmag::fem;
using relaxation::EnergyDifference;

void require(bool ok, const char *why)
{
    if (!ok) {
        throw std::runtime_error(why);
    }
}

struct Proof {
    bool accepted = false;
    EnergyDifference direct{};
    EnergyDifference published{};
    double rhs = 0.0;
    std::string error;
};

Proof evaluate(
    Context &ctx,
    const std::vector<double> &m,
    const std::vector<double> &t,
    CpuArmijoChord geometry,
    double base_error_norm = 0.0)
{
    const std::vector<double> zero(m.size(), 0.0);
    fullmag_fem_step_stats current{}, trial{}, profile{};
    Proof proof;
    proof.accepted = direct_minimizer_armijo_accepts(
        ctx, "PG-BB sphere test", m, t, zero, ctx.zeeman.h_ext_xyz,
        current, trial, profile, proof.direct, proof.published, proof.rhs,
        proof.error, CpuArmijoChordModel{geometry, base_error_norm});
    return proof;
}

void check_chord_selection(Context &ctx, const std::vector<double> &m, std::size_t j)
{
    ctx.exchange.mfem.use_consistent_mass = true;
    require(!cpu_minimizer_chord(ctx, m).unit_sphere(),
            "consistent mass must retain the stored chord");
    ctx.exchange.mfem.use_consistent_mass = false;
    require(cpu_minimizer_chord(ctx, m).unit_sphere(),
            "lumped CPU minimizers must use the same constrained model");
    auto handoff = m;
    handoff[j] = 1.0 + 3.e-9;
    require(!cpu_minimizer_chord(ctx, handoff).unit_sphere(),
            "an admissible off-sphere handoff must keep the stored chord");
    ctx.demag.enabled = true;
    require(!cpu_minimizer_chord(ctx, m).unit_sphere(),
            "demag without a Poisson error bound must keep the stored chord");
    ctx.poisson_demag.error_inverse_diagonal.assign(1u, 1.0);
    ctx.poisson_demag.last_residual_dual_norm = 2.5;
    const auto bounded = cpu_minimizer_chord(ctx, m);
    require(bounded.unit_sphere() && bounded.base_poisson_error_norm == 2.5,
            "the line search must retain the error norm of its base field");
    ctx.demag.field_refresh.has_demag_interval_s = 1;
    require(!cpu_minimizer_chord(ctx, m).unit_sphere(),
            "a field held between refreshes must keep the stored chord");
    ctx.demag.field_refresh.has_demag_interval_s = 0;
    ctx.poisson_demag.last_residual_dual_norm = 0.0;
    ctx.demag.enabled = false;
}

void check_residual_norm()
{
    // A = [[2,-1],[-1,2]], D = I/2 <= A. The exact error norm is known.
    const int offsets[] = {0, 2, 4}, columns[] = {0, 1, 0, 1};
    const double values[] = {2., -1., -1., 2.}, rhs[] = {1., 0.};
    const double x[] = {2. / 3. + 0x1p-40, 1. / 3.};
    const std::vector<double> inverse(2, 2.);
    const double norm = poisson_residual_dual_norm(
        2, offsets, columns, values, rhs, x, inverse);
    // r = (-2 d, d), hence r^T A^-1 r = 2 d^2 and r^T D^-1 r = 10 d^2.
    const double d = 0x1p-40;
    require(norm >= std::sqrt(2.) * d && std::abs(norm / (std::sqrt(10.) * d) - 1.) < 1.e-3,
            "the dual residual norm must bound the energy norm of the solve error");
    // The plain double residual of this row is zero. Only the exact one is not.
    const int one[] = {0, 1}, col[] = {0};
    const double third[] = {3.}, unit[] = {1.}, approximate[] = {1. / 3.};
    require(poisson_residual_dual_norm(1, one, col, third, unit, approximate, {1.}) >= 0x1p-55,
            "product rounding must not hide a nonzero residual");
    require(poisson_airbox_coercivity(2., 1.) > 0. &&
                poisson_airbox_coercivity(2., 0.) == 0. &&
                std::abs(poisson_airbox_coercivity(
                    2., std::numeric_limits<double>::infinity()) - 9. / 16.) < 1.e-15,
            "Robin and Dirichlet coercivity constants are inconsistent");
}

void check_layout(unsigned controls)
{
    // One active Tet4 (4 P1 vertices or 10 Bernstein controls) plus air.
    // The displaced control is the last edge in P2. The other spins are fixed.
    Context ctx;
    ctx.mesh.n_nodes = 5;
    ctx.mesh.magnetization_edge_dofs = controls - 4;
    const auto n = ctx.mesh.magnetization_dof_count();
    const auto j = 3u * (controls == 4 ? 3u : n - 1u);
    constexpr double ms = 4.0e5, volume = 1.6464e-23;
    constexpr double parallel = 0.8 / kMu0, transverse = 0.008649759040334428;
    const double weight = kMu0 * ms * (volume / controls);
    ctx.exchange.enabled = false;
    ctx.zeeman.has_external_field = true;
    ctx.mesh.magnetic_node_mask.assign(n, 1u);
    ctx.mesh.magnetic_node_mask[4] = 0u;
    ctx.integration_weights.mfem_lumped_mass.assign(n, volume / controls);
    ctx.integration_weights.mfem_lumped_mass[4] = 0.0;
    ctx.material_fields.Ms_field.assign(n, ms);
    std::vector<double> m(3u * n, 0.0), direction(m.size(), 0.0);
    for (unsigned i = 0; i < n; ++i) {
        if (i != 4) {
            m[3u * i] = 1.0;
        }
    }
    m[j] = std::nextafter(1.0, 2.0);
    check_chord_selection(ctx, m, j);
    ctx.zeeman.h_ext_xyz.assign(m.size(), 0.0);
    ctx.zeeman.h_ext_xyz[j] = parallel;
    ctx.zeeman.h_ext_xyz[j + 1] = transverse;
    ctx.demag.h_xyz.assign(m.size(), 0.0);
    direction[j + 1] = transverse;
    // A nonzero update that rounds back to its input must not induce a
    // fresh normalization, even while the other active coefficient moves.
    auto two = m;
    two[0] = std::nextafter(1.0, 2.0);
    two[2] = -0.0;
    auto tiny = direction;
    tiny[0] = 1.e-12;
    const auto mixed = relaxation::retracted_step(ctx, two, tiny, 1.e-7, true);
    const auto none = relaxation::retracted_step(ctx, two, tiny, 0.0, true);
    const auto old = relaxation::retracted_step(ctx, two, tiny, 1.e-7, false);
    require(mixed[j + 1] > 0.0 && old[0] != two[0] &&
                std::memcmp(two.data(), mixed.data(), 3u * sizeof(double)) == 0 &&
                std::memcmp(two.data(), none.data(), two.size() * sizeof(double)) == 0,
            "a sub-ulp update at one control induced normalization-only motion");

    const auto t = relaxation::retracted_step(ctx, m, direction, 1.e-7, true);
    require(t[j] == 1.0 && t[j + 1] > 0.0, "fixture did not retract the excess ulp");
    // Normalize (x,y) independently and rationalize 1-x/hypot(x,y).
    // No multiplier, subtraction of endpoint totals or raw chord is used.
    const double y = t[j + 1];
    const double r = std::hypot(t[j], y);
    const double zeeman = weight *
        (parallel * y * y / (r * (r + t[j])) - transverse * y / r);
    require(zeeman < 0.0, "reference must descend");
    const auto ambient = evaluate(ctx, m, t, CpuArmijoChord::Stored);
    require(ambient.error.empty() && !ambient.accepted &&
                !ambient.direct.unit_sphere_frozen_q &&
                ambient.direct.delta_joules > 0.0 && ambient.rhs > 0.0,
            "ambient model must reproduce the normal roundoff sign reversal");

    // A diagonal linear demag field H_y=-k*y supplies an independently
    // known quadratic remainder. Test both a true decrease and an overshoot.
    for (double stiffness : {0.0, 1.e6, 4.e7}) {
        ctx.demag.enabled = stiffness != 0.0;
        ctx.demag.h_xyz[j + 1] = -stiffness * y;
        const double quadratic = 0.5 * weight * stiffness * y * y;
        const double expected = zeeman + quadratic;
        const auto result = evaluate(ctx, m, t, CpuArmijoChord::UnitSphere);
        require(result.error.empty(), result.error.c_str());
        const double model = result.rhs / relaxation::kArmijoCoefficient;
        const double tolerance = 5.e-12 * std::abs(zeeman);
        require(std::abs(model - zeeman) <= tolerance &&
                    std::abs(result.direct.delta_joules - expected) <= tolerance &&
                    std::abs((result.direct.delta_joules - model) - quadratic) <= tolerance,
                "paired correction lost the sphere curvature or the quadratic remainder");
        require(result.accepted == (expected < 0.0), "wrong strict Armijo decision");
        const auto &e = result.direct;
        const double raw = ambient.direct.delta_joules + quadratic;
        require(e.unit_sphere_frozen_q && e.constraint_correction_joules < 0.0 &&
                    std::abs(e.ambient_delta_joules - raw) <= e.roundoff_bound_joules &&
                    std::abs((e.ambient_delta_joules + e.constraint_correction_joules) -
                             e.delta_joules) <= e.roundoff_bound_joules,
                "proof must retain ambient work and the signed constraint separately");
        if (result.accepted) {
            require(result.published.delta_joules == result.direct.delta_joules &&
                        result.published.unit_sphere_frozen_q &&
                        result.published.ambient_delta_joules == e.ambient_delta_joules &&
                        result.published.constraint_correction_joules == e.constraint_correction_joules &&
                        result.published.roundoff_bound_joules > 0.0 &&
                        result.published.delta_joules + result.published.roundoff_bound_joules <=
                            result.rhs && result.rhs < 0.0,
                    "accepted proof does not contain the paired quantities and bound");
        }
        std::printf("PG_BB_SPHERE P%u k=%.9g ambient_J=%.17g reference_J=%.17g "
                    "direct_J=%.17g model_J=%.17g accepted=%d\n",
                    controls == 4 ? 1u : 2u, stiffness, ambient.direct.delta_joules + quadratic,
                    expected, result.direct.delta_joules, model, static_cast<int>(result.accepted));
    }
    // The error of the field solves must cover both sides of the decision.
    // An otherwise accepted descent is refused once its bound exceeds the slack.
    // The zero solver tolerance of this fixture leaves no refinement to attempt.
    ctx.demag.enabled = true;
    ctx.demag.h_xyz[j + 1] = 0.0;
    const double chord_norm = std::hypot(t[j] - m[j], y);
    const double work_scale = kMu0 * ms * std::sqrt(volume / controls) * chord_norm;
    const double resolved = 0.1 * std::abs(zeeman) / work_scale;
    ctx.poisson_demag.last_residual_dual_norm = resolved;
    const auto covered = evaluate(ctx, m, t, CpuArmijoChord::UnitSphere, resolved);
    require(covered.error.empty() && covered.accepted &&
                covered.direct.poisson_error_bound_joules >= 0.1 * std::abs(zeeman) &&
                covered.direct.poisson_error_bound_joules <= 0.2 * std::abs(zeeman) &&
                covered.direct.roundoff_bound_joules >= covered.direct.poisson_error_bound_joules,
            "a small Poisson error must be charged without blocking a resolved descent");
    ctx.poisson_demag.last_residual_dual_norm = 40.0 * resolved;
    const auto uncovered = evaluate(ctx, m, t, CpuArmijoChord::UnitSphere, resolved);
    require(uncovered.error.empty() && !uncovered.accepted && uncovered.rhs < 0.0,
            "a trial field error above the energy decrease must prevent acceptance");
    ctx.poisson_demag.last_residual_dual_norm = resolved;
    const auto unsigned_slope = evaluate(ctx, m, t, CpuArmijoChord::UnitSphere, 40.0 * resolved);
    require(unsigned_slope.error.empty() && !unsigned_slope.accepted && unsigned_slope.rhs == 0.0,
            "a base field error above the slope must leave its sign unresolved");
    ctx.poisson_demag.last_residual_dual_norm = std::numeric_limits<double>::quiet_NaN();
    const auto missing = evaluate(ctx, m, t, CpuArmijoChord::UnitSphere, resolved);
    require(!missing.accepted && !missing.error.empty(),
            "a missing Poisson error norm must not pass as zero error");
    ctx.poisson_demag.last_residual_dual_norm = 0.0;
    ctx.demag.enabled = false;
    ctx.demag.h_xyz[j + 1] = 0.0;
    auto reverse = t;
    reverse[j + 1] = -y;
    auto short_base = m;
    short_base[j] = std::nextafter(1.0, 0.0);
    const auto uphill = evaluate(ctx, short_base, reverse, CpuArmijoChord::UnitSphere);
    require(uphill.error.empty() && !uphill.accepted &&
                uphill.rhs > 0.0 && uphill.direct.delta_joules > 0.0,
            "a rounded increase in radius fabricated descent");
    require(!evaluate(ctx, m, m, CpuArmijoChord::UnitSphere).accepted,
            "an unchanged trial was accepted");
    auto radial = m;
    radial[j] = 1.0;
    const auto same_direction = evaluate(ctx, m, radial, CpuArmijoChord::UnitSphere);
    require(!same_direction.accepted && same_direction.error.empty() && same_direction.rhs == 0.0,
            "a radial ulp alone cannot prove descent or trigger a positive-chord restart");
    // The P1 uploader can retain a vector with norm 1+8 eps. A slightly
    // larger synthetic defect distinguishes the two squared-norm budgets.
    auto edge_of_budget = m;
    edge_of_budget[j] = 1.0 + 9.0 * std::numeric_limits<double>::epsilon();
    const auto loose_base = evaluate(ctx, edge_of_budget, t, CpuArmijoChord::UnitSphere);
    const auto loose_trial = evaluate(ctx, t, edge_of_budget, CpuArmijoChord::UnitSphere);
    require(loose_base.error.empty() && loose_base.accepted &&
                !loose_trial.accepted && loose_trial.error.find("unit-sphere") != std::string::npos,
            "moving trial and accepted base require distinct norm budgets");
    auto invalid = t;
    invalid[j] += 1.e-10;
    for (const auto &bad : {evaluate(ctx, m, invalid, CpuArmijoChord::UnitSphere),
                            evaluate(ctx, invalid, t, CpuArmijoChord::UnitSphere)}) {
        require(!bad.accepted && bad.error.find("unit-sphere") != std::string::npos,
                "off-sphere input reached the geometric acceptance test");
    }

    // Test cancellation across two large in-plane field components at 45 degrees.
    const double axis = std::sqrt(0.5);
    m[j] = m[j + 1] = std::nextafter(axis, 2.0);
    ctx.zeeman.h_ext_xyz[j] = (parallel - transverse) * axis;
    ctx.zeeman.h_ext_xyz[j + 1] = (parallel + transverse) * axis;
    direction[j] = -axis * transverse;
    direction[j + 1] = axis * transverse;
    const auto rotated = relaxation::retracted_step(ctx, m, direction, 1.e-7, true);
    const auto paired = evaluate(ctx, m, rotated, CpuArmijoChord::UnitSphere);
    const double u = (rotated[j] + rotated[j + 1]) * axis;
    const double v = (rotated[j + 1] - rotated[j]) * axis;
    const double radius = std::hypot(u, v);
    const double hu = (ctx.zeeman.h_ext_xyz[j] + ctx.zeeman.h_ext_xyz[j + 1]) * axis;
    const double hv = (ctx.zeeman.h_ext_xyz[j + 1] - ctx.zeeman.h_ext_xyz[j]) * axis;
    const double reference = weight * (hu * v * v / (radius * (radius + u)) - hv * v / radius);
    require(paired.accepted && paired.error.empty() && reference < 0.0 &&
                std::abs(paired.direct.delta_joules - reference) <= paired.direct.roundoff_bound_joules &&
                std::abs(paired.rhs / relaxation::kArmijoCoefficient - reference) <=
                    paired.direct.roundoff_bound_joules,
            "in-plane normalized energy lies outside the paired roundoff estimate");
    // All reductions must be insensitive to adding inactive coefficients.
    auto t_padded = rotated;
    ctx.mesh.n_nodes += 4096u;
    const auto padded_n = ctx.mesh.magnetization_dof_count();
    ctx.mesh.magnetic_node_mask.resize(padded_n, 0u);
    ctx.integration_weights.mfem_lumped_mass.resize(padded_n, 0.0);
    ctx.material_fields.Ms_field.resize(padded_n, 0.0);
    m.resize(3u * padded_n, 0.0);
    t_padded.resize(m.size(), 0.0);
    ctx.zeeman.h_ext_xyz.resize(m.size(), 0.0);
    ctx.demag.h_xyz.resize(m.size(), 0.0);
    const auto padded = evaluate(ctx, m, t_padded, cpu_minimizer_chord(ctx, m).geometry);
    require(padded.error.empty() && padded.accepted &&
                padded.direct.delta_joules == paired.direct.delta_joules &&
                padded.direct.roundoff_bound_joules == paired.direct.roundoff_bound_joules &&
                padded.rhs == paired.rhs, "air changed an active arithmetic decision");
}

void check_reduction_and_exchange()
{
    relaxation::CompensatedIncrement sum;
    sum.add(1.0);
    sum.add(0x1p-70);
    sum.add(-1.0);
    require(sum.value() == 0x1p-70 && sum.roundoff() == 0.0,
            "the trailing register lost a resolvable term");
    sum.add(1.0);
    sum.add(0x1p-150);
    require(sum.roundoff() >= 0x1p-70, "final conversion error is missing");
    sum.add(-1.0);
    require(sum.roundoff() >= 0x1p-150, "discarded low residual is missing");

    mfem::Mesh mesh(3, 4, 1, 0, 3);
    const double vertices[][3] = {{0., 0., 0.}, {1., 0., 0.}, {0., 1., 0.}, {0., 0., 1.}};
    for (const auto &vertex : vertices) {
        mesh.AddVertex(vertex);
    }
    const int tet[] = {0, 1, 2, 3};
    mesh.AddTet(tet, 1);
    mesh.FinalizeTopology();
    mesh.Finalize(false, true);
    mfem::H1_FECollection collection(1, 3);
    mfem::FiniteElementSpace space(&mesh, &collection);
    mfem::ConstantCoefficient stiffness(1.3e-11);
    mfem::BilinearForm form(&space);
    form.AddDomainIntegrator(new mfem::DiffusionIntegrator(stiffness));
    form.Assemble();
    form.Finalize();
    Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.exchange.enabled = true;
    ctx.mfem_context.ready = true;
    ctx.exchange.mfem.exchange_form = &form;
    std::vector<double> base(12, 0.0), trial(12, 0.0);
    for (unsigned i = 0; i < 12; i += 3) {
        base[i] = 1.0;
        trial[i] = std::nextafter(1.0, 2.0);
    }
    // Both endpoints are constant. The exact FEM energy change vanishes.
    // The absolute products inside the row do not vanish, even when
    // a floating-point matrix product cancels exactly.
    std::string error;
    const auto diff = exchange_energy_difference(ctx, base, trial, false, error, true);
    require(error.empty() && diff.roundoff_bound_joules > 0.0 &&
                std::abs(diff.delta_joules) <= diff.roundoff_bound_joules,
            "the K(m+t) row error must survive cancellation");
}

} // namespace

int main()
{
    try {
        check_reduction_and_exchange();
        check_residual_norm();
        check_layout(4);
        check_layout(10);
        std::puts("PASS: fem_pgbb_sphere_chord_contract");
        return 0;
    } catch (const std::exception &error) {
        std::fprintf(stderr, "FAIL: fem_pgbb_sphere_chord_contract %s\n", error.what());
        return 1;
    }
}
