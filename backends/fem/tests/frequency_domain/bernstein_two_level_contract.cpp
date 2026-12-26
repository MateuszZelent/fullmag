#include "cpu/frequency_domain/bernstein_two_level.hpp"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace {

namespace fd = fullmag::fem::frequency_domain;
using Status = fd::FrequencyDomainStatus;
using Vec = std::vector<double>;
constexpr int n = 10, nt = 2*n;
constexpr double gamma0 = 2.211e5, mu0 = 1.2566370614359172954e-6;

void check(bool condition, const char *why)
{
    if (!condition) {
        std::fprintf(stderr,"FAIL: %s\n",why);
        std::exit(EXIT_FAILURE);
    }
}

// Small dense physical pencil. Its nonlocal rank-one term must remain in
// every true residual but is deliberately absent from the preconditioner.
struct Model {
    double h[nt][nt]{};
    double alpha[n]{};
};

Status stiffness(void *data, const double *x, double *out, char *) noexcept
{
    const auto &h = static_cast<Model *>(data)->h;
    for (int i = 0; i < n; ++i) {
        double hx = 0., hy = 0.;
        for (int j = 0; j < nt; ++j) {
            hx += h[2*i][j]*x[j];
            hy += h[2*i+1][j]*x[j];
        }
        out[2*i] = gamma0*hy;
        out[2*i+1] = -gamma0*hx;
    }
    return Status::ok;
}

Status mass(void *data, const double *x, double *out, char *) noexcept
{
    const auto &alpha = static_cast<Model *>(data)->alpha;
    for (int i = 0; i < n; ++i) {
        out[2*i] = x[2*i]+alpha[i]*x[2*i+1];
        out[2*i+1] = x[2*i+1]-alpha[i]*x[2*i];
    }
    return Status::ok;
}

void two_level_contract()
{
    using Transfer = fd::BernsteinTangentTransfer;
    const std::vector<Transfer::Endpoints> pairs{{1,3},{0,2},{0,3},{2,3},{0,1},{1,2}};
    std::vector<fd::TangentFrameNode> frames(n);
    std::vector<fd::TangentOperatorEdgeBlock> edges;
    Model model;
    Vec volumes(n), moments(n), inv(n), diag(4*n), parallel(n), re(nt), im(nt);
    for (int i = 0; i < n; ++i) {
        const double a = .37*i, b = .51*i, c = .23*i;
        const double u[] = {std::cos(a)*std::cos(b),std::cos(a)*std::sin(b),-std::sin(a)};
        const double v[] = {-std::sin(b),std::cos(b),0.};
        auto &f = frames[i];
        f.m[0] = std::sin(a)*std::cos(b);
        f.m[1] = std::sin(a)*std::sin(b);
        f.m[2] = std::cos(a);
        for (int j = 0; j < 3; ++j) {
            f.e1[j] = std::cos(c)*u[j]+std::sin(c)*v[j];
            f.e2[j] = std::cos(c)*v[j]-std::sin(c)*u[j];
        }
        volumes[i] = (1.+.2*i)*1.e-26;
        moments[i] = volumes[i]*(4.e5+1.e5*i);
        inv[i] = 1./(mu0*moments[i]);
        parallel[i] = 6.e5+3.e4*i;
        diag[4*i] = -parallel[i];
        diag[4*i+1] = diag[4*i+2] = 1.2e4;
        diag[4*i+3] = -7.5e5+1.e4*i;
        model.alpha[i] = .02+.001*i;
        for (int p = 0; p < 2; ++p) for (int q = 0; q < 2; ++q) {
            model.h[2*i+p][2*i+q] = diag[4*i+2*p+q];
        }
        for (int j = 0; j < i; ++j) {
            const double s = (i+j)%3 == 0 ? -3.e-23 : 3.e-23;
            fd::TangentOperatorEdgeBlock edge;
            edge.node_i = j;
            edge.node_j = i;
            edge.stiffness = s;
            edges.push_back(edge);
            for (int p = 0; p < 2; ++p) for (int q = 0; q < 2; ++q) {
                const double r = fd::dot3(p ? f.e2 : f.e1, q ? frames[j].e2 : frames[j].e1);
                model.h[2*i+p][2*j+q] = inv[i]*s*r;
                model.h[2*j+q][2*i+p] = inv[j]*s*r;
            }
        }
    }
    for (int i = 0; i < nt; ++i) {
        re[i] = std::cos(.42*i+.43);
        im[i] = std::cos(.42*(i+nt)+.43);
        for (int j = 0; j < nt; ++j) {
            model.h[i][j] -= 1.2e4*std::sin(.35*i+.1)*std::sin(.35*j+.1);
        }
    }
    char error[128]{};
    Transfer transfer;
    check(transfer.prepare(pairs,frames,volumes,moments,error) == Status::ok,error);
    const double frequency = 14.263e9;
    fd::DrivenFrequencyResponseSolveRequest request{};
    request.execution_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
    auto &spec = request.solve_request;
    spec.frequency_count = 1;
    spec.frequencies_hz = &frequency;
    spec.operator_request.gamma0 = gamma0;
    spec.operator_request.node_count = n;
    spec.operator_request.tangent_dof_count = nt;
    // As in the C ABI, the active exchange flag comes from the MFEM descriptor.
    auto &m = request.mfem_validation_problem;
    m.enabled = true;
    m.descriptor.exchange_enabled = true;
    m.descriptor.tangent_dof_count = nt;
    m.descriptor.node_count = m.node_count = n;
    m.nodes = frames.data();
    m.alpha_per_node = model.alpha;
    m.alpha_value_count = n;
    m.exchange_edges = edges.data();
    m.exchange_edge_count = edges.size();
    fd::DrivenFrequencyResponseLinearizationPhysics physics{};
    physics.exchange_inv_mu0_ms_volume = inv.data();
    physics.exchange_inv_mu0_ms_volume_len = n;
    physics.static_h_eff_parallel_a_per_m = parallel.data();
    physics.static_h_eff_parallel_a_per_m_len = n;
    physics.observable_node_volumes_m3 = volumes.data();
    physics.observable_node_volumes_m3_len = n;
    request.linearization_physics = &physics;

    fd::LinearizedDynamicPencilRealCallbacks callbacks{};
    callbacks.context = &model;
    callbacks.apply_l = stiffness;
    callbacks.apply_b_alpha = mass;
    const auto pencil = fd::LinearizedDynamicPencil::from_real_callbacks(
        fd::dynamic_pencil_metadata_from_legacy_gamma0(gamma0,request.phase_convention),
        nt,callbacks,"two_level_fixture","two_level_fixture.v1");
    fd::ProductionCpuDrivenResponseProblem problem{};
    problem.tangent_dof_count = nt;
    problem.frequencies_hz = &frequency;
    problem.frequency_count = 1;
    problem.drive_real = re.data();
    problem.drive_imag = im.data();
    problem.apply_stiffness = stiffness;
    problem.apply_mass = mass;
    problem.operator_user_data = &model;
    problem.linearized_dynamic_pencil = &pencil;
    problem.relative_tolerance = 1.e-11;
    problem.restart_iterations = 40;
    problem.max_iterations = 80;
    Vec x(nt), y(nt), x0(nt), y0(nt);
    problem.response_capacity = nt;
    problem.out_response_real = x0.data();
    problem.out_response_imag = y0.data();
    fd::ProductionCpuDrivenResponseResult reference{}, result{};
    check(fd::solve_production_cpu_driven_response(problem,&reference) == Status::ok,
          reference.error_message);
    problem.out_response_real = x.data();
    problem.out_response_imag = y.data();
    auto solve = [&]() {
        return fd::solve_bernstein_two_level_cpu(problem,request,diag,transfer,&result);
    };
    check(solve() == Status::ok,result.error_message);
    check(result.right_preconditioner_applied && result.right_preconditioner_apply_count > 1 &&
          result.right_preconditioner_probe_available && !result.right_preconditioner_auto_disabled &&
          std::strcmp(result.krylov_preconditioner,"bernstein_p2_p1_gs_right") == 0,
          "explicit right preconditioner was used");
    check(result.solver_relative_tolerance == problem.relative_tolerance &&
          result.relative_residual_l2_norm <= problem.relative_tolerance &&
          result.max_iterations_for_frequency == problem.max_iterations,
          "original outer GMRES policy and true residual");
    // Independent dense complex oracle with S, lifted Cartesian frames,
    // R=(D1 J)^-1 P* D2 J, and two triangular solves on C=R A_local P.
    check(std::abs(result.right_preconditioner_probe_relative_residual_l2_norm
                   - .11577450161180974) < 3.e-12, "two-level probe versus dense complex algebra");
    check(std::abs(x[2]*1.e12-6.695289046678793) < 1.e-8 &&
          std::abs(y[2]*1.e12-11.05007984706209) < 1.e-8,
          "dense true response includes nonlocal contribution");
    for (int i = 0; i < nt; ++i) {
        check(std::abs(x[i]-x0[i]) < 1.e-20 && std::abs(y[i]-y0[i]) < 1.e-20,
              "preconditioned and original response agree");
    }
    problem.auto_disable_harmful_right_preconditioner = true;
    check(solve() == Status::validation_error, "no automatic fallback");
    problem.auto_disable_harmful_right_preconditioner = false;
    spec.operator_request.strict_gpu = true;
    check(solve() == Status::validation_error, "never substitute CPU for GPU");
    spec.operator_request.strict_gpu = false;
    const auto old_frame = frames[4];
    frames[4].e1[0] += .125;
    check(solve() == Status::validation_error, "stale frame");
    frames[4] = old_frame;
    inv[5] *= 2.;
    check(solve() == Status::validation_error, "mismatched moment");
    inv[5] *= .5;
    const double resonant = fd::omega_rad_s_from_frequency_hz(frequency)/gamma0;
    model.alpha[5] = 0.;
    diag[20] = diag[23] = -resonant;
    diag[21] = diag[22] = 0.;
    check(solve() == Status::operator_error && result.right_preconditioner_apply_count == 0,
          "singular block must stop before GMRES");
}

} // namespace

int main()
{
    two_level_contract();
    std::puts("PASS: fem_bernstein_two_level_contract");
    return EXIT_SUCCESS;
}
