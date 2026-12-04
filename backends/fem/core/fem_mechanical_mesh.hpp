#pragma once

/*
 * Mechanical SubMesh extraction (Omega_mech = int(Omega_FM U Omega_NM)),
 * exact FaceKey boundary attribute reconstruction on dOmega_mech cap dOmega_air,
 * Audit #2 §2 non-conforming touching-interface detector, parent/FM vertex
 * bijections, connected-component decomposition, M_s-orthonormal RBM bases,
 * and 3-2-1 Q_s-rotated isostatic pin DOF selection.
 */

#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mesh.hpp"

#include <algorithm>
#include <array>
#include <cstdint>
#include <memory>
#include <set>
#include <string>
#include <unordered_map>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#if defined(MFEM_USE_MPI)
#include <mpi.h>
#endif
#endif

namespace fullmag::fem {

using RigidModeCoefficients = std::array<double,6>;

/// Orthonormal coefficient vectors spanning the kernel of the component's essential and roller rows.
std::vector<RigidModeCoefficients> rigid_constraint_kernel(
    int modes, const std::vector<RigidModeCoefficients> &rows);

/// Canonical sorted parent vertex key for a triangular (arity=3) or quad (arity=4) facet.
struct MechanicalFaceKey {
    uint8_t arity = 0u;
    std::array<uint32_t, 4> nodes{{0u, 0u, 0u, 0u}};

    bool operator==(const MechanicalFaceKey &other) const noexcept {
        return arity == other.arity && nodes == other.nodes;
    }

    bool operator<(const MechanicalFaceKey &other) const noexcept {
        return arity < other.arity || (arity == other.arity && nodes < other.nodes);
    }
};

struct MechanicalFaceKeyHash {
    size_t operator()(const MechanicalFaceKey &key) const noexcept {
        uint64_t h = 1469598103934665603ull ^ static_cast<uint64_t>(key.arity);
        for (uint8_t i = 0; i < key.arity; ++i) {
            h ^= static_cast<uint64_t>(key.nodes[i]);
            h *= 1099511628211ull;
        }
        return static_cast<size_t>(h);
    }
};

inline MechanicalFaceKey make_mechanical_face_key(const uint32_t *verts, uint8_t arity) noexcept {
    MechanicalFaceKey key{};
    key.arity = arity;
    for (uint8_t i = 0; i < arity && i < 4u; ++i) {
        key.nodes[i] = verts[i];
    }
    std::sort(key.nodes.begin(), key.nodes.begin() + std::min<uint8_t>(arity, 4u));
    return key;
}

struct MechanicalBoundaryFacetInfo {
    int submesh_bdr_elem = -1;
    int submesh_elem = -1;
    uint32_t region_marker = 0u;
    int reconstructed_bdr_attr = 1;
    bool from_parent_material_interface = false;
    bool matched_parent_facet = false;
    bool is_schoenberg_interface = false;
    int schoenberg_interface_index = -1;
    MechanicalFaceKey parent_face_key{};
    std::vector<int> submesh_vertices;
    Vec3 centroid{0.0, 0.0, 0.0};
    Vec3 outward_normal{0.0, 0.0, 1.0};
    double area_m2 = 0.0;
    // Cardinal face alignment masks: 0=x-, 1=x+, 2=y-, 3=y+, 4=z-, 5=z+.
    std::array<bool, 6> global_face_mask{{false, false, false, false, false, false}};
    std::array<bool, 6> region_face_mask{{false, false, false, false, false, false}};
};

/// Parsed Schoenberg linear-slip interface specification for mechanical submesh splitting & cohesive assembly.
struct SchoenbergInterfaceSpec {
    uint32_t cell_marker_a = 0u;
    uint32_t cell_marker_b = 0u;
    uint32_t interface_facet_marker = 0u;
    Vec3 normal_lab{0.0, 0.0, 1.0};
    Mat3 k_lab_pa_per_m{{{0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}}};
    Mat3 d_lab_pa_s_per_m{{{0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}}};
    bool has_damping = false;
};

/// Parse and validate one frozen C ABI v2.2 Schoenberg linear-slip interface descriptor.
bool parse_schoenberg_interface_abi(
    const fullmag_fem_schoenberg_interface_v1 &desc,
    SchoenbergInterfaceSpec &out_spec,
    std::string &error);

/// One split interior facet pair across a Schoenberg interface on the mechanical submesh.
/// Side A belongs to an element with attribute == cell_marker_a; side B belongs to cell_marker_b.
struct SchoenbergSplitFacet {
    uint32_t interface_index = 0u;
    int elem_a = -1;
    int elem_b = -1;
    int bdr_elem_a = -1;
    int bdr_elem_b = -1;
    uint8_t arity = 0u; // 3 (triangle) or 4 (quad)
    std::array<int, 4> verts_a{{-1, -1, -1, -1}};
    std::array<int, 4> verts_b{{-1, -1, -1, -1}};
    // Permutation mapping local vertex k of bdr_elem_a to local vertex perm_a_to_b[k] of bdr_elem_b
    // at identical physical coordinates (exact for both P1 and P2 affine/bilinear facet mappings).
    std::array<int, 4> perm_a_to_b{{0, 1, 2, 3}};
    Vec3 normal_a_to_b{0.0, 0.0, 1.0};
    double area_m2 = 0.0;
};

/// 3-2-1 Q_s-rotated isostatic pin specification for a fully free 3D component (d_null == 6).
struct IsostaticPinSpec {
    bool valid = false;
    std::array<int, 3> node_ids{{-1, -1, -1}};
    // Columns of Q_s are the orthonormal local frame (e1, e2, e3) in lab coordinates.
    Mat3 q_s{{{1.0, 0.0, 0.0}, {0.0, 1.0, 0.0}, {0.0, 0.0, 1.0}}};
    // Exact 6 constrained local DOFs in rotated frame:
    // node_ids[0]: (e1, e2, e3), node_ids[1]: (e2, e3), node_ids[2]: (e3).
    std::array<int, 6> pinned_dof_indices{{-1, -1, -1, -1, -1, -1}};
};

struct MechanicalConnectedComponent {
    uint32_t component_id = 0u;
    std::vector<int> element_indices;
    std::vector<int> scalar_dof_indices; // FE space scalar node indices (for p_u = 1 or 2)
    std::vector<int> vector_dof_indices; // byVDIM vector DOF indices [3*node + c]
    double mass_kg = 0.0;
    Vec3 mass_center{0.0, 0.0, 0.0};
    // M_s-orthonormal rigid-body mode basis vectors (each length = total_vdim_dofs, supported only on this component).
    std::vector<std::vector<double>> rbm_basis_m_orthonormal;
    IsostaticPinSpec isostatic_pin{};
};

/// Mechanical boundary condition parsed into concrete SubMesh DOF/face constraints.
struct MechanicalConstraintSet {
    // Essential Dirichlet DOFs (vector DOF indices in byVDIM ordering) and prescribed values.
    std::vector<int> essential_dofs;
    std::vector<double> essential_values;
    // Arbitrary-normal planar roller constraints: n . u(node) = 0 (for non-cardinal RollerSymmetry).
    struct NodalNormalConstraint {
        int node_id = -1;
        Vec3 unit_normal{0.0, 0.0, 1.0};
    };
    std::vector<NodalNormalConstraint> general_roller_constraints;
    // Boundary element indices carrying Lysmer-Kuhlemeyer impedance.
    std::vector<int> lk_bdr_elems;
    // Boundary element indices carrying free/absorbing faces (for diagnostics).
    std::vector<int> pml_bdr_elems;
};

struct MechanicalSubMeshSpace {
#if FULLMAG_HAS_MFEM_STACK
    std::unique_ptr<mfem::Mesh> owned_parent_mesh;
    std::unique_ptr<mfem::Mesh> submesh;
#endif
    int fe_order = 1;
    int parent_air_attribute = 0;

    // Exact index bijections between parent mesh, mechanical submesh, and FM vertices.
    uint32_t n_parent_vertices = 0u;
    uint32_t n_parent_elements = 0u;
    uint32_t n_mech_vertices = 0u;
    uint32_t unsplit_mech_vertex_count = 0u;
    uint32_t n_mech_elements = 0u;
    uint32_t mech_pyramid5_count = 0u;
    uint32_t mech_air_only_vertex_count = 0u;
    uint32_t reconstructed_interface_face_count = 0u;
    uint32_t facekey_attribute_mismatch_count = 0u;

    // Schoenberg linear-slip interface specs & split facet pairs (empty when no interfaces configured).
    std::vector<SchoenbergInterfaceSpec> schoenberg_interfaces;
    std::vector<SchoenbergSplitFacet> schoenberg_split_facets;
    std::vector<uint8_t> bdr_elem_is_schoenberg_interface; // [submesh->GetNBE()]

    std::vector<uint32_t> mech_vertex_to_parent; // [n_mech_vertices] -> parent vertex ID
    std::vector<int32_t> parent_vertex_to_mech;  // [n_parent_vertices] -> mech vertex ID or -1
    std::vector<int32_t> fm_vertex_to_mech;      // [n_parent_vertices] -> mech vertex ID if FM, else -1
    std::vector<uint32_t> mech_elem_to_parent;   // [n_mech_elements] -> parent element ID
    std::vector<int32_t> parent_elem_to_mech;    // [n_parent_elements] -> mech element ID or -1

    // Magnetic neighbours outside the mechanical submesh still carry nodal magnetic moment.
    std::vector<uint32_t> magnetic_only_parent_elements;

    // Global & per-region bounding boxes on Omega_mech.
    Vec3 mech_bbox_min{0.0, 0.0, 0.0};
    Vec3 mech_bbox_max{0.0, 0.0, 0.0};
    std::unordered_map<uint32_t, Vec3> region_bbox_min;
    std::unordered_map<uint32_t, Vec3> region_bbox_max;

    // Reconstructed boundary facets of submesh (including Omega_mech cap Omega_air).
    std::vector<MechanicalBoundaryFacetInfo> boundary_facets;

    // Connected components Omega_mech^(s) (computed topologically; RBM bases populated after M/K assembly).
    std::vector<MechanicalConnectedComponent> components;
    std::vector<uint32_t> elem_to_component; // [n_mech_elements] -> component_id

    /// Build MechanicalSubMeshSpace from canonical parent FemMeshRuntimeState and mechanical region markers.
    /// Excludes air (marker == 0 or not in mech_region_markers) and all air-transition Pyramid5 elements,
    /// reconstructs boundary attributes via FaceKey + GetParentVertexIDMap(), verifies bijections,
    /// detects non-conforming touching interfaces (Audit #2 §2), and decomposes connected components.
    bool build_from_parent(
        const FemMeshRuntimeState &parent_state,
        const std::vector<uint32_t> &mech_region_markers,
        const std::set<uint32_t> &fm_region_markers,
        int displacement_fe_order,
        std::string &error,
        const std::vector<SchoenbergInterfaceSpec> &interfaces = {});

#if FULLMAG_HAS_MFEM_STACK
    /// Map a reference integration point `ip_a` on `sf.bdr_elem_a` to the exact coincident
    /// reference point `out_ip_b` on `sf.bdr_elem_b` (works identically for Tri/Quad, P1 and P2).
    static bool map_schoenberg_facet_ip(
        const SchoenbergSplitFacet &sf,
        const mfem::IntegrationPoint &ip_a,
        mfem::IntegrationPoint &out_ip_b) noexcept;

    /// Compute the exact number of duplicated displacement vector DOFs created by Schoenberg splitting
    /// on the given vector H1 finite-element space (works for both P1 and P2).
    uint64_t count_split_interface_vdofs(const mfem::FiniteElementSpace &u_fespace) const;
#endif

    /// Detect geometrically overlapping boundary facets on Omega_mech that lack conforming
    /// shared-face topological connectivity (Audit #2 §2 fail-closed guard).
    bool check_nonconforming_touching_interfaces(std::string &error) const;

    /// Point/edge contact between otherwise independent solids needs an explicit joint model in statics.
    int quasistatic_contact_parent_vertex = -1;
    bool validate_quasistatic_topology(std::string &error) const;

    /// Resolve mechanical boundary conditions from frozen C ABI v1 descriptors onto SubMesh DOFs/faces.
#if FULLMAG_HAS_MFEM_STACK
    bool resolve_boundary_conditions(
        const mfem::FiniteElementSpace &u_fespace,
        const std::vector<fullmag_fem_mech_bc_desc_v1> &bcs,
        MechanicalConstraintSet &out_constraints,
        std::string &error) const;

    /// Compute M_s-orthonormal RBM bases R_M_per_comp and 3-2-1 Q_s-rotated isostatic pin DOFs
    /// for every connected component, respecting essential BCs, RollerSymmetry, and optional K_rot
    /// stiffening (reducing 6 -> 4 RBMs on an easy axis!).
    bool compute_component_rbms_and_pins(
        const mfem::FiniteElementSpace &u_fespace,
        const mfem::SparseMatrix &mass_matrix,
        const mfem::SparseMatrix *k_rot_matrix,
        const MechanicalConstraintSet &constraints,
        std::string &error);
#endif

    /// Helper: find all submesh boundary facets matching an ABI face_selector_mask and optional region_marker.
    /// face_selector_mask bits: 0=x-, 1=x+, 2=y-, 3=y+, 4=z-, 5=z+, 6=all_exterior.
    /// If region_marker != 0, restricts to facets owned by that region using region_face_mask;
    /// otherwise matches against global_face_mask.
    std::vector<int> match_boundary_facets(
        uint32_t face_selector_mask,
        uint32_t region_marker = 0u) const;
};

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)

/// Result of 3-constraint ParMETIS (ncon = 3) multi-domain partitioning +
/// mfem::ParMesh construction + mfem::ParSubMesh::CreateFromDomain extraction.
struct DistributedMultidomainPartitionResult {
    int mpi_rank = 0;
    int mpi_size = 1;
    int ncon = 3;
    int interface_adjwgt = 50;
    std::array<float, 3> ubvec{{1.03f, 1.03f, 1.05f}};
    int64_t edgecut = 0;
    int parent_air_attribute = 0;

    // Global element partition [n_parent_elements] -> rank in [0, mpi_size)
    std::vector<int> global_element_part;

    // Per-rank element counts across all ranks [mpi_size]
    std::vector<int> rank_fm_elems;
    std::vector<int> rank_mech_elems;
    std::vector<int> rank_total_elems;
    double fm_max_rel_dev = 0.0;
    double mech_max_rel_dev = 0.0;

    // FM/NM interface cut statistics
    int64_t interface_faces_total = 0;
    int64_t interface_faces_cut = 0;

    // Distributed ParSubMesh hygiene & FaceKey reconstruction metrics (global sums across ranks)
    int64_t par_submesh_pyramid5_count = 0;
    int64_t par_submesh_air_only_vertex_count = 0;
    int64_t reconstructed_interface_face_count = 0;
    int64_t facekey_mismatch_count = 0;

    std::unique_ptr<mfem::Mesh> serial_parent_mesh;
    std::unique_ptr<mfem::ParMesh> par_parent_mesh;
    std::unique_ptr<mfem::ParSubMesh> par_mech_submesh;
    std::unique_ptr<mfem::ParSubMesh> par_fm_submesh;
};

/// Partition a multi-domain 3D parent mesh (Omega_FM + Omega_NM + Omega_air) across MPI_Comm
/// using 3-constraint ParMETIS_V3_PartKway (ncon = 3: w_FM, w_mech, w_demag; adjwgt = 50 on
/// Gamma_{FM/NM}; ubvec = {1.03f, 1.03f, 1.05f}), build mfem::ParMesh with that exact element
/// partitioning, extract mechanical (and optional FM) distributed submeshes via
/// mfem::ParSubMesh::CreateFromDomain, and reconstruct distributed FaceKey boundary attributes.
bool partition_multidomain_mesh_parmetis_ncon3(
    MPI_Comm comm,
    const FemMeshRuntimeState &parent_state,
    const std::set<uint32_t> &fm_region_markers,
    const std::vector<uint32_t> &mech_region_markers,
    int displacement_fe_order,
    int demag_fe_order,
    DistributedMultidomainPartitionResult &out_result,
    std::string &error);

#endif // FULLMAG_HAS_MFEM_STACK && MFEM_USE_MPI

} // namespace fullmag::fem
