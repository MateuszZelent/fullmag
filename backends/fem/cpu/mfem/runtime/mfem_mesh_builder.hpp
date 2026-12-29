#pragma once

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace mfem {
class Mesh;
class FiniteElementSpace;
}

namespace fullmag::fem {

struct FemMeshRuntimeState;
struct FemMarkerMaps;

/*
 * Translate canonical Fullmag topology into an MFEM mesh.
 *
 * This module owns cell/facet type mappings, local permutations, MFEM
 * attributes, face ownership, and general mesh finalization. It does not own
 * physics capability, materials, operators, or runtime-device policy.
 * Builder acceptance therefore does not make a topology solver-executable.
 */
#if FULLMAG_HAS_MFEM_STACK
struct MfemBoundaryRecord {
    uint32_t type = 0;
    std::array<uint32_t, 4> nodes{{0, 0, 0, 0}};
    uint32_t canonical_marker = 1u;
    int attribute = 1;
};

bool verify_mfem_boundary_records(
    const std::vector<MfemBoundaryRecord> &boundaries,
    const mfem::Mesh &mesh,
    std::string &error);

bool build_mfem_mesh(
    const FemMeshRuntimeState &source,
    std::unique_ptr<mfem::Mesh> &mesh,
    std::string &error,
    FemMarkerMaps *marker_maps = nullptr);

// Check the actual scalar local DOF indices before any node-indexed field is
// uploaded. This does not certify MFEM true DOF or periodic-class numbering.
bool verify_mfem_local_node_ordering(
    const FemMeshRuntimeState &source,
    const mfem::FiniteElementSpace &space,
    std::string &error);

// H1 P2 uses positive Bernstein controls. Both P2 field spaces use the
// canonical MFEM numbering [vertices, edge interiors] on a conforming Tet4 mesh.
bool verify_mfem_magnetization_ordering(
    const FemMeshRuntimeState &source,
    const mfem::FiniteElementSpace &space,
    uint32_t order,
    std::string &error);
#endif

} // namespace fullmag::fem
