#include "cpu/frequency_domain/bernstein_poisson.hpp"

#include "cpu/frequency_domain/operators/bernstein_mixed_cycle.hpp"
#include "frequency_domain/checked_extent.hpp"

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdio>
#include <limits>
#include <numeric>
#include <stdexcept>
#include <utility>
#include <vector>

namespace fullmag::fem::frequency_domain {
namespace {
using Status = FrequencyDomainStatus;
using Index = std::uint32_t;
using Count = std::uint64_t;
using Complex = std::complex<double>;
using Groups = std::vector<std::vector<Index>>;
constexpr Index fixed = BernsteinPoissonBlocks::fixed;
constexpr double mu0 = 1.2566370614359172954e-6;

Status fail(char error[128], const char *why, Status status = Status::validation_error) noexcept
{
    if (error) std::snprintf(error,128,"%s",why);
    return status;
}

void require(bool ok, const char *reason)
{
    if (!ok) throw std::invalid_argument(reason);
}

void charge(Count &remaining, Count count, Count width)
{
    require(width && count <= remaining/width, "Mixed RF assembly exceeds its workspace budget");
    remaining -= count*width;
}

void check_graph(const std::vector<std::size_t> &ptr, const std::vector<Index> &col,
                 Count rows, Count columns, Count nnz)
{
    require(ptr.size() == rows+1 && !ptr.front() && ptr.back() == nnz &&
            col.size() == nnz && std::is_sorted(ptr.begin(),ptr.end()) &&
            std::all_of(col.begin(),col.end(),[columns](Index i) { return i < columns; }),
            "Invalid mixed RF scalar graph");
}

// Enumerate twice, first counting rows and then filling directly into CSR.
// Only one row of sorting scratch is needed, even for the full P2 model.
template<class Enumerate>
MixedRowMatrix assemble(Index rows, Index columns, Count &remaining, const Enumerate &enumerate)
{
    MixedRowMatrix a;
    charge(remaining,Count(rows)+1,sizeof(Count));
    a.offsets.resize(Count(rows)+1);
    enumerate([&](Index i,Index j,Complex) {
        require(i < rows && j < columns,"Invalid mixed RF entry");
        ++a.offsets[i+1];
    });
    const auto longest = *std::max_element(a.offsets.begin(),a.offsets.end());
    std::partial_sum(a.offsets.begin(),a.offsets.end(),a.offsets.begin());
    charge(remaining,a.offsets.back(),sizeof(Index)+sizeof(Complex));
    a.columns.resize(a.offsets.back());
    a.values.resize(a.offsets.back());
    using Entry = std::pair<Index,Complex>;
    auto scratch = remaining;
    charge(scratch,Count(rows)+1,sizeof(Count));
    charge(scratch,longest,sizeof(Entry));
    auto next = a.offsets;
    enumerate([&](Index i,Index j,Complex z) {
        const auto k = next[i]++;
        a.columns[k] = j;
        a.values[k] = z;
    });
    std::vector<Entry> row;
    row.reserve(longest);
    Count used = 0, start = 0;
    for (Index i = 0; i < rows; ++i) {
        const auto end = a.offsets[i+1];
        row.clear();
        for (auto k = start; k < end; ++k) row.emplace_back(a.columns[k],a.values[k]);
        std::sort(row.begin(),row.end(),[](const Entry &x,const Entry &y){ return x.first < y.first; });
        for (std::size_t k = 0; k < row.size();) {
            const auto j = row[k].first;
            Complex value{};
            do { value += row[k++].second; } while (k < row.size() && row[k].first == j);
            if (value == Complex{}) continue;
            a.columns[used] = j;
            a.values[used++] = value;
        }
        start = end;
        a.offsets[i+1] = used;
    }
    a.columns.resize(used);
    a.values.resize(used);
    return a;
}
} // namespace

class BernsteinRfPoisson {
public:
    BernsteinRfPoisson(const BernsteinTangentTransfer &transfer, const BernsteinPoissonBlocks &poisson)
        : transfer_(transfer), blocks_(poisson) {}

    Status prepare(const ProductionCpuDrivenResponseProblem &problem,
                   const DrivenFrequencyResponseSolveRequest &request,
                   const std::vector<double> &diagonal, Count &workspace, BernsteinRasStats *ras_stats,
                   BernsteinFp32Stats *fp32_stats, Count budget, char error[128])
    {
        const auto valid = validate_bernstein_rf_space(problem,request,diagonal,transfer_,omega_,error);
        if (valid != Status::ok) return valid;
        const auto &m = request.mfem_validation_problem;
        const auto &fine = transfer_.fine();
        const auto &b = blocks_;
        const Count n = fine.volume_m3.size(), nv = transfer_.coarse().volume_m3.size();
        const Count nq = b.q_vertices.size();
        require(nq && b.coarse_count && b.coarse_count <= nq && nq < fixed &&
                n < (fixed-nq)/2 && fine.moment_am2.size() == n && transfer_.edges_.size() == n-nv &&
                b.magnetic_to_potential.size() == n && b.storage_bytes && m.descriptor.demag_enabled,
                "Invalid mixed RF transfer or Poisson space");
        n_ = static_cast<Index>(n);
        nv_ = static_cast<Index>(nv);
        const auto dim = static_cast<Index>(2*n+nq);
        const auto coarse_dim = 2*nv_+b.coarse_count;
        check_graph(b.k_row_ptr,b.k_col,nq,nq,b.k_value.size());
        check_graph(b.s_row_ptr,b.s_col,nq,n,b.s_value.size());
        // The physical operator and Krylov vectors have separate admission limits.
        require(budget && budget <= kMaxFrequencyDomainWorkspaceBytes && !(ras_stats && fp32_stats),
                "Invalid mixed RF correction budget or selection");
        Count remaining = budget;
        charge(remaining,b.storage_bytes,1);
        for (const auto *measures : {&fine,&transfer_.coarse()}) {
            charge(remaining,measures->volume_m3.capacity(),sizeof(double));
            charge(remaining,measures->moment_am2.capacity(),sizeof(double));
        }
        charge(remaining,transfer_.edges_.capacity(),sizeof(BernsteinTangentTransfer::Edge));
        charge(remaining,dim,2*sizeof(Complex));
        charge(remaining,n,sizeof(double));
        const auto cycle_budget = remaining;
        const auto restart = std::min(problem.max_iterations,problem.restart_iterations);
        std::size_t bytes = 0;
        require(restart && restart <= kMaxFrequencyDomainKrylovRestartDimension &&
                checked_bytes_limited(2*restart+1,32*n,kMaxFrequencyDomainWorkspaceBytes,bytes)
                    == CheckedExtentStatus::ok, "Mixed RF Krylov basis exceeds the workspace limit");
        if (problem.cancel_requested && problem.cancel_requested(problem.cancel_user_data))
            return fail(error,"Mixed RF preparation interrupted",Status::interrupted);

        const auto &phys = *request.linearization_physics;
        const auto &op = request.solve_request.operator_request;
        weights_.resize(n);
        for (Index i = 0; i < n_; ++i) {
            const auto w = fine.moment_am2[i];
            require(std::abs(mu0*w*phys.exchange_inv_mu0_ms_volume[i]-1.) < 2.e-12 &&
                    std::abs(phys.observable_node_volumes_m3[i]/fine.volume_m3[i]-1.) < 2.e-12 &&
                    std::isfinite(phys.static_h_eff_parallel_a_per_m[i]),
                    "Inconsistent mixed RF moment, volume or restoring field");
            weights_[i] = mu0*w/op.gamma0;
            const auto p = b.magnetic_to_potential[i];
            require(p == fixed || (p < nq && (p < b.coarse_count) == (i < nv_)),
                    "Mismatched magnetic and scalar transfer supports");
        }
        // Potential in amperes. Change of coordinates only, fixed per solve.
        const double volume = std::accumulate(fine.volume_m3.begin(),fine.volume_m3.end(),0.);
        const double moment = std::accumulate(fine.moment_am2.begin(),fine.moment_am2.end(),0.);
        const double scale = (moment/volume)*std::cbrt(volume/static_cast<double>(n));
        require(scale > 0. && std::isfinite(scale),"Invalid mixed RF potential scale");

        auto matrix = assemble(dim,dim,remaining,[&](const auto &put) {
            for (Index i = 0; i < n_; ++i) {
                const auto *h = diagonal.data()+4ull*i;
                const auto alpha = m.alpha_per_node ? m.alpha_per_node[i] : op.alpha;
                require(std::isfinite(alpha) && alpha >= 0.,"Invalid mixed RF damping");
                const Complex iw(0.,omega_);
                const auto w = weights_[i];
                // T times [gamma J H + iw (I - alpha J)].
                put(2*i,  2*i,  -w*(op.gamma0*h[0]-iw*alpha));
                put(2*i,  2*i+1,-w*(op.gamma0*h[1]+iw));
                put(2*i+1,2*i,   w*(-op.gamma0*h[2]+iw));
                put(2*i+1,2*i+1, w*(-op.gamma0*h[3]+iw*alpha));
            }
            for (Count k = 0; k < m.exchange_edge_count; ++k) {
                const auto &e = m.exchange_edges[k];
                require(e.kind == FrequencyDomainOperatorTermKind::exchange && e.node_i < n &&
                        e.node_j < n && e.node_i != e.node_j && std::isfinite(e.stiffness),
                        "Invalid mixed RF exchange pair");
                const auto i = static_cast<Index>(e.node_i), j = static_cast<Index>(e.node_j);
                const auto &a = m.nodes[i];
                const auto &d = m.nodes[j];
                for (Index u = 0; u < 2; ++u) for (Index v = 0; v < 2; ++v) {
                    const double x = -e.stiffness*dot3(u ? a.e2 : a.e1,v ? d.e2 : d.e1);
                    put(2*i+u,2*j+v,x);
                    put(2*j+v,2*i+u,x);
                }
            }
            for (Index i = 0; i < nq; ++i) {
                const auto row = 2*n_+i;
                for (auto k = b.k_row_ptr[i]; k < b.k_row_ptr[i+1]; ++k)
                    put(row,2*n_+b.k_col[k],-mu0*scale*scale*b.k_value[k]);
                for (auto k = b.s_row_ptr[i]; k < b.s_row_ptr[i+1]; ++k) {
                    for (Index u = 0; u < 2; ++u) {
                        const double x = mu0*scale*b.s_value[k][u];
                        put(row,2*b.s_col[k]+u,x);
                        put(2*b.s_col[k]+u,row,x);
                    }
                }
            }
        });
        if (fp32_stats) {
            const auto status = fp32_.prepare(std::move(matrix),remaining,
                                              problem.cancel_requested,problem.cancel_user_data,error);
            if (status != Status::ok) return status;
            const auto stats = fp32_.stats();
            require(stats.dofs == dim && stats.factor_count == 1 && stats.factor_bytes &&
                    stats.factor_bytes <= stats.workspace_bytes &&
                    stats.workspace_bytes <= stats.peak_estimate_bytes && stats.peak_estimate_bytes <= remaining,
                    "Invalid mixed RF FP32 factor or memory report");
            // The input CSR is no longer retained after preparing the factors.
            workspace = budget-cycle_budget+stats.workspace_bytes;
            factor_base_ = budget-remaining;
            rhs_.resize(dim);
            solution_.resize(dim);
            return Status::ok;
        }
        if (ras_stats) {
            const auto status = ras_.prepare(std::move(matrix),b,400,remaining,
                                             problem.cancel_requested,problem.cancel_user_data,error);
            if (status != Status::ok) return status;
            *ras_stats = ras_.stats();
            require(ras_stats->cached_parts <= ras_stats->parts &&
                    ras_stats->workspace_bytes <= ras_stats->peak_estimate_bytes &&
                    ras_stats->peak_estimate_bytes <= remaining,
                    "Invalid mixed RF Schwarz memory report");
            // Only a streamed solve keeps the assembled matrix after preparation.
            const bool streamed = ras_stats->cached_parts < ras_stats->parts;
            workspace = budget-(streamed ? remaining : cycle_budget)+ras_stats->workspace_bytes;
            factor_base_ = budget-remaining;
            ras_stats->peak_estimate_bytes += factor_base_;
            rhs_.resize(dim);
            solution_.resize(dim);
            return Status::ok;
        }
        auto lift = assemble(dim,coarse_dim,remaining,[&](const auto &put) {
            for (Index i = 0; i < 2*nv_; ++i) put(i,i,1.);
            for (Index i = nv_; i < n_; ++i) {
                const auto &edge = transfer_.edges_[i-nv_];
                for (int k = 0; k < 2; ++k) {
                    const auto j = edge.vertices[k];
                    require(j < nv_,"Invalid mixed RF edge support");
                    const auto &a = m.nodes[i];
                    const auto &d = m.nodes[j];
                    for (Index u = 0; u < 2; ++u) for (Index v = 0; v < 2; ++v) {
                        const double x = edge.block[k][2*u+v];
                        require(x == .5*dot3(u ? a.e2 : a.e1,v ? d.e2 : d.e1),
                                "Stale mixed RF transfer frames");
                        put(2*i+u,2*j+v,x);
                    }
                }
            }
            for (Index i = 0; i < nq; ++i) {
                for (const auto j : b.q_vertices[i]) {
                    require((i < b.coarse_count && j == i) ||
                            (i >= b.coarse_count && (j == fixed || j < b.coarse_count)),
                            "Invalid mixed RF potential lift");
                    if (j != fixed) put(2*n_+i,2*nv_+j,.5);
                }
            }
        });
        auto fine_groups = make_groups(false,remaining);
        auto coarse_groups = make_groups(true,remaining);
        if (problem.cancel_requested && problem.cancel_requested(problem.cancel_user_data))
            return fail(error,"Mixed RF preparation interrupted",Status::interrupted);
        const auto status = cycle_.prepare(std::move(matrix),std::move(lift),
            std::move(fine_groups),std::move(coarse_groups),cycle_budget,error);
        if (status != Status::ok) return status;
        rhs_.resize(dim);
        solution_.resize(dim);
        workspace = budget-cycle_budget+cycle_.workspace_bytes();
        return Status::ok;
    }

    static Status apply(void *context, double omega, const double *in, double *out,
                        Count count, char error[128]) noexcept
    {
        auto *self = static_cast<BernsteinRfPoisson *>(context);
        if (!self || !in || !out || in == out || count != 2*self->n_ || omega != self->omega_)
            return fail(error,"Mixed RF callback extent or frequency mismatch");
        // r is already rotated by LLG. Form (T r,0). Never reuse a previous
        // scalar solution as the initial guess of the next cycle.
        auto &rhs = self->rhs_;
        for (Index i = 0; i < self->n_; ++i) {
            const auto w = self->weights_[i];
            rhs[2*i] = -w*Complex(in[2*i+1],in[count+2*i+1]);
            rhs[2*i+1] = w*Complex(in[2*i],in[count+2*i]);
        }
        std::fill(rhs.begin()+count,rhs.end(),Complex{});
        const auto status = self->fp32_.stats().factor_count
            ? self->fp32_.apply(rhs,self->solution_,error)
            : self->ras_.stats().parts
            ? self->ras_.apply(rhs,self->solution_,error)
            : self->cycle_.apply(rhs,self->solution_,error);
        if (status != Status::ok) return status;
        for (Index i = 0; i < count; ++i) {
            out[i] = self->solution_[i].real();
            out[count+i] = self->solution_[i].imag();
        }
        return Status::ok;
    }

    void read_fp32_stats(BernsteinFp32Stats &stats) const noexcept
    {
        stats = fp32_.stats();
        stats.peak_estimate_bytes += factor_base_;
    }

    void read_ras_stats(BernsteinRasStats &stats) const noexcept
    {
        stats = ras_.stats();
        stats.peak_estimate_bytes += factor_base_;
    }

private:
    // Each vertex owns a star. Magnetic edge DOFs occur in both endpoint
    // stars. Free scalar DOFs in the air receive their own scalar sweeps.
    Groups make_groups(bool coarse, Count &remaining) const
    {
        const Index magnet = coarse ? nv_ : n_;
        const Index scalar = coarse ? blocks_.coarse_count : static_cast<Index>(blocks_.q_vertices.size());
        charge(remaining,Count(nv_)+scalar,sizeof(Groups::value_type));
        charge(remaining,3*(2ull*magnet-nv_)+scalar,sizeof(Index));
        auto scratch = remaining;
        charge(scratch,scalar,sizeof(unsigned char));
        charge(scratch,nv_,sizeof(Index));
        std::vector<unsigned char> used(scalar);
        std::vector<Index> sizes(nv_,1);
        Groups groups;
        groups.reserve(Count(nv_)+scalar);
        groups.resize(nv_);
        if (!coarse) {
            for (const auto &edge : transfer_.edges_) {
                for (const auto v : edge.vertices) ++sizes[v];
            }
        }
        for (Index v = 0; v < nv_; ++v) {
            require(sizes[v] <= 96,"Mixed RF star exceeds the block size limit");
            groups[v].reserve(3*sizes[v]);
        }
        for (Index i = 0; i < magnet; ++i) {
            const auto p = blocks_.magnetic_to_potential[i];
            if (p != fixed) {
                require(p < scalar && !used[p],"Duplicate mixed RF potential support");
                used[p] = 1;
            }
            const auto append = [&](Index v) {
                auto &group = groups[v];
                group.push_back(2*i);
                group.push_back(2*i+1);
                if (p != fixed) group.push_back(2*magnet+p);
            };
            if (i < nv_) append(i);
            else for (const auto v : transfer_.edges_[i-nv_].vertices) append(v);
        }
        for (Index i = 0; i < scalar; ++i) {
            if (!used[i]) groups.push_back({2*magnet+i});
        }
        return groups;
    }

    const BernsteinTangentTransfer &transfer_;
    const BernsteinPoissonBlocks &blocks_;
    Index n_ = 0, nv_ = 0;
    double omega_ = 0.;
    std::vector<double> weights_;
    std::vector<Complex> rhs_, solution_;
    BernsteinMixedCycle cycle_;
    BernsteinPoissonRas ras_;
    BernsteinPoissonFp32 fp32_;
    Count factor_base_ = 0;
};

FrequencyDomainStatus solve_bernstein_poisson_cpu(
    const ProductionCpuDrivenResponseProblem &problem,
    const DrivenFrequencyResponseSolveRequest &request,
    const std::vector<double> &diagonal,
    const BernsteinTangentTransfer &transfer,
    const BernsteinPoissonBlocks &poisson,
    std::uint64_t &workspace_bytes,
    ProductionCpuDrivenResponseResult *out_result,
    BernsteinRasStats *ras_stats,
    BernsteinFp32Stats *fp32_stats,
    std::uint64_t budget_bytes) noexcept
{
    workspace_bytes = 0;
    if (ras_stats) *ras_stats = {};
    if (fp32_stats) *fp32_stats = {};
    if (!out_result) return Status::validation_error;
    *out_result = {};
    auto *error = out_result->error_message;
    try {
        BernsteinRfPoisson context(transfer,poisson);
        const auto status = context.prepare(problem,request,diagonal,workspace_bytes,ras_stats,
                                            fp32_stats,budget_bytes,error);
        if (status != Status::ok) return status;
        auto selected = problem;
        selected.apply_right_preconditioner = BernsteinRfPoisson::apply;
        selected.right_preconditioner_user_data = &context;
        selected.krylov_preconditioner_name = fp32_stats ? "bernstein_poisson_fp32_right" :
            ras_stats ? "bernstein_poisson_ras_right" : "bernstein_poisson_right";
        const auto solved = solve_production_cpu_driven_response(selected,out_result);
        if (ras_stats) context.read_ras_stats(*ras_stats);
        if (fp32_stats) context.read_fp32_stats(*fp32_stats);
        return solved;
    } catch (const std::invalid_argument &ex) {
        return fail(error,ex.what());
    } catch (const std::exception &ex) {
        return fail(error,ex.what(),Status::operator_error);
    } catch (...) {
        return fail(error,"Mixed RF preconditioner setup failed",Status::operator_error);
    }
}
} // namespace fullmag::fem::frequency_domain
