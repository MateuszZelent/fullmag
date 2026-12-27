#include "cpu/frequency_domain/operators/bernstein_poisson_fp32.hpp"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <utility>

namespace {
namespace fd = fullmag::fem::frequency_domain;
using Status = fd::FrequencyDomainStatus;
using Complex = std::complex<double>;
using Vector = std::vector<Complex>;
using Matrix = fd::MixedRowMatrix;
using Factor = fd::BernsteinPoissonFp32;
constexpr std::uint64_t budget = 256ull << 20;

void check(bool ok, const char *why)
{
    if (!ok) {
        std::fprintf(stderr,"FAIL: %s\n",why);
        std::exit(1);
    }
}

struct Stop {
    int polls = 0;
    int at = 0;
};

bool cancel(void *data)
{
    auto &stop = *static_cast<Stop *>(data);
    return stop.at > 0 && ++stop.polls >= stop.at;
}

void verify_mixed_inverse()
{
    // A = S B S with an indefinite potential block and two genuinely
    // nonsymmetric magnetic rows. The third equation gives phi=(u+v/2)/2.
    const double s[] = {1.e-70, 1.e75, 1.e-24};
    Matrix a{{0,3,6,9},{0,1,2,0,1,2,0,1,2},
             {{2.,1.},{-.5,.25},1., {.75,.5},{3.,-.5},.5, 1.,.5,-2.}};
    for (unsigned i = 0; i < 9; ++i) a.values[i] *= s[i/3]*s[i%3];
    const Vector expected{{.75,-.5},{-.25,.125},{.3125,-.21875}};
    const Vector load{{2.40625,-.59375},{.28125,.390625},0.};
    Factor op;
    Stop stop;
    char error[128]{};
    Vector g(3), x(3), first;
    const auto prepare = [&](std::uint64_t limit) {
        return op.prepare(a,limit,cancel,&stop,error);
    };
    check(op.apply(g,x,error) == Status::validation_error,"unprepared FP32 solve");
    stop.at = 1;
    check(prepare(budget) == Status::interrupted,"cancel before analysis");
    stop = {};
    if (!Factor::available()) {
        check(prepare(budget) == Status::validation_error && std::strstr(error,"oneMKL"),
              "missing oneMKL must be explicit");
        return;
    }
    check(prepare(1) == Status::validation_error,"tiny FP32 budget");
    check(prepare(budget) == Status::ok,error);
    const auto initial = op.stats();
    check(initial.dofs == 3 && initial.factor_count == 1 && !initial.apply_count &&
          initial.factor_bytes > 0 && initial.workspace_bytes > initial.factor_bytes &&
          initial.peak_estimate_bytes >= initial.workspace_bytes &&
          initial.peak_estimate_bytes <= budget,"invalid FP32 workspace estimates");

    std::uint64_t count = 0;
    for (double strength : {1., 1.e-185, -1.e180, 0., 1.}) {
        for (unsigned i = 0; i < 3; ++i) g[i] = strength*s[i]*load[i];
        check(op.apply(g,x,error) == Status::ok,error);
        const auto now = op.stats();
        check(now.factor_count == 1 && now.apply_count == ++count &&
              now.workspace_bytes == initial.workspace_bytes &&
              now.peak_estimate_bytes == initial.peak_estimate_bytes,"unexpected FP32 refactor");
        for (unsigned i = 0; i < 3; ++i) {
            if (strength == 0.) check(x[i] == Complex{},"stale FP32 zero solve");
            else check(std::abs(x[i]*s[i]/strength-expected[i]) < 2.e-6,
                       "incorrect RF sign, complex normalisation or potential");
        }
        if (first.empty()) first = x;
        else if (strength == 1.) check(first == x,"repeated RHS changed the FP32 correction");
    }
    stop = {0,1};
    check(op.apply(g,x,error) == Status::interrupted,"cancel before FP32 application");
    stop = {0,3}; // Before scaling, before phase 33, then after phase 33.
    check(op.apply(g,x,error) == Status::interrupted && op.stats().apply_count == count,
          "cancellation after substitution must not accept a correction");
    stop = {};
    check(op.apply(g,x,error) == Status::ok && x == first,"stale FP32 solve after cancellation");
    ++count;
    check(op.apply(g,g,error) == Status::validation_error,"aliased FP32 buffers");
    Vector wrong(2);
    check(op.apply(g,wrong,error) == Status::validation_error,"wrong FP32 output extent");
    g[1] = {0.,std::numeric_limits<double>::quiet_NaN()};
    check(op.apply(g,x,error) == Status::validation_error && op.stats().apply_count == count,
          "invalid or interrupted applications must not be counted");

    // Storage for our CSR and vectors fits. Analysis must refuse to start
    // phase 22 without the additional numerical factor storage.
    check(prepare(initial.workspace_bytes-initial.factor_bytes) == Status::validation_error &&
          std::strstr(error,"analysis") && !op.stats().factor_count,
          "symbolic memory limit did not invalidate the old generation");
    check(op.apply(g,x,error) == Status::validation_error,"stale factor after failed prepare");
    stop = {0,4}; // After phase 11, before numerical factorization.
    check(prepare(budget) == Status::interrupted && !op.stats().factor_count,
          "cancel during FP32 preparation");
    stop = {};
    check(prepare(budget) == Status::ok && op.stats().factor_count == 1 &&
          !op.stats().apply_count,"clean restart after cancellation");
}

void verify_precision_and_refusals()
{
    if (!Factor::available()) return;
    Factor op;
    char error[128]{};
    const auto prepare = [&](Matrix a) {
        return op.prepare(std::move(a),budget,nullptr,nullptr,error);
    };
    check(prepare({{0,1,2},{0,1},{1.,-1.}}) == Status::ok,error);
    Vector g{1.,.1}, x(2);
    check(op.apply(g,x,error) == Status::ok,error);
    check(x[0] == Complex(1.) && x[1] == Complex(-static_cast<double>(.1f)),
          "RHS and triangular solve must use complex FP32");
    // Invertible in FP64 but exactly singular after D A D is rounded to
    // FP32. An implicit double factorization would accept this input.
    check(prepare({{0,2,4},{0,1,0,1},{1.,1.,1.,1.+0x1p-28}}) != Status::ok &&
          !op.stats().factor_count,"singular FP32 matrix or precision fallback");

    check(prepare({{0,1,2},{0,1},{1.e-300,-1.}}) == Status::ok,error);
    g = {1.e100,0.};
    check(op.apply(g,x,error) == Status::operator_error && !op.stats().apply_count,
          "FP64 overflow while undoing the RHS scale must reject the correction");

    const double inf = std::numeric_limits<double>::infinity();
    for (const auto &bad : std::vector<Matrix>{
            {}, {{0,1},{0},{0.}}, {{0,1},{1},{1.}},
            {{0,3,2},{0,1},{1.,2.}}, {{0,1,2},{1,0},{1.,1.}},
            {{0,2,3},{0,0,1},{1.,1.,1.}}, {{0,1},{0},{{1.,inf}}},
            {{0,2,3},{0,1,1},{1.,1.e100,1.}}}) {
        check(prepare(bad) == Status::validation_error && error[0] && !op.stats().dofs,
              "invalid CSR, diagonal or scaled FP32 entry");
    }
}
} // namespace

int main()
{
    verify_mixed_inverse();
    verify_precision_and_refusals();
    std::puts(Factor::available() ? "PASS: fem_bernstein_poisson_fp32_contract"
                                  : "PASS: verified FP32 refusal without oneMKL");
}
