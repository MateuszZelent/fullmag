#include "cpu/frequency_domain/operators/bernstein_mixed_cycle.hpp"

#include "frequency_domain/checked_extent.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <exception>
#include <limits>
#include <utility>

namespace fullmag::fem::frequency_domain {
namespace {

using Status = FrequencyDomainStatus;
using Index = std::uint32_t;
using Count = std::uint64_t;
using Groups = std::vector<std::vector<Index>>;
using Complex = std::complex<double>;
using Vector = std::vector<Complex>;
constexpr std::size_t max_block = 192;
using Scratch = std::array<Complex,max_block>;

bool finite(Complex x) noexcept
{
    return std::isfinite(x.real()) && std::isfinite(x.imag());
}

Status fail(char error[128], const char *why, Status status = Status::validation_error) noexcept
{
    if (error) std::snprintf(error,128,"%s",why);
    return status;
}

// Only used during preparation. Fail before requesting the next allocation.
struct Failure {
    const char *reason;
    Status status = Status::validation_error;
};

struct Budget {
    Count limit, used = 0;

    void charge(Count count, std::size_t width)
    {
        std::size_t bytes = 0;
        Count next = 0;
        if (checked_bytes_limited(count,width,kMaxFrequencyDomainWorkspaceBytes,bytes)
                != CheckedExtentStatus::ok ||
            checked_add_u64_limited(used,bytes,limit,next) != CheckedExtentStatus::ok) {
            throw Failure{"Mixed RF cycle exceeds the aggregate workspace budget"};
        }
        used = next;
    }

    template<class T>
    void account(const std::vector<T> &v) { charge(v.capacity(),sizeof(T)); }

    void account_matrix(const MixedRowMatrix &a)
    {
        account(a.offsets);
        account(a.columns);
        account(a.values);
    }

    void account_groups(const Groups &groups)
    {
        account(groups);
        for (const auto &group : groups) account(group);
    }

    // Only called on fresh vectors. Exact sizing avoids reallocation peaks.
    template<class T>
    void allocate(std::vector<T> &v, Count count)
    {
        charge(count,sizeof(T));
        v.resize(static_cast<std::size_t>(count));
        if (v.capacity() > count) charge(v.capacity()-count,sizeof(T));
    }

    template<class T>
    void release(std::vector<T> &v) noexcept
    {
        used -= v.capacity()*sizeof(T);
        std::vector<T>().swap(v);
    }
};

// Both operators have nf rows. Infer lift's width without trusting unbounded
// input indices when dimensioning the transposed graph.
std::size_t validate(const MixedRowMatrix &a, std::size_t nf)
{
    if (a.offsets.size() != nf+1 || a.offsets.front() != 0 ||
        a.offsets.back() != a.columns.size() || a.values.size() != a.columns.size()) {
        throw Failure{"Malformed mixed RF CSR extents"};
    }
    std::size_t width = 0;
    for (std::size_t i = 0; i < nf; ++i) {
        const auto first = a.offsets[i], end = a.offsets[i+1];
        if (first > end || end > a.values.size()) throw Failure{"Invalid mixed RF CSR offset"};
        for (auto k = first; k < end; ++k) {
            const auto j = a.columns[k];
            if (j >= nf || (k != first && j <= a.columns[k-1]) || !finite(a.values[k])) {
                throw Failure{"Invalid mixed RF CSR column order, index or coefficient"};
            }
            width = std::max(width,static_cast<std::size_t>(j)+1);
        }
    }
    return width;
}

// Build C = P* M P by coarse row, first the graph, then the numerical
// entries. No global triplet list or intermediate M P is materialized.
void galerkin(const MixedRowMatrix &m, const MixedRowMatrix &p, std::size_t nc,
              MixedRowMatrix &c, Budget &budget)
{
    MixedRowMatrix adj;
    budget.allocate(adj.offsets,nc+1);
    budget.allocate(adj.columns,p.values.size());
    budget.allocate(adj.values,p.values.size());
    for (auto j : p.columns) ++adj.offsets[j];
    for (std::size_t i = 1; i < nc; ++i) adj.offsets[i] += adj.offsets[i-1];
    adj.offsets[nc] = p.values.size();
    // End positions become start positions by reverse insertion.
    for (auto i = p.offsets.size()-1; i != 0; --i) {
        for (auto k = p.offsets[i-1]; k < p.offsets[i]; ++k) {
            const auto index = --adj.offsets[p.columns[k]];
            adj.columns[index] = static_cast<Index>(i-1);
            adj.values[index] = std::conj(p.values[k]);
        }
    }
    for (std::size_t i = 0; i < nc; ++i) {
        bool nonzero = false;
        for (auto k = adj.offsets[i]; k < adj.offsets[i+1]; ++k) {
            if (adj.values[k] != Complex{}) nonzero = true;
        }
        if (!nonzero) throw Failure{"Empty coarse column in mixed RF lift"};
    }

    std::vector<Index> mark, touched;
    Vector sums;
    budget.allocate(c.offsets,nc+1);
    budget.allocate(mark,nc);
    // Each entry in a fixed row is discovered once by its row stamp.
    const auto row = [&](std::size_t i, bool numeric) {
        const auto stamp = static_cast<Index>(i+1);
        std::size_t size = 0;
        for (auto k = adj.offsets[i]; k < adj.offsets[i+1]; ++k) {
            const auto a = adj.columns[k];
            for (auto t = m.offsets[a]; t < m.offsets[a+1]; ++t) {
                const auto b = m.columns[t];
                const auto scale = numeric ? adj.values[k]*m.values[t] : Complex{};
                for (auto u = p.offsets[b]; u < p.offsets[b+1]; ++u) {
                    const auto j = p.columns[u];
                    if (mark[j] != stamp) {
                        mark[j] = stamp;
                        if (numeric) {
                            touched[size] = j;
                            sums[j] = {};
                        }
                        ++size;
                    }
                    if (numeric) sums[j] += scale*p.values[u];
                }
            }
        }
        return size;
    };
    for (std::size_t i = 0; i < nc; ++i) {
        if (!checked_add_u64(c.offsets[i],row(i,false),c.offsets[i+1])) {
            throw Failure{"Mixed RF Galerkin graph overflow"};
        }
    }
    budget.allocate(c.columns,c.offsets.back());
    budget.allocate(c.values,c.offsets.back());
    budget.allocate(touched,nc);
    budget.allocate(sums,nc);
    std::fill(mark.begin(),mark.end(),0);
    for (std::size_t i = 0; i < nc; ++i) {
        const auto n = row(i,true);
        std::sort(touched.data(),touched.data()+n);
        for (std::size_t k = 0; k < n; ++k) {
            const auto j = touched[k];
            if (!finite(sums[j])) {
                throw Failure{"Nonfinite Galerkin coefficient in mixed RF cycle",Status::operator_error};
            }
            c.columns[c.offsets[i]+k] = j;
            c.values[c.offsets[i]+k] = sums[j];
        }
    }
    budget.release(adj.offsets);
    budget.release(adj.columns);
    budget.release(adj.values);
    budget.release(mark);
    budget.release(touched);
    budget.release(sums);
}

// A block stores the reciprocal of U's diagonal. Later permutations also
// permute earlier columns of L. Pivot indices are local, not global DOFs.
bool factor(Complex *a, std::size_t n, std::uint8_t *pivot) noexcept
{
    double scale = 0.;
    for (std::size_t i = 0; i < n*n; ++i) scale = std::max(scale,std::abs(a[i]));
    if (!(scale > 0.) || !std::isfinite(scale)) return false;
    constexpr double eps = 64.*std::numeric_limits<double>::epsilon();
    for (std::size_t k = 0; k < n; ++k) {
        auto best = k;
        double mag = std::abs(a[n*k+k]);
        for (auto i = k+1; i < n; ++i) {
            const double cur = std::abs(a[n*i+k]);
            if (cur > mag) { best = i; mag = cur; }
        }
        if (!std::isfinite(mag) || !(mag > eps*scale)) return false;
        pivot[k] = static_cast<std::uint8_t>(best);
        if (best != k) {
            for (std::size_t j = 0; j < n; ++j) std::swap(a[n*k+j],a[n*best+j]);
        }
        const auto inv = 1./a[n*k+k];
        a[n*k+k] = inv;
        for (auto i = k+1; i < n; ++i) {
            const auto f = (a[n*i+k] *= inv);
            for (auto j = k+1; j < n; ++j) a[n*i+j] -= f*a[n*k+j];
        }
    }
    for (std::size_t i = 0; i < n*n; ++i) if (!finite(a[i])) return false;
    return true;
}

Complex residual(const MixedRowMatrix &a, const Vector &rhs,
                 const Vector &x, std::size_t i) noexcept
{
    auto r = rhs[i];
    for (auto k = a.offsets[i]; k < a.offsets[i+1]; ++k) r -= a.values[k]*x[a.columns[k]];
    return r;
}

struct Schedule {
    struct Offset { Count index = 0, factor = 0; };
    std::vector<Offset> offsets;
    std::vector<Index> ids;
    std::vector<std::uint8_t> pivots;
    Vector lu;

    void pack(Groups &groups, std::size_t n, Budget &budget)
    {
        if (groups.empty()) throw Failure{"Missing mixed RF block schedule"};
        budget.allocate(offsets,groups.size()+1);
        std::vector<std::uint8_t> covered;
        budget.allocate(covered,n);
        for (std::size_t b = 0; b < groups.size(); ++b) {
            const auto &g = groups[b];
            if (g.empty() || g.size() > max_block) throw Failure{"Mixed RF block size outside 1..192"};
            for (const auto i : g) {
                if (i >= n || covered[i] == 2) throw Failure{"Invalid or repeated mixed RF block index"};
                covered[i] = 2;
            }
            for (const auto i : g) covered[i] = 1;
            if (!checked_add_u64(offsets[b].index,g.size(),offsets[b+1].index) ||
                !checked_add_u64(offsets[b].factor,g.size()*g.size(),offsets[b+1].factor)) {
                throw Failure{"Mixed RF block extent overflow"};
            }
        }
        if (std::find(covered.begin(),covered.end(),0) != covered.end()) {
            throw Failure{"Mixed RF blocks do not cover every degree of freedom"};
        }
        budget.release(covered);
        budget.allocate(ids,offsets.back().index);
        auto dst = ids.begin();
        for (auto &g : groups) {
            dst = std::copy(g.begin(),g.end(),dst);
            budget.release(g);
        }
        budget.release(groups);
    }

    void prepare(const MixedRowMatrix &a, Budget &budget, const char *singular)
    {
        budget.allocate(pivots,ids.size());
        budget.allocate(lu,offsets.back().factor);
        // Positions are one-based so shared indices need no per-block map.
        std::vector<std::uint8_t> local;
        budget.allocate(local,a.offsets.size()-1);
        for (std::size_t b = 0; b+1 < offsets.size(); ++b) {
            const auto start = offsets[b].index, n = offsets[b+1].index-start;
            const auto *indices = ids.data()+start;
            auto *base = lu.data()+offsets[b].factor;
            for (std::size_t j = 0; j < n; ++j) local[indices[j]] = static_cast<std::uint8_t>(j+1);
            for (std::size_t i = 0; i < n; ++i) {
                const auto r = indices[i];
                for (auto k = a.offsets[r]; k < a.offsets[r+1]; ++k) {
                    const auto col = local[a.columns[k]];
                    if (col) base[i*n+col-1] = a.values[k];
                }
            }
            for (std::size_t j = 0; j < n; ++j) local[indices[j]] = 0;
            if (!factor(base,n,pivots.data()+start)) throw Failure{singular,Status::operator_error};
        }
        budget.release(local);
    }

    bool sweep(const MixedRowMatrix &a, const Vector &rhs, Vector &x,
               Scratch &delta, bool reverse) const noexcept
    {
        const auto blocks = offsets.size()-1;
        for (std::size_t step = 0; step < blocks; ++step) {
            const auto b = reverse ? blocks-1-step : step;
            const auto start = offsets[b].index, n = offsets[b+1].index-start;
            const auto *indices = ids.data()+start;
            const auto *base = lu.data()+offsets[b].factor;
            if (n == 1) {
                const auto i = indices[0];
                x[i] += base[0]*residual(a,rhs,x,i);
                if (!finite(x[i])) return false;
                continue;
            }
            // Each block sees the current iterate at its entry, including
            // all corrections from earlier overlapping blocks.
            for (std::size_t i = 0; i < n; ++i) delta[i] = residual(a,rhs,x,indices[i]);
            for (std::size_t i = 0; i < n; ++i) std::swap(delta[i],delta[pivots[start+i]]);
            for (std::size_t i = 0; i < n; ++i) {
                for (std::size_t j = 0; j < i; ++j) delta[i] -= base[i*n+j]*delta[j];
            }
            for (std::size_t i = n; i-- > 0;) {
                for (auto j = i+1; j < n; ++j) delta[i] -= base[i*n+j]*delta[j];
                delta[i] *= base[i*n+i];
                x[indices[i]] += delta[i];
                if (!finite(x[indices[i]])) return false;
            }
        }
        return true;
    }
};

} // namespace

struct BernsteinMixedCycle::Impl {
    MixedRowMatrix fine, lift, coarse;
    Schedule prepost, middle;
    Vector coarse_rhs, correction;
    Scratch delta{};
    Count resident = 0;

    bool cycle(const Vector &rhs, Vector &x) noexcept
    {
        std::fill(x.begin(),x.end(),Complex{});
        if (!prepost.sweep(fine,rhs,x,delta,false)) return false;
        // The pre-sweep changes the potential. Restrict both parts of the
        // full mixed defect, including the potential stiffness contribution.
        std::fill(coarse_rhs.begin(),coarse_rhs.end(),Complex{});
        for (std::size_t i = 0; i < x.size(); ++i) {
            const auto r = residual(fine,rhs,x,i);
            if (!finite(r)) return false;
            for (auto k = lift.offsets[i]; k < lift.offsets[i+1]; ++k) {
                coarse_rhs[lift.columns[k]] += std::conj(lift.values[k])*r;
            }
        }
        std::fill(correction.begin(),correction.end(),Complex{});
        if (!middle.sweep(coarse,coarse_rhs,correction,delta,false) ||
            !middle.sweep(coarse,coarse_rhs,correction,delta,true)) return false;
        for (std::size_t i = 0; i < x.size(); ++i) {
            for (auto k = lift.offsets[i]; k < lift.offsets[i+1]; ++k) {
                x[i] += lift.values[k]*correction[lift.columns[k]];
            }
        }
        return prepost.sweep(fine,rhs,x,delta,true);
    }
};

BernsteinMixedCycle::BernsteinMixedCycle() noexcept = default;
BernsteinMixedCycle::~BernsteinMixedCycle() = default;
BernsteinMixedCycle::BernsteinMixedCycle(BernsteinMixedCycle &&) noexcept = default;
BernsteinMixedCycle &BernsteinMixedCycle::operator=(BernsteinMixedCycle &&) noexcept = default;

FrequencyDomainStatus BernsteinMixedCycle::prepare(
    MixedRowMatrix fine, MixedRowMatrix lift, Groups fine_groups, Groups coarse_groups,
    Count budget_bytes, char error[128]) noexcept
{
    impl_.reset();
    if (error) error[0] = '\0';
    try {
        Budget budget{budget_bytes};
        budget.charge(1,sizeof(Impl)+sizeof(*this));
        budget.account_matrix(fine);
        budget.account_matrix(lift);
        budget.account_groups(fine_groups);
        budget.account_groups(coarse_groups);
        if (fine.offsets.size() < 2 || fine.offsets.size()-1 > std::numeric_limits<Index>::max()) {
            throw Failure{"Invalid fine dimension in mixed RF cycle"};
        }
        const auto nf = fine.offsets.size()-1;
        validate(fine,nf);
        const auto nc = validate(lift,nf);
        if (nc == 0) throw Failure{"Empty mixed RF lift"};
        auto state = std::make_unique<Impl>();
        state->fine = std::move(fine);
        state->lift = std::move(lift);
        state->prepost.pack(fine_groups,nf,budget);
        state->middle.pack(coarse_groups,nc,budget);
        galerkin(state->fine,state->lift,nc,state->coarse,budget);
        budget.allocate(state->coarse_rhs,nc);
        budget.allocate(state->correction,nc);
        state->middle.prepare(state->coarse,budget,"Singular or unsafe mixed RF coarse pivot");
        state->prepost.prepare(state->fine,budget,"Singular or unsafe mixed RF fine pivot");
        state->resident = budget.used;
        impl_ = std::move(state);
        return Status::ok;
    } catch (const Failure &failure) {
        return fail(error,failure.reason,failure.status);
    } catch (const std::exception &) {
        return fail(error,"Mixed RF cycle allocation failed",Status::operator_error);
    }
}

FrequencyDomainStatus BernsteinMixedCycle::apply(
    const Vector &rhs, Vector &result, char error[128]) noexcept
{
    if (error) error[0] = '\0';
    if (!impl_ || &rhs == &result || rhs.size() != impl_->fine.offsets.size()-1 ||
        result.size() != rhs.size()) {
        return fail(error,"Unprepared mixed RF cycle, wrong vector size or aliased buffers");
    }
    for (const auto v : rhs) {
        if (!finite(v)) return fail(error,"Nonfinite mixed RF right hand side");
    }
    if (!impl_->cycle(rhs,result)) {
        return fail(error,"Nonfinite mixed RF block correction",Status::operator_error);
    }
    return Status::ok;
}

std::uint64_t BernsteinMixedCycle::workspace_bytes() const noexcept
{
    return impl_ ? impl_->resident : 0;
}

} // namespace fullmag::fem::frequency_domain
