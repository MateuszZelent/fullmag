#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"
#include "fullmag_fem_mtj_transport.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/mfem/integrators/rk_step_failure_injection.hpp"

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <limits>
#include <string>
#include <vector>

namespace {

constexpr double kPi = 3.14159265358979323846;

bool cuda_tests_required() {
    const char *req = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
    return req != nullptr && std::string(req) == "1";
}

void print_fail(const std::string &msg) {
    std::cerr << "[FAIL] " << msg << "\n";
}

#define CHECK_TRUE(cond, msg)                                                  \
    do {                                                                       \
        if (!(cond)) {                                                         \
            print_fail(std::string(msg) + " (" #cond ")");                    \
            return false;                                                      \
        }                                                                      \
    } while (0)

#define CHECK_STATUS(expr, msg)                                                \
    do {                                                                       \
        const int st_ = (expr);                                                \
        if (st_ != FULLMAG_FEM_OK) {                                           \
            const char *gerr_ = fullmag_fem_backend_last_error(nullptr);       \
            print_fail(std::string(msg) + " status=" + std::to_string(st_) +   \
                       (gerr_ ? std::string(" err=") + gerr_ : ""));           \
            return false;                                                      \
        }                                                                      \
    } while (0)

#define CHECK_STATUS_BE(be, expr, msg)                                         \
    do {                                                                       \
        const int st_ = (expr);                                                \
        if (st_ != FULLMAG_FEM_OK) {                                           \
            const char *berr_ = fullmag_fem_backend_last_error(be);            \
            print_fail(std::string(msg) + " status=" + std::to_string(st_) +   \
                       (berr_ ? std::string(" err=") + berr_ : ""));           \
            return false;                                                      \
        }                                                                      \
    } while (0)

template <typename T>
void init_mtj_prefix(T &rec, uint64_t required_features = 0u) {
    std::memset(&rec, 0, sizeof(rec));
    rec.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    rec.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    rec.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
    rec.prefix.required_features = required_features;
}

double max_abs_diff(const double *a, const double *b, std::size_t n) {
    double m = 0.0;
    for (std::size_t i = 0; i < n; ++i) {
        m = std::max(m, std::abs(a[i] - b[i]));
    }
    return m;
}

void normalize_vec(double &x, double &y, double &z) {
    const double n = std::sqrt(x * x + y * y + z * z);
    if (n > 0.0) {
        x /= n;
        y /= n;
        z /= n;
    } else {
        x = 0.0;
        y = 0.0;
        z = 1.0;
    }
}

struct BackendGuard {
    fullmag_fem_backend *ptr = nullptr;
    ~BackendGuard() {
        if (ptr != nullptr) {
            fullmag_fem_backend_destroy(ptr);
            ptr = nullptr;
        }
    }
};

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
    std::vector<double> ms_element_field;
    std::vector<double> a_element_field;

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

SymmetricSplitPillar build_symmetric_split_pillar() {
    SymmetricSplitPillar f;
    const double r = f.radius_m;
    f.area = 2.0 * r * r;

    const std::array<double, 6> z_levels = {
        0.0, 2.0e-9, 4.0e-9, 4.0e-9, 7.0e-9, 10.0e-9,
    };
    const std::array<std::array<double, 2>, 5> xy = {{
        {{0.0, 0.0}},
        {{r, 0.0}},
        {{0.0, r}},
        {{-r, 0.0}},
        {{0.0, -r}},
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
        {{0u, 1u, 2u}},
        {{0u, 2u, 3u}},
        {{0u, 3u, 4u}},
        {{0u, 4u, 1u}},
    }};
    const std::array<std::array<uint32_t, 2>, 4> slabs = {{
        {{0u, 1u}},
        {{1u, 2u}},
        {{3u, 4u}},
        {{4u, 5u}},
    }};
    const std::array<uint32_t, 4> slab_markers = {1u, 1u, 2u, 2u};
    const std::array<double, 4> slab_sigmas = {f.sigma1, f.sigma1, f.sigma2, f.sigma2};
    const std::array<double, 4> slab_ms = {1.0e6, 1.0e6, 8.0e5, 8.0e5};
    const std::array<double, 4> slab_a = {1.5e-11, 1.5e-11, 1.1e-11, 1.1e-11};

    for (std::size_t s = 0u; s < slabs.size(); ++s) {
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
            f.ms_element_field.push_back(slab_ms[s]);
            f.a_element_field.push_back(slab_a[s]);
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
        {{1u, 2u}},
        {{2u, 3u}},
        {{3u, 4u}},
        {{4u, 1u}},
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

    // Slightly non-uniform initialization so exchange & dynamics engage cleanly.
    f.node_m_xyz.assign(30u * 3u, 0.0);
    for (uint32_t l = 0u; l < 3u; ++l) {
        for (uint32_t k = 0u; k < 5u; ++k) {
            const uint32_t id = nid(l, k);
            double mx = 1.0;
            double my = 0.04 * static_cast<double>(k);
            double mz = 0.02 * static_cast<double>(l);
            normalize_vec(mx, my, mz);
            f.node_m_xyz[3u * id + 0u] = mx;
            f.node_m_xyz[3u * id + 1u] = my;
            f.node_m_xyz[3u * id + 2u] = mz;
        }
    }
    for (uint32_t l = 3u; l < 6u; ++l) {
        for (uint32_t k = 0u; k < 5u; ++k) {
            const uint32_t id = nid(l, k);
            double mx = 0.65 + 0.02 * static_cast<double>(k);
            double my = 0.25 + 0.01 * static_cast<double>(l);
            double mz = 0.70;
            normalize_vec(mx, my, mz);
            f.node_m_xyz[3u * id + 0u] = mx;
            f.node_m_xyz[3u * id + 1u] = my;
            f.node_m_xyz[3u * id + 2u] = mz;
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
    std::vector<uint32_t> minus_terminal_nodes;
    std::vector<uint32_t> plus_terminal_nodes;
    std::vector<double> facet_areas_m2;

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
        uint32_t i3) {
        const auto p = [&xyz](uint32_t idx, std::size_t c) { return xyz[idx * 3u + c]; };
        const double m[3][3] = {
            {p(i1, 0) - p(i0, 0), p(i2, 0) - p(i0, 0), p(i3, 0) - p(i0, 0)},
            {p(i1, 1) - p(i0, 1), p(i2, 1) - p(i0, 1), p(i3, 1) - p(i0, 1)},
            {p(i1, 2) - p(i0, 2), p(i2, 2) - p(i0, 2), p(i3, 2) - p(i0, 2)},
        };
        return m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) -
               m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) +
               m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    }

    static SplitAirboxFixture build(bool split_midplane) {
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
        };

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

                add_cell(FULLMAG_FEM_CELL_PYRAMID5, {aq, bq, cq, dq, cp}, 0u);
                add_pos_tet(aq, bp, bq, cp);
                add_pos_tet(aq, ap, bp, cp);
                add_pos_tet(aq, dq, dp, cp);
                add_pos_tet(aq, dp, ap, cp);

                add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {ap, cp, bp}, f.outer_marker);
                add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {ap, dp, cp}, f.outer_marker);

                if (s == 1 || s == 2) {
                    if (!split_midplane || s == 1) {
                        add_facet(
                            FULLMAG_FEM_FACET_QUAD4,
                            FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
                            {aq, bq, cq, dq},
                            f.interface_marker);
                    } else {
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
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {aq, bp, bq}, f.outer_marker);
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {aq, ap, bp}, f.outer_marker);
                }
                if (s == 3) {
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {dq, cp, dp}, f.outer_marker);
                    add_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, {dq, cq, cp}, f.outer_marker);
                }
            }
        }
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

        for (int c = 0; c < 4; ++c) {
            f.rl_nodes.push_back(inner_bot[1][c]);
            f.minus_terminal_nodes.push_back(inner_bot[1][c]);
        }
        for (int c = 0; c < 4; ++c) {
            f.rl_nodes.push_back(inner_top[1][c]);
        }
        for (int c = 0; c < 4; ++c) {
            f.fl_nodes.push_back(inner_bot[2][c]);
        }
        for (int c = 0; c < 4; ++c) {
            f.fl_nodes.push_back(inner_top[2][c]);
            f.plus_terminal_nodes.push_back(inner_top[2][c]);
        }
        f.minus_iface_nodes = {
            inner_top[1][0], inner_top[1][1], inner_top[1][2],
            inner_top[1][0], inner_top[1][2], inner_top[1][3],
        };
        f.plus_iface_nodes = {
            inner_bot[2][0], inner_bot[2][1], inner_bot[2][2],
            inner_bot[2][0], inner_bot[2][2], inner_bot[2][3],
        };
        f.facet_areas_m2 = {0.5 * a * a, 0.5 * a * a};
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

    fullmag_fem_mesh_desc mesh_desc() const {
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

    explicit SplitCertV2Buffers(const SplitAirboxFixture &f) {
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

struct CpuParityRef {
    double c1_lin_pot[30]{};
    double c1_lin_dphi[4]{};
    double c1_lin_current = 0.0;
    double c1_lin_term_current = 0.0;
    double c1_lin_r = 0.0;
    double c1_lin_flux_err = 0.0;

    double c1_nl_pot[30]{};
    double c1_nl_dphi[4]{};
    double c1_nl_current = 0.0;
    double c1_nl_term_current = 0.0;
    double c1_nl_r = 0.0;
    uint32_t c1_nl_newton_iters = 0;
    double c1_nl_flux_err = 0.0;

    double c2_m[44 * 3]{};
    double c2_dphi[2]{};
    double c2_current = 0.0;
    double c2_max_stt_torque = 0.0;
    double c2_total_energy_j = 0.0;
    double c2_noreact_m[44 * 3]{};

    double c3a_m[30 * 3]{};
    double c3a_pot[30]{};
    double c3a_dphi[4]{};
    double c3a_v_mtj = 0.0;
    double c3a_i_mtj = 0.0;
    double c3a_v_c_pad = 0.0;
    double c3a_lockin_num = 0.0;
    double c3a_lockin_ip = 0.0;
    double c3a_lockin_q = 0.0;
    double c3a_lockin_w = 0.0;
    double c3a_sd_v_dc = 0.0;
    double c3a_sd_sens = 0.0;
    double c3a_r_p_ref = 0.0;

    double c3b_m[30 * 3]{};
    double c3b_pot[30]{};
    double c3b_dphi[4]{};
    double c3b_v_mtj = 0.0;
    double c3b_i_mtj = 0.0;
    double c3b_i_fl = 0.0;
    double c3b_v_c_pad = 0.0;

    double c3c_m[30 * 3]{};
    double c3c_heff[30 * 3]{};
    double c3c_v_mtj = 0.0;
    double c3c_i_mtj = 0.0;
    double c3c_i_fl = 0.0;

    double c5b_m[30 * 3]{};
    double c5b_dt = 0.0;
    double c5b_v_mtj = 0.0;
    double c5b_lockin_w = 0.0;
    uint32_t c5b_rejected = 0;
};

bool create_pillar_backend(
    SymmetricSplitPillar &f,
    bool gpu,
    fullmag_fem_integrator integrator,
    double dt_s,
    const fullmag_fem_adaptive_config_v2 *adapt_v2_ptr,
    bool with_external_field,
    BackendGuard &guard) {
    fullmag_fem_plan_desc plan{};
    plan.mesh = f.mesh;
    plan.material = {1.0e6, 1.5e-11, 0.02, 2.211e5};
    plan.fe_order = 1u;
    plan.hmax = 20.0e-9;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = integrator;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.has_external_field = with_external_field ? 1 : 0;
    plan.external_field_am[0] = with_external_field ? 1.5e4 : 0.0;
    plan.external_field_am[1] = 0.0;
    plan.external_field_am[2] = with_external_field ? 5.0e3 : 0.0;
    plan.demag_solver = {
        FULLMAG_FEM_LINEAR_SOLVER_CG,
        FULLMAG_FEM_PRECONDITIONER_AMG,
        1.0e-12,
        0u,
        0.0,
        500u,
        0u,
    };
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    plan.initial_magnetization_xyz = f.node_m_xyz.data();
    plan.initial_magnetization_len = f.node_m_xyz.size();
    plan.dt_seconds = dt_s;
    plan.adaptive_config = adapt_v2_ptr != nullptr ? &adapt_v2_ptr->base : nullptr;
    plan.ms_element_field = f.ms_element_field.data();
    plan.ms_element_field_len = f.ms_element_field.size();
    plan.a_element_field = f.a_element_field.data();
    plan.a_element_field_len = f.a_element_field.size();
    plan.use_consistent_mass = 0;
    plan.gpu_device_index = gpu ? 0 : -1;
    plan.mfem_device_string = gpu ? "cuda" : "cpu";
    plan.gpu_demag_mode = FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED;
    plan.eager_initial_effective_field = 1;
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;

    fullmag_fem_plan_desc_v2 v2{};
    v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    v2.struct_size = sizeof(v2);
    v2.base = plan;

    fullmag_fem_plan_desc_v3 v3{};
    v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    v3.struct_size = sizeof(v3);
    v3.base = v2;
    v3.mixed_body_certificate_v2 = &f.cert_v2;

    fullmag_fem_plan_desc_v4 v4{};
    v4.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    v4.struct_size = sizeof(v4);
    v4.base = v3;
    v4.poisson_boundary_marker = 3u;

    fullmag_fem_plan_desc_v5 v5{};
    v5.abi_version = FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION;
    v5.struct_size = sizeof(v5);
    v5.gpu_demag_solver_strategy = FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO;
    v5.base = v4;

    guard.ptr = fullmag_fem_backend_create_v6_with_mtj_ties_v1(
        &v5, adapt_v2_ptr, nullptr, 0u, nullptr, 0u);
    CHECK_TRUE(guard.ptr != nullptr, "create_pillar_backend failed");
    if (gpu) {
        CHECK_STATUS(
            fullmag_fem_backend_set_gpu_execution_request_v1(
                guard.ptr, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE),
            "pillar set STRICT_DEVICE");
    }
    return true;
}

fullmag_mtj_tunnel_barrier_desc_v1 make_barrier_desc(
    bool nonlinear,
    bool with_stt_torkance,
    uint32_t reaction_on_ref,
    uint32_t refresh_mode,
    double refresh_eps,
    uint32_t breakdown_policy,
    double v_breakdown) {
    fullmag_mtj_tunnel_barrier_desc_v1 b{};
    init_mtj_prefix(b, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    b.barrier_formulation = FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN;
    b.refresh_mode = refresh_mode;
    b.reaction_on_reference = reaction_on_ref;
    b.breakdown_policy = breakdown_policy;
    b.g_p_s_per_m2 = 2.0e11;
    b.g_ap_s_per_m2 = 0.8e11;
    if (nonlinear) {
        b.v_half_v = 0.5;
        b.bdr_c1_p_per_v = 0.25;
        b.bdr_c2_p_per_v2 = 0.65;
        b.bdr_c1_ap_per_v = 0.15;
        b.bdr_c2_ap_per_v2 = 0.55;
    }
    if (with_stt_torkance) {
        b.torkance_dl_a1 = 2.0e-5;
        b.torkance_dl_a2 = 1.0e-5;
        b.torkance_fl_b0 = 5.0e-6;
        b.torkance_fl_b1 = 1.5e-5;
        b.torkance_fl_b2 = 2.0e-6;
    }
    b.v_breakdown_v = v_breakdown;
    b.refresh_epsilon_m = refresh_eps;
    b.stack_normal_unit[2] = 1.0;
    return b;
}

bool attach_pillar_tunnel(
    fullmag_fem_backend *be,
    const SymmetricSplitPillar &f,
    const fullmag_mtj_tunnel_barrier_desc_v1 &bar,
    double v_minus,
    double v_plus,
    bool enable_stt,
    bool bind_vcma,
    uint32_t refresh_eff) {
    fullmag_fem_mtj_tunnel_transport_config_v1 cfg{};
    uint64_t feat = FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN;
    if (enable_stt) {
        feat |= FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT;
    }
    init_mtj_prefix(cfg, feat);
    cfg.element_sigma_spm = f.element_sigma_spm.data();
    cfg.element_count = f.element_sigma_spm.size();
    cfg.minus_facet_nodes = f.minus_facet_nodes.data();
    cfg.plus_facet_nodes = f.plus_facet_nodes.data();
    cfg.facet_count = f.minus_facet_nodes.size() / 3u;
    cfg.barrier = &bar;
    cfg.minus_terminal_nodes = f.minus_terminal_nodes.data();
    cfg.minus_terminal_node_count = f.minus_terminal_nodes.size();
    cfg.minus_terminal_potential_v = v_minus;
    cfg.plus_terminal_nodes = f.plus_terminal_nodes.data();
    cfg.plus_terminal_node_count = f.plus_terminal_nodes.size();
    cfg.plus_terminal_potential_v = v_plus;
    cfg.linear_rel_tol = 1.0e-13;
    cfg.linear_max_iters = 2000u;
    cfg.newton_max_iters = 40u;
    cfg.newton_rel_tol = 1.0e-12;
    cfg.enable_interface_stt = enable_stt ? 1u : 0u;
    cfg.bind_vcma_voltage_view = bind_vcma ? 1u : 0u;
    cfg.refresh_effective_fields = refresh_eff;
    CHECK_STATUS(fullmag_fem_mtj_configure_tunnel_transport_v1(be, &cfg),
                 "configure_tunnel_transport pillar");
    return true;
}

struct CoupledAirboxSetup {
    SplitAirboxFixture fix;
    std::vector<double> m0;
    std::vector<double> ms_elem;
    std::vector<double> a_elem;
    std::vector<double> sigma_elem;
    std::vector<uint32_t> body_markers;
    std::vector<uint32_t> body_basis;
    std::vector<uint64_t> body_node_offsets;
    std::vector<uint32_t> body_node_indices;
    std::vector<uint32_t> pair_a;
    std::vector<uint32_t> pair_b;
    std::vector<double> pair_gap;
    std::vector<uint32_t> pair_contact;
    std::vector<uint64_t> pair_shared;
    std::vector<uint32_t> pair_spacer;
    std::vector<uint32_t> pair_iface;
    fullmag_fem_mixed_body_interface_v3_desc iface0{};
    fullmag_fem_mixed_body_certificate_v3 cert_v3{};
    fullmag_fem_mtj_interlayer_coupling_desc_v1 iec{};
    fullmag_fem_mtj_exchange_bias_desc_v1 eb{};
    fullmag_fem_mtj_interfacial_anisotropy_desc_v1 ipma{};
    fullmag_fem_mtj_interfaces_config_v1 icfg{};
    fullmag_mtj_tunnel_barrier_desc_v1 barrier{};

    static CoupledAirboxSetup build() {
        CoupledAirboxSetup s;
        s.fix = SplitAirboxFixture::build(true);
        const std::size_t n_nodes = s.fix.nodes_xyz.size() / 3u;
        const std::size_t n_cells = s.fix.cell_markers.size();

        s.ms_elem.assign(n_cells, 0.0);
        s.a_elem.assign(n_cells, 0.0);
        s.sigma_elem.assign(n_cells, 0.0);
        for (std::size_t e = 0; e < n_cells; ++e) {
            if (s.fix.cell_markers[e] == 1u) {
                s.ms_elem[e] = 1.2e6;
                s.a_elem[e] = 1.5e-11;
                s.sigma_elem[e] = 2.0e6;
            } else if (s.fix.cell_markers[e] == 2u) {
                s.ms_elem[e] = 0.8e6;
                s.a_elem[e] = 1.0e-11;
                s.sigma_elem[e] = 1.5e6;
            }
        }

        s.m0.assign(n_nodes * 3u, 0.0);
        for (std::size_t i = 0; i < n_nodes; ++i) {
            const double x = s.fix.nodes_xyz[3u * i + 0u];
            const double y = s.fix.nodes_xyz[3u * i + 1u];
            const bool is_rl = std::find(s.fix.rl_nodes.begin(), s.fix.rl_nodes.end(),
                                         static_cast<uint32_t>(i)) != s.fix.rl_nodes.end();
            const bool is_fl = std::find(s.fix.fl_nodes.begin(), s.fix.fl_nodes.end(),
                                         static_cast<uint32_t>(i)) != s.fix.fl_nodes.end();
            double mx = 0.0, my = 0.0, mz = 1.0;
            if (is_rl) {
                mx = 0.99;
                my = 0.06 + 0.05 * (x / s.fix.a);
                mz = 0.04;
            } else if (is_fl) {
                mx = 0.35 + 0.06 * (x / s.fix.a);
                my = 0.82;
                mz = 0.35 + 0.05 * (y / s.fix.a);
            }
            normalize_vec(mx, my, mz);
            s.m0[3u * i + 0u] = mx;
            s.m0[3u * i + 1u] = my;
            s.m0[3u * i + 2u] = mz;
        }

        s.body_markers = {1u, 2u};
        s.body_basis = {
            FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
            FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
        };
        s.body_node_offsets = {0u, 8u, 16u};
        s.body_node_indices.insert(s.body_node_indices.end(),
                                   s.fix.rl_nodes.begin(), s.fix.rl_nodes.end());
        s.body_node_indices.insert(s.body_node_indices.end(),
                                   s.fix.fl_nodes.begin(), s.fix.fl_nodes.end());
        s.pair_a = {0u};
        s.pair_b = {1u};
        s.pair_gap = {0.0};
        s.pair_contact = {FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE};
        s.pair_shared = {0u};
        s.pair_spacer = {UINT32_MAX};
        s.pair_iface = {0u};
        return s;
    }

    bool create_and_configure(
        bool gpu,
        bool reaction_on_ref,
        bool enable_oersted,
        BackendGuard &bg) {
        SplitCertV2Buffers cert_v2(fix);
        const fullmag_fem_mesh_desc md = fix.mesh_desc();
        fullmag_fem_plan_desc plan{};
        plan.mesh = md;
        plan.material = {1.0e6, 1.3e-11, 0.02, 2.211e5};
        plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
        plan.fe_order = 1u;
        plan.integrator = FULLMAG_FEM_INTEGRATOR_RK4;
        plan.enable_exchange = 1;
        plan.enable_demag = 1;
        plan.has_external_field = 1;
        plan.external_field_am[2] = 1.5e4;
        plan.demag_solver = {
            FULLMAG_FEM_LINEAR_SOLVER_CG,
            FULLMAG_FEM_PRECONDITIONER_AMG,
            1.0e-12,
            0u,
            0.0,
            500u,
            0u,
        };
        plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
        plan.robin_beta_mode = 2;
        plan.robin_beta_factor = 0.0;
        plan.initial_magnetization_xyz = m0.data();
        plan.initial_magnetization_len = m0.size();
        plan.dt_seconds = 2.0e-12;
        plan.ms_element_field = ms_elem.data();
        plan.ms_element_field_len = ms_elem.size();
        plan.a_element_field = a_elem.data();
        plan.a_element_field_len = a_elem.size();
        plan.use_consistent_mass = 0;
        plan.eager_initial_effective_field = 1;
        plan.has_precession_enabled = 1;
        plan.precession_enabled = 1;
        plan.gpu_device_index = gpu ? 0 : -1;
        plan.mfem_device_string = gpu ? "cuda" : "cpu";
        plan.gpu_demag_mode = gpu ? FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON
                                  : FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED;

        fullmag_fem_plan_desc_v2 v2{};
        v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
        v2.struct_size = sizeof(v2);
        v2.base = plan;

        fullmag_fem_plan_desc_v3 v3{};
        v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
        v3.struct_size = sizeof(v3);
        v3.base = v2;
        v3.mixed_body_certificate_v2 = &cert_v2.cert;

        fullmag_fem_plan_desc_v4 v4{};
        v4.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
        v4.struct_size = sizeof(v4);
        v4.base = v3;
        v4.poisson_boundary_marker = fix.outer_marker;

        fullmag_fem_plan_desc_v5 v5{};
        v5.abi_version = FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION;
        v5.struct_size = sizeof(v5);
        v5.gpu_demag_solver_strategy = gpu ? FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS
                                           : FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO;
        v5.base = v4;

        bg.ptr = fullmag_fem_backend_create_v6_with_mtj_ties_v1(
            &v5, nullptr, nullptr, 0u, fix.tie_pairs.data(), fix.tie_pairs.size() / 2u);
        CHECK_TRUE(bg.ptr != nullptr, "airbox backend create_v6_with_mtj_ties failed");
        if (gpu) {
            CHECK_STATUS(
                fullmag_fem_backend_set_gpu_execution_request_v1(
                    bg.ptr, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE),
                "airbox STRICT_DEVICE");
        }

        init_mtj_prefix(iface0, FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE);
        iface0.pairing_kind = FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR;
        iface0.minus_body_index = 0u;
        iface0.plus_body_index = 1u;
        iface0.minus_facet_marker = 102u;
        iface0.plus_facet_marker = 103u;
        iface0.unit_normal[2] = 1.0;
        iface0.facet_count = 2u;
        iface0.minus_facet_nodes = fix.minus_iface_nodes.data();
        iface0.minus_facet_nodes_len = fix.minus_iface_nodes.size();
        iface0.plus_facet_nodes = fix.plus_iface_nodes.data();
        iface0.plus_facet_nodes_len = fix.plus_iface_nodes.size();
        iface0.facet_areas_m2 = fix.facet_areas_m2.data();
        iface0.facet_areas_m2_len = fix.facet_areas_m2.size();
        iface0.total_area_m2 = fix.a * fix.a;

        init_mtj_prefix(cert_v3, FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE);
        cert_v3.body_count = 2u;
        cert_v3.body_markers = body_markers.data();
        cert_v3.body_material_basis = body_basis.data();
        cert_v3.body_node_offsets = body_node_offsets.data();
        cert_v3.body_node_offsets_len = body_node_offsets.size();
        cert_v3.body_node_indices = body_node_indices.data();
        cert_v3.body_node_index_count = body_node_indices.size();
        cert_v3.spacer_count = 0u;
        cert_v3.pair_count = 1u;
        cert_v3.pair_body_a = pair_a.data();
        cert_v3.pair_body_b = pair_b.data();
        cert_v3.pair_min_gap_m = pair_gap.data();
        cert_v3.pair_contact_state = pair_contact.data();
        cert_v3.pair_shared_node_count = pair_shared.data();
        cert_v3.pair_spacer_index = pair_spacer.data();
        cert_v3.pair_interface_index = pair_iface.data();
        cert_v3.tie_pair_count = fix.tie_pairs.size() / 2u;
        cert_v3.tie_pairs = fix.tie_pairs.data();
        cert_v3.tie_pairs_len = fix.tie_pairs.size();
        cert_v3.interface_count = 1u;
        cert_v3.interfaces = &iface0;
        cert_v3.scaled_jacobian_p05 = 1.0;
        cert_v3.has_airbox = 1;

        init_mtj_prefix(iec, FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE);
        iec.j1_j_per_m2 = 1.2e-4;
        iec.j2_j_per_m2 = 2.5e-5;
        iec.pair_count = 2u;
        iec.minus_nodes = fix.minus_iface_nodes.data();
        iec.minus_nodes_len = fix.minus_iface_nodes.size();
        iec.plus_nodes = fix.plus_iface_nodes.data();
        iec.plus_nodes_len = fix.plus_iface_nodes.size();
        iec.facet_areas_m2 = fix.facet_areas_m2.data();
        iec.facet_areas_m2_len = fix.facet_areas_m2.size();

        init_mtj_prefix(eb, FULLMAG_MTJ_FEAT_EXCHANGE_BIAS);
        eb.af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL;
        eb.j_eb_j_per_m2 = 6.0e-4;
        eb.k_rot_j_per_m2 = 1.0e-4;
        eb.direction[0] = 1.0;
        eb.facet_count = 2u;
        eb.facet_nodes = fix.minus_iface_nodes.data();
        eb.facet_nodes_len = fix.minus_iface_nodes.size();
        eb.facet_areas_m2 = fix.facet_areas_m2.data();
        eb.facet_areas_m2_len = fix.facet_areas_m2.size();

        init_mtj_prefix(ipma, FULLMAG_MTJ_FEAT_IPMA_VCMA);
        ipma.ks0_j_per_m2 = 8.0e-4;
        ipma.xi_vcma_j_per_vm = 6.0e-14;
        ipma.barrier_thickness_m = 1.0e-9;
        ipma.normal[2] = 1.0;
        ipma.facet_count = 2u;
        ipma.facet_nodes = fix.plus_iface_nodes.data();
        ipma.facet_nodes_len = fix.plus_iface_nodes.size();
        ipma.facet_areas_m2 = fix.facet_areas_m2.data();
        ipma.facet_areas_m2_len = fix.facet_areas_m2.size();
        ipma.m_dependent_nonvariational = 1;

        init_mtj_prefix(icfg, FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE |
                                  FULLMAG_MTJ_FEAT_EXCHANGE_BIAS |
                                  FULLMAG_MTJ_FEAT_IPMA_VCMA);
        icfg.iec_count = 1u;
        icfg.iec_terms = &iec;
        icfg.eb_count = 1u;
        icfg.eb_terms = &eb;
        icfg.ipma_count = 1u;
        icfg.ipma_terms = &ipma;
        icfg.mixed_certificate_v3 = &cert_v3;
        icfg.refresh_effective_fields = 1;
        CHECK_STATUS(fullmag_fem_mtj_configure_interfaces_v1(bg.ptr, &icfg),
                     "configure_interfaces_v1 airbox");

        barrier = make_barrier_desc(
            false, true, reaction_on_ref ? 1u : 0u,
            FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
            FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
        fullmag_fem_mtj_tunnel_transport_config_v1 tcfg{};
        init_mtj_prefix(tcfg, FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN |
                                  FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT);
        tcfg.element_sigma_spm = sigma_elem.data();
        tcfg.element_count = sigma_elem.size();
        tcfg.minus_facet_nodes = fix.minus_iface_nodes.data();
        tcfg.plus_facet_nodes = fix.plus_iface_nodes.data();
        tcfg.facet_count = 2u;
        tcfg.barrier = &barrier;
        tcfg.minus_terminal_nodes = fix.minus_terminal_nodes.data();
        tcfg.minus_terminal_node_count = fix.minus_terminal_nodes.size();
        tcfg.minus_terminal_potential_v = 0.25;
        tcfg.plus_terminal_nodes = fix.plus_terminal_nodes.data();
        tcfg.plus_terminal_node_count = fix.plus_terminal_nodes.size();
        tcfg.plus_terminal_potential_v = 0.0;
        tcfg.linear_rel_tol = 1.0e-13;
        tcfg.linear_max_iters = 2000u;
        tcfg.newton_max_iters = 40u;
        tcfg.newton_rel_tol = 1.0e-12;
        tcfg.enable_interface_stt = 1u;
        tcfg.bind_vcma_voltage_view = 1u;
        tcfg.refresh_effective_fields = enable_oersted ? 0u : 1u;
        CHECK_STATUS(fullmag_fem_mtj_configure_tunnel_transport_v1(bg.ptr, &tcfg),
                     "configure_tunnel_transport_v1 airbox");
        return true;
    }
};

fullmag_fem_mtj_circuit_config_v1 make_four_terminal_circuit_cfg(double v_dc, double v_rf) {
    fullmag_fem_mtj_circuit_config_v1 cc{};
    init_mtj_prefix(cc, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    init_mtj_prefix(cc.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    cc.base.topology = FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL;
    cc.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
    cc.base.rf_enabled = (v_rf != 0.0) ? 1u : 0u;
    cc.base.has_r_load = 1u;
    cc.base.z0_ohm = 50.0;
    cc.base.r_series_ohm = 10.0;
    cc.base.r_shunt_ohm = 1.0e6;
    cc.base.c_pad_f = 15.0e-15;
    cc.base.r_load_ohm = 40.0;
    cc.base.dc_bias_si = v_dc;
    cc.base.rf_v_th_peak_v = v_rf;
    cc.base.rf_frequency_hz = 2.5e9;
    cc.base.rf_phase_rad = 0.2;
    cc.lockin_enabled = 1u;
    cc.lockin_window_start_s = 0.0;
    cc.lockin_window_end_s = 1.0e100;
    cc.newton_max_iters = 24u;
    cc.newton_tol_v = 1.0e-12;
    cc.refresh_effective_fields = 1u;
    return cc;
}

bool run_suite(bool gpu, CpuParityRef &ref, bool verify_against_ref) {
    // -------------------------------------------------------------------------
    // Case 1: Linear, Nonlinear BDR, Zero-Bias on SymmetricSplitPillar
    // -------------------------------------------------------------------------
    {
        SymmetricSplitPillar pil = build_symmetric_split_pillar();

        // 1a. Linear Robin
        {
            BackendGuard bg;
            if (!create_pillar_backend(pil, gpu, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                return false;
            }
            const auto bar = make_barrier_desc(false, false, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                               FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
            if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.2, 0.0, false, false, 1u)) return false;

            fullmag_fem_mtj_tunnel_transport_state_v1 st{};
            init_mtj_prefix(st);
            CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &st),
                         "Case 1a query");
            std::vector<double> pot(30), dphi(4);
            CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                             bg.ptr, pot.data(), pot.size(), dphi.data(), dphi.size()),
                         "Case 1a copy");
            if (st.flux_balance_rel_error > (gpu ? 1.0e-12 : 1.0e-9)) {
                print_fail("Case 1a flux_balance=" + std::to_string(st.flux_balance_rel_error));
                return false;
            }
            if (gpu) {
                CHECK_TRUE(std::string(st.resolved_solver) ==
                               "fem_charge_tunnel_robin_cudss_cuda_v1",
                           "Case 1a resolved_solver=" + std::string(st.resolved_solver));
            }
            if (!verify_against_ref) {
                std::memcpy(ref.c1_lin_pot, pot.data(), sizeof(double) * 30);
                std::memcpy(ref.c1_lin_dphi, dphi.data(), sizeof(double) * 4);
                ref.c1_lin_current = st.current_a;
                ref.c1_lin_term_current = st.terminal_current_a;
                ref.c1_lin_r = st.resistance_ohm;
                ref.c1_lin_flux_err = st.flux_balance_rel_error;
            } else {
                CHECK_TRUE(max_abs_diff(pot.data(), ref.c1_lin_pot, 30) <= 1.0e-11, "Case 1a pot");
                CHECK_TRUE(max_abs_diff(dphi.data(), ref.c1_lin_dphi, 4) <= 1.0e-11, "Case 1a dphi");
                CHECK_TRUE(std::abs(st.current_a - ref.c1_lin_current) <= 1.0e-11, "Case 1a current");
                CHECK_TRUE(std::abs(st.terminal_current_a - ref.c1_lin_term_current) <= 1.0e-11,
                           "Case 1a term_current");
                CHECK_TRUE(std::abs(st.resistance_ohm - ref.c1_lin_r) <= 1.0e-10, "Case 1a R");
            }
        }

        // 1b. Nonlinear BDR
        {
            BackendGuard bg;
            if (!create_pillar_backend(pil, gpu, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                return false;
            }
            const auto bar = make_barrier_desc(true, false, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                               FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
            if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.35, 0.0, false, false, 1u)) return false;

            fullmag_fem_mtj_tunnel_transport_state_v1 st{};
            init_mtj_prefix(st);
            CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &st),
                         "Case 1b query");
            std::vector<double> pot(30), dphi(4);
            CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                             bg.ptr, pot.data(), pot.size(), dphi.data(), dphi.size()),
                         "Case 1b copy");
            CHECK_TRUE(st.last_converged == 1u, "Case 1b Newton converged");
            if (st.flux_balance_rel_error > (gpu ? 1.0e-11 : 1.0e-9)) {
                print_fail("Case 1b flux_balance=" + std::to_string(st.flux_balance_rel_error));
                return false;
            }
            if (!verify_against_ref) {
                std::memcpy(ref.c1_nl_pot, pot.data(), sizeof(double) * 30);
                std::memcpy(ref.c1_nl_dphi, dphi.data(), sizeof(double) * 4);
                ref.c1_nl_current = st.current_a;
                ref.c1_nl_term_current = st.terminal_current_a;
                ref.c1_nl_r = st.resistance_ohm;
                ref.c1_nl_newton_iters = st.last_newton_iterations;
                ref.c1_nl_flux_err = st.flux_balance_rel_error;
            } else {
                CHECK_TRUE(max_abs_diff(pot.data(), ref.c1_nl_pot, 30) <= 1.0e-11, "Case 1b pot");
                CHECK_TRUE(max_abs_diff(dphi.data(), ref.c1_nl_dphi, 4) <= 1.0e-11, "Case 1b dphi");
                CHECK_TRUE(std::abs(st.current_a - ref.c1_nl_current) <= 1.0e-11, "Case 1b current");
                CHECK_TRUE(std::abs(st.terminal_current_a - ref.c1_nl_term_current) <= 1.0e-11,
                           "Case 1b term_current");
                CHECK_TRUE(std::abs(st.resistance_ohm - ref.c1_nl_r) <= 1.0e-10, "Case 1b R");
                CHECK_TRUE(st.last_newton_iterations == ref.c1_nl_newton_iters, "Case 1b Newton iters");
            }
        }

        // 1c. Zero-bias V_- = V_+ = 0.25 V
        {
            BackendGuard bg;
            if (!create_pillar_backend(pil, gpu, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                return false;
            }
            const auto bar = make_barrier_desc(false, false, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                               FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
            if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.25, 0.25, false, false, 1u)) return false;

            fullmag_fem_mtj_tunnel_transport_state_v1 st{};
            init_mtj_prefix(st);
            CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &st),
                         "Case 1c query");
            std::vector<double> pot(30), dphi(4);
            CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                             bg.ptr, pot.data(), pot.size(), dphi.data(), dphi.size()),
                         "Case 1c copy");
            for (double v : pot) {
                CHECK_TRUE(std::abs(v - 0.25) <= 1.0e-14, "Case 1c constant phi=0.25");
            }
            for (double dp : dphi) {
                CHECK_TRUE(std::abs(dp) <= 1.0e-14, "Case 1c zero dphi");
            }
            CHECK_TRUE(std::abs(st.current_a) <= 1.0e-15, "Case 1c zero current");
            CHECK_TRUE(std::abs(st.terminal_current_a) <= 1.0e-15, "Case 1c zero term current");
        }
    }

    // -------------------------------------------------------------------------
    // Case 2: Split-Interface Demag (CUDSS) + IEC + EB + Dynamic VCMA + STT
    // -------------------------------------------------------------------------
    {
        {
            auto air = CoupledAirboxSetup::build();
            BackendGuard bg;
            if (!air.create_and_configure(gpu, true, false, bg)) return false;

            fullmag_fem_mtj_interfaces_state_v1 ist{};
            init_mtj_prefix(ist);
            CHECK_STATUS(fullmag_fem_mtj_query_interfaces_state_v1(bg.ptr, &ist),
                         "Case 2 query interfaces");
            CHECK_TRUE(ist.ipma_m_dependent_nonvariational == 1,
                       "Case 2 ipma_m_dependent_nonvariational == 1");

            fullmag_fem_step_stats stats{};
            for (int step = 0; step < 5; ++step) {
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats),
                             "Case 2 step");
            }
            std::vector<double> m(44 * 3), pot(44), dphi(2);
            CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                             bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m.data(), m.size()),
                         "Case 2 copy M");
            fullmag_fem_mtj_tunnel_transport_state_v1 tst{};
            init_mtj_prefix(tst);
            CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &tst),
                         "Case 2 query tunnel");
            CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                             bg.ptr, pot.data(), pot.size(), dphi.data(), dphi.size()),
                         "Case 2 copy pot");
            CHECK_TRUE(tst.max_stt_torque_per_s > 0.0, "Case 2 nonzero STT torque");
            if (!verify_against_ref) {
                std::memcpy(ref.c2_m, m.data(), sizeof(double) * 44 * 3);
                std::memcpy(ref.c2_dphi, dphi.data(), sizeof(double) * 2);
                ref.c2_current = tst.current_a;
                ref.c2_max_stt_torque = tst.max_stt_torque_per_s;
                ref.c2_total_energy_j = stats.total_energy_joules;
            } else {
                CHECK_TRUE(max_abs_diff(m.data(), ref.c2_m, 44 * 3) <= 1.0e-11, "Case 2 m parity");
                CHECK_TRUE(max_abs_diff(dphi.data(), ref.c2_dphi, 2) <= 1.0e-11, "Case 2 dphi parity");
                CHECK_TRUE(std::abs(tst.current_a - ref.c2_current) <= 1.0e-11, "Case 2 current");
                CHECK_TRUE(std::abs(tst.max_stt_torque_per_s - ref.c2_max_stt_torque) <=
                               1.0e-10 * std::max(1.0, std::abs(ref.c2_max_stt_torque)),
                           "Case 2 STT torque parity");
                CHECK_TRUE(std::abs(stats.total_energy_joules - ref.c2_total_energy_j) <= 1.0e-11,
                           "Case 2 total_energy_joules parity");
            }
        }
        {
            auto air = CoupledAirboxSetup::build();
            BackendGuard bg;
            if (!air.create_and_configure(gpu, false, false, bg)) return false;
            fullmag_fem_step_stats stats{};
            for (int step = 0; step < 2; ++step) {
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats),
                             "Case 2b step");
            }
            std::vector<double> m(44 * 3);
            CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                             bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m.data(), m.size()),
                         "Case 2b copy M");
            if (!verify_against_ref) {
                std::memcpy(ref.c2_noreact_m, m.data(), sizeof(double) * 44 * 3);
            } else {
                CHECK_TRUE(max_abs_diff(m.data(), ref.c2_noreact_m, 44 * 3) <= 1.0e-11,
                           "Case 2b reaction_on_ref=0 parity");
            }
        }
    }

    // -------------------------------------------------------------------------
    // Case 3: Circuit DAE + Lock-in + Field-Line + Rectenna + Dynamic Oersted
    // -------------------------------------------------------------------------
    {
        SymmetricSplitPillar pil = build_symmetric_split_pillar();

        // 3a. FOUR_TERMINAL linear + C_pad + RF + lock-in
        {
            BackendGuard bg;
            if (!create_pillar_backend(pil, gpu, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                return false;
            }
            const auto bar = make_barrier_desc(false, true, 1u, FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR,
                                               0.0, FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
            if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.0, 0.0, true, false, 0u)) return false;
            auto cc = make_four_terminal_circuit_cfg(0.12, 0.08);
            CHECK_STATUS(fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc), "Case 3a circuit");

            fullmag_fem_step_stats stats{};
            for (int step = 0; step < 8; ++step) {
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats), "Case 3a step");
            }
            std::vector<double> m(30 * 3), pot(30), dphi(4);
            CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                             bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m.data(), m.size()),
                         "Case 3a M");
            CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                             bg.ptr, pot.data(), pot.size(), dphi.data(), dphi.size()),
                         "Case 3a pot");
            fullmag_mtj_circuit_stage_state_v1 cst{};
            fullmag_mtj_electrical_observables_v1 obs{};
            init_mtj_prefix(cst);
            init_mtj_prefix(obs);
            double r_p_ref = 0.0;
            CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                             bg.ptr, &cst, &obs, &r_p_ref),
                         "Case 3a obs");
            if (!verify_against_ref) {
                std::memcpy(ref.c3a_m, m.data(), sizeof(double) * 30 * 3);
                std::memcpy(ref.c3a_pot, pot.data(), sizeof(double) * 30);
                std::memcpy(ref.c3a_dphi, dphi.data(), sizeof(double) * 4);
                ref.c3a_v_mtj = cst.v_mtj_v;
                ref.c3a_i_mtj = cst.i_mtj_a;
                ref.c3a_v_c_pad = cst.v_c_pad_v;
                ref.c3a_lockin_num = cst.lockin_v_dc_acc;
                ref.c3a_lockin_ip = cst.lockin_in_phase_acc;
                ref.c3a_lockin_q = cst.lockin_quad_acc;
                ref.c3a_lockin_w = cst.lockin_weight_s;
                ref.c3a_sd_v_dc = obs.spin_diode_rectified_voltage_v;
                ref.c3a_sd_sens = obs.spin_diode_sensitivity_v_per_w;
                ref.c3a_r_p_ref = r_p_ref;
            } else {
                CHECK_TRUE(max_abs_diff(m.data(), ref.c3a_m, 30 * 3) <= 1.0e-10, "Case 3a m");
                CHECK_TRUE(max_abs_diff(pot.data(), ref.c3a_pot, 30) <= 1.0e-10, "Case 3a pot");
                CHECK_TRUE(max_abs_diff(dphi.data(), ref.c3a_dphi, 4) <= 1.0e-10, "Case 3a dphi");
                CHECK_TRUE(std::abs(cst.v_mtj_v - ref.c3a_v_mtj) <= 1.0e-10, "Case 3a v_mtj");
                CHECK_TRUE(std::abs(cst.i_mtj_a - ref.c3a_i_mtj) <= 1.0e-10, "Case 3a i_mtj");
                CHECK_TRUE(std::abs(cst.v_c_pad_v - ref.c3a_v_c_pad) <= 1.0e-10, "Case 3a v_c_pad");
                CHECK_TRUE(std::abs(cst.lockin_v_dc_acc - ref.c3a_lockin_num) <= 1.0e-10,
                           "Case 3a lockin_v_dc_acc");
                CHECK_TRUE(std::abs(cst.lockin_in_phase_acc - ref.c3a_lockin_ip) <= 1.0e-10,
                           "Case 3a lockin_in_phase_acc");
                CHECK_TRUE(std::abs(cst.lockin_quad_acc - ref.c3a_lockin_q) <= 1.0e-10,
                           "Case 3a lockin_quad_acc");
                CHECK_TRUE(std::abs(cst.lockin_weight_s - ref.c3a_lockin_w) <= 1.0e-14,
                           "Case 3a lockin_weight");
                CHECK_TRUE(std::abs(obs.spin_diode_rectified_voltage_v - ref.c3a_sd_v_dc) <= 1.0e-10,
                           "Case 3a spin_diode_v_dc");
                CHECK_TRUE(std::abs(obs.spin_diode_sensitivity_v_per_w - ref.c3a_sd_sens) <=
                               1.0e-10 * std::max(1.0, std::abs(ref.c3a_sd_sens)),
                           "Case 3a spin_diode_sens");
                CHECK_TRUE(std::abs(r_p_ref - ref.c3a_r_p_ref) <= 1.0e-10, "Case 3a r_p_ref");
            }
        }

        // 3b. TWO_TERMINAL_WITH_FL (ideal_bias_tee=1) + nonlinear BDR + Oersted + field_line_h_basis
        {
            BackendGuard bg;
            if (!create_pillar_backend(pil, gpu, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                return false;
            }
            const auto bar = make_barrier_desc(true, true, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                               FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
            if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.0, 0.0, true, false, 0u)) return false;

            std::vector<double> fl_basis(30u * 3u, 0.0);
            for (std::size_t i = 0; i < 30u; ++i) {
                fl_basis[3u * i + 1u] = 2.0e6;
            }
            fullmag_fem_mtj_circuit_config_v1 cc{};
            init_mtj_prefix(cc, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE | FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER);
            init_mtj_prefix(cc.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
            cc.base.topology = FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL;
            cc.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
            cc.base.rf_enabled = 1u;
            cc.base.z0_ohm = 50.0;
            cc.base.r_series_ohm = 10.0;
            cc.base.c_pad_f = 5.0e-15;
            cc.base.l_field_line_h = 1.0e-11;
            cc.base.bias_tee_c_f = 1.0e-12;
            cc.base.bias_tee_l_h = 1.0e-9;
            cc.base.dc_bias_si = 0.08;
            cc.base.rf_v_th_peak_v = 0.05;
            cc.base.rf_frequency_hz = 3.0e9;
            cc.ideal_bias_tee = 1u;
            cc.lockin_enabled = 1u;
            cc.newton_max_iters = 24u;
            cc.newton_tol_v = 1.0e-12;
            cc.lockin_window_start_s = 0.0;
            cc.lockin_window_end_s = 1.0e100;
            cc.fl_ext_current_a = 1.2e-3;
            cc.oersted_enabled = 1u;
            cc.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
            cc.field_line_h_basis_xyz = fl_basis.data();
            cc.field_line_h_basis_len = fl_basis.size();
            cc.refresh_effective_fields = 1u;
            CHECK_STATUS(fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc), "Case 3b circuit");

            fullmag_fem_step_stats stats{};
            for (int step = 0; step < 4; ++step) {
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats), "Case 3b step");
            }
            std::vector<double> m(30 * 3), pot(30), dphi(4);
            CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                             bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m.data(), m.size()),
                         "Case 3b M");
            CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                             bg.ptr, pot.data(), pot.size(), dphi.data(), dphi.size()),
                         "Case 3b pot");
            fullmag_mtj_circuit_stage_state_v1 cst{};
            init_mtj_prefix(cst);
            CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                             bg.ptr, &cst, nullptr, nullptr),
                         "Case 3b obs");
            if (!verify_against_ref) {
                std::memcpy(ref.c3b_m, m.data(), sizeof(double) * 30 * 3);
                std::memcpy(ref.c3b_pot, pot.data(), sizeof(double) * 30);
                std::memcpy(ref.c3b_dphi, dphi.data(), sizeof(double) * 4);
                ref.c3b_v_mtj = cst.v_mtj_v;
                ref.c3b_i_mtj = cst.i_mtj_a;
                ref.c3b_i_fl = cst.i_field_line_a;
                ref.c3b_v_c_pad = cst.v_c_pad_v;
            } else {
                CHECK_TRUE(max_abs_diff(m.data(), ref.c3b_m, 30 * 3) <= 1.0e-10, "Case 3b m");
                CHECK_TRUE(max_abs_diff(pot.data(), ref.c3b_pot, 30) <= 1.0e-10, "Case 3b pot");
                CHECK_TRUE(max_abs_diff(dphi.data(), ref.c3b_dphi, 4) <= 1.0e-10, "Case 3b dphi");
                CHECK_TRUE(std::abs(cst.v_mtj_v - ref.c3b_v_mtj) <= 1.0e-10, "Case 3b v_mtj");
                CHECK_TRUE(std::abs(cst.i_mtj_a - ref.c3b_i_mtj) <= 1.0e-10, "Case 3b i_mtj");
                CHECK_TRUE(std::abs(cst.i_field_line_a - ref.c3b_i_fl) <= 1.0e-10, "Case 3b i_fl");
                CHECK_TRUE(std::abs(cst.v_c_pad_v - ref.c3b_v_c_pad) <= 1.0e-10, "Case 3b v_c_pad");
            }
        }

        // 3c. SERIES_RECTENNA + dynamic SEMI_INFINITE_Z Oersted
        {
            BackendGuard bg;
            if (!create_pillar_backend(pil, gpu, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                return false;
            }
            const auto bar = make_barrier_desc(false, true, 1u, FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR,
                                               0.0, FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
            if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.0, 0.0, true, false, 0u)) return false;

            fullmag_fem_mtj_circuit_config_v1 cc{};
            init_mtj_prefix(cc, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE | FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER);
            init_mtj_prefix(cc.base, FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
            cc.base.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
            cc.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_CURRENT;
            cc.base.rf_enabled = 1u;
            cc.base.has_r_load = 1u;
            cc.base.z0_ohm = 50.0;
            cc.base.r_series_ohm = 15.0;
            cc.base.r_load_ohm = 1000.0;
            cc.base.bias_tee_c_f = 2.0e-12;
            cc.base.bias_tee_l_h = 10.0e-9;
            cc.base.dc_bias_si = 2.0e-4;
            cc.base.rf_v_th_peak_v = 0.08;
            cc.base.rf_frequency_hz = 2.0e9;
            cc.newton_max_iters = 24u;
            cc.newton_tol_v = 1.0e-12;
            cc.lockin_window_start_s = 0.0;
            cc.lockin_window_end_s = 1.0e100;
            cc.oersted_enabled = 1u;
            cc.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
            cc.refresh_effective_fields = 1u;
            CHECK_STATUS(fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc), "Case 3c circuit");

            fullmag_fem_step_stats stats{};
            for (int step = 0; step < 4; ++step) {
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats), "Case 3c step");
            }
            std::vector<double> m(30 * 3), heff(30 * 3);
            CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                             bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m.data(), m.size()),
                         "Case 3c M");
            CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                             bg.ptr, FULLMAG_FEM_OBSERVABLE_H_EFF, heff.data(), heff.size()),
                         "Case 3c H_eff");
            fullmag_mtj_circuit_stage_state_v1 cst{};
            init_mtj_prefix(cst);
            CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                             bg.ptr, &cst, nullptr, nullptr),
                         "Case 3c obs");
            if (!verify_against_ref) {
                std::memcpy(ref.c3c_m, m.data(), sizeof(double) * 30 * 3);
                std::memcpy(ref.c3c_heff, heff.data(), sizeof(double) * 30 * 3);
                ref.c3c_v_mtj = cst.v_mtj_v;
                ref.c3c_i_mtj = cst.i_mtj_a;
                ref.c3c_i_fl = cst.i_field_line_a;
            } else {
                CHECK_TRUE(max_abs_diff(m.data(), ref.c3c_m, 30 * 3) <= 1.0e-10, "Case 3c m");
                CHECK_TRUE(max_abs_diff(heff.data(), ref.c3c_heff, 30 * 3) <=
                               1.0e-8 * std::max(1.0, stats.max_effective_field_amplitude),
                           "Case 3c H_eff");
                CHECK_TRUE(std::abs(cst.v_mtj_v - ref.c3c_v_mtj) <= 1.0e-10, "Case 3c v_mtj");
                CHECK_TRUE(std::abs(cst.i_mtj_a - ref.c3c_i_mtj) <= 1.0e-10, "Case 3c i_mtj");
                CHECK_TRUE(std::abs(cst.i_field_line_a - ref.c3c_i_fl) <= 1.0e-10, "Case 3c i_fl");
            }
        }

        // 3c-extra GPU physics probe: Ampère RHR, C4 symmetry, polarity negation, Zeeman invariance
        if (gpu) {
            auto run_oersted_probe = [&](double v_m, double v_p, bool enable_oe,
                                         std::vector<double> &out_h,
                                         fullmag_fem_step_stats &out_st,
                                         double &out_i) -> bool {
                BackendGuard bg;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-13, nullptr, true, bg)) {
                    return false;
                }
                const auto bar = make_barrier_desc(false, false, 1u, FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR,
                                                   0.0, FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
                // Equal parallel conductance across all facets for azimuthal symmetry check:
                fullmag_mtj_tunnel_barrier_desc_v1 sym_bar = bar;
                sym_bar.g_ap_s_per_m2 = sym_bar.g_p_s_per_m2;
                if (enable_oe) {
                    if (!attach_pillar_tunnel(bg.ptr, pil, sym_bar, v_m, v_p, false, false, 0u)) return false;
                    fullmag_fem_mtj_circuit_config_v1 oe{};
                    init_mtj_prefix(oe, FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER);
                    oe.oersted_enabled = 1u;
                    oe.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
                    oe.refresh_effective_fields = 1u;
                    CHECK_STATUS(fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &oe), "Case 3c RHR oe");
                } else {
                    if (!attach_pillar_tunnel(bg.ptr, pil, sym_bar, v_m, v_p, false, false, 1u)) return false;
                }
                CHECK_STATUS(fullmag_fem_backend_snapshot_stats(bg.ptr, &out_st), "Case 3c RHR stats");
                out_h.assign(30u * 3u, 0.0);
                CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                                 bg.ptr, FULLMAG_FEM_OBSERVABLE_H_EFF, out_h.data(), out_h.size()),
                             "Case 3c RHR copy H_eff");
                fullmag_fem_mtj_tunnel_transport_state_v1 tst{};
                init_mtj_prefix(tst);
                CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &tst),
                             "Case 3c RHR query");
                out_i = tst.current_a;
                return true;
            };
            std::vector<double> h_off, h_pos, h_neg;
            fullmag_fem_step_stats st_off{}, st_pos{}, st_neg{};
            double i_off = 0.0, i_pos = 0.0, i_neg = 0.0;
            if (!run_oersted_probe(0.4, 0.0, false, h_off, st_off, i_off) ||
                !run_oersted_probe(0.4, 0.0, true, h_pos, st_pos, i_pos) ||
                !run_oersted_probe(0.0, 0.4, true, h_neg, st_neg, i_neg)) {
                return false;
            }
            CHECK_TRUE(i_pos > 0.0, "Case 3c RHR positive current");
            CHECK_TRUE(std::abs(i_neg + i_pos) <= 1.0e-12 * i_pos + 1.0e-20, "Case 3c reverse polarity");
            CHECK_TRUE(std::abs(st_pos.external_energy_joules - st_off.external_energy_joules) <= 1.0e-30,
                       "Case 3c Zeeman energy invariant under Oersted");
            CHECK_TRUE(std::abs(st_pos.total_energy_joules - st_off.total_energy_joules) <= 1.0e-30,
                       "Case 3c total energy invariant under Oersted");
            auto dH = [&](uint32_t layer, uint32_t local, uint32_t comp) {
                const std::size_t idx = (static_cast<std::size_t>(layer) * 5u + local) * 3u + comp;
                return h_pos[idx] - h_off[idx];
            };
            const double dh1_y = dH(3u, 1u, 1u);
            const double dh2_x = dH(3u, 2u, 0u);
            const double dh3_y = dH(3u, 3u, 1u);
            const double dh4_x = dH(3u, 4u, 0u);
            CHECK_TRUE(dh1_y > 10.0, "Case 3c Ampère RHR positive Hy at (+R,0)");
            CHECK_TRUE(std::abs(dh2_x + dh1_y) <= 1.0e-10 * dh1_y + 1.0e-8, "Case 3c C4 (0,+R)");
            CHECK_TRUE(std::abs(dh3_y + dh1_y) <= 1.0e-10 * dh1_y + 1.0e-8, "Case 3c C4 (-R,0)");
            CHECK_TRUE(std::abs(dh4_x - dh1_y) <= 1.0e-10 * dh1_y + 1.0e-8, "Case 3c C4 (0,-R)");
            CHECK_TRUE(std::abs(dH(3u, 1u, 0u)) <= 1.0e-6, "Case 3c zero radial Hx");
            CHECK_TRUE(std::abs(dH(3u, 1u, 2u)) <= 1.0e-6, "Case 3c zero axial Hz");
            for (std::size_t k = 0; k < h_pos.size(); ++k) {
                CHECK_TRUE(std::abs((h_neg[k] - h_off[k]) + (h_pos[k] - h_off[k])) <=
                               1.0e-10 * std::abs(h_pos[k] - h_off[k]) + 1.0e-8,
                           "Case 3c polarity negation");
            }
        }
    }

    // -------------------------------------------------------------------------
    // Case 4: GPU Warm-Step Zero-Copy & Execution Receipt Audit (GPU only)
    // -------------------------------------------------------------------------
    if (gpu) {
        auto air = CoupledAirboxSetup::build();
        BackendGuard bg;
        if (!air.create_and_configure(true, true, true, bg)) return false;

        auto cc = make_four_terminal_circuit_cfg(0.12, 0.08);
        cc.oersted_enabled = 1u;
        cc.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
        CHECK_STATUS(fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc), "Case 4 circuit");

        fullmag_fem_step_stats stats{};
        CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats), "Case 4 warmup step");

        fullmag_fem_transfer_audit audit0{};
        CHECK_STATUS(fullmag_fem_backend_get_transfer_audit(bg.ptr, &audit0), "Case 4 audit before");

        for (int s = 0; s < 5; ++s) {
            CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats), "Case 4 warm step");
        }

        fullmag_fem_transfer_audit audit1{};
        CHECK_STATUS(fullmag_fem_backend_get_transfer_audit(bg.ptr, &audit1), "Case 4 audit after");

        CHECK_TRUE(audit1.hot_loop_h2d_bytes == audit0.hot_loop_h2d_bytes, "Case 4 hot H2D == 0");
        CHECK_TRUE(audit1.hot_loop_compute_h2d_bytes == audit0.hot_loop_compute_h2d_bytes,
                   "Case 4 compute H2D == 0");
        CHECK_TRUE(audit1.hot_loop_compute_d2h_bytes == audit0.hot_loop_compute_d2h_bytes,
                   "Case 4 compute D2H == 0");
        CHECK_TRUE(audit1.hot_loop_compute_host_sync_count == audit0.hot_loop_compute_host_sync_count,
                   "Case 4 compute host sync == 0");
        CHECK_TRUE(audit1.hot_loop_exchange_h2d_bytes == audit0.hot_loop_exchange_h2d_bytes,
                   "Case 4 exchange H2D == 0");
        CHECK_TRUE(audit1.hot_loop_exchange_d2h_bytes == audit0.hot_loop_exchange_d2h_bytes,
                   "Case 4 exchange D2H == 0");
        CHECK_TRUE(
            (audit1.hot_loop_d2h_bytes - audit0.hot_loop_d2h_bytes) ==
                (audit1.hot_loop_control_scalar_d2h_bytes - audit0.hot_loop_control_scalar_d2h_bytes),
            "Case 4 hot D2H strictly control scalars");

        fullmag_fem_gpu_execution_receipt_v1 rec{};
        rec.abi_version = FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1;
        rec.struct_size = sizeof(rec);
        CHECK_STATUS(fullmag_fem_backend_gpu_execution_receipt_v1(bg.ptr, &rec), "Case 4 receipt");
        CHECK_TRUE(rec.execution_class == FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT,
                   "Case 4 DEVICE_RESIDENT");
        CHECK_TRUE(rec.fallback_count == 0u, "Case 4 fallback_count == 0");
        CHECK_TRUE((rec.executed_device_operator_mask & FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS) != 0u,
                   "Case 4 LOCAL_FIELDS device");
        CHECK_TRUE((rec.executed_device_operator_mask & FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES) != 0u,
                   "Case 4 DIRECT_TORQUES device");
        CHECK_TRUE(rec.executed_host_operator_mask == 0u, "Case 4 zero host operators");
        CHECK_TRUE(rec.hot_loop_compute_h2d_bytes == 0u &&
                       rec.hot_loop_compute_d2h_bytes == 0u &&
                       rec.hot_loop_compute_host_sync_count == 0u,
                   "Case 4 receipt zero warm compute transfers");
    }

    // -------------------------------------------------------------------------
    // Case 5: Transaction / Adaptive / Breakdown / Threshold / Non-Variational
    // -------------------------------------------------------------------------
    {
        SymmetricSplitPillar pil = build_symmetric_split_pillar();

        // 5b-2. CPU<->GPU RK45_DP54 parity at matched accepted dt = 2.0e-14
        {
            fullmag_fem_adaptive_config_v2 adp_match{};
            adp_match.abi_version = FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION;
            adp_match.struct_size = sizeof(adp_match);
            adp_match.base = {1.0e-6, 1.0e-6, 2.0e-14, 1.0e-15, 1.0e-10, 0.9, 5.0, 0.2, 12u};
            adp_match.has_max_spin_rotation = 0;
            adp_match.max_spin_rotation = 0.0;

            BackendGuard bg;
            if (!create_pillar_backend(pil, gpu, FULLMAG_FEM_INTEGRATOR_RK45_DP54,
                                       adp_match.base.dt_initial, &adp_match, true, bg)) {
                return false;
            }
            const auto bar = make_barrier_desc(true, true, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                               FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
            if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.0, 0.0, true, false, 0u)) return false;
            auto cc = make_four_terminal_circuit_cfg(0.18, 0.12);
            cc.base.rf_frequency_hz = 12.0e9;
            CHECK_STATUS_BE(bg.ptr, fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc), "Case 5b-2 circuit");

            fullmag_fem_step_stats stats{};
            CHECK_STATUS_BE(bg.ptr, fullmag_fem_backend_step(bg.ptr, adp_match.base.dt_initial, &stats),
                            "Case 5b-2 step");
            CHECK_TRUE(stats.rejected_attempts == 0u, "Case 5b-2 accepted on first try");
            CHECK_TRUE(std::abs(stats.dt_seconds - 2.0e-14) <= 1.0e-24, "Case 5b-2 matched dt");

            std::vector<double> m(30 * 3);
            CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                             bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m.data(), m.size()),
                         "Case 5b-2 copy M");
            fullmag_mtj_circuit_stage_state_v1 cst{};
            init_mtj_prefix(cst);
            CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                             bg.ptr, &cst, nullptr, nullptr),
                         "Case 5b-2 obs");
            if (!verify_against_ref) {
                std::memcpy(ref.c5b_m, m.data(), sizeof(double) * 30 * 3);
                ref.c5b_dt = stats.dt_seconds;
                ref.c5b_v_mtj = cst.v_mtj_v;
                ref.c5b_lockin_w = cst.lockin_weight_s;
                ref.c5b_rejected = stats.rejected_attempts;
            } else {
                CHECK_TRUE(max_abs_diff(m.data(), ref.c5b_m, 30 * 3) <= 1.0e-11, "Case 5b-2 m parity");
                CHECK_TRUE(std::abs(cst.v_mtj_v - ref.c5b_v_mtj) <= 1.0e-11, "Case 5b-2 v_mtj parity");
                CHECK_TRUE(std::abs(cst.lockin_weight_s - ref.c5b_lockin_w) <= 1.0e-14,
                           "Case 5b-2 lockin_weight parity");
            }
        }

        if (gpu) {
            // 5b-1. GPU adaptive RK45_DP54 forced retry rollback atomicity vs clean single step
            {
                fullmag_fem_adaptive_config_v2 adp{};
                adp.abi_version = FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION;
                adp.struct_size = sizeof(adp);
                adp.base = {1.0e-10, 1.0e-10, 5.0e-11, 1.0e-15, 1.0e-10, 0.9, 5.0, 0.2, 12u};
                adp.has_max_spin_rotation = 0;

                BackendGuard bg_retry;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK45_DP54,
                                           adp.base.dt_initial, &adp, true, bg_retry)) {
                    return false;
                }
                const auto bar = make_barrier_desc(true, true, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                                   FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
                if (!attach_pillar_tunnel(bg_retry.ptr, pil, bar, 0.0, 0.0, true, false, 0u)) return false;
                auto cc = make_four_terminal_circuit_cfg(0.18, 0.12);
                cc.base.rf_frequency_hz = 12.0e9;
                CHECK_STATUS_BE(bg_retry.ptr, fullmag_fem_mtj_configure_circuit_v1(bg_retry.ptr, &cc),
                                "Case 5b-1 retry circuit");
                fullmag_fem_step_stats st_retry{};
                CHECK_STATUS_BE(bg_retry.ptr,
                                fullmag_fem_backend_step(bg_retry.ptr, adp.base.dt_initial, &st_retry),
                                "Case 5b-1 retry step");
                CHECK_TRUE(st_retry.rejected_attempts >= 1u && st_retry.dt_seconds > 0.0,
                           "Case 5b-1 forced >=1 rejection");

                std::vector<double> m_retry(30 * 3);
                CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                                 bg_retry.ptr, FULLMAG_FEM_OBSERVABLE_M, m_retry.data(), m_retry.size()),
                             "Case 5b-1 copy m_retry");
                fullmag_mtj_circuit_stage_state_v1 cst_retry{};
                init_mtj_prefix(cst_retry);
                CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                                 bg_retry.ptr, &cst_retry, nullptr, nullptr),
                             "Case 5b-1 retry obs");
                CHECK_TRUE(std::abs(cst_retry.lockin_weight_s - st_retry.time_seconds) <= 1.0e-22,
                           "Case 5b-1 lockin_weight == accepted time_seconds");

                fullmag_fem_adaptive_config_v2 adp_clean = adp;
                adp_clean.base.dt_initial = st_retry.dt_seconds;
                BackendGuard bg_clean;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK45_DP54,
                                           adp_clean.base.dt_initial, &adp_clean, true, bg_clean)) {
                    return false;
                }
                if (!attach_pillar_tunnel(bg_clean.ptr, pil, bar, 0.0, 0.0, true, false, 0u)) return false;
                CHECK_STATUS_BE(bg_clean.ptr, fullmag_fem_mtj_configure_circuit_v1(bg_clean.ptr, &cc),
                                "Case 5b-1 clean circuit");
                fullmag_fem_step_stats st_clean{};
                CHECK_STATUS_BE(bg_clean.ptr,
                                fullmag_fem_backend_step(bg_clean.ptr, adp_clean.base.dt_initial, &st_clean),
                                "Case 5b-1 clean step");
                CHECK_TRUE(st_clean.rejected_attempts == 0u, "Case 5b-1 clean step 0 rejections");
                CHECK_TRUE(std::abs(st_clean.dt_seconds - st_retry.dt_seconds) <= 1.0e-24,
                           "Case 5b-1 clean dt matches");

                std::vector<double> m_clean(30 * 3);
                CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                                 bg_clean.ptr, FULLMAG_FEM_OBSERVABLE_M, m_clean.data(), m_clean.size()),
                             "Case 5b-1 copy m_clean");
                fullmag_mtj_circuit_stage_state_v1 cst_clean{};
                init_mtj_prefix(cst_clean);
                CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                                 bg_clean.ptr, &cst_clean, nullptr, nullptr),
                             "Case 5b-1 clean obs");

                CHECK_TRUE(max_abs_diff(m_retry.data(), m_clean.data(), 30 * 3) <= 1.0e-12,
                           "Case 5b-1 m retry vs clean");
                CHECK_TRUE(std::abs(cst_retry.v_mtj_v - cst_clean.v_mtj_v) <= 1.0e-12,
                           "Case 5b-1 v_mtj retry vs clean");
                CHECK_TRUE(std::abs(cst_retry.i_mtj_a - cst_clean.i_mtj_a) <= 1.0e-15,
                           "Case 5b-1 i_mtj retry vs clean");
                CHECK_TRUE(std::abs(cst_retry.lockin_v_dc_acc - cst_clean.lockin_v_dc_acc) <= 1.0e-20,
                           "Case 5b-1 lockin_v_dc_acc retry vs clean");
                CHECK_TRUE(std::abs(cst_retry.lockin_weight_s - cst_clean.lockin_weight_s) <= 1.0e-22,
                           "Case 5b-1 lockin_weight retry vs clean");
            }
        }

        if (gpu) {
            // 5a. Failure injection DuringFinalFieldRefresh -> exact tx rollback
            {
                BackendGuard bg;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                    return false;
                }
                const auto bar = make_barrier_desc(false, true, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                                   FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
                if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.0, 0.0, true, false, 0u)) return false;
                auto cc = make_four_terminal_circuit_cfg(0.15, 0.05);
                CHECK_STATUS(fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc), "Case 5a circuit");

                fullmag_fem_step_stats stats{};
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats), "Case 5a baseline step");

                std::vector<double> m0(30 * 3), pot0(30), dphi0(4);
                CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                                 bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m0.data(), m0.size()),
                             "Case 5a m0");
                CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                                 bg.ptr, pot0.data(), pot0.size(), dphi0.data(), dphi0.size()),
                             "Case 5a pot0");
                fullmag_fem_mtj_tunnel_transport_state_v1 tst0{};
                fullmag_mtj_circuit_stage_state_v1 cst0{};
                init_mtj_prefix(tst0);
                init_mtj_prefix(cst0);
                CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &tst0), "Case 5a tst0");
                CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                                 bg.ptr, &cst0, nullptr, nullptr),
                             "Case 5a cst0");

                bg.ptr->context.stepper.failure_injection.next =
                    fullmag::fem::RkStepFailurePoint::DuringFinalFieldRefresh;
                const int fail_st = fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats);
                bg.ptr->context.stepper.failure_injection.next =
                    fullmag::fem::RkStepFailurePoint::None;
                CHECK_TRUE(fail_st != FULLMAG_FEM_OK, "Case 5a injected failure fails");

                std::vector<double> m1(30 * 3), pot1(30), dphi1(4);
                CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                                 bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m1.data(), m1.size()),
                             "Case 5a m1");
                CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                                 bg.ptr, pot1.data(), pot1.size(), dphi1.data(), dphi1.size()),
                             "Case 5a pot1");
                fullmag_fem_mtj_tunnel_transport_state_v1 tst1{};
                fullmag_mtj_circuit_stage_state_v1 cst1{};
                init_mtj_prefix(tst1);
                init_mtj_prefix(cst1);
                CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &tst1), "Case 5a tst1");
                CHECK_STATUS(fullmag_fem_mtj_query_electrical_observables_v1(
                                 bg.ptr, &cst1, nullptr, nullptr),
                             "Case 5a cst1");

                CHECK_TRUE(max_abs_diff(m1.data(), m0.data(), 30 * 3) <= 1.0e-15, "Case 5a m rollback");
                CHECK_TRUE(max_abs_diff(pot1.data(), pot0.data(), 30) <= 1.0e-15, "Case 5a pot rollback");
                CHECK_TRUE(max_abs_diff(dphi1.data(), dphi0.data(), 4) <= 1.0e-15, "Case 5a dphi rollback");
                CHECK_TRUE(std::abs(cst1.v_mtj_v - cst0.v_mtj_v) <= 1.0e-15, "Case 5a v_mtj rollback");
                CHECK_TRUE(std::abs(cst1.lockin_weight_s - cst0.lockin_weight_s) <= 1.0e-15,
                           "Case 5a lockin_weight rollback");
                CHECK_TRUE(tst1.solve_count == tst0.solve_count, "Case 5a solve_count rollback");
            }

            // 5c. Breakdown ABORT_STAGE (mid-step via RF) vs WARN_AND_RECORD
            {
                BackendGuard bg;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-11, nullptr, true, bg)) {
                    return false;
                }
                const auto bar_abort = make_barrier_desc(false, true, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                                         FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE, 0.25);
                if (!attach_pillar_tunnel(bg.ptr, pil, bar_abort, 0.0, 0.0, true, false, 0u)) return false;

                fullmag_fem_mtj_circuit_config_v1 cc = make_four_terminal_circuit_cfg(0.05, 0.60);
                cc.base.rf_frequency_hz = 10.0e9;
                cc.base.rf_phase_rad = 0.0; // cos(0) = 1 -> configure sees C_pad=0 initially, wait: use sin via -pi/2!
                cc.base.rf_phase_rad = -0.5 * kPi; // at t=0 sin(0)=0 -> below 0.25V, then crosses > 0.25V in stage!
                CHECK_STATUS(fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc), "Case 5c abort circuit");

                std::vector<double> m0(30 * 3), pot0(30), dphi0(4);
                CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                                 bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m0.data(), m0.size()),
                             "Case 5c m0");
                CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                                 bg.ptr, pot0.data(), pot0.size(), dphi0.data(), dphi0.size()),
                             "Case 5c pot0");

                fullmag_fem_step_stats stats{};
                const int st_abort = fullmag_fem_backend_step(bg.ptr, 1.0e-11, &stats);
                CHECK_TRUE(st_abort != FULLMAG_FEM_OK, "Case 5c abort step fails");
                const char *err = fullmag_fem_backend_last_error(bg.ptr);
                CHECK_TRUE(err != nullptr &&
                               std::string(err).find("mtj_barrier_breakdown_exceeded") !=
                                   std::string::npos,
                           "Case 5c breakdown error message");

                std::vector<double> m1(30 * 3), pot1(30), dphi1(4);
                CHECK_STATUS(fullmag_fem_backend_copy_field_f64(
                                 bg.ptr, FULLMAG_FEM_OBSERVABLE_M, m1.data(), m1.size()),
                             "Case 5c m1");
                CHECK_STATUS(fullmag_fem_mtj_copy_tunnel_potential_v1(
                                 bg.ptr, pot1.data(), pot1.size(), dphi1.data(), dphi1.size()),
                             "Case 5c pot1");
                CHECK_TRUE(max_abs_diff(m1.data(), m0.data(), 30 * 3) <= 1.0e-15, "Case 5c m rollback");
                CHECK_TRUE(max_abs_diff(pot1.data(), pot0.data(), 30) <= 1.0e-15, "Case 5c pot rollback");
                CHECK_TRUE(max_abs_diff(dphi1.data(), dphi0.data(), 4) <= 1.0e-15, "Case 5c dphi rollback");
            }
            {
                BackendGuard bg;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                    return false;
                }
                const auto bar_warn = make_barrier_desc(false, false, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                                        FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 0.25);
                if (!attach_pillar_tunnel(bg.ptr, pil, bar_warn, 1.5, 0.0, false, false, 1u)) return false;
                fullmag_fem_step_stats stats{};
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 2.0e-12, &stats), "Case 5c warn step");
                fullmag_fem_mtj_tunnel_transport_state_v1 tst{};
                init_mtj_prefix(tst);
                CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &tst),
                             "Case 5c warn query");
                CHECK_TRUE(tst.breakdown_triggered == 1u &&
                               tst.breakdown_warning_count >= 1u &&
                               tst.breakdown_ratio > 1.0,
                           "Case 5c breakdown warning recorded");
            }

            // 5d. FULLMAG_MTJ_REFRESH_MAG_THRESHOLD on BOTH linear and nonlinear barriers
            for (int nl = 0; nl <= 1; ++nl) {
                BackendGuard bg;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK4, 1.0e-15, nullptr, false, bg)) {
                    return false;
                }
                const auto bar = make_barrier_desc(nl != 0, false, 1u, FULLMAG_MTJ_REFRESH_MAG_THRESHOLD,
                                                   0.5, FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE, 2.0);
                if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.2, 0.0, false, false, 1u)) return false;
                fullmag_fem_step_stats stats{};
                CHECK_STATUS(fullmag_fem_backend_step(bg.ptr, 1.0e-15, &stats), "Case 5d step");
                fullmag_fem_mtj_tunnel_transport_state_v1 tst{};
                init_mtj_prefix(tst);
                CHECK_STATUS(fullmag_fem_mtj_query_tunnel_transport_state_v1(bg.ptr, &tst), "Case 5d query");
                CHECK_TRUE(tst.solve_count == 1u, "Case 5d solve_count == 1");
                CHECK_TRUE(tst.cache_hit_count >= 3u, "Case 5d cache_hit_count >= 3");
            }

            // 5e. relax_step fails closed on BOTH direct-torque (ERR_UNAVAILABLE) and non-variational circuit/Oersted (ERR_INVALID)
            {
                BackendGuard bg;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                    return false;
                }
                const auto bar = make_barrier_desc(false, true, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                                   FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
                if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.2, 0.0, true, false, 1u)) return false;
                fullmag_fem_step_stats rstats{};
                const int relax_stt = fullmag_fem_backend_relax_step(
                    bg.ptr, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &rstats);
                CHECK_TRUE(relax_stt == FULLMAG_FEM_ERR_UNAVAILABLE,
                           "Case 5e relax_step with interface_stt fails with FULLMAG_FEM_ERR_UNAVAILABLE, got=" +
                               std::to_string(relax_stt));
            }
            {
                BackendGuard bg;
                if (!create_pillar_backend(pil, true, FULLMAG_FEM_INTEGRATOR_RK4, 2.0e-12, nullptr, true, bg)) {
                    return false;
                }
                const auto bar = make_barrier_desc(false, false, 1u, FULLMAG_MTJ_REFRESH_PER_RK_STAGE, 0.0,
                                                   FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD, 2.0);
                if (!attach_pillar_tunnel(bg.ptr, pil, bar, 0.0, 0.0, false, false, 0u)) return false;
                auto cc = make_four_terminal_circuit_cfg(0.2, 0.0);
                CHECK_STATUS_BE(bg.ptr, fullmag_fem_mtj_configure_circuit_v1(bg.ptr, &cc),
                                "Case 5e configure circuit");
                fullmag_fem_step_stats rstats{};
                const int relax_circ = fullmag_fem_backend_relax_step(
                    bg.ptr, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &rstats);
                CHECK_TRUE(relax_circ == FULLMAG_FEM_ERR_INVALID,
                           "Case 5e relax_step with circuit_enabled fails with FULLMAG_FEM_ERR_INVALID, got=" +
                               std::to_string(relax_circ));
            }
        }
    }

    return true;
}

}  // namespace

int main() {
#if !FULLMAG_HAS_CUDA_RUNTIME || !FULLMAG_HAS_MFEM_STACK || \
    !defined(FULLMAG_FEM_CUDSS_ENABLED) || !FULLMAG_FEM_CUDSS_ENABLED
    if (cuda_tests_required()) {
        print_fail("CUDA runtime, MFEM stack, or cuDSS not enabled in build.");
        return 1;
    }
    return 77;
#else
    int dev_count = 0;
    const cudaError_t cerr = cudaGetDeviceCount(&dev_count);
    if (cerr != cudaSuccess || dev_count <= 0) {
        if (cuda_tests_required()) {
            print_fail("No CUDA GPU device available.");
            return 1;
        }
        return 77;
    }

    std::fflush(nullptr);
    int fds[2]{-1, -1};
    if (::pipe(fds) != 0) {
        print_fail("pipe() failed");
        return 1;
    }
    const pid_t pid = ::fork();
    if (pid < 0) {
        ::close(fds[0]);
        ::close(fds[1]);
        print_fail("fork() failed");
        return 1;
    }
    if (pid == 0) {
        ::close(fds[0]);
        CpuParityRef ref{};
        const bool ok = run_suite(false, ref, false);
        if (ok) {
            const ssize_t n = ::write(fds[1], &ref, sizeof(ref));
            ::close(fds[1]);
            _exit(n == static_cast<ssize_t>(sizeof(ref)) ? 0 : 2);
        }
        ::close(fds[1]);
        _exit(1);
    }

    ::close(fds[1]);
    CpuParityRef ref{};
    std::size_t got = 0;
    uint8_t *dst = reinterpret_cast<uint8_t *>(&ref);
    while (got < sizeof(ref)) {
        const ssize_t n = ::read(fds[0], dst + got, sizeof(ref) - got);
        if (n <= 0) break;
        got += static_cast<std::size_t>(n);
    }
    ::close(fds[0]);

    int child_status = 0;
    if (::waitpid(pid, &child_status, 0) != pid ||
        !WIFEXITED(child_status) || WEXITSTATUS(child_status) != 0 ||
        got != sizeof(ref)) {
        print_fail("CPU reference child failed.");
        return 1;
    }

    if (!run_suite(true, ref, true)) {
        print_fail("GPU suite failed.");
        return 1;
    }

    std::cout << "[PASS] fem_mtj_gpu_tunnel_transport_contract\n";
    return 0;
#endif
}
