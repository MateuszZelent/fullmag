#include "cpu/lagrange_p2/lagrange_p2.hpp"
#include "cpu/lagrange_p2/operators.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <vector>

namespace {
namespace p2 = fullmag::fem::lagrange_p2;
using Status = fullmag::fem::frequency_domain::FrequencyDomainStatus;

void check(bool pass, const char *why)
{
    if (!pass) {
        std::fprintf(stderr, "FAIL: %s\n", why);
        std::exit(1);
    }
}

// One magnetic cube in a 3x3x3 air box. Each cube is divided into six tets.
// Displacing the common midpoint of the central body diagonal makes the
// internal elements genuinely quadratic without changing the magnetic volume.
struct Fixture {
    std::array<double, 3 * 343> xyz{}, start{};
    std::array<std::uint8_t, 343> boundary{};
    std::vector<std::uint32_t> cells;
    std::vector<std::uint8_t> magnetic;

    Fixture()
    {
        for (int i = 0; i != 343; ++i) {
            const int pos[] = {i / 49, i / 7 % 7, i % 7};
            bool ni = true;
            for (int j = 0; j != 3; ++j) {
                xyz[3*i+j] = pos[j] * 3.e-9;
                if (pos[j] == 0 || pos[j] == 6) boundary[i] = 1;
                if (pos[j] < 2 || pos[j] > 4) ni = false;
            }
            if (ni) start[3*i] = start[3*i+1] = std::sqrt(.5);
        }
        xyz[3*171] += .2e-9;
        xyz[3*171+1] -= .1e-9;
        xyz[3*171+2] += .17e-9;
        constexpr int stride[] = {98,14,2};
        for (int x = 0; x < 3; ++x) {
            for (int y = 0; y < 3; ++y) {
                for (int z = 0; z < 3; ++z) {
                    const int base = x*98 + y*14 + z*2;
                    std::array<int, 3> perm{0,1,2};
                    do {
                        const int a = base + stride[perm[0]];
                        int v[] = {base, a, a + stride[perm[1]], base + 114};
                        if ((perm[0] + 1) % 3 != perm[1]) std::swap(v[1], v[2]);
                        for (auto vertex : v) cells.push_back(vertex);
                        for (int i = 0; i < 4; ++i) {
                            for (int j = i+1; j < 4; ++j) cells.push_back((v[i]+v[j])/2);
                        }
                        magnetic.push_back(x == 1 && y == 1 && z == 1);
                    } while (std::next_permutation(perm.begin(), perm.end()));
                }
            }
        }
    }

    p2::Input input() const
    {
        p2::Input a{};
        a.nodes = 343;
        a.cells = magnetic.size();
        a.xyz_m = xyz.data();
        a.tet10 = cells.data();
        a.magnetic_cell = magnetic.data();
        a.dirichlet = boundary.data();
        a.m = start.data();
        a.ms = 4.e5;
        a.exchange = 8.e-12;
        a.gamma_b = 193.6e9;
        a.alpha = .008;
        const double b = .7734693876390623*std::sqrt(.5);
        a.bias_t = {b, b, 0.};
        a.drive_t = {0., 0., 1.e-3};
        a.torque_tolerance_apm = .001;
        a.rf_rtol = 1.e-10;
        a.max_steps = 16;
        a.max_refinements = 10;
        a.budget_bytes = 256ull << 20;
        return a;
    }
};

#include "operator_contract.hpp"

void test()
{
    Fixture f;
    auto a = f.input();
    p2::Output eq, rf;
    char error[128]{};
    auto bad = a;
    bad.cancel = [](void *) { return true; };
    check(p2::solve(bad, rf, error) == Status::interrupted, "initial cancellation");

    const auto status = p2::solve(a, eq, error);
    if (!p2::available()) {
        check(status == Status::unavailable && error[0], "no silent solver fallback");
        return;
    }
    check(status == Status::ok, error);
    oracle::operators();
    check(eq.steps > 0 && eq.steps <= a.max_steps && eq.torque_apm <= .001, "equilibrium");
    check(eq.initial_torque_apm > 1.e5 && eq.initial_static_residual > eq.static_residual,
          "projected torque decreases from nonuniform initial field");
    check(eq.mass_iterations > 1 && eq.mass_residual <= 1.e-12, "projected mass inversion");
    check(std::abs(eq.initial_torque_apm/101001.03158596522 - 1.) < 1.e-8,
          "consistent projected mass torque");
    check(eq.active_nodes == 27 && eq.free_potential == 125 && eq.mixed_dofs == 179, "spaces");
    check(eq.m.size() == f.start.size() && eq.dm.empty(), "static field shape");
    check(std::abs(eq.volume_m3 / 216.e-27 - 1.) < 1.e-12, "curved volume");
    // Independent dense FP64 Schur complement. Eliminate 125 potential
    // unknowns, integrate the constraint at quadrature points, project the
    // Cartesian LLG operator onto 54 tangent unknowns and solve without
    // fitting amplitude, sign, global phase or normalization.
    check(std::abs(eq.energy_exchange_j/2.47869757e-24 - 1.) < 2.e-6, "exchange energy");
    check(std::abs(eq.energy_demag_j/5.54611689e-21 - 1.) < 2.e-7, "demag energy");
    check(std::abs(eq.energy_zeeman_j/(-6.68274004e-20) - 1.) < 2.e-7, "Zeeman energy");
    check(std::abs(eq.mean_m[2] - .0031688642204842) < 1.e-8, "volume mean");
    check(std::abs(eq.m[3*171+2] - .0042886557865895) < 1.e-8, "mid-edge Lagrange value");

    a.frequency_hz = 14.263e9;
    check(p2::solve(a, rf, error) != Status::ok, "reject unrelaxed RF input");
    check(rf.dm.empty() && rf.m.empty() && rf.torque_apm > .003 && std::strstr(error,"A/m"),
          "failed RF reports torque without publishing fields");
    a.m = eq.m.data();
    check(p2::solve(a, rf, error) == Status::ok, error);
    check(rf.rf_residual <= a.rf_rtol && rf.refinements > 0, "true mixed residual");
    check(rf.m == eq.m && rf.dm.size() == f.start.size(), "RF must preserve equilibrium");
    check(rf.factor_count > 0 && rf.factor_bytes > 0 &&
          rf.peak_estimate_bytes <= a.budget_bytes, "factor accounting");
    using C = std::complex<double>;
    check(std::abs(rf.dm[3*171+2]-C(.0020003125695146682,-.000020112677539637374)) < 2.e-10,
          "P2 interior response");
    check(std::abs(rf.dm[3*114]-C(-.000022200700638070189,-.00083882245328412359)) < 2.e-10,
          "P2 vertex response and phase");
    for (int i = 0; i < 343; ++i) {
        double norm = 0.;
        C projection{};
        for (int c = 0; c < 3; ++c) {
            const int j = 3*i+c;
            norm += eq.m[j]*eq.m[j];
            projection += eq.m[j]*rf.dm[j];
            if (f.start[3*i] == 0.) check(rf.dm[j] == C{}, "air response");
        }
        check(std::abs(norm - (f.start[3*i] == 0. ? 0. : 1.)) < 2.e-14, "nodal length");
        check(std::abs(projection) < 1.e-15, "nodal tangency");
    }

    std::printf("Lagrange P2 steps=%u initial_torque_Apm=%.12g torque_Apm=%.12g "
                "static_residual=%.12g mass_residual=%.12g poisson_residual=%.12g "
                "RF_residual=%.12g mean_dmz=(%.14g,%.14g)\n",
                eq.steps,eq.initial_torque_apm,eq.torque_apm,eq.static_residual,
                eq.mass_residual,eq.poisson_residual,rf.rf_residual,
                rf.mean_dm[2].real(),rf.mean_dm[2].imag());
    bad = a;
    bad.budget_bytes = 1;
    check(p2::solve(bad, rf, error) != Status::ok && rf.dm.empty(), "tiny workspace");
    bad = a;
    bad.rf_rtol = std::numeric_limits<double>::quiet_NaN();
    check(p2::solve(bad, rf, error) == Status::validation_error, "nonfinite tolerance");
    bad = a;
    f.cells[5] = f.cells[4];
    check(p2::solve(bad, rf, error) == Status::validation_error, "invalid Tet10");
}
} // namespace

int main()
{
    test();
    if (p2::available()) std::puts("PASS: fem_lagrange_p2_contract");
    return 0;
}
