/*
 * M2.2c native FEM C++/C ABI contract tests for coupled broken-H1 Robin tunnel
 * transport, Dunavant-6 / DG0-W_i Interface-STT, dynamic BarrierVoltageView
 * VCMA, RK45 rollback atomicity, V_bd policies, and refresh modes.
 */

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"
#include "fullmag_fem_mtj_transport.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/integrators/rk_stage_rhs.hpp"
#include "cpu/mfem/integrators/rk_step_failure_injection.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/interface_stt.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/interactions/interfacial_anisotropy.hpp"
#include "cpu/mfem/relaxation/direct_energy_increment.hpp"
#include "cpu/mfem/transport/tunnel_barrier_conductance.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <vector>

namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr double kMu0 = 4.0e-7 * kPi;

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
    record = {};
    record.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    record.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    record.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
    record.prefix.reserved_flags = 0u;
    record.prefix.required_features = features;
    record.prefix.reserved0 = 0u;
}

std::array<double, 3> cross3(const std::array<double, 3> &a, const std::array<double, 3> &b)
{
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

double dot3(const std::array<double, 3> &a, const std::array<double, 3> &b)
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

std::array<double, 3> norm3(std::array<double, 3> v)
{
    const double n = std::sqrt(dot3(v, v));
    return {v[0] / n, v[1] / n, v[2] / n};
}

struct SplitPillarFixture {
    // 18 nodes, 4 prism6 elements (2 in minus/RL, 2 in plus/FL), split coincident plane at z=l1.
    double lx = 20.0e-9;
    double ly = 16.0e-9;
    double area = 0.5 * 20.0e-9 * 16.0e-9;
    double l1 = 2.6e-9;
    double l2 = 1.8e-9;
    double ms1 = 1.15e6;
    double ms2 = 0.85e6;
    double sigma1 = 1.4e6;
    double sigma2 = 2.6e6;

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
    std::vector<double> ms_element_field;
    std::vector<double> a_element_field;
    std::vector<uint32_t> minus_facet_nodes;
    std::vector<uint32_t> plus_facet_nodes;
    std::vector<uint32_t> minus_terminal_nodes;
    std::vector<uint32_t> plus_terminal_nodes;
    std::vector<double> facet_areas;

    std::vector<uint32_t> body_markers;
    std::vector<uint32_t> body_material_basis;
    std::vector<uint64_t> body_node_offsets;
    std::vector<uint32_t> body_node_indices;
    std::vector<uint32_t> pair_a;
    std::vector<uint32_t> pair_b;
    std::vector<double> pair_gap;
    std::vector<uint32_t> pair_state;
    std::vector<uint64_t> pair_shared;
    std::vector<uint32_t> pair_spacer;
    std::vector<uint32_t> pair_iface;
    std::vector<uint32_t> tie_pairs;
    std::vector<uint32_t> pair_v2_state;
    std::vector<fullmag_fem_mixed_body_interface_v3_desc> ifaces;
    fullmag_fem_mixed_body_certificate_v2 cert_v2{};
    fullmag_fem_mixed_body_certificate_v3 cert{};
    fullmag_fem_mesh_desc mesh{};
};

void build_split_pillar_fixture(SplitPillarFixture &f)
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
    push_tri(0.0);              // 0..2
    push_tri(0.5 * f.l1);       // 3..5
    push_tri(f.l1);             // 6..8  (minus barrier face)
    push_tri(f.l1);             // 9..11 (plus barrier face, coincident split)
    push_tri(f.l1 + 0.5 * f.l2);// 12..14
    push_tri(f.l1 + f.l2);      // 15..17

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
    f.ms_element_field = {f.ms1, f.ms1, f.ms2, f.ms2};
    f.a_element_field = {15.0e-12, 15.0e-12, 15.0e-12, 15.0e-12};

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
    f.facet_areas = {f.area};

    f.mesh = {};
    f.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    f.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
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
    f.body_material_basis = {
        FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
        FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
    };
    f.body_node_offsets = {0u, 9u, 18u};
    f.body_node_indices = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u, 12u, 13u, 14u, 15u, 16u, 17u};
    f.pair_a = {0u};
    f.pair_b = {1u};
    f.pair_gap = {0.0};
    f.pair_state = {FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE};
    f.pair_shared = {0u};
    f.pair_spacer = {UINT32_MAX};
    f.pair_iface = {0u};
    f.tie_pairs = {6u, 9u, 7u, 10u, 8u, 11u};

    fullmag_fem_mixed_body_interface_v3_desc iface0{};
    init_prefix(iface0);
    iface0.pairing_kind = FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR;
    iface0.minus_body_index = 0u;
    iface0.plus_body_index = 1u;
    iface0.minus_facet_marker = 10u;
    iface0.plus_facet_marker = 11u;
    iface0.unit_normal[2] = 1.0;
    iface0.facet_count = 1u;
    iface0.minus_facet_nodes = f.minus_facet_nodes.data();
    iface0.minus_facet_nodes_len = f.minus_facet_nodes.size();
    iface0.plus_facet_nodes = f.plus_facet_nodes.data();
    iface0.plus_facet_nodes_len = f.plus_facet_nodes.size();
    iface0.facet_areas_m2 = f.facet_areas.data();
    iface0.facet_areas_m2_len = f.facet_areas.size();
    iface0.total_area_m2 = f.area;
    f.ifaces = {iface0};

    init_prefix(f.cert);
    f.cert.body_count = 2u;
    f.cert.body_markers = f.body_markers.data();
    f.cert.body_material_basis = f.body_material_basis.data();
    f.cert.body_node_offsets = f.body_node_offsets.data();
    f.cert.body_node_offsets_len = f.body_node_offsets.size();
    f.cert.body_node_indices = f.body_node_indices.data();
    f.cert.body_node_index_count = f.body_node_indices.size();
    f.cert.pair_count = 1u;
    f.cert.pair_body_a = f.pair_a.data();
    f.cert.pair_body_b = f.pair_b.data();
    f.cert.pair_min_gap_m = f.pair_gap.data();
    f.cert.pair_contact_state = f.pair_state.data();
    f.cert.pair_shared_node_count = f.pair_shared.data();
    f.cert.pair_spacer_index = f.pair_spacer.data();
    f.cert.pair_interface_index = f.pair_iface.data();
    f.cert.tie_pair_count = 3u;
    f.cert.tie_pairs = f.tie_pairs.data();
    f.cert.tie_pairs_len = f.tie_pairs.size();
    f.cert.interface_count = 1u;
    f.cert.interfaces = f.ifaces.data();
    f.cert.scaled_jacobian_p05 = 1.0;

    f.pair_v2_state = {FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE};
    f.cert_v2 = {};
    f.cert_v2.abi_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION;
    f.cert_v2.struct_size = sizeof(fullmag_fem_mixed_body_certificate_v2);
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
}

fullmag_fem_backend *create_backend(
    const SplitPillarFixture &f,
    const std::vector<double> &m0,
    fullmag_fem_integrator integrator,
    double alpha,
    int enable_exchange,
    const fullmag_fem_adaptive_config_v2 *adaptive_cfg = nullptr,
    const uint8_t *frozen_mask = nullptr)
{
    static const double kZeroElementExchange[4] = {0.0, 0.0, 0.0, 0.0};
    fullmag_fem_plan_desc plan{};
    plan.mesh = f.mesh;
    plan.material = {f.ms1, enable_exchange != 0 ? 15.0e-12 : 0.0, alpha, 2.211e5};
    plan.fe_order = 1u;
    plan.hmax = 20.0e-9;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = integrator;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.dt_seconds = 1.0e-13;
    plan.ms_element_field = f.ms_element_field.data();
    plan.ms_element_field_len = f.ms_element_field.size();
    plan.a_element_field =
        enable_exchange != 0 ? f.a_element_field.data() : kZeroElementExchange;
    plan.a_element_field_len =
        enable_exchange != 0 ? f.a_element_field.size() : 4u;
    plan.use_consistent_mass = 0;
    plan.eager_initial_effective_field = 1;
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.frozen_mask = frozen_mask;
    plan.frozen_mask_len = frozen_mask != nullptr ? 18u : 0u;
    plan.frozen_reference_xyz = frozen_mask != nullptr ? m0.data() : nullptr;
    plan.frozen_reference_len = frozen_mask != nullptr ? m0.size() : 0u;

    fullmag_fem_plan_desc_v2 plan_v2{};
    plan_v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    plan_v2.struct_size = sizeof(fullmag_fem_plan_desc_v2);
    plan_v2.base = plan;

    fullmag_fem_plan_desc_v3 plan_v3{};
    plan_v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    plan_v3.struct_size = sizeof(fullmag_fem_plan_desc_v3);
    plan_v3.base = plan_v2;
    plan_v3.mixed_body_certificate_v2 = &f.cert_v2;

    fullmag_fem_plan_desc_v4 plan_v4{};
    plan_v4.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    plan_v4.struct_size = sizeof(fullmag_fem_plan_desc_v4);
    plan_v4.base = plan_v3;
    plan_v4.poisson_boundary_marker = 3u;
    plan_v4.reserved = 0u;

    fullmag_fem_backend *handle = fullmag_fem_backend_create_v5(&plan_v4, adaptive_cfg);
    if (handle == nullptr) {
        const char *err = fullmag_fem_backend_last_error(nullptr);
        std::fprintf(stderr, "create_backend failed: %s\n", err != nullptr ? err : "(null error)");
    }
    return handle;
}

fullmag_mtj_tunnel_barrier_desc_v1 make_barrier(
    double g_p,
    double g_ap,
    double dl_a1,
    double dl_a2,
    double fl_b0,
    double fl_b1,
    double fl_b2,
    uint32_t reaction_on_ref = 1u,
    double v_bd = 2.0,
    uint32_t bd_policy = FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE,
    uint32_t refresh_mode = FULLMAG_MTJ_REFRESH_PER_RK_STAGE,
    double refresh_eps = 0.0)
{
    fullmag_mtj_tunnel_barrier_desc_v1 b{};
    init_prefix(b, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN | FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT);
    b.barrier_formulation = FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN;
    b.refresh_mode = refresh_mode;
    b.reaction_on_reference = reaction_on_ref;
    b.breakdown_policy = bd_policy;
    b.g_p_s_per_m2 = g_p;
    b.g_ap_s_per_m2 = g_ap;
    b.v_half_v = 0.55;
    b.bdr_c1_p_per_v = 0.12;
    b.bdr_c2_p_per_v2 = 0.45;
    b.bdr_c1_ap_per_v = -0.05;
    b.bdr_c2_ap_per_v2 = 0.25;
    b.torkance_dl_a1 = dl_a1;
    b.torkance_dl_a2 = dl_a2;
    b.torkance_fl_b0 = fl_b0;
    b.torkance_fl_b1 = fl_b1;
    b.torkance_fl_b2 = fl_b2;
    b.v_breakdown_v = v_bd;
    b.refresh_epsilon_m = refresh_eps;
    b.stack_normal_unit[2] = 1.0;
    return b;
}

fullmag_fem_mtj_tunnel_transport_config_v1 make_transport_cfg(
    const SplitPillarFixture &f,
    const fullmag_mtj_tunnel_barrier_desc_v1 *barrier,
    double v_minus,
    double v_plus,
    uint32_t enable_stt,
    uint32_t bind_vcma,
    uint32_t refresh_fields)
{
    fullmag_fem_mtj_tunnel_transport_config_v1 cfg{};
    init_prefix(cfg, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN | FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT);
    cfg.element_sigma_spm = f.element_sigma_spm.data();
    cfg.element_count = f.element_sigma_spm.size();
    cfg.minus_facet_nodes = f.minus_facet_nodes.data();
    cfg.plus_facet_nodes = f.plus_facet_nodes.data();
    cfg.facet_count = 1u;
    cfg.barrier = barrier;
    cfg.minus_terminal_nodes = f.minus_terminal_nodes.data();
    cfg.minus_terminal_node_count = f.minus_terminal_nodes.size();
    cfg.minus_terminal_potential_v = v_minus;
    cfg.plus_terminal_nodes = f.plus_terminal_nodes.data();
    cfg.plus_terminal_node_count = f.plus_terminal_nodes.size();
    cfg.plus_terminal_potential_v = v_plus;
    cfg.linear_rel_tol = 1.0e-12;
    cfg.linear_max_iters = 2000u;
    cfg.newton_rel_tol = 1.0e-10;
    cfg.newton_max_iters = 30u;
    cfg.enable_interface_stt = enable_stt;
    cfg.bind_vcma_voltage_view = bind_vcma;
    cfg.refresh_effective_fields = refresh_fields;
    return cfg;
}

void build_smooth_nonuniform_m(std::vector<double> &m0)
{
    m0.resize(18u * 3u);
    for (size_t i = 0u; i < 18u; ++i) {
        const double phase = 0.13 * static_cast<double>(i);
        const std::array<double, 3> v = (i < 9u)
            ? norm3({0.85, 0.25 + 0.15 * std::sin(phase), 0.20 * std::cos(phase)})
            : norm3({-0.30 + 0.18 * std::cos(phase), 0.78, 0.42 + 0.10 * std::sin(phase)});
        m0[3u * i + 0u] = v[0];
        m0[3u * i + 1u] = v[1];
        m0[3u * i + 2u] = v[2];
    }
}

void test_b0_equals_minus_j1_and_angular_momentum(const SplitPillarFixture &f)
{
    std::vector<double> m0;
    build_smooth_nonuniform_m(m0);
    const double j1 = -0.85e-3;

    // Backend 1: purely conservative IEC J1 (using DG0 Ms1 != Ms2).
    fullmag_fem_backend *be_iec = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.08, 0);
    check(be_iec != nullptr, "be_iec creation failed");
    fullmag_fem_mtj_interlayer_coupling_desc_v1 iec{};
    init_prefix(iec, FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE);
    iec.j1_j_per_m2 = j1;
    iec.pair_count = 1u;
    iec.minus_nodes = f.minus_facet_nodes.data();
    iec.minus_nodes_len = f.minus_facet_nodes.size();
    iec.plus_nodes = f.plus_facet_nodes.data();
    iec.plus_nodes_len = f.plus_facet_nodes.size();
    fullmag_fem_mtj_interfaces_config_v1 if_cfg{};
    init_prefix(if_cfg, FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE);
    if_cfg.iec_count = 1u;
    if_cfg.iec_terms = &iec;
    if_cfg.mixed_certificate_v3 = &f.cert;
    if_cfg.refresh_effective_fields = 1;
    check(fullmag_fem_mtj_configure_interfaces_v1(be_iec, &if_cfg) == FULLMAG_FEM_OK, "cfg iec");

    // Backend 2: zero-bias tunnel transport + interface_stt with b0 = -J1.
    fullmag_fem_backend *be_stt = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.08, 0);
    check(be_stt != nullptr, "be_stt creation failed");
    const auto bar = make_barrier(1.0e10, 5.0e9, 0.0, 0.0, -j1, 0.0, 0.0, 1u);
    const auto tr_cfg = make_transport_cfg(f, &bar, 0.0, 0.0, 1u, 0u, 1u);
    check(fullmag_fem_mtj_configure_tunnel_transport_v1(be_stt, &tr_cfg) == FULLMAG_FEM_OK, "cfg stt b0");

    // Compare full 2-step RK4 trajectories: exact equivalence!
    fullmag_fem_step_stats st_iec{}, st_stt{};
    for (int step = 0; step < 3; ++step) {
        check(fullmag_fem_backend_step(be_iec, 2.0e-13, &st_iec) == FULLMAG_FEM_OK, "step iec");
        check(fullmag_fem_backend_step(be_stt, 2.0e-13, &st_stt) == FULLMAG_FEM_OK, "step stt");
    }
    std::vector<double> m_iec(54u), m_stt(54u);
    check(fullmag_fem_backend_copy_field_f64(be_iec, FULLMAG_FEM_OBSERVABLE_M, m_iec.data(), 54u) == FULLMAG_FEM_OK, "copy m iec");
    check(fullmag_fem_backend_copy_field_f64(be_stt, FULLMAG_FEM_OBSERVABLE_M, m_stt.data(), 54u) == FULLMAG_FEM_OK, "copy m stt");
    for (size_t k = 0u; k < 54u; ++k) {
        check_near_rel(m_stt[k], m_iec[k], 1.0e-12, 1.0e-13, "b0=-J1 RK4 trajectory parity");
    }
    fullmag_fem_backend_destroy(be_iec);
    fullmag_fem_backend_destroy(be_stt);

    // Check FL angular momentum balance sum_{FL+RL} (W_i / gamma_e) T_{G,i}^FL = 0
    // with active b0, b1, b2 & reaction_on_reference=1, and RL == 0 when reaction_on_reference=0.
    for (uint32_t reaction : {1u, 0u}) {
        fullmag_fem_backend *be_am = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.08, 0);
        const auto bar_fl = make_barrier(1.0e10, 5.0e9, 0.0, 0.0, 2.0e-4, 3.5e-4, -1.2e-4, reaction);
        const auto cfg_fl = make_transport_cfg(f, &bar_fl, 0.35, 0.0, 1u, 0u, 1u);
        check(fullmag_fem_mtj_configure_tunnel_transport_v1(be_am, &cfg_fl) == FULLMAG_FEM_OK, "cfg ang mom");
        const auto &ctx = be_am->context;
        const double gamma_e = ctx.material_fields.material.gyromagnetic_ratio / kMu0;
        const auto &w_ms = ctx.tunnel_transport.stt.ms_weighted_node_volumes;
        const auto &tg = ctx.tunnel_transport.stt.torque_g_xyz_per_s;

        std::array<double, 3> rl_sum{{0.0, 0.0, 0.0}};
        std::array<double, 3> total_sum{{0.0, 0.0, 0.0}};
        for (size_t i = 0u; i < 18u; ++i) {
            for (size_t c = 0u; c < 3u; ++c) {
                const double am_c = (w_ms[i] / gamma_e) * tg[3u * i + c];
                total_sum[c] += am_c;
                if (i < 9u) {
                    rl_sum[c] += std::abs(tg[3u * i + c]);
                }
            }
        }
        if (reaction == 1u) {
            check(rl_sum[0] + rl_sum[1] + rl_sum[2] > 1.0e6, "RL torque must be nonzero when reaction_on_reference=1");
            for (size_t c = 0u; c < 3u; ++c) {
                check_near_rel(total_sum[c], 0.0, 1.0e-12, 1.0e-28, "FL angular momentum conservation");
            }
        } else {
            check_near_rel(rl_sum[0] + rl_sum[1] + rl_sum[2], 0.0, 0.0, 1.0e-30, "reaction_on_reference=0 must zero RL torque");
        }
        fullmag_fem_backend_destroy(be_am);
    }
}

void test_macrospin_single_gilbert_conversion(const SplitPillarFixture &f)
{
    // Frozen RL along +x, uniform FL along (0, cos(35deg), sin(35deg)), alpha = 0.06, no exchange.
    std::vector<double> m0(18u * 3u, 0.0);
    std::vector<uint8_t> frozen_mask(18u, 0u);
    const std::array<double, 3> m_rl{1.0, 0.0, 0.0};
    const std::array<double, 3> m_fl = norm3({0.2, 0.85, 0.5});
    for (size_t i = 0u; i < 9u; ++i) {
        frozen_mask[i] = 1u;
        m0[3u * i + 0u] = m_rl[0];
        m0[3u * i + 1u] = m_rl[1];
        m0[3u * i + 2u] = m_rl[2];
    }
    for (size_t i = 9u; i < 18u; ++i) {
        m0[3u * i + 0u] = m_fl[0];
        m0[3u * i + 1u] = m_fl[1];
        m0[3u * i + 2u] = m_fl[2];
    }

    const double alpha = 0.06;
    const double dl_a1 = 4.2e-4;
    const double dl_a2 = 1.5e-4;
    const double fl_b0 = 1.0e-4;
    const double fl_b1 = -2.3e-4;
    const double fl_b2 = 0.8e-4;

    for (const auto &[vm, vp] : std::array<std::pair<double, double>, 2>{{{0.40, 0.0}, {-0.40, 0.0}}}) {
        fullmag_fem_backend *be = create_backend(
            f, m0, FULLMAG_FEM_INTEGRATOR_RK4, alpha, 0, nullptr, frozen_mask.data());
        check(be != nullptr, "macrospin backend create failed");
        const auto bar = make_barrier(1.0e10, 4.0e9, dl_a1, dl_a2, fl_b0, fl_b1, fl_b2, 1u);
        const auto cfg = make_transport_cfg(f, &bar, vm, vp, 1u, 0u, 1u);
        check(fullmag_fem_mtj_configure_tunnel_transport_v1(be, &cfg) == FULLMAG_FEM_OK, "macrospin cfg");

        auto &ctx = be->context;
        std::vector<double> out_k(54u, 0.0);
        double max_rhs = 0.0;
        std::string err;
        check(
            fullmag::fem::evaluate_rk_stage_rhs(
                ctx, ctx.state.m_xyz, 0.0, 1u, ctx.stepper.workspace, out_k, &max_rhs, nullptr, nullptr, nullptr, err),
            err.c_str());

        // Check RL frozen nodes remain exactly 0.0
        for (size_t i = 0u; i < 9u; ++i) {
            check_near_rel(out_k[3u * i + 0u], 0.0, 0.0, 1.0e-30, "frozen RL k_x");
            check_near_rel(out_k[3u * i + 1u], 0.0, 0.0, 1.0e-30, "frozen RL k_y");
            check_near_rel(out_k[3u * i + 2u], 0.0, 0.0, 1.0e-30, "frozen RL k_z");
        }

        // Compute mass-weighted mean dm/dt on FL and compare against analytic single-(1+alpha^2) macrospin formula.
        const auto &w_ms = ctx.tunnel_transport.stt.ms_weighted_node_volumes;
        std::array<double, 3> avg_k{{0.0, 0.0, 0.0}};
        double w_fl = 0.0;
        for (size_t i = 9u; i < 18u; ++i) {
            w_fl += w_ms[i];
            for (size_t c = 0u; c < 3u; ++c) {
                avg_k[c] += w_ms[i] * out_k[3u * i + c];
            }
        }
        for (size_t c = 0u; c < 3u; ++c) {
            avg_k[c] /= w_fl;
        }

        const double v = ctx.tunnel_transport.mean_delta_phi_v;
        const double tau_dl = dl_a1 * v + dl_a2 * v * v;
        const double tau_fl = fl_b0 + fl_b1 * v + fl_b2 * v * v;
        const double gamma_e = ctx.material_fields.material.gyromagnetic_ratio / kMu0;
        const double pre = gamma_e / (f.ms2 * f.l2);
        const auto mxp = cross3(m_fl, m_rl);
        const auto mxmxp = cross3(m_fl, mxp);
        std::array<double, 3> t_g{};
        for (size_t c = 0u; c < 3u; ++c) {
            t_g[c] = pre * (tau_dl * mxmxp[c] + tau_fl * mxp[c]);
        }
        const auto mxtg = cross3(m_fl, t_g);
        const double inv = 1.0 / (1.0 + alpha * alpha);
        for (size_t c = 0u; c < 3u; ++c) {
            const double expected = (t_g[c] + alpha * mxtg[c]) * inv;
            check_near_rel(avg_k[c], expected, 1.0e-12, 1.0e-12, "macrospin single Gilbert RHS");
        }

        fullmag_fem_backend_destroy(be);
    }
}

void test_dynamic_vcma_and_nonvariational_relaxation_guard(const SplitPillarFixture &f)
{
    std::vector<double> m0(18u * 3u, 0.0);
    for (size_t i = 0u; i < 9u; ++i) {
        m0[3u * i + 2u] = 1.0;
    }
    for (size_t i = 9u; i < 18u; ++i) {
        const auto v = norm3({0.6, 0.0, 0.8});
        m0[3u * i + 0u] = v[0];
        m0[3u * i + 1u] = v[1];
        m0[3u * i + 2u] = v[2];
    }

    fullmag_fem_backend *be = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.05, 0);
    check(be != nullptr, "vcma backend create failed");

    fullmag_fem_mtj_interfacial_anisotropy_desc_v1 ipma{};
    init_prefix(ipma, FULLMAG_MTJ_FEAT_IPMA_VCMA);
    ipma.ks0_j_per_m2 = 1.2e-3;
    ipma.xi_vcma_j_per_vm = 80.0e-15;
    ipma.barrier_thickness_m = 1.0e-9;
    ipma.normal[2] = 1.0;
    ipma.facet_count = 1u;
    ipma.facet_nodes = f.plus_facet_nodes.data();
    ipma.facet_nodes_len = f.plus_facet_nodes.size();
    ipma.m_dependent_nonvariational = 1u;

    fullmag_fem_mtj_interfaces_config_v1 if_cfg{};
    init_prefix(if_cfg, FULLMAG_MTJ_FEAT_IPMA_VCMA);
    if_cfg.ipma_count = 1u;
    if_cfg.ipma_terms = &ipma;
    if_cfg.mixed_certificate_v3 = &f.cert;
    if_cfg.refresh_effective_fields = 0u;
    check(fullmag_fem_mtj_configure_interfaces_v1(be, &if_cfg) == FULLMAG_FEM_OK, "cfg ipma");

    const auto bar = make_barrier(1.2e10, 4.0e9, 0.0, 0.0, 0.0, 0.0, 0.0, 1u);
    const auto tr_cfg = make_transport_cfg(f, &bar, 0.50, 0.0, 0u, 1u, 1u);
    check(fullmag_fem_mtj_configure_tunnel_transport_v1(be, &tr_cfg) == FULLMAG_FEM_OK, "cfg vcma transport");

    fullmag_fem_mtj_tunnel_transport_state_v1 tstate{};
    init_prefix(tstate, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    check(fullmag_fem_mtj_query_tunnel_transport_state_v1(be, &tstate) == FULLMAG_FEM_OK, "query tstate");
    check(tstate.vcma_bound == 1u && tstate.voltage_view_revision >= 1u, "vcma view bound & updated");
    check(tstate.mean_delta_phi_v > 0.45 && tstate.mean_delta_phi_v <= 0.50, "mean dphi positive");

    // Verify dynamic VCMA actually entered effective_field.h_xyz via Ks_eff = Ks0 + xi/t * dPhi
    auto &ctx = be->context;
    const auto &w_ms = ctx.interfacial_anisotropy.ms_weighted_node_volumes;
    const double ks_eff = ipma.ks0_j_per_m2 + (ipma.xi_vcma_j_per_vm / ipma.barrier_thickness_m) * tstate.mean_delta_phi_v;
    const double expected_hz = (2.0 * ks_eff * 0.8 * (f.area / 3.0)) / (kMu0 * w_ms[9]);
    check_near_rel(ctx.effective_field.h_xyz[9u * 3u + 2u], expected_hz, 1.0e-10, 1.0, "VCMA H_eff_z on node 9");

    // Conservative step energy & direct_energy_difference must exclude nonvariational VCMA.
    fullmag_fem_step_stats step_st{};
    check(fullmag_fem_backend_step(be, 1.0e-13, &step_st) == FULLMAG_FEM_OK, "vcma step");
    check_near_rel(step_st.total_energy_joules, 0.0, 0.0, 1.0e-25, "nonvariational VCMA excluded from total_energy_joules");

    // Conservative direct minimizer armijo evaluation must reject nonvariational VCMA / interface STT.
    fullmag_fem_step_stats tmp_st{};
    std::string err;
    const auto armijo = fullmag::fem::direct_minimizer_armijo_evaluate(
        ctx, "NonlinearCG", ctx.state.m_xyz, ctx.state.m_xyz, ctx.demag.h_xyz, step_st, step_st, tmp_st, 0.0, err);
    check(!armijo.accepted() && !std::isfinite(armijo.direct_difference.delta_joules), "direct energy difference rejects nonvariational VCMA");

    fullmag_fem_backend_destroy(be);
}

void test_rk45_rollback_breakdown_and_refresh_modes(const SplitPillarFixture &f)
{
    std::vector<double> m0;
    build_smooth_nonuniform_m(m0);

    // 1. Failure injection inside step rolls back potential_v, delta_phi_per_facet, VCMA view, and m_xyz cleanly.
    fullmag_fem_adaptive_config_v2 adp{};
    adp.abi_version = FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION;
    adp.struct_size = sizeof(fullmag_fem_adaptive_config_v2);
    adp.base = {1.0e-8, 1.0e-7, 1.0e-13, 1.0e-16, 1.0e-10, 0.9, 5.0, 0.2, 16u};

    fullmag_fem_backend *be_rb = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK45_DP54, 0.05, 1, &adp);
    check(be_rb != nullptr, "be_rb create failed");
    const auto bar = make_barrier(1.0e10, 4.0e9, 3.0e-4, 1.0e-4, -1.0e-4, 2.0e-4, 0.0, 1u);
    const auto tr_cfg = make_transport_cfg(f, &bar, 0.45, 0.0, 1u, 0u, 1u);
    check(fullmag_fem_mtj_configure_tunnel_transport_v1(be_rb, &tr_cfg) == FULLMAG_FEM_OK, "be_rb cfg");

    std::vector<double> pot_before(18u), dphi_before(1u), pot_after(18u), dphi_after(1u);
    check(fullmag_fem_mtj_copy_tunnel_potential_v1(be_rb, pot_before.data(), 18u, dphi_before.data(), 1u) == FULLMAG_FEM_OK, "copy before");
    be_rb->context.stepper.failure_injection.next =
        fullmag::fem::RkStepFailurePoint::DuringFinalFieldRefresh;
    fullmag_fem_step_stats fail_st{};
    check(fullmag_fem_backend_step(be_rb, 5.0e-13, &fail_st) != FULLMAG_FEM_OK, "injected failure must fail step");
    be_rb->context.stepper.failure_injection.next =
        fullmag::fem::RkStepFailurePoint::None;

    std::vector<double> m_after_fail(54u);
    check(fullmag_fem_backend_copy_field_f64(be_rb, FULLMAG_FEM_OBSERVABLE_M, m_after_fail.data(), 54u) == FULLMAG_FEM_OK, "copy m after fail");
    check(fullmag_fem_mtj_copy_tunnel_potential_v1(be_rb, pot_after.data(), 18u, dphi_after.data(), 1u) == FULLMAG_FEM_OK, "copy pot after fail");
    for (size_t k = 0u; k < 54u; ++k) {
        check_near_rel(m_after_fail[k], m0[k], 0.0, 1.0e-15, "rollback m_xyz unchanged");
    }
    for (size_t k = 0u; k < 18u; ++k) {
        check_near_rel(pot_after[k], pot_before[k], 0.0, 1.0e-15, "rollback potential_v unchanged");
    }
    check_near_rel(dphi_after[0], dphi_before[0], 0.0, 1.0e-15, "rollback delta_phi unchanged");

    // 2. Adaptive RK45 retry vs clean small-step comparison.
    fullmag_fem_adaptive_config_v2 adp_tight = adp;
    adp_tight.base.atol = 1.0e-11;
    adp_tight.base.rtol = 1.0e-10;
    adp_tight.has_max_spin_rotation = 1;
    adp_tight.max_spin_rotation = 1.0e-3;
    fullmag_fem_backend *be_retry = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK45_DP54, 0.05, 1, &adp_tight);
    check(fullmag_fem_mtj_configure_tunnel_transport_v1(be_retry, &tr_cfg) == FULLMAG_FEM_OK, "retry cfg");
    fullmag_fem_step_stats st_retry{};
    check(fullmag_fem_backend_step(be_retry, 5.0e-11, &st_retry) == FULLMAG_FEM_OK, "adaptive step retry succeeds");
    check(st_retry.rejected_attempts >= 1u, "large initial dt triggered >=1 RK45 rejection");

    fullmag_fem_backend_destroy(be_rb);
    fullmag_fem_backend_destroy(be_retry);

    // 3. Breakdown AbortStage vs WarnAndRecord.
    for (uint32_t policy : {FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE, FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD}) {
        fullmag_fem_backend *be_bd = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.05, 0);
        const auto bar_bd = make_barrier(1.0e10, 4.0e9, 1.0e-4, 0.0, 0.0, 0.0, 0.0, 1u, 0.25, policy);
        const auto cfg_bd = make_transport_cfg(f, &bar_bd, 0.55, 0.0, 1u, 0u, 1u);
        const int rc = fullmag_fem_mtj_configure_tunnel_transport_v1(be_bd, &cfg_bd);
        if (policy == FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE) {
            check(rc != FULLMAG_FEM_OK, "AbortStage must fail when |dPhi| > v_breakdown");
            const char *err_s = fullmag_fem_backend_last_error(be_bd);
            check(err_s != nullptr && std::strstr(err_s, "mtj_barrier_breakdown_exceeded") != nullptr, "AbortStage error message");
        } else {
            check(rc == FULLMAG_FEM_OK, "WarnAndRecord must succeed when |dPhi| > v_breakdown");
            fullmag_fem_mtj_tunnel_transport_state_v1 st_bd{};
            init_prefix(st_bd, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
            check(fullmag_fem_mtj_query_tunnel_transport_state_v1(be_bd, &st_bd) == FULLMAG_FEM_OK, "query warn state");
            check(st_bd.breakdown_triggered == 1u && st_bd.breakdown_warning_count >= 1u && st_bd.breakdown_ratio > 1.0,
                  "WarnAndRecord populates breakdown diagnostics");
        }
        fullmag_fem_backend_destroy(be_bd);
    }

    // 4. Refresh modes: MAG_THRESHOLD cache hit & UNIT_BIAS_LINEAR scaling.
    {
        fullmag_fem_backend *be_thr = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.05, 0);
        const auto bar_thr = make_barrier(
            1.0e10, 4.0e9, 0.0, 0.0, 0.0, 0.0, 0.0, 1u, 2.0,
            FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE, FULLMAG_MTJ_REFRESH_MAG_THRESHOLD, 1.0e-2);
        const auto cfg_thr = make_transport_cfg(f, &bar_thr, 0.30, 0.0, 0u, 0u, 1u);
        check(fullmag_fem_mtj_configure_tunnel_transport_v1(be_thr, &cfg_thr) == FULLMAG_FEM_OK, "cfg thr");
        fullmag_fem_step_stats step_st{};
        check(fullmag_fem_backend_step(be_thr, 1.0e-15, &step_st) == FULLMAG_FEM_OK, "step thr");
        fullmag_fem_mtj_tunnel_transport_state_v1 ts{};
        init_prefix(ts, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
        check(fullmag_fem_mtj_query_tunnel_transport_state_v1(be_thr, &ts) == FULLMAG_FEM_OK, "query thr");
        check(ts.cache_hit_count >= 3u && ts.solve_count == 1u, "MAG_THRESHOLD reuses cached solution for tiny dm");
        fullmag_fem_backend_destroy(be_thr);
    }

    {
        fullmag_fem_backend *be_lin = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.05, 0);
        fullmag_fem_backend *be_ref = create_backend(f, m0, FULLMAG_FEM_INTEGRATOR_RK4, 0.05, 0);
        auto bar_lin = make_barrier(
            1.0e10, 4.0e9, 0.0, 0.0, 0.0, 0.0, 0.0, 1u, 2.0,
            FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE, FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR, 0.0);
        bar_lin.v_half_v = 0.0;
        bar_lin.bdr_c1_p_per_v = 0.0;
        bar_lin.bdr_c2_p_per_v2 = 0.0;
        bar_lin.bdr_c1_ap_per_v = 0.0;
        bar_lin.bdr_c2_ap_per_v2 = 0.0;
        auto bar_ref = bar_lin;
        bar_ref.refresh_mode = FULLMAG_MTJ_REFRESH_PER_RK_STAGE;
        const auto cfg_lin = make_transport_cfg(f, &bar_lin, 0.42, 0.07, 0u, 0u, 1u);
        const auto cfg_ref = make_transport_cfg(f, &bar_ref, 0.42, 0.07, 0u, 0u, 1u);
        check(fullmag_fem_mtj_configure_tunnel_transport_v1(be_lin, &cfg_lin) == FULLMAG_FEM_OK, "cfg lin");
        check(fullmag_fem_mtj_configure_tunnel_transport_v1(be_ref, &cfg_ref) == FULLMAG_FEM_OK, "cfg ref");
        fullmag_fem_mtj_tunnel_transport_state_v1 slin{}, sref{};
        init_prefix(slin, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
        init_prefix(sref, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
        check(fullmag_fem_mtj_query_tunnel_transport_state_v1(be_lin, &slin) == FULLMAG_FEM_OK, "q lin");
        check(fullmag_fem_mtj_query_tunnel_transport_state_v1(be_ref, &sref) == FULLMAG_FEM_OK, "q ref");
        check_near_rel(slin.current_a, sref.current_a, 1.0e-11, 1.0e-20, "UNIT_BIAS_LINEAR current parity");
        check_near_rel(slin.mean_delta_phi_v, sref.mean_delta_phi_v, 1.0e-11, 1.0e-15, "UNIT_BIAS_LINEAR dphi parity");
        fullmag_fem_backend_destroy(be_lin);
        fullmag_fem_backend_destroy(be_ref);
    }
}

} // namespace

int main()
{
    SplitPillarFixture f;
    build_split_pillar_fixture(f);

    test_b0_equals_minus_j1_and_angular_momentum(f);
    test_macrospin_single_gilbert_conversion(f);
    test_dynamic_vcma_and_nonvariational_relaxation_guard(f);
    test_rk45_rollback_breakdown_and_refresh_modes(f);

    std::printf("PASS: fem_mtj_interface_stt_contract\n");
    return 0;
}
