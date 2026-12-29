#include "cpu/lagrange_p2/operators.hpp"
#include "cpu/frequency_domain/operators/bernstein_poisson_fp32.hpp"

#include <algorithm>
#include <cstdio>
#include <new>
#include <numeric>

namespace fullmag::fem::lagrange_p2 {

namespace detail {
namespace {

using Correction = frequency_domain::BernsteinPoissonFp32;
constexpr double max_torque_apm = .003;
constexpr double mass_rtol = 1.e-12;

double norm2(const Field &x)
{
    double sum = 0.;
    for (const auto &v : x) sum += std::norm(v);
    if (!std::isfinite(sum)) throw Failure(Status::solve_error,"Nonfinite P2 mixed vector");
    return sum;
}

class LinearSolve {
    const Space &space;
    const bool poisson;
    const double omega;
    Correction factor;

public:
    LinearSolve(const Space &s, Output &out, bool scalar, double frequency, Size retained = 0)
        : space(s), poisson(scalar), omega(frequency)
    {
        poll(s.input);
        const Size base = s.fixed+retained+s.csr_bytes(poisson);
        require(base < s.input.budget_bytes,"Insufficient workspace for P2 CSR and resident factors");
        char error[128]{};
        const auto status = factor.prepare(s.matrix(poisson,omega),s.input.budget_bytes-base,
                                           s.input.cancel,s.input.user,error);
        if (status != Status::ok) throw Failure(status,error);
        const auto stats = factor.stats();
        out.peak_estimate_bytes = std::max(out.peak_estimate_bytes,base+stats.peak_estimate_bytes);
        out.factor_bytes = std::max(out.factor_bytes,stats.factor_bytes);
        out.factor_count += stats.factor_count;
    }

    Size resident() const { return factor.stats().workspace_bytes; }

    Field refine(const Field &rhs, double tolerance, double &relative, Index &iterations)
    {
        const auto &a = space.input;
        const double b2 = norm2(rhs);
        relative = b2 == 0. ? 0. : 1.;
        iterations = 0;
        Field x(rhs.size());
        if (b2 == 0.) return x;
        Field defect(rhs), work(rhs.size());
        char error[128]{};
        while (iterations < a.max_refinements) {
            poll(a);
            const auto status = factor.apply(defect,work,error);
            if (status != Status::ok) throw Failure(status,error);
            for (Size i = 0; i < rhs.size(); ++i) x[i] += work[i];
            // Re-evaluate the entire unscaled FP64 mixed operator. The
            // preconditioner never certifies its own reduced precision result.
            space.apply(poisson,omega,x,work);
            for (Size i = 0; i < rhs.size(); ++i) defect[i] = rhs[i]-work[i];
            ++iterations;
            relative = std::sqrt(norm2(defect)/b2);
            if (relative <= tolerance) return x;
        }
        std::snprintf(error,sizeof(error),"P2 %s: true residual %.9g > %.9g after %u corrections",
                      poisson ? "Poisson" : omega == 0. ? "Newton" : "RF",relative,tolerance,iterations);
        throw Failure(Status::solve_error,error);
    }
};

double inner(const std::vector<double> &x, const std::vector<double> &y)
{
    return std::inner_product(x.begin(),x.end(),y.begin(),0.);
}

// Solve the full projected consistent mass system. Its diagonal is positive
// and is used only as a CG preconditioner. The signed integral of N_i never
// enters a denominator here or in the tangent Newton step.
void torque(const Space &s, const std::vector<double> &residual, Output &out)
{
    std::vector<double> r(residual);
    for (double &x : r) x *= s.input.ms;
    const double b2 = inner(r,r);
    require(std::isfinite(b2),"Nonfinite P2 projected torque RHS");
    out.mass_iterations = 0;
    out.torque_apm = 0.;
    out.mass_residual = 0.;
    if (b2 == 0.) return;
    std::vector<double> h(r.size()), direction(r.size()), work(r.size());
    double last = 0.;
    constexpr Index max_cg = 512;
    while (out.mass_iterations < max_cg) {
        poll(s.input);
        for (Index i = 0; i < s.k; ++i) {
            work[i] = r[i]/s.diagonal[i];
            work[i+s.k] = r[i+s.k]/s.diagonal[i];
        }
        const double rho = inner(r,work);
        const double beta = last == 0. ? 0. : rho/last;
        for (Size i = 0; i < r.size(); ++i) direction[i] = work[i]+beta*direction[i];
        s.mass(direction,work);
        const double den = inner(direction,work);
        if (!(rho > 0. && den > 0. && std::isfinite(den) && std::isfinite(rho))) {
            throw Failure(Status::solve_error,"Lagrange P2 projected mass lost positive definiteness");
        }
        const double step = rho/den;
        for (Size i = 0; i < r.size(); ++i) {
            h[i] += step*direction[i];
            r[i] -= step*work[i];
        }
        ++out.mass_iterations;
        last = rho;
        if (inner(r,r) <= b2*mass_rtol*mass_rtol || out.mass_iterations == max_cg) {
            s.mass(h,work);
            for (Size i = 0; i < r.size(); ++i) r[i] = s.input.ms*residual[i]-work[i];
            out.mass_residual = std::sqrt(inner(r,r)/b2);
            if (out.mass_residual <= mass_rtol) {
                for (Index i = 0; i < s.k; ++i) {
                    const double field = std::hypot(h[i],h[i+s.k]);
                    require(std::isfinite(field),"Nonfinite Lagrange P2 projected torque");
                    out.torque_apm = std::max(out.torque_apm,field);
                }
                return;
            }
            last = 0.; // Restart from the true mass residual.
        }
    }
    char error[128]{};
    std::snprintf(error,sizeof(error),"P2 projected mass CG residual %.9g exceeds %.9g",
                  out.mass_residual,mass_rtol);
    throw Failure(Status::solve_error,error);
}

void retract(Space &s, const Field &change)
{
    double largest = 0.;
    for (Index i = 0; i < s.k; ++i) {
        largest = std::max(largest,std::hypot(change[i].real(),change[s.k+i].real()));
    }
    const double step = largest > .5 ? .5/largest : 1.;
    for (Index i = 0; i < s.k; ++i) {
        Vec &m = s.state[i];
        for (Index j = 0; j < 2; ++j) m += (step*change[j*s.k+i].real())*s.frame[i][j];
        const double norm = std::sqrt(dot(m,m));
        require(norm > 0. && std::isfinite(norm),"Invalid P2 Newton retraction");
        m = (1./norm)*m;
    }
    s.project();
}

void equilibrium(Space &s, Output &out)
{
    const auto &a = s.input;
    const bool rf = a.frequency_hz > 0.;
    const double tolerance = rf ? max_torque_apm : a.torque_tolerance_apm;
    LinearSolve poisson(s,out,true,0.);
    for (;;) {
        Index steps = 0;
        const auto phi = poisson.refine(s.poisson_rhs(),a.poisson_rtol,out.poisson_residual,steps);
        s.update(phi);
        const auto r = s.residual(phi,out);
        torque(s,r,out);
        if (out.steps == 0) {
            out.initial_torque_apm = out.torque_apm;
            out.initial_static_residual = out.static_residual;
        }
        if (a.progress) {
            a.progress(a.user,out.steps,out.torque_apm,out.static_residual,out.mean_m.data(),
                       out.energy_exchange_j,out.energy_demag_j,out.energy_zeeman_j);
        }
        poll(a);
        if (out.torque_apm <= tolerance) return;
        if (rf || out.steps >= a.max_steps) {
            char error[128]{};
            std::snprintf(error,sizeof(error),"P2 %s: torque %.10g A/m > %.10g, relative residual %.9g, steps %u",
                          rf ? "RF input" : "Newton",out.torque_apm,tolerance,out.static_residual,out.steps);
            throw Failure(Status::solve_error,error);
        }
        Field rhs(s.n);
        for (Size i = 0; i < r.size(); ++i) rhs[i] = -r[i];
        LinearSolve newton(s,out,false,0.,poisson.resident());
        double relative = 0.;
        retract(s,newton.refine(rhs,1.e-10,relative,steps));
        ++out.steps;
    }
}

void driven(const Space &s, Output &out)
{
    const auto &a = s.input;
    const double omega = 2.*pi*a.frequency_hz/(a.gamma_b*mu0*a.ms);
    require(omega > 0. && std::isfinite(omega),"Invalid reduced P2 frequency");
    Field rhs(s.n);
    for (Index i = 0; i < s.k; ++i) {
        for (Index j = 0; j < 2; ++j) rhs[j*s.k+i] = s.weights[i]*dot(s.frame[i][j],s.drive);
    }
    out.rf_rhs_norm = std::sqrt(norm2(rhs));
    require(out.rf_rhs_norm > 0.,"Zero tangential RF excitation");
    LinearSolve response(s,out,false,omega);
    const Field x = response.refine(rhs,a.rf_rtol,out.rf_residual,out.refinements);
    out.dm.resize(3*a.nodes);
    for (Index i = 0; i < s.k; ++i) {
        for (int c = 0; c < 3; ++c) {
            const Complex value = s.frame[i][0][c]*x[i]+s.frame[i][1][c]*x[s.k+i];
            require(std::isfinite(std::norm(value)),"Nonfinite P2 RF solution");
            out.dm[3ull*s.mag.node[i]+c] = value;
            out.mean_dm[c] += (s.weights[i]/s.volume)*value;
        }
    }
    for (const auto &v : out.mean_dm) require(std::isfinite(std::norm(v)),"Nonfinite mean P2 RF response");
}

void run(const Input &a, Output &out)
{
    poll(a);
    if (!available()) throw Failure(Status::unavailable,"Lagrange P2 requires MFEM and oneMKL, fallback=none");
    require(a.gamma_b > 0. && std::isfinite(a.gamma_b) && a.alpha >= 0. && std::isfinite(a.alpha) &&
            a.frequency_hz >= 0. && std::isfinite(a.frequency_hz),"Invalid Lagrange P2 dynamic parameters");
    require(a.torque_tolerance_apm > 0. && a.torque_tolerance_apm <= max_torque_apm &&
            a.poisson_rtol > 0. && a.poisson_rtol <= 2.e-12 &&
            a.rf_rtol > 0. && a.rf_rtol < 1. && a.max_refinements > 0 &&
            (a.frequency_hz > 0. || a.max_steps > 0),"Invalid P2 solve limits, torque must be in (0,0.003] A/m");
    Space s(a);
    out.active_nodes = s.k;
    out.free_potential = s.p;
    out.mixed_dofs = s.n;
    equilibrium(s,out);
    if (a.frequency_hz > 0.) driven(s,out);
    poll(a);
    out.m.resize(3*a.nodes);
    for (Index i = 0; i < s.k; ++i) {
        for (int c = 0; c < 3; ++c) out.m[3ull*s.mag.node[i]+c] = s.state[i][c];
    }
}

} // namespace
} // namespace detail

bool available() noexcept
{
#if FULLMAG_HAS_MFEM_STACK
    return frequency_domain::BernsteinPoissonFp32::available();
#else
    return false;
#endif
}

frequency_domain::FrequencyDomainStatus solve(const Input &a, Output &out, char error[128]) noexcept
{
    using detail::Status;
    out = {};
    if (error) error[0] = '\0';
    const auto reject = [&](Status code, const char *why) {
        if (error) std::snprintf(error,128,"%s",why);
        out.dm.clear();
        out.m.clear();
        return code;
    };
    try {
        detail::run(a,out);
        return Status::ok;
    } catch (const detail::Failure &e) {
        return reject(e.status,e.what());
    } catch (const std::bad_alloc &) {
        return reject(Status::operator_error,"Allocation failed in Lagrange P2, fallback=none");
    } catch (const std::exception &e) {
        return reject(Status::operator_error,e.what());
    } catch (...) {
        return reject(Status::operator_error,"Unknown Lagrange P2 failure");
    }
}

} // namespace fullmag::fem::lagrange_p2
