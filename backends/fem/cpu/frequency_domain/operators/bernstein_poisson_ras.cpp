#include "cpu/frequency_domain/operators/bernstein_poisson_ras.hpp"

#if FULLMAG_WITH_MKL
#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"
#endif
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <numeric>
#include <stdexcept>
#include <string>
#include <utility>

namespace fullmag::fem::frequency_domain {
namespace {
using Status = FrequencyDomainStatus;
using Index = std::uint32_t;
using Size = std::uint64_t;
using Complex = std::complex<double>;
using Graph = BernsteinPoissonBlocks;
using List = std::vector<Index>;

Status fail(char *error, const char *why, Status status = Status::validation_error) noexcept
{
    if (error) std::snprintf(error,128,"%s",why);
    return status;
}

#if FULLMAG_WITH_MKL
void require(bool ok, const char *reason)
{
    if (!ok) throw std::invalid_argument(reason);
}

void charge(Size &left, Size n, Size bytes)
{
    require(bytes && n <= left/bytes,"RAS workspace exceeds RAM limit. No disk fallback.");
    left -= n*bytes;
}

void check_graph(const std::vector<std::size_t> &ptr, const List &ids, Index n, Index cols,
                 bool magnetic)
{
    require(ptr.size() == Size(n)+1 && !ptr.front() && ptr.back() == ids.size() &&
            std::is_sorted(ptr.begin(),ptr.end()),"Invalid RAS offsets");
    for (Index i = 0; i < n; ++i) {
        bool contains_i = false;
        for (auto k = ptr[i]; k < ptr[i+1]; ++k) {
            require(ids[k] < cols && (k == ptr[i] || ids[k-1] < ids[k]),"Invalid RAS adjacency");
            contains_i |= ids[k] == i;
        }
        require(!magnetic || contains_i,"Missing RAS core coefficient");
    }
}

struct Patch {
    List magnetic;     // source pairs in local order
    List owned;        // local pair indices to copy back
    List rows;         // sorted fine rows needed to rebuild an uncached LU
    Index dofs = 0;
    Size nnz = 0;
    std::unique_ptr<CpuMklPardisoSolver> cached;
};

struct LocalFactor {
    std::unique_ptr<CpuMklPardisoSolver> solver;
    Size retained;
    Size peak;
};

// One set of assembly scratch arrays shared between patches. local is
// indexed by the mixed row, and reset only at rows used by this patch.
struct Assembly {
    List order, local, rows;

    void collect(const MixedRowMatrix &a, const Graph &b, Index first, Index last,
                 Patch &patch, Size &left)
    {
        const Index base = 2*static_cast<Index>(order.size());
        const auto add = [&](Index row) {
            if (local[row] == Graph::fixed) {
                rows.push_back(row);
                local[row] = 0;
            }
        };
        rows.clear();
        for (auto j = first; j < last; ++j) {
            const auto v = order[j];
            for (auto k = b.mag_ptr[v]; k < b.mag_ptr[v+1]; ++k) {
                add(2*b.mag_neighbors[k]);
                add(2*b.mag_neighbors[k]+1);
            }
        }
        const auto end = rows.size();
        for (std::size_t j = 0; j < end; j += 2) {
            const auto v = rows[j]/2;
            for (auto k = b.phi_ptr[v]; k < b.phi_ptr[v+1]; ++k) add(base+b.phi_neighbors[k]);
        }
        std::sort(rows.begin(),rows.end());
        patch.dofs = static_cast<Index>(rows.size());
        for (Index j = 0; j < patch.dofs; ++j) local[rows[j]] = j;
        charge(left,rows.size()+end/2+last-first,sizeof(Index));
        patch.rows = rows;
        patch.magnetic.reserve(end/2);
        for (std::size_t j = 0; j < end; j += 2) patch.magnetic.push_back(rows[j]/2);
        patch.owned.reserve(last-first);
        for (auto j = first; j < last; ++j) patch.owned.push_back(local[2*order[j]]/2);
        // The global CSR stays immutable. Count the local entries just once.
        for (const auto i : rows) {
            const auto before = patch.nnz;
            for (auto k = a.offsets[i]; k < a.offsets[i+1]; ++k)
                if (local[a.columns[k]] != Graph::fixed) ++patch.nnz;
            require(patch.nnz > before,"Empty principal row in RAS subdomain");
        }
        for (const auto i : rows) local[i] = Graph::fixed;
    }
};

// Use the original constrained rows for both the initial LU and each
// rebuild. The caller has already charged the global CSR and index map.
LocalFactor factor(const MixedRowMatrix &a, const Patch &patch, List &local, Size limit)
{
    const auto &rows = patch.rows;
    const auto nnz = patch.nnz;
    auto left = limit;
    charge(left,1,sizeof(CpuMklPardisoSolver));
    // The persistent solver owns a scaled CSR copy and a complex RHS.
    charge(left,rows.size()+1,sizeof(std::int64_t));
    charge(left,nnz,sizeof(std::int64_t)+2*sizeof(double));
    charge(left,rows.size(),2*sizeof(double));
    const auto retained = limit-left;
    // The original patch CSR coexists with the scaled copy during analysis.
    charge(left,rows.size()+1,sizeof(std::int64_t));
    charge(left,nnz,sizeof(std::int64_t)+2*sizeof(double));
    const auto limit_mib = left >> 20;
    require(limit_mib,"Insufficient RAM for one in-core RAS factor");
    std::vector<std::int64_t> ptr(rows.size()+1), cols(nnz);
    std::vector<double> vals(2*nnz);
    // No throwing operations while the shared map contains local indices.
    for (Index j = 0; j < patch.dofs; ++j) local[rows[j]] = j;
    std::size_t cursor = 0;
    for (const auto i : rows) {
        for (auto k = a.offsets[i]; k < a.offsets[i+1]; ++k) {
            const auto j = local[a.columns[k]];
            if (j == Graph::fixed) continue;
            cols[cursor] = j;
            vals[2*cursor] = a.values[k].real();
            vals[2*cursor+1] = a.values[k].imag();
            ++cursor;
        }
        ptr[local[i]+1] = static_cast<std::int64_t>(cursor);
    }
    for (const auto i : rows) local[i] = Graph::fixed;
    auto solver = std::make_unique<CpuMklPardisoSolver>();
    std::string reason;
    if (!solver->factorize_csr(patch.dofs,13,0,ptr,cols,vals,reason,limit_mib,
            CpuMklPardisoSolver::FactorPolicy::FixedInCore))
        throw std::runtime_error(reason);
    require(!solver->ooc_mode() && solver->iparm(1) == 2 && solver->iparm(7) == 0 &&
            solver->peak_memory_kib() > 0,"Invalid RAS local factor policy");
    const auto kib = static_cast<Size>(solver->peak_memory_kib());
    charge(left,kib,1024);
    return {std::move(solver),retained+kib*1024,limit-left};
}
#endif
} // namespace

struct BernsteinPoissonRas::Impl {
    BernsteinRasStats stats;
#if FULLMAG_WITH_MKL
    std::vector<std::unique_ptr<Patch>> patches;
    std::vector<double> input, output;
    MixedRowMatrix matrix;
    List local;
    Size factor_limit = 0;
    Cancel cancel = nullptr;
    void *user = nullptr;
    Index dim = 0;
    bool stopped() const { return cancel && cancel(user); }

    bool split(const MixedRowMatrix &a, const Graph &b, Assembly &scratch,
               Index first, Index last, Index cap, Size &left)
    {
        if (stopped()) return false;
        auto &order = scratch.order;
        if (last-first > cap) {
            auto lo = b.positions[order[first]], hi = lo;
            for (Index k = first+1; k < last; ++k) {
                for (int d = 0; d < 3; ++d) {
                    const auto x = b.positions[order[k]][d];
                    lo[d] = std::min(lo[d],x);
                    hi[d] = std::max(hi[d],x);
                }
            }
            int axis = 0;
            for (int d = 1; d < 3; ++d) if (hi[d]-lo[d] > hi[axis]-lo[axis]) axis = d;
            const auto mid = first+(last-first)/2;
            std::nth_element(order.begin()+first,order.begin()+mid,order.begin()+last,[&](Index i,Index j) {
                const auto x = b.positions[i][axis], y = b.positions[j][axis];
                return x < y || (x == y && i < j);
            });
            return split(a,b,scratch,first,mid,cap,left) && split(a,b,scratch,mid,last,cap,left);
        }
        charge(left,1,sizeof(Patch));
        auto patch = std::make_unique<Patch>();
        scratch.collect(a,b,first,last,*patch,left);
        if (patch->dofs > stats.max_dofs) {
            charge(left,patch->dofs-stats.max_dofs,4*sizeof(double));
            stats.max_dofs = patch->dofs;
        }
        patches.push_back(std::move(patch));
        return !stopped();
    }
#endif
};

BernsteinPoissonRas::BernsteinPoissonRas() noexcept = default;
BernsteinPoissonRas::~BernsteinPoissonRas() = default;

bool BernsteinPoissonRas::available() noexcept
{
#if FULLMAG_WITH_MKL
    return true;
#else
    return false;
#endif
}

BernsteinRasStats BernsteinPoissonRas::stats() const noexcept
{
    return impl_ ? impl_->stats : BernsteinRasStats{};
}

Status BernsteinPoissonRas::prepare(
    MixedRowMatrix a, const Graph &b, Index cap, Size budget,
    Cancel cancel, void *user, char error[128], Index max_cached_parts) noexcept
{
    impl_.reset();
    if (cancel && cancel(user)) return fail(error,"RAS setup cancelled",Status::interrupted);
#if FULLMAG_WITH_MKL
    try {
        const Size n = b.positions.size(), nq = b.q_vertices.size();
        require(n && nq && nq < Graph::fixed && n < (Graph::fixed-nq)/2 && cap && cap <= 400,
                "Invalid RAS dimensions or core size");
        const auto count = static_cast<Index>(n);
        const auto dim = static_cast<Index>(2*n+nq);
        require(a.offsets.size() == Size(dim)+1 && !a.offsets.front() &&
                a.offsets.back() == a.columns.size() && a.columns.size() == a.values.size() &&
                std::is_sorted(a.offsets.begin(),a.offsets.end()),"Invalid RAS matrix extents");
        for (Index i = 0; i < dim; ++i) {
            require(a.offsets[i] < a.offsets[i+1],"Empty RAS matrix row");
            for (auto k = a.offsets[i]; k < a.offsets[i+1]; ++k)
                require(a.columns[k] < dim && (k == a.offsets[i] || a.columns[k-1] < a.columns[k]) &&
                        std::isfinite(a.values[k].real()) && std::isfinite(a.values[k].imag()),
                        "Invalid RAS matrix entry");
        }
        check_graph(b.mag_ptr,b.mag_neighbors,count,count,true);
        check_graph(b.phi_ptr,b.phi_neighbors,count,static_cast<Index>(nq),false);
        for (const auto &p : b.positions) for (double x : p)
            require(std::isfinite(x),"Nonfinite RAS position");

        // Caller already charged the fine matrix. Count assembly scratch
        // separately so it is absent from the returned persistent estimate.
        auto left = budget;
        charge(left,n+2ull*dim,sizeof(Index));
        const Size upper = std::min(n,2*((n+cap-1)/cap));
        charge(left,1,sizeof(Impl));
        charge(left,upper,sizeof(std::unique_ptr<Patch>));
        auto next = std::make_unique<Impl>();
        next->patches.reserve(upper);
        next->cancel = cancel;
        next->user = user;
        next->dim = dim;
        {
            Assembly scratch;
            scratch.order.resize(count);
            std::iota(scratch.order.begin(),scratch.order.end(),Index{0});
            scratch.local.assign(dim,Graph::fixed);
            scratch.rows.reserve(dim);
            if (!next->split(a,b,scratch,0,count,cap,left))
                return fail(error,"RAS setup cancelled",Status::interrupted);
            next->local = std::move(scratch.local);
        }
        auto &stats = next->stats;
        stats.parts = static_cast<Index>(next->patches.size());
        stats.peak_estimate_bytes = budget-left;
        left += (n+dim)*sizeof(Index); // order and rows released after partitioning
        stats.workspace_bytes = budget-left;
        next->input.resize(2ull*stats.max_dofs);
        next->output.resize(next->input.size());

        // Reserve half the remaining budget for the transient CSR, analysis
        // and one in-core solve. Check every patch at setup, even if the
        // cache fills early, so an oversized patch cannot reach GMRES.
        next->factor_limit = left/2;
        auto cache_left = left-next->factor_limit;
        Size rebuild_peak = 0;
        for (auto &p : next->patches) {
            if (next->stopped()) return fail(error,"RAS setup cancelled",Status::interrupted);
            auto fresh = factor(a,*p,next->local,next->factor_limit);
            stats.peak_estimate_bytes = std::max(stats.peak_estimate_bytes,
                                                stats.workspace_bytes+fresh.peak);
            if (stats.cached_parts < max_cached_parts && fresh.retained <= cache_left) {
                cache_left -= fresh.retained;
                stats.workspace_bytes += fresh.retained;
                p->cached = std::move(fresh.solver);
                ++stats.cached_parts;
                stats.workspace_bytes -= p->rows.size()*sizeof(Index);
                List{}.swap(p->rows);
            } else {
                rebuild_peak = std::max(rebuild_peak,fresh.peak);
            }
        }
        if (next->stopped()) return fail(error,"RAS setup cancelled",Status::interrupted);
        if (stats.cached_parts == stats.parts) {
            stats.workspace_bytes -= next->local.size()*sizeof(Index);
            List{}.swap(next->local);
            // The input matrix goes out of scope with prepare().
        } else {
            next->matrix = std::move(a);
            // A rebuild can coincide with more live cached factors than
            // when the same patch was first checked during preparation.
            stats.peak_estimate_bytes = std::max(stats.peak_estimate_bytes,
                                                stats.workspace_bytes+rebuild_peak);
        }
        impl_ = std::move(next);
        return Status::ok;
    } catch (const std::invalid_argument &e) {
        return fail(error,e.what());
    } catch (const std::exception &e) {
        return fail(error,e.what(),Status::operator_error);
    } catch (...) {
        return fail(error,"RAS preparation failed",Status::operator_error);
    }
#else
    (void)a; (void)b; (void)cap; (void)budget; (void)max_cached_parts;
    return fail(error,"bernstein_poisson_ras requires Intel oneMKL, fallback=none");
#endif
}

Status BernsteinPoissonRas::apply(
    const std::vector<Complex> &rhs, std::vector<Complex> &out, char error[128]) noexcept
{
#if FULLMAG_WITH_MKL
    if (!impl_ || &rhs == &out || rhs.size() != impl_->dim || out.size() != rhs.size())
        return fail(error,"RAS state or vector mismatch");
    try {
        auto &input = impl_->input;
        auto &result = impl_->output;
        std::fill(out.begin(),out.end(),Complex{});
        std::string reason;
        for (const auto &p : impl_->patches) {
            if (impl_->stopped()) return fail(error,"RAS solve cancelled",Status::interrupted);
            // The input is (T r,0). Never feed a stale potential back to a
            // different patch, even when their work arrays overlap.
            std::fill_n(input.begin(),2ull*p->dofs,0.);
            for (std::size_t k = 0; k < p->magnetic.size(); ++k) {
                for (std::size_t j = 0; j < 2; ++j) {
                    const auto v = rhs[2*p->magnetic[k]+j];
                    input[4*k+2*j] = v.real();
                    input[4*k+2*j+1] = v.imag();
                }
            }
            LocalFactor fresh{};
            auto *solver = p->cached.get();
            if (!solver) {
                auto &stats = impl_->stats;
                require(stats.refactor_count < std::numeric_limits<Size>::max(),
                        "RAS refactor count overflow");
                fresh = factor(impl_->matrix,*p,impl_->local,impl_->factor_limit);
                ++stats.refactor_count;
                stats.peak_estimate_bytes = std::max(stats.peak_estimate_bytes,
                                                    stats.workspace_bytes+fresh.peak);
                if (impl_->stopped()) return fail(error,"RAS rebuild cancelled",Status::interrupted);
                solver = fresh.solver.get();
            }
            if (!solver->solve_csr(input.data(),result.data(),reason))
                return fail(error,reason.c_str(),Status::operator_error);
            if (impl_->stopped()) return fail(error,"RAS solve cancelled",Status::interrupted);
            for (const auto i : p->owned) {
                const auto k = 4ull*i;
                for (std::size_t j = 0; j < 2; ++j) {
                    const Complex v(result[k+2*j],result[k+2*j+1]);
                    if (!std::isfinite(v.real()) || !std::isfinite(v.imag()))
                        return fail(error,"Nonfinite RAS correction",Status::operator_error);
                    out[2*p->magnetic[i]+j] = v;
                }
            }
        }
        return Status::ok;
    } catch (const std::exception &e) {
        return fail(error,e.what(),Status::operator_error);
    } catch (...) {
        return fail(error,"RAS local solve failed",Status::operator_error);
    }
#else
    (void)rhs; (void)out;
    return fail(error,"bernstein_poisson_ras requires Intel oneMKL, fallback=none");
#endif
}
} // namespace fullmag::fem::frequency_domain
