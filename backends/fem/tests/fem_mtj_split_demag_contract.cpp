/*
 * Native C++ contract test for M2.2d-2 split-interface scalar-potential tie demag:
 * 1) Algebraic isomorphism between touching_conformal and touching_split_interface
 *    + scalar_potential_tie_pairs for both AIRBOX_ROBIN and AIRBOX_DIRICHLET.
 * 2) Discontinuous [H_demag,z] = -[M_z] across split interface and exact variational
 *    finite-difference identity dE/dm = -mu0 * W_i * H_demag,i with DG0 Ms.
 * 3) Fail-closed guards for missing tie pairs, Fredkin-Koehler, periodic+tie,
 *    non-coincident pairs, and mismatched cert->tie_pairs.
 */

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_mesh.hpp"

#include <algorithm>
#include <array>
#include <cerrno>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <string>
#include <sys/wait.h>
#include <unistd.h>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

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

template <typename T>
void init_mtj_prefix(T &record)
{
    record.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    record.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    record.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
}

struct SplitAirboxFixture {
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

    std::vector<uint32_t> tie_pairs;
    std::vector<uint32_t> rl_nodes;
    std::vector<uint32_t> fl_nodes;
    std::vector<uint32_t> minus_iface_nodes; // RL top (2 tris = 6 u32)
    std::vector<uint32_t> plus_iface_nodes;  // FL bottom (2 tris = 6 u32)

    double a = 10.0e-9;
    double h = 2.0e-9;
    double d_air = 6.0e-9;
    uint32_t outer_marker = 99u;
    uint32_t interface_marker = 12u;

    static double tet_det3(
        const std::vector<double> &xyz,
        uint32_t i0,
        uint32_t i1,
        uint32_t i2,
        uint32_t i3)
    {
        const auto p = [&xyz](uint32_t idx, size_t c) { return xyz[idx * 3u + c]; };
        const double m[3][3] = {
            {p(i1, 0) - p(i0, 0), p(i2, 0) - p(i0, 0), p(i3, 0) - p(i0, 0)},
            {p(i1, 1) - p(i0, 1), p(i2, 1) - p(i0, 1), p(i3, 1) - p(i0, 1)},
            {p(i1, 2) - p(i0, 2), p(i2, 2) - p(i0, 2), p(i3, 2) - p(i0, 2)},
        };
        return m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) -
               m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) +
               m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    }

    static SplitAirboxFixture build(bool split_midplane)
    {
        SplitAirboxFixture f;
        const double a = f.a;
        const double h = f.h;
        const double d = f.d_air;
        const double z_levels[5] = {-d, 0.0, h, 2.0 * h, 2.0 * h + d};
        const double in_xy[4][2] = {{0.0, 0.0}, {a, 0.0}, {a, a}, {0.0, a}};
        const double out_xy[4][2] = {{-d, -d}, {a + d, -d}, {a + d, a + d}, {-d, a + d}};

        auto push_node = [&](double x, double y, double z) -> uint32_t {
            const uint32_t id = static_cast<uint32_t>(f.nodes_xyz.size() / 3u);
            f.nodes_xyz.push_back(x);
            f.nodes_xyz.push_back(y);
            f.nodes_xyz.push_back(z);
            return id;
        };

        // Inner column rings across 4 slabs:
        // Slab 0: air-bottom [-d, 0], Slab 1: RL [0, h], Slab 2: FL [h, 2h], Slab 3: air-top [2h, 2h+d]
        std::array<uint32_t, 4> inner_bot[4]{};
        std::array<uint32_t, 4> inner_top[4]{};

        std::array<uint32_t, 4> shared_z[5]{};
        for (int zi = 0; zi < 5; ++zi) {
            for (int c = 0; c < 4; ++c) {
                shared_z[zi][c] = push_node(in_xy[c][0], in_xy[c][1], z_levels[zi]);
            }
        }
        std::array<uint32_t, 4> fl_bot_split{};
        if (split_midplane) {
            for (int c = 0; c < 4; ++c) {
                fl_bot_split[c] = push_node(in_xy[c][0], in_xy[c][1], z_levels[2]);
                f.tie_pairs.push_back(shared_z[2][c]);
                f.tie_pairs.push_back(fl_bot_split[c]);
            }
        }

        inner_bot[0] = shared_z[0];
        inner_top[0] = shared_z[1];
        inner_bot[1] = shared_z[1];
        inner_top[1] = shared_z[2];
        inner_bot[2] = split_midplane ? fl_bot_split : shared_z[2];
        inner_top[2] = shared_z[3];
        inner_bot[3] = shared_z[3];
        inner_top[3] = shared_z[4];

        // Outer box collar rings (5 rings x 4 nodes).
        std::array<uint32_t, 4> outer_ring[5]{};
        for (int zi = 0; zi < 5; ++zi) {
            for (int c = 0; c < 4; ++c) {
                outer_ring[zi][c] = push_node(out_xy[c][0], out_xy[c][1], z_levels[zi]);
            }
        }

        auto add_cell = [&](uint32_t type, std::initializer_list<uint32_t> verts, uint32_t marker) {
            f.cell_types.push_back(type);
            f.cell_global_ordinals.push_back(static_cast<uint64_t>(f.cell_markers.size()));
            f.cell_markers.push_back(marker);
            for (uint32_t v : verts) {
                f.cell_nodes.push_back(v);
            }
            f.cell_offsets.push_back(static_cast<uint32_t>(f.cell_nodes.size()));
        };
        f.cell_offsets.push_back(0u);

        auto add_facet = [&](uint32_t type, uint32_t role, std::initializer_list<uint32_t> verts, uint32_t marker) {
            f.facet_types.push_back(type);
            f.facet_roles.push_back(role);
            f.facet_global_ordinals.push_back(static_cast<uint64_t>(f.facet_markers.size()));
            f.facet_markers.push_back(marker);
            for (uint32_t v : verts) {
                f.facet_nodes.push_back(v);
            }
            f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));
        };
        f.facet_offsets.push_back(0u);

        const uint32_t slab_markers[4] = {0u, 1u, 2u, 0u};
        for (int s = 0; s < 4; ++s) {
            const auto &lo = inner_bot[s];
            const auto &hi = inner_top[s];
            const uint32_t mk = slab_markers[s];
            add_cell(FULLMAG_FEM_CELL_PRISM6, {lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]}, mk);
            add_cell(FULLMAG_FEM_CELL_PRISM6, {lo[0], lo[2], lo[3], hi[0], hi[2], hi[3]}, mk);
        }

        auto add_pos_tet = [&](uint32_t i0, uint32_t i1, uint32_t i2, uint32_t i3) {
            if (tet_det3(f.nodes_xyz, i0, i1, i2, i3) < 0.0) {
                add_cell(FULLMAG_FEM_CELL_TET4, {i0, i2, i1, i3}, 0u);
            } else {
                add_cell(FULLMAG_FEM_CELL_TET4, {i0, i1, i2, i3}, 0u);
            }
            const size_t base = f.cell_nodes.size() - 4u;
            check(
                tet_det3(
                    f.nodes_xyz,
                    f.cell_nodes[base + 0u],
                    f.cell_nodes[base + 1u],
                    f.cell_nodes[base + 2u],
                    f.cell_nodes[base + 3u]) > 0.0,
                "air tet4 determinant must be positive");
        };

        // Collar around each slab: 4 sides x (1 pyramid5 + 4 tet4) filling [-d,a+d]^2 \ [0,a]^2.
        // Always use canonical shared_z rings so the airbox itself is 100% conforming.
        for (int s = 0; s < 4; ++s) {
            const auto &lo = shared_z[s];
            const auto &hi = shared_z[s + 1];
            const auto &o_lo = outer_ring[s];
            const auto &o_hi = outer_ring[s + 1];
            for (int e = 0; e < 4; ++e) {
                const int en = (e + 1) % 4;
                const uint32_t aq = lo[e];
                const uint32_t bq = lo[en];
                const uint32_t cq = hi[en];
                const uint32_t dq = hi[e];
                const uint32_t ap = o_lo[e];
                const uint32_t bp = o_lo[en];
                const uint32_t cp = o_hi[en];
                const uint32_t dp = o_hi[e];

                // Ensure pyramid base (aq,bq,cq,dq) has (bq-aq)x(dq-aq) pointing toward cp:
                check(
                    tet_det3(f.nodes_xyz, aq, bq, cq, cp) > 0.0 &&
                        tet_det3(f.nodes_xyz, aq, cq, dq, cp) > 0.0,
                    "collar pyramid5 halves must have positive determinant");
                add_cell(FULLMAG_FEM_CELL_PYRAMID5, {aq, bq, cq, dq, cp}, 0u);
                add_pos_tet(aq, bp, bq, cp);
                add_pos_tet(aq, ap, bp, cp);
                add_pos_tet(aq, dq, dp, cp);
                add_pos_tet(aq, dp, ap, cp);

                // Exterior lateral tris on outer box wall
                add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {ap, cp, bp}, f.outer_marker);
                add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {ap, dp, cp}, f.outer_marker);

                if (s == 1 || s == 2) {
                    if (!split_midplane || s == 1) {
                        // Conformal two-owner magnetic/air lateral quad interface facet
                        add_facet(
                            FULLMAG_FEM_FACET_QUAD4,
                            FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
                            {aq, bq, cq, dq},
                            f.interface_marker);
                    } else {
                        // Split midplane FL uses fl_bot_split while conforming air uses shared_z[2];
                        // both quads have one owner and use interface_marker (not outer_marker).
                        add_facet(
                            FULLMAG_FEM_FACET_QUAD4,
                            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                            {aq, bq, cq, dq},
                            f.interface_marker);
                        add_facet(
                            FULLMAG_FEM_FACET_QUAD4,
                            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                            {inner_bot[2][e], inner_bot[2][en], cq, dq},
                            f.interface_marker);
                    }
                }
                if (s == 0) {
                    // Bottom annulus exterior tris (z = -d, normal -z)
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {aq, bp, bq}, f.outer_marker);
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {aq, ap, bp}, f.outer_marker);
                }
                if (s == 3) {
                    // Top annulus exterior tris (z = 2h + d, normal +z)
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {dq, cp, dp}, f.outer_marker);
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {dq, cq, cp}, f.outer_marker);
                }
            }
        }
        // Bottom cap of inner column (z = -d)
        add_facet(
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            {inner_bot[0][0], inner_bot[0][2], inner_bot[0][1]},
            f.outer_marker);
        add_facet(
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            {inner_bot[0][0], inner_bot[0][3], inner_bot[0][2]},
            f.outer_marker);
        // Top cap of inner column (z = 2h + d)
        add_facet(
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            {inner_top[3][0], inner_top[3][1], inner_top[3][2]},
            f.outer_marker);
        add_facet(
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            {inner_top[3][0], inner_top[3][2], inner_top[3][3]},
            f.outer_marker);

        // Record RL/FL body node sets & split interface facets
        for (int c = 0; c < 4; ++c) {
            f.rl_nodes.push_back(inner_bot[1][c]);
        }
        for (int c = 0; c < 4; ++c) {
            f.rl_nodes.push_back(inner_top[1][c]);
        }
        for (int c = 0; c < 4; ++c) {
            f.fl_nodes.push_back(inner_bot[2][c]);
        }
        for (int c = 0; c < 4; ++c) {
            f.fl_nodes.push_back(inner_top[2][c]);
        }
        f.minus_iface_nodes = {
            inner_top[1][0], inner_top[1][1], inner_top[1][2],
            inner_top[1][0], inner_top[1][2], inner_top[1][3],
        };
        f.plus_iface_nodes = {
            inner_bot[2][0], inner_bot[2][1], inner_bot[2][2],
            inner_bot[2][0], inner_bot[2][2], inner_bot[2][3],
        };
        if (split_midplane) {
            add_facet(
                FULLMAG_FEM_FACET_TRI3,
                FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                {f.minus_iface_nodes[0], f.minus_iface_nodes[1], f.minus_iface_nodes[2]},
                102u);
            add_facet(
                FULLMAG_FEM_FACET_TRI3,
                FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                {f.minus_iface_nodes[3], f.minus_iface_nodes[4], f.minus_iface_nodes[5]},
                102u);
            add_facet(
                FULLMAG_FEM_FACET_TRI3,
                FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                {f.plus_iface_nodes[0], f.plus_iface_nodes[1], f.plus_iface_nodes[2]},
                103u);
            add_facet(
                FULLMAG_FEM_FACET_TRI3,
                FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                {f.plus_iface_nodes[3], f.plus_iface_nodes[4], f.plus_iface_nodes[5]},
                103u);
        }
        return f;
    }

    fullmag_fem_mesh_desc mesh_desc() const
    {
        fullmag_fem_mesh_desc d{};
        d.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
        d.struct_size = sizeof(fullmag_fem_mesh_desc);
        d.nodes_xyz = nodes_xyz.data();
        d.nodes_xyz_len = nodes_xyz.size();
        d.cell_types = cell_types.data();
        d.cell_types_len = cell_types.size();
        d.cell_offsets = cell_offsets.data();
        d.cell_offsets_len = cell_offsets.size();
        d.cell_nodes = cell_nodes.data();
        d.cell_nodes_len = cell_nodes.size();
        d.cell_global_ordinals = cell_global_ordinals.data();
        d.cell_global_ordinals_len = cell_global_ordinals.size();
        d.cell_markers = cell_markers.data();
        d.cell_markers_len = cell_markers.size();
        d.facet_types = facet_types.data();
        d.facet_types_len = facet_types.size();
        d.facet_roles = facet_roles.data();
        d.facet_roles_len = facet_roles.size();
        d.facet_offsets = facet_offsets.data();
        d.facet_offsets_len = facet_offsets.size();
        d.facet_nodes = facet_nodes.data();
        d.facet_nodes_len = facet_nodes.size();
        d.facet_global_ordinals = facet_global_ordinals.data();
        d.facet_global_ordinals_len = facet_global_ordinals.size();
        d.facet_markers = facet_markers.data();
        d.facet_markers_len = facet_markers.size();
        return d;
    }
};

struct SplitCertV2Buffers {
    uint32_t body_markers[2]{1u, 2u};
    uint64_t body_node_offsets[3]{0u, 8u, 16u};
    std::vector<uint32_t> body_node_indices;
    uint32_t pair_body_a[1]{0u};
    uint32_t pair_body_b[1]{1u};
    double pair_min_gap_m[1]{0.0};
    uint32_t pair_contact_state[1]{FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE};
    fullmag_fem_mixed_body_certificate_v2 cert{};

    explicit SplitCertV2Buffers(const SplitAirboxFixture &f)
    {
        body_node_indices.insert(body_node_indices.end(), f.rl_nodes.begin(), f.rl_nodes.end());
        body_node_indices.insert(body_node_indices.end(), f.fl_nodes.begin(), f.fl_nodes.end());
        cert.abi_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION;
        cert.struct_size = sizeof(fullmag_fem_mixed_body_certificate_v2);
        cert.body_count = 2u;
        cert.body_markers = body_markers;
        cert.body_node_offsets = body_node_offsets;
        cert.body_node_offsets_len = 3u;
        cert.body_node_indices = body_node_indices.data();
        cert.body_node_index_count = body_node_indices.size();
        cert.pair_count = 1u;
        cert.pair_body_a = pair_body_a;
        cert.pair_body_b = pair_body_b;
        cert.pair_min_gap_m = pair_min_gap_m;
        cert.pair_contact_state = pair_contact_state;
    }
};

struct BackendHolder {
    fullmag_fem_backend *ptr = nullptr;
    ~BackendHolder()
    {
        if (ptr != nullptr) {
            fullmag_fem_backend_destroy(ptr);
        }
    }
};

fullmag_fem_backend *create_demag_backend(
    const SplitAirboxFixture &f,
    const std::vector<double> &m_xyz,
    fullmag_fem_demag_realization demag_realization,
    const fullmag_fem_mixed_body_certificate_v2 *cert_v2,
    const std::vector<double> *ms_elem,
    const std::vector<double> *a_elem,
    const std::vector<uint32_t> *tie_pairs_override = nullptr,
    bool use_gpu = false,
    fullmag_fem_gpu_demag_mode gpu_demag_mode = FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED,
    fullmag_fem_gpu_demag_solver_strategy_v1 gpu_strategy =
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO)
{
    fullmag_fem_plan_desc plan{};
    plan.mesh = f.mesh_desc();
    plan.material.saturation_magnetisation = 1.0e6;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = 0.02;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.fe_order = 1u;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK4;
    plan.enable_exchange = 1u;
    plan.enable_demag = 1u;
    plan.demag_solver = {
        FULLMAG_FEM_LINEAR_SOLVER_CG,
        FULLMAG_FEM_PRECONDITIONER_JACOBI,
        1.0e-13,
        0u,
        0.0,
        500u,
        0u,
    };
    plan.demag_realization = demag_realization;
    plan.robin_beta_mode =
        (demag_realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN) ? 2 : 0;
    plan.robin_beta_factor = 0.0;
    plan.initial_magnetization_xyz = m_xyz.data();
    plan.initial_magnetization_len = m_xyz.size();
    plan.dt_seconds = 1.0e-13;
    if (ms_elem != nullptr && !ms_elem->empty()) {
        plan.ms_element_field = ms_elem->data();
        plan.ms_element_field_len = ms_elem->size();
    }
    if (a_elem != nullptr && !a_elem->empty()) {
        plan.a_element_field = a_elem->data();
        plan.a_element_field_len = a_elem->size();
    }
    plan.use_consistent_mass = 0u;
    plan.eager_initial_effective_field = 1u;
    plan.gpu_device_index = use_gpu ? 0 : -1;
    plan.mfem_device_string = use_gpu ? "cuda" : "cpu";
    plan.gpu_demag_mode = use_gpu ? gpu_demag_mode : FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED;

    fullmag_fem_plan_desc_v2 plan_v2{};
    plan_v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    plan_v2.struct_size = sizeof(fullmag_fem_plan_desc_v2);
    plan_v2.base = plan;

    fullmag_fem_plan_desc_v3 plan_v3{};
    plan_v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    plan_v3.struct_size = sizeof(fullmag_fem_plan_desc_v3);
    plan_v3.base = plan_v2;
    plan_v3.mixed_body_certificate_v2 = cert_v2;

    fullmag_fem_plan_desc_v4 plan_v4{};
    plan_v4.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    plan_v4.struct_size = sizeof(fullmag_fem_plan_desc_v4);
    plan_v4.base = plan_v3;
    plan_v4.poisson_boundary_marker = f.outer_marker;

    fullmag_fem_plan_desc_v5 plan_v5{};
    plan_v5.abi_version = FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION;
    plan_v5.struct_size = sizeof(fullmag_fem_plan_desc_v5);
    plan_v5.gpu_demag_solver_strategy =
        use_gpu ? gpu_strategy : FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO;
    plan_v5.base = plan_v4;

    const auto &ties = tie_pairs_override != nullptr ? *tie_pairs_override : f.tie_pairs;
    return fullmag_fem_backend_create_v6_with_mtj_ties_v1(
        &plan_v5,
        nullptr,
        nullptr,
        0u,
        ties.empty() ? nullptr : ties.data(),
        static_cast<uint64_t>(ties.size() / 2u));
}

void test_conformal_vs_split_tie_isomorphism()
{
    const auto conf = SplitAirboxFixture::build(false);
    const auto split = SplitAirboxFixture::build(true);

    const double mz = std::sqrt(0.75);
    const size_t conf_nodes = conf.nodes_xyz.size() / 3u;
    const size_t split_nodes = split.nodes_xyz.size() / 3u;
    std::vector<double> m_conf(conf_nodes * 3u);
    std::vector<double> m_split(split_nodes * 3u);
    for (size_t i = 0u; i < conf_nodes; ++i) {
        m_conf[3u * i + 0u] = 0.3;
        m_conf[3u * i + 1u] = -0.4;
        m_conf[3u * i + 2u] = mz;
    }
    for (size_t i = 0u; i < split_nodes; ++i) {
        m_split[3u * i + 0u] = 0.3;
        m_split[3u * i + 1u] = -0.4;
        m_split[3u * i + 2u] = mz;
    }

    // Conformal cert v2 (requires split? wait: conformal has shared nodes between bodies 1 & 2,
    // so use single magnetic marker 1 on both RL and FL in conformal mesh OR elementwise uniform Ms)
    SplitAirboxFixture conf_single_marker = conf;
    for (uint32_t &mk : conf_single_marker.cell_markers) {
        if (mk == 2u) {
            mk = 1u;
        }
    }
    SplitCertV2Buffers split_cert(split);

    for (fullmag_fem_demag_realization real :
         {FULLMAG_FEM_DEMAG_AIRBOX_ROBIN, FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET}) {
        BackendHolder be_c{create_demag_backend(conf_single_marker, m_conf, real, nullptr, nullptr, nullptr)};
        if (be_c.ptr == nullptr) {
            std::fprintf(stderr, "Conformal create failed: %s\n", fullmag_fem_backend_last_error(nullptr));
        }
        check(be_c.ptr != nullptr, "conformal airbox demag backend must create");

        BackendHolder be_s{create_demag_backend(split, m_split, real, &split_cert.cert, nullptr, nullptr)};
        if (be_s.ptr == nullptr) {
            std::fprintf(stderr, "Split tie create failed: %s\n", fullmag_fem_backend_last_error(nullptr));
        }
        check(be_s.ptr != nullptr, "split-interface tied airbox demag backend must create");

        fullmag_fem_step_stats stats_c{};
        fullmag_fem_step_stats stats_s{};
        check(fullmag_fem_backend_snapshot_stats(be_c.ptr, &stats_c) == FULLMAG_FEM_OK, "snapshot conf");
        check(fullmag_fem_backend_snapshot_stats(be_s.ptr, &stats_s) == FULLMAG_FEM_OK, "snapshot split");

        const double e_diff = std::abs(stats_s.demag_energy_joules - stats_c.demag_energy_joules);
        const double e_scale = std::max(1.0e-30, std::abs(stats_c.demag_energy_joules));
        check(e_diff / e_scale < 1.0e-10, "demag energy mismatch between conformal and split tie");

        std::vector<double> phi_c(conf_nodes);
        std::vector<double> phi_s(split_nodes);
        check(
            fullmag_fem_backend_copy_field_f64(
                be_c.ptr, FULLMAG_FEM_OBSERVABLE_DEMAG_PHI, phi_c.data(), phi_c.size()) == FULLMAG_FEM_OK,
            "copy demag_phi conf");
        check(
            fullmag_fem_backend_copy_field_f64(
                be_s.ptr, FULLMAG_FEM_OBSERVABLE_DEMAG_PHI, phi_s.data(), phi_s.size()) == FULLMAG_FEM_OK,
            "copy demag_phi split");
        double phi_scale = 1.0e-12;
        for (double v : phi_c) {
            phi_scale = std::max(phi_scale, std::abs(v));
        }
        const double phi_tol = 1.0e-10 * phi_scale;
        for (size_t i = 0u; i < 4u; ++i) {
            check(
                std::abs(phi_s[split.rl_nodes[i]] - phi_c[conf.rl_nodes[i]]) <= phi_tol,
                "split RL outer-face scalar potential must match conformal");
            check(
                std::abs(phi_s[split.fl_nodes[4u + i]] - phi_c[conf.fl_nodes[4u + i]]) <= phi_tol,
                "split FL outer-face scalar potential must match conformal");
            const double phi_ref = phi_c[conf.rl_nodes[4u + i]];
            check(
                std::abs(phi_s[split.rl_nodes[4u + i]] - phi_ref) <= phi_tol &&
                    std::abs(phi_s[split.fl_nodes[i]] - phi_ref) <= phi_tol,
                "split midplane tied scalar potential must match conformal");
        }

        std::vector<double> h_c(conf_nodes * 3u);
        std::vector<double> h_s(split_nodes * 3u);
        check(
            fullmag_fem_backend_copy_linearization_field_f64(
                be_c.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_c.data(), h_c.size()) == FULLMAG_FEM_OK,
            "copy h_demag conf");
        check(
            fullmag_fem_backend_copy_linearization_field_f64(
                be_s.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_s.data(), h_s.size()) == FULLMAG_FEM_OK,
            "copy h_demag split");

        const double h_tol = 1.0e-10 * std::max(1.0, stats_c.max_demag_field_amplitude);
        // Non-split outer-face nodes (rl_nodes[0..3], fl_nodes[4..7]) match pointwise;
        // split midplane pairs satisfy 0.5 * (H_split[s_u] + H_split[s_v]) == H_conf[c_idx].
        for (size_t i = 0u; i < 4u; ++i) {
            const uint32_t c_bot = conf.rl_nodes[i];
            const uint32_t s_bot = split.rl_nodes[i];
            const uint32_t c_top = conf.fl_nodes[4u + i];
            const uint32_t s_top = split.fl_nodes[4u + i];
            const uint32_t c_mid = conf.rl_nodes[4u + i];
            const uint32_t s_u = split.rl_nodes[4u + i];
            const uint32_t s_v = split.fl_nodes[i];
            for (size_t c = 0u; c < 3u; ++c) {
                check(
                    std::abs(h_s[3u * s_bot + c] - h_c[3u * c_bot + c]) <= h_tol,
                    "split RL outer-face H_demag must match conformal H_demag to <1e-10");
                check(
                    std::abs(h_s[3u * s_top + c] - h_c[3u * c_top + c]) <= h_tol,
                    "split FL outer-face H_demag must match conformal H_demag to <1e-10");
                const double h_mid_avg = 0.5 * (h_s[3u * s_u + c] + h_s[3u * s_v + c]);
                check(
                    std::abs(h_mid_avg - h_c[3u * c_mid + c]) <= h_tol,
                    "split midplane H_demag mass-weighted average must match conformal H_demag to <1e-10");
            }
        }
        std::printf(
            "[split_demag_contract] isomorphism (real=%u): E_conf=%.15e E_split=%.15e rel_diff=%.3e\n",
            static_cast<unsigned int>(real),
            stats_c.demag_energy_joules,
            stats_s.demag_energy_joules,
            e_diff / e_scale);
    }
}

void test_discontinuity_and_variational_fd()
{
    const auto split = SplitAirboxFixture::build(true);
    const size_t n_nodes = split.nodes_xyz.size() / 3u;
    const size_t n_elems = split.cell_markers.size();

    // Distinct DG0 Ms: RL = 1.2e6 A/m (+z), FL = 0.8e6 A/m (-z) -> head-to-head jump!
    std::vector<double> ms_elem(n_elems, 0.0);
    std::vector<double> a_elem(n_elems, 0.0);
    for (size_t e = 0u; e < n_elems; ++e) {
        if (split.cell_markers[e] == 1u) {
            ms_elem[e] = 1.2e6;
            a_elem[e] = 1.5e-11;
        } else if (split.cell_markers[e] == 2u) {
            ms_elem[e] = 0.8e6;
            a_elem[e] = 1.0e-11;
        }
    }

    auto set_state = [&](std::vector<double> &m_xyz, double eps, const std::vector<double> *dm) {
        for (size_t i = 0u; i < n_nodes; ++i) {
            double mx = 0.15;
            double my = -0.10;
            double mz = std::sqrt(1.0 - mx * mx - my * my);
            // RL (+z), FL (-z)
            const bool is_fl =
                std::find(split.fl_nodes.begin(), split.fl_nodes.end(), static_cast<uint32_t>(i)) !=
                split.fl_nodes.end();
            if (is_fl) {
                mz = -mz;
            }
            if (dm != nullptr) {
                mx += eps * (*dm)[3u * i + 0u];
                my += eps * (*dm)[3u * i + 1u];
                mz += eps * (*dm)[3u * i + 2u];
            }
            const double inv_n = 1.0 / std::sqrt(mx * mx + my * my + mz * mz);
            m_xyz[3u * i + 0u] = mx * inv_n;
            m_xyz[3u * i + 1u] = my * inv_n;
            m_xyz[3u * i + 2u] = mz * inv_n;
        }
    };

    std::vector<double> m0(n_nodes * 3u);
    set_state(m0, 0.0, nullptr);

    SplitCertV2Buffers split_cert(split);
    BackendHolder be{create_demag_backend(
        split,
        m0,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        &a_elem)};
    check(be.ptr != nullptr, "DG0 head-to-head split demag backend must create");

    std::vector<double> h_demag(n_nodes * 3u);
    check(
        fullmag_fem_backend_copy_linearization_field_f64(
            be.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_demag.data(), h_demag.size()) == FULLMAG_FEM_OK,
        "copy H_demag");

    // Verify sharp jump across split faces: RL (+z) sees negative H_demag,z, FL (-z) sees positive H_demag,z!
    for (size_t k = 0u; k < 4u; ++k) {
        const double hz_rl = h_demag[3u * split.rl_nodes[4u + k] + 2u];
        const double hz_fl = h_demag[3u * split.fl_nodes[k] + 2u];
        check(hz_rl < -1.0e5 && hz_fl > 1.0e5, "head-to-head M_z must yield sharp opposite-sign H_demag,z across split interface");
    }

    // Check variational FD: (E(+eps) - E(-eps))/(2*eps) == -mu0 * sum W_i * H_demag,i . dm_i
    std::vector<double> w_i;
    std::string err;
    check(fullmag::fem::compute_ms_weighted_nodal_mass(be.ptr->context, w_i, err), err.c_str());

    std::vector<double> dm(n_nodes * 3u, 0.0);
    for (size_t i = 0u; i < n_nodes; ++i) {
        const double mx = m0[3u * i + 0u];
        const double my = m0[3u * i + 1u];
        const double mz = m0[3u * i + 2u];
        // Build clean vector orthogonal to m0[i]
        double vx = 0.25 * std::cos(static_cast<double>(i) * 1.7 + 0.3);
        double vy = -0.35 * std::sin(static_cast<double>(i) * 2.1 + 0.5);
        double vz = 0.15 * std::cos(static_cast<double>(i) * 0.9 - 0.2);
        const double proj = vx * mx + vy * my + vz * mz;
        dm[3u * i + 0u] = vx - proj * mx;
        dm[3u * i + 1u] = vy - proj * my;
        dm[3u * i + 2u] = vz - proj * mz;
    }

    double analytic_dE = 0.0;
    for (size_t i = 0u; i < n_nodes; ++i) {
        if (!be.ptr->context.mesh.magnetic_node_mask.empty() &&
            be.ptr->context.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const double dot_h =
            h_demag[3u * i + 0u] * dm[3u * i + 0u] +
            h_demag[3u * i + 1u] * dm[3u * i + 1u] +
            h_demag[3u * i + 2u] * dm[3u * i + 2u];
        analytic_dE += -kMu0 * w_i[i] * dot_h;
    }

    // Balance O(eps^2) truncation error against float64 cancellation in E(+eps) - E(-eps).
    const double eps = 2.0e-5;
    std::vector<double> m_plus(n_nodes * 3u);
    std::vector<double> m_minus(n_nodes * 3u);
    set_state(m_plus, +eps, &dm);
    set_state(m_minus, -eps, &dm);

    BackendHolder be_p{create_demag_backend(
        split, m_plus, FULLMAG_FEM_DEMAG_AIRBOX_ROBIN, &split_cert.cert, &ms_elem, &a_elem)};
    BackendHolder be_m{create_demag_backend(
        split, m_minus, FULLMAG_FEM_DEMAG_AIRBOX_ROBIN, &split_cert.cert, &ms_elem, &a_elem)};
    fullmag_fem_step_stats sp{}, sm{};
    check(fullmag_fem_backend_snapshot_stats(be_p.ptr, &sp) == FULLMAG_FEM_OK, "snapshot +eps");
    check(fullmag_fem_backend_snapshot_stats(be_m.ptr, &sm) == FULLMAG_FEM_OK, "snapshot -eps");

    const double fd_dE = (sp.demag_energy_joules - sm.demag_energy_joules) / (2.0 * eps);
    const double rel_err = std::abs(fd_dE - analytic_dE) / std::max(1.0e-30, std::abs(analytic_dE));
    std::printf(
        "[split_demag_contract] variational FD: analytic=%.12e fd=%.12e rel_err=%.3e\n",
        analytic_dE,
        fd_dE,
        rel_err);
    check(rel_err < 1.0e-7, "variational FD identity |fd - analytic| / |analytic| < 1e-7 failed");
}

void test_fail_closed_guards()
{
    const auto split = SplitAirboxFixture::build(true);
    const size_t n_nodes = split.nodes_xyz.size() / 3u;
    std::vector<double> m0(n_nodes * 3u, 0.0);
    for (size_t i = 0u; i < n_nodes; ++i) {
        m0[3u * i + 2u] = 1.0;
    }
    SplitCertV2Buffers split_cert(split);

    // 1. Missing tie pairs on split demag must fail closed.
    std::vector<uint32_t> empty_ties;
    BackendHolder no_ties{create_demag_backend(
        split, m0, FULLMAG_FEM_DEMAG_AIRBOX_ROBIN, &split_cert.cert, nullptr, nullptr, &empty_ties)};
    check(no_ties.ptr == nullptr, "split demag without tie pairs must fail closed");

    // 2. Fredkin-Koehler with split ties must fail closed.
    BackendHolder fk_ties{create_demag_backend(
        split, m0, FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER, &split_cert.cert, nullptr, nullptr)};
    check(fk_ties.ptr == nullptr, "Fredkin-Koehler with split ties must fail closed");

    // 3. Non-coincident tie pair must fail closed.
    std::vector<uint32_t> bad_ties = split.tie_pairs;
    bad_ties[1] = split.fl_nodes[4]; // top of FL instead of coincident bottom of FL
    BackendHolder non_coinc{create_demag_backend(
        split, m0, FULLMAG_FEM_DEMAG_AIRBOX_ROBIN, &split_cert.cert, nullptr, nullptr, &bad_ties)};
    check(non_coinc.ptr == nullptr, "non-coincident tie pair must fail closed");

    // 4. Certificate v3 tie mismatch check in mtj_configure_interfaces_v1.
    BackendHolder valid_be{create_demag_backend(
        split, m0, FULLMAG_FEM_DEMAG_AIRBOX_ROBIN, &split_cert.cert, nullptr, nullptr)};
    check(valid_be.ptr != nullptr, "valid split demag backend must create for v3 guard check");

    const uint32_t wrong_ties[2] = {split.rl_nodes[4], split.fl_nodes[5]};
    const uint32_t sep_a[1] = {0u};
    const uint32_t sep_b[1] = {1u};
    const double sep_gap[1] = {0.0};
    const uint32_t sep_state[1] = {FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE};
    const uint32_t sep_iface[1] = {0u};
    const uint32_t body_markers[2] = {1u, 2u};
    const uint64_t body_offsets[3] = {0u, 8u, 16u};
    fullmag_fem_mixed_body_certificate_v3 bad_v3{};
    bad_v3.prefix.abi_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_ABI_VERSION;
    bad_v3.prefix.struct_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_STRUCT_VERSION;
    bad_v3.prefix.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mixed_body_certificate_v3));
    bad_v3.body_count = 2u;
    bad_v3.body_markers = body_markers;
    bad_v3.body_node_offsets = body_offsets;
    bad_v3.body_node_offsets_len = 3u;
    bad_v3.body_node_indices = split_cert.body_node_indices.data();
    bad_v3.body_node_index_count = split_cert.body_node_indices.size();
    bad_v3.pair_count = 1u;
    bad_v3.pair_body_a = sep_a;
    bad_v3.pair_body_b = sep_b;
    bad_v3.pair_min_gap_m = sep_gap;
    bad_v3.pair_contact_state = sep_state;
    bad_v3.pair_interface_index = sep_iface;
    bad_v3.tie_pairs = wrong_ties;
    bad_v3.tie_pair_count = 1u;
    bad_v3.tie_pairs_len = 2u;
    // Wait: full v3 also needs basic fields/digests; call validate_split_interface indirectly
    // and ensure configure_interfaces fails cleanly.
    fullmag_fem_mtj_interfaces_config_v1 cfg{};
    init_mtj_prefix(cfg);
    cfg.mixed_certificate_v3 = &bad_v3;
    check(
        fullmag_fem_mtj_configure_interfaces_v1(valid_be.ptr, &cfg) != FULLMAG_FEM_OK,
        "mismatched v3 certificate must fail closed");
    std::printf("[split_demag_contract] fail-closed guards: OK\n");
}

void check_gpu_created(fullmag_fem_backend *be, const char *msg)
{
    if (be == nullptr) {
        const char *err = fullmag_fem_backend_last_error(nullptr);
        std::fprintf(
            stderr,
            "FAIL: %s (last_error=%s)\n",
            msg,
            err != nullptr ? err : "<null>");
        std::exit(1);
    }
}

void enforce_strict_gpu(fullmag_fem_backend *be, const char *msg)
{
    check(
        fullmag_fem_backend_set_gpu_execution_request_v1(
            be, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
        msg);
}

bool write_all(int fd, const void *buf, size_t len)
{
    const auto *ptr = static_cast<const unsigned char *>(buf);
    size_t written = 0u;
    while (written < len) {
        const ssize_t rc = write(fd, ptr + written, len - written);
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        written += static_cast<size_t>(rc);
    }
    return true;
}

bool read_all(int fd, void *buf, size_t len)
{
    auto *ptr = static_cast<unsigned char *>(buf);
    size_t offset = 0u;
    while (offset < len) {
        const ssize_t rc = read(fd, ptr + offset, len - offset);
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        if (rc == 0) {
            return false;
        }
        offset += static_cast<size_t>(rc);
    }
    return true;
}

bool require_cuda_for_split_demag_test()
{
    const char *req_env = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
    const bool required = (req_env != nullptr && std::strcmp(req_env, "1") == 0);
#if FULLMAG_HAS_CUDA_RUNTIME
    int count = 0;
    const cudaError_t count_err = cudaGetDeviceCount(&count);
    if (count_err != cudaSuccess || count <= 0) {
        const char *err_str =
            count_err != cudaSuccess ? cudaGetErrorString(count_err) : "no CUDA device found";
        if (required) {
            std::fprintf(stderr, "FAIL: CUDA required but unavailable: %s\n", err_str);
            std::exit(1);
        }
        std::printf("[split_demag_contract] CUDA test SKIPPED: %s\n", err_str);
        return false;
    }
    const cudaError_t set_err = cudaSetDevice(0);
    if (set_err != cudaSuccess) {
        if (required) {
            std::fprintf(
                stderr, "FAIL: cudaSetDevice(0) failed: %s\n", cudaGetErrorString(set_err));
            std::exit(1);
        }
        std::printf(
            "[split_demag_contract] CUDA test SKIPPED: %s\n", cudaGetErrorString(set_err));
        return false;
    }
    return true;
#else
    if (required) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 but built without CUDA runtime");
    }
    std::printf("[split_demag_contract] CUDA test SKIPPED: built without CUDA runtime\n");
    return false;
#endif
}

std::vector<double> build_continuous_test_m(const SplitAirboxFixture &f)
{
    const size_t n_nodes = f.nodes_xyz.size() / 3u;
    std::vector<double> m(n_nodes * 3u, 0.0);
    for (size_t i = 0u; i < n_nodes; ++i) {
        const double x = f.nodes_xyz[3u * i + 0u] / f.a;
        const double y = f.nodes_xyz[3u * i + 1u] / f.a;
        const double z = f.nodes_xyz[3u * i + 2u] / f.h;
        double mx = 0.25 + 0.12 * x - 0.08 * y;
        double my = -0.18 + 0.10 * y + 0.05 * z;
        double mz = 0.85 + 0.06 * z - 0.04 * x;
        const double inv = 1.0 / std::sqrt(mx * mx + my * my + mz * mz);
        m[3u * i + 0u] = mx * inv;
        m[3u * i + 1u] = my * inv;
        m[3u * i + 2u] = mz * inv;
    }
    return m;
}

double max_abs_scale(const double *v, size_t n)
{
    double m = 0.0;
    for (size_t i = 0u; i < n; ++i) {
        m = std::max(m, std::abs(v[i]));
    }
    return std::max(1.0e-30, m);
}

double max_abs_scale(const std::vector<double> &v)
{
    return max_abs_scale(v.data(), v.size());
}

constexpr double kDg0MsRl = 0.8e6;
constexpr double kDg0MsFl = 1.4e6;
constexpr size_t kSplitNodeCount = 44u;

std::vector<double> build_dg0_ms_elem(const SplitAirboxFixture &split)
{
    std::vector<double> ms_elem(split.cell_markers.size(), 0.0);
    for (size_t e = 0u; e < split.cell_markers.size(); ++e) {
        if (split.cell_markers[e] == 1u) {
            ms_elem[e] = kDg0MsRl;
        } else if (split.cell_markers[e] == 2u) {
            ms_elem[e] = kDg0MsFl;
        }
    }
    return ms_elem;
}

std::vector<double> build_opposite_dg0_test_m(const SplitAirboxFixture &split)
{
    const size_t split_nodes = split.nodes_xyz.size() / 3u;
    std::vector<double> m_opp(split_nodes * 3u, 0.0);
    for (size_t i = 0u; i < split_nodes; ++i) {
        m_opp[3u * i + 2u] = 1.0;
    }
    const auto set_tilted = [&](uint32_t node, double mx, double my, double mz) {
        const double inv = 1.0 / std::sqrt(mx * mx + my * my + mz * mz);
        m_opp[3u * node + 0u] = mx * inv;
        m_opp[3u * node + 1u] = my * inv;
        m_opp[3u * node + 2u] = mz * inv;
    };
    for (const uint32_t node : split.rl_nodes) {
        set_tilted(node, 0.15, -0.10, 0.98);
    }
    for (const uint32_t node : split.fl_nodes) {
        set_tilted(node, -0.22, 0.18, -0.95);
    }
    return m_opp;
}

struct SplitCpuParityRef {
    double dg0_demag_energy_joules = 0.0;
    double dg0_phi[kSplitNodeCount]{};
    double dg0_h_demag[kSplitNodeCount * 3u]{};
    double rk4_m_end[kSplitNodeCount * 3u]{};
};

SplitCpuParityRef run_cpu_tests_and_collect_parity_ref()
{
    test_conformal_vs_split_tie_isomorphism();
    test_discontinuity_and_variational_fd();
    test_fail_closed_guards();

    const auto split = SplitAirboxFixture::build(true);
    const size_t split_nodes = split.nodes_xyz.size() / 3u;
    check(split_nodes == kSplitNodeCount, "unexpected split node count");
    const SplitCertV2Buffers split_cert(split);
    const auto ms_elem = build_dg0_ms_elem(split);
    const auto m_opp = build_opposite_dg0_test_m(split);

    SplitCpuParityRef ref{};
    BackendHolder cpu_dg0{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        false)};
    check_gpu_created(cpu_dg0.ptr, "CPU DG0 split backend creation failed");

    fullmag_fem_step_stats cpu_stats{};
    check(
        fullmag_fem_backend_snapshot_stats(cpu_dg0.ptr, &cpu_stats) == FULLMAG_FEM_OK,
        "CPU DG0 snapshot_stats failed");
    ref.dg0_demag_energy_joules = cpu_stats.demag_energy_joules;
    check(
        fullmag_fem_backend_copy_field_f64(
            cpu_dg0.ptr, FULLMAG_FEM_OBSERVABLE_DEMAG_PHI, ref.dg0_phi, kSplitNodeCount) ==
            FULLMAG_FEM_OK,
        "CPU DG0 copy phi failed");
    check(
        fullmag_fem_backend_copy_linearization_field_f64(
            cpu_dg0.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, ref.dg0_h_demag, kSplitNodeCount * 3u) ==
            FULLMAG_FEM_OK,
        "CPU DG0 copy H_demag failed");

    BackendHolder cpu_rk{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        false)};
    check_gpu_created(cpu_rk.ptr, "CPU RK4 split backend creation failed");
    for (int step = 0; step < 5; ++step) {
        fullmag_fem_step_stats st_cpu{};
        check(
            fullmag_fem_backend_step(cpu_rk.ptr, 1.0e-13, &st_cpu) == FULLMAG_FEM_OK,
            "CPU RK4 step failed");
    }
    check(
        fullmag_fem_backend_copy_field_f64(
            cpu_rk.ptr, FULLMAG_FEM_OBSERVABLE_M, ref.rk4_m_end, kSplitNodeCount * 3u) ==
            FULLMAG_FEM_OK,
        "CPU RK4 copy m failed");
    return ref;
}

void test_gpu_split_tie_demag_parity_and_rk4(const SplitCpuParityRef &cpu_ref)
{
    if (!require_cuda_for_split_demag_test()) {
        return;
    }

    auto conf = SplitAirboxFixture::build(false);
    for (uint32_t &mk : conf.cell_markers) {
        if (mk == 2u) {
            mk = 1u;
        }
    }
    const auto split = SplitAirboxFixture::build(true);
    const SplitCertV2Buffers split_cert(split);

    const size_t conf_nodes = conf.nodes_xyz.size() / 3u;
    const size_t split_nodes = split.nodes_xyz.size() / 3u;
    check(split_nodes == kSplitNodeCount, "unexpected split node count");
    const auto m_conf = build_continuous_test_m(conf);
    const auto m_split = build_continuous_test_m(split);

    // (a) GPU conformal vs split isomorphism across CUDSS + CG_AMG and ROBIN + DIRICHLET.
    const fullmag_fem_demag_realization realizations[2] = {
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET,
    };
    const fullmag_fem_gpu_demag_solver_strategy_v1 strategies[2] = {
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG,
    };
    for (const auto real : realizations) {
        for (const auto strat : strategies) {
            BackendHolder be_conf{create_demag_backend(
                conf,
                m_conf,
                real,
                nullptr,
                nullptr,
                nullptr,
                nullptr,
                true,
                FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
                strat)};
            check_gpu_created(be_conf.ptr, "GPU conformal backend creation failed");
            enforce_strict_gpu(be_conf.ptr, "GPU conformal strict device request failed");

            BackendHolder be_split{create_demag_backend(
                split,
                m_split,
                real,
                &split_cert.cert,
                nullptr,
                nullptr,
                nullptr,
                true,
                FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
                strat)};
            check_gpu_created(be_split.ptr, "GPU split-tie backend creation failed");
            enforce_strict_gpu(be_split.ptr, "GPU split-tie strict device request failed");

            fullmag_fem_step_stats s_conf{};
            fullmag_fem_step_stats s_split{};
            check(
                fullmag_fem_backend_snapshot_stats(be_conf.ptr, &s_conf) == FULLMAG_FEM_OK,
                "GPU conformal snapshot_stats failed");
            check(
                fullmag_fem_backend_snapshot_stats(be_split.ptr, &s_split) == FULLMAG_FEM_OK,
                "GPU split snapshot_stats failed");
            const double rel_e = std::abs(s_split.demag_energy_joules - s_conf.demag_energy_joules) /
                std::max(1.0e-30, std::abs(s_conf.demag_energy_joules));
            check(rel_e < 1.0e-10, "GPU conformal vs split demag energy mismatch >= 1e-10");

            std::vector<double> phi_conf(conf_nodes, 0.0);
            std::vector<double> phi_split(split_nodes, 0.0);
            check(
                fullmag_fem_backend_copy_field_f64(
                    be_conf.ptr, FULLMAG_FEM_OBSERVABLE_DEMAG_PHI, phi_conf.data(), phi_conf.size()) ==
                    FULLMAG_FEM_OK,
                "GPU conformal copy phi failed");
            check(
                fullmag_fem_backend_copy_field_f64(
                    be_split.ptr, FULLMAG_FEM_OBSERVABLE_DEMAG_PHI, phi_split.data(), phi_split.size()) ==
                    FULLMAG_FEM_OK,
                "GPU split copy phi failed");

            const double phi_scale = max_abs_scale(phi_conf);
            double max_phi_rel = 0.0;
            for (size_t i = 0u; i < conf_nodes; ++i) {
                const size_t split_i = i < 20u ? i : (i + 4u);
                const double rel = std::abs(phi_split[split_i] - phi_conf[i]) / phi_scale;
                max_phi_rel = std::max(max_phi_rel, rel);
            }
            for (size_t k = 0u; k < conf.fl_nodes.size(); ++k) {
                const double rel =
                    std::abs(phi_split[split.fl_nodes[k]] - phi_conf[conf.fl_nodes[k]]) / phi_scale;
                max_phi_rel = std::max(max_phi_rel, rel);
            }
            check(max_phi_rel < 1.0e-10, "GPU conformal vs split phi mismatch >= 1e-10");

            std::vector<double> h_conf(conf_nodes * 3u, 0.0);
            std::vector<double> h_split(split_nodes * 3u, 0.0);
            check(
                fullmag_fem_backend_copy_linearization_field_f64(
                    be_conf.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_conf.data(), h_conf.size()) ==
                    FULLMAG_FEM_OK,
                "GPU conformal copy H_demag failed");
            check(
                fullmag_fem_backend_copy_linearization_field_f64(
                    be_split.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_split.data(), h_split.size()) ==
                    FULLMAG_FEM_OK,
                "GPU split copy H_demag failed");
            const double h_scale = max_abs_scale(h_conf);
            double max_h_rel = 0.0;
            // Non-midplane corners (z=0 and z=2h) touch only one magnetic slab: H_demag matches directly.
            for (size_t k = 0u; k < 4u; ++k) {
                for (int c = 0; c < 3; ++c) {
                    const double rel_bot = std::abs(
                                               h_split[split.rl_nodes[k] * 3u + c] -
                                               h_conf[conf.rl_nodes[k] * 3u + c]) /
                        h_scale;
                    const double rel_top = std::abs(
                                               h_split[split.fl_nodes[4u + k] * 3u + c] -
                                               h_conf[conf.fl_nodes[4u + k] * 3u + c]) /
                        h_scale;
                    max_h_rel = std::max(max_h_rel, std::max(rel_bot, rel_top));
                }
            }
            // At the shared conformal midplane z=h (uniform slab thickness h and uniform Ms),
            // conformal lumped recovery equals the equal-weight average of the RL-side and FL-side recoveries.
            for (size_t k = 0u; k < 4u; ++k) {
                for (int c = 0; c < 3; ++c) {
                    const double h_mid_avg = 0.5 *
                        (h_split[split.rl_nodes[4u + k] * 3u + c] +
                         h_split[split.fl_nodes[k] * 3u + c]);
                    const double rel_mid =
                        std::abs(h_mid_avg - h_conf[conf.fl_nodes[k] * 3u + c]) / h_scale;
                    max_h_rel = std::max(max_h_rel, rel_mid);
                }
            }
            check(max_h_rel < 1.0e-10, "GPU conformal vs split H_demag mismatch >= 1e-10");
            std::printf(
                "[split_demag_contract] GPU isomorphism real=%d strat=%d: dE=%.2e dPhi=%.2e dH=%.2e\n",
                static_cast<int>(real),
                static_cast<int>(strat),
                rel_e,
                max_phi_rel,
                max_h_rel);
        }
    }

    // (b) Head-to-head DG0 Ms CPU split vs GPU split + opposite-sign interface jump.
    const double ms_rl = kDg0MsRl;
    const double ms_fl = kDg0MsFl;
    const auto ms_elem = build_dg0_ms_elem(split);
    const auto m_opp = build_opposite_dg0_test_m(split);

    for (const auto strat : strategies) {
        BackendHolder gpu_dg0{create_demag_backend(
            split,
            m_opp,
            FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
            &split_cert.cert,
            &ms_elem,
            nullptr,
            nullptr,
            true,
            FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
            strat)};
        check_gpu_created(gpu_dg0.ptr, "GPU DG0 split backend creation failed");
        enforce_strict_gpu(gpu_dg0.ptr, "GPU DG0 strict device request failed");

        fullmag_fem_step_stats gpu_stats{};
        check(
            fullmag_fem_backend_snapshot_stats(gpu_dg0.ptr, &gpu_stats) == FULLMAG_FEM_OK,
            "GPU DG0 snapshot_stats failed");
        const double rel_e =
            std::abs(gpu_stats.demag_energy_joules - cpu_ref.dg0_demag_energy_joules) /
            std::max(1.0e-30, std::abs(cpu_ref.dg0_demag_energy_joules));
        check(rel_e < 1.0e-10, "DG0 CPU vs GPU demag energy mismatch >= 1e-10");

        std::vector<double> gpu_phi(split_nodes, 0.0);
        std::vector<double> gpu_h(split_nodes * 3u, 0.0);
        check(
            fullmag_fem_backend_copy_field_f64(
                gpu_dg0.ptr, FULLMAG_FEM_OBSERVABLE_DEMAG_PHI, gpu_phi.data(), gpu_phi.size()) ==
                FULLMAG_FEM_OK,
            "GPU DG0 copy phi failed");
        check(
            fullmag_fem_backend_copy_linearization_field_f64(
                gpu_dg0.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, gpu_h.data(), gpu_h.size()) ==
                FULLMAG_FEM_OK,
            "GPU DG0 copy H_demag failed");

        const double phi_scale = max_abs_scale(cpu_ref.dg0_phi, split_nodes);
        double max_phi_rel = 0.0;
        for (size_t i = 0u; i < split_nodes; ++i) {
            max_phi_rel =
                std::max(max_phi_rel, std::abs(gpu_phi[i] - cpu_ref.dg0_phi[i]) / phi_scale);
        }
        check(max_phi_rel < 1.0e-10, "DG0 CPU vs GPU phi mismatch >= 1e-10");

        const double h_scale = max_abs_scale(cpu_ref.dg0_h_demag, split_nodes * 3u);
        double max_h_rel = 0.0;
        for (size_t i = 0u; i < split_nodes * 3u; ++i) {
            max_h_rel =
                std::max(max_h_rel, std::abs(gpu_h[i] - cpu_ref.dg0_h_demag[i]) / h_scale);
        }
        check(max_h_rel < 1.0e-10, "DG0 CPU vs GPU H_demag mismatch >= 1e-10");

        // Verify scalar-potential tie continuity and opposite-sign normal H_demag jump across z=h.
        for (size_t p = 0u; p < split.tie_pairs.size(); p += 2u) {
            const uint32_t u = split.tie_pairs[p];
            const uint32_t v = split.tie_pairs[p + 1u];
            check(
                std::abs(gpu_phi[u] - gpu_phi[v]) / phi_scale < 1.0e-12,
                "GPU tied nodes must have identical scalar potential");
            const double hz_minus = gpu_h[u * 3u + 2u];
            const double hz_plus = gpu_h[v * 3u + 2u];
            const double mz_minus = ms_rl * m_opp[u * 3u + 2u];
            const double mz_plus = ms_fl * m_opp[v * 3u + 2u];
            check(
                (hz_plus - hz_minus) * (mz_plus - mz_minus) < 0.0 &&
                    std::abs(hz_plus - hz_minus) > 1.0e4,
                "GPU split interface must exhibit opposite-sign normal H_demag jump");
        }
        std::printf(
            "[split_demag_contract] GPU DG0 parity strat=%d: dE=%.2e dPhi=%.2e dH=%.2e\n",
            static_cast<int>(strat),
            rel_e,
            max_phi_rel,
            max_h_rel);
    }

    // (c) GPU variational finite-difference identity on FL node belonging to a single prism.
    const uint32_t fd_node = split.fl_nodes[1]; // (a, 0, h): bottom corner of FL prism 0 only
    // Choose a tangent perturbation orthogonal to m_opp[fd_node] so unit normalization has 0 first-order drift.
    const double mx0 = m_opp[fd_node * 3u + 0u];
    const double my0 = m_opp[fd_node * 3u + 1u];
    const double mz0 = m_opp[fd_node * 3u + 2u];
    double dvec[3] = {my0, -mx0, 0.0};
    const double dnorm = std::sqrt(dvec[0] * dvec[0] + dvec[1] * dvec[1] + dvec[2] * dvec[2]);
    check(dnorm > 1.0e-6, "tangent perturbation norm must be nontrivial");
    dvec[0] /= dnorm;
    dvec[1] /= dnorm;
    dvec[2] /= dnorm;

    BackendHolder gpu_fd_base{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS)};
    check_gpu_created(gpu_fd_base.ptr, "GPU FD base backend creation failed");
    enforce_strict_gpu(gpu_fd_base.ptr, "GPU FD base strict device request failed");
    fullmag_fem_step_stats fd_base_stats{};
    check(
        fullmag_fem_backend_snapshot_stats(gpu_fd_base.ptr, &fd_base_stats) == FULLMAG_FEM_OK,
        "GPU FD base snapshot_stats failed");
    std::vector<double> gpu_fd_h(split_nodes * 3u, 0.0);
    check(
        fullmag_fem_backend_copy_linearization_field_f64(
            gpu_fd_base.ptr, FULLMAG_FEM_OBSERVABLE_H_DEMAG, gpu_fd_h.data(), gpu_fd_h.size()) ==
            FULLMAG_FEM_OK,
        "GPU FD copy H_demag failed");
    const double prism_vol = 0.5 * split.a * split.a * split.h;
    const double w_node = ms_fl * (prism_vol / 6.0);
    const double h_dot_delta = gpu_fd_h[fd_node * 3u + 0u] * dvec[0] +
        gpu_fd_h[fd_node * 3u + 1u] * dvec[1] + gpu_fd_h[fd_node * 3u + 2u] * dvec[2];
    const double analytic_dE = -kMu0 * w_node * h_dot_delta;

    const double eps = 2.0e-5;
    auto make_perturbed = [&](double sign) {
        auto m = m_opp;
        double px = mx0 + sign * eps * dvec[0];
        double py = my0 + sign * eps * dvec[1];
        double pz = mz0 + sign * eps * dvec[2];
        const double inv = 1.0 / std::sqrt(px * px + py * py + pz * pz);
        m[fd_node * 3u + 0u] = px * inv;
        m[fd_node * 3u + 1u] = py * inv;
        m[fd_node * 3u + 2u] = pz * inv;
        return m;
    };
    const auto m_p = make_perturbed(+1.0);
    const auto m_m = make_perturbed(-1.0);
    BackendHolder gpu_p{create_demag_backend(
        split,
        m_p,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS)};
    BackendHolder gpu_m{create_demag_backend(
        split,
        m_m,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS)};
    check_gpu_created(gpu_p.ptr, "GPU FD +eps backend creation failed");
    check_gpu_created(gpu_m.ptr, "GPU FD -eps backend creation failed");
    enforce_strict_gpu(gpu_p.ptr, "GPU FD +eps strict device request failed");
    enforce_strict_gpu(gpu_m.ptr, "GPU FD -eps strict device request failed");
    fullmag_fem_step_stats sp{}, sm{};
    check(
        fullmag_fem_backend_snapshot_stats(gpu_p.ptr, &sp) == FULLMAG_FEM_OK &&
            fullmag_fem_backend_snapshot_stats(gpu_m.ptr, &sm) == FULLMAG_FEM_OK,
        "GPU FD +-eps snapshot failed");
    const double fd_dE = (sp.demag_energy_joules - sm.demag_energy_joules) / (2.0 * eps);
    const double rel_fd =
        std::abs(fd_dE - analytic_dE) / std::max(1.0e-30, std::abs(analytic_dE));
    std::printf(
        "[split_demag_contract] GPU variational FD: analytic=%.12e fd=%.12e rel_err=%.3e\n",
        analytic_dE,
        fd_dE,
        rel_fd);
    check(rel_fd < 1.0e-7, "GPU variational FD identity |fd - analytic| / |analytic| < 1e-7 failed");

    // (d) 5 RK4 steps CPU vs GPU + strict zero-warm-transfer audit.
    BackendHolder gpu_rk{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS)};
    check_gpu_created(gpu_rk.ptr, "GPU RK4 backend creation failed");
    enforce_strict_gpu(gpu_rk.ptr, "GPU RK4 strict device request failed");

    constexpr uint64_t kRkSteps = 5u;
    constexpr uint64_t kAttemptControlPacketBytes = 48u;
    fullmag_fem_transfer_audit before_audit{};
    check(
        fullmag_fem_backend_get_transfer_audit(gpu_rk.ptr, &before_audit) == FULLMAG_FEM_OK,
        "GPU RK4 before transfer audit failed");

    for (uint64_t step = 0u; step < kRkSteps; ++step) {
        fullmag_fem_step_stats st_gpu{};
        check(
            fullmag_fem_backend_step(gpu_rk.ptr, 1.0e-13, &st_gpu) == FULLMAG_FEM_OK,
            "GPU RK4 step failed");
    }

    fullmag_fem_transfer_audit audit{};
    check(
        fullmag_fem_backend_get_transfer_audit(gpu_rk.ptr, &audit) == FULLMAG_FEM_OK,
        "GPU RK4 transfer audit failed");
    const uint64_t hot_h2d_delta = audit.hot_loop_h2d_bytes - before_audit.hot_loop_h2d_bytes;
    const uint64_t hot_compute_h2d_delta =
        audit.hot_loop_compute_h2d_bytes - before_audit.hot_loop_compute_h2d_bytes;
    const uint64_t hot_compute_d2h_delta =
        audit.hot_loop_compute_d2h_bytes - before_audit.hot_loop_compute_d2h_bytes;
    const uint64_t hot_compute_sync_delta =
        audit.hot_loop_compute_host_sync_count - before_audit.hot_loop_compute_host_sync_count;
    const uint64_t hot_exchange_h2d_delta =
        audit.hot_loop_exchange_h2d_bytes - before_audit.hot_loop_exchange_h2d_bytes;
    const uint64_t hot_exchange_d2h_delta =
        audit.hot_loop_exchange_d2h_bytes - before_audit.hot_loop_exchange_d2h_bytes;
    const uint64_t hot_d2h_delta = audit.hot_loop_d2h_bytes - before_audit.hot_loop_d2h_bytes;
    const uint64_t hot_ctrl_d2h_delta =
        audit.hot_loop_control_scalar_d2h_bytes - before_audit.hot_loop_control_scalar_d2h_bytes;
    const uint64_t hot_ctrl_sync_delta = audit.hot_loop_control_scalar_host_sync_count -
        before_audit.hot_loop_control_scalar_host_sync_count;
    check(hot_h2d_delta == 0u, "GPU split tie RK4 warm steps must perform zero H2D transfers");
    check(
        hot_compute_h2d_delta == 0u && hot_compute_d2h_delta == 0u &&
            hot_compute_sync_delta == 0u,
        "GPU split tie RK4 warm steps must perform zero compute H2D/D2H transfers or syncs");
    check(
        hot_exchange_h2d_delta == 0u && hot_exchange_d2h_delta == 0u,
        "GPU split tie RK4 warm steps must perform zero exchange H2D/D2H transfers");
    check(
        hot_d2h_delta == hot_ctrl_d2h_delta,
        "GPU split tie RK4 hot_loop_d2h_bytes delta must come strictly from control scalars");
    check(
        hot_ctrl_sync_delta == kRkSteps &&
            hot_ctrl_d2h_delta == kRkSteps * kAttemptControlPacketBytes,
        "GPU split tie RK4 control-scalar sync/byte delta mismatch");

    std::vector<double> m_gpu_end(split_nodes * 3u, 0.0);
    check(
        fullmag_fem_backend_copy_field_f64(
            gpu_rk.ptr, FULLMAG_FEM_OBSERVABLE_M, m_gpu_end.data(), m_gpu_end.size()) ==
            FULLMAG_FEM_OK,
        "GPU RK4 copy m failed");

    double max_m_diff = 0.0;
    for (const uint32_t node : split.rl_nodes) {
        for (int c = 0; c < 3; ++c) {
            max_m_diff = std::max(
                max_m_diff,
                std::abs(m_gpu_end[node * 3u + c] - cpu_ref.rk4_m_end[node * 3u + c]));
        }
    }
    for (const uint32_t node : split.fl_nodes) {
        for (int c = 0; c < 3; ++c) {
            max_m_diff = std::max(
                max_m_diff,
                std::abs(m_gpu_end[node * 3u + c] - cpu_ref.rk4_m_end[node * 3u + c]));
        }
    }
    std::printf(
        "[split_demag_contract] GPU 5-step RK4 parity max|dm|=%.3e "
        "compute_h2d_delta=%llu compute_d2h_delta=%llu ctrl_d2h_delta=%llu ctrl_sync_delta=%llu\n",
        max_m_diff,
        static_cast<unsigned long long>(hot_compute_h2d_delta),
        static_cast<unsigned long long>(hot_compute_d2h_delta),
        static_cast<unsigned long long>(hot_ctrl_d2h_delta),
        static_cast<unsigned long long>(hot_ctrl_sync_delta));
    check(max_m_diff < 1.0e-11, "GPU 5-step RK4 parity max|dm| >= 1e-11");

    // (e) Fail-closed GPU guards: reject HYBRID_CPU_POISSON, FEM_BEM, UNSPECIFIED, and FREDKIN_KOEHLER.
    BackendHolder hybrid_bad{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_HYBRID_CPU_POISSON,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO)};
    check(hybrid_bad.ptr == nullptr, "GPU HYBRID_CPU_POISSON with split ties must fail closed");

    BackendHolder fem_bem_bad{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO)};
    check(fem_bem_bad.ptr == nullptr, "GPU FEM_BEM with split ties must fail closed");

    BackendHolder unspec_bad{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_AIRBOX_ROBIN,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO)};
    check(unspec_bad.ptr == nullptr, "GPU UNSPECIFIED demag mode with split ties must fail closed");

    BackendHolder fk_bad{create_demag_backend(
        split,
        m_opp,
        FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER,
        &split_cert.cert,
        &ms_elem,
        nullptr,
        nullptr,
        true,
        FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON,
        FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO)};
    check(fk_bad.ptr == nullptr, "GPU FREDKIN_KOEHLER with split ties must fail closed");
    std::printf("[split_demag_contract] GPU fail-closed guards: OK\n");
}

} // namespace

int main()
{
    std::fflush(nullptr);
    int pipe_fds[2] = {-1, -1};
    check(pipe(pipe_fds) == 0, "pipe() failed for CPU split demag subprocess");
    const pid_t child = fork();
    check(child >= 0, "fork() failed for CPU split demag subprocess");
    if (child == 0) {
        close(pipe_fds[0]);
        const SplitCpuParityRef ref = run_cpu_tests_and_collect_parity_ref();
        const bool ok = write_all(pipe_fds[1], &ref, sizeof(ref));
        close(pipe_fds[1]);
        std::fflush(nullptr);
        _exit(ok ? 0 : 2);
    }

    close(pipe_fds[1]);
    SplitCpuParityRef cpu_ref{};
    const bool read_ok = read_all(pipe_fds[0], &cpu_ref, sizeof(cpu_ref));
    close(pipe_fds[0]);

    int status = 0;
    pid_t waited = -1;
    do {
        waited = waitpid(child, &status, 0);
    } while (waited < 0 && errno == EINTR);
    check(
        waited == child && WIFEXITED(status) && WEXITSTATUS(status) == 0,
        "CPU split demag subprocess failed");
    check(read_ok, "failed to receive CPU split demag parity reference");

    test_gpu_split_tie_demag_parity_and_rk4(cpu_ref);
    return 0;
}
