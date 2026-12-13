#pragma once

#include "fullmag_fem.h"

#include <array>
#include <cstddef>
#include <cstdio>
#include <cstdlib>

namespace fullmag::fem::test::tetrahedron {

constexpr std::size_t kNodeCount = 4;
constexpr std::size_t kFieldLength = 3 * kNodeCount;
constexpr double kEdge = 12.0e-9;
constexpr double pi = 3.14159265358979323846;

inline const std::array<double, kFieldLength> kNodes = {
    0.0, 0.0, 0.0,
    kEdge, 0.0, 0.0,
    0.0, kEdge, 0.0,
    0.0, 0.0, kEdge,
};
inline const std::array<uint32_t, 4> kElements = {0, 1, 2, 3};
inline const std::array<uint32_t, 1> kCellTypes = {FULLMAG_FEM_CELL_TET4};
inline const std::array<uint32_t, 2> kCellOffsets = {0, 4};
inline const std::array<uint64_t, 1> kCellOrdinals = {0};
inline const std::array<uint32_t, 1> kElementMarkers = {1};
inline const std::array<uint32_t, 12> kBoundaryFaces = {
    0, 2, 1,
    0, 1, 3,
    0, 3, 2,
    1, 2, 3,
};
inline const std::array<uint32_t, 4> kBoundaryMarkers = {1, 1, 1, 1};
inline const std::array<uint32_t, 4> kFacetTypes = {
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3};
inline const std::array<uint32_t, 4> kFacetRoles = {
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR};
inline const std::array<uint32_t, 5> kFacetOffsets = {0, 3, 6, 9, 12};
inline const std::array<uint64_t, 4> kFacetOrdinals = {0, 1, 2, 3};

inline void check(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "%s\n", message);
        std::exit(1);
    }
}

inline fullmag_fem_plan_desc zeeman_tetrahedron(const std::array<double, kFieldLength> &m) {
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
    plan.material.saturation_magnetisation = 6.0e5;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1;
    plan.hmax = kEdge;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    plan.initial_magnetization_xyz = m.data();
    plan.initial_magnetization_len = m.size();
    plan.dt_seconds = 1e-14;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.has_external_field = 1;
    plan.external_field_am[2] = 2e5;
    return plan;
}

} // namespace fullmag::fem::test::tetrahedron
