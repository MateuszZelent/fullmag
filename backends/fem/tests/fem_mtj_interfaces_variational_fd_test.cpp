/*
 * Native C++ variational finite-difference & certificate v3 contract test
 * for M2.1 FEM MTJ surface/interface interactions (RKKY IEC, Exchange Bias,
 * iPMA + VCMA with BarrierVoltageView, tapered frustum prism6, touching conformal
 * sharp-Ms jump, and CPU<->GPU parity).
 */

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/integrators/rk_step_failure_injection.hpp"
#include "cpu/mfem/interactions/exchange_bias.hpp"
#include "cpu/mfem/interactions/interfacial_anisotropy.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"

#include <algorithm>
#include <array>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <sys/types.h>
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

void check_near_rel(double actual, double expected, double rel_tol, double abs_tol, const char *label)
{
    const double scale = std::abs(expected);
    const double diff = std::abs(actual - expected);
    if (diff > std::max(abs_tol, rel_tol * scale) || !std::isfinite(actual) || !std::isfinite(expected)) {
        std::fprintf(
            stderr,
            "FAIL (%s): actual=%.17g expected=%.17g diff=%.17g\n",
            label,
            actual,
            expected,
            diff);
        std::exit(1);
    }
}

bool require_cuda_tests_env()
{
    const char *raw = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
    return raw != nullptr && std::strcmp(raw, "1") == 0;
}

bool has_usable_cuda_device()
{
#if FULLMAG_HAS_CUDA_RUNTIME
    int count = 0;
    if (cudaGetDeviceCount(&count) != cudaSuccess || count <= 0) {
        return false;
    }
    return true;
#else
    return false;
#endif
}

template <typename T>
inline void init_mtj_prefix(T &record)
{
    record.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    record.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    record.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
}

struct TaperedSpacerStackFixture {
    // 12 nodes:
    // Body 0 (marker 1, FL, prism6 z in [0, 2e-9], slight frustum taper 0.82 at top):
    //   bottom tri vertices 0,1,2; top tri vertices 3,4,5 (area at z=2e-9 differs from z=0!)
    // Spacer (marker 0, nonmagnetic barrier prism6 spanning vertices 3,4,5 -> 6,7,8)
    // Body 1 (marker 2, RL, prism6 z in [3e-9, 6e-9], vertices 6,7,8 -> 9,10,11)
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

    std::vector<double> ms_element;
    std::vector<double> a_element;
    std::vector<double> ms_node;
    std::vector<double> a_node;

    std::vector<uint32_t> body_markers;
    std::vector<uint32_t> body_material_basis;
    std::vector<uint64_t> body_node_offsets;
    std::vector<uint32_t> body_node_indices;
    std::vector<uint32_t> spacer_kind;
    std::vector<uint32_t> spacer_lower;
    std::vector<uint32_t> spacer_upper;
    std::vector<uint64_t> spacer_elem_offsets;
    std::vector<uint32_t> spacer_elem_indices;
    std::vector<uint32_t> pair_a;
    std::vector<uint32_t> pair_b;
    std::vector<double> pair_gap;
    std::vector<uint32_t> pair_state;
    std::vector<uint64_t> pair_shared;
    std::vector<uint32_t> pair_spacer;
    std::vector<uint32_t> pair_iface;

    std::vector<uint32_t> minus_iface_nodes;
    std::vector<uint32_t> plus_iface_nodes;
    std::vector<uint32_t> top_eb_nodes;
    std::vector<double> iface_areas;
    std::vector<fullmag_fem_mixed_body_interface_v3_desc> ifaces;
    fullmag_fem_mixed_body_certificate_v3 cert{};
    fullmag_fem_mesh_desc mesh{};
};

void build_tapered_spacer_stack(TaperedSpacerStackFixture &f, bool closed_exterior = false)
{
    const double lx = 20.0e-9;
    const double ly = 15.0e-9;
    const double cx = 0.5 * lx;
    const double cy = 0.5 * ly;
    auto push_scaled_tri = [&](double z, double scale) {
        const std::array<std::array<double, 2>, 3> base = {{
            {0.0, 0.0},
            {lx, 0.0},
            {0.15 * lx, ly},
        }};
        for (const auto &p : base) {
            f.nodes_xyz.push_back(cx + scale * (p[0] - cx));
            f.nodes_xyz.push_back(cy + scale * (p[1] - cy));
            f.nodes_xyz.push_back(z);
        }
    };
    push_scaled_tri(0.0, 1.0);     // 0,1,2
    push_scaled_tri(2.0e-9, 0.85); // 3,4,5 (tapered frustum top of FL)
    push_scaled_tri(3.0e-9, 0.85); // 6,7,8 (matched interface on RL bottom)
    push_scaled_tri(6.0e-9, 0.78); // 9,10,11 (tapered top of RL)

    // 3 prism6 cells: 0 (FL, marker 1), 1 (Spacer, marker 0), 2 (RL, marker 2)
    f.cell_types = {FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PRISM6};
    f.cell_offsets = {0u, 6u, 12u, 18u};
    f.cell_nodes = {
        0u, 1u, 2u, 3u, 4u, 5u,
        3u, 4u, 5u, 6u, 7u, 8u,
        6u, 7u, 8u, 9u, 10u, 11u,
    };
    f.cell_global_ordinals = {0u, 1u, 2u};
    f.cell_markers = {1u, 0u, 2u};
    f.ms_element = {1.1e6, 0.0, 1.35e6};
    f.a_element = {18.0e-12, 0.0, 22.0e-12};
    f.ms_node = {
        1.1e6, 1.1e6, 1.1e6, 1.1e6, 1.1e6, 1.1e6,
        1.35e6, 1.35e6, 1.35e6, 1.35e6, 1.35e6, 1.35e6,
    };
    f.a_node = {
        18.0e-12, 18.0e-12, 18.0e-12, 18.0e-12, 18.0e-12, 18.0e-12,
        22.0e-12, 22.0e-12, 22.0e-12, 22.0e-12, 22.0e-12, 22.0e-12,
    };

    f.minus_iface_nodes = {3u, 4u, 5u};
    f.plus_iface_nodes = {6u, 7u, 8u};
    f.top_eb_nodes = {9u, 10u, 11u};

    if (closed_exterior) {
        f.facet_types = {
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
            FULLMAG_FEM_FACET_QUAD4,
        };
        f.facet_roles = {
            FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
            FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        };
        f.facet_offsets = {
            0u, 3u, 6u, 9u, 12u,
            16u, 20u, 24u, 28u, 32u, 36u, 40u, 44u, 48u,
        };
        f.facet_nodes = {
            3u, 4u, 5u,
            6u, 7u, 8u,
            9u, 10u, 11u,
            0u, 2u, 1u,
            0u, 1u, 4u, 3u,
            1u, 2u, 5u, 4u,
            2u, 0u, 3u, 5u,
            3u, 4u, 7u, 6u,
            4u, 5u, 8u, 7u,
            5u, 3u, 6u, 8u,
            6u, 7u, 10u, 9u,
            7u, 8u, 11u, 10u,
            8u, 6u, 9u, 11u,
        };
        f.facet_global_ordinals = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u, 12u};
        f.facet_markers = {10u, 11u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u};
    } else {
        f.facet_types = {
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_TRI3,
            FULLMAG_FEM_FACET_TRI3,
        };
        f.facet_roles = {
            FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
            FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
            FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        };
        f.facet_offsets = {0u, 3u, 6u, 9u};
        f.facet_nodes = {
            3u, 4u, 5u,
            6u, 7u, 8u,
            9u, 10u, 11u,
        };
        f.facet_global_ordinals = {0u, 1u, 2u};
        f.facet_markers = {10u, 11u, 12u};
    }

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

    const double tri_area = fullmag::fem::mtj_triangle_area_from_nodes(
        f.nodes_xyz, {3u, 4u, 5u});
    f.iface_areas = {tri_area};

    f.body_markers = {1u, 2u};
    f.body_material_basis = closed_exterior
        ? std::vector<uint32_t>{
              FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
              FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
          }
        : std::vector<uint32_t>{
              FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
              FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
          };
    f.body_node_offsets = {0u, 6u, 12u};
    f.body_node_indices = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u};
    f.spacer_kind = {FULLMAG_FEM_SPACER_KIND_TUNNEL_BARRIER};
    f.spacer_lower = {0u};
    f.spacer_upper = {1u};
    f.spacer_elem_offsets = {0u, 1u};
    f.spacer_elem_indices = {1u};
    f.pair_a = {0u};
    f.pair_b = {1u};
    f.pair_gap = {1.0e-9};
    f.pair_state = {FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED};
    f.pair_shared = {0u};
    f.pair_spacer = {0u};
    f.pair_iface = {0u};

    fullmag_fem_mixed_body_interface_v3_desc iface0{};
    init_mtj_prefix(iface0);
    iface0.pairing_kind = FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR;
    iface0.minus_body_index = 0u;
    iface0.plus_body_index = 1u;
    iface0.minus_facet_marker = 10u;
    iface0.plus_facet_marker = 11u;
    iface0.unit_normal[2] = 1.0;
    iface0.facet_count = 1u;
    iface0.minus_facet_nodes = f.minus_iface_nodes.data();
    iface0.minus_facet_nodes_len = f.minus_iface_nodes.size();
    iface0.plus_facet_nodes = f.plus_iface_nodes.data();
    iface0.plus_facet_nodes_len = f.plus_iface_nodes.size();
    iface0.facet_areas_m2 = f.iface_areas.data();
    iface0.facet_areas_m2_len = f.iface_areas.size();
    iface0.total_area_m2 = tri_area;
    f.ifaces = {iface0};

    f.cert = {};
    init_mtj_prefix(f.cert);
    f.cert.body_count = 2u;
    f.cert.body_markers = f.body_markers.data();
    f.cert.body_material_basis = f.body_material_basis.data();
    f.cert.body_node_offsets = f.body_node_offsets.data();
    f.cert.body_node_offsets_len = f.body_node_offsets.size();
    f.cert.body_node_indices = f.body_node_indices.data();
    f.cert.body_node_index_count = f.body_node_indices.size();
    f.cert.spacer_count = 1u;
    f.cert.spacer_kind = f.spacer_kind.data();
    f.cert.spacer_lower_body_index = f.spacer_lower.data();
    f.cert.spacer_upper_body_index = f.spacer_upper.data();
    f.cert.spacer_element_offsets = f.spacer_elem_offsets.data();
    f.cert.spacer_element_offsets_len = f.spacer_elem_offsets.size();
    f.cert.spacer_element_indices = f.spacer_elem_indices.data();
    f.cert.spacer_element_index_count = f.spacer_elem_indices.size();
    f.cert.pair_count = 1u;
    f.cert.pair_body_a = f.pair_a.data();
    f.cert.pair_body_b = f.pair_b.data();
    f.cert.pair_min_gap_m = f.pair_gap.data();
    f.cert.pair_contact_state = f.pair_state.data();
    f.cert.pair_shared_node_count = f.pair_shared.data();
    f.cert.pair_spacer_index = f.pair_spacer.data();
    f.cert.pair_interface_index = f.pair_iface.data();
    f.cert.interface_count = 1u;
    f.cert.interfaces = f.ifaces.data();
    f.cert.scaled_jacobian_p05 = 0.92;
}

struct TouchingConformalStackFixture {
    // Two touching conformal prism6 layers sharing middle nodes 3,4,5 with sharp Ms jump.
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
    std::vector<double> ms_element;
    std::vector<double> a_element;
    std::vector<double> ms_node;
    std::vector<double> a_node;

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
    std::vector<uint32_t> shared_iface_nodes;
    std::vector<uint32_t> top_iface_nodes;
    std::vector<double> iface_areas;
    std::vector<fullmag_fem_mixed_body_interface_v3_desc> ifaces;
    fullmag_fem_mixed_body_certificate_v3 cert{};
    fullmag_fem_mesh_desc mesh{};
};

void build_conformal_stack(TouchingConformalStackFixture &f)
{
    f.nodes_xyz = {
        0.0, 0.0, 0.0, 12.0e-9, 0.0, 0.0, 0.0, 10.0e-9, 0.0,
        0.0, 0.0, 2.0e-9, 12.0e-9, 0.0, 2.0e-9, 0.0, 10.0e-9, 2.0e-9,
        0.0, 0.0, 5.0e-9, 12.0e-9, 0.0, 5.0e-9, 0.0, 10.0e-9, 5.0e-9,
    };
    f.cell_types = {FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PRISM6};
    f.cell_offsets = {0u, 6u, 12u};
    f.cell_nodes = {0u, 1u, 2u, 3u, 4u, 5u, 3u, 4u, 5u, 6u, 7u, 8u};
    f.cell_global_ordinals = {0u, 1u};
    f.cell_markers = {1u, 2u};
    f.ms_element = {1.4e6, 0.6e6};
    f.a_element = {24.0e-12, 10.0e-12};

    f.shared_iface_nodes = {3u, 4u, 5u};
    f.top_iface_nodes = {6u, 7u, 8u};
    f.facet_types = {FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3};
    f.facet_roles = {
        FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    };
    f.facet_offsets = {0u, 3u, 6u};
    f.facet_nodes = {3u, 4u, 5u, 6u, 7u, 8u};
    f.facet_global_ordinals = {0u, 1u};
    f.facet_markers = {20u, 21u};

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

    const double area = fullmag::fem::mtj_triangle_area_from_nodes(
        f.nodes_xyz, {3u, 4u, 5u});
    f.iface_areas = {area};

    f.body_markers = {1u, 2u};
    f.body_material_basis = {
        FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
        FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
    };
    f.body_node_offsets = {0u, 6u, 12u};
    f.body_node_indices = {0u, 1u, 2u, 3u, 4u, 5u, 3u, 4u, 5u, 6u, 7u, 8u};
    f.pair_a = {0u};
    f.pair_b = {1u};
    f.pair_gap = {0.0};
    f.pair_state = {FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_CONFORMAL};
    f.pair_shared = {3u};
    f.pair_spacer = {UINT32_MAX};
    f.pair_iface = {0u};

    fullmag_fem_mixed_body_interface_v3_desc iface0{};
    init_mtj_prefix(iface0);
    iface0.pairing_kind = FULLMAG_FEM_INTERFACE_PAIRING_CONFORMAL_SHARED;
    iface0.minus_body_index = 0u;
    iface0.plus_body_index = 1u;
    iface0.minus_facet_marker = 20u;
    iface0.plus_facet_marker = 20u;
    iface0.unit_normal[2] = 1.0;
    iface0.facet_count = 1u;
    iface0.minus_facet_nodes = f.shared_iface_nodes.data();
    iface0.minus_facet_nodes_len = f.shared_iface_nodes.size();
    iface0.facet_areas_m2 = f.iface_areas.data();
    iface0.facet_areas_m2_len = f.iface_areas.size();
    iface0.total_area_m2 = area;
    f.ifaces = {iface0};

    f.cert = {};
    init_mtj_prefix(f.cert);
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
    f.cert.interface_count = 1u;
    f.cert.interfaces = f.ifaces.data();
    f.cert.scaled_jacobian_p05 = 1.0;
}

void test_v3_certificates_and_fail_closed()
{
    char err_buf[512] = {};

    TaperedSpacerStackFixture spacer_stack;
    build_tapered_spacer_stack(spacer_stack);
    check(
        fullmag_fem_validate_mixed_body_certificate_v3(
            &spacer_stack.mesh, &spacer_stack.cert, err_buf, sizeof(err_buf)) == FULLMAG_FEM_OK,
        err_buf);

    // Separated contact class with positive gap & no spacer passes.
    {
        auto cert = spacer_stack.cert;
        uint32_t sep_state = FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SEPARATED;
        uint32_t no_spacer = UINT32_MAX;
        cert.spacer_count = 0u;
        cert.spacer_kind = nullptr;
        cert.spacer_lower_body_index = nullptr;
        cert.spacer_upper_body_index = nullptr;
        cert.spacer_element_offsets = nullptr;
        cert.spacer_element_offsets_len = 0u;
        cert.spacer_element_indices = nullptr;
        cert.spacer_element_index_count = 0u;
        cert.pair_contact_state = &sep_state;
        cert.pair_spacer_index = &no_spacer;
        check(
            fullmag_fem_validate_mixed_body_certificate_v3(
                &spacer_stack.mesh, &cert, err_buf, sizeof(err_buf)) == FULLMAG_FEM_OK,
            "separated contact certificate should validate");
    }

    // Touching split_interface with zero gap, zero shared nodes, and tie pairs passes.
    {
        auto mesh = spacer_stack.mesh;
        auto nodes = spacer_stack.nodes_xyz;
        for (size_t i = 6u; i < 9u; ++i) {
            nodes[i * 3u + 2u] = 2.0e-9; // coincident plane with nodes 3,4,5
        }
        for (size_t i = 9u; i < 12u; ++i) {
            nodes[i * 3u + 2u] = 5.0e-9;
        }
        // Single two-body mesh without spacer element 1.
        std::vector<uint32_t> ctypes = {FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PRISM6};
        std::vector<uint32_t> coff = {0u, 6u, 12u};
        std::vector<uint32_t> cnodes = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u};
        std::vector<uint64_t> cglob = {0u, 1u};
        std::vector<uint32_t> cmark = {1u, 2u};
        mesh.nodes_xyz = nodes.data();
        mesh.cell_types = ctypes.data();
        mesh.cell_types_len = ctypes.size();
        mesh.cell_offsets = coff.data();
        mesh.cell_offsets_len = coff.size();
        mesh.cell_nodes = cnodes.data();
        mesh.cell_nodes_len = cnodes.size();
        mesh.cell_global_ordinals = cglob.data();
        mesh.cell_global_ordinals_len = cglob.size();
        mesh.cell_markers = cmark.data();
        mesh.cell_markers_len = cmark.size();

        auto iface = spacer_stack.ifaces[0];
        iface.pairing_kind = FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR;
        auto cert = spacer_stack.cert;
        uint32_t split_state = FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE;
        double zero_gap = 0.0;
        uint32_t no_spacer = UINT32_MAX;
        std::vector<uint32_t> ties = {3u, 6u, 4u, 7u, 5u, 8u};
        cert.spacer_count = 0u;
        cert.spacer_kind = nullptr;
        cert.spacer_lower_body_index = nullptr;
        cert.spacer_upper_body_index = nullptr;
        cert.spacer_element_offsets = nullptr;
        cert.spacer_element_offsets_len = 0u;
        cert.spacer_element_indices = nullptr;
        cert.spacer_element_index_count = 0u;
        cert.pair_min_gap_m = &zero_gap;
        cert.pair_contact_state = &split_state;
        cert.pair_spacer_index = &no_spacer;
        cert.tie_pair_count = 3u;
        cert.tie_pairs = ties.data();
        cert.tie_pairs_len = ties.size();
        cert.interfaces = &iface;
        check(
            fullmag_fem_validate_mixed_body_certificate_v3(
                &mesh, &cert, err_buf, sizeof(err_buf)) == FULLMAG_FEM_OK,
            "touching_split_interface certificate should validate");

        // Negative: missing tie_pairs must fail closed.
        cert.tie_pair_count = 0u;
        cert.tie_pairs = nullptr;
        cert.tie_pairs_len = 0u;
        check(
            fullmag_fem_validate_mixed_body_certificate_v3(
                &mesh, &cert, err_buf, sizeof(err_buf)) == FULLMAG_FEM_ERR_INVALID,
            "split interface without tie_pairs must fail closed");
    }

    // Negative: null cert, invalid contact state, low scaled_jacobian_p05, conformal without DG0.
    check(
        fullmag_fem_validate_mixed_body_certificate_v3(
            &spacer_stack.mesh, nullptr, err_buf, sizeof(err_buf)) == FULLMAG_FEM_ERR_INVALID,
        "null v3 certificate must fail closed");

    {
        auto bad_jac = spacer_stack.cert;
        bad_jac.scaled_jacobian_p05 = 0.05;
        check(
            fullmag_fem_validate_mixed_body_certificate_v3(
                &spacer_stack.mesh, &bad_jac, err_buf, sizeof(err_buf)) == FULLMAG_FEM_ERR_INVALID,
            "low scaled_jacobian_p05 must fail closed");
    }
    {
        auto bad_state = spacer_stack.cert;
        uint32_t invalid = 99u;
        bad_state.pair_contact_state = &invalid;
        check(
            fullmag_fem_validate_mixed_body_certificate_v3(
                &spacer_stack.mesh, &bad_state, err_buf, sizeof(err_buf)) == FULLMAG_FEM_ERR_INVALID,
            "invalid overlap/bridged contact_state must fail closed");
    }

    TouchingConformalStackFixture conf_stack;
    build_conformal_stack(conf_stack);
    check(
        fullmag_fem_validate_mixed_body_certificate_v3(
            &conf_stack.mesh, &conf_stack.cert, err_buf, sizeof(err_buf)) == FULLMAG_FEM_OK,
        "valid touching_conformal v3 certificate should pass");
    {
        auto bad_basis = conf_stack.cert;
        uint32_t p1_basis[2] = {
            FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
            FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0,
        };
        bad_basis.body_material_basis = p1_basis;
        check(
            fullmag_fem_validate_mixed_body_certificate_v3(
                &conf_stack.mesh, &bad_basis, err_buf, sizeof(err_buf)) == FULLMAG_FEM_ERR_INVALID,
            "touching_conformal without element_dg0 must fail closed");
    }
}

void build_smooth_state(size_t n_nodes, std::vector<double> &m_xyz, std::vector<double> &dm_xyz)
{
    m_xyz.resize(n_nodes * 3u);
    dm_xyz.resize(n_nodes * 3u);
    for (size_t i = 0; i < n_nodes; ++i) {
        const double theta = 0.45 + 0.13 * static_cast<double>(i);
        const double phi = 0.31 * static_cast<double>(i);
        const double sx = std::sin(theta) * std::cos(phi);
        const double sy = std::sin(theta) * std::sin(phi);
        const double sz = std::cos(theta);
        m_xyz[i * 3u + 0u] = sx;
        m_xyz[i * 3u + 1u] = sy;
        m_xyz[i * 3u + 2u] = sz;

        // Smooth tangent perturbation orthogonal to m_i.
        const double tx = -std::sin(phi) + 0.25 * (sz * std::cos(phi));
        const double ty = std::cos(phi) + 0.25 * (sz * std::sin(phi));
        const double tz = -0.25 * (sx * std::cos(phi) + sy * std::sin(phi));
        const double dot = sx * tx + sy * ty + sz * tz;
        const double px = tx - dot * sx;
        const double py = ty - dot * sy;
        const double pz = tz - dot * sz;
        dm_xyz[i * 3u + 0u] = px;
        dm_xyz[i * 3u + 1u] = py;
        dm_xyz[i * 3u + 2u] = pz;
    }
}

std::vector<double> perturb_normalized_state(
    const std::vector<double> &m0,
    const std::vector<double> &dm,
    double eps)
{
    std::vector<double> out(m0.size(), 0.0);
    for (size_t i = 0; i < m0.size() / 3u; ++i) {
        double x = m0[i * 3u + 0u] + eps * dm[i * 3u + 0u];
        double y = m0[i * 3u + 1u] + eps * dm[i * 3u + 1u];
        double z = m0[i * 3u + 2u] + eps * dm[i * 3u + 2u];
        const double nrm = std::sqrt(x * x + y * y + z * z);
        out[i * 3u + 0u] = x / nrm;
        out[i * 3u + 1u] = y / nrm;
        out[i * 3u + 2u] = z / nrm;
    }
    return out;
}

void test_cpu_variational_fd_direct()
{
    TaperedSpacerStackFixture stack;
    build_tapered_spacer_stack(stack);

    fullmag::fem::Context ctx{};
    std::string err;
    check(fullmag::fem::import_mesh_descriptor(stack.mesh, ctx.mesh, err), err.c_str());
    ctx.exchange.enabled = true;
    ctx.exchange.mfem.use_consistent_mass = true;
    ctx.material_fields.material = {1.1e6, 18.0e-12, 0.01, 2.211e5};
    ctx.material_fields.Ms_element_field = stack.ms_element;
    ctx.material_fields.A_element_field = stack.a_element;
    // Populate element/node magnetic masks matching material_runtime logic.
    ctx.mesh.magnetic_element_mask = {1u, 0u, 1u};
    ctx.mesh.magnetic_node_mask.assign(12u, 1u);
    check(fullmag::fem::initialize_material_runtime(ctx, err), err.c_str());

    std::vector<double> w_ms;
    check(fullmag::fem::compute_ms_weighted_nodal_mass(ctx, w_ms, err), err.c_str());
    check(w_ms.size() == 12u, "nodal mass size");
    for (double w : w_ms) {
        check(std::isfinite(w) && w > 0.0, "every FL/RL node has positive w_Ms");
    }

    // Configure all 3 MTJ interactions simultaneously on tapered frustum facets.
    fullmag_fem_mtj_interlayer_coupling_desc_v1 iec{};
    init_mtj_prefix(iec);
    iec.j1_j_per_m2 = -1.2e-3;
    iec.j2_j_per_m2 = -0.35e-3;
    iec.pair_count = 1u;
    iec.minus_nodes = stack.minus_iface_nodes.data();
    iec.minus_nodes_len = stack.minus_iface_nodes.size();
    iec.plus_nodes = stack.plus_iface_nodes.data();
    iec.plus_nodes_len = stack.plus_iface_nodes.size();

    fullmag_fem_mtj_exchange_bias_desc_v1 eb{};
    init_mtj_prefix(eb);
    eb.af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL;
    eb.j_eb_j_per_m2 = 0.85e-3;
    eb.k_rot_j_per_m2 = 0.22e-3;
    eb.direction[0] = 0.8;
    eb.direction[1] = 0.6;
    eb.direction[2] = 0.0;
    eb.facet_count = 1u;
    eb.facet_nodes = stack.top_eb_nodes.data();
    eb.facet_nodes_len = stack.top_eb_nodes.size();

    const double static_dphi = 0.75; // V
    fullmag_fem_mtj_interfacial_anisotropy_desc_v1 ipma{};
    init_mtj_prefix(ipma);
    ipma.ks0_j_per_m2 = 1.35e-3;
    ipma.xi_vcma_j_per_vm = 65.0e-15;
    ipma.barrier_thickness_m = 1.0e-9;
    ipma.normal[2] = 1.0;
    ipma.facet_count = 1u;
    ipma.facet_nodes = stack.minus_iface_nodes.data();
    ipma.facet_nodes_len = stack.minus_iface_nodes.size();
    ipma.static_delta_phi_per_facet = &static_dphi;
    ipma.static_delta_phi_len = 1u;

    check(fullmag::fem::configure_interlayer_exchange(ctx, &iec, 1u, w_ms, err), err.c_str());
    check(fullmag::fem::configure_exchange_bias(ctx, &eb, 1u, w_ms, err), err.c_str());
    check(fullmag::fem::configure_interfacial_anisotropy(ctx, &ipma, 1u, w_ms, nullptr, err), err.c_str());

    std::vector<double> m0, dm;
    build_smooth_state(12u, m0, dm);
    const double eps = 1.0e-6;
    const auto m_plus = perturb_normalized_state(m0, dm, eps);
    const auto m_minus = perturb_normalized_state(m0, dm, -eps);

    auto eval_all = [&](const std::vector<double> &m, std::vector<double> &h_sum) {
        std::vector<double> h_iec, h_eb, h_ipma;
        double e_iec = 0.0, e_eb = 0.0, e_ipma = 0.0;
        check(fullmag::fem::compute_interlayer_exchange_field(ctx, m, h_iec, e_iec, err), err.c_str());
        check(fullmag::fem::compute_exchange_bias_field(ctx, m, h_eb, e_eb, err), err.c_str());
        check(fullmag::fem::compute_interfacial_anisotropy_field(ctx, m, h_ipma, e_ipma, err), err.c_str());
        h_sum.assign(m.size(), 0.0);
        for (size_t k = 0; k < m.size(); ++k) {
            h_sum[k] = h_iec[k] + h_eb[k] + h_ipma[k];
        }
        return e_iec + e_eb + e_ipma;
    };

    std::vector<double> h0, hp, hm;
    const double e0 = eval_all(m0, h0);
    const double ep = eval_all(m_plus, hp);
    const double em = eval_all(m_minus, hm);
    (void)e0;

    const double fd_grad = (ep - em) / (2.0 * eps);
    double var_grad = 0.0;
    for (size_t i = 0; i < 12u; ++i) {
        const size_t b = i * 3u;
        const double h_dot_dm = h0[b + 0u] * dm[b + 0u] + h0[b + 1u] * dm[b + 1u] + h0[b + 2u] * dm[b + 2u];
        var_grad -= kMu0 * w_ms[i] * h_dot_dm;
    }
    check_near_rel(var_grad, fd_grad, 1.0e-9, 1.0e-30, "combined tapered frustum MTJ FD variational identity");
    const auto d_iec_fd = fullmag::fem::interlayer_exchange_energy_difference(ctx, m_minus, m_plus);
    const auto d_eb_fd = fullmag::fem::exchange_bias_energy_difference(ctx, m_minus, m_plus);
    const auto d_ipma_fd = fullmag::fem::interfacial_anisotropy_energy_difference(ctx, m_minus, m_plus);
    const double fd_grad_cf =
        (d_iec_fd.delta_joules + d_eb_fd.delta_joules + d_ipma_fd.delta_joules) / (2.0 * eps);
    check_near_rel(var_grad, fd_grad_cf, 1.0e-11, 1.0e-30, "combined tapered frustum MTJ cancellation-free FD variational identity");

    // Check cancellation-free factored difference equals exact E(m_plus) - E(m0).
    const double e0_re = eval_all(m0, h0);
    const double ep_re = eval_all(m_plus, hp);
    const auto d_iec = fullmag::fem::interlayer_exchange_energy_difference(ctx, m0, m_plus);
    const auto d_eb = fullmag::fem::exchange_bias_energy_difference(ctx, m0, m_plus);
    const auto d_ipma = fullmag::fem::interfacial_anisotropy_energy_difference(ctx, m0, m_plus);
    check_near_rel(
        d_iec.delta_joules + d_eb.delta_joules + d_ipma.delta_joules,
        ep_re - e0_re,
        1.0e-11,
        1.0e-30,
        "factored direct energy difference");

    // The v2 quadrature path broadcasts exactly like v1 for constant maps.
    std::array<double, 6> j1{}, j2{};
    j1.fill(iec.j1_j_per_m2);
    j2.fill(iec.j2_j_per_m2);
    std::vector<double> h_scalar, h_map;
    double e_scalar = 0.0, e_map = 0.0;
    check(fullmag::fem::compute_interlayer_exchange_field(ctx, m0, h_scalar, e_scalar, err), err.c_str());
    check(fullmag::fem::configure_interlayer_exchange(
              ctx, &iec, 1u, w_ms, err, 6u, j1.data(), j2.data()), err.c_str());
    check(fullmag::fem::compute_interlayer_exchange_field(ctx, m0, h_map, e_map, err), err.c_str());
    check_near_rel(e_map, e_scalar, 1.0e-14, 1.0e-30, "constant IEC map energy equals v1");
    for (size_t i = 0; i < h_map.size(); ++i) {
        check_near_rel(h_map[i], h_scalar[i], 1.0e-14, 1.0e-18, "constant IEC map field equals v1");
    }

    // Distinct values at every point exercise J1 and J2 without facet averaging.
    j1 = {-0.3e-3, -1.7e-3, -2.4e-3, -0.8e-3, -3.1e-3, -1.2e-3};
    j2 = {0.1e-3, -0.6e-3, 0.4e-3, -0.9e-3, 0.2e-3, -0.3e-3};
    check(fullmag::fem::configure_interlayer_exchange(
              ctx, &iec, 1u, w_ms, err, 6u, j1.data(), j2.data()), err.c_str());
    check(fullmag::fem::compute_interlayer_exchange_field(ctx, m0, h_map, e_map, err), err.c_str());

    // Independent quadrature evaluation checks the coefficient-to-point association.
    const auto &pair = ctx.interlayer_exchange.facet_pairs[0];
    double expected_energy = 0.0;
    for (size_t q = 0; q < 6u; ++q) {
        double dot = 0.0;
        for (size_t c = 0; c < 3u; ++c) {
            double u = 0.0, v = 0.0;
            for (size_t a = 0; a < 3u; ++a) {
                const double n = fullmag::fem::kMtjTri3Dunavant6Bary[q][a];
                u += n * m0[3u * pair.minus_nodes[a] + c];
                v += n * m0[3u * pair.plus_nodes[a] + c];
            }
            dot += u * v;
        }
        expected_energy -= pair.area_m2 * fullmag::fem::kMtjTri3Dunavant6Weights[q] *
            (j1[q] * dot + j2[q] * dot * dot);
    }
    check_near_rel(e_map, expected_energy, 1.0e-13, 1.0e-30, "mapped IEC quadrature energy");
    // Normalizing m +/- h*dm rounds each component before energy differencing.
    // Use larger symmetric steps and cancel the leading O(h^2) truncation error.
    auto mapped_fd = [&](double h) {
        const auto minus = perturb_normalized_state(m0, dm, -h);
        const auto plus = perturb_normalized_state(m0, dm, h);
        return fullmag::fem::interlayer_exchange_energy_difference(ctx, minus, plus).delta_joules / (2.0 * h);
    };
    const double coarse = mapped_fd(1.0e-4);
    const double fine = mapped_fd(5.0e-5);
    const double extrapolated = (4.0 * fine - coarse) / 3.0;
    double mapped_grad = 0.0;
    for (size_t i = 0; i < w_ms.size(); ++i) {
        const size_t b = 3u * i;
        mapped_grad -= kMu0 * w_ms[i] *
            (h_map[b] * dm[b] + h_map[b + 1u] * dm[b + 1u] + h_map[b + 2u] * dm[b + 2u]);
    }
    std::printf("RKKY mapped IEC derivative [J]: field=%.17g h=1e-4:%.17g h=5e-5:%.17g Richardson=%.17g\n",
                mapped_grad, coarse, fine, extrapolated);
    check_near_rel(mapped_grad, extrapolated,
                   1.0e-10, 1.0e-30, "mapped IEC directional derivative");

    // Flattening is descriptor-major, then pair-major, then quadrature-major.
    std::array<uint32_t, 6> minus_twice{}, plus_twice{};
    for (size_t i = 0; i < 6u; ++i) {
        minus_twice[i] = iec.minus_nodes[i % 3u];
        plus_twice[i] = iec.plus_nodes[i % 3u];
    }
    std::array<fullmag_fem_mtj_interlayer_coupling_desc_v1, 2> descriptors = {iec, iec};
    descriptors[0].pair_count = 2u;
    descriptors[0].minus_nodes = minus_twice.data();
    descriptors[0].minus_nodes_len = minus_twice.size();
    descriptors[0].plus_nodes = plus_twice.data();
    descriptors[0].plus_nodes_len = plus_twice.size();
    std::array<double, 18> flat_j1{}, flat_j2{};
    for (size_t i = 0; i < flat_j1.size(); ++i) {
        flat_j1[i] = -1.0e-4 * static_cast<double>(i + 1u);
        flat_j2[i] = 2.0e-5 * static_cast<double>(i + 1u);
    }
    check(fullmag::fem::configure_interlayer_exchange(
              ctx, descriptors.data(), descriptors.size(), w_ms, err,
              flat_j1.size(), flat_j1.data(), flat_j2.data()), err.c_str());
    check(ctx.interlayer_exchange.facet_pairs.size() == 3u, "three flattened IEC pairs");
    for (size_t i = 0; i < flat_j1.size(); ++i) {
        const auto &p = ctx.interlayer_exchange.facet_pairs[i / 6u];
        check(p.j1_j_per_m2[i % 6u] == flat_j1[i] &&
              p.j2_j_per_m2[i % 6u] == flat_j2[i], "IEC map flattening order");
    }

    // Fail closed checks: Mauri/Granular AF rejected, conformal RKKY rejected.
    auto bad_eb = eb;
    bad_eb.af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_MAURI_DOMAIN_WALL;
    check(!fullmag::fem::configure_exchange_bias(ctx, &bad_eb, 1u, w_ms, err), "M3 Mauri AF must fail closed");
    bad_eb.af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_GRANULAR_THERMAL_AF;
    check(!fullmag::fem::configure_exchange_bias(ctx, &bad_eb, 1u, w_ms, err), "M3 Granular AF must fail closed");

    auto shared_iec = iec;
    shared_iec.plus_nodes = stack.minus_iface_nodes.data(); // conformal shared vertices
    check(
        !fullmag::fem::configure_interlayer_exchange(ctx, &shared_iec, 1u, w_ms, err),
        "conformal shared-vertex RKKY IEC must fail closed");
}

#if FULLMAG_HAS_MFEM_STACK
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

constexpr std::array<double, 6> kParityMapJ1 = {-0.4e-3, -1.8e-3, -2.1e-3, -0.9e-3, -2.6e-3, -1.1e-3};
constexpr std::array<double, 6> kParityMapJ2 = {0.1e-3, -0.7e-3, 0.3e-3, -0.8e-3, 0.2e-3, -0.4e-3};

struct CpuParityReference {
    fullmag_fem_mtj_interfaces_state_v1 state{};
    fullmag_fem_mtj_interfaces_state_v1 mapped_state{};
    double rk_total_energy_joules = 0.0;
    double relax_total_energy_joules = 0.0;
    std::array<double, 2> ncg_energies{};
};

void test_c_abi_cpu_and_gpu_parity()
{
    TaperedSpacerStackFixture stack;
    build_tapered_spacer_stack(stack, true);
    std::vector<double> m0, dm;
    build_smooth_state(12u, m0, dm);

    const uint32_t v2_body_markers[2] = {1u, 2u};
    const uint64_t v2_body_node_offsets[3] = {0u, 6u, 12u};
    const uint32_t v2_body_node_indices[12] = {
        0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u};
    const uint32_t v2_pair_a[1] = {0u};
    const uint32_t v2_pair_b[1] = {1u};
    const double v2_pair_gap[1] = {1.0e-9};
    const uint32_t v2_pair_state[1] = {FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED};
    fullmag_fem_mixed_body_certificate_v2 cert_v2{};
    cert_v2.abi_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION;
    cert_v2.struct_size = sizeof(fullmag_fem_mixed_body_certificate_v2);
    cert_v2.body_count = 2u;
    cert_v2.body_markers = v2_body_markers;
    cert_v2.body_node_offsets = v2_body_node_offsets;
    cert_v2.body_node_offsets_len = 3u;
    cert_v2.body_node_indices = v2_body_node_indices;
    cert_v2.body_node_index_count = 12u;
    cert_v2.pair_count = 1u;
    cert_v2.pair_body_a = v2_pair_a;
    cert_v2.pair_body_b = v2_pair_b;
    cert_v2.pair_min_gap_m = v2_pair_gap;
    cert_v2.pair_contact_state = v2_pair_state;

    auto make_backend = [&](int32_t gpu_index) -> fullmag_fem_backend * {
        fullmag_fem_plan_desc plan{};
        plan.mesh = stack.mesh;
        plan.material = {1.1e6, 18.0e-12, 0.05, 2.211e5};
        plan.fe_order = 1u;
        plan.hmax = 20.0e-9;
        plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FEM_INTEGRATOR_RK4;
        plan.enable_exchange = 1;
        plan.enable_demag = 1;
        plan.demag_solver = {FULLMAG_FEM_LINEAR_SOLVER_CG, FULLMAG_FEM_PRECONDITIONER_NONE, 1e-8, 0, 0.0, 200, 0};
        plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
        plan.initial_magnetization_xyz = m0.data();
        plan.initial_magnetization_len = m0.size();
        plan.dt_seconds = 1.0e-13;
        plan.ms_field = stack.ms_node.data();
        plan.ms_field_len = stack.ms_node.size();
        plan.a_field = stack.a_node.data();
        plan.a_field_len = stack.a_node.size();
        plan.use_consistent_mass = 0;
        plan.eager_initial_effective_field = 1;
        plan.gpu_device_index = gpu_index;
        plan.mfem_device_string = gpu_index >= 0 ? "cuda" : "cpu";
        plan.gpu_demag_mode = gpu_index >= 0
            ? FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON
            : FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED;

        fullmag_fem_plan_desc_v2 plan_v2{};
        plan_v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
        plan_v2.struct_size = sizeof(fullmag_fem_plan_desc_v2);
        plan_v2.base = plan;

        fullmag_fem_plan_desc_v3 plan_v3{};
        plan_v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
        plan_v3.struct_size = sizeof(fullmag_fem_plan_desc_v3);
        plan_v3.base = plan_v2;
        plan_v3.mixed_body_certificate_v2 = &cert_v2;

        fullmag_fem_plan_desc_v4 plan_v4{};
        plan_v4.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
        plan_v4.struct_size = sizeof(fullmag_fem_plan_desc_v4);
        plan_v4.base = plan_v3;
        plan_v4.poisson_boundary_marker = 12u;
        plan_v4.reserved = 0u;

        return fullmag_fem_backend_create_v5(&plan_v4, nullptr);
    };

    fullmag_fem_mtj_interlayer_coupling_desc_v1 iec{};
    init_mtj_prefix(iec);
    iec.j1_j_per_m2 = -1.4e-3;
    iec.j2_j_per_m2 = -0.3e-3;
    iec.pair_count = 1u;
    iec.minus_nodes = stack.minus_iface_nodes.data();
    iec.minus_nodes_len = stack.minus_iface_nodes.size();
    iec.plus_nodes = stack.plus_iface_nodes.data();
    iec.plus_nodes_len = stack.plus_iface_nodes.size();

    fullmag_fem_mtj_exchange_bias_desc_v1 eb{};
    init_mtj_prefix(eb);
    eb.af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL;
    eb.j_eb_j_per_m2 = 0.7e-3;
    eb.k_rot_j_per_m2 = 0.15e-3;
    eb.direction[0] = 1.0;
    eb.facet_count = 1u;
    eb.facet_nodes = stack.top_eb_nodes.data();
    eb.facet_nodes_len = stack.top_eb_nodes.size();

    const double static_dphi = 0.9;
    fullmag_fem_mtj_interfacial_anisotropy_desc_v1 ipma{};
    init_mtj_prefix(ipma);
    ipma.ks0_j_per_m2 = 1.2e-3;
    ipma.xi_vcma_j_per_vm = 55.0e-15;
    ipma.barrier_thickness_m = 1.0e-9;
    ipma.normal[2] = 1.0;
    ipma.facet_count = 1u;
    ipma.facet_nodes = stack.minus_iface_nodes.data();
    ipma.facet_nodes_len = stack.minus_iface_nodes.size();
    ipma.static_delta_phi_per_facet = &static_dphi;
    ipma.static_delta_phi_len = 1u;

    fullmag_fem_mtj_interfaces_config_v1 cfg{};
    init_mtj_prefix(cfg);
    cfg.iec_count = 1u;
    cfg.iec_terms = &iec;
    cfg.eb_count = 1u;
    cfg.eb_terms = &eb;
    cfg.ipma_count = 1u;
    cfg.ipma_terms = &ipma;
    cfg.mixed_certificate_v3 = &stack.cert;
    cfg.refresh_effective_fields = 1;

    // Compare identical raw tangent-gradient directions on CPU and GPU.
    // GPU auto may choose exchange-mass PCG, unlike the CPU reference below.
    auto use_raw_gpu_direction = [&](fullmag_fem_backend *backend) {
        check(fullmag_fem_backend_set_gpu_bb_preconditioner(backend, 1u) == FULLMAG_FEM_OK,
              "set raw GPU tangent gradient");
        fullmag_fem_gpu_bb_preconditioner_status status{};
        check(fullmag_fem_backend_get_gpu_bb_preconditioner_status(backend, &status) == FULLMAG_FEM_OK &&
                  status.requested_policy == 1u && status.resolved_enabled == 0u,
              "verify raw GPU tangent gradient");
    };

    // Change the law on a resident backend. Reusing the previous endpoint
    // energy or omitting the packed MTJ slot corrupts the next line search.
    auto ncg_energies = [&](int device) {
        auto *backend = make_backend(device);
        check(backend != nullptr, "create NCG backend");
        if (device >= 0) {
            use_raw_gpu_direction(backend);
            check(fullmag_fem_backend_set_gpu_execution_request_v1(
                      backend, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
                  "strict NCG device request");
        }
        std::array<double, 2> accepted{};
        for (size_t i = 0; i < accepted.size(); ++i) {
            const int configured = i == 0
                ? fullmag_fem_mtj_configure_interfaces_v1(backend, &cfg)
                : fullmag_fem_mtj_configure_interfaces_v2(
                      backend, &cfg, 6u, kParityMapJ1.data(), kParityMapJ2.data());
            check(configured == FULLMAG_FEM_OK, "NCG configure IEC law");
            check(backend->context.relaxation.nonlinear_cg_direction.empty() &&
                      !backend->context.gpu_state.device.relaxation.nonlinear_cg_direction_valid &&
                      !backend->context.relaxation.cached_current_stats_valid,
                  "new IEC objective invalidates CPU and GPU search history");
            fullmag_fem_step_stats before{}, step{}, after{};
            check(fullmag_fem_backend_snapshot_stats(backend, &before) == FULLMAG_FEM_OK,
                  "NCG initial energy");
            const int rc = fullmag_fem_backend_relax_step(
                backend, FULLMAG_FEM_RELAX_NONLINEAR_CG, &step);
            if (rc != FULLMAG_FEM_OK) {
                std::fprintf(stderr, "NCG device=%d law=%zu: %s\n", device, i,
                             fullmag_fem_backend_last_error(backend));
            }
            check(rc == FULLMAG_FEM_OK, "NCG with variational interfaces");
            check(fullmag_fem_backend_snapshot_stats(backend, &after) == FULLMAG_FEM_OK,
                  "NCG accepted energy");
            check(step.total_energy_joules < before.total_energy_joules, "NCG energy descent");
            check_near_rel(step.total_energy_joules, after.total_energy_joules,
                           1.0e-12, 1.0e-30, "NCG step vs snapshot E_total");
            accepted[i] = step.total_energy_joules;
        }
        if (device >= 0) {
            backend->context.interfacial_anisotropy.m_dependent_nonvariational = true;
            fullmag_fem_step_stats rejected{};
            check(fullmag_fem_backend_relax_step(
                      backend, FULLMAG_FEM_RELAX_NONLINEAR_CG, &rejected) == FULLMAG_FEM_ERR_INVALID,
                  "GPU NCG rejects m-dependent non-variational VCMA");
        }
        fullmag_fem_backend_destroy(backend);
        return accepted;
    };

    // Public MFEM/HYPRE backend creation mutates process-wide mfem::Device and
    // HYPRE_SetMemoryLocation (HOST vs DEVICE). Run the CPU C-ABI checks and
    // CPU reference solve inside a clean forked child BEFORE initializing CUDA.
    std::fflush(nullptr);
    int pipe_fds[2] = {-1, -1};
    check(pipe(pipe_fds) == 0, "pipe() failed for CPU MTJ parity subprocess");
    const pid_t child = fork();
    check(child >= 0, "fork() failed for CPU MTJ parity subprocess");
    if (child == 0) {
        close(pipe_fds[0]);
        // Keep the CPU reference policy local to the isolated parity child.
        check(setenv("FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY", "raw_tangent_gradient", 1) == 0,
              "set raw CPU tangent gradient");

        fullmag_fem_backend *cpu = make_backend(-1);
        if (cpu == nullptr) {
            std::fprintf(
                stderr,
                "CPU backend create error: %s\n",
                fullmag_fem_backend_last_error(nullptr));
        }
        check(cpu != nullptr, "CPU backend create for MTJ stack");
        check(fullmag_fem_mtj_configure_interfaces_v1(cpu, &cfg) == FULLMAG_FEM_OK, "CPU configure MTJ");

        fullmag_fem_mtj_interfaces_state_v1 cpu_state{};
        init_mtj_prefix(cpu_state);
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu, &cpu_state) == FULLMAG_FEM_OK, "CPU query state");
        check_near_rel(
            cpu_state.variational_energy_j,
            cpu_state.iec_energy_j + cpu_state.eb_energy_j + cpu_state.ipma_energy_j,
            1.0e-14,
            1.0e-30,
            "variational energy sum includes iPMA when static");

        // Non-variational BarrierVoltageView exclusion and relaxation fail-closed.
        const double dyn_v = 1.2;
        fullmag_fem_mtj_barrier_voltage_view_v1 nonvar_view{};
        init_mtj_prefix(nonvar_view);
        nonvar_view.host_delta_phi_per_facet = &dyn_v;
        nonvar_view.facet_count = 1u;
        nonvar_view.revision = 1u;
        nonvar_view.m_dependent_nonvariational = 1;
        check(fullmag_fem_mtj_set_barrier_voltage_view_v1(cpu, &nonvar_view) == FULLMAG_FEM_OK, "set nonvar view");
        check(fullmag_fem_mtj_compute_effective_fields_v1(cpu) == FULLMAG_FEM_OK, "CPU compute with nonvar view");
        fullmag_fem_mtj_interfaces_state_v1 nv_state{};
        init_mtj_prefix(nv_state);
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu, &nv_state) == FULLMAG_FEM_OK, "query nonvar state");
        check(nv_state.ipma_m_dependent_nonvariational == 1, "nonvar flag propagated");
        check(std::abs(nv_state.ipma_energy_j) > 0.0, "nonvar still reports E_ipma diagnostic");
        check_near_rel(
            nv_state.variational_energy_j,
            nv_state.iec_energy_j + nv_state.eb_energy_j,
            1.0e-14,
            1.0e-30,
            "nonvar excludes E_ipma from variational_energy_j");

        // Atomic invalid-voltage rollback check: wrong facet count and NaN voltage must fail
        // closed and leave the previously installed valid BarrierVoltageView untouched.
        fullmag_fem_mtj_barrier_voltage_view_v1 bad_len_view = nonvar_view;
        bad_len_view.facet_count = 99u;
        bad_len_view.revision = 2u;
        check(
            fullmag_fem_mtj_set_barrier_voltage_view_v1(cpu, &bad_len_view) != FULLMAG_FEM_OK,
            "must reject BarrierVoltageView with mismatched facet_count");

        const double nan_v = std::numeric_limits<double>::quiet_NaN();
        fullmag_fem_mtj_barrier_voltage_view_v1 bad_nan_view = nonvar_view;
        bad_nan_view.host_delta_phi_per_facet = &nan_v;
        bad_nan_view.revision = 3u;
        bad_nan_view.m_dependent_nonvariational = 0;
        check(
            fullmag_fem_mtj_set_barrier_voltage_view_v1(cpu, &bad_nan_view) != FULLMAG_FEM_OK,
            "must reject BarrierVoltageView containing NaN voltage");

        check(fullmag_fem_mtj_compute_effective_fields_v1(cpu) == FULLMAG_FEM_OK, "CPU compute after rollback");
        fullmag_fem_mtj_interfaces_state_v1 rolled_back_state{};
        init_mtj_prefix(rolled_back_state);
        check(
            fullmag_fem_mtj_query_interfaces_state_v1(cpu, &rolled_back_state) == FULLMAG_FEM_OK,
            "query state after invalid voltage rollback");
        check(rolled_back_state.ipma_m_dependent_nonvariational == 1, "rollback preserves nonvar flag");
        check_near_rel(
            rolled_back_state.ipma_energy_j,
            nv_state.ipma_energy_j,
            1.0e-14,
            1.0e-30,
            "rollback preserves prior iPMA energy");
        check_near_rel(
            rolled_back_state.max_ipma_field_apm,
            nv_state.max_ipma_field_apm,
            1.0e-14,
            1.0e-18,
            "rollback preserves prior iPMA field");

        fullmag_fem_step_stats relax_stats{};
        check(
            fullmag_fem_backend_relax_step(cpu, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &relax_stats) !=
                FULLMAG_FEM_OK,
            "direct energy minimization must refuse non-variational biased VCMA sweep");

        // Reset to variational view and test CPU PG-BB.
        nonvar_view.m_dependent_nonvariational = 0;
        cfg.barrier_voltage_view = nullptr;
        check(fullmag_fem_mtj_configure_interfaces_v1(cpu, &cfg) == FULLMAG_FEM_OK, "reconfigure variational");
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu, &cpu_state) == FULLMAG_FEM_OK, "CPU query reconf");

        fullmag_fem_step_stats cpu_step0{};
        check(
            fullmag_fem_backend_relax_step(cpu, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &cpu_step0) ==
                FULLMAG_FEM_OK,
            "CPU variational PG-BB step 0");

        // The v2 ABI rejects missing, mis-sized, and non-finite maps atomically.
        const std::array<double, 6> map_j1 = {-0.4e-3, -1.8e-3, -2.1e-3, -0.9e-3, -2.6e-3, -1.1e-3};
        const std::array<double, 6> map_j2 = {0.1e-3, -0.7e-3, 0.3e-3, -0.8e-3, 0.2e-3, -0.4e-3};
        check(fullmag_fem_mtj_configure_interfaces_v2(cpu, &cfg, 6u, map_j1.data(), map_j2.data()) ==
                  FULLMAG_FEM_OK, "CPU configure mapped IEC");
        fullmag_fem_mtj_interfaces_state_v1 mapped_cpu{};
        init_mtj_prefix(mapped_cpu);
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu, &mapped_cpu) == FULLMAG_FEM_OK,
              "query mapped CPU state");
        auto invalid_map = map_j2;
        invalid_map[4] = std::numeric_limits<double>::quiet_NaN();
        check(fullmag_fem_mtj_configure_interfaces_v2(cpu, &cfg, 5u, map_j1.data(), map_j2.data()) !=
                  FULLMAG_FEM_OK, "reject wrong IEC quadrature count");
        check(fullmag_fem_mtj_configure_interfaces_v2(cpu, &cfg, 6u, nullptr, map_j2.data()) !=
                  FULLMAG_FEM_OK, "reject missing IEC J1 map");
        check(fullmag_fem_mtj_configure_interfaces_v2(cpu, &cfg, 6u, map_j1.data(), invalid_map.data()) !=
                  FULLMAG_FEM_OK, "reject non-finite IEC J2 map");
        check(fullmag_fem_mtj_compute_effective_fields_v1(cpu) == FULLMAG_FEM_OK,
              "recompute after rejected mapped IEC");
        fullmag_fem_mtj_interfaces_state_v1 after_map_reject{};
        init_mtj_prefix(after_map_reject);
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu, &after_map_reject) == FULLMAG_FEM_OK,
              "query mapped CPU state after rejection");
        check_near_rel(after_map_reject.iec_energy_j, mapped_cpu.iec_energy_j, 1.0e-14, 1.0e-30,
                       "mapped IEC rollback energy");
        check_near_rel(after_map_reject.max_iec_field_apm, mapped_cpu.max_iec_field_apm, 1.0e-14, 1.0e-18,
                       "mapped IEC rollback field");
        check(fullmag_fem_mtj_configure_interfaces_v1(cpu, &cfg) == FULLMAG_FEM_OK, "restore scalar IEC");

        // CPU atomic configure_interfaces_v1 rollback: valid IEC/EB followed by invalid iPMA
        // must fail cleanly and leave previously installed MTJ interfaces completely intact.
        check(fullmag_fem_mtj_configure_interfaces_v1(cpu, &cfg) == FULLMAG_FEM_OK, "CPU restore before atomic cfg test");
        fullmag_fem_mtj_interfaces_state_v1 pre_atomic_cpu{};
        init_mtj_prefix(pre_atomic_cpu);
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu, &pre_atomic_cpu) == FULLMAG_FEM_OK, "query pre_atomic_cpu");

        auto bad_iec = iec;
        bad_iec.j1_j_per_m2 = -5.0e-3;
        auto bad_eb = eb;
        bad_eb.j_eb_j_per_m2 = 2.5e-3;
        auto bad_ipma = ipma;
        bad_ipma.barrier_thickness_m = -1.0;
        fullmag_fem_mtj_interfaces_config_v1 bad_cpu_cfg = cfg;
        bad_cpu_cfg.iec_terms = &bad_iec;
        bad_cpu_cfg.eb_terms = &bad_eb;
        bad_cpu_cfg.ipma_terms = &bad_ipma;
        check(
            fullmag_fem_mtj_configure_interfaces_v1(cpu, &bad_cpu_cfg) != FULLMAG_FEM_OK,
            "atomic CPU configure_interfaces_v1 must reject invalid iPMA thickness");
        check(fullmag_fem_mtj_compute_effective_fields_v1(cpu) == FULLMAG_FEM_OK, "CPU recompute after atomic reject");
        fullmag_fem_mtj_interfaces_state_v1 post_atomic_cpu{};
        init_mtj_prefix(post_atomic_cpu);
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu, &post_atomic_cpu) == FULLMAG_FEM_OK, "query post_atomic_cpu");
        check_near_rel(post_atomic_cpu.iec_energy_j, pre_atomic_cpu.iec_energy_j, 1.0e-14, 1.0e-30, "CPU atomic cfg rollback E_iec");
        check_near_rel(post_atomic_cpu.eb_energy_j, pre_atomic_cpu.eb_energy_j, 1.0e-14, 1.0e-30, "CPU atomic cfg rollback E_eb");
        check_near_rel(post_atomic_cpu.ipma_energy_j, pre_atomic_cpu.ipma_energy_j, 1.0e-14, 1.0e-30, "CPU atomic cfg rollback E_ipma");
        check_near_rel(post_atomic_cpu.max_iec_field_apm, pre_atomic_cpu.max_iec_field_apm, 1.0e-14, 1.0e-18, "CPU atomic cfg rollback max_H_iec");
        check_near_rel(post_atomic_cpu.max_eb_field_apm, pre_atomic_cpu.max_eb_field_apm, 1.0e-14, 1.0e-18, "CPU atomic cfg rollback max_H_eb");
        check_near_rel(post_atomic_cpu.max_ipma_field_apm, pre_atomic_cpu.max_ipma_field_apm, 1.0e-14, 1.0e-18, "CPU atomic cfg rollback max_H_ipma");
        fullmag_fem_backend_destroy(cpu);

        // Fresh CPU reference backend for RK4 energy parity check.
        fullmag_fem_backend *cpu_rk_ref = make_backend(-1);
        check(cpu_rk_ref != nullptr, "create CPU RK4 ref backend");
        check(fullmag_fem_mtj_configure_interfaces_v1(cpu_rk_ref, &cfg) == FULLMAG_FEM_OK, "CPU RK4 configure");
        fullmag_fem_step_stats cpu_rk_step{};
        fullmag_fem_step_stats cpu_rk_snap{};
        check(fullmag_fem_backend_step(cpu_rk_ref, 1.0e-13, &cpu_rk_step) == FULLMAG_FEM_OK, "CPU RK4 ref step");
        check(fullmag_fem_backend_snapshot_stats(cpu_rk_ref, &cpu_rk_snap) == FULLMAG_FEM_OK, "CPU RK4 ref snapshot");
        check_near_rel(
            cpu_rk_step.total_energy_joules,
            cpu_rk_snap.total_energy_joules,
            1.0e-12,
            1.0e-30,
            "CPU RK4 step vs post-step snapshot E_total");
        fullmag_fem_backend_destroy(cpu_rk_ref);

        // Fresh CPU reference backend matching GPU PG-BB start state.
        fullmag_fem_backend *cpu_ref = make_backend(-1);
        if (cpu_ref == nullptr) {
            std::fprintf(
                stderr,
                "CPU ref backend create error: %s\n",
                fullmag_fem_backend_last_error(nullptr));
        }
        check(cpu_ref != nullptr, "create CPU ref backend");
        check(fullmag_fem_mtj_configure_interfaces_v1(cpu_ref, &cfg) == FULLMAG_FEM_OK, "CPU ref configure");

        CpuParityReference ref{};
        init_mtj_prefix(ref.state);
        ref.rk_total_energy_joules = cpu_rk_step.total_energy_joules;
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu_ref, &ref.state) == FULLMAG_FEM_OK, "query cpu_ref");
        init_mtj_prefix(ref.mapped_state);
        check(fullmag_fem_mtj_configure_interfaces_v2(
                  cpu_ref, &cfg, 6u, kParityMapJ1.data(), kParityMapJ2.data()) == FULLMAG_FEM_OK,
              "CPU mapped parity configure");
        check(fullmag_fem_mtj_query_interfaces_state_v1(cpu_ref, &ref.mapped_state) == FULLMAG_FEM_OK,
              "query CPU mapped parity state");
        check(fullmag_fem_mtj_configure_interfaces_v1(cpu_ref, &cfg) == FULLMAG_FEM_OK,
              "restore CPU scalar parity state");

        fullmag_fem_step_stats cpu_relax{};
        fullmag_fem_step_stats cpu_relax_snap{};
        check(
            fullmag_fem_backend_relax_step(cpu_ref, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &cpu_relax) ==
                FULLMAG_FEM_OK,
            "CPU ref PG-BB");
        check(fullmag_fem_backend_snapshot_stats(cpu_ref, &cpu_relax_snap) == FULLMAG_FEM_OK, "CPU PG-BB snapshot");
        check_near_rel(
            cpu_relax.total_energy_joules,
            cpu_relax_snap.total_energy_joules,
            1.0e-12,
            1.0e-30,
            "CPU PG-BB step vs post-step snapshot E_total");
        ref.relax_total_energy_joules = cpu_relax.total_energy_joules;
        fullmag_fem_backend_destroy(cpu_ref);
        ref.ncg_energies = ncg_energies(-1);

        const bool ok = write_all(pipe_fds[1], &ref, sizeof(ref));
        close(pipe_fds[1]);
        std::fflush(nullptr);
        _exit(ok ? 0 : 2);
    }

    close(pipe_fds[1]);
    CpuParityReference cpu_ref_out{};
    const bool read_ok = read_all(pipe_fds[0], &cpu_ref_out, sizeof(cpu_ref_out));
    close(pipe_fds[0]);

    int status = 0;
    pid_t waited = -1;
    do {
        waited = waitpid(child, &status, 0);
    } while (waited < 0 && errno == EINTR);
    check(waited == child && WIFEXITED(status) && WEXITSTATUS(status) == 0,
          "CPU MTJ parity subprocess failed");
    check(read_ok, "failed to receive CPU MTJ parity reference from subprocess");

    if (has_usable_cuda_device()) {
        // GPU RK4 step vs post-step readback vs CPU parity (catches double-counted MTJ energy).
        fullmag_fem_backend *gpu_rk_backend = make_backend(0);
        check(gpu_rk_backend != nullptr, "create GPU RK4 backend");
        check(
            fullmag_fem_backend_set_gpu_execution_request_v1(
                gpu_rk_backend, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
            "strict device request for RK4");
        check(fullmag_fem_mtj_configure_interfaces_v1(gpu_rk_backend, &cfg) == FULLMAG_FEM_OK, "GPU RK4 configure");
        fullmag_fem_step_stats gpu_rk_step{};
        fullmag_fem_step_stats gpu_rk_snap{};
        check(fullmag_fem_backend_step(gpu_rk_backend, 1.0e-13, &gpu_rk_step) == FULLMAG_FEM_OK, "GPU RK4 step");
        check(fullmag_fem_backend_snapshot_stats(gpu_rk_backend, &gpu_rk_snap) == FULLMAG_FEM_OK, "GPU RK4 snapshot");
        check_near_rel(
            gpu_rk_step.total_energy_joules,
            gpu_rk_snap.total_energy_joules,
            1.0e-12,
            1.0e-30,
            "GPU RK4 step vs post-step snapshot E_total (no double counting)");
        check_near_rel(
            gpu_rk_step.total_energy_joules,
            cpu_ref_out.rk_total_energy_joules,
            1.0e-11,
            1.0e-28,
            "GPU<->CPU RK4 total_energy_joules");
        fullmag_fem_backend_destroy(gpu_rk_backend);

        fullmag_fem_backend *gpu = make_backend(0);
        if (gpu == nullptr) {
            std::fprintf(
                stderr,
                "GPU backend create error: %s\n",
                fullmag_fem_backend_last_error(nullptr));
        }
        check(gpu != nullptr, "create GPU backend");
        use_raw_gpu_direction(gpu);
        check(
            fullmag_fem_backend_set_gpu_execution_request_v1(
                gpu, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
            "strict device request");
        check(fullmag_fem_mtj_configure_interfaces_v1(gpu, &cfg) == FULLMAG_FEM_OK, "GPU configure");

        fullmag_fem_mtj_interfaces_state_v1 s_gpu{};
        init_mtj_prefix(s_gpu);
        check(fullmag_fem_mtj_query_interfaces_state_v1(gpu, &s_gpu) == FULLMAG_FEM_OK, "query gpu");
        check(s_gpu.gpu_ready == 1, "gpu_ready == 1");

        check_near_rel(s_gpu.iec_energy_j, cpu_ref_out.state.iec_energy_j, 1.0e-12, 1.0e-30, "GPU<->CPU E_iec");
        check_near_rel(s_gpu.eb_energy_j, cpu_ref_out.state.eb_energy_j, 1.0e-12, 1.0e-30, "GPU<->CPU E_eb");
        check_near_rel(s_gpu.ipma_energy_j, cpu_ref_out.state.ipma_energy_j, 1.0e-12, 1.0e-30, "GPU<->CPU E_ipma");
        check_near_rel(s_gpu.max_iec_field_apm, cpu_ref_out.state.max_iec_field_apm, 1.0e-12, 1.0e-18, "GPU<->CPU max_H_iec");
        check_near_rel(s_gpu.max_eb_field_apm, cpu_ref_out.state.max_eb_field_apm, 1.0e-12, 1.0e-18, "GPU<->CPU max_H_eb");
        check_near_rel(s_gpu.max_ipma_field_apm, cpu_ref_out.state.max_ipma_field_apm, 1.0e-12, 1.0e-18, "GPU<->CPU max_H_ipma");

        // Reconfigure an already resident interface twice to exercise coefficient reupload.
        auto alternate_j1 = kParityMapJ1;
        alternate_j1[0] *= 2.0;
        check(fullmag_fem_mtj_configure_interfaces_v2(
                  gpu, &cfg, 6u, alternate_j1.data(), kParityMapJ2.data()) == FULLMAG_FEM_OK,
              "GPU alternate mapped configure");
        check(fullmag_fem_mtj_configure_interfaces_v2(
                  gpu, &cfg, 6u, kParityMapJ1.data(), kParityMapJ2.data()) == FULLMAG_FEM_OK,
              "GPU mapped reconfigure");
        fullmag_fem_mtj_interfaces_state_v1 mapped_gpu{};
        init_mtj_prefix(mapped_gpu);
        check(fullmag_fem_mtj_query_interfaces_state_v1(gpu, &mapped_gpu) == FULLMAG_FEM_OK,
              "query GPU mapped state");
        check_near_rel(mapped_gpu.iec_energy_j, cpu_ref_out.mapped_state.iec_energy_j,
                       1.0e-12, 1.0e-30, "mapped GPU<->CPU E_iec");
        check_near_rel(mapped_gpu.max_iec_field_apm, cpu_ref_out.mapped_state.max_iec_field_apm,
                       1.0e-12, 1.0e-18, "mapped GPU<->CPU max_H_iec");
        check(fullmag_fem_mtj_configure_interfaces_v1(gpu, &cfg) == FULLMAG_FEM_OK,
              "restore GPU scalar parity state");

        // GPU atomic configure_interfaces_v1 rollback: valid altered IEC/EB/iPMA paired with
        // host-only dynamic BarrierVoltageView fails after CPU-side mutation and must roll back
        // all CPU & GPU interface handles/fields atomically.
        const double host_only_v = 0.4;
        fullmag_fem_mtj_barrier_voltage_view_v1 host_only_view{};
        init_mtj_prefix(host_only_view);
        host_only_view.host_delta_phi_per_facet = &host_only_v;
        host_only_view.facet_count = 1u;
        host_only_view.revision = 10u;
        host_only_view.m_dependent_nonvariational = 1;
        auto alt_iec = iec;
        alt_iec.j1_j_per_m2 = -4.0e-3;
        auto alt_eb = eb;
        alt_eb.j_eb_j_per_m2 = 2.0e-3;
        auto alt_ipma = ipma;
        alt_ipma.ks0_j_per_m2 = 0.5e-3;
        fullmag_fem_mtj_interfaces_config_v1 bad_gpu_cfg = cfg;
        bad_gpu_cfg.iec_terms = &alt_iec;
        bad_gpu_cfg.eb_terms = &alt_eb;
        bad_gpu_cfg.ipma_terms = &alt_ipma;
        bad_gpu_cfg.barrier_voltage_view = &host_only_view;
        check(
            fullmag_fem_mtj_configure_interfaces_v1(gpu, &bad_gpu_cfg) != FULLMAG_FEM_OK,
            "atomic GPU configure_interfaces_v1 must reject host-only dynamic BarrierVoltageView");
        check(fullmag_fem_mtj_compute_effective_fields_v1(gpu) == FULLMAG_FEM_OK, "GPU recompute after atomic rollback");
        fullmag_fem_mtj_interfaces_state_v1 s_gpu_atomic{};
        init_mtj_prefix(s_gpu_atomic);
        check(fullmag_fem_mtj_query_interfaces_state_v1(gpu, &s_gpu_atomic) == FULLMAG_FEM_OK, "query GPU after atomic rollback");
        check_near_rel(s_gpu_atomic.iec_energy_j, s_gpu.iec_energy_j, 1.0e-14, 1.0e-30, "GPU atomic rollback E_iec");
        check_near_rel(s_gpu_atomic.eb_energy_j, s_gpu.eb_energy_j, 1.0e-14, 1.0e-30, "GPU atomic rollback E_eb");
        check_near_rel(s_gpu_atomic.ipma_energy_j, s_gpu.ipma_energy_j, 1.0e-14, 1.0e-30, "GPU atomic rollback E_ipma");
        check_near_rel(s_gpu_atomic.max_iec_field_apm, s_gpu.max_iec_field_apm, 1.0e-14, 1.0e-18, "GPU atomic rollback max_H_iec");
        check_near_rel(s_gpu_atomic.max_eb_field_apm, s_gpu.max_eb_field_apm, 1.0e-14, 1.0e-18, "GPU atomic rollback max_H_eb");
        check_near_rel(s_gpu_atomic.max_ipma_field_apm, s_gpu.max_ipma_field_apm, 1.0e-14, 1.0e-18, "GPU atomic rollback max_H_ipma");

        // GPU failed RK step must roll back device MTJ scalar results & slot31 (not leave trial-stage values).
        fullmag_fem_mtj_interfaces_state_v1 pre_rk_mtj{};
        init_mtj_prefix(pre_rk_mtj);
        check(fullmag_fem_mtj_query_interfaces_state_v1(gpu, &pre_rk_mtj) == FULLMAG_FEM_OK, "GPU pre-rollback MTJ query");
        fullmag_fem_step_stats pre_rk_stats{};
        check(fullmag_fem_backend_snapshot_stats(gpu, &pre_rk_stats) == FULLMAG_FEM_OK, "GPU pre-rollback snapshot");
        gpu->context.stepper.failure_injection.next =
            fullmag::fem::RkStepFailurePoint::DuringFinalStatistics;
        fullmag_fem_step_stats failed_rk_stats{};
        check(fullmag_fem_backend_step(gpu, 5.0e-13, &failed_rk_stats) != FULLMAG_FEM_OK, "GPU injected RK failure must fail closed");
        gpu->context.stepper.failure_injection.next = fullmag::fem::RkStepFailurePoint::None;
        fullmag_fem_mtj_interfaces_state_v1 post_rk_mtj{};
        init_mtj_prefix(post_rk_mtj);
        check(fullmag_fem_mtj_query_interfaces_state_v1(gpu, &post_rk_mtj) == FULLMAG_FEM_OK, "GPU post-rollback MTJ query");
        fullmag_fem_step_stats post_rk_stats{};
        check(fullmag_fem_backend_snapshot_stats(gpu, &post_rk_stats) == FULLMAG_FEM_OK, "GPU post-rollback snapshot");
        check(post_rk_stats.step == pre_rk_stats.step, "GPU RK rollback preserves step");
        check_near_rel(post_rk_stats.time_seconds, pre_rk_stats.time_seconds, 1.0e-15, 1.0e-30, "GPU RK rollback preserves time_seconds");
        check_near_rel(post_rk_stats.total_energy_joules, pre_rk_stats.total_energy_joules, 1.0e-13, 1.0e-30, "GPU RK rollback total_energy_joules");
        check_near_rel(post_rk_mtj.iec_energy_j, pre_rk_mtj.iec_energy_j, 1.0e-13, 1.0e-30, "GPU RK rollback E_iec");
        check_near_rel(post_rk_mtj.eb_energy_j, pre_rk_mtj.eb_energy_j, 1.0e-13, 1.0e-30, "GPU RK rollback E_eb");
        check_near_rel(post_rk_mtj.ipma_energy_j, pre_rk_mtj.ipma_energy_j, 1.0e-13, 1.0e-30, "GPU RK rollback E_ipma");
        check_near_rel(post_rk_mtj.variational_energy_j, pre_rk_mtj.variational_energy_j, 1.0e-13, 1.0e-30, "GPU RK rollback E_variational");
        check_near_rel(post_rk_mtj.max_iec_field_apm, pre_rk_mtj.max_iec_field_apm, 1.0e-13, 1.0e-18, "GPU RK rollback max_H_iec");
        check_near_rel(post_rk_mtj.max_eb_field_apm, pre_rk_mtj.max_eb_field_apm, 1.0e-13, 1.0e-18, "GPU RK rollback max_H_eb");
        check_near_rel(post_rk_mtj.max_ipma_field_apm, pre_rk_mtj.max_ipma_field_apm, 1.0e-13, 1.0e-18, "GPU RK rollback max_H_ipma");

        fullmag_fem_step_stats gpu_relax{};
        fullmag_fem_step_stats gpu_relax_snap{};
        const int pgbb_rc = fullmag_fem_backend_relax_step(
            gpu, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &gpu_relax);
        if (pgbb_rc != FULLMAG_FEM_OK) {
            std::fprintf(
                stderr,
                "GPU PG-BB failed (rc=%d): %s\n",
                pgbb_rc,
                fullmag_fem_backend_last_error(gpu));
        }
        check(pgbb_rc == FULLMAG_FEM_OK, "GPU PG-BB");
        check(fullmag_fem_backend_snapshot_stats(gpu, &gpu_relax_snap) == FULLMAG_FEM_OK, "GPU PG-BB snapshot");
        check_near_rel(
            gpu_relax.total_energy_joules,
            gpu_relax_snap.total_energy_joules,
            1.0e-12,
            1.0e-30,
            "GPU PG-BB step vs post-step snapshot E_total (no double counting)");
        check_near_rel(
            gpu_relax.total_energy_joules,
            cpu_ref_out.relax_total_energy_joules,
            1.0e-11,
            1.0e-28,
            "GPU<->CPU PG-BB total_energy_joules");

        fullmag_fem_backend_destroy(gpu);
        const auto gpu_ncg = ncg_energies(0);
        for (size_t i = 0; i < gpu_ncg.size(); ++i) {
            check_near_rel(gpu_ncg[i], cpu_ref_out.ncg_energies[i], 1.0e-11, 1.0e-28,
                           "GPU<->CPU NCG total_energy_joules");
        }
    } else if (require_cuda_tests_env()) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 set but no usable CUDA device is present");
    }
}
#endif

} // namespace

int main()
{
    test_v3_certificates_and_fail_closed();
    test_cpu_variational_fd_direct();
#if FULLMAG_HAS_MFEM_STACK
    test_c_abi_cpu_and_gpu_parity();
#else
    if (require_cuda_tests_env()) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 requires FULLMAG_HAS_MFEM_STACK");
    }
#endif
    std::printf("PASS: fem_mtj_interfaces_variational_fd_test\n");
    return 0;
}
