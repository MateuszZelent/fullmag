#include "cpu/frequency_domain/bernstein_two_level.hpp"

#include "frequency_domain/checked_extent.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdio>
#include <exception>
#include <limits>
#include <vector>

namespace fullmag::fem::frequency_domain {
namespace {

using Status = FrequencyDomainStatus;
using Complex = std::complex<double>;
using Block = std::array<Complex,4>;
using Vec2 = std::array<Complex,2>;
using Rotation = std::array<double,4>;

Status fail(char error[128], const char *why, Status status = Status::validation_error) noexcept
{
    if (error) std::snprintf(error,128,"%s",why);
    return status;
}

bool finite(const Block &a) noexcept
{
    return std::all_of(a.begin(),a.end(),[](Complex z) {
        return std::isfinite(z.real()) && std::isfinite(z.imag());
    });
}

bool invert(Block &b) noexcept
{
    if (!finite(b)) return false;
    double scale = 0.;
    for (auto v : b) scale = std::max(scale,std::abs(v));
    if (!(scale > 0.) || !std::isfinite(scale)) return false;
    for (auto &v : b) v /= scale;
    const auto det = b[0]*b[3]-b[1]*b[2];
    if (!(std::abs(det) > 64.*std::numeric_limits<double>::epsilon())) return false;
    b = {b[3]/det/scale, -b[1]/det/scale, -b[2]/det/scale, b[0]/det/scale};
    return finite(b);
}

Vec2 multiply(const Block &a, const Vec2 &x) noexcept
{
    return {a[0]*x[0]+a[1]*x[1],a[2]*x[0]+a[3]*x[1]};
}

Vec2 read_pair(const double *x, std::size_t n, std::size_t i) noexcept
{
    return {Complex(x[2*i],x[2*(n+i)]),Complex(x[2*i+1],x[2*(n+i)+1])};
}

void write_pair(double *x, std::size_t n, std::size_t i, const Vec2 &v) noexcept
{
    x[2*i] = v[0].real();
    x[2*i+1] = v[1].real();
    x[2*(n+i)] = v[0].imag();
    x[2*(n+i)+1] = v[1].imag();
}

Rotation rotate(const TangentFrameNode &i, const TangentFrameNode &j) noexcept
{
    return {dot3(i.e1,j.e1),dot3(i.e1,j.e2),dot3(i.e2,j.e1),dot3(i.e2,j.e2)};
}

template<typename T>
bool fits(std::uint64_t count) noexcept
{
    std::size_t bytes = 0;
    return checked_bytes_limited(count,sizeof(T),kMaxFrequencyDomainWorkspaceBytes,bytes)
        == CheckedExtentStatus::ok;
}

} // namespace

FrequencyDomainStatus validate_bernstein_rf_space(
    const ProductionCpuDrivenResponseProblem &problem,
    const DrivenFrequencyResponseSolveRequest &request,
    const std::vector<double> &diagonal,
    const BernsteinTangentTransfer &transfer,
    double &omega, char error[128]) noexcept
{
    const auto n = transfer.fine().volume_m3.size();
    const auto nv = transfer.coarse().volume_m3.size();
    const auto &m = request.mfem_validation_problem;
    const auto &spec = request.solve_request;
    const auto &op = spec.operator_request;
    const auto *phys = request.linearization_physics;
    const auto *pencil = problem.linearized_dynamic_pencil;
    if (request.abi_version != kDrivenFrequencyResponseSolveRequestAbiVersion ||
        request.execution_lane != DrivenFrequencyResponseExecutionLane::production_cpu ||
        op.strict_gpu || !m.enabled || m.descriptor.periodic_reduced_mesh ||
        m.descriptor.boundary_kind != FrequencyDomainBoundaryKind::open_boundary ||
        op.boundary_kind != FrequencyDomainBoundaryKind::open_boundary ||
        request.has_floquet_k_vector || request.floquet_periodic_pair_count ||
        request.magnetic_periodic_constraint_set_count ||
        request.magnetostatic_periodic_constraint_set_count || m.static_periodic_node_pair_count ||
        request.requires_periodic_airbox_dynamic_demag ||
        request.requires_floquet_airbox_dynamic_demag ||
        request.periodic_airbox_coupled_block_problem.enabled ||
        problem.project_block || problem.logical_delta_phi_dof_count ||
        problem.apply_complex_stiffness || problem.apply_complex_mass ||
        problem.apply_right_preconditioner || problem.fallback_apply_right_preconditioner ||
        problem.auto_disable_harmful_right_preconditioner) {
        return fail(error,"Bernstein two-level requires explicit open CPU GMRES without fallback");
    }
    if (!nv || n <= nv ||
        problem.tangent_dof_count != 2*n || op.tangent_dof_count != 2*n ||
        op.node_count != n || m.node_count != n || m.descriptor.node_count != n ||
        m.descriptor.tangent_dof_count != 2*n || !m.nodes || diagonal.size() != 4*n ||
        !m.descriptor.exchange_enabled ||
        !m.exchange_edges || !m.exchange_edge_count ||
        !fits<TangentOperatorEdgeBlock>(m.exchange_edge_count) ||
        !phys || !phys->exchange_inv_mu0_ms_volume ||
        phys->exchange_inv_mu0_ms_volume_len != n ||
        !phys->observable_node_volumes_m3 || phys->observable_node_volumes_m3_len != n ||
        !phys->static_h_eff_parallel_a_per_m || phys->static_h_eff_parallel_a_per_m_len != n ||
        m.alpha_value_count != (m.alpha_per_node ? n : 0)) {
        return fail(error,"Incomplete Bernstein two-level space, magnetic rows or local blocks");
    }
    if (!pencil || pencil->dimension() != 2*n ||
        !problem.apply_mass || !problem.apply_stiffness || !problem.drive_real ||
        request.phase_convention != FrequencyDomainPhaseConvention::exp_i_omega_t ||
        pencil->metadata().phase_convention != request.phase_convention ||
        spec.phase_convention != request.phase_convention ||
        !(op.gamma0 > 0.) || !std::isfinite(op.gamma0) ||
        !std::isfinite(op.alpha) || op.alpha < 0. ||
        pencil->metadata().gamma0_m_per_a_s != op.gamma0 ||
        problem.angular_frequency_sign != 1. || problem.frequency_count != 1 ||
        spec.frequency_count != 1 || !problem.frequencies_hz || !spec.frequencies_hz ||
        problem.frequencies_hz[0] != spec.frequencies_hz[0]) {
        return fail(error,"Bernstein two-level requires one matching canonical physical RF pencil");
    }
    omega = omega_rad_s_from_frequency_hz(problem.frequencies_hz[0]);
    if (!(omega > 0.) || !std::isfinite(omega)) return fail(error,"Invalid two-level frequency");
    return Status::ok;
}

// Lifetime is confined to one call of solve_production_cpu_driven_response.
// The original fine operator remains responsible for all true residuals.
class BernsteinRfTwoLevel {
    struct Neighbor {
        std::uint32_t column;
        Block block;
    };

    struct Row {
        Block diagonal{};
        std::vector<Neighbor> neighbors;
    };

public:
    BernsteinRfTwoLevel(
        const DrivenFrequencyResponseSolveRequest &request,
        const BernsteinTangentTransfer &transfer)
        : request_(request), transfer_(transfer), n_(transfer.fine().volume_m3.size()),
          nv_(transfer.coarse().volume_m3.size()) {}

    Status prepare(const ProductionCpuDrivenResponseProblem &problem,
                   const std::vector<double> &diagonal, char error[128])
    {
        const auto validation = validate_bernstein_rf_space(
            problem,request_,diagonal,transfer_,omega_,error);
        if (validation != Status::ok) return validation;
        if (transfer_.edges_.size() != n_-nv_ || !fits<Row>(nv_) ||
            !fits<Block>(n_) || !fits<Neighbor>(2ull*(n_-nv_))) {
            return fail(error,"Incomplete Bernstein two-level space or unsupported extent");
        }
        const auto &m = request_.mfem_validation_problem;
        const auto &op = request_.solve_request.operator_request;
        const auto *phys = request_.linearization_physics;

        // A P2 element couples only endpoints belonging to the same tet.
        // Its coarse entries therefore fit on the original P1 adjacency.
        rows_.resize(nv_);
        std::vector<std::size_t> degrees(nv_,0);
        for (const auto &edge : transfer_.edges_) {
            ++degrees[edge.vertices[0]];
            ++degrees[edge.vertices[1]];
        }
        for (std::size_t i = 0; i < nv_; ++i) rows_[i].neighbors.reserve(degrees[i]);
        for (std::size_t e = 0; e < transfer_.edges_.size(); ++e) {
            const auto &edge = transfer_.edges_[e];
            for (int k = 0; k < 2; ++k) {
                const auto a = edge.vertices[k];
                const auto r = rotate(m.nodes[nv_+e],m.nodes[a]);
                for (int l = 0; l < 4; ++l) {
                    if (.5*r[l] != edge.block[k][l]) return fail(error,"Stale RF transfer frames");
                }
                rows_[a].neighbors.push_back({edge.vertices[1-k],{}});
            }
        }
        for (auto &row : rows_) {
            std::sort(row.neighbors.begin(),row.neighbors.end(),
                      [](const Neighbor &a, const Neighbor &b){ return a.column < b.column; });
        }

        fine_inverse_.resize(n_);
        const auto *inverse = phys->exchange_inv_mu0_ms_volume;
        constexpr double mu0 = 1.2566370614359172954e-6;
        const auto &fine = transfer_.fine();
        for (std::size_t i = 0; i < n_; ++i) {
            const auto *h = diagonal.data()+4*i;
            const double alpha = m.alpha_per_node ? m.alpha_per_node[i] : op.alpha;
            if (!(std::abs(mu0*fine.moment_am2[i]*inverse[i]-1.) < 2.e-12) ||
                !(std::abs(phys->observable_node_volumes_m3[i]/fine.volume_m3[i]-1.) < 2.e-12) ||
                !std::isfinite(phys->static_h_eff_parallel_a_per_m[i]) ||
                !std::isfinite(alpha) || alpha < 0.) {
                return fail(error,"Inconsistent Bernstein RF measures, restoring field or damping");
            }
            // -K+i omega M = gamma0 J H + i omega (I-alpha J).
            const Complex iw(0.,omega_);
            auto &a = fine_inverse_[i];
            a = {-op.gamma0*h[2]+iw, -op.gamma0*h[3]+iw*alpha,
                 op.gamma0*h[0]-iw*alpha, op.gamma0*h[1]+iw};
            if (!scatter(i,i,a) || !invert(a)) {
                return fail(error,"Invalid or singular Bernstein P2 diagonal",Status::operator_error);
            }
        }
        for (std::uint64_t k = 0; k < m.exchange_edge_count; ++k) {
            if ((k & 16383u) == 0 && problem.cancel_requested &&
                problem.cancel_requested(problem.cancel_user_data)) {
                return fail(error,"Bernstein two-level preparation interrupted",Status::interrupted);
            }
            const auto &e = m.exchange_edges[k];
            const auto i = e.node_i, j = e.node_j;
            if (e.kind != FrequencyDomainOperatorTermKind::exchange ||
                i >= n_ || j >= n_ || i == j || !std::isfinite(e.stiffness)) {
                return fail(error,"Invalid exchange pair in Bernstein two-level model");
            }
            const auto r = rotate(m.nodes[i],m.nodes[j]);
            const double a = op.gamma0*inverse[i]*e.stiffness;
            const double b = op.gamma0*inverse[j]*e.stiffness;
            if (!scatter(i,j,{-a*r[2],-a*r[3],a*r[0],a*r[1]}) ||
                !scatter(j,i,{-b*r[1],-b*r[3],b*r[0],b*r[2]})) {
                return fail(error,"Exchange pair lies outside the active P1 graph");
            }
        }
        for (auto &row : rows_) {
            if (!invert(row.diagonal)) {
                return fail(error,"Singular Bernstein coarse diagonal",Status::operator_error);
            }
            for (const auto &entry : row.neighbors) {
                if (!finite(entry.block)) {
                    return fail(error,"Nonfinite Bernstein coarse coupling",Status::operator_error);
                }
            }
        }
        fine_work_.resize(4*n_);
        rhs_.resize(4*nv_);
        solution_.resize(4*nv_);
        return Status::ok;
    }

    static Status apply(void *context, double omega, const double *in, double *out,
                        std::uint64_t count, char error[128]) noexcept
    {
        auto *self = static_cast<BernsteinRfTwoLevel *>(context);
        if (!self || !in || !out || in == out || count != 2*self->n_ || omega != self->omega_) {
            return fail(error,"Bernstein two-level callback extent or frequency mismatch");
        }
        return self->correct(in,out,error);
    }

private:
    // Each fine row has one vertex support or two edge endpoints.
    const double *support(std::size_t i, int k, std::uint32_t &vertex) const noexcept
    {
        if (i < nv_) {
            static constexpr double identity[] = {1.,0.,0.,1.};
            vertex = static_cast<std::uint32_t>(i);
            return identity;
        }
        const auto &e = transfer_.edges_[i-nv_];
        vertex = e.vertices[k];
        return e.block[k];
    }

    bool scatter(std::size_t i, std::size_t j, const Block &a) noexcept
    {
        for (int p = 0; p < (i < nv_ ? 1 : 2); ++p) {
            std::uint32_t v;
            const auto *l = support(i,p,v);
            const double w = transfer_.fine().moment_am2[i]/transfer_.coarse().moment_am2[v];
            // R_vi = -J P_iv^T J W_i/W_v, not P_iv^T.
            const Block left{
                w*(l[3]*a[0]-l[1]*a[2]), w*(l[3]*a[1]-l[1]*a[3]),
                w*(l[0]*a[2]-l[2]*a[0]), w*(l[0]*a[3]-l[2]*a[1])};
            for (int q = 0; q < (j < nv_ ? 1 : 2); ++q) {
                std::uint32_t u;
                const auto *r = support(j,q,u);
                auto &row = rows_[v];
                Block *dst = &row.diagonal;
                if (u != v) {
                    auto it = std::lower_bound(row.neighbors.begin(),row.neighbors.end(),u,
                        [](const Neighbor &entry, std::uint32_t col){ return entry.column < col; });
                    if (it == row.neighbors.end() || it->column != u) return false;
                    dst = &it->block;
                }
                for (int t = 0; t < 2; ++t) {
                    (*dst)[2*t] += left[2*t]*r[0] + left[2*t+1]*r[2];
                    (*dst)[2*t+1] += left[2*t]*r[1] + left[2*t+1]*r[3];
                }
            }
        }
        return true;
    }

    void update(std::size_t i) noexcept
    {
        auto b = read_pair(rhs_.data(),nv_,i);
        const auto &row = rows_[i];
        for (const auto &e : row.neighbors) {
            const auto t = multiply(e.block,read_pair(solution_.data(),nv_,e.column));
            b[0] -= t[0];
            b[1] -= t[1];
        }
        write_pair(solution_.data(),nv_,i,multiply(row.diagonal,b));
    }

    Status correct(const double *in, double *out, char error[128]) noexcept
    {
        for (std::size_t i = 0; i < n_; ++i) {
            write_pair(out,n_,i,multiply(fine_inverse_[i],read_pair(in,n_,i)));
        }
        // z=D_f^-1 r. The model defect is exactly -A_off z. Stream the
        // physical exchange pairs once without any dynamic demag call.
        std::fill(fine_work_.begin(),fine_work_.end(),0.);
        const auto &m = request_.mfem_validation_problem;
        const auto gamma = request_.solve_request.operator_request.gamma0;
        const auto *inverse = request_.linearization_physics->exchange_inv_mu0_ms_volume;
        for (std::uint64_t k = 0; k < m.exchange_edge_count; ++k) {
            const auto &e = m.exchange_edges[k];
            const auto i = e.node_i, j = e.node_j;
            const auto r = rotate(m.nodes[i],m.nodes[j]);
            const double a = gamma*inverse[i]*e.stiffness;
            const double b = gamma*inverse[j]*e.stiffness;
            for (std::size_t part = 0; part < 2; ++part) {
                const auto p = 2*(part*n_+i), q = 2*(part*n_+j);
                fine_work_[p] += a*(r[2]*out[q]+r[3]*out[q+1]);
                fine_work_[p+1] -= a*(r[0]*out[q]+r[1]*out[q+1]);
                fine_work_[q] += b*(r[1]*out[p]+r[3]*out[p+1]);
                fine_work_[q+1] -= b*(r[0]*out[p]+r[2]*out[p+1]);
            }
        }
        auto status = transfer_.restrict_residual(BernsteinTangentTransfer::Restriction::native_rf,
            fine_work_.data(),fine_work_.size(),rhs_.data(),rhs_.size(),error);
        if (status != Status::ok) return status;
        std::fill(solution_.begin(),solution_.end(),0.);
        for (std::size_t i = 0; i < nv_; ++i) update(i);
        for (std::size_t i = nv_; i > 0; --i) update(i-1);
        status = transfer_.prolong(solution_.data(),solution_.size(),
                                   fine_work_.data(),fine_work_.size(),error);
        if (status != Status::ok) return status;
        for (std::size_t i = 0; i < fine_work_.size(); ++i) {
            out[i] += fine_work_[i];
            if (!std::isfinite(out[i])) {
                return fail(error,"Nonfinite Bernstein two-level correction",Status::operator_error);
            }
        }
        return Status::ok;
    }

    const DrivenFrequencyResponseSolveRequest &request_;
    const BernsteinTangentTransfer &transfer_;
    std::size_t n_, nv_;
    double omega_ = 0.;
    std::vector<Row> rows_;
    std::vector<Block> fine_inverse_;
    std::vector<double> fine_work_, rhs_, solution_;
};

FrequencyDomainStatus solve_bernstein_two_level_cpu(
    const ProductionCpuDrivenResponseProblem &problem,
    const DrivenFrequencyResponseSolveRequest &request,
    const std::vector<double> &block_jacobi_effective_field_blocks,
    const BernsteinTangentTransfer &transfer,
    ProductionCpuDrivenResponseResult *out_result) noexcept
{
    if (!out_result) return Status::validation_error;
    *out_result = {};
    auto *error = out_result->error_message;
    try {
        BernsteinRfTwoLevel context(request,transfer);
        const auto status = context.prepare(problem,block_jacobi_effective_field_blocks,error);
        if (status != Status::ok) return status;
        auto selected = problem;
        selected.apply_right_preconditioner = BernsteinRfTwoLevel::apply;
        selected.right_preconditioner_user_data = &context;
        selected.krylov_preconditioner_name = "bernstein_p2_p1_gs_right";
        return solve_production_cpu_driven_response(selected,out_result);
    } catch (const std::exception &ex) {
        return fail(error,ex.what(),Status::operator_error);
    } catch (...) {
        return fail(error,"Bernstein RF preconditioner setup failed",Status::operator_error);
    }
}

} // namespace fullmag::fem::frequency_domain
