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
    CpuMklPardisoSolver solver;
    List magnetic;     // source pairs in local order
    List owned;        // local pair indices to copy back
    Index dofs = 0;
};

// One set of assembly scratch arrays shared between patches. local is
// indexed by the mixed row, and reset only at rows used by this patch.
struct Assembly {
    List order, local, rows;

    void collect(const Graph &b, Index first, Index last, Patch &patch, Size &left)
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
        charge(left,end/2+last-first,sizeof(Index));
        patch.magnetic.reserve(end/2);
        for (std::size_t j = 0; j < end; j += 2) patch.magnetic.push_back(rows[j]/2);
        patch.owned.reserve(last-first);
        for (auto j = first; j < last; ++j) patch.owned.push_back(local[2*order[j]]/2);
    }

    void factor(const MixedRowMatrix &a, Patch &patch, Size &left)
    {
        Size nnz = 0;
        for (const auto i : rows) {
            for (auto k = a.offsets[i]; k < a.offsets[i+1]; ++k)
                if (local[a.columns[k]] != Graph::fixed) ++nnz;
        }
        // Solver owns a second scaled copy of CSR and the complex RHS.
        charge(left,rows.size()+1,sizeof(std::int64_t));
        charge(left,nnz,sizeof(std::int64_t)+2*sizeof(double));
        charge(left,rows.size(),2*sizeof(double));
        Size scratch = left;
        charge(scratch,rows.size()+1,sizeof(std::int64_t));
        charge(scratch,nnz,sizeof(std::int64_t)+2*sizeof(double));
        const auto limit_mib = scratch >> 20;
        require(limit_mib,"Insufficient RAM for RAS analysis");
        std::vector<std::int64_t> ptr(rows.size()+1), cols(nnz);
        std::vector<double> vals(2*nnz);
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
        std::string reason;
        if (!patch.solver.factorize_csr(patch.dofs,13,0,ptr,cols,vals,reason,limit_mib,
                CpuMklPardisoSolver::FactorPolicy::FixedInCore))
            throw std::runtime_error(reason);
        require(!patch.solver.ooc_mode() && patch.solver.iparm(7) == 0 &&
                patch.solver.peak_memory_kib() > 0,"Invalid RAS local factor policy");
        charge(left,static_cast<Size>(patch.solver.peak_memory_kib()),1024);
    }
};
#endif
} // namespace

struct BernsteinPoissonRas::Impl {
    BernsteinRasStats stats;
#if FULLMAG_WITH_MKL
    std::vector<std::unique_ptr<Patch>> patches;
    std::vector<double> input, output;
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
        scratch.collect(b,first,last,*patch,left);
        if (patch->dofs > stats.max_dofs) {
            charge(left,patch->dofs-stats.max_dofs,4*sizeof(double));
            stats.max_dofs = patch->dofs;
        }
        if (stopped()) return false;
        scratch.factor(a,*patch,left);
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
    const MixedRowMatrix &a, const Graph &b, Index cap, Size budget,
    Cancel cancel, void *user, char error[128]) noexcept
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
        const auto before = left;
        const Size upper = std::min(n,2*((n+cap-1)/cap));
        charge(left,1,sizeof(Impl));
        charge(left,upper,sizeof(std::unique_ptr<Patch>));
        auto next = std::make_unique<Impl>();
        next->patches.reserve(upper);
        next->cancel = cancel;
        next->user = user;
        next->dim = dim;
        Assembly scratch;
        scratch.order.resize(count);
        std::iota(scratch.order.begin(),scratch.order.end(),Index{0});
        scratch.local.assign(dim,Graph::fixed);
        scratch.rows.reserve(dim);
        if (!next->split(a,b,scratch,0,count,cap,left))
            return fail(error,"RAS setup cancelled",Status::interrupted);
        next->stats.workspace_bytes = before-left;
        next->stats.parts = static_cast<Index>(next->patches.size());
        next->input.resize(2ull*next->stats.max_dofs);
        next->output.resize(next->input.size());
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
    (void)a; (void)b; (void)cap; (void)budget;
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
            if (!p->solver.solve_csr(input.data(),result.data(),reason))
                return fail(error,reason.c_str(),Status::operator_error);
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
