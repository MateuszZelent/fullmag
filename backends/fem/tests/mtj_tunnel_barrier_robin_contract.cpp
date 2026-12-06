/*
 * M2.2a native FEM C ABI contract tests for broken-H1 subdomain-P1 Robin
 * steady tunnel charge oracle (`fem_charge_tunnel_broken_h1_robin.v1`).
 */

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"
#include "fullmag_fem_mtj_transport.h"

#include "cpu/mfem/transport/tunnel_barrier_conductance.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace {

[[noreturn]] void fail(const char *msg)
{
    std::fprintf(stderr, "FAIL: %s\n", msg);
    std::exit(1);
}

void check(bool cond, const char *msg)
{
    if (!cond) {
        fail(msg);
    }
}

void check_near_rel(double actual, double expected, double rel_tol, double abs_tol, const char *label)
{
    const double diff = std::abs(actual - expected);
    const double bound = std::max(abs_tol, rel_tol * std::abs(expected));
    if (!std::isfinite(actual) || !std::isfinite(expected) || diff > bound) {
        std::fprintf(
            stderr,
            "FAIL (%s): actual=%.15g expected=%.15g diff=%.15g bound=%.15g\n",
            label,
            actual,
            expected,
            diff,
            bound);
        std::exit(1);
    }
}

template <typename T>
inline void init_prefix(T &record, uint64_t features = 0u)
{
    record.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    record.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    record.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
    record.prefix.reserved_flags = 0u;
    record.prefix.required_features = features;
    record.prefix.reserved0 = 0u;
}

struct TwoColumnSplitFixture {
    // Minus column: 2 prism6 layers over z0=0 .. z1=4nm (nodes 0..2, 3..5, 6..8).
    // Plus column:  2 prism6 layers over z1=4nm .. z2=10nm (nodes 9..11, 12..14, 15..17).
    // Nodes 6..8 and 9..11 are coincident at z=4nm with disjoint DOFs.
    double lx = 20.0e-9;
    double ly = 15.0e-9;
    double area = 0.5 * 20.0e-9 * 15.0e-9;
    double l1 = 4.0e-9;
    double l2 = 6.0e-9;
    double sigma1 = 1.2e6;
    double sigma2 = 2.8e6;

    std::vector<double> nodes_xyz;
    std::vector<uint32_t> cell_types;
    std::vector<uint32_t> cell_offsets;
    std::vector<uint32_t> cell_nodes;
    std::vector<uint64_t> cell_global_ordinals;
    std::vector<uint32_t> cell_markers;

    std::vector<uint32_t> facet_types;
    std::vector<uint32_t> facet_roles;
    std::vector<uint32_t> facet_offsets;
    std::vector<uint32_t> facet_nodes;
    std::vector<uint64_t> facet_global_ordinals;
    std::vector<uint32_t> facet_markers;

    std::vector<double> element_sigma_spm;
    std::vector<double> node_m_xyz;
    std::vector<uint32_t> minus_facet_nodes;
    std::vector<uint32_t> plus_facet_nodes;
    std::vector<uint32_t> minus_terminal_nodes;
    std::vector<uint32_t> plus_terminal_nodes;

    fullmag_fem_mesh_desc mesh{};
};

void build_two_column_fixture(TwoColumnSplitFixture &f)
{
    auto push_tri = [&](double z) {
        const std::array<std::array<double, 2>, 3> pts = {{
            {0.0, 0.0},
            {f.lx, 0.0},
            {0.0, f.ly},
        }};
        for (const auto &p : pts) {
            f.nodes_xyz.push_back(p[0]);
            f.nodes_xyz.push_back(p[1]);
            f.nodes_xyz.push_back(z);
        }
    };
    push_tri(0.0);    // 0,1,2
    push_tri(2.0e-9); // 3,4,5
    push_tri(4.0e-9); // 6,7,8 (minus split face)
    push_tri(4.0e-9); // 9,10,11 (plus split face)
    push_tri(7.0e-9); // 12,13,14
    push_tri(10.0e-9); // 15,16,17

    f.cell_types = {
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
    };
    f.cell_offsets = {0u, 6u, 12u, 18u, 24u};
    f.cell_nodes = {
        0u, 1u, 2u, 3u, 4u, 5u,
        3u, 4u, 5u, 6u, 7u, 8u,
        9u, 10u, 11u, 12u, 13u, 14u,
        12u, 13u, 14u, 15u, 16u, 17u,
    };
    f.cell_global_ordinals = {0u, 1u, 2u, 3u};
    f.cell_markers = {1u, 1u, 2u, 2u};
    f.element_sigma_spm = {f.sigma1, f.sigma1, f.sigma2, f.sigma2};

    auto push_tri_facet = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t marker) {
        const uint64_t ord = f.facet_types.size();
        f.facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        f.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));
        f.facet_nodes.push_back(a);
        f.facet_nodes.push_back(b);
        f.facet_nodes.push_back(c);
        f.facet_global_ordinals.push_back(ord);
        f.facet_markers.push_back(marker);
    };
    auto push_quad_facet = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t d, uint32_t marker) {
        const uint64_t ord = f.facet_types.size();
        f.facet_types.push_back(FULLMAG_FEM_FACET_QUAD4);
        f.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));
        f.facet_nodes.push_back(a);
        f.facet_nodes.push_back(b);
        f.facet_nodes.push_back(c);
        f.facet_nodes.push_back(d);
        f.facet_global_ordinals.push_back(ord);
        f.facet_markers.push_back(marker);
    };
    push_tri_facet(0u, 2u, 1u, 1u);
    push_tri_facet(6u, 7u, 8u, 10u);
    push_tri_facet(9u, 11u, 10u, 11u);
    push_tri_facet(15u, 16u, 17u, 2u);
    push_quad_facet(0u, 1u, 4u, 3u, 3u);
    push_quad_facet(1u, 2u, 5u, 4u, 3u);
    push_quad_facet(2u, 0u, 3u, 5u, 3u);
    push_quad_facet(3u, 4u, 7u, 6u, 3u);
    push_quad_facet(4u, 5u, 8u, 7u, 3u);
    push_quad_facet(5u, 3u, 6u, 8u, 3u);
    push_quad_facet(9u, 10u, 13u, 12u, 3u);
    push_quad_facet(10u, 11u, 14u, 13u, 3u);
    push_quad_facet(11u, 9u, 12u, 14u, 3u);
    push_quad_facet(12u, 13u, 16u, 15u, 3u);
    push_quad_facet(13u, 14u, 17u, 16u, 3u);
    push_quad_facet(14u, 12u, 15u, 17u, 3u);
    f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));

    f.minus_facet_nodes = {6u, 7u, 8u};
    f.plus_facet_nodes = {9u, 10u, 11u};
    f.minus_terminal_nodes = {0u, 1u, 2u};
    f.plus_terminal_nodes = {15u, 16u, 17u};

    f.node_m_xyz.assign(18u * 3u, 0.0);
    for (size_t i = 0u; i < 18u; ++i) {
        f.node_m_xyz[3u * i + 0u] = 1.0;
    }

    f.mesh = {};
    f.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    f.mesh.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mesh_desc));
    f.mesh.nodes_xyz = f.nodes_xyz.data();
    f.mesh.nodes_xyz_len = f.nodes_xyz.size();
    f.mesh.cell_types = f.cell_types.data();
    f.mesh.cell_types_len = f.cell_types.size();
    f.mesh.cell_offsets = f.cell_offsets.data();
    f.mesh.cell_offsets_len = f.cell_offsets.size();
    f.mesh.cell_nodes = f.cell_nodes.data();
    f.mesh.cell_nodes_len = f.cell_nodes.size();
    f.mesh.cell_global_ordinals = f.cell_global_ordinals.data();
    f.mesh.cell_global_ordinals_len = f.cell_global_ordinals.size();
    f.mesh.cell_markers = f.cell_markers.data();
    f.mesh.cell_markers_len = f.cell_markers.size();
    f.mesh.facet_types = f.facet_types.data();
    f.mesh.facet_types_len = f.facet_types.size();
    f.mesh.facet_roles = f.facet_roles.data();
    f.mesh.facet_roles_len = f.facet_roles.size();
    f.mesh.facet_offsets = f.facet_offsets.data();
    f.mesh.facet_offsets_len = f.facet_offsets.size();
    f.mesh.facet_nodes = f.facet_nodes.data();
    f.mesh.facet_nodes_len = f.facet_nodes.size();
    f.mesh.facet_global_ordinals = f.facet_global_ordinals.data();
    f.mesh.facet_global_ordinals_len = f.facet_global_ordinals.size();
    f.mesh.facet_markers = f.facet_markers.data();
    f.mesh.facet_markers_len = f.facet_markers.size();
}

void set_uniform_angle_magnetization(TwoColumnSplitFixture &f, double angle_rad)
{
    for (size_t i = 0u; i < 9u; ++i) {
        f.node_m_xyz[3u * i + 0u] = 1.0;
        f.node_m_xyz[3u * i + 1u] = 0.0;
        f.node_m_xyz[3u * i + 2u] = 0.0;
    }
    const double cx = std::cos(angle_rad);
    const double sy = std::sin(angle_rad);
    for (size_t i = 9u; i < 18u; ++i) {
        f.node_m_xyz[3u * i + 0u] = cx;
        f.node_m_xyz[3u * i + 1u] = sy;
        f.node_m_xyz[3u * i + 2u] = 0.0;
    }
}

fullmag_mtj_tunnel_barrier_desc_v1 make_barrier_desc(
    double g_p,
    double g_ap,
    double v_half,
    double c1_p,
    double c2_p,
    double c1_ap,
    double c2_ap)
{
    fullmag_mtj_tunnel_barrier_desc_v1 b{};
    init_prefix(b, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    b.barrier_formulation = FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN;
    b.refresh_mode = FULLMAG_MTJ_REFRESH_PER_RK_STAGE;
    b.reaction_on_reference = 1u;
    b.breakdown_policy = FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE;
    b.g_p_s_per_m2 = g_p;
    b.g_ap_s_per_m2 = g_ap;
    b.v_half_v = v_half;
    b.bdr_c1_p_per_v = c1_p;
    b.bdr_c2_p_per_v2 = c2_p;
    b.bdr_c1_ap_per_v = c1_ap;
    b.bdr_c2_ap_per_v2 = c2_ap;
    b.v_breakdown_v = 2.0;
    b.refresh_epsilon_m = 0.0;
    b.stack_normal_unit[0] = 0.0;
    b.stack_normal_unit[1] = 0.0;
    b.stack_normal_unit[2] = 1.0;
    return b;
}

void run_solve(
    TwoColumnSplitFixture &f,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    double v_minus,
    double v_plus,
    std::vector<double> &potential_out,
    fullmag_fem_tunnel_robin_result_v1 &res)
{
    potential_out.assign(18u, 0.0);
    fullmag_fem_tunnel_robin_problem_v1 prob{};
    init_prefix(prob, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    prob.mesh = &f.mesh;
    prob.element_sigma_spm = f.element_sigma_spm.data();
    prob.element_count = f.element_sigma_spm.size();
    prob.node_m_xyz = f.node_m_xyz.data();
    prob.node_count = 18u;
    prob.minus_facet_nodes = f.minus_facet_nodes.data();
    prob.plus_facet_nodes = f.plus_facet_nodes.data();
    prob.facet_count = 1u;
    prob.barrier = &barrier;
    prob.minus_terminal_nodes = f.minus_terminal_nodes.data();
    prob.minus_terminal_node_count = f.minus_terminal_nodes.size();
    prob.minus_terminal_potential_v = v_minus;
    prob.plus_terminal_nodes = f.plus_terminal_nodes.data();
    prob.plus_terminal_node_count = f.plus_terminal_nodes.size();
    prob.plus_terminal_potential_v = v_plus;
    prob.linear_rel_tol = 1.0e-13;
    prob.linear_max_iters = 2000u;
    prob.newton_max_iters = 40u;
    prob.newton_rel_tol = 1.0e-11;

    res = {};
    init_prefix(res, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    res.potential_out = potential_out.data();

    char err[512]{};
    const int rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(&prob, &res, err, sizeof(err));
    if (rc != FULLMAG_FEM_OK) {
        std::fprintf(stderr, "FAIL: solve failed (rc=%d): %s\n", rc, err);
        std::exit(1);
    }
    check(res.converged == 1u, "solver must report converged=1");
    check(std::strcmp(res.resolved_solver, "hypre_boomeramg_pcg") == 0,
          "resolved_solver must be hypre_boomeramg_pcg");
    check_near_rel(res.flux_balance_rel_error, 0.0, 0.0, 1.0e-9, "flux_balance_rel_error");
}

double solve_1d_bisection_delta_phi(
    double v_applied_minus_minus_plus,
    double r_series,
    double area,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    double cos_theta)
{
    auto residual = [&](double dphi) {
        const auto ev = fullmag::fem::transport::eval_bdr_conductance(
            barrier.g_p_s_per_m2,
            barrier.g_ap_s_per_m2,
            barrier.v_half_v,
            barrier.bdr_c1_p_per_v,
            barrier.bdr_c2_p_per_v2,
            barrier.bdr_c1_ap_per_v,
            barrier.bdr_c2_ap_per_v2,
            cos_theta,
            dphi);
        const double current = area * ev.g_chord * dphi;
        return current * r_series + dphi - v_applied_minus_minus_plus;
    };
    double lo = std::min(0.0, v_applied_minus_minus_plus) - 0.1;
    double hi = std::max(0.0, v_applied_minus_minus_plus) + 0.1;
    check(residual(lo) < 0.0 && residual(hi) > 0.0, "bisection bracket failed");
    for (int iter = 0; iter < 120; ++iter) {
        const double mid = 0.5 * (lo + hi);
        if (residual(mid) <= 0.0) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    return 0.5 * (lo + hi);
}

void test_linear_1d_analytical_angles()
{
    TwoColumnSplitFixture f;
    build_two_column_fixture(f);

    const double g_p = 1.25e11;
    const double g_ap = 5.0e10;
    const double v_minus = 0.8;
    const double v_plus = 0.2;
    const double v_drop = v_minus - v_plus;
    const double r1 = f.l1 / (f.sigma1 * f.area);
    const double r2 = f.l2 / (f.sigma2 * f.area);
    const auto b = make_barrier_desc(g_p, g_ap, 0.0, 0.0, 0.0, 0.0, 0.0);

    const std::array<std::pair<double, double>, 3> cases = {{
        {0.0, g_p},
        {3.14159265358979323846, g_ap},
        {0.5 * 3.14159265358979323846, 0.5 * (g_p + g_ap)},
    }};

    for (const auto &[angle, g_expected] : cases) {
        set_uniform_angle_magnetization(f, angle);
        std::vector<double> phi;
        fullmag_fem_tunnel_robin_result_v1 res{};
        run_solve(f, b, v_minus, v_plus, phi, res);

        const double r_bar = 1.0 / (g_expected * f.area);
        const double r_tot = r1 + r_bar + r2;
        const double i_expected = v_drop / r_tot;
        check_near_rel(res.current_a, i_expected, 1.0e-9, 1.0e-20, "linear 1D current");
        check_near_rel(res.resistance_ohm, r_tot, 1.0e-9, 1.0e-20, "linear 1D resistance");
        check_near_rel(res.newton_iterations, 0.0, 0.0, 0.0, "Picard solves linear case in 0 Newton steps");

        const double phi_iface_minus = v_minus - i_expected * r1;
        const double phi_iface_plus = v_plus + i_expected * r2;
        const double phi_mid_minus = 0.5 * (v_minus + phi_iface_minus);
        const double phi_mid_plus = 0.5 * (phi_iface_plus + v_plus);
        for (size_t k = 0u; k < 3u; ++k) {
            check_near_rel(phi[3u + k], phi_mid_minus, 1.0e-9, 1.0e-15, "linear profile z=2nm");
            check_near_rel(phi[6u + k], phi_iface_minus, 1.0e-9, 1.0e-15, "linear profile z=4nm-");
            check_near_rel(phi[9u + k], phi_iface_plus, 1.0e-9, 1.0e-15, "linear profile z=4nm+");
            check_near_rel(phi[12u + k], phi_mid_plus, 1.0e-9, 1.0e-15, "linear profile z=7nm");
        }
    }
}

void test_nonlinear_bdr_and_v_half_vs_bisection()
{
    TwoColumnSplitFixture f;
    build_two_column_fixture(f);

    const double g_p = 1.25e11;
    const double g_ap = 5.0e10;
    const double r_series = f.l1 / (f.sigma1 * f.area) + f.l2 / (f.sigma2 * f.area);

    // Case 1: Asymmetric polynomial BDR (c1 != 0, c2 != 0), v_half disabled, both polarities.
    {
        set_uniform_angle_magnetization(f, 0.0); // P state
        const auto b_bdr = make_barrier_desc(g_p, g_ap, 0.0, 0.40, 1.20, 0.25, 0.80);

        for (const auto &[vm, vp] : std::array<std::pair<double, double>, 2>{{{0.0, 0.45}, {0.45, 0.0}}}) {
            std::vector<double> phi;
            fullmag_fem_tunnel_robin_result_v1 res{};
            run_solve(f, b_bdr, vm, vp, phi, res);

            const double dphi_ref = solve_1d_bisection_delta_phi(vm - vp, r_series, f.area, b_bdr, 1.0);
            const auto ev = fullmag::fem::transport::eval_bdr_conductance(
                g_p, g_ap, 0.0, 0.40, 1.20, 0.25, 0.80, 1.0, dphi_ref);
            const double cur_ref = f.area * ev.g_chord * dphi_ref; // int g*(Phi- - Phi+)
            check_near_rel(res.mean_delta_phi_v, dphi_ref, 1.0e-8, 1.0e-15, "nonlinear BDR dphi");
            check_near_rel(res.current_a, cur_ref, 1.0e-8, 1.0e-20, "nonlinear BDR current");
            check(res.newton_iterations >= 1u, "nonlinear BDR should execute Newton iterations");
        }
    }

    // Case 2: Lorentzian v_half > 0 + polynomial BDR at 60 deg, both polarities.
    {
        const double theta = 3.14159265358979323846 / 3.0;
        const double cos_theta = std::cos(theta);
        set_uniform_angle_magnetization(f, theta);
        const auto b_vh = make_barrier_desc(g_p, g_ap, 0.35, 0.20, 0.90, 0.10, 0.50);

        for (const auto &[vm, vp] : std::array<std::pair<double, double>, 2>{{{0.0, 0.50}, {0.50, 0.0}}}) {
            std::vector<double> phi;
            fullmag_fem_tunnel_robin_result_v1 res{};
            run_solve(f, b_vh, vm, vp, phi, res);

            const double dphi_ref = solve_1d_bisection_delta_phi(vm - vp, r_series, f.area, b_vh, cos_theta);
            const auto ev = fullmag::fem::transport::eval_bdr_conductance(
                g_p, g_ap, 0.35, 0.20, 0.90, 0.10, 0.50, cos_theta, dphi_ref);
            const double cur_ref = f.area * ev.g_chord * dphi_ref;
            check_near_rel(res.mean_delta_phi_v, dphi_ref, 1.0e-8, 1.0e-15, "v_half BDR dphi");
            check_near_rel(res.current_a, cur_ref, 1.0e-8, 1.0e-20, "v_half BDR current");
        }
    }
}

void test_abi_rejects_bad_inputs()
{
    TwoColumnSplitFixture f;
    build_two_column_fixture(f);
    const auto barrier = make_barrier_desc(1.25e11, 5.0e10, 0.0, 0.0, 0.0, 0.0, 0.0);
    std::vector<double> phi_out(18u, 0.0);

    fullmag_fem_tunnel_robin_problem_v1 prob{};
    init_prefix(prob, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    prob.mesh = &f.mesh;
    prob.element_sigma_spm = f.element_sigma_spm.data();
    prob.element_count = f.element_sigma_spm.size();
    prob.node_m_xyz = f.node_m_xyz.data();
    prob.node_count = 18u;
    prob.minus_facet_nodes = f.minus_facet_nodes.data();
    prob.plus_facet_nodes = f.plus_facet_nodes.data();
    prob.facet_count = 1u;
    prob.barrier = &barrier;
    prob.minus_terminal_nodes = f.minus_terminal_nodes.data();
    prob.minus_terminal_node_count = f.minus_terminal_nodes.size();
    prob.minus_terminal_potential_v = 0.5;
    prob.plus_terminal_nodes = f.plus_terminal_nodes.data();
    prob.plus_terminal_node_count = f.plus_terminal_nodes.size();
    prob.plus_terminal_potential_v = 0.0;
    prob.linear_rel_tol = 1.0e-12;
    prob.linear_max_iters = 2000u;
    prob.newton_max_iters = 20u;
    prob.newton_rel_tol = 1.0e-10;

    fullmag_fem_tunnel_robin_result_v1 res{};
    init_prefix(res, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    res.potential_out = phi_out.data();

    char err[256]{};

    // 1. Bad struct_size on problem.
    {
        auto bad_prob = prob;
        bad_prob.prefix.struct_size = 16u;
        const int rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(&bad_prob, &res, err, sizeof(err));
        check(rc == FULLMAG_FEM_ERR_INVALID, "bad struct_size must return ERR_INVALID");
        check(std::strlen(err) > 0u, "bad struct_size must populate error buffer");
    }

    // 2. Bad struct_size on barrier.
    {
        auto bad_barrier = barrier;
        bad_barrier.prefix.struct_size = 32u;
        auto bad_prob = prob;
        bad_prob.barrier = &bad_barrier;
        const int rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(&bad_prob, &res, err, sizeof(err));
        check(rc == FULLMAG_FEM_ERR_INVALID, "bad barrier struct_size must return ERR_INVALID");
    }

    // 3. Non-positive sigma in terminal element.
    {
        auto bad_sigma = f.element_sigma_spm;
        bad_sigma[0] = 0.0;
        auto bad_prob = prob;
        bad_prob.element_sigma_spm = bad_sigma.data();
        const int rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(&bad_prob, &res, err, sizeof(err));
        check(rc == FULLMAG_FEM_ERR_INVALID, "zero sigma at terminal element must return ERR_INVALID");
    }

    // 4. Split-DOF violation (shared facet node).
    {
        auto bad_prob = prob;
        bad_prob.plus_facet_nodes = f.minus_facet_nodes.data();
        const int rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(&bad_prob, &res, err, sizeof(err));
        check(rc == FULLMAG_FEM_ERR_INVALID, "shared facet node must return ERR_INVALID");
    }
}

void build_volumetric_2b_fixture(TwoColumnSplitFixture &f, double t_barrier)
{
    f = TwoColumnSplitFixture{};
    auto push_tri = [&](double z) {
        const std::array<std::array<double, 2>, 3> pts = {{
            {0.0, 0.0},
            {f.lx, 0.0},
            {0.0, f.ly},
        }};
        for (const auto &p : pts) {
            f.nodes_xyz.push_back(p[0]);
            f.nodes_xyz.push_back(p[1]);
            f.nodes_xyz.push_back(z);
        }
    };
    const double z_top_bar = 4.0e-9 + t_barrier;
    push_tri(0.0);                 // 0..2
    push_tri(2.0e-9);              // 3..5
    push_tri(4.0e-9);              // 6..8   (minus barrier face)
    push_tri(z_top_bar);           // 9..11  (plus barrier face)
    push_tri(z_top_bar + 3.0e-9);  // 12..14
    push_tri(z_top_bar + 6.0e-9);  // 15..17

    f.cell_types = {
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
    };
    f.cell_offsets = {0u, 6u, 12u, 18u, 24u, 30u};
    f.cell_nodes = {
        0u, 1u, 2u, 3u, 4u, 5u,
        3u, 4u, 5u, 6u, 7u, 8u,
        6u, 7u, 8u, 9u, 10u, 11u, // barrier spacer prism (elem 2)
        9u, 10u, 11u, 12u, 13u, 14u,
        12u, 13u, 14u, 15u, 16u, 17u,
    };
    f.cell_global_ordinals = {0u, 1u, 2u, 3u, 4u};
    f.cell_markers = {1u, 1u, 0u, 2u, 2u};
    f.element_sigma_spm = {f.sigma1, f.sigma1, 0.0, f.sigma2, f.sigma2};

    auto push_tri_facet = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t role, uint32_t marker) {
        const uint64_t ord = f.facet_types.size();
        f.facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        f.facet_roles.push_back(role);
        f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));
        f.facet_nodes.push_back(a);
        f.facet_nodes.push_back(b);
        f.facet_nodes.push_back(c);
        f.facet_global_ordinals.push_back(ord);
        f.facet_markers.push_back(marker);
    };
    auto push_quad_facet = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t d, uint32_t marker) {
        const uint64_t ord = f.facet_types.size();
        f.facet_types.push_back(FULLMAG_FEM_FACET_QUAD4);
        f.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));
        f.facet_nodes.push_back(a);
        f.facet_nodes.push_back(b);
        f.facet_nodes.push_back(c);
        f.facet_nodes.push_back(d);
        f.facet_global_ordinals.push_back(ord);
        f.facet_markers.push_back(marker);
    };
    push_tri_facet(0u, 2u, 1u, FULLMAG_FEM_FACET_ROLE_EXTERIOR, 1u);
    push_tri_facet(6u, 7u, 8u, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 10u);
    push_tri_facet(9u, 10u, 11u, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 11u);
    push_tri_facet(15u, 16u, 17u, FULLMAG_FEM_FACET_ROLE_EXTERIOR, 2u);
    for (int layer = 0; layer < 5; ++layer) {
        const uint32_t b = static_cast<uint32_t>(layer * 3);
        push_quad_facet(b + 0u, b + 1u, b + 4u, b + 3u, 3u);
        push_quad_facet(b + 1u, b + 2u, b + 5u, b + 4u, 3u);
        push_quad_facet(b + 2u, b + 0u, b + 3u, b + 5u, 3u);
    }
    f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));

    f.minus_facet_nodes = {6u, 7u, 8u};
    f.plus_facet_nodes = {9u, 10u, 11u};
    f.minus_terminal_nodes = {0u, 1u, 2u};
    f.plus_terminal_nodes = {15u, 16u, 17u};

    f.node_m_xyz.assign(18u * 3u, 0.0);
    for (size_t i = 0u; i < 18u; ++i) {
        f.node_m_xyz[3u * i + 0u] = 1.0;
    }

    f.mesh = {};
    f.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    f.mesh.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mesh_desc));
    f.mesh.nodes_xyz = f.nodes_xyz.data();
    f.mesh.nodes_xyz_len = f.nodes_xyz.size();
    f.mesh.cell_types = f.cell_types.data();
    f.mesh.cell_types_len = f.cell_types.size();
    f.mesh.cell_offsets = f.cell_offsets.data();
    f.mesh.cell_offsets_len = f.cell_offsets.size();
    f.mesh.cell_nodes = f.cell_nodes.data();
    f.mesh.cell_nodes_len = f.cell_nodes.size();
    f.mesh.cell_global_ordinals = f.cell_global_ordinals.data();
    f.mesh.cell_global_ordinals_len = f.cell_global_ordinals.size();
    f.mesh.cell_markers = f.cell_markers.data();
    f.mesh.cell_markers_len = f.cell_markers.size();
    f.mesh.facet_types = f.facet_types.data();
    f.mesh.facet_types_len = f.facet_types.size();
    f.mesh.facet_roles = f.facet_roles.data();
    f.mesh.facet_roles_len = f.facet_roles.size();
    f.mesh.facet_offsets = f.facet_offsets.data();
    f.mesh.facet_offsets_len = f.facet_offsets.size();
    f.mesh.facet_nodes = f.facet_nodes.data();
    f.mesh.facet_nodes_len = f.facet_nodes.size();
    f.mesh.facet_global_ordinals = f.facet_global_ordinals.data();
    f.mesh.facet_global_ordinals_len = f.facet_global_ordinals.size();
    f.mesh.facet_markers = f.facet_markers.data();
    f.mesh.facet_markers_len = f.facet_markers.size();
}

void test_volumetric_2b_1d_analytical_and_v2_abi()
{
    const double t_barrier = 1.0e-9;
    TwoColumnSplitFixture f;
    build_volumetric_2b_fixture(f, t_barrier);

    const uint32_t bar_elem = 2u;
    const uint32_t bar_facet = 0u;
    const uint64_t feat_2b =
        FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN | FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B;

    const double g_p = 1.25e11;
    const double g_ap = 5.0e10;
    const double r_series = f.l1 / (f.sigma1 * f.area) + f.l2 / (f.sigma2 * f.area);

    auto run_2b = [&](const fullmag_mtj_tunnel_barrier_desc_v1 &bar_in,
                      double v_minus,
                      double v_plus,
                      std::vector<double> &phi_out,
                      fullmag_fem_tunnel_robin_result_v1 &res) {
        auto bar = bar_in;
        init_prefix(bar, feat_2b);
        bar.barrier_formulation = FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA;

        phi_out.assign(18u, 0.0);
        fullmag_fem_tunnel_robin_problem_v1 prob{};
        init_prefix(prob, feat_2b);
        prob.mesh = &f.mesh;
        prob.element_sigma_spm = f.element_sigma_spm.data();
        prob.element_count = f.element_sigma_spm.size();
        prob.node_m_xyz = f.node_m_xyz.data();
        prob.node_count = 18u;
        prob.minus_facet_nodes = f.minus_facet_nodes.data();
        prob.plus_facet_nodes = f.plus_facet_nodes.data();
        prob.facet_count = 1u;
        prob.barrier = &bar;
        prob.minus_terminal_nodes = f.minus_terminal_nodes.data();
        prob.minus_terminal_node_count = f.minus_terminal_nodes.size();
        prob.minus_terminal_potential_v = v_minus;
        prob.plus_terminal_nodes = f.plus_terminal_nodes.data();
        prob.plus_terminal_node_count = f.plus_terminal_nodes.size();
        prob.plus_terminal_potential_v = v_plus;
        prob.linear_rel_tol = 1.0e-13;
        prob.linear_max_iters = 2000u;
        prob.newton_max_iters = 40u;
        prob.newton_rel_tol = 1.0e-11;

        fullmag_fem_mtj_volumetric_barrier_desc_v1 vol{};
        init_prefix(vol, feat_2b);
        vol.barrier_thickness_m = t_barrier;
        vol.barrier_element_indices = &bar_elem;
        vol.barrier_element_facet_indices = &bar_facet;
        vol.barrier_element_count = 1u;

        res = {};
        init_prefix(res, feat_2b);
        res.potential_out = phi_out.data();

        char err[512]{};
        const int rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(&prob, &vol, &res, err, sizeof(err));
        if (rc != FULLMAG_FEM_OK) {
            std::fprintf(stderr, "FAIL (2B v2 solve): rc=%d err=%s\n", rc, err);
            std::exit(1);
        }
        check(res.converged == 1u, "2B solver must converge");
        check_near_rel(res.flux_balance_rel_error, 0.0, 0.0, 1.0e-10, "2B flux balance < 1e-10");
    };

    // 1. Linear 2B vs 1D analytic (< 1e-10)
    {
        const auto bar_lin = make_barrier_desc(g_p, g_ap, 0.0, 0.0, 0.0, 0.0, 0.0);
        const std::array<std::pair<double, double>, 3> cases = {{
            {0.0, g_p},
            {3.14159265358979323846, g_ap},
            {0.5 * 3.14159265358979323846, 0.5 * (g_p + g_ap)},
        }};
        for (const auto &[angle, g_expected] : cases) {
            set_uniform_angle_magnetization(f, angle);
            std::vector<double> phi;
            fullmag_fem_tunnel_robin_result_v1 res{};
            run_2b(bar_lin, 0.8, 0.2, phi, res);
            const double r_tot = r_series + 1.0 / (g_expected * f.area);
            const double i_expected = 0.6 / r_tot;
            check_near_rel(res.current_a, i_expected, 1.0e-10, 1.0e-22, "2B linear 1D current < 1e-10");
            check_near_rel(res.resistance_ohm, r_tot, 1.0e-10, 1.0e-12, "2B linear 1D R < 1e-10");
        }
    }

    // 2. Nonlinear BDR + v_half 2B vs bisection (< 1e-10)
    {
        const double theta = 3.14159265358979323846 / 3.0;
        const double cos_theta = std::cos(theta);
        set_uniform_angle_magnetization(f, theta);
        const auto bar_nl = make_barrier_desc(g_p, g_ap, 0.35, 0.20, 0.90, 0.10, 0.50);
        for (const auto &[vm, vp] : std::array<std::pair<double, double>, 2>{{{0.0, 0.50}, {0.50, 0.0}}}) {
            std::vector<double> phi;
            fullmag_fem_tunnel_robin_result_v1 res{};
            run_2b(bar_nl, vm, vp, phi, res);
            const double dphi_ref = solve_1d_bisection_delta_phi(vm - vp, r_series, f.area, bar_nl, cos_theta);
            const auto ev = fullmag::fem::transport::eval_bdr_conductance(
                g_p, g_ap, 0.35, 0.20, 0.90, 0.10, 0.50, cos_theta, dphi_ref);
            const double cur_ref = f.area * ev.g_chord * dphi_ref;
            check_near_rel(res.mean_delta_phi_v, dphi_ref, 1.0e-10, 1.0e-15, "2B nonlinear dphi < 1e-10");
            check_near_rel(res.current_a, cur_ref, 1.0e-10, 1.0e-22, "2B nonlinear current < 1e-10");
        }
    }

    // 3. _v2 fail-closed ABI checks
    {
        auto bar = make_barrier_desc(g_p, g_ap, 0.0, 0.0, 0.0, 0.0, 0.0);
        init_prefix(bar, feat_2b);
        bar.barrier_formulation = FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA;
        std::vector<double> phi_out(18u, 0.0);
        fullmag_fem_tunnel_robin_problem_v1 prob{};
        init_prefix(prob, feat_2b);
        prob.mesh = &f.mesh;
        prob.element_sigma_spm = f.element_sigma_spm.data();
        prob.element_count = f.element_sigma_spm.size();
        prob.node_m_xyz = f.node_m_xyz.data();
        prob.node_count = 18u;
        prob.minus_facet_nodes = f.minus_facet_nodes.data();
        prob.plus_facet_nodes = f.plus_facet_nodes.data();
        prob.facet_count = 1u;
        prob.barrier = &bar;
        prob.minus_terminal_nodes = f.minus_terminal_nodes.data();
        prob.minus_terminal_node_count = f.minus_terminal_nodes.size();
        prob.minus_terminal_potential_v = 0.5;
        prob.plus_terminal_nodes = f.plus_terminal_nodes.data();
        prob.plus_terminal_node_count = f.plus_terminal_nodes.size();
        prob.plus_terminal_potential_v = 0.0;
        prob.linear_rel_tol = 1.0e-12;
        prob.linear_max_iters = 2000u;
        prob.newton_max_iters = 20u;
        prob.newton_rel_tol = 1.0e-10;
        fullmag_fem_tunnel_robin_result_v1 res{};
        init_prefix(res, feat_2b);
        res.potential_out = phi_out.data();
        fullmag_fem_mtj_volumetric_barrier_desc_v1 vol{};
        init_prefix(vol, feat_2b);
        vol.barrier_thickness_m = t_barrier;
        vol.barrier_element_indices = &bar_elem;
        vol.barrier_element_facet_indices = &bar_facet;
        vol.barrier_element_count = 1u;
        char err[256]{};

        // Null volumetric when 2B requested.
        int rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(&prob, nullptr, &res, err, sizeof(err));
        check(rc == FULLMAG_FEM_ERR_INVALID, "2B feature with null volumetric must fail closed");

        // Non-positive thickness.
        auto bad_vol = vol;
        bad_vol.barrier_thickness_m = 0.0;
        rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(&prob, &bad_vol, &res, err, sizeof(err));
        check(rc == FULLMAG_FEM_ERR_INVALID, "2B with t_b <= 0 must fail closed");

        // Conducting barrier element (sigma != 0).
        auto bad_sigma = f.element_sigma_spm;
        bad_sigma[2] = 1.0e5;
        auto bad_prob = prob;
        bad_prob.element_sigma_spm = bad_sigma.data();
        rc = fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(&bad_prob, &vol, &res, err, sizeof(err));
        check(rc == FULLMAG_FEM_ERR_INVALID, "2B with non-zero barrier sigma must fail closed");
    }
}

} // namespace

int main()
{
    test_linear_1d_analytical_angles();
    test_nonlinear_bdr_and_v_half_vs_bisection();
    test_abi_rejects_bad_inputs();
    test_volumetric_2b_1d_analytical_and_v2_abi();
    std::printf("PASS: fem_mtj_tunnel_barrier_robin_contract\n");
    return 0;
}
