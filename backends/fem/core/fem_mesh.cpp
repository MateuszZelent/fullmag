/*
 * FEM mesh core source contract.
 *
 * This source owns mesh geometry/marker import, magnetic mask policy, static
 * periodic topology reduction, periodic compatibility gates, periodic material
 * class validation, and nodal-volume geometry helpers. It does not own base scalar plan fields, material fields, state initialization, field buffers, runtime devices, or interaction physics.
 */

#include "core/fem_mesh.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <set>
#include <unordered_set>
#include <utility>

namespace fullmag::fem {
namespace {

constexpr uint8_t kTetFaceOffsets[] = {0, 3, 6, 9, 12};
constexpr uint8_t kTetFaceNodes[] = {1, 2, 3, 0, 3, 2, 0, 1, 3, 0, 2, 1};
constexpr uint8_t kTetEdgeOffsets[] = {0, 2, 4, 6, 8, 10, 12};
constexpr uint8_t kTetEdgeNodes[] = {0, 1, 1, 2, 2, 0, 0, 3, 1, 3, 2, 3};
constexpr uint8_t kPrismFaceOffsets[] = {0, 3, 6, 10, 14, 18};
constexpr uint8_t kPrismFaceNodes[] = {0, 2, 1, 3, 4, 5, 0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5};
constexpr uint8_t kPrismEdgeOffsets[] = {0, 2, 4, 6, 8, 10, 12, 14, 16, 18};
constexpr uint8_t kPrismEdgeNodes[] = {0, 1, 1, 2, 2, 0, 3, 4, 4, 5, 5, 3, 0, 3, 1, 4, 2, 5};
constexpr uint8_t kPyramidFaceOffsets[] = {0, 4, 7, 10, 13, 16};
constexpr uint8_t kPyramidFaceNodes[] = {3, 2, 1, 0, 0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4};
constexpr uint8_t kPyramidEdgeOffsets[] = {0, 2, 4, 6, 8, 10, 12, 14, 16};
constexpr uint8_t kPyramidEdgeNodes[] = {0, 1, 1, 2, 2, 3, 3, 0, 0, 4, 1, 4, 2, 4, 3, 4};
constexpr uint8_t kHexFaceOffsets[] = {0, 4, 8, 12, 16, 20, 24};
constexpr uint8_t kHexFaceNodes[] = {3, 2, 1, 0, 0, 1, 5, 4, 1, 2, 6, 5, 2, 3, 7, 6, 3, 0, 4, 7, 4, 5, 6, 7};
constexpr uint8_t kHexEdgeOffsets[] = {0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24};
constexpr uint8_t kHexEdgeNodes[] = {0, 1, 1, 2, 2, 3, 3, 0, 4, 5, 5, 6, 6, 7, 7, 4, 0, 4, 1, 5, 2, 6, 3, 7};

uint64_t periodic_map_revision(
    uint32_t n_nodes,
    const std::vector<uint32_t> &reduced,
    const std::vector<uint32_t> &representatives)
{
    uint64_t hash = 1469598103934665603ull;
    const auto mix = [&hash](uint64_t value) {
        hash ^= value;
        hash *= 1099511628211ull;
    };
    mix(n_nodes);
    mix(static_cast<uint64_t>(reduced.size()));
    for (uint32_t value : reduced) {
        mix(value);
    }
    mix(static_cast<uint64_t>(representatives.size()));
    for (uint32_t value : representatives) {
        mix(value);
    }
    return hash == 0 ? 1 : hash;
}

template <typename T>
bool validate_span(const T *pointer, uint64_t length, const char *name, std::string &error) {
    if (length > static_cast<uint64_t>(std::numeric_limits<size_t>::max())) {
        error = std::string("FEM mesh ") + name + " length exceeds addressable memory";
        return false;
    }
    if (length > 0 && pointer == nullptr) {
        error = std::string("FEM mesh ") + name + " pointer is null";
        return false;
    }
    return true;
}

template <typename T>
void copy_span(std::vector<T> &destination, const T *source, uint64_t length) {
    if (length == 0u) {
        destination.clear();
        return;
    }
    destination.assign(source, source + length);
}

uint32_t cell_arity(uint32_t type) {
    switch (type) {
        case FULLMAG_FEM_CELL_TET4: return 4u;
        case FULLMAG_FEM_CELL_PRISM6: return 6u;
        case FULLMAG_FEM_CELL_PYRAMID5: return 5u;
        case FULLMAG_FEM_CELL_HEX8: return 8u;
        default: return 0u;
    }
}

uint32_t facet_arity(uint32_t type) {
    switch (type) {
        case FULLMAG_FEM_FACET_TRI3: return 3u;
        case FULLMAG_FEM_FACET_QUAD4: return 4u;
        default: return 0u;
    }
}

double determinant3(const std::array<std::array<double, 3>, 3> &m) {
    return m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) -
           m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) +
           m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
}

double mapped_jacobian(
    const std::vector<std::array<double, 3>> &coordinates,
    const std::vector<std::array<double, 3>> &derivatives) {
    std::array<std::array<double, 3>, 3> jacobian{};
    for (size_t node = 0; node < coordinates.size(); ++node) {
        for (size_t physical = 0; physical < 3; ++physical) {
            for (size_t reference = 0; reference < 3; ++reference) {
                jacobian[physical][reference] += coordinates[node][physical] * derivatives[node][reference];
            }
        }
    }
    return determinant3(jacobian);
}

std::array<double, 3> cross3(
    const std::array<double, 3> &a,
    const std::array<double, 3> &b) {
    return {a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]};
}

double dot3(const std::array<double, 3> &a, const std::array<double, 3> &b) {
    return a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
}

bool valid_facet_geometry(
    uint32_t type,
    const std::vector<std::array<double, 3>> &x) {
    constexpr double kMinimumSquared = 1e-300;
    if (type == FULLMAG_FEM_FACET_TRI3) {
        const std::array<double, 3> a{x[1][0]-x[0][0], x[1][1]-x[0][1], x[1][2]-x[0][2]};
        const std::array<double, 3> b{x[2][0]-x[0][0], x[2][1]-x[0][1], x[2][2]-x[0][2]};
        const auto normal = cross3(a, b);
        const double squared = dot3(normal, normal);
        return std::isfinite(squared) && squared > kMinimumSquared;
    }
    if (type == FULLMAG_FEM_FACET_QUAD4) {
        for (size_t node = 0; node < 4u; ++node) {
            const size_t next = (node + 1u) % 4u;
            const std::array<double, 3> edge{
                x[next][0]-x[node][0],
                x[next][1]-x[node][1],
                x[next][2]-x[node][2]};
            const double squared = dot3(edge, edge);
            if (!std::isfinite(squared) || squared <= kMinimumSquared) return false;
        }
        const std::array<double, 3> diagonal{x[2][0]-x[0][0], x[2][1]-x[0][1], x[2][2]-x[0][2]};
        const std::array<double, 3> first_edge{x[1][0]-x[0][0], x[1][1]-x[0][1], x[1][2]-x[0][2]};
        const std::array<double, 3> last_edge{x[3][0]-x[0][0], x[3][1]-x[0][1], x[3][2]-x[0][2]};
        const auto first_triangle_normal = cross3(first_edge, diagonal);
        const auto second_triangle_normal = cross3(diagonal, last_edge);
        const double first_triangle_squared = dot3(first_triangle_normal, first_triangle_normal);
        const double second_triangle_squared = dot3(second_triangle_normal, second_triangle_normal);
        if (!std::isfinite(first_triangle_squared) || first_triangle_squared <= kMinimumSquared ||
            !std::isfinite(second_triangle_squared) || second_triangle_squared <= kMinimumSquared ||
            !(dot3(first_triangle_normal, second_triangle_normal) > 0.0)) {
            return false;
        }
        const double q = 1.0 / std::sqrt(3.0);
        std::array<double, 3> reference_normal{};
        bool have_reference = false;
        for (double r : {-q, q}) for (double s : {-q, q}) {
            std::array<double, 3> dr{};
            std::array<double, 3> ds{};
            const double dndr[4] = {-(1-s)/4, (1-s)/4, (1+s)/4, -(1+s)/4};
            const double dnds[4] = {-(1-r)/4, -(1+r)/4, (1+r)/4, (1-r)/4};
            for (size_t node = 0; node < 4u; ++node) {
                for (size_t axis = 0; axis < 3u; ++axis) {
                    dr[axis] += x[node][axis] * dndr[node];
                    ds[axis] += x[node][axis] * dnds[node];
                }
            }
            const auto normal = cross3(dr, ds);
            const double squared = dot3(normal, normal);
            if (!std::isfinite(squared) || squared <= kMinimumSquared) return false;
            if (!have_reference) {
                reference_normal = normal;
                have_reference = true;
            } else if (!(dot3(reference_normal, normal) > 0.0)) {
                return false;
            }
        }
        return true;
    }
    return false;
}

bool positive_jacobian_at_order_two(
    uint32_t type,
    const std::vector<std::array<double, 3>> &x) {
    constexpr double kMinimum = 1e-300;
    const double q = 1.0 / std::sqrt(3.0);
    auto positive = [&](const std::vector<std::array<double, 3>> &d) {
        const double determinant = mapped_jacobian(x, d);
        return std::isfinite(determinant) && determinant > kMinimum;
    };
    if (type == FULLMAG_FEM_CELL_TET4) {
        return positive({{-1, -1, -1}, {1, 0, 0}, {0, 1, 0}, {0, 0, 1}});
    }
    if (type == FULLMAG_FEM_CELL_PRISM6) {
        const std::array<std::array<double, 3>, 6> points{{
            {1.0 / 6.0, 1.0 / 6.0, -q}, {2.0 / 3.0, 1.0 / 6.0, -q},
            {1.0 / 6.0, 2.0 / 3.0, -q}, {1.0 / 6.0, 1.0 / 6.0, q},
            {2.0 / 3.0, 1.0 / 6.0, q}, {1.0 / 6.0, 2.0 / 3.0, q},
        }};
        for (const auto &point : points) {
            const double r = point[0], s = point[1], t = point[2];
            if (!positive({
                    {-(1-t)/2, -(1-t)/2, -(1-r-s)/2}, {(1-t)/2, 0, -r/2}, {0, (1-t)/2, -s/2},
                    {-(1+t)/2, -(1+t)/2, (1-r-s)/2}, {(1+t)/2, 0, r/2}, {0, (1+t)/2, s/2}})) return false;
        }
        return true;
    }
    if (type == FULLMAG_FEM_CELL_PYRAMID5) {
        const double qt = std::sqrt(10.0) / 15.0;
        for (double t : {1.0 / 3.0 - qt, 1.0 / 3.0 + qt}) {
            for (double r : {-q, q}) for (double s : {-q, q}) {
                if (!positive({
                        {-(1-s)*(1-t)/4, -(1-r)*(1-t)/4, -(1-r)*(1-s)/4},
                        {(1-s)*(1-t)/4, -(1+r)*(1-t)/4, -(1+r)*(1-s)/4},
                        {(1+s)*(1-t)/4, (1+r)*(1-t)/4, -(1+r)*(1+s)/4},
                        {-(1+s)*(1-t)/4, (1-r)*(1-t)/4, -(1-r)*(1+s)/4},
                        {0, 0, 1}})) return false;
            }
        }
        return true;
    }
    if (type == FULLMAG_FEM_CELL_HEX8) {
        constexpr std::array<std::array<double, 3>, 8> signs{{
            {-1,-1,-1}, {1,-1,-1}, {1,1,-1}, {-1,1,-1},
            {-1,-1,1}, {1,-1,1}, {1,1,1}, {-1,1,1}}};
        for (double r : {-q, q}) for (double s : {-q, q}) for (double t : {-q, q}) {
            std::vector<std::array<double, 3>> derivatives;
            derivatives.reserve(8);
            for (const auto &sign : signs) derivatives.push_back({
                sign[0]*(1+sign[1]*s)*(1+sign[2]*t)/8,
                sign[1]*(1+sign[0]*r)*(1+sign[2]*t)/8,
                sign[2]*(1+sign[0]*r)*(1+sign[1]*s)/8});
            if (!positive(derivatives)) return false;
        }
        return true;
    }
    return false;
}

double simplex_measure(
    const std::vector<std::array<double, 3>> &x,
    size_t a, size_t b, size_t c, size_t d) {
    const std::array<std::array<double, 3>, 3> matrix{{
        {x[b][0]-x[a][0], x[c][0]-x[a][0], x[d][0]-x[a][0]},
        {x[b][1]-x[a][1], x[c][1]-x[a][1], x[d][1]-x[a][1]},
        {x[b][2]-x[a][2], x[c][2]-x[a][2], x[d][2]-x[a][2]},
    }};
    return std::abs(determinant3(matrix)) / 6.0;
}

double cell_measure(uint32_t type, const std::vector<std::array<double, 3>> &x) {
    switch (type) {
        case FULLMAG_FEM_CELL_TET4:
            return simplex_measure(x, 0, 1, 2, 3);
        case FULLMAG_FEM_CELL_PRISM6:
            return simplex_measure(x, 0, 1, 2, 3) + simplex_measure(x, 1, 2, 4, 3) +
                   simplex_measure(x, 2, 4, 5, 3);
        case FULLMAG_FEM_CELL_PYRAMID5:
            return simplex_measure(x, 0, 1, 2, 4) + simplex_measure(x, 0, 2, 3, 4);
        case FULLMAG_FEM_CELL_HEX8:
            return simplex_measure(x, 0, 1, 3, 4) + simplex_measure(x, 1, 2, 3, 6) +
                   simplex_measure(x, 1, 3, 4, 6) + simplex_measure(x, 1, 4, 5, 6) +
                   simplex_measure(x, 3, 4, 6, 7);
        default:
            return 0.0;
    }
}

bool validate_csr(
    const uint32_t *types, uint64_t types_len,
    const uint32_t *offsets, uint64_t offsets_len,
    const uint32_t *nodes, uint64_t nodes_len,
    const uint64_t *global_ordinals, uint64_t global_ordinals_len,
    const uint32_t *markers, uint64_t markers_len,
    uint32_t node_count, bool facets, const uint32_t *roles, uint64_t roles_len,
    const double *nodes_xyz, std::string &error) {
    const char *kind = facets ? "facet" : "cell";
    if (offsets_len != types_len + 1u) {
        error = std::string("FEM mesh ") + kind + "_offsets length must equal type count plus one";
        return false;
    }
    if (global_ordinals_len != types_len) {
        error = std::string("FEM mesh ") + kind + "_global_ordinals length must equal type count";
        return false;
    }
    if (markers_len != types_len) {
        error = std::string("FEM mesh ") + kind + "_markers length must equal type count";
        return false;
    }
    if (facets && roles_len != types_len) {
        error = "FEM mesh facet_roles length must equal facet type count";
        return false;
    }
    if (offsets[0] != 0u) {
        error = std::string("FEM mesh ") + kind + "_offsets must start at zero";
        return false;
    }
    for (uint64_t i = 0; i < types_len; ++i) {
        if (offsets[i] > offsets[i + 1u]) {
            error = std::string("FEM mesh ") + kind + "_offsets must be monotonic";
            return false;
        }
    }
    if (offsets[types_len] != nodes_len) {
        error = std::string("FEM mesh ") + kind + "_offsets final value must equal node buffer length";
        return false;
    }
    std::unordered_set<uint64_t> seen_ordinals;
    for (uint64_t item = 0; item < types_len; ++item) {
        const uint32_t arity = facets ? facet_arity(types[item]) : cell_arity(types[item]);
        if (arity == 0u) {
            error = std::string("FEM mesh invalid ") + kind + " type wire value";
            return false;
        }
        if (facets && roles[item] != FULLMAG_FEM_FACET_ROLE_EXTERIOR &&
            roles[item] != FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE &&
            roles[item] != FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM) {
            error = "FEM mesh invalid facet role wire value";
            return false;
        }
        const uint32_t start = offsets[item], end = offsets[item + 1u];
        if (end - start != arity) {
            error = std::string("FEM mesh ") + kind + " arity does not match type";
            return false;
        }
        std::unordered_set<uint32_t> seen_nodes;
        std::vector<std::array<double, 3>> coordinates;
        for (uint32_t cursor = start; cursor < end; ++cursor) {
            const uint32_t node = nodes[cursor];
            if (node >= node_count) {
                error = std::string("FEM mesh ") + kind + " connectivity references node outside mesh";
                return false;
            }
            if (!seen_nodes.insert(node).second) {
                error = std::string("FEM mesh ") + kind + " contains duplicate node indices";
                return false;
            }
            const size_t coordinate = 3u * static_cast<size_t>(node);
            coordinates.push_back({nodes_xyz[coordinate], nodes_xyz[coordinate+1u], nodes_xyz[coordinate+2u]});
        }
        if (!seen_ordinals.insert(global_ordinals[item]).second) {
            error = std::string("FEM mesh ") + kind + " contains duplicate global ordinal";
            return false;
        }
        if (!facets && !positive_jacobian_at_order_two(types[item], coordinates)) {
            error = "FEM mesh cell has non-positive Jacobian at order-two validation points";
            return false;
        }
        if (facets && !valid_facet_geometry(types[item], coordinates)) {
            error = "FEM mesh facet has degenerate or folded surface Jacobian at order-two validation points";
            return false;
        }
    }
    return true;
}

bool validate_mesh_topology(
    const fullmag_fem_mesh_desc &mesh,
    std::string &error)
{
    if (mesh.abi_version != FULLMAG_FEM_MESH_DESC_ABI_VERSION) {
        error = "FEM mesh ABI version is unsupported";
        return false;
    }
    if (mesh.struct_size != sizeof(fullmag_fem_mesh_desc)) {
        error = "FEM mesh struct_size does not match ABI version";
        return false;
    }
    if (!validate_span(mesh.nodes_xyz, mesh.nodes_xyz_len, "nodes_xyz", error) ||
        !validate_span(mesh.cell_types, mesh.cell_types_len, "cell_types", error) ||
        !validate_span(mesh.cell_offsets, mesh.cell_offsets_len, "cell_offsets", error) ||
        !validate_span(mesh.cell_nodes, mesh.cell_nodes_len, "cell_nodes", error) ||
        !validate_span(mesh.cell_global_ordinals, mesh.cell_global_ordinals_len, "cell_global_ordinals", error) ||
        !validate_span(mesh.cell_markers, mesh.cell_markers_len, "cell_markers", error) ||
        !validate_span(mesh.facet_types, mesh.facet_types_len, "facet_types", error) ||
        !validate_span(mesh.facet_roles, mesh.facet_roles_len, "facet_roles", error) ||
        !validate_span(mesh.facet_offsets, mesh.facet_offsets_len, "facet_offsets", error) ||
        !validate_span(mesh.facet_nodes, mesh.facet_nodes_len, "facet_nodes", error) ||
        !validate_span(mesh.facet_global_ordinals, mesh.facet_global_ordinals_len, "facet_global_ordinals", error) ||
        !validate_span(mesh.facet_markers, mesh.facet_markers_len, "facet_markers", error) ||
        !validate_span(mesh.periodic_node_pairs, mesh.periodic_node_pairs_len, "periodic_node_pairs", error) ||
        !validate_span(mesh.periodic_boundary_pair_markers, mesh.periodic_boundary_pair_markers_len, "periodic_boundary_pair_markers", error)) return false;
    if (mesh.nodes_xyz_len == 0u || mesh.nodes_xyz_len % 3u != 0u) {
        error = "FEM mesh nodes_xyz length must be a non-zero multiple of 3";
        return false;
    }
    const uint64_t node_count_u64 = mesh.nodes_xyz_len / 3u;
    if (node_count_u64 > std::numeric_limits<uint32_t>::max() ||
        mesh.cell_types_len == 0u || mesh.cell_types_len > std::numeric_limits<uint32_t>::max() ||
        mesh.facet_types_len > std::numeric_limits<uint32_t>::max()) {
        error = "FEM mesh cardinality exceeds native 32-bit runtime limits";
        return false;
    }
    for (uint64_t i = 0; i < mesh.nodes_xyz_len; ++i) {
        if (!std::isfinite(mesh.nodes_xyz[i])) {
            error = "FEM mesh node coordinates must be finite";
            return false;
        }
    }
    if (mesh.periodic_node_pairs_len % 2u != 0u) {
        error = "FEM mesh periodic_node_pairs length must be even";
        return false;
    }
    if (mesh.periodic_boundary_pair_markers_len % 2u != 0u) {
        error = "FEM mesh periodic_boundary_pair_markers length must be even";
        return false;
    }
    if (mesh.geometry_edges != nullptr || mesh.geometry_edges_len != 0u ||
        mesh.geometry_points_m != nullptr || mesh.geometry_points_m_len != 0u) {
        const uint64_t edge_count = mesh.geometry_edges_len / 2u;
        if (!mesh.geometry_edges || !mesh.geometry_points_m || edge_count == 0u ||
            edge_count > 6u * mesh.cell_types_len ||
            edge_count + node_count_u64 > std::numeric_limits<int>::max() / 3u ||
            mesh.geometry_edges_len != 2u * edge_count ||
            mesh.geometry_points_m_len != 3u * edge_count) {
            error = "FEM quadratic geometry requires bounded vertex pairs and xyz points (2E, 3E)";
            return false;
        }
    }
    const uint32_t node_count = static_cast<uint32_t>(node_count_u64);
    return validate_csr(mesh.cell_types, mesh.cell_types_len, mesh.cell_offsets, mesh.cell_offsets_len,
               mesh.cell_nodes, mesh.cell_nodes_len, mesh.cell_global_ordinals, mesh.cell_global_ordinals_len,
               mesh.cell_markers, mesh.cell_markers_len, node_count, false, nullptr, 0u, mesh.nodes_xyz, error) &&
           validate_csr(mesh.facet_types, mesh.facet_types_len, mesh.facet_offsets, mesh.facet_offsets_len,
               mesh.facet_nodes, mesh.facet_nodes_len, mesh.facet_global_ordinals, mesh.facet_global_ordinals_len,
               mesh.facet_markers, mesh.facet_markers_len, node_count, true, mesh.facet_roles,
               mesh.facet_roles_len, mesh.nodes_xyz, error);
}

} // namespace

bool element_topology(uint32_t cell_type, ElementTopology &topology) {
    switch (cell_type) {
        case FULLMAG_FEM_CELL_TET4:
            topology = {4u, {kTetFaceOffsets, kTetFaceNodes, 4u, 12u}, {kTetEdgeOffsets, kTetEdgeNodes, 6u, 12u}};
            return true;
        case FULLMAG_FEM_CELL_PRISM6:
            topology = {6u, {kPrismFaceOffsets, kPrismFaceNodes, 5u, 18u}, {kPrismEdgeOffsets, kPrismEdgeNodes, 9u, 18u}};
            return true;
        case FULLMAG_FEM_CELL_PYRAMID5:
            topology = {5u, {kPyramidFaceOffsets, kPyramidFaceNodes, 5u, 16u}, {kPyramidEdgeOffsets, kPyramidEdgeNodes, 8u, 16u}};
            return true;
        case FULLMAG_FEM_CELL_HEX8:
            topology = {8u, {kHexFaceOffsets, kHexFaceNodes, 6u, 24u}, {kHexEdgeOffsets, kHexEdgeNodes, 12u, 24u}};
            return true;
        default:
            topology = {};
            return false;
    }
}

bool import_mesh_descriptor(
    const fullmag_fem_mesh_desc &descriptor,
    FemMeshRuntimeState &mesh,
    std::string &error)
{
    error.clear();
    if (!validate_mesh_topology(descriptor, error)) {
        return false;
    }

    FemMeshRuntimeState candidate;
    candidate.n_nodes = static_cast<uint32_t>(descriptor.nodes_xyz_len / 3u);
    candidate.n_elements = static_cast<uint32_t>(descriptor.cell_types_len);
    candidate.n_boundary_faces = static_cast<uint32_t>(descriptor.facet_types_len);
    copy_span(candidate.nodes_xyz, descriptor.nodes_xyz, descriptor.nodes_xyz_len);
    copy_span(candidate.geometry_edges, descriptor.geometry_edges, descriptor.geometry_edges_len);
    copy_span(candidate.geometry_points_m, descriptor.geometry_points_m, descriptor.geometry_points_m_len);
    copy_span(candidate.cell_types, descriptor.cell_types, descriptor.cell_types_len);
    copy_span(candidate.cell_offsets, descriptor.cell_offsets, descriptor.cell_offsets_len);
    copy_span(candidate.cell_nodes, descriptor.cell_nodes, descriptor.cell_nodes_len);
    copy_span(candidate.cell_global_ordinals, descriptor.cell_global_ordinals,
        descriptor.cell_global_ordinals_len);
    copy_span(candidate.cell_markers, descriptor.cell_markers, descriptor.cell_markers_len);
    copy_span(candidate.facet_types, descriptor.facet_types, descriptor.facet_types_len);
    copy_span(candidate.facet_roles, descriptor.facet_roles, descriptor.facet_roles_len);
    copy_span(candidate.facet_offsets, descriptor.facet_offsets, descriptor.facet_offsets_len);
    copy_span(candidate.facet_nodes, descriptor.facet_nodes, descriptor.facet_nodes_len);
    copy_span(candidate.facet_global_ordinals, descriptor.facet_global_ordinals,
        descriptor.facet_global_ordinals_len);
    copy_span(candidate.facet_markers, descriptor.facet_markers, descriptor.facet_markers_len);
    copy_span(candidate.periodic_node_pairs, descriptor.periodic_node_pairs,
        descriptor.periodic_node_pairs_len);
    copy_span(candidate.periodic_boundary_pair_markers,
        descriptor.periodic_boundary_pair_markers,
        descriptor.periodic_boundary_pair_markers_len);
    if (!validate_quadratic_geometry(candidate, error)) {
        return false;
    }
    mesh = std::move(candidate);
    return true;
}

bool is_elastic_only_plan(const fullmag_fem_plan_desc &p, bool rotated_dmi)
{
    // Rust attaches mechanics after creating the context. The base ABI carries
    // the empty magnetic state/material and no magnetic operators or drives.
    // Gamma and the precession policy retain their usual defaults.
    const bool no_magnetic_material =
        p.material.saturation_magnetisation == 0.0 && p.material.exchange_stiffness == 0.0 &&
        p.material.damping == 0.0 && p.ms_field_len == 0u && p.ms_element_field_len == 0u &&
        p.a_field_len == 0u && p.a_element_field_len == 0u && p.alpha_field_len == 0u;
    const bool no_local_interactions =
        p.has_uniaxial_anisotropy == 0 && p.has_cubic_anisotropy == 0 &&
        p.ku_field_len == 0u && p.ku2_field_len == 0u && p.kc1_field_len == 0u &&
        p.kc2_field_len == 0u && p.kc3_field_len == 0u &&
        p.anisotropy_axis_x_field_len == 0u && p.anisotropy_axis_y_field_len == 0u &&
        p.anisotropy_axis_z_field_len == 0u && !rotated_dmi && p.has_interfacial_dmi == 0 &&
        p.has_bulk_dmi == 0 && p.dind_field_len == 0u && p.dbulk_field_len == 0u;
    return p.initial_magnetization_len == 0u && no_magnetic_material && no_local_interactions &&
        p.enable_exchange == 0 && p.enable_demag == 0 && p.has_magnetoelastic == 0 && p.mel_strain_len == 0u &&
        p.has_external_field == 0 && p.regional_field_drive_count == 0u &&
        p.has_oersted_cylinder == 0 && p.oersted_field_len == 0u && p.temperature == 0.0 &&
        p.has_zhang_li_stt == 0 && p.has_slonczewski_stt == 0 && p.has_prescribed_sot == 0 &&
        p.stt_active_node_mask_len == 0u && p.stt_active_element_mask_len == 0u &&
        p.sot_active_node_mask_len == 0u &&
        p.frozen_mask_len == 0u && p.frozen_reference_len == 0u;
}

bool validate_mixed_body_certificate_v2(
    const fullmag_fem_plan_desc &plan,
    const fullmag_fem_mixed_body_certificate_v2 *certificate,
    std::string &error,
    const std::unordered_set<uint32_t> *non_magnetic_solid_markers,
    bool rotated_dmi,
    bool has_scalar_potential_ties)
{
    error.clear();
    if (certificate == nullptr && is_elastic_only_plan(plan, rotated_dmi)) {
        // Positive cell markers select elastic materials, with no magnetic owners.
        return validate_mesh_topology(plan.mesh, error);
    }
    FemMeshRuntimeState mesh;
    if (!import_mesh_descriptor(plan.mesh, mesh, error)) {
        return false;
    }

    std::unordered_set<uint32_t> magnetic_markers;
    bool has_magnetic_prism = false;
    bool has_magnetic_tet = false;
    for (size_t cell = 0; cell < mesh.cell_types.size(); ++cell) {
        const uint32_t mk = mesh.cell_markers[cell];
        if (mk == 0u) {
            continue;
        }
        if (non_magnetic_solid_markers != nullptr &&
            non_magnetic_solid_markers->count(mk) != 0u) {
            continue;
        }
        magnetic_markers.insert(mk);
        has_magnetic_prism = has_magnetic_prism ||
            mesh.cell_types[cell] == FULLMAG_FEM_CELL_PRISM6;
        has_magnetic_tet = has_magnetic_tet ||
            mesh.cell_types[cell] == FULLMAG_FEM_CELL_TET4;
    }
    // The v2 certificate is required only for the newly admitted mixed-prism
    // route.  Legacy all-tet multi-marker meshes already have their own
    // conforming-domain realization and must remain valid without this
    // append-only certificate.  A supplied certificate is still validated for
    // every topology; this condition only controls the null-certificate gate.
    const bool mixed_body_topology = has_magnetic_prism &&
        (magnetic_markers.size() > 1u || has_magnetic_tet);
    if (certificate == nullptr) {
        if (mixed_body_topology) {
            error =
                "mixed magnetic prism/tet or multi-marker topology requires "
                "native mixed-body ownership certificate v2";
        }
        return !mixed_body_topology;
    }

    if (certificate->abi_version != FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION ||
        certificate->struct_size != sizeof(fullmag_fem_mixed_body_certificate_v2)) {
        error = "mixed-body ownership certificate ABI version/size mismatch";
        return false;
    }
    if (certificate->body_count == 0u ||
        certificate->body_count > static_cast<uint64_t>(mesh.n_elements)) {
        error = "mixed-body ownership certificate body_count is outside the mesh extent";
        return false;
    }
    if (certificate->body_count > static_cast<uint64_t>(std::numeric_limits<size_t>::max()) ||
        !validate_span(certificate->body_markers, certificate->body_count,
            "mixed-body body_markers", error) ||
        !validate_span(certificate->body_node_offsets, certificate->body_node_offsets_len,
            "mixed-body body_node_offsets", error) ||
        !validate_span(certificate->body_node_indices, certificate->body_node_index_count,
            "mixed-body body_node_indices", error)) {
        return false;
    }
    if (certificate->body_node_offsets_len != certificate->body_count + 1u) {
        error = "mixed-body body_node_offsets length must equal body_count plus one";
        return false;
    }
    if (certificate->body_node_index_count >
        static_cast<uint64_t>(std::numeric_limits<size_t>::max())) {
        error = "mixed-body body_node_indices length exceeds addressable memory";
        return false;
    }

    std::unordered_set<uint32_t> certificate_markers;
    std::vector<int32_t> node_owner(mesh.n_nodes, -1);
    std::vector<uint8_t> node_seen_in_magnetic_cell(mesh.n_nodes, 0u);
    std::vector<std::array<double, 3>> body_min(
        static_cast<size_t>(certificate->body_count),
        std::array<double, 3>{std::numeric_limits<double>::infinity(),
         std::numeric_limits<double>::infinity(),
         std::numeric_limits<double>::infinity()});
    std::vector<std::array<double, 3>> body_max(
        static_cast<size_t>(certificate->body_count),
        std::array<double, 3>{-std::numeric_limits<double>::infinity(),
         -std::numeric_limits<double>::infinity(),
         -std::numeric_limits<double>::infinity()});

    for (uint64_t body = 0u; body < certificate->body_count; ++body) {
        const uint32_t marker = certificate->body_markers[body];
        if (marker == 0u || !certificate_markers.insert(marker).second) {
            error = "mixed-body certificate body markers must be unique and nonzero";
            return false;
        }
        const uint64_t start = certificate->body_node_offsets[body];
        const uint64_t end = certificate->body_node_offsets[body + 1u];
        if (start >= end || end > certificate->body_node_index_count) {
            error = "mixed-body certificate node offsets are empty, non-monotonic, or out of range";
            return false;
        }
        for (uint64_t cursor = start; cursor < end; ++cursor) {
            const uint32_t node = certificate->body_node_indices[cursor];
            if (node >= mesh.n_nodes) {
                error = "mixed-body certificate node index is outside the mesh";
                return false;
            }
            if (node_owner[node] != -1) {
                error = "mixed-body certificate assigns one node to multiple magnetic bodies";
                return false;
            }
            node_owner[node] = static_cast<int32_t>(body);
            for (size_t axis = 0u; axis < 3u; ++axis) {
                const double coordinate = mesh.nodes_xyz[3u * node + axis];
                body_min[body][axis] = std::min(body_min[body][axis], coordinate);
                body_max[body][axis] = std::max(body_max[body][axis], coordinate);
            }
        }
    }
    if (certificate_markers.size() != magnetic_markers.size()) {
        error = "mixed-body certificate body marker set does not match magnetic cell markers";
        return false;
    }
    for (uint32_t marker : magnetic_markers) {
        if (certificate_markers.find(marker) == certificate_markers.end()) {
            error = "mixed-body certificate omits a magnetic cell marker";
            return false;
        }
    }

    const auto body_for_marker = [&](uint32_t marker) -> int32_t {
        for (uint64_t body = 0u; body < certificate->body_count; ++body) {
            if (certificate->body_markers[body] == marker) {
                return static_cast<int32_t>(body);
            }
        }
        return -1;
    };
    for (size_t cell = 0u; cell < mesh.cell_types.size(); ++cell) {
        const uint32_t marker = mesh.cell_markers[cell];
        const uint32_t start = mesh.cell_offsets[cell];
        const uint32_t end = mesh.cell_offsets[cell + 1u];
        const bool is_nm = (non_magnetic_solid_markers != nullptr &&
                            non_magnetic_solid_markers->count(marker) != 0u);
        if (marker != 0u && !is_nm) {
            const int32_t body = body_for_marker(marker);
            if (body < 0) {
                error = "mixed-body certificate has no owner for a magnetic cell marker";
                return false;
            }
            for (uint32_t cursor = start; cursor < end; ++cursor) {
                const uint32_t node = mesh.cell_nodes[cursor];
                if (node_owner[node] != body) {
                    error = "mixed-body certificate magnetic cell crosses body ownership";
                    return false;
                }
                node_seen_in_magnetic_cell[node] = 1u;
            }
        } else {
            // A conforming air (marker == 0) or non-magnetic solid (is_nm) cell
            // may contain boundary nodes from one or more magnetic bodies. Only
            // a magnetic cell is an ownership bridge; the branch above enforces
            // magnetic-body ownership while preserving bonded FM/NM interfaces.
            (void)start;
            (void)end;
        }
    }
    for (uint32_t node = 0u; node < mesh.n_nodes; ++node) {
        if (node_owner[node] >= 0 && node_seen_in_magnetic_cell[node] == 0u) {
            error = "mixed-body certificate owns a node outside its magnetic cells";
            return false;
        }
    }

    if (certificate->pair_count >
        static_cast<uint64_t>(std::numeric_limits<size_t>::max()) ||
        !validate_span(certificate->pair_body_a, certificate->pair_count,
            "mixed-body pair_body_a", error) ||
        !validate_span(certificate->pair_body_b, certificate->pair_count,
            "mixed-body pair_body_b", error) ||
        !validate_span(certificate->pair_min_gap_m, certificate->pair_count,
            "mixed-body pair_min_gap_m", error) ||
        !validate_span(certificate->pair_contact_state, certificate->pair_count,
            "mixed-body pair_contact_state", error)) {
        return false;
    }
    if (certificate->body_count > 1u &&
        certificate->body_count - 1u >
            std::numeric_limits<uint64_t>::max() / certificate->body_count) {
        error = "mixed-body certificate body_count overflows pair cardinality";
        return false;
    }
    const uint64_t expected_pair_count =
        certificate->body_count * (certificate->body_count - 1u) / 2u;
    if (certificate->pair_count != expected_pair_count) {
        error = "mixed-body certificate must contain exactly one pair for every body combination";
        return false;
    }

    double coordinate_scale = 1.0;
    for (uint32_t node = 0u; node < mesh.n_nodes; ++node) {
        for (size_t axis = 0u; axis < 3u; ++axis) {
            coordinate_scale = std::max(coordinate_scale,
                std::abs(mesh.nodes_xyz[3u * node + axis]));
        }
    }
    const double geometry_tolerance = std::max(
        1e-18,
        256.0 * std::numeric_limits<double>::epsilon() * coordinate_scale);
    std::set<std::pair<uint32_t, uint32_t>> seen_pairs;
    for (uint64_t pair = 0u; pair < certificate->pair_count; ++pair) {
        const uint32_t body_a = certificate->pair_body_a[pair];
        const uint32_t body_b = certificate->pair_body_b[pair];
        if (body_a >= certificate->body_count || body_b >= certificate->body_count ||
            body_a >= body_b || !seen_pairs.emplace(body_a, body_b).second) {
            error = "mixed-body certificate pair indices must be unique canonical body combinations";
            return false;
        }
        double squared_box_gap = 0.0;
        for (size_t axis = 0u; axis < 3u; ++axis) {
            const double gap = body_max[body_a][axis] < body_min[body_b][axis]
                ? body_min[body_b][axis] - body_max[body_a][axis]
                : body_max[body_b][axis] < body_min[body_a][axis]
                    ? body_min[body_a][axis] - body_max[body_b][axis]
                    : 0.0;
            squared_box_gap += gap * gap;
        }
        const double computed_gap = std::sqrt(squared_box_gap);
        const uint32_t contact_state = certificate->pair_contact_state[pair];
        const double certified_gap = certificate->pair_min_gap_m[pair];
        if (contact_state == FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE) {
            if (plan.enable_demag != 0) {
                if (!has_scalar_potential_ties) {
                    error =
                        "mixed-body certificate touching_split_interface requires "
                        "enable_demag == 0 without scalar-potential tie reduction";
                    return false;
                }
                if (plan.demag_realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET &&
                    plan.demag_realization != FULLMAG_FEM_DEMAG_AIRBOX_ROBIN) {
                    error =
                        "touching_split_interface with Fredkin-Koehler FEM/BEM demag "
                        "is unsupported; use Airbox Poisson";
                    return false;
                }
            }
            if (!std::isfinite(certified_gap) || certified_gap != 0.0) {
                error = "mixed-body certificate touching_split_interface requires min_gap_m == 0";
                return false;
            }
            if (!std::isfinite(computed_gap) || computed_gap > geometry_tolerance) {
                error =
                    "mixed-body certificate touching_split_interface does not match "
                    "zero AABB gap";
                return false;
            }
            continue;
        }
        if (contact_state != FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED) {
            error = "mixed-body certificate contact_state is not separated";
            return false;
        }
        if (!std::isfinite(certified_gap) || certified_gap <= 0.0) {
            error = "mixed-body certificate min_gap_m must be finite and positive";
            return false;
        }
        if (!std::isfinite(computed_gap) || !(computed_gap > geometry_tolerance)) {
            error =
                "mixed-body native AABB separation proof unavailable: body bounds "
                "touch or overlap; this mixed-body geometry is unsupported";
            return false;
        }
        // The producer records the exact gap between the realized body AABBs,
        // not an arbitrary lower bound.  Require the native recomputation to
        // agree within the coordinate-scale tolerance so a stale or inflated
        // certificate cannot admit a different mesh.
        if (std::abs(certified_gap - computed_gap) > geometry_tolerance) {
            error =
                "mixed-body certificate min_gap_m does not match the native "
                "body AABB separation";
            return false;
        }
    }
    return true;
}

bool validate_mixed_body_certificate_v3(
    const fullmag_fem_mesh_desc &mesh_desc,
    const fullmag_fem_mixed_body_certificate_v3 *certificate,
    std::string &error)
{
    error.clear();
    FemMeshRuntimeState mesh;
    if (!import_mesh_descriptor(mesh_desc, mesh, error)) {
        return false;
    }
    if (certificate == nullptr) {
        error = "mixed-body ownership certificate v3 pointer is null";
        return false;
    }
    if (!validate_mtj_abi_prefix_v1(
            certificate->prefix,
            FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "mixed-body ownership certificate v3",
            error)) {
        return false;
    }
    if (certificate->body_count == 0u ||
        certificate->body_count > static_cast<uint64_t>(mesh.n_elements)) {
        error = "mixed-body ownership certificate v3 body_count is outside the mesh extent";
        return false;
    }
    if (!std::isfinite(certificate->scaled_jacobian_p05) ||
        certificate->scaled_jacobian_p05 < 0.1) {
        error = "mixed-body ownership certificate v3 requires scaled_jacobian_p05 >= 0.1";
        return false;
    }
    if (!validate_span(certificate->body_markers, certificate->body_count, "v3 body_markers", error) ||
        !validate_span(certificate->body_material_basis, certificate->body_count, "v3 body_material_basis", error) ||
        !validate_span(certificate->body_node_offsets, certificate->body_node_offsets_len, "v3 body_node_offsets", error) ||
        !validate_span(certificate->body_node_indices, certificate->body_node_index_count, "v3 body_node_indices", error)) {
        return false;
    }
    if (certificate->body_node_offsets_len != certificate->body_count + 1u) {
        error = "v3 body_node_offsets length must equal body_count plus one";
        return false;
    }
    if (certificate->body_node_offsets[0] != 0u ||
        certificate->body_node_offsets[certificate->body_count] != certificate->body_node_index_count) {
        error = "v3 body_node_offsets bounds do not match body_node_index_count";
        return false;
    }

    const size_t body_count = static_cast<size_t>(certificate->body_count);
    std::unordered_set<uint32_t> marker_seen;
    std::vector<std::unordered_set<uint32_t>> body_realized_nodes(body_count);
    std::vector<uint32_t> marker_to_body;
    uint32_t max_marker = 0u;
    for (size_t b = 0; b < body_count; ++b) {
        const uint32_t m = certificate->body_markers[b];
        if (m == 0u || !marker_seen.insert(m).second) {
            error = "v3 body_markers must be non-zero and distinct";
            return false;
        }
        const uint32_t basis = certificate->body_material_basis[b];
        if (basis != FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1 &&
            basis != FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0) {
            error = "v3 body_material_basis must be body_owned_p1 or element_dg0";
            return false;
        }
        max_marker = std::max(max_marker, m);
    }
    marker_to_body.assign(static_cast<size_t>(max_marker) + 1u, UINT32_MAX);
    for (size_t b = 0; b < body_count; ++b) {
        marker_to_body[certificate->body_markers[b]] = static_cast<uint32_t>(b);
    }

    std::vector<bool> body_has_cell(body_count, false);
    for (size_t cell = 0; cell < mesh.cell_types.size(); ++cell) {
        const uint32_t marker = mesh.cell_markers.empty() ? 0u : mesh.cell_markers[cell];
        const uint32_t ctype = mesh.cell_types[cell];
        if (marker == 0u) {
            if (ctype != FULLMAG_FEM_CELL_TET4 &&
                ctype != FULLMAG_FEM_CELL_PYRAMID5 &&
                ctype != FULLMAG_FEM_CELL_PRISM6) {
                error = "v3 nonmagnetic mesh cell has unsupported family";
                return false;
            }
            continue;
        }
        if (ctype != FULLMAG_FEM_CELL_TET4 && ctype != FULLMAG_FEM_CELL_PRISM6) {
            error = "v3 magnetic cells must be tet4 or prism6";
            return false;
        }
        if (marker > max_marker || marker_to_body[marker] == UINT32_MAX) {
            error = "v3 mesh magnetic cell marker is missing from certificate body_markers";
            return false;
        }
        const size_t body = marker_to_body[marker];
        body_has_cell[body] = true;
        const uint32_t start = mesh.cell_offsets[cell];
        const uint32_t end = mesh.cell_offsets[cell + 1u];
        for (uint32_t cursor = start; cursor < end; ++cursor) {
            body_realized_nodes[body].insert(mesh.cell_nodes[cursor]);
        }
    }
    for (size_t b = 0; b < body_count; ++b) {
        if (!body_has_cell[b]) {
            error = "v3 certified magnetic body has zero realized cells";
            return false;
        }
        const uint64_t off0 = certificate->body_node_offsets[b];
        const uint64_t off1 = certificate->body_node_offsets[b + 1u];
        if (off1 < off0 || off1 > certificate->body_node_index_count) {
            error = "v3 body_node_offsets is not monotonically non-decreasing";
            return false;
        }
        std::vector<uint32_t> claimed(
            certificate->body_node_indices + off0,
            certificate->body_node_indices + off1);
        std::vector<uint32_t> realized(
            body_realized_nodes[b].begin(), body_realized_nodes[b].end());
        std::sort(claimed.begin(), claimed.end());
        std::sort(realized.begin(), realized.end());
        if (claimed != realized) {
            error = "v3 body_node_indices do not match realized magnetic cell node ownership";
            return false;
        }
    }

    // Validate spacers.
    const size_t spacer_count = static_cast<size_t>(certificate->spacer_count);
    if (spacer_count > 0u) {
        if (!validate_span(certificate->spacer_kind, spacer_count, "v3 spacer_kind", error) ||
            !validate_span(certificate->spacer_lower_body_index, spacer_count, "v3 spacer_lower", error) ||
            !validate_span(certificate->spacer_upper_body_index, spacer_count, "v3 spacer_upper", error) ||
            !validate_span(certificate->spacer_element_offsets, certificate->spacer_element_offsets_len, "v3 spacer_offsets", error) ||
            !validate_span(certificate->spacer_element_indices, certificate->spacer_element_index_count, "v3 spacer_elements", error)) {
            return false;
        }
        if (certificate->spacer_element_offsets_len != spacer_count + 1u ||
            certificate->spacer_element_offsets[0] != 0u ||
            certificate->spacer_element_offsets[spacer_count] != certificate->spacer_element_index_count) {
            error = "v3 spacer_element_offsets bounds are invalid";
            return false;
        }
        for (size_t s = 0; s < spacer_count; ++s) {
            if (certificate->spacer_kind[s] < FULLMAG_FEM_SPACER_KIND_METALLIC_OHMIC ||
                certificate->spacer_kind[s] > FULLMAG_FEM_SPACER_KIND_INSULATING ||
                certificate->spacer_lower_body_index[s] >= body_count ||
                certificate->spacer_upper_body_index[s] >= body_count ||
                certificate->spacer_lower_body_index[s] == certificate->spacer_upper_body_index[s]) {
                error = "v3 spacer metadata references invalid kind or bodies";
                return false;
            }
            const uint64_t e0 = certificate->spacer_element_offsets[s];
            const uint64_t e1 = certificate->spacer_element_offsets[s + 1u];
            if (e1 <= e0 || e1 > certificate->spacer_element_index_count) {
                error = "v3 spacer must own at least one prism6 element";
                return false;
            }
            for (uint64_t idx = e0; idx < e1; ++idx) {
                const uint32_t elem = certificate->spacer_element_indices[idx];
                if (elem >= mesh.n_elements ||
                    mesh.cell_types[elem] != FULLMAG_FEM_CELL_PRISM6 ||
                    (!mesh.cell_markers.empty() && mesh.cell_markers[elem] != 0u)) {
                    error = "v3 spacer element must be a nonmagnetic prism6 cell";
                    return false;
                }
            }
        }
    }

    // Validate interface markers.
    const size_t iface_count = static_cast<size_t>(certificate->interface_count);
    if (iface_count > 0u && certificate->interfaces == nullptr) {
        error = "v3 interfaces pointer is null for non-zero interface_count";
        return false;
    }
    for (size_t idx = 0; idx < iface_count; ++idx) {
        const auto &iface = certificate->interfaces[idx];
        if (!validate_mtj_abi_prefix_v1(
                iface.prefix,
                FULLMAG_FEM_MIXED_BODY_INTERFACE_V3_DESC_MIN_SIZE_V1,
                FULLMAG_MTJ_KNOWN_FEATURES_V1,
                "v3 interface descriptor",
                error)) {
            return false;
        }
        if (iface.minus_body_index >= body_count || iface.facet_count == 0u ||
            iface.minus_facet_marker == 0u) {
            error = "v3 interface descriptor has invalid minus body or facet count";
            return false;
        }
        const double nlen = std::sqrt(
            iface.unit_normal[0] * iface.unit_normal[0] +
            iface.unit_normal[1] * iface.unit_normal[1] +
            iface.unit_normal[2] * iface.unit_normal[2]);
        if (!std::isfinite(nlen) || std::abs(nlen - 1.0) > 1.0e-6) {
            error = "v3 interface descriptor unit_normal is not normalized";
            return false;
        }
        if (iface.minus_facet_nodes == nullptr ||
            iface.minus_facet_nodes_len != iface.facet_count * 3u) {
            error = "v3 interface minus_facet_nodes length mismatch";
            return false;
        }
        const auto &minus_nodes = body_realized_nodes[iface.minus_body_index];
        for (uint64_t k = 0; k < iface.minus_facet_nodes_len; ++k) {
            if (minus_nodes.find(iface.minus_facet_nodes[k]) == minus_nodes.end()) {
                error = "v3 interface minus_facet_nodes reference node outside minus body";
                return false;
            }
        }
        if (iface.pairing_kind == FULLMAG_FEM_INTERFACE_PAIRING_SINGLE_SIDED) {
            if (iface.plus_body_index != UINT32_MAX || iface.plus_facet_nodes != nullptr) {
                error = "v3 single_sided interface must not set plus body or facets";
                return false;
            }
        } else if (iface.pairing_kind == FULLMAG_FEM_INTERFACE_PAIRING_CONFORMAL_SHARED) {
            if (iface.plus_body_index >= body_count ||
                iface.plus_body_index == iface.minus_body_index) {
                error = "v3 conformal_shared interface requires distinct plus body";
                return false;
            }
            const auto &plus_nodes = body_realized_nodes[iface.plus_body_index];
            for (uint64_t k = 0; k < iface.minus_facet_nodes_len; ++k) {
                if (plus_nodes.find(iface.minus_facet_nodes[k]) == plus_nodes.end()) {
                    error = "v3 conformal_shared facet must lie on shared nodes of both bodies";
                    return false;
                }
            }
        } else if (iface.pairing_kind == FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR ||
                   iface.pairing_kind == FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR) {
            if (iface.plus_body_index >= body_count ||
                iface.plus_body_index == iface.minus_body_index ||
                iface.plus_facet_marker == 0u ||
                iface.plus_facet_nodes == nullptr ||
                iface.plus_facet_nodes_len != iface.facet_count * 3u) {
                error = "v3 paired interface descriptor has invalid plus body or facets";
                return false;
            }
            const auto &plus_nodes = body_realized_nodes[iface.plus_body_index];
            for (uint64_t k = 0; k < iface.plus_facet_nodes_len; ++k) {
                const uint32_t pn = iface.plus_facet_nodes[k];
                if (plus_nodes.find(pn) == plus_nodes.end() ||
                    minus_nodes.find(pn) != minus_nodes.end()) {
                    error = "v3 paired interface plus_facet_nodes must belong strictly to plus body";
                    return false;
                }
            }
        } else {
            error = "v3 interface descriptor has unsupported pairing_kind";
            return false;
        }
    }

    // Validate body separation pairs.
    const uint64_t expected_pair_count =
        (static_cast<uint64_t>(body_count) * static_cast<uint64_t>(body_count - 1u)) / 2u;
    if (certificate->pair_count != expected_pair_count) {
        error = "v3 body separation pair coverage is incomplete";
        return false;
    }
    bool has_split_interface = false;
    bool has_conformal_contact = false;
    if (expected_pair_count > 0u) {
        if (!validate_span(certificate->pair_body_a, expected_pair_count, "v3 pair_body_a", error) ||
            !validate_span(certificate->pair_body_b, expected_pair_count, "v3 pair_body_b", error) ||
            !validate_span(certificate->pair_min_gap_m, expected_pair_count, "v3 pair_min_gap_m", error) ||
            !validate_span(certificate->pair_contact_state, expected_pair_count, "v3 pair_contact_state", error) ||
            !validate_span(certificate->pair_shared_node_count, expected_pair_count, "v3 pair_shared_node_count", error) ||
            !validate_span(certificate->pair_spacer_index, expected_pair_count, "v3 pair_spacer_index", error) ||
            !validate_span(certificate->pair_interface_index, expected_pair_count, "v3 pair_interface_index", error)) {
            return false;
        }
        std::set<std::pair<uint32_t, uint32_t>> seen_pairs;
        for (size_t p = 0; p < expected_pair_count; ++p) {
            const uint32_t a = certificate->pair_body_a[p];
            const uint32_t b = certificate->pair_body_b[p];
            if (a >= b || b >= body_count || !seen_pairs.emplace(a, b).second) {
                error = "v3 body separation pairs must satisfy a < b < body_count without duplicates";
                return false;
            }
            const double gap = certificate->pair_min_gap_m[p];
            if (!std::isfinite(gap) || gap < 0.0) {
                error = "v3 pair_min_gap_m must be finite and >= 0";
                return false;
            }
            uint64_t actual_shared = 0u;
            for (const uint32_t node : body_realized_nodes[a]) {
                if (body_realized_nodes[b].find(node) != body_realized_nodes[b].end()) {
                    ++actual_shared;
                }
            }
            if (actual_shared != certificate->pair_shared_node_count[p]) {
                error = "v3 pair_shared_node_count disagrees with realized body node intersection";
                return false;
            }
            const uint32_t state = certificate->pair_contact_state[p];
            const uint32_t spacer_idx = certificate->pair_spacer_index[p];
            const uint32_t iface_idx = certificate->pair_interface_index[p];
            if (state == FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SEPARATED) {
                if (actual_shared != 0u || gap <= 0.0 || spacer_idx != UINT32_MAX) {
                    error = "v3 separated body pair requires positive gap, zero shared nodes, and no spacer";
                    return false;
                }
            } else if (state == FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED) {
                if (actual_shared != 0u || gap <= 0.0 ||
                    spacer_idx >= spacer_count || iface_idx >= iface_count ||
                    certificate->interfaces[iface_idx].pairing_kind !=
                        FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR) {
                    error = "v3 spacer_coupled pair requires positive gap, zero shared nodes, valid spacer, and matched_facet_pair interface";
                    return false;
                }
            } else if (state == FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_CONFORMAL) {
                has_conformal_contact = true;
                if (actual_shared == 0u || gap > 1.0e-15 ||
                    spacer_idx != UINT32_MAX || iface_idx >= iface_count ||
                    certificate->interfaces[iface_idx].pairing_kind !=
                        FULLMAG_FEM_INTERFACE_PAIRING_CONFORMAL_SHARED) {
                    error = "v3 touching_conformal pair requires positive shared nodes, zero gap, and conformal_shared interface";
                    return false;
                }
                if (certificate->body_material_basis[a] != FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0 ||
                    certificate->body_material_basis[b] != FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0) {
                    error = "v3 touching_conformal bodies require element_dg0 material basis";
                    return false;
                }
            } else if (state == FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE) {
                has_split_interface = true;
                if (actual_shared != 0u || gap > 1.0e-15 ||
                    spacer_idx != UINT32_MAX || iface_idx >= iface_count ||
                    certificate->interfaces[iface_idx].pairing_kind !=
                        FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR) {
                    error = "v3 touching_split_interface pair requires zero shared nodes, zero gap, and split_coincident_pair interface";
                    return false;
                }
            } else {
                error = "v3 body separation pair contact_state is invalid or uncertified (overlap/bridged rejected fail-closed)";
                return false;
            }
        }
    }
    (void)has_conformal_contact;

    if (has_split_interface) {
        if (certificate->tie_pair_count == 0u ||
            certificate->tie_pairs == nullptr ||
            certificate->tie_pairs_len != certificate->tie_pair_count * 2u) {
            error = "v3 touching_split_interface requires non-empty scalar_potential_tie_pairs";
            return false;
        }
        for (uint64_t t = 0; t < certificate->tie_pair_count; ++t) {
            const uint32_t u = certificate->tie_pairs[2u * t + 0u];
            const uint32_t v = certificate->tie_pairs[2u * t + 1u];
            if (u >= mesh.n_nodes || v >= mesh.n_nodes || u == v) {
                error = "v3 scalar_potential_tie_pairs references invalid or self-paired node";
                return false;
            }
            const double dx = mesh.nodes_xyz[3u * u + 0u] - mesh.nodes_xyz[3u * v + 0u];
            const double dy = mesh.nodes_xyz[3u * u + 1u] - mesh.nodes_xyz[3u * v + 1u];
            const double dz = mesh.nodes_xyz[3u * u + 2u] - mesh.nodes_xyz[3u * v + 2u];
            if (std::sqrt(dx * dx + dy * dy + dz * dz) > 1.0e-12) {
                error = "v3 scalar_potential_tie_pairs nodes are not coincident";
                return false;
            }
        }
    } else if (certificate->tie_pair_count != 0u) {
        error = "v3 scalar_potential_tie_pairs must be empty without touching_split_interface";
        return false;
    }

    return true;
}

bool require_linear_solver_geometry(const fullmag_fem_mesh_desc &mesh, std::string &error)
{
    // Do not access optional tails until the wire prefix is known to match.
    if (mesh.abi_version != FULLMAG_FEM_MESH_DESC_ABI_VERSION ||
        mesh.struct_size != sizeof(mesh)) {
        error = "FEM mesh ABI version or struct_size mismatch";
        return false;
    }
    if (mesh.geometry_edges || mesh.geometry_edges_len ||
        mesh.geometry_points_m || mesh.geometry_points_m_len) {
        error = "FEM quadratic geometry requires a versioned CPU magnetic plan. "
                "The requested solver has no qualified curved-element operators.";
        return false;
    }
    return true;
}

static bool import_solver_mesh(
    Context &ctx,
    const fullmag_fem_mesh_desc &mesh,
    std::string &error)
{
    invalidate_thermal_brown_moments(ctx);
    auto saved_nm_markers = std::move(ctx.mesh.non_magnetic_solid_markers);
    auto saved_tie_pairs = std::move(ctx.mesh.scalar_potential_tie_pairs);
    if (!import_mesh_descriptor(mesh, ctx.mesh, error)) {
        ctx.mesh.non_magnetic_solid_markers = std::move(saved_nm_markers);
        ctx.mesh.scalar_potential_tie_pairs = std::move(saved_tie_pairs);
        return false;
    }
    ctx.mesh.non_magnetic_solid_markers = std::move(saved_nm_markers);
    ctx.mesh.scalar_potential_tie_pairs = std::move(saved_tie_pairs);
    if (!build_static_periodic_reduction(ctx, error)) {
        return false;
    }
    if (!build_static_scalar_potential_tie_reduction(ctx, error)) {
        return false;
    }

    ctx.mesh.periodic_boundary_marker_set.clear();
    if (mesh.periodic_boundary_pair_markers_len > 0) {
        for (uint64_t i = 0; i < mesh.periodic_boundary_pair_markers_len; ++i) {
            ctx.mesh.periodic_boundary_marker_set.insert(
                mesh.periodic_boundary_pair_markers[i]);
        }
    }

    return true;
}

bool initialize_mesh_plan_fields(
    Context &ctx,
    const fullmag_fem_mesh_desc &mesh,
    std::string &error)
{
    if (!require_linear_solver_geometry(mesh, error)) return false;
    return import_solver_mesh(ctx, mesh, error);
}

// Called only after initialize_base_plan_fields has checked the ABI, lane and material.
bool initialize_magnetic_mesh_plan_fields(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    const uint32_t *canonical_boundary_marker,
    std::string &error)
{
    const auto &mesh = plan.mesh;
    if (!mesh.geometry_edges && !mesh.geometry_edges_len &&
        !mesh.geometry_points_m && !mesh.geometry_points_m_len) {
        return initialize_mesh_plan_fields(ctx, mesh, error);
    }
    if (!canonical_boundary_marker || *canonical_boundary_marker == 0u ||
        !mesh.facet_types_len || mesh.facet_markers_len != mesh.facet_types_len ||
        mesh.cell_markers_len != mesh.cell_types_len) {
        error = "Mapped CPU requires explicit cell markers and the canonical Poisson boundary "
                "of a versioned magnetic plan. fallback=none";
        return false;
    }
    if (!import_solver_mesh(ctx, mesh, error)) return false;
    if (std::find(ctx.mesh.cell_markers.begin(), ctx.mesh.cell_markers.end(), 0u) ==
        ctx.mesh.cell_markers.end()) {
        error = "Mapped CPU requires air (marker 0) in the shared Poisson domain. fallback=none";
        return false;
    }
    return true;
}

bool validate_supported_physics_topology(
    const Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error)
{
    const bool tetrahedral = std::all_of(
        ctx.mesh.cell_types.begin(), ctx.mesh.cell_types.end(),
        [](uint32_t type) { return type == FULLMAG_FEM_CELL_TET4; }) &&
        std::all_of(
            ctx.mesh.facet_types.begin(), ctx.mesh.facet_types.end(),
            [](uint32_t type) { return type == FULLMAG_FEM_FACET_TRI3; });
    const bool mapped = !ctx.mesh.geometry_edges.empty();
    if (plan.fe_order == 2u || mapped) {
        if (!tetrahedral || !ctx.mesh.periodic_node_pairs.empty() ||
            !ctx.mesh.periodic_boundary_pair_markers.empty() ||
            std::find(ctx.mesh.facet_roles.begin(), ctx.mesh.facet_roles.end(),
                      FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM) != ctx.mesh.facet_roles.end() ||
            !ctx.mesh.scalar_potential_tie_pairs.empty() ||
            !ctx.mesh.non_magnetic_solid_markers.empty() ||
            is_elastic_only_plan(plan, ctx.dmi.rotated_interfacial_enabled)) {
            error = mapped
                ? "Mapped CPU requires a nonperiodic magnetic Tet4 mesh with Tri3 facets"
                : "P2 magnetization requires a nonperiodic magnetic Tet4 mesh with Tri3 facets";
            return false;
        }
        const bool cellwise = mapped && plan.ms_element_field_len == ctx.mesh.n_elements &&
            plan.a_element_field_len == ctx.mesh.n_elements;
        uint32_t magnetic_marker = 0u;
        for (const uint32_t marker : ctx.mesh.cell_markers) {
            if (marker == 0u) continue;
            if (!cellwise && magnetic_marker != 0u && marker != magnetic_marker) {
                error = mapped
                    ? "Mapped CPU requires a single magnetic body marker"
                    : "P2 magnetization requires a single magnetic body marker";
                return false;
            }
            magnetic_marker = marker;
        }
    }
    if (tetrahedral) {
        if (plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
            error =
                "native FEM tetrahedral scope rejected: required=double; "
                "failed_predicates=[double_precision]; fallback=none";
            return false;
        }
        return true;
    }

    // Mechanical solids support Prism6 (MITC6/ANS + EAS-1) and Hex8 (B-bar)
    // and mixed mechanical/airbox topologies (Tet4/Prism6/Hex8 mechanical + Pyramid5/Tet4 air,
    // strictly forbidding Pyramid5 inside non-air regions) in double precision on CPU and CUDA GPU.
    const std::string mfem_device_early =
        plan.mfem_device_string != nullptr ? plan.mfem_device_string : "";
    const bool mechanical_plan = plan.has_magnetoelastic != 0 ||
        is_elastic_only_plan(plan, ctx.dmi.rotated_interfacial_enabled);
    if (mechanical_plan && (mfem_device_early == "cpu" || mfem_device_early == "cuda")) {
        const bool all_valid_cells = !ctx.mesh.cell_types.empty() &&
            std::all_of(ctx.mesh.cell_types.begin(), ctx.mesh.cell_types.end(), [](uint32_t t) {
                return t == FULLMAG_FEM_CELL_TET4 || t == FULLMAG_FEM_CELL_PRISM6 ||
                       t == FULLMAG_FEM_CELL_HEX8 || t == FULLMAG_FEM_CELL_PYRAMID5;
            });
        const bool all_valid_facets = std::all_of(
            ctx.mesh.facet_types.begin(), ctx.mesh.facet_types.end(), [](uint32_t t) {
                return t == FULLMAG_FEM_FACET_TRI3 || t == FULLMAG_FEM_FACET_QUAD4;
            });
        bool no_mech_pyramid = true;
        for (size_t i = 0; i < ctx.mesh.cell_types.size(); ++i) {
            if (ctx.mesh.cell_types[i] == FULLMAG_FEM_CELL_PYRAMID5) {
                const uint32_t mk =
                    (i < ctx.mesh.cell_markers.size()) ? ctx.mesh.cell_markers[i] : 1u;
                if (mk != 0u) {
                    no_mech_pyramid = false;
                    break;
                }
            }
        }
        const bool exact_cells = plan.mesh.cell_types_len == ctx.mesh.cell_types.size() &&
            std::equal(ctx.mesh.cell_types.begin(), ctx.mesh.cell_types.end(), plan.mesh.cell_types);
        if (plan.precision == FULLMAG_FEM_PRECISION_DOUBLE && all_valid_cells &&
            all_valid_facets && no_mech_pyramid && exact_cells) {
            return true;
        }
    }

    const auto has_cell_family = [&](uint32_t type) {
        return std::find(ctx.mesh.cell_types.begin(), ctx.mesh.cell_types.end(), type) !=
            ctx.mesh.cell_types.end();
    };
    const auto has_facet_family = [&](uint32_t type) {
        return std::find(ctx.mesh.facet_types.begin(), ctx.mesh.facet_types.end(), type) !=
            ctx.mesh.facet_types.end();
    };
    const bool exact_cell_families =
        has_cell_family(FULLMAG_FEM_CELL_TET4) &&
        has_cell_family(FULLMAG_FEM_CELL_PRISM6) &&
        has_cell_family(FULLMAG_FEM_CELL_PYRAMID5) &&
        std::all_of(
            ctx.mesh.cell_types.begin(), ctx.mesh.cell_types.end(),
            [](uint32_t type) {
                return type == FULLMAG_FEM_CELL_TET4 ||
                    type == FULLMAG_FEM_CELL_PRISM6 ||
                    type == FULLMAG_FEM_CELL_PYRAMID5;
            });
    const bool exact_facet_families =
        std::find(ctx.mesh.facet_types.begin(), ctx.mesh.facet_types.end(),
            FULLMAG_FEM_FACET_QUAD4) != ctx.mesh.facet_types.end() &&
        std::all_of(
            ctx.mesh.facet_types.begin(), ctx.mesh.facet_types.end(),
            [](uint32_t type) {
                return type == FULLMAG_FEM_FACET_TRI3 ||
                    type == FULLMAG_FEM_FACET_QUAD4;
            });
    const bool pure_prism_cell_family =
        !ctx.mesh.cell_types.empty() &&
        std::all_of(
            ctx.mesh.cell_types.begin(), ctx.mesh.cell_types.end(),
            [](uint32_t type) { return type == FULLMAG_FEM_CELL_PRISM6; });
    const bool pure_prism_facet_families =
        has_facet_family(FULLMAG_FEM_FACET_TRI3) &&
        has_facet_family(FULLMAG_FEM_FACET_QUAD4) &&
        std::all_of(
            ctx.mesh.facet_types.begin(), ctx.mesh.facet_types.end(),
            [](uint32_t type) {
                return type == FULLMAG_FEM_FACET_TRI3 ||
                    type == FULLMAG_FEM_FACET_QUAD4;
            });
    // A magnetic body may be represented by either a swept prism6 or a
    // tetrahedral P1 region. The previous admission rule coupled the
    // magnetic mask to prism6 and rejected a valid disconnected prism6+tet4
    // workload before MFEM could assemble body-owned nodal coefficients.
    // Keep the air side deliberately narrow: tet4 and pyramid5 are the only
    // non-magnetic cells in the mixed-P1 contract.
    const bool has_material_interface_facets = std::any_of(
        ctx.mesh.facet_roles.begin(), ctx.mesh.facet_roles.end(),
        [](uint32_t role) { return role == FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE; });
    const bool allow_v3_prism6_spacer = has_material_interface_facets;
    const auto is_magnetic_cell_family = [](uint32_t type) {
        return type == FULLMAG_FEM_CELL_PRISM6 || type == FULLMAG_FEM_CELL_TET4;
    };
    const auto is_air_cell_family = [allow_v3_prism6_spacer](uint32_t type) {
        return type == FULLMAG_FEM_CELL_TET4 ||
            type == FULLMAG_FEM_CELL_PYRAMID5 ||
            (allow_v3_prism6_spacer && type == FULLMAG_FEM_CELL_PRISM6);
    };
    bool markers_match_scope =
        ctx.mesh.cell_markers.size() == ctx.mesh.cell_types.size();
    for (size_t i = 0; markers_match_scope && i < ctx.mesh.cell_types.size(); ++i) {
        const bool magnetic = ctx.mesh.cell_markers[i] != 0u;
        markers_match_scope = magnetic
            ? is_magnetic_cell_family(ctx.mesh.cell_types[i])
            : is_air_cell_family(ctx.mesh.cell_types[i]);
    }
    bool pure_prism_has_magnetic_markers = false;
    bool pure_prism_has_air_markers = false;
    uint32_t first_nonzero_cell_marker = 0u;
    bool has_distinct_magnetic_bodies = false;
    if (ctx.mesh.cell_markers.size() == ctx.mesh.cell_types.size()) {
        for (uint32_t marker : ctx.mesh.cell_markers) {
            if (marker == 0u) {
                pure_prism_has_air_markers = true;
            } else {
                pure_prism_has_magnetic_markers = true;
                if (first_nonzero_cell_marker == 0u) {
                    first_nonzero_cell_marker = marker;
                } else if (marker != first_nonzero_cell_marker) {
                    has_distinct_magnetic_bodies = true;
                }
            }
        }
    }
    const bool pure_prism_markers_cover_magnetic_and_air =
        pure_prism_has_magnetic_markers && pure_prism_has_air_markers;
    const bool pure_prism_mtj_split_body_only =
        pure_prism_cell_family && has_distinct_magnetic_bodies &&
        !pure_prism_has_air_markers && plan.enable_demag == 0;
    const bool exact_plan_topology =
        plan.mesh.cell_types_len == ctx.mesh.cell_types.size() &&
        plan.mesh.periodic_node_pairs_len == 0u &&
        std::equal(
            ctx.mesh.cell_types.begin(), ctx.mesh.cell_types.end(),
            plan.mesh.cell_types);
    const std::string mfem_device =
        plan.mfem_device_string != nullptr ? plan.mfem_device_string : "";
    // Compose selects this exact MFEM/libCEED CUDA configuration. It is an
    // explicit CUDA realization, so apply the same scope restrictions as
    // the native "cuda" spelling. Do not admit arbitrary device strings.
    const bool explicit_cuda_device =
        mfem_device == "cuda" || mfem_device == "ceed-cuda:/gpu/cuda/shared";
    const bool explicit_cpu_or_cuda_device =
        mfem_device == "cpu" || explicit_cuda_device;
    const bool has_dmi =
        plan.has_interfacial_dmi != 0 || plan.has_bulk_dmi != 0 ||
        ctx.dmi.rotated_interfacial_enabled || plan.dind_field_len != 0u ||
        plan.dbulk_field_len != 0u;
    const bool dmi_supported = !has_dmi || explicit_cpu_or_cuda_device;
    // Mixed bodies use body-owned nodal P1 material fields. The field
    // importer performs definitive extent/value validation; this admission
    // predicate only distinguishes those fields from unsupported element-DG0
    // and unrelated interaction extensions.
    const auto valid_optional_nodal_field = [&](uint64_t length) {
        return length == 0u || length == static_cast<uint64_t>(ctx.mesh.n_nodes);
    };
    const bool body_owned_nodal_material_fields =
        valid_optional_nodal_field(plan.ms_field_len) &&
        valid_optional_nodal_field(plan.a_field_len) &&
        valid_optional_nodal_field(plan.alpha_field_len);
    const bool certified_dg0_allowed =
        (has_material_interface_facets || pure_prism_mtj_split_body_only) &&
        plan.enable_exchange != 0 &&
        (plan.ms_element_field_len == 0u ||
         !(explicit_cuda_device && plan.use_consistent_mass != 0));
    const bool elementwise_fields_ok =
        (plan.ms_element_field_len == 0u && plan.a_element_field_len == 0u) ||
        certified_dg0_allowed;
    const bool precession_disabled =
        plan.has_precession_enabled != 0 && plan.precession_enabled == 0;
    const bool certified_v3_thermal_allowed =
        (has_material_interface_facets || pure_prism_mtj_split_body_only) &&
        !precession_disabled &&
        plan.thermal_seed != 0u &&
        std::isfinite(plan.temperature) && plan.temperature > 0.0 &&
        !(explicit_cuda_device && plan.adaptive_config != nullptr);
    const bool thermal_ok =
        (plan.temperature == 0.0) || certified_v3_thermal_allowed;
    const bool no_other_extended_physics =
        body_owned_nodal_material_fields && elementwise_fields_ok &&
        plan.has_zhang_li_stt == 0 && plan.has_slonczewski_stt == 0 &&
        plan.has_oersted_cylinder == 0 && plan.oersted_field_len == 0u &&
        thermal_ok && plan.has_magnetoelastic == 0;
    const bool mtj_body_only_no_demag =
        pure_prism_cell_family &&
        (has_material_interface_facets || pure_prism_mtj_split_body_only) &&
        plan.enable_demag == 0;
    const bool demag_scope_ok =
        mtj_body_only_no_demag ||
        (plan.enable_demag != 0 &&
         (plan.demag_realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN ||
          plan.demag_realization == FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET));
    const bool common_scope = exact_plan_topology && explicit_cpu_or_cuda_device &&
        plan.fe_order == 1u && plan.precision == FULLMAG_FEM_PRECISION_DOUBLE &&
        plan.enable_exchange != 0 && demag_scope_ok &&
        dmi_supported && no_other_extended_physics;
    const bool qualified_mixed_p1 =
        exact_cell_families && exact_facet_families && markers_match_scope;
    // A conforming shared domain made entirely from prism6 cells does not
    // need the pyramid transition that forces the Poisson potential to P1.
    // Both explicit CPU and CUDA devices are qualified with P2 Poisson demag
    // and unified CSR DMI; dynamic fixed-step (and CPU) Brown thermal noise
    // with a resolved nonzero seed is admitted on certified v3 MTJ split
    // meshes, while v1/v2 mixed P1 and uncertified thermal/extended terms
    // remain fail-closed via common_scope.
    const bool pure_prism_markers_ok =
        pure_prism_markers_cover_magnetic_and_air ||
        (mtj_body_only_no_demag && pure_prism_has_magnetic_markers);
    const bool qualified_pure_prism_p2 =
        pure_prism_cell_family && pure_prism_facet_families &&
        pure_prism_markers_ok &&
        explicit_cpu_or_cuda_device;
    const bool qualified = common_scope &&
        (qualified_mixed_p1 || qualified_pure_prism_p2);
    if (!qualified) {
        if (pure_prism_cell_family) {
            std::string failed_predicates;
            const auto add_failed = [&failed_predicates](const char *predicate) {
                if (!failed_predicates.empty()) {
                    failed_predicates += ",";
                }
                failed_predicates += predicate;
            };
            if (!pure_prism_facet_families) add_failed("prism_tri3_quad4_facets");
            if (!pure_prism_markers_ok) {
                add_failed("prism_shared_domain_magnetic_air_markers");
            }
            if (!exact_plan_topology) add_failed("plan_topology_matches_import_no_periodic");
            if (!explicit_cpu_or_cuda_device) add_failed("explicit_cpu_or_cuda_device");
            if (plan.fe_order != 1u) add_failed("p1_magnetization_state");
            if (plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) add_failed("double_precision");
            if (plan.enable_exchange == 0) add_failed("exchange");
            if (!demag_scope_ok) {
                add_failed("poisson_robin_or_dirichlet");
            }
            if (!no_other_extended_physics) add_failed("unrelated_extended_physics_scope");
            error =
                "native FEM pure prism P2 scope rejected: required=explicit_cpu_or_gpu+double+"
                "P1_magnetization_state+prism6_shared_magnetic_air+tri3_quad4+no_periodic+"
                "exchange+poisson_robin_or_dirichlet+uniform_or_body_owned_nodal_P1_Ms_A_alpha+"
                "local_anisotropy_cpu_or_cuda+dmi_cpu_or_cuda; "
                "failed_predicates=[" + failed_predicates + "]; fallback=none";
            return false;
        }
        std::string failed_predicates;
        const auto add_failed = [&failed_predicates](const char *predicate) {
            if (!failed_predicates.empty()) {
                failed_predicates += ",";
            }
            failed_predicates += predicate;
        };
        if (!exact_cell_families) add_failed("mixed_cell_families");
        if (!exact_facet_families) add_failed("mixed_facet_families");
        if (!markers_match_scope) add_failed("magnetic_prism6_or_tet4_markers");
        if (!exact_plan_topology) add_failed("plan_topology_matches_import");
        if (!explicit_cpu_or_cuda_device) add_failed("explicit_cpu_or_cuda_device");
        if (plan.fe_order != 1u) add_failed("p1");
        if (plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) add_failed("double_precision");
        if (plan.enable_exchange == 0) add_failed("exchange");
        if (!demag_scope_ok) {
            add_failed("poisson_robin_or_dirichlet");
        }
        if (!no_other_extended_physics) add_failed("unrelated_extended_physics_scope");
        error =
            "native FEM mixed P1 scope rejected: required=explicit_cpu_or_gpu+double+P1+"
            "prism6_or_tet4_magnetic+pyramid5_tet4_air+tri3_quad4+exchange+"
            "poisson_robin_or_dirichlet+uniform_or_body_owned_nodal_P1_Ms_A_alpha+local_anisotropy_cpu_or_cuda+"
            "dmi_cpu_or_cuda; failed_predicates=[" + failed_predicates + "]; fallback=none";
        return false;
    }
    return true;
}

void initialize_magnetic_masks(Context &ctx)
{
    invalidate_thermal_brown_moments(ctx);
    ctx.mesh.magnetic_element_mask.assign(static_cast<size_t>(ctx.mesh.n_elements), 1u);
    if (!ctx.mesh.cell_markers.empty()) {
        for (size_t i = 0; i < ctx.mesh.cell_markers.size(); ++i) {
            const uint32_t mk = ctx.mesh.cell_markers[i];
            const bool is_nm_solid =
                !ctx.mesh.non_magnetic_solid_markers.empty() &&
                ctx.mesh.non_magnetic_solid_markers.count(mk) != 0u;
            ctx.mesh.magnetic_element_mask[i] =
                (mk != 0u && !is_nm_solid) ? 1u : 0u;
        }
    }

    ctx.mesh.magnetic_node_mask.assign(static_cast<size_t>(ctx.mesh.n_nodes), 0u);
    for (uint32_t e = 0; e < ctx.mesh.n_elements; ++e) {
        if (ctx.mesh.magnetic_element_mask[e] == 0u) {
            continue;
        }
        const uint32_t start = ctx.mesh.cell_offsets[static_cast<size_t>(e)];
        const uint32_t end = ctx.mesh.cell_offsets[static_cast<size_t>(e) + 1u];
        for (uint32_t cursor = start; cursor < end; ++cursor) {
            ctx.mesh.magnetic_node_mask[ctx.mesh.cell_nodes[cursor]] = 1u;
        }
    }
}

bool validate_magnetic_mesh_has_active_region(const Context &ctx, std::string &error)
{
    if (ctx.mesh.magnetic_element_mask.empty()) {
        error = "FEM mesh magnetic element mask is not initialized";
        return false;
    }
    const bool has_magnetic_element = std::any_of(
        ctx.mesh.magnetic_element_mask.begin(),
        ctx.mesh.magnetic_element_mask.end(),
        [](uint8_t value) { return value != 0u; });
    if (!has_magnetic_element) {
        error = "FEM mesh must contain at least one magnetic cell";
        return false;
    }
    return true;
}

bool validate_periodic_plan_compatibility(Context &ctx, std::string &error)
{
    if (ctx.mesh.periodic_node_pairs.empty()) {
        return true;
    }
    const bool has_magnetic_element = std::any_of(
        ctx.mesh.magnetic_element_mask.begin(),
        ctx.mesh.magnetic_element_mask.end(),
        [](uint8_t value) { return value != 0u; });
    if (!has_magnetic_element) {
        return true;
    }
    if (!ctx.exchange.enabled) {
        error = "native FEM periodic_node_pairs require enable_exchange=true";
        return false;
    }

#if !FULLMAG_HAS_MFEM_STACK
    const bool demag_pbc_supported = false;
#else
    const bool demag_pbc_supported = true;
#endif
    if ((!demag_pbc_supported && ctx.demag.enabled) ||
        ctx.magnetoelastic.enabled || ctx.oersted.has_cylinder ||
        ctx.oersted.has_explicit_field || ctx.oersted.has_scaled_basis_field ||
        ctx.thermal_brown.temperature > 0.0 ||
        ctx.stt.zhang_li_enabled || ctx.stt.slonczewski_enabled) {
        error =
            "native FEM time-domain periodic_node_pairs currently support only "
            "exchange, uniform Zeeman field, local anisotropy, DMI, and (MFEM stack) "
            "demag via algebraic P^T A P; magnetoelastic, thermal noise, "
            "Oersted and STT require dedicated periodic reduced operators";
        return false;
    }

    // PBC + demag requires a shared-domain mesh with an airbox region.
    // Without airbox elements (marker == 0), Robin/Dirichlet boundary
    // conditions would be applied on periodic seam faces of the magnetic
    // body itself, creating unphysical surface charges instead of smooth
    // periodic magnetostatic coupling.
    if (ctx.demag.enabled && !ctx.mesh.magnetic_element_mask.empty()) {
        const bool has_airbox_element = std::any_of(
            ctx.mesh.magnetic_element_mask.begin(),
            ctx.mesh.magnetic_element_mask.end(),
            [](uint8_t value) { return value == 0u; });
        if (!has_airbox_element) {
            error =
                "native FEM periodic demag requires a shared-domain mesh with "
                "airbox (non-magnetic) elements surrounding the magnetic body; "
                "PBC on a purely magnetic mesh without airbox leads to incorrect "
                "Robin/Dirichlet boundary conditions on the periodic seam";
            return false;
        }
    }

    if (!validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Ms_field, "Ms_field", error) ||
        !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.A_field, "A_field", error) ||
        !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.A_perp_field, "A_perp_field", error) ||
        !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.alpha_field, "alpha_field", error) ||
        !validate_periodic_scalar_field_classes(ctx, ctx.llb.tc_field, "tc_field", error)) {
        return false;
    }
    if (!ctx.material_fields.exchange_normal_x_field.empty() &&
        !ctx.mesh.periodic_reduced_node.empty()) {
        const auto &nx_field = ctx.material_fields.exchange_normal_x_field;
        const auto &ny_field = ctx.material_fields.exchange_normal_y_field;
        const auto &nz_field = ctx.material_fields.exchange_normal_z_field;
        const bool use_magnetic_mask =
            !ctx.mesh.magnetic_node_mask.empty() &&
            ctx.mesh.magnetic_node_mask.size() == static_cast<size_t>(ctx.mesh.n_nodes);
        for (uint32_t node = 0; node < ctx.mesh.n_nodes; ++node) {
            const uint32_t reduced = ctx.mesh.periodic_reduced_node[static_cast<size_t>(node)];
            const uint32_t rep =
                ctx.mesh.periodic_representative_nodes[static_cast<size_t>(reduced)];
            if (use_magnetic_mask &&
                ctx.mesh.magnetic_node_mask[static_cast<size_t>(node)] == 0u &&
                ctx.mesh.magnetic_node_mask[static_cast<size_t>(rep)] == 0u) {
                continue;
            }
            const double vx = nx_field[static_cast<size_t>(node)];
            const double vy = ny_field[static_cast<size_t>(node)];
            const double vz = nz_field[static_cast<size_t>(node)];
            const double rx = nx_field[static_cast<size_t>(rep)];
            const double ry = ny_field[static_cast<size_t>(rep)];
            const double rz = nz_field[static_cast<size_t>(rep)];
            const double dx = vx - rx;
            const double dy = vy - ry;
            const double dz = vz - rz;
            const double diff = std::sqrt(dx * dx + dy * dy + dz * dz);
            if (!std::isfinite(diff) || diff > 1.0e-6) {
                error =
                    "native FEM periodic_node_pairs require per-node vector field "
                    "'exchange_normal_{x,y,z}_field' to be equal within each periodic node class";
                return false;
            }
        }
    }
    if (ctx.anisotropy.uniaxial_enabled || ctx.anisotropy.cubic_enabled) {
        if (!validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Ku_field, "Ku_field", error) ||
            !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Ku2_field, "Ku2_field", error) ||
            !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Kc1_field, "Kc1_field", error) ||
            !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Kc2_field, "Kc2_field", error) ||
            !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Kc3_field, "Kc3_field", error)) {
            return false;
        }
    }
    if (ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled ||
        ctx.dmi.bulk_enabled) {
        if (!validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Dind_field, "Dind_field", error) ||
            !validate_periodic_scalar_field_classes(ctx, ctx.material_fields.Dbulk_field, "Dbulk_field", error)) {
            return false;
        }
    }
    return true;
}

bool build_static_periodic_reduction(Context &ctx, std::string &error) {
    ctx.mesh.periodic_reduced_node.clear();
    ctx.mesh.periodic_representative_nodes.clear();
    ctx.mesh.periodic_reduced_node_count = 0;
    ctx.mesh.periodic_map_revision = 0;
    if (ctx.mesh.periodic_node_pairs.empty()) {
        return true;
    }

    std::vector<uint32_t> parent(static_cast<size_t>(ctx.mesh.n_nodes), 0u);
    for (uint32_t i = 0; i < ctx.mesh.n_nodes; ++i) {
        parent[static_cast<size_t>(i)] = i;
    }

    auto find_root = [&](uint32_t node) {
        uint32_t root = node;
        while (parent[static_cast<size_t>(root)] != root) {
            root = parent[static_cast<size_t>(root)];
        }
        while (parent[static_cast<size_t>(node)] != node) {
            const uint32_t next = parent[static_cast<size_t>(node)];
            parent[static_cast<size_t>(node)] = root;
            node = next;
        }
        return root;
    };

    auto unite = [&](uint32_t a, uint32_t b) {
        const uint32_t root_a = find_root(a);
        const uint32_t root_b = find_root(b);
        if (root_a == root_b) {
            return;
        }
        const uint32_t representative = std::min(root_a, root_b);
        const uint32_t dependent = std::max(root_a, root_b);
        parent[static_cast<size_t>(dependent)] = representative;
    };

    const size_t n_pairs = ctx.mesh.periodic_node_pairs.size() / 2u;
    for (size_t pair_index = 0; pair_index < n_pairs; ++pair_index) {
        const uint32_t node_a = ctx.mesh.periodic_node_pairs[pair_index * 2u];
        const uint32_t node_b = ctx.mesh.periodic_node_pairs[pair_index * 2u + 1u];
        if (node_a >= ctx.mesh.n_nodes || node_b >= ctx.mesh.n_nodes) {
            error = "FEM mesh periodic_node_pairs references node outside mesh";
            return false;
        }
        if (node_a == node_b) {
            error = "FEM mesh periodic_node_pairs contains a self-pair";
            return false;
        }
        unite(node_a, node_b);
    }

    const uint32_t unset_reduced = static_cast<uint32_t>(-1);
    std::vector<uint32_t> root_to_reduced(static_cast<size_t>(ctx.mesh.n_nodes), unset_reduced);
    ctx.mesh.periodic_reduced_node.assign(static_cast<size_t>(ctx.mesh.n_nodes), 0u);
    for (uint32_t node = 0; node < ctx.mesh.n_nodes; ++node) {
        const uint32_t root = find_root(node);
        uint32_t reduced = root_to_reduced[static_cast<size_t>(root)];
        if (reduced == unset_reduced) {
            reduced = static_cast<uint32_t>(ctx.mesh.periodic_representative_nodes.size());
            root_to_reduced[static_cast<size_t>(root)] = reduced;
            ctx.mesh.periodic_representative_nodes.push_back(root);
        }
        ctx.mesh.periodic_reduced_node[static_cast<size_t>(node)] = reduced;
    }
    ctx.mesh.periodic_reduced_node_count =
        static_cast<uint32_t>(ctx.mesh.periodic_representative_nodes.size());
    ctx.mesh.periodic_map_revision = periodic_map_revision(
        ctx.mesh.n_nodes,
        ctx.mesh.periodic_reduced_node,
        ctx.mesh.periodic_representative_nodes);
    return true;
}

bool build_static_scalar_potential_tie_reduction(Context &ctx, std::string &error) {
    ctx.mesh.scalar_potential_tie_reduced_node.clear();
    ctx.mesh.scalar_potential_tie_representative_nodes.clear();
    ctx.mesh.scalar_potential_tie_reduced_node_count = 0;
    ctx.mesh.scalar_potential_tie_revision = 0;
    if (ctx.mesh.scalar_potential_tie_pairs.empty()) {
        return true;
    }
    if (ctx.mesh.scalar_potential_tie_pairs.size() % 2u != 0u) {
        error = "FEM scalar_potential_tie_pairs length must be even";
        return false;
    }
    if (!ctx.mesh.periodic_node_pairs.empty()) {
        error = "scalar_potential_tie_pairs cannot be combined with periodic_node_pairs in M2.2d-2";
        return false;
    }

    std::vector<uint32_t> parent(static_cast<size_t>(ctx.mesh.n_nodes), 0u);
    for (uint32_t i = 0; i < ctx.mesh.n_nodes; ++i) {
        parent[static_cast<size_t>(i)] = i;
    }

    auto find_root = [&](uint32_t node) {
        uint32_t root = node;
        while (parent[static_cast<size_t>(root)] != root) {
            root = parent[static_cast<size_t>(root)];
        }
        while (parent[static_cast<size_t>(node)] != node) {
            const uint32_t next = parent[static_cast<size_t>(node)];
            parent[static_cast<size_t>(node)] = root;
            node = next;
        }
        return root;
    };

    auto unite = [&](uint32_t a, uint32_t b) {
        const uint32_t root_a = find_root(a);
        const uint32_t root_b = find_root(b);
        if (root_a == root_b) {
            return;
        }
        const uint32_t representative = std::min(root_a, root_b);
        const uint32_t dependent = std::max(root_a, root_b);
        parent[static_cast<size_t>(dependent)] = representative;
    };

    const size_t n_pairs = ctx.mesh.scalar_potential_tie_pairs.size() / 2u;
    for (size_t pair_index = 0; pair_index < n_pairs; ++pair_index) {
        const uint32_t node_a = ctx.mesh.scalar_potential_tie_pairs[pair_index * 2u];
        const uint32_t node_b = ctx.mesh.scalar_potential_tie_pairs[pair_index * 2u + 1u];
        if (node_a >= ctx.mesh.n_nodes || node_b >= ctx.mesh.n_nodes || node_a == node_b) {
            error = "FEM scalar_potential_tie_pairs references invalid or self-paired node";
            return false;
        }
        const double dx =
            ctx.mesh.nodes_xyz[3u * node_a + 0u] - ctx.mesh.nodes_xyz[3u * node_b + 0u];
        const double dy =
            ctx.mesh.nodes_xyz[3u * node_a + 1u] - ctx.mesh.nodes_xyz[3u * node_b + 1u];
        const double dz =
            ctx.mesh.nodes_xyz[3u * node_a + 2u] - ctx.mesh.nodes_xyz[3u * node_b + 2u];
        if (!std::isfinite(dx) || !std::isfinite(dy) || !std::isfinite(dz) ||
            std::sqrt(dx * dx + dy * dy + dz * dz) > 1.0e-12) {
            error = "FEM scalar_potential_tie_pairs nodes are not coincident";
            return false;
        }
        unite(node_a, node_b);
    }

    const uint32_t unset_reduced = static_cast<uint32_t>(-1);
    std::vector<uint32_t> root_to_reduced(static_cast<size_t>(ctx.mesh.n_nodes), unset_reduced);
    ctx.mesh.scalar_potential_tie_reduced_node.assign(static_cast<size_t>(ctx.mesh.n_nodes), 0u);
    for (uint32_t node = 0; node < ctx.mesh.n_nodes; ++node) {
        const uint32_t root = find_root(node);
        uint32_t reduced = root_to_reduced[static_cast<size_t>(root)];
        if (reduced == unset_reduced) {
            reduced = static_cast<uint32_t>(ctx.mesh.scalar_potential_tie_representative_nodes.size());
            root_to_reduced[static_cast<size_t>(root)] = reduced;
            ctx.mesh.scalar_potential_tie_representative_nodes.push_back(root);
        }
        ctx.mesh.scalar_potential_tie_reduced_node[static_cast<size_t>(node)] = reduced;
    }
    ctx.mesh.scalar_potential_tie_reduced_node_count =
        static_cast<uint32_t>(ctx.mesh.scalar_potential_tie_representative_nodes.size());
    ctx.mesh.scalar_potential_tie_revision = periodic_map_revision(
        ctx.mesh.n_nodes,
        ctx.mesh.scalar_potential_tie_reduced_node,
        ctx.mesh.scalar_potential_tie_representative_nodes);
    return true;
}

bool validate_periodic_scalar_field_classes(
    const Context &ctx,
    const std::vector<double> &field,
    const char *field_name,
    std::string &error)
{
    if (field.empty() || ctx.mesh.periodic_reduced_node.empty()) {
        return true;
    }
    const bool use_magnetic_mask =
        !ctx.mesh.magnetic_node_mask.empty() &&
        ctx.mesh.magnetic_node_mask.size() == static_cast<size_t>(ctx.mesh.n_nodes);
    double field_max_abs = 0.0;
    for (uint32_t node = 0; node < ctx.mesh.n_nodes; ++node) {
        if (use_magnetic_mask && ctx.mesh.magnetic_node_mask[static_cast<size_t>(node)] == 0u) {
            continue;
        }
        const double v = field[static_cast<size_t>(node)];
        if (std::isfinite(v)) {
            field_max_abs = std::max(field_max_abs, std::abs(v));
        }
    }
    for (uint32_t node = 0; node < ctx.mesh.n_nodes; ++node) {
        const uint32_t reduced = ctx.mesh.periodic_reduced_node[static_cast<size_t>(node)];
        const uint32_t representative =
            ctx.mesh.periodic_representative_nodes[static_cast<size_t>(reduced)];
        if (use_magnetic_mask &&
            ctx.mesh.magnetic_node_mask[static_cast<size_t>(node)] == 0u &&
            ctx.mesh.magnetic_node_mask[static_cast<size_t>(representative)] == 0u) {
            continue;
        }
        const double value = field[static_cast<size_t>(node)];
        const double expected = field[static_cast<size_t>(representative)];
        // Material values have different SI units (e.g. A_ex ~ 1e-12 J/m vs Ms ~ 1e5 A/m).
        // Scaling by field_max_abs across magnetic nodes stays unit-invariant while
        // avoiding false rejections at zero crossings or Gmsh OCC periodic seam jitter.
        const double scale = std::max(
            field_max_abs,
            std::max(std::abs(value), std::abs(expected)));
        const double tolerance = 1.0e-6 * scale;
        if (!std::isfinite(value) || !std::isfinite(expected) ||
            std::abs(value - expected) > tolerance) {
            error = std::string("native FEM periodic_node_pairs require per-node field '") +
                    field_name + "' to be equal within each periodic node class";
            return false;
        }
    }
    return true;
}

bool compute_node_volumes(Context &ctx, std::string *failure) {
    if (std::any_of(
            ctx.mesh.cell_types.begin(),
            ctx.mesh.cell_types.end(),
            [](uint32_t type) { return type != FULLMAG_FEM_CELL_TET4; })) {
        // Geometry/arity sharing is only the legacy tetrahedral compatibility
        // rule. Mixed P1 waits for the generic MFEM magnetic mass row sums,
        // which synchronize this view after operator assembly.
        ctx.mesh.node_volumes.clear();
        return true;
    }
    const size_t n = static_cast<size_t>(ctx.mesh.n_nodes);
    ctx.mesh.node_volumes.assign(n, 0.0);

    for (uint32_t elem = 0; elem < ctx.mesh.n_elements; ++elem) {
        if (!ctx.mesh.magnetic_element_mask.empty() &&
            ctx.mesh.magnetic_element_mask[static_cast<size_t>(elem)] == 0u) {
            continue;
        }
        const uint32_t start = ctx.mesh.cell_offsets[static_cast<size_t>(elem)];
        const uint32_t end = ctx.mesh.cell_offsets[static_cast<size_t>(elem) + 1u];
        if (!ctx.mesh.geometry_edges.empty()) {
            // Startup P1 weights are needed before MFEM publishes its row sums.
            std::array<double, 16> mass;
            std::string error;
            if (!quadratic_tet_p1_mass(ctx.mesh, elem, mass, error)) {
                ctx.mesh.node_volumes.clear();
                if (failure) *failure = "P1 startup mass at element " + std::to_string(elem) + ": " + error;
                return false;
            }
            for (int i = 0; i < 4; ++i) {
                double &w = ctx.mesh.node_volumes[ctx.mesh.cell_nodes[start+i]];
                for (int j = 0; j < 4; ++j) w += mass[4*i+j];
            }
            continue;
        }
        std::vector<std::array<double, 3>> coordinates;
        coordinates.reserve(end - start);
        for (uint32_t cursor = start; cursor < end; ++cursor) {
            const uint32_t node = ctx.mesh.cell_nodes[cursor];
            const size_t coordinate = 3u * static_cast<size_t>(node);
            coordinates.push_back({ctx.mesh.nodes_xyz[coordinate], ctx.mesh.nodes_xyz[coordinate+1u], ctx.mesh.nodes_xyz[coordinate+2u]});
        }
        const double nodal_share = cell_measure(ctx.mesh.cell_types[elem], coordinates) /
            static_cast<double>(end - start);
        for (uint32_t cursor = start; cursor < end; ++cursor) {
            ctx.mesh.node_volumes[ctx.mesh.cell_nodes[cursor]] += nodal_share;
        }
    }
    return true;
}

} // namespace fullmag::fem
