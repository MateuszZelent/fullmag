/* Native ABI contract for the bounded element-DG0 Ms workflow. */

#include "fullmag_fem.h"

#include <algorithm>
#include <array>
#include <cerrno>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK && (defined(__unix__) || defined(__linux__))
#include <sys/wait.h>
#include <unistd.h>
#endif

namespace {

constexpr double kEdge = 8.0e-9;
const std::array<double, 12> kNodes = {
    0.0, 0.0, 0.0,
    kEdge, 0.0, 0.0,
    0.0, kEdge, 0.0,
    0.0, 0.0, kEdge,
};
const std::array<std::uint32_t, 4> kElements = {0u, 1u, 2u, 3u};
const std::array<std::uint32_t, 1> kCellTypes = {FULLMAG_FEM_CELL_TET4};
const std::array<std::uint32_t, 2> kCellOffsets = {0u, 4u};
const std::array<std::uint64_t, 1> kCellOrdinals = {0u};
const std::array<std::uint32_t, 1> kElementMarkers = {1u};
const std::array<std::uint32_t, 12> kBoundaryFaces = {
    0u, 2u, 1u,
    0u, 1u, 3u,
    0u, 3u, 2u,
    1u, 2u, 3u,
};
const std::array<std::uint32_t, 4> kBoundaryMarkers = {1u, 1u, 1u, 1u};
const std::array<std::uint32_t, 4> kFacetTypes = {
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
};
const std::array<std::uint32_t, 4> kFacetRoles = {
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
};
const std::array<std::uint32_t, 5> kFacetOffsets = {0u, 3u, 6u, 9u, 12u};
const std::array<std::uint64_t, 4> kFacetOrdinals = {0u, 1u, 2u, 3u};
const std::array<double, 12> kInitialM = {
    1.0, 0.0, 0.0,
    0.9950371902099892, 0.09950371902099892, 0.0,
    0.9950371902099892, 0.0, 0.09950371902099892,
    1.0, 0.0, 0.0,
};
const std::array<double, 1> kElementMs = {8.0e5};

[[noreturn]] void fail(const char *message) {
    std::fprintf(stderr, "FAIL: %s\n", message);
    std::exit(1);
}

void check(bool condition, const char *message) {
    if (!condition) {
        fail(message);
    }
}

const char *last_error(fullmag_fem_backend *backend) {
    const char *message = fullmag_fem_backend_last_error(backend);
    return message == nullptr ? "" : message;
}

fullmag_fem_plan_desc make_dg0_plan() {
    fullmag_fem_plan_desc plan{};
    plan.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    plan.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
    plan.mesh.nodes_xyz = kNodes.data();
    plan.mesh.nodes_xyz_len = kNodes.size();
    plan.mesh.cell_types = kCellTypes.data();
    plan.mesh.cell_types_len = kCellTypes.size();
    plan.mesh.cell_offsets = kCellOffsets.data();
    plan.mesh.cell_offsets_len = kCellOffsets.size();
    plan.mesh.cell_nodes = kElements.data();
    plan.mesh.cell_nodes_len = kElements.size();
    plan.mesh.cell_global_ordinals = kCellOrdinals.data();
    plan.mesh.cell_global_ordinals_len = kCellOrdinals.size();
    plan.mesh.cell_markers = kElementMarkers.data();
    plan.mesh.cell_markers_len = kElementMarkers.size();
    plan.mesh.facet_types = kFacetTypes.data();
    plan.mesh.facet_types_len = kFacetTypes.size();
    plan.mesh.facet_roles = kFacetRoles.data();
    plan.mesh.facet_roles_len = kFacetRoles.size();
    plan.mesh.facet_offsets = kFacetOffsets.data();
    plan.mesh.facet_offsets_len = kFacetOffsets.size();
    plan.mesh.facet_nodes = kBoundaryFaces.data();
    plan.mesh.facet_nodes_len = kBoundaryFaces.size();
    plan.mesh.facet_global_ordinals = kFacetOrdinals.data();
    plan.mesh.facet_global_ordinals_len = kFacetOrdinals.size();
    plan.mesh.facet_markers = kBoundaryMarkers.data();
    plan.mesh.facet_markers_len = kBoundaryMarkers.size();
    plan.material.saturation_magnetisation = 8.0e5;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = 0.1;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1u;
    plan.hmax = kEdge;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK23_BS;
    plan.enable_exchange = 1;
    plan.initial_magnetization_xyz = kInitialM.data();
    plan.initial_magnetization_len = kInitialM.size();
    plan.dt_seconds = 1.0e-18;
    plan.ms_element_field = kElementMs.data();
    plan.ms_element_field_len = kElementMs.size();
    plan.use_consistent_mass = 1;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.eager_initial_effective_field = 1;
    return plan;
}

void ordinary_cpu_rk_remains_executable() {
    auto plan = make_dg0_plan();
    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    check(backend != nullptr, "ordinary CPU DG0 backend creation must remain executable");
    fullmag_fem_step_stats stats{};
    const int status = fullmag_fem_backend_step(backend, plan.dt_seconds, &stats);
    if (status != FULLMAG_FEM_OK) {
        std::fprintf(stderr, "ordinary CPU DG0 RK error: %s\n", last_error(backend));
        fail("ordinary CPU DG0 RK step must remain executable");
    }
    fullmag_fem_backend_destroy(backend);
}

void reusable_time_handle_rejects_every_direct_relaxation_algorithm() {
    auto plan = make_dg0_plan();
    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    check(backend != nullptr, "reusable CPU DG0 backend creation");
    const fullmag_fem_relax_algorithm algorithms[] = {
        FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB,
        FULLMAG_FEM_RELAX_NONLINEAR_CG,
        FULLMAG_FEM_RELAX_TANGENT_PLANE_IMPLICIT,
    };
    for (const auto algorithm : algorithms) {
        fullmag_fem_step_stats stats{};
        const int status = fullmag_fem_backend_relax_step(backend, algorithm, &stats);
        check(status == FULLMAG_FEM_ERR_UNAVAILABLE, "DG0 direct relaxation must fail unavailable");
        check(
            std::strstr(last_error(backend), "Ms_element_field") != nullptr &&
                std::strstr(last_error(backend), "relaxation") != nullptr,
            "DG0 direct relaxation error must name material and workflow");
    }
    fullmag_fem_backend_destroy(backend);
}

void llg_overdamped_plan_rejects_at_backend_creation() {
    auto plan = make_dg0_plan();
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 0;
    plan.relax_stop.has_torque_tolerance_apm = 1;
    plan.relax_stop.torque_tolerance_apm = 1.0e-4;
    plan.relax_stop.has_max_steps = 1;
    plan.relax_stop.max_steps = 8u;
    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    check(backend == nullptr, "DG0 LLG-overdamped plan must fail at native backend creation");
    check(
        std::strstr(last_error(nullptr), "Ms_element_field") != nullptr &&
            std::strstr(last_error(nullptr), "relaxation") != nullptr,
        "DG0 LLG-overdamped creation error must name material and workflow");
}

void prescribed_sot_plan_rejects_at_backend_creation() {
    auto plan = make_dg0_plan();
    plan.has_prescribed_sot = 1;
    plan.sot_formula_version = FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1;
    plan.sot_current_density_am2 = 1.0e11;
    plan.sot_xi_dl = 0.12;
    plan.sot_xi_fl = -0.02;
    plan.sot_thickness = 1.5e-9;
    plan.sot_envelope_value = 1.0;
    plan.sot_sigma[1] = 1.0;
    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    if (backend != nullptr) {
        fullmag_fem_backend_destroy(backend);
        fail("DG0 Ms with prescribed SOT must fail at native backend creation");
    }
    check(
        std::strstr(last_error(nullptr), "Ms_element_field") != nullptr &&
            std::strstr(last_error(nullptr), "prescribed SOT") != nullptr,
        "DG0 prescribed-SOT creation error must name material and owner");
}

// Two disjoint congruent tetrahedra: A (nodes 0-3) with Ms=400 kA/m and
// m=+x, B (nodes 4-7) with Ms=800 kA/m and m=-x.  The DG0 moment-weighted
// object average is sum(Ms_e V_e <m>_e) / sum(Ms_e V_e).
constexpr double kShift = 3.0 * kEdge;
const std::array<double, 24> kPairNodes = {
    0.0, 0.0, 0.0,
    kEdge, 0.0, 0.0,
    0.0, kEdge, 0.0,
    0.0, 0.0, kEdge,
    kShift, 0.0, 0.0,
    kShift + kEdge, 0.0, 0.0,
    kShift, kEdge, 0.0,
    kShift, 0.0, kEdge,
};
const std::array<std::uint32_t, 8> kPairElements = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u};
const std::array<std::uint32_t, 2> kPairCellTypes = {
    FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
};
const std::array<std::uint32_t, 3> kPairCellOffsets = {0u, 4u, 8u};
const std::array<std::uint64_t, 2> kPairCellOrdinals = {0u, 1u};
const std::array<std::uint32_t, 2> kPairElementMarkers = {1u, 1u};
const std::array<std::uint32_t, 24> kPairBoundaryFaces = {
    0u, 2u, 1u,
    0u, 1u, 3u,
    0u, 3u, 2u,
    1u, 2u, 3u,
    4u, 6u, 5u,
    4u, 5u, 7u,
    4u, 7u, 6u,
    5u, 6u, 7u,
};
const std::array<std::uint32_t, 8> kPairBoundaryMarkers = {1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u};
const std::array<std::uint32_t, 8> kPairFacetTypes = {
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
};
const std::array<std::uint32_t, 8> kPairFacetRoles = {
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
};
const std::array<std::uint32_t, 9> kPairFacetOffsets = {0u, 3u, 6u, 9u, 12u, 15u, 18u, 21u, 24u};
const std::array<std::uint64_t, 8> kPairFacetOrdinals = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u};
const std::array<double, 24> kPairInitialM = {
    1.0, 0.0, 0.0,
    1.0, 0.0, 0.0,
    1.0, 0.0, 0.0,
    1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
};
const std::array<double, 2> kPairElementMs = {4.0e5, 8.0e5};

fullmag_fem_plan_desc make_dg0_pair_plan() {
    fullmag_fem_plan_desc plan = make_dg0_plan();
    plan.mesh.nodes_xyz = kPairNodes.data();
    plan.mesh.nodes_xyz_len = kPairNodes.size();
    plan.mesh.cell_types = kPairCellTypes.data();
    plan.mesh.cell_types_len = kPairCellTypes.size();
    plan.mesh.cell_offsets = kPairCellOffsets.data();
    plan.mesh.cell_offsets_len = kPairCellOffsets.size();
    plan.mesh.cell_nodes = kPairElements.data();
    plan.mesh.cell_nodes_len = kPairElements.size();
    plan.mesh.cell_global_ordinals = kPairCellOrdinals.data();
    plan.mesh.cell_global_ordinals_len = kPairCellOrdinals.size();
    plan.mesh.cell_markers = kPairElementMarkers.data();
    plan.mesh.cell_markers_len = kPairElementMarkers.size();
    plan.mesh.facet_types = kPairFacetTypes.data();
    plan.mesh.facet_types_len = kPairFacetTypes.size();
    plan.mesh.facet_roles = kPairFacetRoles.data();
    plan.mesh.facet_roles_len = kPairFacetRoles.size();
    plan.mesh.facet_offsets = kPairFacetOffsets.data();
    plan.mesh.facet_offsets_len = kPairFacetOffsets.size();
    plan.mesh.facet_nodes = kPairBoundaryFaces.data();
    plan.mesh.facet_nodes_len = kPairBoundaryFaces.size();
    plan.mesh.facet_global_ordinals = kPairFacetOrdinals.data();
    plan.mesh.facet_global_ordinals_len = kPairFacetOrdinals.size();
    plan.mesh.facet_markers = kPairBoundaryMarkers.data();
    plan.mesh.facet_markers_len = kPairBoundaryMarkers.size();
    plan.initial_magnetization_xyz = kPairInitialM.data();
    plan.initial_magnetization_len = kPairInitialM.size();
    plan.ms_element_field = kPairElementMs.data();
    plan.ms_element_field_len = kPairElementMs.size();
    return plan;
}

const std::array<double, 24> kSharedNodeTetNodes = {
    0.0, 0.0, 0.0,
    kEdge, 0.0, 0.0,
    0.0, kEdge, 0.0,
    0.0, 0.0, kEdge,
    kEdge, kEdge, kEdge,
    -kEdge, 0.0, 0.0,
    0.0, -kEdge, 0.0,
    0.0, 0.0, -kEdge,
};
const std::array<std::uint32_t, 20> kSharedNodeTetElements = {
    0u, 1u, 2u, 3u,
    1u, 2u, 3u, 4u,
    0u, 3u, 2u, 5u,
    0u, 1u, 3u, 6u,
    0u, 2u, 1u, 7u,
};
const std::array<std::uint32_t, 5> kSharedNodeTetCellTypes = {
    FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
    FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
};
const std::array<std::uint32_t, 6> kSharedNodeTetCellOffsets = {
    0u, 4u, 8u, 12u, 16u, 20u,
};
const std::array<std::uint64_t, 5> kSharedNodeTetCellOrdinals = {0u, 1u, 2u, 3u, 4u};
const std::array<std::uint32_t, 5> kSharedNodeTetElementMarkers = {1u, 1u, 1u, 1u, 1u};
const std::array<std::uint32_t, 5> kSharedNodeTetInactiveMarkers = {1u, 0u, 0u, 0u, 0u};
const std::array<std::uint32_t, 36> kSharedNodeTetBoundaryFaces = {
    1u, 2u, 4u, 1u, 3u, 4u, 2u, 3u, 4u,
    0u, 3u, 5u, 0u, 2u, 5u, 3u, 2u, 5u,
    0u, 1u, 6u, 0u, 3u, 6u, 1u, 3u, 6u,
    0u, 2u, 7u, 0u, 1u, 7u, 2u, 1u, 7u,
};
const std::array<std::uint32_t, 12> kSharedNodeTetBoundaryMarkers = {
    1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u, 1u,
};
const std::array<std::uint32_t, 12> kSharedNodeTetFacetTypes = {
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
};
const std::array<std::uint32_t, 12> kSharedNodeTetFacetRoles = {
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
};
const std::array<std::uint32_t, 13> kSharedNodeTetFacetOffsets = {
    0u, 3u, 6u, 9u, 12u, 15u, 18u, 21u, 24u, 27u, 30u, 33u, 36u,
};
const std::array<std::uint64_t, 12> kSharedNodeTetFacetOrdinals = {
    0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u,
};
const std::array<double, 24> kSharedNodeTetInitialM = {
    1.0, 0.0, 0.0,
    1.0, 0.0, 0.0,
    1.0, 0.0, 0.0,
    1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
    -1.0, 0.0, 0.0,
};
const std::array<double, 5> kSharedNodeTetElementMs = {
    8.0e5, 4.0e5, 4.0e5, 4.0e5, 4.0e5,
};

fullmag_fem_plan_desc make_dg0_shared_node_plan() {
    fullmag_fem_plan_desc plan = make_dg0_plan();
    plan.mesh.nodes_xyz = kSharedNodeTetNodes.data();
    plan.mesh.nodes_xyz_len = kSharedNodeTetNodes.size();
    plan.mesh.cell_types = kSharedNodeTetCellTypes.data();
    plan.mesh.cell_types_len = kSharedNodeTetCellTypes.size();
    plan.mesh.cell_offsets = kSharedNodeTetCellOffsets.data();
    plan.mesh.cell_offsets_len = kSharedNodeTetCellOffsets.size();
    plan.mesh.cell_nodes = kSharedNodeTetElements.data();
    plan.mesh.cell_nodes_len = kSharedNodeTetElements.size();
    plan.mesh.cell_global_ordinals = kSharedNodeTetCellOrdinals.data();
    plan.mesh.cell_global_ordinals_len = kSharedNodeTetCellOrdinals.size();
    plan.mesh.cell_markers = kSharedNodeTetElementMarkers.data();
    plan.mesh.cell_markers_len = kSharedNodeTetElementMarkers.size();
    plan.mesh.facet_types = kSharedNodeTetFacetTypes.data();
    plan.mesh.facet_types_len = kSharedNodeTetFacetTypes.size();
    plan.mesh.facet_roles = kSharedNodeTetFacetRoles.data();
    plan.mesh.facet_roles_len = kSharedNodeTetFacetRoles.size();
    plan.mesh.facet_offsets = kSharedNodeTetFacetOffsets.data();
    plan.mesh.facet_offsets_len = kSharedNodeTetFacetOffsets.size();
    plan.mesh.facet_nodes = kSharedNodeTetBoundaryFaces.data();
    plan.mesh.facet_nodes_len = kSharedNodeTetBoundaryFaces.size();
    plan.mesh.facet_global_ordinals = kSharedNodeTetFacetOrdinals.data();
    plan.mesh.facet_global_ordinals_len = kSharedNodeTetFacetOrdinals.size();
    plan.mesh.facet_markers = kSharedNodeTetBoundaryMarkers.data();
    plan.mesh.facet_markers_len = kSharedNodeTetBoundaryMarkers.size();
    plan.initial_magnetization_xyz = kSharedNodeTetInitialM.data();
    plan.initial_magnetization_len = kSharedNodeTetInitialM.size();
    plan.ms_element_field = kSharedNodeTetElementMs.data();
    plan.ms_element_field_len = kSharedNodeTetElementMs.size();
    return plan;
}

void check_average_m(
    fullmag_fem_backend *backend,
    const std::uint32_t *nodes,
    std::uint64_t node_count,
    double expected_mx,
    const char *message) {
    std::array<double, 3> average = {0.0, 0.0, 0.0};
    const int status = fullmag_fem_backend_average_m_for_nodes_f64(
        backend, nodes, node_count, average.data(), average.size());
    if (status != FULLMAG_FEM_OK) {
        std::fprintf(stderr, "per-object average error: %s\n", last_error(backend));
        fail(message);
    }
    std::fprintf(
        stderr,
        "per-object average (%llu nodes): mx=%.17g my=%.17g mz=%.17g expected mx=%.17g\n",
        static_cast<unsigned long long>(node_count),
        average[0],
        average[1],
        average[2],
        expected_mx);
    check(
        std::abs(average[0] - expected_mx) <= 1.0e-12 &&
            std::abs(average[1]) <= 1.0e-12 && std::abs(average[2]) <= 1.0e-12,
        message);
}

void per_object_average_m_uses_element_moment_weights() {
    auto plan = make_dg0_pair_plan();
    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    if (backend == nullptr) {
        std::fprintf(stderr, "DG0 pair backend creation error: %s\n", last_error(nullptr));
        fail("DG0 pair backend creation must succeed for the per-object average oracle");
    }
    const std::array<std::uint32_t, 8> both = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u};
    const std::array<std::uint32_t, 4> first = {0u, 1u, 2u, 3u};
    const std::array<std::uint32_t, 4> second = {4u, 5u, 6u, 7u};
    // (400e3 * V * (+1) + 800e3 * V * (-1)) / (1200e3 * V) = -1/3.  A nodal
    // or scalar Ms weight would give 0 here, because both tetrahedra have the
    // same lumped volume.
    check_average_m(
        backend, both.data(), both.size(), -1.0 / 3.0,
        "object containing both DG0 elements must use the Ms_e V_e moment weights");
    check_average_m(
        backend, first.data(), first.size(), 1.0,
        "object containing only the 400 kA/m element must average to +x");
    check_average_m(
        backend, second.data(), second.size(), -1.0,
        "object containing only the 800 kA/m element must average to -x");
    fullmag_fem_backend_destroy(backend);
}

void element_set_average_excludes_a_foreign_tet_inside_the_object_node_set() {
    auto plan = make_dg0_shared_node_plan();
    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    if (backend == nullptr) {
        std::fprintf(stderr, "shared-node DG0 backend creation error: %s\n", last_error(nullptr));
        fail("shared-node DG0 backend creation must succeed for the element-set oracle");
    }

    // The central foreign tetra uses nodes 0-3. Each of the four selected
    // exterior tetrahedra shares one central face, so their ordinary object
    // node set also contains all four central-tetra vertices. The legacy
    // node-set predicate therefore includes the foreign tetra.
    const std::array<std::uint32_t, 8> object_nodes = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u};
    check_average_m(
        backend,
        object_nodes.data(),
        object_nodes.size(),
        9.0 / 14.0,
        "node-set reduction oracle must include the central foreign tetra");

    const std::array<std::uint32_t, 4> selected_elements = {1u, 2u, 3u, 4u};
    const auto check_element_average = [&](
        const std::uint32_t *elements,
        std::uint64_t element_count,
        double expected_mx,
        const char *message) {
        std::array<double, 3> average = {0.0, 0.0, 0.0};
        const int status = fullmag_fem_backend_average_m_for_elements_f64(
            backend, elements, element_count, average.data(), average.size());
        if (status != FULLMAG_FEM_OK) {
            std::fprintf(stderr, "element-set average error: %s\n", last_error(backend));
            fail(message);
        }
        check(
            std::abs(average[0] - expected_mx) <= 1.0e-12 &&
                std::abs(average[1]) <= 1.0e-12 &&
                std::abs(average[2]) <= 1.0e-12,
            message);
    };
    // Element 1 has twice the volume of the other tetrahedra. The shared face
    // vertices are +x and the outer apexes are -x, so each selected P1 element
    // averages to +0.5. Including the central element gives
    // (2 * 1 + 5 * 0.5) / (2 + 5) = 9/14 with Ms V weights.
    check_element_average(
        selected_elements.data(), selected_elements.size(), 0.5,
        "exact element-set reduction must exclude the central foreign tetra");
    const std::array<std::uint32_t, 6> duplicated_selection = {0u, 0u, 1u, 2u, 3u, 4u};
    check_element_average(
        duplicated_selection.data(), duplicated_selection.size(), 9.0 / 14.0,
        "duplicate element indices must have set semantics");

    std::array<double, 3> average = {1.0, 1.0, 1.0};
    int status = fullmag_fem_backend_average_m_for_elements_f64(
        backend, nullptr, 0u, average.data(), average.size());
    check(status == FULLMAG_FEM_ERR_INVALID,
        "an empty element set must be rejected");
    status = fullmag_fem_backend_average_m_for_elements_f64(
        nullptr,
        selected_elements.data(),
        selected_elements.size(),
        average.data(),
        average.size());
    check(status == FULLMAG_FEM_ERR_INVALID, "a null backend handle must be rejected");
    status = fullmag_fem_backend_average_m_for_elements_f64(
        backend, nullptr, 1u, average.data(), average.size());
    check(status == FULLMAG_FEM_ERR_INVALID &&
            std::strstr(last_error(backend), "null element_indices") != nullptr,
        "a null element array with positive count must be rejected");
    const std::array<std::uint32_t, 1> out_of_range = {5u};
    status = fullmag_fem_backend_average_m_for_elements_f64(
        backend, out_of_range.data(), out_of_range.size(), average.data(), average.size());
    check(status == FULLMAG_FEM_ERR_INVALID &&
            std::strstr(last_error(backend), "element index out of range") != nullptr,
        "an out-of-range element ordinal must be rejected");
    status = fullmag_fem_backend_average_m_for_elements_f64(
        backend, selected_elements.data(), selected_elements.size(), nullptr, 3u);
    check(status == FULLMAG_FEM_ERR_INVALID, "a null output vector must be rejected");
    status = fullmag_fem_backend_average_m_for_elements_f64(
        backend, selected_elements.data(), selected_elements.size(), average.data(), 2u);
    check(status == FULLMAG_FEM_ERR_INVALID, "a short output vector must be rejected");
    fullmag_fem_backend_destroy(backend);

    auto inactive_plan = make_dg0_shared_node_plan();
    inactive_plan.mesh.cell_markers = kSharedNodeTetInactiveMarkers.data();
    backend = fullmag_fem_backend_create(&inactive_plan);
    if (backend == nullptr) {
        std::fprintf(stderr, "inactive DG0 backend creation error: %s\n", last_error(nullptr));
        fail("inactive-element DG0 backend creation must succeed");
    }
    status = fullmag_fem_backend_average_m_for_elements_f64(
        backend, selected_elements.data(), selected_elements.size(), average.data(), average.size());
    check(
        status == FULLMAG_FEM_OK && average[0] == 0.0 &&
            average[1] == 0.0 && average[2] == 0.0,
        "a set containing only inactive elements must reduce to zero");
    fullmag_fem_backend_destroy(backend);

    auto uniform_plan = make_dg0_plan();
    uniform_plan.ms_element_field = nullptr;
    uniform_plan.ms_element_field_len = 0u;
    backend = fullmag_fem_backend_create(&uniform_plan);
    check(backend != nullptr, "uniform-Ms backend creation for element-average rejection");
    const std::array<std::uint32_t, 1> one_element = {0u};
    status = fullmag_fem_backend_average_m_for_elements_f64(
        backend, one_element.data(), one_element.size(), average.data(), average.size());
    check(status == FULLMAG_FEM_ERR_UNAVAILABLE &&
            std::strstr(last_error(backend), "element-DG0 Ms") != nullptr,
        "element-set average must remain unavailable without element-DG0 Ms");
    fullmag_fem_backend_destroy(backend);
}

#if !FULLMAG_HAS_MFEM_STACK
void dependency_free_average_handle_keeps_dynamics_unavailable() {
    auto plan = make_dg0_plan();
    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    check(backend != nullptr, "DG0 average handle must retain authored consistent-mass policy");
    fullmag_fem_step_stats stats{};
    check(fullmag_fem_backend_step(backend, plan.dt_seconds, &stats) == FULLMAG_FEM_ERR_UNAVAILABLE,
        "preserving mass policy must not enable time integration without MFEM");
    fullmag_fem_backend_destroy(backend);

    plan.use_consistent_mass = 0;
    backend = fullmag_fem_backend_create(&plan);
    check(backend != nullptr,
        "DG0 average handle must accept authored lumped-mass policy");
    check(fullmag_fem_backend_step(backend, plan.dt_seconds, &stats) == FULLMAG_FEM_ERR_UNAVAILABLE,
        "lumped-mass DG0 handle must still keep time integration unavailable without MFEM");
    fullmag_fem_backend_destroy(backend);
}
#endif

#if FULLMAG_HAS_MFEM_STACK && (defined(__unix__) || defined(__linux__))
void touching_conformal_mixed_prism6_dg0_lumped_cpu_gpu_parity() {
    constexpr double xs[4] = {-20.0e-9, -5.0e-9, 5.0e-9, 20.0e-9};
    constexpr double ys[4] = {-20.0e-9, -5.0e-9, 5.0e-9, 20.0e-9};
    constexpr double zs[5] = {-15.0e-9, -2.5e-9, 0.0, 2.5e-9, 15.0e-9};
    constexpr std::uint32_t kNx = 4u;
    constexpr std::uint32_t kNy = 4u;
    constexpr std::uint32_t kNz = 5u;
    constexpr std::uint32_t kOuterMarker = 99u;
    constexpr std::uint32_t kInterfaceMarker = 10u;

    const auto nid = [&](std::uint32_t ix, std::uint32_t iy, std::uint32_t iz) -> std::uint32_t {
        return (iz * kNy + iy) * kNx + ix;
    };

    std::vector<double> nodes_xyz;
    nodes_xyz.reserve(static_cast<std::size_t>(kNx * kNy * kNz) * 3u);
    for (std::uint32_t iz = 0; iz < kNz; ++iz) {
        for (std::uint32_t iy = 0; iy < kNy; ++iy) {
            for (std::uint32_t ix = 0; ix < kNx; ++ix) {
                nodes_xyz.push_back(xs[ix]);
                nodes_xyz.push_back(ys[iy]);
                nodes_xyz.push_back(zs[iz]);
            }
        }
    }

    std::vector<std::uint32_t> cell_types;
    std::vector<std::uint32_t> cell_offsets{0u};
    std::vector<std::uint32_t> cell_nodes;
    std::vector<std::uint64_t> cell_globals;
    std::vector<std::uint32_t> cell_markers;
    std::vector<double> ms_elem;
    std::vector<double> a_elem;
    std::vector<std::uint32_t> bot_layer_elems;
    std::vector<std::uint32_t> top_layer_elems;
    std::vector<std::uint32_t> both_layer_elems;
    std::uint64_t cell_ord = 0u;
    for (std::uint32_t iz = 0; iz + 1u < kNz; ++iz) {
        for (std::uint32_t iy = 0; iy + 1u < kNy; ++iy) {
            for (std::uint32_t ix = 0; ix + 1u < kNx; ++ix) {
                const bool is_bot = (ix == 1u) && (iy == 1u) && (iz == 1u);
                const bool is_top = (ix == 1u) && (iy == 1u) && (iz == 2u);
                const bool is_mag = is_bot || is_top;
                const std::uint32_t marker = is_mag ? 1u : 0u;
                const double elem_ms_val = is_bot ? 8.0e5 : (is_top ? 4.0e5 : 0.0);
                const double elem_a_val = is_bot ? 1.3e-11 : (is_top ? 2.0e-11 : 0.0);
                const std::uint32_t b00 = nid(ix, iy, iz);
                const std::uint32_t b10 = nid(ix + 1u, iy, iz);
                const std::uint32_t b11 = nid(ix + 1u, iy + 1u, iz);
                const std::uint32_t b01 = nid(ix, iy + 1u, iz);
                const std::uint32_t t00 = nid(ix, iy, iz + 1u);
                const std::uint32_t t10 = nid(ix + 1u, iy, iz + 1u);
                const std::uint32_t t11 = nid(ix + 1u, iy + 1u, iz + 1u);
                const std::uint32_t t01 = nid(ix, iy + 1u, iz + 1u);
                const std::array<std::array<std::uint32_t, 6>, 2> prisms{{
                    {b00, b10, b11, t00, t10, t11},
                    {b00, b11, b01, t00, t11, t01},
                }};
                for (const auto &p : prisms) {
                    const auto idx = static_cast<std::uint32_t>(cell_types.size());
                    if (is_bot) bot_layer_elems.push_back(idx);
                    if (is_top) top_layer_elems.push_back(idx);
                    if (is_mag) both_layer_elems.push_back(idx);
                    cell_types.push_back(FULLMAG_FEM_CELL_PRISM6);
                    cell_markers.push_back(marker);
                    ms_elem.push_back(elem_ms_val);
                    a_elem.push_back(elem_a_val);
                    cell_globals.push_back(cell_ord++);
                    cell_nodes.insert(cell_nodes.end(), p.begin(), p.end());
                    cell_offsets.push_back(static_cast<std::uint32_t>(cell_nodes.size()));
                }
            }
        }
    }

    std::vector<std::uint32_t> facet_types;
    std::vector<std::uint32_t> facet_roles;
    std::vector<std::uint32_t> facet_offsets{0u};
    std::vector<std::uint32_t> facet_nodes;
    std::vector<std::uint64_t> facet_globals;
    std::vector<std::uint32_t> facet_markers;
    std::uint64_t facet_ord = 0u;
    const auto add_tri = [&](std::uint32_t a, std::uint32_t b, std::uint32_t c, std::uint32_t role, std::uint32_t marker) {
        facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        facet_roles.push_back(role);
        facet_markers.push_back(marker);
        facet_globals.push_back(facet_ord++);
        facet_nodes.push_back(a); facet_nodes.push_back(b); facet_nodes.push_back(c);
        facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
    };
    const auto add_quad = [&](std::uint32_t a, std::uint32_t b, std::uint32_t c, std::uint32_t d, std::uint32_t role, std::uint32_t marker) {
        facet_types.push_back(FULLMAG_FEM_FACET_QUAD4);
        facet_roles.push_back(role);
        facet_markers.push_back(marker);
        facet_globals.push_back(facet_ord++);
        facet_nodes.push_back(a); facet_nodes.push_back(b); facet_nodes.push_back(c); facet_nodes.push_back(d);
        facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
    };
    for (std::uint32_t iy = 0; iy + 1u < kNy; ++iy) {
        for (std::uint32_t ix = 0; ix + 1u < kNx; ++ix) {
            add_tri(nid(ix, iy, 0u), nid(ix + 1u, iy + 1u, 0u), nid(ix + 1u, iy, 0u), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
            add_tri(nid(ix, iy, 0u), nid(ix, iy + 1u, 0u), nid(ix + 1u, iy + 1u, 0u), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
            const std::uint32_t top = kNz - 1u;
            add_tri(nid(ix, iy, top), nid(ix + 1u, iy, top), nid(ix + 1u, iy + 1u, top), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
            add_tri(nid(ix, iy, top), nid(ix + 1u, iy + 1u, top), nid(ix, iy + 1u, top), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
        }
    }
    for (std::uint32_t iz = 0; iz + 1u < kNz; ++iz) {
        for (std::uint32_t ix = 0; ix + 1u < kNx; ++ix) {
            add_quad(nid(ix, 0u, iz), nid(ix + 1u, 0u, iz), nid(ix + 1u, 0u, iz + 1u), nid(ix, 0u, iz + 1u), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
            const std::uint32_t ymax = kNy - 1u;
            add_quad(nid(ix + 1u, ymax, iz), nid(ix, ymax, iz), nid(ix, ymax, iz + 1u), nid(ix + 1u, ymax, iz + 1u), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
        }
        for (std::uint32_t iy = 0; iy + 1u < kNy; ++iy) {
            add_quad(nid(0u, iy + 1u, iz), nid(0u, iy, iz), nid(0u, iy, iz + 1u), nid(0u, iy + 1u, iz + 1u), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
            const std::uint32_t xmax = kNx - 1u;
            add_quad(nid(xmax, iy, iz), nid(xmax, iy + 1u, iz), nid(xmax, iy + 1u, iz + 1u), nid(xmax, iy, iz + 1u), FULLMAG_FEM_FACET_ROLE_EXTERIOR, kOuterMarker);
        }
    }
    add_tri(nid(1u, 1u, 1u), nid(2u, 2u, 1u), nid(2u, 1u, 1u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
    add_tri(nid(1u, 1u, 1u), nid(1u, 2u, 1u), nid(2u, 2u, 1u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
    add_tri(nid(1u, 1u, 3u), nid(2u, 1u, 3u), nid(2u, 2u, 3u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
    add_tri(nid(1u, 1u, 3u), nid(2u, 2u, 3u), nid(1u, 2u, 3u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
    for (std::uint32_t iz : {1u, 2u}) {
        add_quad(nid(1u, 1u, iz), nid(2u, 1u, iz), nid(2u, 1u, iz + 1u), nid(1u, 1u, iz + 1u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
        add_quad(nid(2u, 1u, iz), nid(2u, 2u, iz), nid(2u, 2u, iz + 1u), nid(2u, 1u, iz + 1u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
        add_quad(nid(2u, 2u, iz), nid(1u, 2u, iz), nid(1u, 2u, iz + 1u), nid(2u, 2u, iz + 1u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
        add_quad(nid(1u, 2u, iz), nid(1u, 1u, iz), nid(1u, 1u, iz + 1u), nid(1u, 2u, iz + 1u), FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, kInterfaceMarker);
    }

    const std::size_t n_nodes = nodes_xyz.size() / 3u;
    std::vector<double> init_m(nodes_xyz.size(), 0.0);
    for (std::size_t i = 0; i < n_nodes; ++i) {
        const double x = nodes_xyz[3u * i + 0u] / 5.0e-9;
        const double y = nodes_xyz[3u * i + 1u] / 5.0e-9;
        const double z = nodes_xyz[3u * i + 2u] / 2.5e-9;
        const double mx = 0.8 + 0.25 * x - 0.1 * y + 0.15 * z;
        const double my = 0.35 - 0.15 * x + 0.2 * y + 0.25 * z;
        const double mz = 0.2 + 0.1 * z;
        const double inv = 1.0 / std::sqrt(mx * mx + my * my + mz * mz);
        init_m[3u * i + 0u] = mx * inv;
        init_m[3u * i + 1u] = my * inv;
        init_m[3u * i + 2u] = mz * inv;
    }

    std::vector<std::uint32_t> mag_nodes;
    for (std::uint32_t iz = 1u; iz <= 3u; ++iz) {
        for (std::uint32_t iy = 1u; iy <= 2u; ++iy) {
            for (std::uint32_t ix = 1u; ix <= 2u; ++ix) {
                mag_nodes.push_back(nid(ix, iy, iz));
            }
        }
    }

    auto build_plan = [&](const char *device_str) {
        fullmag_fem_plan_desc plan{};
        plan.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
        plan.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
        plan.mesh.nodes_xyz = nodes_xyz.data();
        plan.mesh.nodes_xyz_len = nodes_xyz.size();
        plan.mesh.cell_types = cell_types.data();
        plan.mesh.cell_types_len = cell_types.size();
        plan.mesh.cell_offsets = cell_offsets.data();
        plan.mesh.cell_offsets_len = cell_offsets.size();
        plan.mesh.cell_nodes = cell_nodes.data();
        plan.mesh.cell_nodes_len = cell_nodes.size();
        plan.mesh.cell_global_ordinals = cell_globals.data();
        plan.mesh.cell_global_ordinals_len = cell_globals.size();
        plan.mesh.cell_markers = cell_markers.data();
        plan.mesh.cell_markers_len = cell_markers.size();
        plan.mesh.facet_types = facet_types.data();
        plan.mesh.facet_types_len = facet_types.size();
        plan.mesh.facet_roles = facet_roles.data();
        plan.mesh.facet_roles_len = facet_roles.size();
        plan.mesh.facet_offsets = facet_offsets.data();
        plan.mesh.facet_offsets_len = facet_offsets.size();
        plan.mesh.facet_nodes = facet_nodes.data();
        plan.mesh.facet_nodes_len = facet_nodes.size();
        plan.mesh.facet_global_ordinals = facet_globals.data();
        plan.mesh.facet_global_ordinals_len = facet_globals.size();
        plan.mesh.facet_markers = facet_markers.data();
        plan.mesh.facet_markers_len = facet_markers.size();
        plan.material = {8.0e5, 1.3e-11, 0.05, 2.211e5};
        plan.fe_order = 1u;
        plan.hmax = 10.0e-9;
        plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FEM_INTEGRATOR_RK4;
        plan.dt_seconds = 1.0e-14;
        plan.enable_exchange = 1;
        plan.enable_demag = 1;
        plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
        plan.poisson_boundary_marker = kOuterMarker;
        plan.robin_beta_mode = 2;
        plan.robin_beta_factor = 2.0;
        plan.demag_solver = {FULLMAG_FEM_LINEAR_SOLVER_CG, FULLMAG_FEM_PRECONDITIONER_AMG, 1.0e-12, 1, 1.0e-20, 500u, 0};
        plan.has_external_field = 1;
        plan.external_field_am[0] = 2.0e4;
        plan.external_field_am[1] = -1.0e4;
        plan.external_field_am[2] = 5.0e3;
        plan.initial_magnetization_xyz = init_m.data();
        plan.initial_magnetization_len = init_m.size();
        plan.ms_element_field = ms_elem.data();
        plan.ms_element_field_len = ms_elem.size();
        plan.a_element_field = a_elem.data();
        plan.a_element_field_len = a_elem.size();
        plan.use_consistent_mass = 0;
        plan.gpu_device_index = -1;
        plan.mfem_device_string = device_str;
        plan.gpu_demag_mode = (std::strcmp(device_str, "cuda") == 0)
            ? FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON
            : FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED;
        return plan;
    };

    struct RunResult {
        double rk_ex{};
        double rk_demag{};
        double rk_ext{};
        double rk_tot{};
        double pgbb_tot[3]{};
        double avg_nodes[3]{};
        double avg_both[3]{};
        double avg_bot[3]{};
        double avg_top[3]{};
    };

    auto run_on_device = [&](const char *device_str, RunResult &out, bool allow_no_cuda_skip) -> bool {
        auto plan = build_plan(device_str);
        fullmag_fem_backend *rk = fullmag_fem_backend_create(&plan);
        if (rk == nullptr) {
            if (allow_no_cuda_skip) {
                std::fprintf(stderr, "GPU lumped-moment DG0 prism6 init message: %s\n", last_error(nullptr));
                return false;
            }
            std::fprintf(stderr, "backend creation error (%s): %s\n", device_str, last_error(nullptr));
            fail("touching-conformal mixed prism6 DG0 lumped backend creation failed");
        }
        check(fullmag_fem_backend_average_m_for_nodes_f64(rk, mag_nodes.data(), mag_nodes.size(), out.avg_nodes, 3u) == FULLMAG_FEM_OK,
              last_error(rk));
        check(fullmag_fem_backend_average_m_for_elements_f64(rk, both_layer_elems.data(), both_layer_elems.size(), out.avg_both, 3u) == FULLMAG_FEM_OK,
              last_error(rk));
        check(fullmag_fem_backend_average_m_for_elements_f64(rk, bot_layer_elems.data(), bot_layer_elems.size(), out.avg_bot, 3u) == FULLMAG_FEM_OK,
              last_error(rk));
        check(fullmag_fem_backend_average_m_for_elements_f64(rk, top_layer_elems.data(), top_layer_elems.size(), out.avg_top, 3u) == FULLMAG_FEM_OK,
              last_error(rk));
        for (int c = 0; c < 3; ++c) {
            check(std::abs(out.avg_nodes[c] - out.avg_both[c]) <= 1.0e-13,
                  "conformal mixed prism6 DG0 node-set and element-set averages must match");
        }
        check(std::abs(out.avg_bot[0] - out.avg_top[0]) > 1.0e-3 || std::abs(out.avg_bot[2] - out.avg_top[2]) > 1.0e-3,
              "bot and top DG0 layers must have distinct magnetization averages");

        fullmag_fem_step_stats stats{};
        check(fullmag_fem_backend_step(rk, plan.dt_seconds, &stats) == FULLMAG_FEM_OK, last_error(rk));
        out.rk_ex = stats.exchange_energy_joules;
        out.rk_demag = stats.demag_energy_joules;
        out.rk_ext = stats.external_energy_joules;
        out.rk_tot = stats.total_energy_joules;
        fullmag_fem_backend_destroy(rk);

        fullmag_fem_backend *pgbb = fullmag_fem_backend_create(&plan);
        check(pgbb != nullptr, last_error(nullptr));
        if (std::strcmp(device_str, "cuda") == 0) {
            fullmag_fem_gpu_bb_preconditioner_status bb_status{};
            check(fullmag_fem_backend_get_gpu_bb_preconditioner_status(pgbb, &bb_status) == FULLMAG_FEM_OK,
                  last_error(pgbb));
            check(bb_status.resolved_enabled == 1u,
                  "GPU prism6 DG0 PGBB must enable exchange_mass preconditioner");
        }
        for (int s = 0; s < 3; ++s) {
            fullmag_fem_step_stats rs{};
            check(fullmag_fem_backend_relax_step(pgbb, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &rs) == FULLMAG_FEM_OK,
                  last_error(pgbb));
            out.pgbb_tot[s] = rs.total_energy_joules;
        }
        fullmag_fem_backend_destroy(pgbb);
        return true;
    };

    struct ChildPayload {
        std::uint8_t executed = 0u;
        RunResult result{};
    };
    const auto run_in_forked_child = [&](const char *device_str, bool allow_no_cuda_skip) -> ChildPayload {
        int fds[2]{-1, -1};
        check(pipe(fds) == 0, "pipe for DG0 parity subprocess failed");
        const pid_t pid = fork();
        check(pid >= 0, "fork for DG0 parity subprocess failed");
        if (pid == 0) {
            close(fds[0]);
            ChildPayload child_payload{};
            child_payload.executed = run_on_device(device_str, child_payload.result, allow_no_cuda_skip) ? 1u : 0u;
            const ssize_t w = write(fds[1], &child_payload, sizeof(child_payload));
            close(fds[1]);
            _exit(w == static_cast<ssize_t>(sizeof(child_payload)) ? 0 : 2);
        }
        close(fds[1]);
        ChildPayload payload{};
        ssize_t got = 0;
        while (got < static_cast<ssize_t>(sizeof(payload))) {
            const ssize_t rc = read(fds[0], reinterpret_cast<char *>(&payload) + got,
                                    sizeof(payload) - static_cast<std::size_t>(got));
            if (rc < 0 && errno == EINTR) continue;
            check(rc > 0, "short read from DG0 parity child pipe");
            got += rc;
        }
        close(fds[0]);
        int status = 0;
        check(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0,
              "DG0 parity child subprocess failed");
        return payload;
    };

    const ChildPayload cpu_payload = run_in_forked_child("cpu", false);
    check(cpu_payload.executed == 1u, "CPU lumped-moment DG0 prism6 child must execute");
    const RunResult &cpu = cpu_payload.result;

    const char *req_cuda = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
    const bool require_cuda = req_cuda != nullptr && std::strcmp(req_cuda, "1") == 0;
    const ChildPayload gpu_payload = run_in_forked_child("cuda", !require_cuda);
    if (gpu_payload.executed == 0u) {
        std::fprintf(stderr, "SKIP GPU phase in touching_conformal_mixed_prism6_dg0_lumped_cpu_gpu_parity\n");
        return;
    }
    const RunResult &gpu = gpu_payload.result;

    auto rel = [](double a, double b) {
        return std::abs(a - b) / std::max({std::abs(a), std::abs(b), 1.0e-30});
    };
    check(rel(gpu.rk_ex, cpu.rk_ex) <= 1.0e-9, "prism6 DG0 lumped RK4 exchange energy GPU vs CPU parity");
    check(rel(gpu.rk_demag, cpu.rk_demag) <= 1.0e-9, "prism6 DG0 lumped RK4 demag energy GPU vs CPU parity");
    check(rel(gpu.rk_ext, cpu.rk_ext) <= 1.0e-9, "prism6 DG0 lumped RK4 external energy GPU vs CPU parity");
    check(rel(gpu.rk_tot, cpu.rk_tot) <= 1.0e-9, "prism6 DG0 lumped RK4 total energy GPU vs CPU parity");
    for (int s = 0; s < 3; ++s) {
        check(rel(gpu.pgbb_tot[s], cpu.pgbb_tot[s]) <= 1.0e-9, "prism6 DG0 lumped PGBB energy GPU vs CPU parity");
    }
    for (int c = 0; c < 3; ++c) {
        check(std::abs(gpu.avg_nodes[c] - cpu.avg_nodes[c]) <= 1.0e-12, "prism6 DG0 GPU vs CPU node-set average parity");
        check(std::abs(gpu.avg_both[c] - cpu.avg_both[c]) <= 1.0e-12, "prism6 DG0 GPU vs CPU element-set average parity");
        check(std::abs(gpu.avg_bot[c] - cpu.avg_bot[c]) <= 1.0e-12, "prism6 DG0 GPU vs CPU bottom-layer average parity");
        check(std::abs(gpu.avg_top[c] - cpu.avg_top[c]) <= 1.0e-12, "prism6 DG0 GPU vs CPU top-layer average parity");
    }
    std::printf("[PASS] touching-conformal mixed prism6 lumped-moment DG0 CPU/GPU parity (<1e-9)\n");
}
#endif

} // namespace

int main(int argc, char **argv) {
    // Initial-state observables also run in the dependency-free ABI build.
    // Keep the full time-integration workflow as the default MFEM contract.
    if (argc == 2 && std::strcmp(argv[1], "--object-averages-only") == 0) {
#if !FULLMAG_HAS_MFEM_STACK
        dependency_free_average_handle_keeps_dynamics_unavailable();
#endif
        per_object_average_m_uses_element_moment_weights();
        element_set_average_excludes_a_foreign_tet_inside_the_object_node_set();
        return 0;
    }
    check(argc == 1, "unknown DG0 workflow contract argument");
#if FULLMAG_HAS_MFEM_STACK && (defined(__unix__) || defined(__linux__))
    touching_conformal_mixed_prism6_dg0_lumped_cpu_gpu_parity();
#endif
    ordinary_cpu_rk_remains_executable();
    reusable_time_handle_rejects_every_direct_relaxation_algorithm();
    llg_overdamped_plan_rejects_at_backend_creation();
    prescribed_sot_plan_rejects_at_backend_creation();
    per_object_average_m_uses_element_moment_weights();
    element_set_average_excludes_a_foreign_tet_inside_the_object_node_set();
    return 0;
}
