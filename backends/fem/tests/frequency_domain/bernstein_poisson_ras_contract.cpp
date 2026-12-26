#include "cpu/frequency_domain/operators/bernstein_poisson_ras.hpp"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace {
namespace fd = fullmag::fem::frequency_domain;
using Status = fd::FrequencyDomainStatus;
using Complex = std::complex<double>;
using Index = std::uint32_t;

void check(bool value, const char *why)
{
    if (!value) {
        std::fprintf(stderr, "FAIL: %s\n", why);
        std::exit(1);
    }
}

// Four sites in x order 2,0,3,1, coupled only to their immediate neighbors.
// The even component sees an additional diagonal +1 after eliminating phi.
// For an all-ones input its equation on each patch is tridiag(-1,3,-1).
// The three local unknowns are (4,5,4)/7. Endpoint values in the other
// patch's halo MUST NOT be added or copied over the two central values.
void verify_restricted_correction()
{
    fd::BernsteinPoissonBlocks b;
    b.positions = {{{1,0,0}},{{3,0,0}},{{0,0,0}},{{2,0,0}}};
    b.mag_ptr = b.phi_ptr = {0,3,5,7,10};
    b.mag_neighbors = b.phi_neighbors = {0,2,3, 1,3, 0,2, 0,1,3};
    b.q_vertices.resize(4);
    fd::MixedRowMatrix matrix;
    matrix.offsets.push_back(0);
    for (Index row = 0; row < 12; ++row) {
        for (Index col = 0; col < 12; ++col) {
            Complex z{};
            if (row == col) z = row >= 8 ? -1. : (row % 2 ? Complex(2.,1.) : 2.);
            else if (row < 8 && col < 8 && !(row%2) && !(col%2) &&
                     std::abs(b.positions[row/2][0]-b.positions[col/2][0]) == 1.) z = -1.;
            else if ((row >= 8 && col == 2*(row-8)) || (col >= 8 && row == 2*(col-8))) z = 1.;
            if (z == Complex{}) continue;
            matrix.columns.push_back(col);
            matrix.values.push_back(z);
        }
        matrix.offsets.push_back(matrix.columns.size());
    }

    char error[128]{};
    fd::BernsteinPoissonRas ras;
    std::vector<Complex> g(12), x(12);
    constexpr std::uint64_t budget = 128ull << 20;
    bool stop = false;
    const auto cancel = [](void *p) { return *static_cast<bool *>(p); };
    const auto prepare = [&](std::uint64_t memory) {
        return ras.prepare(matrix,b,2,memory,cancel,&stop,error);
    };
    check(prepare(50) == Status::validation_error, "tiny RAS budget must fail");
    check(ras.apply(g,x,error) == Status::validation_error, "no partial factors");
    stop = true;
    check(prepare(budget) == Status::interrupted,"interrupted preparation");
    stop = false;
    const auto status = prepare(budget);
    if (!fd::BernsteinPoissonRas::available()) {
        check(status == Status::validation_error && std::strstr(error,"oneMKL"),"missing MKL must be explicit");
        return;
    }
    check(status == Status::ok,error);
    const auto stats = ras.stats();
    check(stats.parts == 2 && stats.max_dofs == 10 && stats.workspace_bytes > 0 &&
          stats.workspace_bytes < budget, "invalid RAS accounting");
    for (auto v : {Complex(1.,0.),Complex(-.1,.7),Complex{},Complex(1.,0.)}) {
        for (Index i = 0; i < 8; ++i) g[i] = v;
        check(ras.apply(g,x,error) == Status::ok,error);
        for (Index i = 0; i < 4; ++i) {
            const double factor = i == 0 || i == 3 ? 5./7. : 4./7.;
            check(std::abs(x[2*i]-v*factor) < 1.e-12 &&
                  std::abs(x[2*i+1]-v/Complex(2.,1.)) < 1.e-12 && x[8+i] == Complex{},
                  "overlap, restriction, complex scaling or scalar sign");
        }
    }
    stop = true;
    check(ras.apply(g,x,error) == Status::interrupted, "interrupted back substitution");
    stop = false;
    b.mag_neighbors[0] = 4;
    check(prepare(budget) == Status::validation_error && !ras.stats().parts &&
          ras.apply(g,x,error) == Status::validation_error, "stale RAS state after bad adjacency");
}
} // namespace

int main()
{
    verify_restricted_correction();
    std::puts(fullmag::fem::frequency_domain::BernsteinPoissonRas::available()
        ? "PASS: fem_bernstein_poisson_ras_contract"
        : "PASS: verified RAS refusal without oneMKL");
}
