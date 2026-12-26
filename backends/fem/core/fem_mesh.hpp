#pragma once

#include "fullmag_fem.h"

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <unordered_set>
#include <vector>

namespace fullmag::fem {

struct Context;

/*
 * Runtime mesh state owned by the FEM mesh core module.
 *
 * The scalar counts and buffers hold imported topology, optional boundary/
 * marker metadata, static-periodic reduction maps, magnetic masks, and
 * magnetic integration weights. They are geometry/topology data consumed by interactions
 * and runtimes, not interaction outputs or material overrides.
 */
struct FemMeshRuntimeState {
    uint32_t n_nodes = 0;
    uint32_t n_elements = 0;
    uint32_t n_boundary_faces = 0;
    std::vector<double> nodes_xyz;
    // Lexicographic vertex pairs and corresponding Lagrange positions (SI).
    // Independent of the coefficient basis and order of all physical fields.
    std::vector<uint32_t> geometry_edges;
    std::vector<double> geometry_points_m;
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
    std::vector<uint32_t> periodic_node_pairs;
    std::vector<uint32_t> periodic_boundary_pair_markers;
    std::vector<uint32_t> periodic_reduced_node;
    std::vector<uint32_t> periodic_representative_nodes;
    uint32_t periodic_reduced_node_count = 0;
    // Stable content revision for the local-node periodic reduction map.
    uint64_t periodic_map_revision = 0;
    // Scalar-potential-only continuity ties across split coincident MTJ interfaces.
    // Must stay disjoint from periodic_* so magnetization m and recovery remain independent.
    std::vector<uint32_t> scalar_potential_tie_pairs;
    std::vector<uint32_t> scalar_potential_tie_reduced_node;
    std::vector<uint32_t> scalar_potential_tie_representative_nodes;
    uint32_t scalar_potential_tie_reduced_node_count = 0;
    uint64_t scalar_potential_tie_revision = 0;
    std::unordered_set<uint32_t> periodic_boundary_marker_set;
    std::unordered_set<uint32_t> non_magnetic_solid_markers;
    std::vector<uint8_t> magnetic_element_mask;
    std::vector<uint8_t> magnetic_node_mask;
    std::vector<double> node_volumes;
    // n_nodes always counts physical vertices. P2 additionally stores one
    // control coefficient per edge, including edges entirely in air.
    uint32_t magnetization_edge_dofs = 0;
    uint32_t magnetization_dof_count() const noexcept {
        return n_nodes + magnetization_edge_dofs;
    }
};

/*
 * Validate and copy a canonical mesh descriptor without creating a Context,
 * periodic reduction, runtime device, or solver fields. The FEM preparation
 * producer and the full solver import share this descriptor boundary.
 */
bool import_mesh_descriptor(
    const fullmag_fem_mesh_desc &descriptor,
    FemMeshRuntimeState &mesh,
    std::string &error);

// Import and mesh-space preparation are independent of solver qualifications.
bool require_linear_solver_geometry(const fullmag_fem_mesh_desc &mesh, std::string &error);

// Requires a validated vertex CSR. Recheck after changes to either coordinate array.
bool validate_quadratic_geometry(const FemMeshRuntimeState &source, std::string &error);

// Consistent row-major P1 mass on a validated quadratic tetrahedron, in m^3.
bool quadratic_tet_p1_mass(const FemMeshRuntimeState &source, std::size_t element,
                           std::array<double, 16> &mass, std::string &error,
                           std::array<double, 20> *determinant = nullptr);

// Lookup by global endpoints. Returns geometry_edges.size()/2 if absent.
std::size_t geometry_edge_index(const FemMeshRuntimeState &source, uint32_t a, uint32_t b);

struct LocalEntityTopology {
    const uint8_t *offsets = nullptr;
    const uint8_t *nodes = nullptr;
    uint8_t entity_count = 0;
    uint8_t node_count = 0;
};

struct ElementTopology {
    uint8_t arity = 0;
    LocalEntityTopology faces{};
    LocalEntityTopology edges{};
};

bool element_topology(uint32_t cell_type, ElementTopology &topology);

/*
 * Own FEM mesh topology helpers used while importing a native FEM plan.
 *
 * The module covers static periodic node-class reduction, per-periodic-class
 * scalar material validation, and P1 nodal dual-volume accumulation.
 *
 * It does not own base scalar plan fields, material fields, state
 * initialization, field buffers, runtime devices, or interaction physics.
 */
bool initialize_mesh_plan_fields(
    Context &ctx,
    const fullmag_fem_mesh_desc &mesh,
    std::string &error);

// Called only after initialize_base_plan_fields has checked the ABI, lane and material.
bool initialize_magnetic_mesh_plan_fields(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    const uint32_t *canonical_boundary_marker,
    std::string &error);

/*
 * The native create ABI installs mechanics separately. Recognize the pure
 * elastic plan before interpreting the positive volume markers as magnetic.
 */
bool is_elastic_only_plan(const fullmag_fem_plan_desc &plan, bool rotated_dmi);

/* Admit tetrahedral, mechanical and qualified mixed magnetic operator topologies. */
bool validate_supported_physics_topology(
    const Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error);

/*
 * Validate the native mixed-body ownership/separation proof before any MFEM
 * operator is constructed. Prism cells mixed with other magnetic markers or
 * magnetic tets require a proof. Purely elastic solids have no magnetic owners.
 */
bool validate_mixed_body_certificate_v2(
    const fullmag_fem_plan_desc &plan,
    const fullmag_fem_mixed_body_certificate_v2 *certificate,
    std::string &error,
    const std::unordered_set<uint32_t> *non_magnetic_solid_markers = nullptr,
    bool rotated_dmi = false,
    bool has_scalar_potential_ties = false);

/*
 * Initialize magnetic element and node masks from imported FEM mesh markers.
 *
 * Missing element markers mean the whole mesh is magnetic. Explicit marker 0
 * means air, including an all-zero marker array. The node mask is the union of
 * magnetic elements.
 */
void initialize_magnetic_masks(Context &ctx);

bool validate_magnetic_mesh_has_active_region(const Context &ctx, std::string &error);

/*
 * Validate static-periodic native FEM plan compatibility.
 *
 * Periodic topology currently supports exchange, uniform Zeeman, local
 * anisotropy, DMI, and MFEM-stack demag through reduced Poisson operators.
 * This helper owns the unsupported-term gate plus per-periodic-class material
 * field equality checks used before MFEM operator initialization.
 */
bool validate_periodic_plan_compatibility(Context &ctx, std::string &error);

bool build_static_periodic_reduction(Context &ctx, std::string &error);

bool build_static_scalar_potential_tie_reduction(Context &ctx, std::string &error);

bool validate_periodic_scalar_field_classes(
    const Context &ctx,
    const std::vector<double> &field,
    const char *field_name,
    std::string &error);

bool compute_node_volumes(Context &ctx, std::string *failure = nullptr);

} // namespace fullmag::fem
