/*
 * M3.1c native FEM C++/C ABI contract tests for Tier-2 3D coupled (Phi, mu_s)
 * Valet-Fert + broken-H1 mortar (MixingConductanceSpinInterface + SML reservoir)
 * and optional 2A / 2B tunnel coupling on FEM CPU FP64 and FEM GPU cuDSS FP64.
 */

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"
#include "fullmag_fem_tier2_spin_transport.h"

#include "backend_handle.hpp"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#if !FULLMAG_HAS_MFEM_STACK

int main()
{
    fullmag_fem_tier2_spin_config_v1 cfg{};
    cfg.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    cfg.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    cfg.prefix.struct_size = static_cast<uint32_t>(sizeof(cfg));
    const int rc = fullmag_fem_tier2_configure_spin_transport_v1(nullptr, &cfg);
    if (rc != FULLMAG_FEM_ERR_INVALID) {
        std::fprintf(stderr, "FAIL: expected FULLMAG_FEM_ERR_INVALID for null handle\n");
        return 1;
    }
    fullmag_fem_backend dummy{};
    const int rc_unavail = fullmag_fem_tier2_configure_spin_transport_v1(&dummy, &cfg);
    if (rc_unavail != FULLMAG_FEM_ERR_UNAVAILABLE) {
        std::fprintf(stderr, "FAIL: expected FULLMAG_FEM_ERR_UNAVAILABLE for MFEM=OFF, got %d\n", rc_unavail);
        return 1;
    }
    std::printf("PASS: fem_tier2_spin_transport_contract (MFEM=OFF)\n");
    return 0;
}

#else

#include "context.hpp"
#include "cpu/mfem/integrators/rk_stage_rhs.hpp"
#include "cpu/mfem/interactions/stt.hpp"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/integrators/rk/rk_fsal_policy.hpp"
#endif

#include <algorithm>
#include <array>
#include <limits>
#include <string>
#include <utility>
#include <vector>

namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr double kGammaE = 1.76085963023e11;

bool cuda_tests_required()
{
    const char *req = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
    return req != nullptr && std::string(req) == "1";
}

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
    std::memset(&record, 0, sizeof(record));
    record.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    record.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    record.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
    record.prefix.required_features = features;
}

std::array<double, 3> norm3(std::array<double, 3> v)
{
    const double n = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
    return {v[0] / n, v[1] / n, v[2] / n};
}

struct BackendGuard {
    fullmag_fem_backend *ptr = nullptr;
    ~BackendGuard()
    {
        if (ptr != nullptr) {
            fullmag_fem_backend_destroy(ptr);
            ptr = nullptr;
        }
    }
};

struct SplitPillarFixture {
    double lx = 10.0e-9;
    double ly = 10.0e-9;
    double area = 0.5 * 10.0e-9 * 10.0e-9;
    double l1 = 5.0e-9;
    double l2 = 5.0e-9;

    std::vector<double> nodes_xyz;
    std::vector<uint32_t> cell_types;
    std::vector<uint32_t> cell_offsets;
    std::vector<uint32_t> cell_nodes;
    std::vector<uint64_t> cell_global_ordinals;
    std::vector<uint32_t> cell_markers;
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
    std::vector<uint32_t> bot_nodes;
    std::vector<uint32_t> top_nodes;
    std::vector<uint32_t> tie_pairs;

    std::vector<uint32_t> body_markers;
    std::vector<uint64_t> body_node_offsets;
    std::vector<uint32_t> body_node_indices;
    std::vector<uint32_t> pair_a;
    std::vector<uint32_t> pair_b;
    std::vector<double> pair_gap;
    std::vector<uint32_t> pair_state;
    fullmag_fem_mixed_body_certificate_v2 cert_v2{};

    fullmag_fem_mesh_desc mesh{};
};

void build_split_4prism(
    SplitPillarFixture &f,
    bool bottom_magnetic,
    double ms1,
    double ms2,
    double a1,
    double a2)
{
    f = SplitPillarFixture{};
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
    push_tri(f.l1);             // 6..8  (minus split interface)
    push_tri(f.l1);             // 9..11 (plus split interface)
    push_tri(f.l1 + 0.5 * f.l2);// 12..14
    push_tri(f.l1 + f.l2);      // 15..17

    f.cell_types.assign(4u, FULLMAG_FEM_CELL_PRISM6);
    f.cell_offsets = {0u, 6u, 12u, 18u, 24u};
    f.cell_nodes = {
        0u, 1u, 2u, 3u, 4u, 5u,
        3u, 4u, 5u, 6u, 7u, 8u,
        9u, 10u, 11u, 12u, 13u, 14u,
        12u, 13u, 14u, 15u, 16u, 17u,
    };
    f.cell_global_ordinals = {0u, 1u, 2u, 3u};
    f.cell_markers = {1u, 1u, 2u, 2u};
    f.ms_element_field = {ms1, ms1, ms2, ms2};
    f.a_element_field = {a1, a1, a2, a2};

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
    f.bot_nodes = {0u, 1u, 2u};
    f.top_nodes = {15u, 16u, 17u};
    f.tie_pairs = {6u, 9u, 7u, 10u, 8u, 11u};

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

    if (bottom_magnetic) {
        f.body_markers = {1u, 2u};
        f.body_node_offsets = {0u, 9u, 18u};
        f.body_node_indices = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u, 12u, 13u, 14u, 15u, 16u, 17u};
        f.pair_a = {0u};
        f.pair_b = {1u};
        f.pair_gap = {0.0};
        f.pair_state = {FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE};
    } else {
        f.body_markers = {2u};
        f.body_node_offsets = {0u, 9u};
        f.body_node_indices = {9u, 10u, 11u, 12u, 13u, 14u, 15u, 16u, 17u};
        f.pair_a.clear();
        f.pair_b.clear();
        f.pair_gap.clear();
        f.pair_state.clear();
    }

    f.cert_v2 = {};
    f.cert_v2.abi_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION;
    f.cert_v2.struct_size = sizeof(fullmag_fem_mixed_body_certificate_v2);
    f.cert_v2.body_count = static_cast<uint64_t>(f.body_markers.size());
    f.cert_v2.body_markers = f.body_markers.data();
    f.cert_v2.body_node_offsets = f.body_node_offsets.data();
    f.cert_v2.body_node_offsets_len = f.body_node_offsets.size();
    f.cert_v2.body_node_indices = f.body_node_indices.data();
    f.cert_v2.body_node_index_count = f.body_node_indices.size();
    f.cert_v2.pair_count = static_cast<uint64_t>(f.pair_a.size());
    f.cert_v2.pair_body_a = f.pair_a.empty() ? nullptr : f.pair_a.data();
    f.cert_v2.pair_body_b = f.pair_b.empty() ? nullptr : f.pair_b.data();
    f.cert_v2.pair_min_gap_m = f.pair_gap.empty() ? nullptr : f.pair_gap.data();
    f.cert_v2.pair_contact_state = f.pair_state.empty() ? nullptr : f.pair_state.data();
}

void build_continuous_5prism_2b(
    SplitPillarFixture &f,
    double t_mgo,
    double ms1,
    double ms2,
    double a1,
    double a2)
{
    f = SplitPillarFixture{};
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
    const double z_top1 = f.l1;
    const double z_bot2 = f.l1 + t_mgo;
    push_tri(0.0);              // 0..2
    push_tri(0.5 * f.l1);       // 3..5
    push_tri(z_top1);           // 6..8  (RL top face)
    push_tri(z_bot2);           // 9..11 (FL bot face)
    push_tri(z_bot2 + 0.5 * f.l2);// 12..14
    push_tri(z_bot2 + f.l2);    // 15..17

    f.cell_types.assign(5u, FULLMAG_FEM_CELL_PRISM6);
    f.cell_offsets = {0u, 6u, 12u, 18u, 24u, 30u};
    f.cell_nodes = {
        0u, 1u, 2u, 3u, 4u, 5u,
        3u, 4u, 5u, 6u, 7u, 8u,
        6u, 7u, 8u, 9u, 10u, 11u, // elem 2 = volumetric 2B barrier slab
        9u, 10u, 11u, 12u, 13u, 14u,
        12u, 13u, 14u, 15u, 16u, 17u,
    };
    f.cell_global_ordinals = {0u, 1u, 2u, 3u, 4u};
    f.cell_markers = {1u, 1u, 3u, 2u, 2u};
    f.ms_element_field = {ms1, ms1, 0.0, ms2, ms2};
    f.a_element_field = {a1, a1, 0.0, a2, a2};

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
    push_tri_facet(15u, 16u, 17u, 2u);
    push_quad_facet(0u, 1u, 4u, 3u, 4u);
    push_quad_facet(1u, 2u, 5u, 4u, 4u);
    push_quad_facet(2u, 0u, 3u, 5u, 4u);
    push_quad_facet(3u, 4u, 7u, 6u, 4u);
    push_quad_facet(4u, 5u, 8u, 7u, 4u);
    push_quad_facet(5u, 3u, 6u, 8u, 4u);
    push_quad_facet(6u, 7u, 10u, 9u, 4u);
    push_quad_facet(7u, 8u, 11u, 10u, 4u);
    push_quad_facet(8u, 6u, 9u, 11u, 4u);
    push_quad_facet(9u, 10u, 13u, 12u, 4u);
    push_quad_facet(10u, 11u, 14u, 13u, 4u);
    push_quad_facet(11u, 9u, 12u, 14u, 4u);
    push_quad_facet(12u, 13u, 16u, 15u, 4u);
    push_quad_facet(13u, 14u, 17u, 16u, 4u);
    push_quad_facet(14u, 12u, 15u, 17u, 4u);
    f.facet_offsets.push_back(static_cast<uint32_t>(f.facet_nodes.size()));

    f.minus_facet_nodes = {6u, 7u, 8u};
    f.plus_facet_nodes = {9u, 10u, 11u};
    f.bot_nodes = {0u, 1u, 2u};
    f.top_nodes = {15u, 16u, 17u};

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
    f.body_node_offsets = {0u, 9u, 18u};
    f.body_node_indices = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u, 12u, 13u, 14u, 15u, 16u, 17u};
    f.pair_a = {0u};
    f.pair_b = {1u};
    f.pair_gap = {t_mgo};
    f.pair_state = {FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED};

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
    f.cert_v2.pair_contact_state = f.pair_state.data();
}

bool create_backend(
    const SplitPillarFixture &f,
    const std::vector<double> &m0,
    const std::vector<uint32_t> &nm_markers,
    bool has_split_cert,
    bool gpu,
    fullmag_fem_integrator integrator,
    double alpha,
    double dt_s,
    BackendGuard &bg)
{
    fullmag_fem_plan_desc plan{};
    plan.mesh = f.mesh;
    plan.material = {1.0e6, 1.5e-11, alpha, 2.211e5};
    plan.fe_order = 1u;
    plan.hmax = 10.0e-9;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = integrator;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.dt_seconds = dt_s;
    plan.ms_element_field = f.ms_element_field.data();
    plan.ms_element_field_len = f.ms_element_field.size();
    plan.a_element_field = f.a_element_field.data();
    plan.a_element_field_len = f.a_element_field.size();
    plan.use_consistent_mass = 0;
    plan.eager_initial_effective_field = 1;
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;
    plan.gpu_device_index = gpu ? 0 : -1;
    plan.mfem_device_string = gpu ? "cuda" : "cpu";

    fullmag_fem_plan_desc_v2 v2{};
    v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    v2.struct_size = sizeof(v2);
    v2.base = plan;

    fullmag_fem_plan_desc_v3 v3{};
    v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    v3.struct_size = sizeof(v3);
    v3.base = v2;
    v3.mixed_body_certificate_v2 = has_split_cert ? &f.cert_v2 : nullptr;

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

    bg.ptr = fullmag_fem_backend_create_v6_with_mtj_ties_v1(
        &v5,
        nullptr,
        nm_markers.empty() ? nullptr : nm_markers.data(),
        nm_markers.size(),
        f.tie_pairs.empty() ? nullptr : f.tie_pairs.data(),
        f.tie_pairs.size() / 2u);
    if (bg.ptr == nullptr) {
        if (gpu && !cuda_tests_required()) {
            return false;
        }
        const char *err = fullmag_fem_backend_last_error(nullptr);
        std::fprintf(stderr, "FAIL: backend create failed (gpu=%d): %s\n", gpu ? 1 : 0, err ? err : "(null)");
        std::exit(1);
    }
    if (gpu) {
        const int st = fullmag_fem_backend_set_gpu_execution_request_v1(
            bg.ptr, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE);
        if (st != FULLMAG_FEM_OK) {
            if (!cuda_tests_required()) {
                return false;
            }
            fail("set STRICT_DEVICE failed on GPU backend");
        }
    }
    return true;
}

fullmag_fem_tier2_element_material_v1 make_nm_material()
{
    fullmag_fem_tier2_element_material_v1 m{};
    m.sigma_spm = 5.0e6;
    m.sigma_parallel_spm = 5.0e6;
    m.sigma_perpendicular_spm = 5.0e6;
    m.sigma_ahe_spm = 0.0;
    m.sigma_s_spm = 4.0e6;
    m.polarization_p = 0.0;
    m.theta_sh = 0.12;
    m.inv_2_lambda_sf_sq = 0.5 / (12.0e-9 * 12.0e-9);
    m.inv_2_lambda_j_sq = 0.0;
    m.inv_2_lambda_phi_sq = 0.0;
    m.ms_apm = 0.0;
    m.is_magnetic = 0u;
    m.is_torque_target = 0u;
    return m;
}

fullmag_fem_tier2_element_material_v1 make_fm_material(double ms, uint32_t torque_target)
{
    fullmag_fem_tier2_element_material_v1 m{};
    m.sigma_spm = 2.0e6;
    m.sigma_parallel_spm = 2.15e6;
    m.sigma_perpendicular_spm = 1.95e6;
    m.sigma_ahe_spm = 4.0e4;
    m.sigma_s_spm = 1.6e6;
    m.polarization_p = 0.48;
    m.theta_sh = 0.02;
    m.inv_2_lambda_sf_sq = 0.5 / (10.0e-9 * 10.0e-9);
    m.inv_2_lambda_j_sq = 0.5 / (2.0e-9 * 2.0e-9);
    m.inv_2_lambda_phi_sq = 0.5 / (1.5e-9 * 1.5e-9);
    m.ms_apm = ms;
    m.is_magnetic = 1u;
    m.is_torque_target = torque_target;
    return m;
}

void test_broken_h1_mixing_sml_cpu_gpu_parity_and_residency()
{
    SplitPillarFixture f;
    const double ms_fl = 1.0e6;
    build_split_4prism(f, false, 0.0, ms_fl, 0.0, 1.5e-11);

    std::vector<double> m0(18u * 3u, 0.0);
    for (size_t i = 0u; i < 9u; ++i) {
        m0[3u * i + 2u] = 1.0; // NM dummy normal vector
    }
    for (size_t i = 9u; i < 18u; ++i) {
        const double x = f.nodes_xyz[3u * i + 0u] / f.lx;
        const auto mv = norm3({0.25 + 0.15 * x, 0.78, 0.55 - 0.10 * x});
        m0[3u * i + 0u] = mv[0];
        m0[3u * i + 1u] = mv[1];
        m0[3u * i + 2u] = mv[2];
    }

    const std::array<fullmag_fem_tier2_element_material_v1, 4> elem_mats = {{
        make_nm_material(),
        make_nm_material(),
        make_fm_material(ms_fl, 1u),
        make_fm_material(ms_fl, 1u),
    }};

    fullmag_fem_tier2_mixing_interface_desc_v1 mix{};
    init_prefix(mix, FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR | FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR);
    mix.facet_count = 1u;
    mix.has_sml_reservoir = 1u;
    mix.is_torque_target_f = 1u;
    mix.minus_facet_nodes = f.minus_facet_nodes.data();
    mix.plus_facet_nodes = f.plus_facet_nodes.data();
    mix.normal_n_to_f[2] = 1.0;
    mix.g_up_spm2 = 1.8e14;
    mix.g_down_spm2 = 0.6e14;
    mix.g_r_spm2 = 4.2e14;
    mix.g_i_spm2 = 0.7e14;
    mix.sml_g_n_spm2 = 1.2e14;
    mix.sml_g_f_spm2 = 0.9e14;
    mix.sml_g_lattice_spm2 = 0.8e14;

    std::vector<uint32_t> charge_dir_nodes = {0u, 1u, 2u, 15u, 16u, 17u};
    std::vector<double> charge_dir_vals = {0.20, 0.20, 0.20, 0.0, 0.0, 0.0};
    std::vector<uint32_t> spin_dir_nodes = {0u, 1u, 2u, 15u, 16u, 17u};
    std::vector<double> spin_dir_vals(18u, 0.0);

    auto run_lane = [&](bool gpu,
                        std::vector<double> &out_phi,
                        std::vector<double> &out_mu,
                        std::vector<double> &out_tg,
                        std::vector<double> &out_m_after,
                        fullmag_fem_tier2_spin_state_v1 &out_state,
                        fullmag_fem_tier2_interface_obs_v1 &out_iface) -> bool {
        BackendGuard bg;
        if (!create_backend(f, m0, {1u}, true, gpu, FULLMAG_FEM_INTEGRATOR_RK45_DP54, 0.02, 2.0e-13, bg)) {
            return false;
        }
        fullmag_fem_tier2_spin_config_v1 cfg{};
        init_prefix(
            cfg,
            FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR |
                FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR |
                (gpu ? FULLMAG_FEM_TIER2_FEAT_STRICT_GPU : 0u));
        cfg.execution_lane =
            gpu ? FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE : FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE;
        cfg.element_count = 4u;
        cfg.mixing_interface_count = 1u;
        cfg.charge_dirichlet_node_count = static_cast<uint32_t>(charge_dir_nodes.size());
        cfg.spin_dirichlet_node_count = static_cast<uint32_t>(spin_dir_nodes.size());
        cfg.apply_torque_in_rk = 1u;
        cfg.element_materials = elem_mats.data();
        cfg.mixing_interfaces = &mix;
        cfg.tunnel_coupling = nullptr;
        cfg.charge_dirichlet_nodes = charge_dir_nodes.data();
        cfg.charge_dirichlet_values_v = charge_dir_vals.data();
        cfg.spin_dirichlet_nodes = spin_dir_nodes.data();
        cfg.spin_dirichlet_values_v = spin_dir_vals.data();
        cfg.gamma_e_rad_per_s_t = kGammaE;
        cfg.linear_rel_tol = 1.0e-11;
        cfg.linear_max_iters = 2000u;

        const int cfg_rc = fullmag_fem_tier2_configure_spin_transport_v1(bg.ptr, &cfg);
        if (cfg_rc == FULLMAG_FEM_ERR_UNAVAILABLE && gpu && !cuda_tests_required()) {
            return false;
        }
        if (cfg_rc != FULLMAG_FEM_OK) {
            const char *err = fullmag_fem_backend_last_error(bg.ptr);
            std::fprintf(stderr, "FAIL: configure tier2 (gpu=%d) rc=%d err=%s\n", gpu ? 1 : 0, cfg_rc, err ? err : "");
            std::exit(1);
        }

        // Verify FSAL disabled cleanly for Tier-2
        if (gpu) {
#if FULLMAG_HAS_CUDA_RUNTIME
            check(!fullmag::fem::gpu_rk_rhs_allows_fsal_k0_reuse(bg.ptr->context), "GPU FSAL must stay disabled for Tier-2");
#endif
        } else {
            check(!bg.ptr->context.stepper.workspace.fsal_valid, "CPU FSAL must start disabled for Tier-2");
        }

        // Relaxation must fail closed with non-variational Tier-2 active
        fullmag_fem_step_stats rstats{};
        const int rel_rc = fullmag_fem_backend_relax_step(
            bg.ptr, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &rstats);
        check(rel_rc != FULLMAG_FEM_OK, "PGBB relaxation must fail closed when Tier-2 transport is enabled");

        fullmag_fem_transfer_audit audit0{};
        check(fullmag_fem_backend_get_transfer_audit(bg.ptr, &audit0) == FULLMAG_FEM_OK, "audit0");

        // Run 3 RK45 steps without touching host queries in the hot loop
        for (int s = 0; s < 3; ++s) {
            fullmag_fem_step_stats stats{};
            const int step_rc = fullmag_fem_backend_step(bg.ptr, 2.0e-13, &stats);
            if (step_rc != FULLMAG_FEM_OK) {
                const char *err = fullmag_fem_backend_last_error(bg.ptr);
                std::fprintf(stderr, "FAIL: tier2 RK step %d failed (gpu=%d): %s\n", s, gpu ? 1 : 0, err ? err : "");
                std::exit(1);
            }
        }

        if (!gpu) {
            // A snapshot must solve at the observed state using an independent
            // session, even if the cached torque is stale.
            auto &ctx = bg.ptr->context;
            auto &transport = ctx.tier2_spin_transport;
            const auto session = transport.session;
            const auto solve_count = transport.solve_count;
            const auto torque = transport.torque_g_xyz_per_s;
            fullmag_fem_step_stats snapshot{};
            check(fullmag_fem_backend_snapshot_stats(bg.ptr, &snapshot) == FULLMAG_FEM_OK,
                  "tier2 snapshot");
            fullmag::fem::SttWorkspace scratch;
            fullmag::fem::prepare_stt_workspace(
                scratch, ctx.state.m_xyz.size(), ctx.mesh.n_nodes);
            std::vector<double> rhs;
            double expected_max = 0.0;
            fullmag::fem::compose_rk_rhs_from_fields(
                ctx, ctx.state.m_xyz, ctx.effective_field.h_xyz, ctx.state.current_time,
                scratch, rhs, expected_max);
            check_near_rel(snapshot.max_rhs_amplitude, expected_max, 1.0e-8, 1.0e-8,
                           "tier2 snapshot includes current torque");
            check(transport.session == session && transport.solve_count == solve_count &&
                      transport.torque_g_xyz_per_s == torque,
                  "tier2 snapshot preserves live session and cached outputs");
            std::fill(transport.torque_g_xyz_per_s.begin(), transport.torque_g_xyz_per_s.end(), 0.0);
            fullmag_fem_step_stats stale_snapshot{};
            check(fullmag_fem_backend_snapshot_stats(bg.ptr, &stale_snapshot) == FULLMAG_FEM_OK,
                  "tier2 snapshot with stale cached torque");
            check_near_rel(stale_snapshot.max_rhs_amplitude, snapshot.max_rhs_amplitude,
                           1.0e-8, 1.0e-8, "tier2 snapshot resamples instead of using stale torque");
            check(transport.session == session && transport.solve_count == solve_count &&
                      std::all_of(transport.torque_g_xyz_per_s.begin(),
                                  transport.torque_g_xyz_per_s.end(),
                                  [](double value) { return value == 0.0; }),
                  "tier2 snapshot restores stale cache without changing live session");
            transport.torque_g_xyz_per_s = torque;
        }

        if (gpu) {
            fullmag_fem_transfer_audit audit1{};
            check(fullmag_fem_backend_get_transfer_audit(bg.ptr, &audit1) == FULLMAG_FEM_OK, "audit1");
            check(audit1.hot_loop_compute_h2d_bytes == audit0.hot_loop_compute_h2d_bytes,
                  "GPU Tier-2 hot loop must have zero compute H2D bytes");
            check(audit1.hot_loop_compute_d2h_bytes == audit0.hot_loop_compute_d2h_bytes,
                  "GPU Tier-2 hot loop must have zero compute D2H bytes");
            check(audit1.hot_loop_compute_host_sync_count == audit0.hot_loop_compute_host_sync_count,
                  "GPU Tier-2 hot loop must have zero compute host syncs");

            fullmag_fem_gpu_execution_receipt_v1 rec{};
            rec.abi_version = FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1;
            rec.struct_size = sizeof(rec);
            check(fullmag_fem_backend_gpu_execution_receipt_v1(bg.ptr, &rec) == FULLMAG_FEM_OK, "gpu receipt");
            check(rec.execution_class == FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT, "Tier-2 GPU receipt DEVICE_RESIDENT");
            check(rec.fallback_count == 0u, "Tier-2 GPU zero fallbacks");
            check((rec.executed_device_operator_mask & FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES) != 0u,
                  "Tier-2 GPU DIRECT_TORQUES device bit");
        } else {
            check(!bg.ptr->context.stepper.workspace.fsal_valid, "CPU FSAL must stay disabled after Tier-2 RK45 steps");
        }

        init_prefix(out_state);
        out_iface = {};
        if (fullmag_fem_tier2_query_spin_transport_state_v1(bg.ptr, &out_state, &out_iface, 1u) != FULLMAG_FEM_OK) {
            const char *err = fullmag_fem_backend_last_error(bg.ptr);
            std::fprintf(stderr, "FAIL: query tier2 (gpu=%d): %s\n", gpu ? 1 : 0, err ? err : "");
            std::exit(1);
        }
        check(out_state.enabled == 1u && out_state.last_converged == 1u, "tier2 query converged");
        check(out_state.solve_count >= 18u, "tier2 evaluated at every RK45 stage across 3 steps");
        check(out_state.max_onsager_asymmetry < 1.0e-12, "Onsager symmetry < 1e-12");
        check(out_iface.flux_balance_abs_error_a < 1.0e-12, "SML+mixing flux conservation < 1e-12 A");
        check(out_iface.sml_surface_power_w > 0.0, "SML surface power dissipation > 0");
        check(out_state.torque_balance_rel_error < 1.0e-10, "nodal W_i torque balance < 1e-10");
        check(out_state.max_torque_per_s > 1.0e6, "spin torque must be nonzero");

        out_phi.assign(18u, 0.0);
        out_mu.assign(54u, 0.0);
        out_tg.assign(54u, 0.0);
        out_m_after.assign(54u, 0.0);
        check(fullmag_fem_tier2_copy_fields_v1(
                  bg.ptr, out_phi.data(), out_phi.size(), out_mu.data(), out_mu.size(), out_tg.data(), out_tg.size()) ==
                  FULLMAG_FEM_OK,
              "copy tier2 fields");
        check(fullmag_fem_backend_copy_field_f64(bg.ptr, FULLMAG_FEM_OBSERVABLE_M, out_m_after.data(), out_m_after.size()) ==
                  FULLMAG_FEM_OK,
              "copy final m");
        return true;
    };

    std::vector<double> cpu_phi, cpu_mu, cpu_tg, cpu_m;
    fullmag_fem_tier2_spin_state_v1 cpu_st{};
    fullmag_fem_tier2_interface_obs_v1 cpu_if{};
    check(run_lane(false, cpu_phi, cpu_mu, cpu_tg, cpu_m, cpu_st, cpu_if), "CPU lane must succeed");
    check(cpu_st.resolved_on_gpu == 0u, "CPU state resolved_on_gpu == 0");

    std::vector<double> gpu_phi, gpu_mu, gpu_tg, gpu_m;
    fullmag_fem_tier2_spin_state_v1 gpu_st{};
    fullmag_fem_tier2_interface_obs_v1 gpu_if{};
    if (run_lane(true, gpu_phi, gpu_mu, gpu_tg, gpu_m, gpu_st, gpu_if)) {
        check(gpu_st.resolved_on_gpu == 1u, "GPU state resolved_on_gpu == 1");
        check(std::string(gpu_st.resolved_solver) == "fem_charge_spin_broken_h1_cudss_cuda_v1",
              "GPU resolved_solver mismatch");
        check_near_rel(gpu_st.total_charge_current_a, cpu_st.total_charge_current_a, 1.0e-10, 1.0e-22, "CPU vs GPU total current");
        check_near_rel(gpu_if.sml_surface_power_w, cpu_if.sml_surface_power_w, 1.0e-10, 1.0e-25, "CPU vs GPU SML power");
        for (size_t i = 0u; i < 18u; ++i) {
            check_near_rel(gpu_phi[i], cpu_phi[i], 1.0e-10, 1.0e-12, "CPU vs GPU Phi");
        }
        for (size_t i = 0u; i < 54u; ++i) {
            check_near_rel(gpu_mu[i], cpu_mu[i], 1.0e-10, 1.0e-12, "CPU vs GPU mu_s");
            check_near_rel(gpu_tg[i], cpu_tg[i], 1.0e-10, 1.0e-5, "CPU vs GPU torque_G");
            check_near_rel(gpu_m[i], cpu_m[i], 1.0e-10, 1.0e-12, "CPU vs GPU 3-step RK45 m");
        }
        std::printf("PASS: Test 1 Tier-2 Mixing+SML CPU/GPU parity & zero hot-loop transfers (I=%.6e A)\n", cpu_st.total_charge_current_a);
    } else {
        std::printf("PASS: Test 1 Tier-2 Mixing+SML CPU (GPU skipped because CUDA not required)\n");
    }
}

void test_tier2_2a_vs_2b_1d_parity()
{
    const double t_mgo = 1.0e-9;
    const double ms1 = 1.1e6;
    const double ms2 = 1.0e6;
    const double g_p = 1.25e11;
    const double g_ap = 5.0e10;
    const double p_t = 0.55;

    SplitPillarFixture f2a, f2b;
    build_split_4prism(f2a, true, ms1, ms2, 1.5e-11, 1.5e-11);
    build_continuous_5prism_2b(f2b, t_mgo, ms1, ms2, 1.5e-11, 1.5e-11);

    std::vector<double> m0(18u * 3u, 0.0);
    const auto m_rl = norm3({1.0, 0.0, 0.0});
    const auto m_fl = norm3({0.4, 0.85, 0.33});
    for (size_t i = 0u; i < 9u; ++i) {
        m0[3u * i + 0u] = m_rl[0];
        m0[3u * i + 1u] = m_rl[1];
        m0[3u * i + 2u] = m_rl[2];
    }
    for (size_t i = 9u; i < 18u; ++i) {
        m0[3u * i + 0u] = m_fl[0];
        m0[3u * i + 1u] = m_fl[1];
        m0[3u * i + 2u] = m_fl[2];
    }

    auto make_cond_fm = [](double sigma, double ms, double p) {
        fullmag_fem_tier2_element_material_v1 m{};
        m.sigma_spm = sigma;
        m.sigma_parallel_spm = sigma;
        m.sigma_perpendicular_spm = sigma;
        m.sigma_ahe_spm = 0.0;
        m.sigma_s_spm = sigma;
        m.polarization_p = p;
        m.theta_sh = 0.0;
        m.inv_2_lambda_sf_sq = 0.5 / (10.0e-9 * 10.0e-9);
        m.inv_2_lambda_j_sq = 0.5 / (2.0e-9 * 2.0e-9);
        m.inv_2_lambda_phi_sq = 0.5 / (1.5e-9 * 1.5e-9);
        m.ms_apm = ms;
        m.is_magnetic = 1u;
        m.is_torque_target = 1u;
        return m;
    };
    const std::array<fullmag_fem_tier2_element_material_v1, 4> mats2a = {{
        make_cond_fm(4.0e6, ms1, 0.40),
        make_cond_fm(4.0e6, ms1, 0.40),
        make_cond_fm(3.0e6, ms2, 0.45),
        make_cond_fm(3.0e6, ms2, 0.45),
    }};
    const fullmag_fem_tier2_element_material_v1 mat_bar_empty{};
    const std::array<fullmag_fem_tier2_element_material_v1, 5> mats2b = {{
        mats2a[0], mats2a[1], mat_bar_empty, mats2a[2], mats2a[3]
    }};

    const std::vector<uint32_t> charge_dir_nodes = {0u, 1u, 2u, 15u, 16u, 17u};
    const std::vector<double> charge_dir_vals = {0.30, 0.30, 0.30, 0.0, 0.0, 0.0};
    const std::vector<uint32_t> spin_dir_nodes = {0u, 1u, 2u, 15u, 16u, 17u};
    const std::vector<double> spin_dir_vals(18u, 0.0);
    const uint32_t bar_elem = 2u;
    const uint32_t bar_facet = 0u;

    for (uint32_t spin_mode : {FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED, FULLMAG_FEM_TIER2_TUNNEL_SPIN_INSULATING}) {
        auto eval_case = [&](bool is_2b,
                             bool gpu,
                             std::vector<double> &phi_out,
                             std::vector<double> &mu_out,
                             double &current_out) -> bool {
            const auto &fx = is_2b ? f2b : f2a;
            const std::vector<uint32_t> nm = is_2b ? std::vector<uint32_t>{3u} : std::vector<uint32_t>{};
            BackendGuard bg;
            if (!create_backend(fx, m0, nm, true, gpu, FULLMAG_FEM_INTEGRATOR_RK4, 0.02, 2.0e-13, bg)) {
                return false;
            }
            fullmag_fem_tier2_tunnel_coupling_desc_v1 tun{};
            init_prefix(tun, FULLMAG_FEM_TIER2_FEAT_TUNNEL_BARRIER | (gpu ? FULLMAG_FEM_TIER2_FEAT_STRICT_GPU : 0u));
            tun.mode = is_2b ? FULLMAG_FEM_TIER2_TUNNEL_VOLUMETRIC_2B : FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A;
            tun.spin_coupling_mode = spin_mode;
            tun.facet_count = 1u;
            tun.barrier_element_count = is_2b ? 1u : 0u;
            tun.minus_facet_nodes = fx.minus_facet_nodes.data();
            tun.plus_facet_nodes = fx.plus_facet_nodes.data();
            tun.barrier_element_indices = is_2b ? &bar_elem : nullptr;
            tun.barrier_element_to_facet = is_2b ? &bar_facet : nullptr;
            tun.g_p_spm2 = g_p;
            tun.g_ap_spm2 = g_ap;
            tun.barrier_thickness_m = is_2b ? t_mgo : 0.0;
            tun.polarization_t = p_t;

            fullmag_fem_tier2_spin_config_v1 cfg{};
            init_prefix(cfg, FULLMAG_FEM_TIER2_FEAT_TUNNEL_BARRIER | (gpu ? FULLMAG_FEM_TIER2_FEAT_STRICT_GPU : 0u));
            cfg.execution_lane = gpu ? FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE : FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE;
            cfg.element_count = is_2b ? 5u : 4u;
            cfg.mixing_interface_count = 0u;
            cfg.charge_dirichlet_node_count = static_cast<uint32_t>(charge_dir_nodes.size());
            cfg.spin_dirichlet_node_count = static_cast<uint32_t>(spin_dir_nodes.size());
            cfg.apply_torque_in_rk = 1u;
            cfg.element_materials = is_2b ? mats2b.data() : mats2a.data();
            cfg.mixing_interfaces = nullptr;
            cfg.tunnel_coupling = &tun;
            cfg.charge_dirichlet_nodes = charge_dir_nodes.data();
            cfg.charge_dirichlet_values_v = charge_dir_vals.data();
            cfg.spin_dirichlet_nodes = spin_dir_nodes.data();
            cfg.spin_dirichlet_values_v = spin_dir_vals.data();
            cfg.gamma_e_rad_per_s_t = kGammaE;
            cfg.linear_rel_tol = 1.0e-10;
            cfg.linear_max_iters = 2000u;

            const int rc = fullmag_fem_tier2_configure_spin_transport_v1(bg.ptr, &cfg);
            if (rc == FULLMAG_FEM_ERR_UNAVAILABLE && gpu && !cuda_tests_required()) {
                return false;
            }
            check(rc == FULLMAG_FEM_OK, "2A/2B configure");
            fullmag_fem_tier2_spin_state_v1 st{};
            init_prefix(st);
            check(fullmag_fem_tier2_evaluate_spin_transport_v1(bg.ptr, 0.0, &st, nullptr, 0u) == FULLMAG_FEM_OK, "2A/2B eval");
            current_out = st.total_charge_current_a;
            phi_out.assign(18u, 0.0);
            mu_out.assign(54u, 0.0);
            check(fullmag_fem_tier2_copy_fields_v1(
                      bg.ptr, phi_out.data(), phi_out.size(), mu_out.data(), mu_out.size(), nullptr, 0u) == FULLMAG_FEM_OK,
                  "2A/2B copy");
            return true;
        };

        std::vector<double> phi2a, mu2a, phi2b, mu2b, phi2bg, mu2bg;
        double i2a = 0.0, i2b = 0.0, i2bg = 0.0;
        check(eval_case(false, false, phi2a, mu2a, i2a), "2A CPU");
        check(eval_case(true, false, phi2b, mu2b, i2b), "2B CPU");
        const double tol = (spin_mode == FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED) ? 1.0e-10 : 1.0e-7;
        check_near_rel(i2b, i2a, tol, 1.0e-22, "Tier-2 2A vs 2B CPU current");
        for (size_t i = 0u; i < 18u; ++i) {
            check_near_rel(phi2b[i], phi2a[i], tol, 1.0e-10, "Tier-2 2A vs 2B CPU Phi");
        }
        for (size_t i = 0u; i < 54u; ++i) {
            check_near_rel(mu2b[i], mu2a[i], tol, 1.0e-11, "Tier-2 2A vs 2B CPU mu_s");
        }
        if (eval_case(true, true, phi2bg, mu2bg, i2bg)) {
            check_near_rel(i2bg, i2b, 1.0e-10, 1.0e-22, "Tier-2 2B CPU vs GPU current");
            for (size_t i = 0u; i < 54u; ++i) {
                check_near_rel(mu2bg[i], mu2b[i], 1.0e-10, 1.0e-11, "Tier-2 2B CPU vs GPU mu_s");
            }
        }
    }
    std::printf("PASS: Test 2 Tier-2 2A vs 2B 1D parity (polarized & insulating, CPU/GPU)\n");
}

void test_fail_closed_gates()
{
    SplitPillarFixture f;
    build_split_4prism(f, false, 0.0, 1.0e6, 0.0, 1.5e-11);
    std::vector<double> m0(18u * 3u, 0.0);
    for (size_t i = 0u; i < 18u; ++i) {
        m0[3u * i + 2u] = 1.0;
    }

    BackendGuard bg;
    check(create_backend(f, m0, {1u}, true, false, FULLMAG_FEM_INTEGRATOR_RK4, 0.02, 1.0e-13, bg), "fail-closed backend");

    std::array<fullmag_fem_tier2_element_material_v1, 4> mats = {{
        make_nm_material(),
        make_nm_material(),
        make_fm_material(1.0e6, 1u),
        make_fm_material(1.0e6, 1u),
    }};

    fullmag_fem_tier2_mixing_interface_desc_v1 mix{};
    init_prefix(mix, FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR | FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR);
    mix.facet_count = 1u;
    mix.has_sml_reservoir = 1u;
    mix.is_torque_target_f = 1u;
    mix.minus_facet_nodes = f.minus_facet_nodes.data();
    mix.plus_facet_nodes = f.plus_facet_nodes.data();
    mix.normal_n_to_f[2] = 1.0;
    mix.g_up_spm2 = 1.0e14;
    mix.g_down_spm2 = 0.5e14;
    mix.g_r_spm2 = 3.0e14;
    mix.sml_g_n_spm2 = 1.0e14;
    mix.sml_g_f_spm2 = 1.0e14;
    mix.sml_g_lattice_spm2 = 0.5e14;

    const std::vector<uint32_t> charge_nodes = {0u, 1u, 2u, 15u, 16u, 17u};
    const std::vector<double> charge_vals = {0.1, 0.1, 0.1, 0.0, 0.0, 0.0};
    const std::vector<uint32_t> spin_nodes = {0u, 1u, 2u, 15u, 16u, 17u};
    const std::vector<double> spin_vals(18u, 0.0);

    fullmag_fem_tier2_spin_config_v1 base_cfg{};
    init_prefix(base_cfg);
    base_cfg.execution_lane = FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE;
    base_cfg.element_count = 4u;
    base_cfg.mixing_interface_count = 1u;
    base_cfg.charge_dirichlet_node_count = 6u;
    base_cfg.spin_dirichlet_node_count = 6u;
    base_cfg.apply_torque_in_rk = 1u;
    base_cfg.element_materials = mats.data();
    base_cfg.mixing_interfaces = &mix;
    base_cfg.charge_dirichlet_nodes = charge_nodes.data();
    base_cfg.charge_dirichlet_values_v = charge_vals.data();
    base_cfg.spin_dirichlet_nodes = spin_nodes.data();
    base_cfg.spin_dirichlet_values_v = spin_vals.data();
    base_cfg.gamma_e_rad_per_s_t = kGammaE;
    base_cfg.linear_rel_tol = 1.0e-12;
    base_cfg.linear_max_iters = 2000u;

    // 1. Bad prefix
    {
        auto bad = base_cfg;
        bad.prefix.struct_size = 16u;
        check(fullmag_fem_tier2_configure_spin_transport_v1(bg.ptr, &bad) == FULLMAG_FEM_ERR_INVALID, "reject bad prefix");
    }
    // 2. Schur complement violation (P=0.95 with sigma=sigma_par=sigma_perp=2e6, sigma_s=1.6e6 => 2*1.6 - 0.9025*4 < 0)
    {
        auto bad_mats = mats;
        bad_mats[2].polarization_p = 0.95;
        auto bad = base_cfg;
        bad.element_materials = bad_mats.data();
        check(fullmag_fem_tier2_configure_spin_transport_v1(bg.ptr, &bad) == FULLMAG_FEM_ERR_INVALID, "reject Schur violation");
    }
    // 3. SML G_lattice <= 0
    {
        auto bad_mix = mix;
        bad_mix.sml_g_lattice_spm2 = 0.0;
        auto bad = base_cfg;
        bad.mixing_interfaces = &bad_mix;
        check(fullmag_fem_tier2_configure_spin_transport_v1(bg.ptr, &bad) == FULLMAG_FEM_ERR_INVALID, "reject sml_g_lattice <= 0");
    }
    // 4. Non-split nodes (minus == plus)
    {
        std::vector<uint32_t> same_nodes = {6u, 7u, 8u};
        auto bad_mix = mix;
        bad_mix.minus_facet_nodes = same_nodes.data();
        bad_mix.plus_facet_nodes = same_nodes.data();
        auto bad = base_cfg;
        bad.mixing_interfaces = &bad_mix;
        check(fullmag_fem_tier2_configure_spin_transport_v1(bg.ptr, &bad) == FULLMAG_FEM_ERR_INVALID, "reject unsplit interface");
    }
    // 5. Spin nullspace (no spin Dirichlet, inv_2_lambda_sf_sq = 0, no SML)
    {
        auto no_sf_mats = mats;
        for (auto &m : no_sf_mats) {
            m.inv_2_lambda_sf_sq = 0.0;
        }
        auto no_sml_mix = mix;
        no_sml_mix.has_sml_reservoir = 0u;
        auto bad = base_cfg;
        bad.element_materials = no_sf_mats.data();
        bad.mixing_interfaces = &no_sml_mix;
        bad.spin_dirichlet_node_count = 0u;
        bad.spin_dirichlet_nodes = nullptr;
        bad.spin_dirichlet_values_v = nullptr;
        check(fullmag_fem_tier2_configure_spin_transport_v1(bg.ptr, &bad) == FULLMAG_FEM_ERR_INVALID, "reject spin nullspace");
    }
    std::printf("PASS: Test 3 Tier-2 fail-closed ABI & physics gates\n");
}

} // namespace

int main()
{
    test_broken_h1_mixing_sml_cpu_gpu_parity_and_residency();
    test_tier2_2a_vs_2b_1d_parity();
    test_fail_closed_gates();
    std::printf("PASS: fem_tier2_spin_transport_contract\n");
    return 0;
}

#endif
