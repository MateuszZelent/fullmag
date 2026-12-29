#include "cpu/frequency_domain/operators/bernstein_poisson_fp32.hpp"

#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
#include <mkl_pardiso.h>
#endif

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <limits>
#include <new>
#include <utility>

namespace fullmag::fem::frequency_domain {
namespace {
using Status = FrequencyDomainStatus;
using Size = std::uint64_t;
using Complex = std::complex<double>;

Status fail(char *error, const char *why, Status status = Status::validation_error) noexcept
{
    if (error) std::snprintf(error,128,"%s",why);
    return status;
}

#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
using Integer = long long int; // pardiso_64 uses this ABI even with the LP64 library.
using Single = std::complex<float>;
static_assert(sizeof(Integer) == 8 && sizeof(float) == 4 && sizeof(Single) == 8);
static_assert(std::numeric_limits<float>::is_iec559 && std::numeric_limits<float>::digits == 24);

bool charge(Size &left, Size count, Size bytes) noexcept
{
    if (count > left/bytes) return false;
    left -= count*bytes;
    return true;
}

bool finite(Complex z) noexcept
{
    return std::isfinite(z.real()) && std::isfinite(z.imag());
}

// Form 2^(-common) D_i x without first materializing the possibly
// unrepresentable D_i x or 2^(-common). The mantissa times D_i fits FP64.
float normalized(double x, double d, int common) noexcept
{
    int exponent = 0;
    const double m = std::frexp(x,&exponent);
    return static_cast<float>(std::ldexp(m*d,exponent-common));
}
#endif
} // namespace

struct BernsteinPoissonFp32::Impl {
    BernsteinFp32Stats stats;
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    void *handle[64]{};
    Integer iparm[64]{};
    Integer dimension = 0;
    std::unique_ptr<Integer[]> offsets, columns;
    std::unique_ptr<Single[]> matrix, rhs, solution;
    std::unique_ptr<double[]> scale;
    Cancel cancel = nullptr;
    void *user = nullptr;
    bool started = false;

    bool stopped() const { return cancel && cancel(user); }

    Integer invoke(Integer phase) noexcept
    {
        Integer maxfct = 1, mnum = 1, mtype = 13, nrhs = 1, msglvl = 0, unused = 0, code = 0;
        pardiso_64(handle,&maxfct,&mnum,&mtype,&phase,&dimension,
                   matrix.get(),offsets.get(),columns.get(),&unused,&nrhs,iparm,&msglvl,
                   rhs.get(),solution.get(),&code);
        return code;
    }

    ~Impl() { if (started) invoke(-1); }

    Status run(Integer phase, char *error)
    {
        if (stopped()) return fail(error,"FP32 PARDISO cancelled",Status::interrupted);
        started = true; // Also release partial analysis on errors and cancellation.
        const auto code = invoke(phase);
        if (stopped()) return fail(error,"FP32 PARDISO cancelled",Status::interrupted);
        if (code) {
            if (error) std::snprintf(error,128,"FP32 PARDISO phase %lld error %lld, fallback=none",phase,code);
            return Status::operator_error;
        }
        if (iparm[27] != 1 || iparm[59] != 0 || iparm[7] != 0 || (phase == 33 && iparm[6] != 0))
            return fail(error,"PARDISO violated in-core single-precision policy",Status::operator_error);
        if (phase == 22 && iparm[13] != 0)
            return fail(error,"FP32 PARDISO perturbed a pivot, fallback=none",Status::operator_error);
        return Status::ok;
    }

    Status convert(const MixedRowMatrix &a, char *error)
    {
        const auto n = stats.dofs;
        offsets[0] = 0;
        for (Size i = 0; i < n; ++i) {
            if (i && (i & 4095u) == 0 && stopped())
                return fail(error,"FP32 validation cancelled",Status::interrupted);
            const Size start = a.offsets[i], end = a.offsets[i+1];
            if (start >= end || end > a.values.size()) return fail(error,"Invalid FP32 CSR offsets");
            offsets[i+1] = static_cast<Integer>(end);
            double diagonal = 0.;
            for (Size k = start; k < end; ++k) {
                const Size j = a.columns[k];
                if (j >= n || (k > start && j <= a.columns[k-1]) || !finite(a.values[k]))
                    return fail(error,"Invalid FP32 CSR column order or nonfinite entry");
                columns[k] = static_cast<Integer>(j);
                if (i == j) diagonal = std::abs(a.values[k]);
            }
            if (!(diagonal > 0.) || !std::isfinite(diagonal))
                return fail(error,"FP32 correction needs a finite nonzero diagonal on every row");
            scale[i] = 1./std::sqrt(diagonal);
            if (!(scale[i] > 0.) || !std::isfinite(scale[i])) return fail(error,"Invalid FP32 diagonal scale");
        }
        for (Size i = 0; i < n; ++i) {
            if ((i & 4095u) == 0 && stopped())
                return fail(error,"FP32 conversion cancelled",Status::interrupted);
            for (Size k = a.offsets[i]; k < a.offsets[i+1]; ++k) {
                // Both multiplications use real, positive scales in FP64.
                // In particular the negative scalar block keeps its sign.
                const Complex value = scale[i]*a.values[k]*scale[a.columns[k]];
                if (!finite(value) || std::max(std::abs(value.real()),std::abs(value.imag())) >
                                      std::numeric_limits<float>::max())
                    return fail(error,"Scaled mixed entry exceeds FP32 range");
                matrix[k] = Single(static_cast<float>(value.real()),static_cast<float>(value.imag()));
            }
        }
        return Status::ok;
    }

    Status factor(Size owned, Size remaining, char *error)
    {
        // Explicit single precision from the first analysis. The handle
        // remembers this mode across phases 22 and 33. Never enable OOC.
        iparm[0] = 1;
        iparm[1] = 2;  // Sequential METIS.
        iparm[7] = 0;  // Outer GMRES computes the true FP64 residual.
        iparm[9] = 13;
        iparm[10] = 1;
        iparm[12] = 1;
        iparm[17] = -1;
        iparm[24] = 1; // Repeatable triangular solves.
        iparm[26] = 1;
        iparm[27] = 1;
        iparm[34] = 1;
        iparm[59] = 0;
        auto status = run(11,error);
        if (status != Status::ok) return status;
        // oneMKL reports KiB at analysis. Check the sum without narrowing,
        // signed overflow or converting an untrusted count to bytes first.
        if (iparm[14] < 0 || iparm[15] < 0 || iparm[16] < 0 || !(iparm[14] || iparm[15] || iparm[16]))
            return fail(error,"FP32 PARDISO analysis returned no valid memory estimate",Status::operator_error);
        const Size limit = remaining/1024;
        const Size analysis = static_cast<Size>(iparm[14]);
        const Size retained = static_cast<Size>(iparm[15]);
        // A nonempty factor smaller than the reporting unit still costs memory.
        const Size numeric = std::max<Size>(1,static_cast<Size>(iparm[16]));
        if (analysis > limit || retained > limit || numeric > limit-retained)
            return fail(error,"FP32 PARDISO analysis exceeds in-core budget before phase 22, fallback=none");
        stats.factor_bytes = numeric*1024;
        stats.workspace_bytes = owned+(retained+numeric)*1024;
        stats.peak_estimate_bytes = owned+std::max(analysis,retained+numeric)*1024;
        iparm[26] = 0;
        status = run(22,error);
        if (status == Status::ok) stats.factor_count = 1;
        return status;
    }

    Status solve(const std::vector<Complex> &g, std::vector<Complex> &out, char *error)
    {
        if (stopped()) return fail(error,"FP32 application cancelled",Status::interrupted);
        if (stats.apply_count == std::numeric_limits<Size>::max())
            return fail(error,"FP32 application count overflow",Status::operator_error);

        // A shared binary exponent keeps the largest real or imaginary
        // component of the scaled RHS between 1/4 and 1 before rounding.
        constexpr int zero = std::numeric_limits<int>::min();
        int common = zero;
        for (Size i = 0; i < stats.dofs; ++i) {
            if (!finite(g[i])) return fail(error,"Nonfinite FP32 correction RHS");
            const double m = std::max(std::abs(g[i].real()),std::abs(g[i].imag()));
            if (m == 0.) continue;
            common = std::max(common,std::ilogb(m)+std::ilogb(scale[i])+2);
        }
        if (common == zero) {
            std::fill(out.begin(),out.end(),Complex{});
        } else {
            for (Size i = 0; i < stats.dofs; ++i) {
                rhs[i] = Single(normalized(g[i].real(),scale[i],common),
                                normalized(g[i].imag(),scale[i],common));
            }
            const auto status = run(33,error);
            if (status != Status::ok) return status;
            for (Size i = 0; i < stats.dofs; ++i) {
                const double re = std::ldexp(scale[i]*solution[i].real(),common);
                const double im = std::ldexp(scale[i]*solution[i].imag(),common);
                if (!std::isfinite(re) || !std::isfinite(im))
                    return fail(error,"Nonfinite FP32 correction after rescaling",Status::operator_error);
                out[i] = {re,im};
            }
        }
        if (stopped()) return fail(error,"FP32 application cancelled",Status::interrupted);
        ++stats.apply_count;
        return Status::ok;
    }
#endif
};

BernsteinPoissonFp32::BernsteinPoissonFp32() noexcept = default;
BernsteinPoissonFp32::~BernsteinPoissonFp32() = default;

bool BernsteinPoissonFp32::available() noexcept
{
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    return true;
#else
    return false;
#endif
}

BernsteinFp32Stats BernsteinPoissonFp32::stats() const noexcept
{
    return impl_ ? impl_->stats : BernsteinFp32Stats{};
}

Status BernsteinPoissonFp32::prepare(MixedRowMatrix a, Size budget, Cancel cancel,
                                     void *user, char error[128]) noexcept
{
    impl_.reset();
    if (error) error[0] = '\0';
    try {
        if (cancel && cancel(user)) return fail(error,"FP32 setup cancelled",Status::interrupted);
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
        const Size nnz = a.values.size();
        if (a.offsets.size() < 2 || a.offsets.front() != 0 || a.offsets.back() != nnz ||
            nnz != a.columns.size() || nnz > static_cast<Size>(std::numeric_limits<Integer>::max()))
            return fail(error,"Invalid FP32 CSR extents");
        const Size n = a.offsets.size()-1;
        if (n > std::numeric_limits<std::uint32_t>::max() || n > nnz)
            return fail(error,"Invalid FP32 mixed dimension");
        auto left = budget;
        if (!charge(left,1,sizeof(Impl)) || !charge(left,n+1,sizeof(Integer)) ||
            !charge(left,nnz,sizeof(Integer)+sizeof(Single)) ||
            !charge(left,n,sizeof(double)+2*sizeof(Single)))
            return fail(error,"FP32 mixed workspace exceeds in-core budget, fallback=none");
        if (left < 1024) return fail(error,"No FP32 analysis budget for an in-core factor");
        auto next = std::make_unique<Impl>();
        next->cancel = cancel;
        next->user = user;
        next->dimension = static_cast<Integer>(n);
        next->stats.dofs = n;
        next->offsets = std::make_unique<Integer[]>(n+1);
        next->columns = std::make_unique<Integer[]>(nnz);
        next->matrix = std::make_unique<Single[]>(nnz);
        next->scale = std::make_unique<double[]>(n);
        next->rhs = std::make_unique<Single[]>(n);
        next->solution = std::make_unique<Single[]>(n);
        auto status = next->convert(a,error);
        if (status != Status::ok) return status;
        a = {}; // Release the externally charged FP64 CSR before symbolic analysis.
        status = next->factor(budget-left,left,error);
        if (status == Status::ok) impl_ = std::move(next);
        return status;
#else
        (void)a; (void)budget;
        return fail(error,"bernstein_poisson_fp32 requires Intel oneMKL, fallback=none");
#endif
    } catch (const std::bad_alloc &) {
        return fail(error,"FP32 PARDISO storage allocation failed, fallback=none",Status::operator_error);
    } catch (...) {
        return fail(error,"FP32 PARDISO setup failed, fallback=none",Status::operator_error);
    }
}

Status BernsteinPoissonFp32::apply(const std::vector<Complex> &rhs,
                                   std::vector<Complex> &out, char error[128]) noexcept
{
    if (error) error[0] = '\0';
    if (!impl_ || &rhs == &out || rhs.size() != impl_->stats.dofs || out.size() != rhs.size())
        return fail(error,"FP32 correction state or vector mismatch");
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    try {
        return impl_->solve(rhs,out,error);
    } catch (...) {
        return fail(error,"FP32 PARDISO application failed, fallback=none",Status::operator_error);
    }
#else
    return fail(error,"bernstein_poisson_fp32 requires Intel oneMKL, fallback=none");
#endif
}
} // namespace fullmag::fem::frequency_domain
