#include "cpu/frequency_domain/bernstein_two_level.hpp"
#include "cpu/frequency_domain/bernstein_poisson.hpp"
#include "fullmag_fem.h"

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
          result.max_iterations_for_frequency == result.total_iteration_count &&
          result.max_iterations_for_frequency > 0 &&
          result.max_iterations_for_frequency <= problem.max_iterations,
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
    // Synthetic free K, S and Q. Deliberately keep the physical rank-one
    // operator above independent so the preconditioner cannot replace it.
    fd::BernsteinPoissonBlocks blocks;
    blocks.coarse_count = 4;
    blocks.k_row_ptr.push_back(0);
    blocks.s_row_ptr.push_back(0);
    for (std::uint32_t i = 0; i < n; ++i) {
        blocks.q_vertices.push_back(i < 4 ? Transfer::Endpoints{i,i} : pairs[i-4]);
        blocks.magnetic_to_potential.push_back(i);
        blocks.k_col.push_back(i);
        blocks.k_value.push_back(1.e-8);
        blocks.k_row_ptr.push_back(i+1);
        for (std::uint32_t j = 0; j < n; ++j) {
            blocks.s_col.push_back(j);
            const auto c = 1.e-12*std::cos(.609*i);
            blocks.s_value.push_back({c*std::sin(.7*j+.1),c*std::sin(.7*j+.45)});
        }
        blocks.s_row_ptr.push_back(blocks.s_col.size());
    }
    blocks.storage_bytes = 4096;
    m.descriptor.demag_enabled = true;
    std::uint64_t workspace = 0;
    const auto mixed = [&]() {
        return fd::solve_bernstein_poisson_cpu(
            problem,request,diag,transfer,blocks,workspace,&result);
    };
    check(mixed() == Status::ok,result.error_message);
    // Independent dense block solves on [T A0, mu0 S*; mu0 S, -mu0 K].
    // Compare the probe before GMRES can hide an incorrect S, T, P or Q.
    check(workspace > blocks.storage_bytes && result.right_preconditioner_applied &&
          !result.right_preconditioner_auto_disabled && result.right_preconditioner_probe_available &&
          std::strcmp(result.krylov_preconditioner,"bernstein_poisson_right") == 0 &&
          std::abs(result.right_preconditioner_probe_relative_residual_l2_norm
                   - .22200197528317375) < 3.e-12,"coupled probe versus independent dense cycle");
    for (int i = 0; i < nt; ++i)
        check(std::abs(x[i]-x0[i]) < 1.e-20 && std::abs(y[i]-y0[i]) < 1.e-20,
              "mixed cycle preserves original physical solution");
    fd::BernsteinFp32Stats stats;
    auto fp32 = [&](std::uint64_t budget) {
        return fd::solve_bernstein_poisson_cpu(
            problem,request,diag,transfer,blocks,workspace,&result,nullptr,&stats,budget);
    };
    check(fp32(4096) == Status::validation_error && !workspace && !stats.factor_count,
          "no fallback on insufficient FP32 preconditioner budget");
    if (fd::BernsteinPoissonFp32::available()) {
        constexpr std::uint64_t limit = 1ull << 30;
        check(fp32(limit) == Status::ok,result.error_message);
        check(stats.dofs == nt+n && stats.factor_count == 1 && stats.apply_count &&
              stats.apply_count == result.right_preconditioner_apply_count &&
              stats.factor_bytes && stats.factor_bytes <= workspace &&
              workspace <= stats.peak_estimate_bytes && stats.peak_estimate_bytes <= limit &&
              std::strcmp(result.krylov_preconditioner,"bernstein_poisson_fp32_right") == 0 &&
              result.relative_residual_l2_norm <= problem.relative_tolerance,
              "global mixed correction, single factor, double outer GMRES");
        for (int i = 0; i < nt; ++i)
            check(std::abs(x[i]-x0[i]) < 1.e-20 && std::abs(y[i]-y0[i]) < 1.e-20,
                  "FP32 preconditioning preserves original FP64 physical solution");
    }
    blocks.magnetic_to_potential[4] = 0;
    check(mixed() == Status::validation_error && !workspace,"wrong potential support");
    blocks.magnetic_to_potential[4] = 4;
    blocks.storage_bytes = 5ull << 30;
    check(mixed() == Status::validation_error && !workspace,"mixed memory budget");
    m.descriptor.demag_enabled = false;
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

// Exercise the C boundary, including the actual right-preconditioner
// dispatch and setup, with one active Bernstein tetrahedron.
void open_cpu_v4_contract()
{
    const double frequency = 14.263e9;
    const double field[] = {0.,0.,6.e5};
    Vec m(3*n), v(n), w(n), scale(n), longitudinal(n), drive(nt);
    std::vector<fullmag_fem_frequency_domain_exchange_edge> exchange;
    for (int i = 0; i < n; ++i) {
        m[3*i+2] = 1.;
        v[i] = (1.+.1*i)*1.e-25;
        w[i] = v[i]*4.e5;
        scale[i] = 2./(mu0*w[i]);
        drive[2*i+1] = -gamma0;
        for (int j = 0; j < i; ++j) {
            fullmag_fem_frequency_domain_exchange_edge edge{};
            edge.node_i = j;
            edge.node_j = i;
            edge.stiffness = -3.e-23;
            exchange.push_back(edge);
        }
    }
    fullmag_fem_frequency_domain_driven_response_request req{};
    req.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    req.struct_size = sizeof(req);
    req.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    req.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    req.node_count = n;
    req.tangent_dof_count = nt;
    req.gamma0 = gamma0;
    req.alpha = .02;
    req.frequencies_hz = &frequency;
    req.frequency_count = 1;
    req.mfem_operator_enabled = 1;
    req.mfem_include_zeeman = 1;
    req.mfem_equilibrium_m = m.data();
    req.mfem_equilibrium_m_value_count = m.size();
    req.mfem_h_ext_a_per_m = field;
    req.mfem_h_ext_value_count = 3;
    req.drive_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS;
    req.require_nonzero_rhs = 1;
    req.mfem_drive_real = drive.data();
    req.mfem_drive_real_value_count = nt;
    req.mfem_exchange_edges = exchange.data();
    req.mfem_exchange_edge_count = exchange.size();
    req.mfem_observable_uniform_ms = 4.e5;
    req.solver_relative_tolerance = 1.e-11;
    req.solver_max_iterations = 80;
    req.solver_restart_iterations = 40;
    req.reserved_contract_flags =
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL <<
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
    std::uint32_t pairs[] = {1,3, 0,2, 0,3, 2,3, 0,1, 1,2};
    fullmag_fem_frequency_domain_solve_result result{};
    auto solve = [&](const std::uint32_t *ends, std::uint64_t len, std::uint32_t order = 2) {
        return fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v4(
            &req,nullptr,nullptr,nullptr,scale.data(),longitudinal.data(),v.data(),w.data(),n,
            order,2u,4u,ends,len,1.e-24,0.,&result);
    };
    const auto rejected = [&](int rc) {
        check(rc == FULLMAG_FEM_ERR_INVALID && result.completed_frequency_count == 0 &&
              fullmag_fem_backend_last_error(nullptr) != nullptr,
              "invalid open v4 call must stop before GMRES");
        fullmag_fem_frequency_domain_solve_result_release(&result);
    };
    rejected(solve(nullptr,12));
    rejected(solve(pairs,11));
    rejected(solve(pairs,12,1u));
    req.frequency_count = 2;
    rejected(solve(pairs,12));
    req.frequency_count = 1;
    req.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU;
    rejected(solve(pairs,12));
    req.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    pairs[0] = 0;
    rejected(solve(pairs,12)); // aliases (0,3)
    pairs[0] = 1;
    w[4] *= 2.;
    rejected(solve(pairs,12));
    w[4] *= .5;
    rejected(fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v2(
        &req,nullptr,nullptr,nullptr,scale.data(),longitudinal.data(),n,1.e-24,0.,&result));
    const auto flags = req.reserved_contract_flags;
    req.reserved_contract_flags = 0u;
    rejected(solve(pairs,12));
    req.reserved_contract_flags =
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON <<
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
    rejected(solve(pairs,12)); // v4 has no Poisson context.
    const auto missing_backend = [&]() {
        return fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v5(
            &req,nullptr,nullptr,nullptr,scale.data(),longitudinal.data(),v.data(),w.data(),n,
            2u,2u,4u,pairs,12,nullptr,nullptr,0,1.e-24,0.,&result);
    };
    const auto missing_backend_v6 = [&](std::uint64_t workspace) {
        return fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v6(
            &req,nullptr,nullptr,nullptr,scale.data(),longitudinal.data(),v.data(),w.data(),n,
            2u,2u,4u,pairs,12,nullptr,nullptr,0,1.e-24,0.,workspace,&result);
    };
    // A valid selector and budget must reach backend validation. Rejection
    // of an invalid ABI combination must occur before looking up that backend.
    const auto rejected_for = [&](int rc, const char *why) {
        const auto *error = fullmag_fem_backend_last_error(nullptr);
        check(error && std::strstr(error, why), why);
        rejected(rc);
    };
    constexpr auto max_bytes = std::uint64_t{64} << 30;
    // The compact P2 tetrahedron has ten magnetic rows, six edges and four vertices.
    using Transfer = fd::BernsteinTangentTransfer;
    constexpr auto held = 14 * 2 * sizeof(double) + 6 * (2 * sizeof(Transfer::Endpoints) + 8 * sizeof(double));
    constexpr auto scratch = 20 * sizeof(double) + 4 * sizeof(unsigned);
    std::uint64_t remaining = 1;
    check(!Transfer::block_budget(10,6,held+scratch-1,remaining) && !remaining,
          "v6 rejects transfer scratch before allocating pairs");
    check(Transfer::block_budget(10,6,held+scratch,remaining) && remaining == scratch,
          "Poisson extraction can reuse only released transfer scratch");
    check(!Transfer::block_budget(~std::uint64_t{0},6,max_bytes,remaining) && !remaining,
          "invalid transfer row count does not wrap");
    for (auto bits : {0x109u, 0x39u}) {
        req.reserved_contract_flags = bits;
        rejected_for(missing_backend_v6(max_bytes), "contract flags");
    }
    for (auto bits : {0x19u, 0x29u}) {
        req.reserved_contract_flags = bits;
        rejected_for(missing_backend_v6(max_bytes), "Poisson backend");
    }
    for (const auto code : {7u, 8u, 9u}) {
        req.reserved_contract_flags = code << FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
        rejected(solve(pairs,12));
        rejected_for(missing_backend(), code == 9u ? "v5 accepts only" : "Poisson backend");
        rejected_for(missing_backend_v6(0), "preconditioner_workspace_bytes");
        rejected_for(missing_backend_v6(max_bytes + 1), "preconditioner_workspace_bytes");
        rejected_for(missing_backend_v6(1), "Poisson backend");
        rejected_for(missing_backend_v6(max_bytes), "Poisson backend");
    }
    req.reserved_contract_flags = flags;
    rejected_for(missing_backend(), "v5 accepts only");
    rejected_for(missing_backend_v6(1), "v6 accepts only");
    const auto rc = solve(pairs,12);
    check(rc == FULLMAG_FEM_OK && result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK &&
          result.completed_frequency_count == 1 && result.diagnostics_json != nullptr,
          result.error_message ? result.error_message : "open CPU v4 solve");
    // Uniform tangent drive lies in the exchange nullspace, independent
    // of W_i. Check the physical solution rather than just the status.
    const auto number = [&](const char *key) {
        const auto *p = result.result_json ? std::strstr(result.result_json, key) : nullptr;
        check(p != nullptr, key);
        const auto *start = p + std::strlen(key);
        char *end = nullptr;
        const double value = std::strtod(start, &end);
        check(end != start && std::isfinite(value), key);
        return value;
    };
    const double omega = 2.*std::acos(-1.)*frequency;
    const double a = gamma0 * field[2], b = omega * req.alpha;
    const double expected = gamma0*std::hypot(a,b) /
        std::hypot(a*a-b*b-omega*omega,2.*a*b);
    const auto residual = number("\"relative_residual_l2_norm\":");
    check(std::abs(number("\"max_abs_response\":")/expected - 1.) <= 1.e-9 &&
          residual >= 0. && residual <= req.solver_relative_tolerance, "v4 macrospin and residual");
    const auto has = [&](const char *phrase) { return std::strstr(result.diagnostics_json,phrase); };
    check(has("\"krylov_preconditioner_kind\":\"bernstein_p2_p1_gs_right\"") &&
          has("\"krylov_preconditioner_applied\":true") &&
          has("\"right_preconditioner_apply_count\":") &&
          !has("\"right_preconditioner_apply_count\":0") &&
          has("\"preconditioning_side\":\"right\"") &&
          has("\"bernstein_coarse_vertices\":4") &&
          has("\"bernstein_active_edges\":6") &&
          has("\"validation_fallback_used\":false"),"open CPU v4 metadata");
    fullmag_fem_frequency_domain_solve_result_release(&result);
}

} // namespace

int main()
{
    two_level_contract();
    open_cpu_v4_contract();
    std::puts("PASS: fem_bernstein_two_level_contract");
    return EXIT_SUCCESS;
}
