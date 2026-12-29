#include "cpu/frequency_domain/operators/bernstein_mixed_cycle.hpp"

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <utility>
#include <vector>

namespace {

using namespace fullmag::fem::frequency_domain;
using Status = FrequencyDomainStatus;
using Z = std::complex<double>;
using Vec = std::vector<Z>;
using Groups = std::vector<std::vector<std::uint32_t>>;
constexpr std::uint64_t budget = 1u << 20;

void check(bool pass, const char *why)
{
    if (!pass) {
        std::fprintf(stderr, "FAIL: %s\n", why);
        std::exit(EXIT_FAILURE);
    }
}

MixedRowMatrix sparse(const std::vector<Vec> &rows)
{
    MixedRowMatrix a;
    a.offsets.push_back(0);
    for (const auto &row : rows) {
        for (std::size_t k = 0; k < row.size(); ++k) {
            if (row[k] == Z{}) continue;
            a.columns.push_back(static_cast<std::uint32_t>(k));
            a.values.push_back(row[k]);
        }
        a.offsets.push_back(a.columns.size());
    }
    return a;
}

double relative_error(const Vec &a, const Vec &b)
{
    double d = 0., scale = 0.;
    for (std::size_t i = 0; i < a.size(); ++i) {
        d += std::norm(a[i]-b[i]);
        scale += std::norm(b[i]);
    }
    return std::sqrt(d/scale);
}

void reference_cycle()
{
    // Four spin coordinates, two attached potentials and one scalar potential.
    // The overlap is ordered, the first pivot must move, and lift has a zero
    // row. The complex lift distinguishes a transpose from an adjoint.
    const auto m = sparse({
        {.5, Z(.2,-.2), -.15, 0, .6, .08, 0},
        {Z(.2,.3), Z(3,.1), .2, -.25, -.1, .2, .08},
        {-.15, .2, Z(2,-.2), Z(.1,-.4), 0, .5, -.11},
        {0, -.25, Z(.1,.3), Z(2.8,.15), .3, -.35, 0},
        {.6, -.1, 0, .3, -1.35, .1, .3},
        {.08, .2, .5, -.35, .1, -2.25, .45},
        {0, .08, -.11, 0, .3, .45, -1.1},
    });
    const auto p = sparse({
        {1,0,0,0}, {0,1,0,0}, {.4,Z(0,.15),0,0}, {Z(0,-.1),.6,0,0},
        {0,0,1,0}, {0,0,.2,1}, {0,0,0,0},
    });
    const Groups fine{{0,4,1},{1,2,5,3},{6}}, coarse{{2,0,1},{3}};
    const Vec b{{1,.1},{0,-.2},{.3,.2},{1.1,-.6},{0,.7},{-.9,.3},{.15,-.1}};
    // NumPy, complex128. Each ordered update is
    // x[I] += solve(A[ix_(I,I)], (b-A@x)[I]). Start both levels at zero.
    // Forward fine, forward/back coarse (P.H M P, P.H (b-M x)),
    // prolongate and add, then backward fine.
    const Vec expected{
        {1.2170440435945535, .71080951422275118},
        {-.012073152298649008, -.28051327905578594},
        {.14001106250851342, .29296874315903226},
        {.3871377560116433, -.26332137004900652},
        {.71893164979285917, -.25611877185576071},
        {.49547417467714494, -.051251964657961974},
        {.24478413854185163, -.05391923654669329},
    };
    BernsteinMixedCycle cycle;
    char error[128]{};
    Vec x(b.size()), y(b.size()), z(b.size()), tmp(b.size());
    check(cycle.apply(b,x,error) == Status::validation_error, "apply before prepare");
    check(cycle.prepare(m,p,fine,coarse,budget,error) == Status::ok, error);
    const auto resident = cycle.workspace_bytes();
    check(resident >= (m.values.size()+p.values.size())*sizeof(Z) && resident < budget,
          "resident matrix accounting");
    check(cycle.apply(b,x,error) == Status::ok, error);
    check(relative_error(x,expected) < 2.e-13, "mixed cycle disagrees with dense oracle");
    check(cycle.apply(expected,y,error) == Status::ok, error);
    const Z alpha(-.7,.3), beta(1.5,-.2);
    for (std::size_t i = 0; i < b.size(); ++i) tmp[i] = alpha*b[i]+beta*expected[i];
    check(cycle.apply(tmp,z,error) == Status::ok, error);
    for (std::size_t i = 0; i < b.size(); ++i) tmp[i] = alpha*x[i]+beta*y[i];
    check(relative_error(z,tmp) < 1.e-12, "not complex-linear");
    for (std::size_t i = 0; i < b.size(); ++i) tmp[i] = Z(0,1)*b[i];
    check(cycle.apply(tmp,z,error) == Status::ok, error);
    for (std::size_t i = 0; i < b.size(); ++i) tmp[i] = Z(0,1)*x[i];
    check(relative_error(z,tmp) < 1.e-12, "phase not preserved");
    std::fill(tmp.begin(),tmp.end(),Z{});
    check(cycle.apply(tmp,z,error) == Status::ok && z == tmp, "zero RHS");
    check(cycle.apply(b,z,error) == Status::ok && z == x && cycle.workspace_bytes() == resident,
          "state leaked across repeated applications");
    check(cycle.apply(z,z,error) == Status::validation_error, "aliased arguments");
    check(cycle.apply(Vec{},z,error) == Status::validation_error, "short input");
    tmp.pop_back();
    check(cycle.apply(b,tmp,error) == Status::validation_error, "short output");
    tmp = b;
    tmp[0] = Z(0,std::numeric_limits<double>::quiet_NaN());
    check(cycle.apply(tmp,z,error) != Status::ok, "nonfinite RHS");
    check(cycle.apply(b,z,error) == Status::ok && z == x, "failed input polluted state");
    check(cycle.prepare(m,p,fine,coarse,resident-1,error) != Status::ok && error[0],
          "aggregate budget insufficient");
    check(cycle.workspace_bytes() == 0 && cycle.apply(b,z,error) != Status::ok,
          "failed setup retained old factors");
    check(cycle.prepare(m,p,fine,coarse,8,nullptr) != Status::ok, "tiny byte limit");
    auto tiny = m;
    tmp = b;
    for (auto &v : tiny.values) v *= 1.e-18;
    for (auto &v : tmp) v *= 1.e-18;
    check(cycle.prepare(std::move(tiny),p,fine,coarse,budget,error) == Status::ok, error);
    check(cycle.apply(tmp,x,error) == Status::ok && relative_error(x,expected) < 2.e-13,
          "uniform SI scaling changed the correction");
    auto oversized = m;
    oversized.values.reserve(8192);
    check(cycle.prepare(std::move(oversized),p,fine,coarse,65536,error) != Status::ok,
          "input capacity ignored");
}

void invalid_operators()
{
    BernsteinMixedCycle cycle;
    char error[128]{};
    const auto a = sparse({{1.,0.},{0.,-1.}});
    const auto p = sparse({{1.},{.5}});
    const Groups fg{{0,1}}, cg{{0}};
    const auto rejected = [&](const MixedRowMatrix &f, const MixedRowMatrix &lift,
                              const Groups &fs, const Groups &cs) {
        error[0] = '\0';
        return cycle.prepare(f,lift,fs,cs,budget,error) != Status::ok && error[0]
            && !cycle.workspace_bytes();
    };
    auto bad = a;
    bad.offsets[1] = 3;
    check(rejected(bad,p,fg,cg), "malformed CSR");
    bad = a;
    bad.columns.pop_back();
    check(rejected(bad,p,fg,cg), "unequal CSR arrays");
    bad = a;
    bad.columns[1] = 2;
    check(rejected(bad,p,fg,cg), "column outside matrix");
    bad = sparse({{1.,1.},{0.,1.}});
    bad.columns[1] = 0;
    check(rejected(bad,p,fg,cg), "duplicate column");
    bad.columns[0] = 1;
    check(rejected(bad,p,fg,cg), "unordered columns");
    bad = p;
    bad.values[0] = std::numeric_limits<double>::infinity();
    check(rejected(a,bad,fg,cg), "infinite lift");
    bad = a;
    bad.values[0] = std::numeric_limits<double>::quiet_NaN();
    check(rejected(bad,p,fg,cg), "NaN fine entry");
    bad = p;
    bad.columns[0] = std::numeric_limits<std::uint32_t>::max();
    check(rejected(a,bad,fg,cg), "coarse dimension overflow");
    check(rejected(a,sparse({{1.}}),fg,cg), "lift height mismatch");
    check(rejected(a,sparse({{0.,1.},{0.,.5}}),fg,{{0,1}}), "missing coarse column");
    check(rejected(a,p,{{0}},cg), "uncovered fine row");
    check(rejected(a,p,fg,{}), "empty coarse partition");
    check(rejected(a,p,{{0,1},{}},cg), "empty fine block");
    check(rejected(a,p,{{0,1,0}},cg), "duplicate in fine block");
    check(rejected(a,p,fg,{{0,1}}), "invalid coarse index");
    check(rejected(sparse({{1.,1.},{1.,1.}}),p,fg,cg), "singular fine block");
    check(rejected(sparse({{1.,0.},{0.,1.e-18}}),p,fg,cg), "tiny scaled pivot");
    check(rejected(a,sparse({{1.},{1.}}),fg,cg), "singular Galerkin block");
    check(rejected(a,sparse({{1.e300},{1.}}),fg,cg), "Galerkin overflow");
    check(cycle.prepare(a,p,fg,cg,budget,error) == Status::ok, error);
    const Vec rhs{{1.,2.},{-.3,.5}};
    Vec sol(2);
    check(cycle.apply(rhs,sol,error) == Status::ok && sol[0] == rhs[0] && sol[1] == -rhs[1],
          "one complete block should be exact");
}

void block_limits()
{
    BernsteinMixedCycle cycle;
    char error[128]{};
    for (std::uint32_t n : {192u,193u}) {
        MixedRowMatrix m, p;
        m.offsets.push_back(0);
        p.offsets.push_back(0);
        Groups g(1);
        for (std::uint32_t i = 0; i < n; ++i) {
            g[0].push_back(i);
            m.columns.push_back(i);
            p.columns.push_back(0);
            m.values.emplace_back(1.);
            p.values.emplace_back(1.);
            m.offsets.push_back(i+1);
            p.offsets.push_back(i+1);
        }
        const auto status = cycle.prepare(std::move(m),std::move(p),std::move(g),{{0}},budget,error);
        if (n == 192) {
            check(status == Status::ok, error);
            const Vec b(n,Z(.75,-.5));
            Vec x(n);
            check(cycle.apply(b,x,error) == Status::ok && x == b, "largest supported local block");
        } else {
            check(status == Status::validation_error && !cycle.workspace_bytes(), "oversized block");
        }
    }
}

} // namespace

int main()
{
    reference_cycle();
    invalid_operators();
    block_limits();
    std::puts("PASS: fem_bernstein_mixed_cycle_contract");
    return EXIT_SUCCESS;
}
