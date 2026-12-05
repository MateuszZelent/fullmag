#include "fullmag_fem.h"
#include "fullmag_fem_mtj_transport.h"

#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

namespace {

void check(bool cond, const char *msg)
{
    if (!cond) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

void check_near(double actual, double expected, double rel_tol, double abs_tol, const char *msg)
{
    const double diff = std::abs(actual - expected);
    const double bound = std::max(abs_tol, rel_tol * std::max(std::abs(actual), std::abs(expected)));
    if (!(diff <= bound) || !std::isfinite(actual) || !std::isfinite(expected)) {
        std::fprintf(
            stderr,
            "FAIL: %s (actual=%.15g, expected=%.15g, diff=%.6g, bound=%.6g)\n",
            msg,
            actual,
            expected,
            diff,
            bound);
        std::exit(1);
    }
}

template <typename T>
void init_mtj_prefix(T &rec, uint64_t required_features)
{
    rec.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    rec.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    rec.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
    rec.prefix.reserved_flags = 0u;
    rec.prefix.required_features = required_features;
    rec.prefix.reserved0 = 0u;
}

struct SymmetricSplitPillar {
    double radius_m = 20.0e-9;
    double sigma1 = 2.0e6;
    double sigma2 = 1.5e6;
    double area = 0.0;

    std::vector<double> nodes_xyz;
    std::vector<uint32_t> cell_types;
    std::vector<uint32_t> cell_offsets;
    std::vector<uint32_t> cell_nodes;
    std::vector<uint64_t> cell_global_ordinals;
    std::vector<uint32_t> cell_markers;
    std::vector<double> element_sigma_spm;

    std::vector<uint32_t> facet_types;
    std::vector<uint32_t> facet_roles;
    std::vector<uint32_t> facet_offsets;
    std::vector<uint32_t> facet_nodes;
    std::vector<uint64_t> facet_global_ordinals;
    std::vector<uint32_t> facet_markers;

    std::vector<uint32_t> minus_facet_nodes;
    std::vector<uint32_t> plus_facet_nodes;
    std::vector<uint32_t> minus_terminal_nodes;
    std::vector<uint32_t> plus_terminal_nodes;
    std::vector<double> node_m_xyz;
    std::vector<uint32_t> body_markers;
    std::vector<uint64_t> body_node_offsets;
    std::vector<uint32_t> body_node_indices;
    std::vector<uint32_t> pair_a;
    std::vector<uint32_t> pair_b;
    std::vector<double> pair_gap;
    std::vector<uint32_t> pair_v2_state;
    fullmag_fem_mixed_body_certificate_v2 cert_v2{};
    fullmag_fem_mesh_desc mesh{};
};

SymmetricSplitPillar build_symmetric_split_pillar()
{
    SymmetricSplitPillar f;
    const double r = f.radius_m;
    f.area = 2.0 * r * r;

    // 6 z-layers x 5 nodes/layer = 30 nodes total.
    // Layer indices:
    //   0: z = 0 nm (bottom terminal, minus)
    //   1: z = 2 nm
    //   2: z = 4 nm- (split barrier minus face)
    //   3: z = 4 nm+ (split barrier plus face)
    //   4: z = 7 nm
    //   5: z = 10 nm (top terminal, plus)
    const std::array<double, 6> z_levels = {
        0.0, 2.0e-9, 4.0e-9, 4.0e-9, 7.0e-9, 10.0e-9,
    };
    const std::array<std::array<double, 2>, 5> xy = {{
        {0.0, 0.0},
        {r, 0.0},
        {0.0, r},
        {-r, 0.0},
        {0.0, -r},
    }};
    for (double z : z_levels) {
        for (const auto &p : xy) {
            f.nodes_xyz.push_back(p[0]);
            f.nodes_xyz.push_back(p[1]);
            f.nodes_xyz.push_back(z);
        }
    }

    auto nid = [](uint32_t layer, uint32_t local) -> uint32_t {
        return layer * 5u + local;
    };

    const std::array<std::array<uint32_t, 3>, 4> sectors = {{
        {0u, 1u, 2u},
        {0u, 2u, 3u},
        {0u, 3u, 4u},
        {0u, 4u, 1u},
    }};

    const std::array<std::array<uint32_t, 2>, 4> slabs = {{
        {0u, 1u},
        {1u, 2u},
        {3u, 4u},
        {4u, 5u},
    }};
    const std::array<uint32_t, 4> slab_markers = {1u, 1u, 2u, 2u};
    const std::array<double, 4> slab_sigmas = {f.sigma1, f.sigma1, f.sigma2, f.sigma2};

    for (size_t s = 0u; s < slabs.size(); ++s) {
        const uint32_t lb = slabs[s][0];
        const uint32_t lt = slabs[s][1];
        for (const auto &tri : sectors) {
            const uint64_t ord = f.cell_types.size();
            f.cell_types.push_back(FULLMAG_FEM_CELL_PRISM6);
            f.cell_offsets.push_back(static_cast<uint32_t>(f.cell_nodes.size()));
            f.cell_nodes.push_back(nid(lb, tri[0]));
            f.cell_nodes.push_back(nid(lb, tri[1]));
            f.cell_nodes.push_back(nid(lb, tri[2]));
            f.cell_nodes.push_back(nid(lt, tri[0]));
            f.cell_nodes.push_back(nid(lt, tri[1]));
            f.cell_nodes.push_back(nid(lt, tri[2]));
            f.cell_global_ordinals.push_back(ord);
            f.cell_markers.push_back(slab_markers[s]);
            f.element_sigma_spm.push_back(slab_sigmas[s]);
        }
    }
    f.cell_offsets.push_back(static_cast<uint32_t>(f.cell_nodes.size()));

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

    for (const auto &tri : sectors) {
        push_tri_facet(nid(0u, tri[0]), nid(0u, tri[2]), nid(0u, tri[1]), 1u);
        push_tri_facet(nid(2u, tri[0]), nid(2u, tri[1]), nid(2u, tri[2]), 10u);
        push_tri_facet(nid(3u, tri[0]), nid(3u, tri[2]), nid(3u, tri[1]), 11u);
        push_tri_facet(nid(5u, tri[0]), nid(5u, tri[1]), nid(5u, tri[2]), 2u);
        f.minus_facet_nodes.push_back(nid(2u, tri[0]));
        f.minus_facet_nodes.push_back(nid(2u, tri[1]));
        f.minus_facet_nodes.push_back(nid(2u, tri[2]));
        f.plus_facet_nodes.push_back(nid(3u, tri[0]));
        f.plus_facet_nodes.push_back(nid(3u, tri[1]));
        f.plus_facet_nodes.push_back(nid(3u, tri[2]));
    }
    const std::array<std::array<uint32_t, 2>, 4> outer_edges = {{
        {1u, 2u},
        {2u, 3u},
        {3u, 4u},
        {4u, 1u},
    }};
    for (const auto &slab : slabs) {
        for (const auto &edge : outer_edges) {
            push_quad_facet(
                nid(slab[0], edge[0]),
                nid(slab[0], edge[1]),
                nid(slab[1], edge[1]),
                nid(slab[1], edge[0]),
                3u);
        }
    }
    f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));

    for (uint32_t k = 0u; k < 5u; ++k) {
        f.minus_terminal_nodes.push_back(nid(0u, k));
        f.plus_terminal_nodes.push_back(nid(5u, k));
    }

    // Bottom stack pinned along +x, top free layer canted along +z or +y.
    f.node_m_xyz.assign(30u * 3u, 0.0);
    for (uint32_t l = 0u; l < 3u; ++l) {
        for (uint32_t k = 0u; k < 5u; ++k) {
            f.node_m_xyz[static_cast<size_t>(nid(l, k)) * 3u + 0u] = 1.0;
        }
    }
    const double inv_sqrt2 = 1.0 / std::sqrt(2.0);
    for (uint32_t l = 3u; l < 6u; ++l) {
        for (uint32_t k = 0u; k < 5u; ++k) {
            const size_t base = static_cast<size_t>(nid(l, k)) * 3u;
            f.node_m_xyz[base + 0u] = inv_sqrt2;
            f.node_m_xyz[base + 2u] = inv_sqrt2;
        }
    }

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

    f.body_markers = {1u, 2u};
    f.body_node_offsets = {0u, 15u, 30u};
    f.body_node_indices.resize(30u);
    for (uint32_t i = 0u; i < 30u; ++i) {
        f.body_node_indices[i] = i;
    }
    f.pair_a = {0u};
    f.pair_b = {1u};
    f.pair_gap = {0.0};
    f.pair_v2_state = {FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE};

    f.cert_v2 = {};
    f.cert_v2.abi_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION;
    f.cert_v2.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mixed_body_certificate_v2));
    f.cert_v2.body_count = 2u;
    f.cert_v2.body_markers = f.body_markers.data();
    f.cert_v2.body_node_offsets = f.body_node_offsets.data();
    f.cert_v2.body_node_offsets_len = f.body_node_offsets.size();
    f.cert_v2.body_node_indices = f.body_node_indices.data();
    f.cert_v2.body_node_index_count = f.body_node_indices.size();
    f.cert_v2.pair_count = 1u;
    f.cert_v2.pair_body_a = f.pair_a.data();
    f.cert_v2.pair_body_b = f.pair_b.data();
    f.cert_v2.pair_min_gap_m = f.pair_gap.data();
    f.cert_v2.pair_contact_state = f.pair_v2_state.data();
    return f;
}

fullmag_fem_backend *create_cpu_backend(
    SymmetricSplitPillar &f,
    fullmag_fem_integrator integrator,
    double dt_s,
    const fullmag_fem_adaptive_config *adaptive_cfg,
    bool with_external_field)
{
    fullmag_fem_plan_desc plan{};
    plan.mesh = f.mesh;
    plan.material.saturation_magnetisation = 8.0e5;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = 0.02;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1u;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = integrator;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.has_external_field = with_external_field ? 1 : 0;
    plan.external_field_am[0] = with_external_field ? 1.5e4 : 0.0;
    plan.external_field_am[1] = 0.0;
    plan.external_field_am[2] = with_external_field ? 5.0e3 : 0.0;
    plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
    plan.demag_solver.relative_tolerance = 1.0e-10;
    plan.demag_solver.max_iterations = 500u;
    plan.air_box_factor = 3.0;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    plan.initial_magnetization_xyz = f.node_m_xyz.data();
    plan.initial_magnetization_len = f.node_m_xyz.size();
    plan.dt_seconds = dt_s;
    plan.adaptive_config = adaptive_cfg;
    plan.use_consistent_mass = 0;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.eager_initial_effective_field = 1;
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;

    fullmag_fem_plan_desc_v2 plan_v2{};
    plan_v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    plan_v2.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_plan_desc_v2));
    plan_v2.base = plan;

    fullmag_fem_plan_desc_v3 plan_v3{};
    plan_v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    plan_v3.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_plan_desc_v3));
    plan_v3.base = plan_v2;
    plan_v3.mixed_body_certificate_v2 = &f.cert_v2;

    fullmag_fem_adaptive_config_v2 adapt_v2{};
    const fullmag_fem_adaptive_config_v2 *adapt_v2_ptr = nullptr;
    if (adaptive_cfg != nullptr) {
        adapt_v2.abi_version = FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION;
        adapt_v2.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_adaptive_config_v2));
        adapt_v2.base = *adaptive_cfg;
        adapt_v2_ptr = &adapt_v2;
    }

    fullmag_fem_backend *be = fullmag_fem_backend_create_v4(&plan_v3, adapt_v2_ptr);
    if (be == nullptr) {
        const char *err = fullmag_fem_backend_last_error(nullptr);
        std::fprintf(stderr, "fullmag_fem_backend_create error: %s\n", err ? err : "(null)");
    }
    check(be != nullptr, "fullmag_fem_backend_create failed");
    return be;
}

fullmag_mtj_tunnel_barrier_desc_v1 make_barrier(
    double g_p,
    double g_ap,
    double v_half,
    double c1_p,
    double c2_p,
    double c1_ap,
    double c2_ap,
    uint32_t refresh_mode)
{
    fullmag_mtj_tunnel_barrier_desc_v1 b{};
    init_mtj_prefix(b, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    b.barrier_formulation = FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN;
    b.refresh_mode = refresh_mode;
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
    b.stack_normal_unit[2] = 1.0;
    return b;
}

void attach_tunnel_transport(
    fullmag_fem_backend *be,
    SymmetricSplitPillar &f,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    double v_minus,
    double v_plus,
    uint32_t refresh_eff)
{
    fullmag_fem_mtj_tunnel_transport_config_v1 cfg{};
    init_mtj_prefix(cfg, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    cfg.barrier = &barrier;
    cfg.element_sigma_spm = f.element_sigma_spm.data();
    cfg.element_count = f.element_sigma_spm.size();
    cfg.minus_facet_nodes = f.minus_facet_nodes.data();
    cfg.plus_facet_nodes = f.plus_facet_nodes.data();
    cfg.facet_count = f.minus_facet_nodes.size() / 3u;
    cfg.minus_terminal_nodes = f.minus_terminal_nodes.data();
    cfg.minus_terminal_node_count = f.minus_terminal_nodes.size();
    cfg.plus_terminal_nodes = f.plus_terminal_nodes.data();
    cfg.plus_terminal_node_count = f.plus_terminal_nodes.size();
    cfg.linear_rel_tol = 1.0e-13;
    cfg.linear_max_iters = 2000u;
    cfg.newton_rel_tol = 1.0e-11;
    cfg.newton_max_iters = 40u;
    cfg.minus_terminal_potential_v = v_minus;
    cfg.plus_terminal_potential_v = v_plus;
    cfg.enable_interface_stt = 0u;
    cfg.bind_vcma_voltage_view = 0u;
    cfg.refresh_effective_fields = refresh_eff;

    const int rc = fullmag_fem_mtj_configure_tunnel_transport_v1(be, &cfg);
    check(rc == FULLMAG_FEM_OK, "fullmag_fem_mtj_configure_tunnel_transport_v1 failed");
}

void query_obs(
    fullmag_fem_backend *be,
    fullmag_mtj_circuit_stage_state_v1 *st,
    fullmag_mtj_electrical_observables_v1 *obs,
    double *r_p_ref,
    const char *msg)
{
    if (st != nullptr) {
        *st = {};
        init_mtj_prefix(*st, 0u);
    }
    if (obs != nullptr) {
        *obs = {};
        init_mtj_prefix(*obs, 0u);
    }
    if (fullmag_fem_mtj_query_electrical_observables_v1(be, st, obs, r_p_ref) != FULLMAG_FEM_OK) {
        const char *err = fullmag_fem_backend_last_error(be);
        std::fprintf(stderr, "%s error: %s\n", msg, err ? err : "(null)");
        check(false, msg);
    }
}

void test_nonlinear_bdr_kcl_kvl_and_tangent_slope()
{
    SymmetricSplitPillar f = build_symmetric_split_pillar();
    const auto barrier = make_barrier(
        2.5e11, 1.0e11, 0.45, 0.25, 0.65, 0.15, 0.55, FULLMAG_MTJ_REFRESH_PER_RK_STAGE);

    const double v_dc = 0.65;
    const double r_load = 1200.0;

    fullmag_fem_backend *be = create_cpu_backend(f, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, false);
    attach_tunnel_transport(be, f, barrier, 0.0, 0.0, 0u);

    fullmag_fem_mtj_circuit_config_v1 circ{};
    init_mtj_prefix(circ, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    init_mtj_prefix(circ.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    circ.base.topology = FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL;
    circ.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
    circ.base.rf_enabled = 0u;
    circ.base.has_r_load = 1u;
    circ.base.r_load_ohm = r_load;
    circ.base.dc_bias_si = v_dc;
    circ.newton_max_iters = 32u;
    circ.newton_tol_v = 1.0e-13;
    circ.lockin_window_start_s = 0.0;
    circ.lockin_window_end_s = 1.0e100;
    circ.oersted_enabled = 0u;
    circ.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
    circ.refresh_effective_fields = 1u;
    check(fullmag_fem_mtj_configure_circuit_v1(be, &circ) == FULLMAG_FEM_OK,
          "nonlinear BDR 4T circuit configure failed");

    fullmag_mtj_circuit_stage_state_v1 st{};
    fullmag_mtj_electrical_observables_v1 obs{};
    double r_p_ref = 0.0;
    query_obs(be, &st, &obs, &r_p_ref, "initial query_electrical_observables failed");
    check(r_p_ref > 0.0, "r_p_ref_4t must be positive");
    check_near(st.v_mtj_v + r_load * st.i_mtj_a, v_dc, 1.0e-10, 1.0e-13,
               "4T + R_load KVL balance");
    check_near(obs.mtj_resistance_ohm, st.v_mtj_v / st.i_mtj_a, 1.0e-11, 1.0e-15,
               "R_mtj = V_mtj / I_mtj");
    check_near(obs.mtj_tmr_ratio, (st.r_mtj_ohm - r_p_ref) / r_p_ref, 1.0e-12, 1.0e-15,
               "TMR formula");

    // Step forward and check tangent conductance consistency via finite difference across nearby DC bias.
    fullmag_fem_step_stats step_stats{};
    check(fullmag_fem_backend_step(be, 1.0e-13, &step_stats) == FULLMAG_FEM_OK,
          "nonlinear BDR step failed");
    query_obs(be, &st, &obs, nullptr, "post-step query failed");
    check_near(st.v_mtj_v + r_load * st.i_mtj_a, v_dc, 1.0e-10, 1.0e-13,
               "post-step 4T + R_load KVL balance");

    // Probe intrinsic junction dI/dV on a pair of prescribed-voltage solves around st.v_mtj_v.
    const double eps_v = 1.0e-4;
    fullmag_fem_backend *be_p = create_cpu_backend(f, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, false);
    fullmag_fem_backend *be_m = create_cpu_backend(f, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, false);
    attach_tunnel_transport(be_p, f, barrier, st.v_mtj_v + eps_v, 0.0, 1u);
    attach_tunnel_transport(be_m, f, barrier, st.v_mtj_v - eps_v, 0.0, 1u);
    fullmag_mtj_electrical_observables_v1 obs_p{}, obs_m{};
    query_obs(be_p, nullptr, &obs_p, nullptr, "be_p query failed");
    query_obs(be_m, nullptr, &obs_m, nullptr, "be_m query failed");
    const double i_mid = 0.5 * (obs_p.mtj_current_a + obs_m.mtj_current_a);
    const double fd_g_tan = (obs_p.mtj_current_a - obs_m.mtj_current_a) / (2.0 * eps_v);
    // Re-evaluate initial circuit operating point at same m0 to compare directly.
    fullmag_mtj_circuit_stage_state_v1 st0{};
    fullmag_fem_backend *be0 = create_cpu_backend(f, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, false);
    attach_tunnel_transport(be0, f, barrier, 0.0, 0.0, 0u);
    check(fullmag_fem_mtj_configure_circuit_v1(be0, &circ) == FULLMAG_FEM_OK, "be0 config failed");
    query_obs(be0, &st0, nullptr, nullptr, "be0 query failed");
    // Using slightly perturbed v_dc gives dI/dV_junc = (I2 - I1) / (V2 - V1).
    circ.base.dc_bias_si = v_dc + 2.0e-3;
    check(fullmag_fem_mtj_configure_circuit_v1(be0, &circ) == FULLMAG_FEM_OK, "be0 perturb config failed");
    fullmag_mtj_circuit_stage_state_v1 st1{};
    query_obs(be0, &st1, nullptr, nullptr, "be0 perturb query failed");
    const double circuit_slope = (st1.i_mtj_a - st0.i_mtj_a) / (st1.v_mtj_v - st0.v_mtj_v);
    check(i_mid > 0.0 && fd_g_tan > 0.0, "nonlinear tangent slope must be positive");
    check_near(circuit_slope, fd_g_tan, 1.0e-2, 1.0e-12,
               "circuit nonlinear slope matches direct Robin finite-difference dI/dV");

    fullmag_fem_backend_destroy(be0);
    fullmag_fem_backend_destroy(be_p);
    fullmag_fem_backend_destroy(be_m);
    fullmag_fem_backend_destroy(be);
}

void test_topologies_bias_tee_modes_lockin_and_rk45_rollback()
{
    SymmetricSplitPillar f = build_symmetric_split_pillar();
    const auto lin_barrier = make_barrier(
        2.0e11, 1.0e11, 0.0, 0.0, 0.0, 0.0, 0.0, FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR);
    const auto nl_barrier = make_barrier(
        2.0e11, 1.0e11, 0.5, 0.2, 0.5, 0.1, 0.4, FULLMAG_MTJ_REFRESH_PER_RK_STAGE);

    // 1. Mode 3 DC current source on SeriesRectenna + Modes on TwoTerminalWithFieldLine
    {
        fullmag_fem_backend *be = create_cpu_backend(f, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, false);
        attach_tunnel_transport(be, f, lin_barrier, 0.0, 0.0, 0u);
        fullmag_fem_mtj_circuit_config_v1 circ{};
        init_mtj_prefix(circ, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE | FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER);
        init_mtj_prefix(circ.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
        circ.base.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
        circ.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_CURRENT;
        circ.base.rf_enabled = 0u;
        circ.base.z0_ohm = 50.0;
        circ.base.r_series_ohm = 15.0;
        circ.base.dc_bias_si = 2.0e-4;
        circ.newton_max_iters = 24u;
        circ.newton_tol_v = 1.0e-12;
        circ.lockin_window_start_s = 0.0;
        circ.lockin_window_end_s = 1.0e100;
        circ.oersted_enabled = 1u;
        circ.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
        circ.refresh_effective_fields = 1u;
        check(fullmag_fem_mtj_configure_circuit_v1(be, &circ) == FULLMAG_FEM_OK,
              "SeriesRectenna Mode 3 configure failed");
        fullmag_mtj_circuit_stage_state_v1 st{};
        fullmag_mtj_electrical_observables_v1 obs{};
        query_obs(be, &st, &obs, nullptr, "SeriesRectenna query failed");
        check_near(st.i_mtj_a, 2.0e-4, 1.0e-9, 1.0e-18, "SeriesRectenna DC current");
        check_near(st.i_field_line_a, st.i_mtj_a, 1.0e-12, 1.0e-20, "SeriesRectenna I_fl == I_mtj");
        fullmag_fem_backend_destroy(be);
    }

    // 2. TwoTerminalWithFieldLine + finite RF bias-tee (Mode 1) + external field line basis
    {
        fullmag_fem_backend *be = create_cpu_backend(f, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, false);
        attach_tunnel_transport(be, f, nl_barrier, 0.0, 0.0, 0u);
        std::vector<double> fl_basis(30u * 3u, 0.0);
        for (size_t i = 0u; i < 30u; ++i) {
            fl_basis[3u * i + 1u] = 5.0e6;
        }
        fullmag_fem_mtj_circuit_config_v1 circ{};
        init_mtj_prefix(circ, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE | FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER);
        init_mtj_prefix(circ.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
        circ.base.topology = FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL;
        circ.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
        circ.base.rf_enabled = 1u;
        circ.base.z0_ohm = 50.0;
        circ.base.r_series_ohm = 10.0;
        circ.base.c_pad_f = 5.0e-15;
        circ.base.l_field_line_h = 1.0e-11;
        circ.base.bias_tee_c_f = 1.0e-12;
        circ.base.bias_tee_l_h = 1.0e-9;
        circ.base.dc_bias_si = 0.05;
        circ.base.rf_v_th_peak_v = 0.04;
        circ.base.rf_frequency_hz = 2.0e9;
        circ.fl_ext_current_a = 1.5e-3;
        circ.ideal_bias_tee = 0u;
        circ.lockin_enabled = 1u;
        circ.newton_max_iters = 24u;
        circ.newton_tol_v = 1.0e-12;
        circ.lockin_window_start_s = 0.0;
        circ.lockin_window_end_s = 1.0e100;
        circ.oersted_enabled = 1u;
        circ.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
        circ.field_line_h_basis_xyz = fl_basis.data();
        circ.field_line_h_basis_len = fl_basis.size();
        circ.refresh_effective_fields = 1u;
        check(fullmag_fem_mtj_configure_circuit_v1(be, &circ) == FULLMAG_FEM_OK,
              "2T+FL Mode 1 configure failed");
        fullmag_fem_step_stats stats{};
        for (int s = 0; s < 5; ++s) {
            check(fullmag_fem_backend_step(be, 2.0e-12, &stats) == FULLMAG_FEM_OK,
                  "2T+FL Mode 1 step failed");
        }
        fullmag_mtj_circuit_stage_state_v1 st{};
        fullmag_mtj_electrical_observables_v1 obs{};
        query_obs(be, &st, &obs, nullptr, "2T+FL Mode 1 query failed");
        check_near(st.i_field_line_a, 1.5e-3, 1.0e-12, 1.0e-18, "2T+FL external I_fl");
        check(st.lockin_weight_s > 0.0 && std::isfinite(obs.spin_diode_rectified_voltage_v),
              "Mode 1 lock-in accumulator active");
        fullmag_fem_backend_destroy(be);
    }

    // 3. Mode 2 ideal bias-tee + lock-in + RK45 adaptive step rollback atomicity
    auto make_mode2_cfg = [&]() {
        fullmag_fem_mtj_circuit_config_v1 circ{};
        init_mtj_prefix(circ, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
        init_mtj_prefix(circ.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
        circ.base.topology = FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL;
        circ.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_CURRENT;
        circ.base.rf_enabled = 1u;
        circ.base.z0_ohm = 50.0;
        circ.base.r_shunt_ohm = 500.0;
        circ.base.c_pad_f = 5.0e-15;
        circ.base.dc_bias_si = 5.0e-5;
        circ.base.rf_v_th_peak_v = 0.05;
        circ.base.rf_frequency_hz = 5.0e9;
        circ.ideal_bias_tee = 1u;
        circ.lockin_enabled = 1u;
        circ.newton_max_iters = 24u;
        circ.newton_tol_v = 1.0e-12;
        circ.lockin_window_start_s = 0.0;
        circ.lockin_window_end_s = 1.0e100;
        circ.oersted_enabled = 0u;
        circ.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
        circ.refresh_effective_fields = 1u;
        return circ;
    };

    fullmag_fem_adaptive_config adapt{};
    adapt.atol = 1.0e-8;
    adapt.rtol = 1.0e-8;
    adapt.dt_initial = 5.0e-11; // Intentionally large to trigger at least one RK45 rejection
    adapt.dt_min = 1.0e-15;
    adapt.dt_max = 1.0e-10;
    adapt.safety = 0.9;
    adapt.growth_limit = 2.0;
    adapt.shrink_limit = 0.25;
    adapt.max_reject = 12u;

    fullmag_fem_backend *be_rk45 = create_cpu_backend(
        f, FULLMAG_FEM_INTEGRATOR_RK45_DP54, adapt.dt_initial, &adapt, false);
    attach_tunnel_transport(be_rk45, f, nl_barrier, 0.0, 0.0, 0u);
    auto circ_m2 = make_mode2_cfg();
    check(fullmag_fem_mtj_configure_circuit_v1(be_rk45, &circ_m2) == FULLMAG_FEM_OK,
          "Mode 2 RK45 configure failed");
    fullmag_fem_step_stats stats_rk45{};
    check(fullmag_fem_backend_step(be_rk45, adapt.dt_initial, &stats_rk45) == FULLMAG_FEM_OK,
          "Mode 2 RK45 step failed");
    check(stats_rk45.dt_seconds > 0.0 && stats_rk45.time_seconds > 0.0,
          "RK45 accepted nonzero step");
    fullmag_mtj_circuit_stage_state_v1 st_rk45{};
    fullmag_mtj_electrical_observables_v1 obs_rk45{};
    query_obs(be_rk45, &st_rk45, &obs_rk45, nullptr, "Mode 2 RK45 query failed");
    check_near(st_rk45.lockin_weight_s, stats_rk45.time_seconds, 1.0e-12, 1.0e-22,
               "lockin_weight_s equals accepted elapsed time (no double-counting on rejected tries)");
    check(std::isfinite(obs_rk45.spin_diode_rectified_voltage_v) &&
              std::isfinite(obs_rk45.spin_diode_in_phase_v) &&
              std::isfinite(obs_rk45.spin_diode_quadrature_v),
          "Mode 2 spin-diode lock-in outputs finite");

    // Re-run cleanly with exact accepted dt as first step to verify bit/numerical parity after rejections.
    fullmag_fem_backend *be_ref = create_cpu_backend(
        f, FULLMAG_FEM_INTEGRATOR_RK45_DP54, stats_rk45.dt_seconds, &adapt, false);
    attach_tunnel_transport(be_ref, f, nl_barrier, 0.0, 0.0, 0u);
    check(fullmag_fem_mtj_configure_circuit_v1(be_ref, &circ_m2) == FULLMAG_FEM_OK,
          "Mode 2 clean ref configure failed");
    fullmag_fem_step_stats stats_ref{};
    check(fullmag_fem_backend_step(be_ref, stats_rk45.dt_seconds, &stats_ref) == FULLMAG_FEM_OK,
          "Mode 2 clean ref step failed");
    fullmag_mtj_circuit_stage_state_v1 st_ref{};
    query_obs(be_ref, &st_ref, nullptr, nullptr, "Mode 2 clean ref query failed");
    check_near(st_rk45.v_mtj_v, st_ref.v_mtj_v, 1.0e-12, 1.0e-15,
               "RK45 rollback preserves exact circuit V_mtj");
    check_near(st_rk45.i_mtj_a, st_ref.i_mtj_a, 1.0e-12, 1.0e-18,
               "RK45 rollback preserves exact circuit I_mtj");
    check_near(st_rk45.lockin_v_dc_acc, st_ref.lockin_v_dc_acc, 1.0e-12, 1.0e-22,
               "RK45 rollback preserves exact lock-in accumulator");

    fullmag_fem_backend_destroy(be_ref);
    fullmag_fem_backend_destroy(be_rk45);
}

void test_pillar_oersted_right_hand_rule_and_energy_invariance()
{
    SymmetricSplitPillar f = build_symmetric_split_pillar();
    const auto barrier = make_barrier(
        2.0e11, 2.0e11, 0.0, 0.0, 0.0, 0.0, 0.0, FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR);

    auto run_oersted_probe = [&](double v_minus,
                                 double v_plus,
                                 bool enable_oersted,
                                 std::vector<double> &out_h_eff,
                                 fullmag_fem_step_stats &out_stats,
                                 double &out_current_a) {
        fullmag_fem_backend *be = create_cpu_backend(
            f, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, true);
        if (enable_oersted) {
            // Test pillar-only dynamic Oersted without an ExternalCircuit DAE.
            attach_tunnel_transport(be, f, barrier, v_minus, v_plus, 0u);
            fullmag_fem_mtj_circuit_config_v1 oe_cfg{};
            init_mtj_prefix(oe_cfg, FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER);
            oe_cfg.oersted_enabled = 1u;
            oe_cfg.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
            oe_cfg.refresh_effective_fields = 1u;
            check(fullmag_fem_mtj_configure_circuit_v1(be, &oe_cfg) == FULLMAG_FEM_OK,
                  "pillar-only Oersted configure failed");
        } else {
            attach_tunnel_transport(be, f, barrier, v_minus, v_plus, 1u);
        }
        out_h_eff.assign(30u * 3u, 0.0);
        check(fullmag_fem_backend_copy_field_f64(
                  be, FULLMAG_FEM_OBSERVABLE_H_EFF, out_h_eff.data(), out_h_eff.size()) ==
                  FULLMAG_FEM_OK,
              "copy H_eff failed");
        check(fullmag_fem_backend_snapshot_stats(be, &out_stats) == FULLMAG_FEM_OK,
              "snapshot_stats failed");
        fullmag_mtj_electrical_observables_v1 obs{};
        query_obs(be, nullptr, &obs, nullptr, "query obs failed");
        out_current_a = obs.mtj_current_a;
        fullmag_fem_backend_destroy(be);
    };

    std::vector<double> h_off, h_pos, h_neg;
    fullmag_fem_step_stats st_off{}, st_pos{}, st_neg{};
    double i_off = 0.0, i_pos = 0.0, i_neg = 0.0;
    run_oersted_probe(0.4, 0.0, false, h_off, st_off, i_off);
    run_oersted_probe(0.4, 0.0, true, h_pos, st_pos, i_pos);
    run_oersted_probe(0.0, 0.4, true, h_neg, st_neg, i_neg);

    check(i_pos > 0.0, "positive bias produces +z current");
    check_near(i_neg, -i_pos, 1.0e-12, 1.0e-20, "reverse bias negates current");

    // Non-variational Oersted invariant: step-0 Zeeman and total energy are untouched!
    check_near(st_pos.external_energy_joules, st_off.external_energy_joules, 0.0, 1.0e-30,
               "Oersted leaves external_energy_joules invariant");
    check_near(st_pos.total_energy_joules, st_off.total_energy_joules, 0.0, 1.0e-30,
               "Oersted leaves total_energy_joules invariant");

    // Check Ampère right-hand rule at split layer l=3 (z=4nm+): nodes (R,0), (0,R), (-R,0), (0,-R)
    // Node local indices: 1=(R,0), 2=(0,R), 3=(-R,0), 4=(0,-R)
    auto dH = [&](uint32_t layer, uint32_t local, uint32_t comp) -> double {
        const size_t idx = (static_cast<size_t>(layer) * 5u + static_cast<size_t>(local)) * 3u + comp;
        return h_pos[idx] - h_off[idx];
    };
    const double dh1_y = dH(3u, 1u, 1u); // (+R, 0) -> +y for +z current
    const double dh2_x = dH(3u, 2u, 0u); // (0, +R) -> -x
    const double dh3_y = dH(3u, 3u, 1u); // (-R, 0) -> -y
    const double dh4_x = dH(3u, 4u, 0u); // (0, -R) -> +x
    check(dh1_y > 10.0, "Oersted at (+R,0) has positive Hy by right-hand rule");
    check_near(dh2_x, -dh1_y, 1.0e-10, 1.0e-8, "C4 rotational symmetry at (0,+R)");
    check_near(dh3_y, -dh1_y, 1.0e-10, 1.0e-8, "C4 rotational symmetry at (-R,0)");
    check_near(dh4_x, dh1_y, 1.0e-10, 1.0e-8, "C4 rotational symmetry at (0,-R)");
    check_near(dH(3u, 1u, 0u), 0.0, 0.0, 1.0e-6, "zero radial Hx at (+R,0)");
    check_near(dH(3u, 1u, 2u), 0.0, 0.0, 1.0e-6, "zero axial Hz for J || z");

    // Infinite square-prism magnitude check: H_phi ~ I / (2*pi*R) order of magnitude
    const double h_ampere_circle = i_pos / (2.0 * 3.14159265358979323846 * f.radius_m);
    check(dh1_y > 0.5 * h_ampere_circle && dh1_y < 2.0 * h_ampere_circle,
          "Oersted magnitude matches Ampere I/(2*pi*R) scale");

    // Reversing terminal voltage negates Oersted delta identically.
    for (size_t k = 0u; k < h_pos.size(); ++k) {
        const double dp = h_pos[k] - h_off[k];
        const double dn = h_neg[k] - h_off[k];
        check_near(dn, -dp, 1.0e-10, 1.0e-8, "reversing polarity negates Oersted field");
    }
}

void test_forced_gpu_fail_closed()
{
    SymmetricSplitPillar f = build_symmetric_split_pillar();
    const auto barrier = make_barrier(
        2.0e11, 1.0e11, 0.0, 0.0, 0.0, 0.0, 0.0, FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR);
    fullmag_fem_backend *be = create_cpu_backend(
        f, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, false);
    attach_tunnel_transport(be, f, barrier, 0.0, 0.0, 0u);

    check(fullmag_fem_backend_set_gpu_execution_request_v1(
              be, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
          "setting strict GPU request failed");

    fullmag_fem_mtj_circuit_config_v1 circ{};
    init_mtj_prefix(circ, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    init_mtj_prefix(circ.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    circ.base.topology = FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL;
    circ.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
    circ.base.dc_bias_si = 0.2;
    circ.newton_max_iters = 16u;
    circ.newton_tol_v = 1.0e-12;
    const int rc = fullmag_fem_mtj_configure_circuit_v1(be, &circ);
    check(rc == FULLMAG_FEM_ERR_UNAVAILABLE,
          "strict GPU handle must fail closed with FULLMAG_FEM_ERR_UNAVAILABLE");

    fullmag_fem_backend_destroy(be);
}

} // namespace

int main()
{
    test_nonlinear_bdr_kcl_kvl_and_tangent_slope();
    test_topologies_bias_tee_modes_lockin_and_rk45_rollback();
    test_pillar_oersted_right_hand_rule_and_energy_invariance();
    test_forced_gpu_fail_closed();
    std::printf("PASS: fem_mtj_circuit_oersted_contract\n");
    return 0;
}
