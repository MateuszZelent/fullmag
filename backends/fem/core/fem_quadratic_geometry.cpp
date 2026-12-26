/* Quadratic Lagrange geometry on a canonical Tet4 vertex graph.
 * The Bernstein bound is the one in docs/physics/0100, eq-tet10-bernstein.
 * It checks the entire reference tetrahedron independently of quadrature.
 */
#include "core/fem_mesh.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <set>
#include <utility>

namespace fullmag::fem {
namespace {

using Point = std::array<double, 3>;
using Edge = std::pair<uint32_t, uint32_t>;
constexpr double kRoundoff = 128.0 * std::numeric_limits<double>::epsilon();

Edge edge_at(const FemMeshRuntimeState &mesh, std::size_t i)
{
    return {mesh.geometry_edges[2*i], mesh.geometry_edges[2*i + 1]};
}

double triple(const Point &a, const Point &b, const Point &c)
{
    return (a[1]*b[2] - a[2]*b[1])*c[0] +
           (a[2]*b[0] - a[0]*b[2])*c[1] +
           (a[0]*b[1] - a[1]*b[0])*c[2];
}

double norm(const Point &a)
{
    return std::sqrt(a[0]*a[0] + a[1]*a[1] + a[2]*a[2]);
}

bool certify_cell(const FemMeshRuntimeState &mesh, const uint32_t *vertices,
                  std::vector<uint8_t> *used, std::string &error,
                  std::array<double, 16> *p1_mass = nullptr,
                  std::array<double, 20> *determinant = nullptr)
{
    // Subtract the first vertex before computing second differences. Keep
    // SI scaling identical in both the affine determinant and its bound.
    const auto *origin = mesh.nodes_xyz.data() + 3ull * vertices[0];
    Point x[4]{};
    for (int i = 1; i < 4; ++i) {
        const auto *point = mesh.nodes_xyz.data() + 3ull * vertices[i];
        for (int d = 0; d < 3; ++d) x[i][d] = point[d] - origin[d];
    }
    const double reference = triple(x[1], x[2], x[3]);
    const double scale = norm(x[1])*norm(x[2])*norm(x[3]);
    if (!std::isfinite(reference) || !std::isfinite(scale) ||
        reference < std::numeric_limits<double>::min() || reference <= kRoundoff*scale) {
        error = "requires a positive nonsingular affine orientation";
        return false;
    }
    Point offset[4][4]{};
    for (int i = 0; i < 4; ++i) {
        for (int j = i + 1; j < 4; ++j) {
            const auto index = geometry_edge_index(mesh, vertices[i], vertices[j]);
            if (index >= mesh.geometry_edges.size()/2 || index >= mesh.geometry_points_m.size()/3) {
                error = "missing geometry edge (" + std::to_string(vertices[i]) +
                        ", " + std::to_string(vertices[j]) + ")";
                return false;
            }
            if (used) (*used)[index] = 1;
            const auto *point = mesh.geometry_points_m.data() + 3*index;
            for (int d = 0; d < 3; ++d) {
                offset[i][j][d] = 4*(point[d] - origin[d]) - 2*(x[i][d] + x[j][d]);
            }
            offset[j][i] = offset[i][j];
        }
    }
    Point jac[4][3]{};
    double row_norm[3]{};
    for (int k = 0; k < 4; ++k) {
        for (int row = 0; row < 3; ++row) {
            for (int d = 0; d < 3; ++d) {
                jac[k][row][d] = x[row+1][d] + offset[k][row+1][d] - offset[k][0][d];
            }
            row_norm[row] = std::max(row_norm[row], norm(jac[k][row]));
        }
    }
    const double margin = kRoundoff * (row_norm[0]*row_norm[1]*row_norm[2] / reference);
    // Each sorted triple represents one of 20 cubic Bernstein coefficients.
    // Its distinct permutations supply the corresponding ordered row triples.
    double sum = 0.;
    std::size_t next = 0;
    for (int i = 0; i < 4; ++i) {
        for (int j = i; j < 4; ++j) {
            for (int k = j; k < 4; ++k) {
                std::array<int, 3> p{i,j,k};
                double value = 0.;
                int count = 0;
                do {
                    value += triple(jac[p[0]][0], jac[p[1]][1], jac[p[2]][2]);
                    ++count;
                } while (std::next_permutation(p.begin(), p.end()));
                const double coefficient = value / count;
                const double ratio = coefficient / reference;
                if (!std::isfinite(ratio) || !(ratio > margin)) {
                    error = i == k && ratio < 0.
                        ? "negative Jacobian at a vertex"
                        : "Bernstein bound cannot certify a positive Jacobian over the whole cell";
                    return false;
                }
                sum += coefficient;
                if (determinant) (*determinant)[next++] = coefficient;
                if (p1_mass) {
                    // Multiply each cubic Bernstein basis by lambda_a lambda_b
                    // and integrate on the unit tetrahedron (note 0100).
                    int alpha[4]{};
                    ++alpha[i];
                    ++alpha[j];
                    ++alpha[k];
                    const double unit = coefficient / (120. * 7. * 8.);
                    for (int a = 0; a < 4; ++a) {
                        for (int b = 0; b < 4; ++b) {
                            (*p1_mass)[4*a+b] += unit *
                                ((alpha[a]+1) * (alpha[b]+1+(a == b)));
                        }
                    }
                }
            }
        }
    }
    if (!std::isfinite(sum) || !(sum/120. > 0.)) {
        error = "mapped volume is outside the positive finite FP64 range";
        return false;
    }
    return true;
}

} // namespace

std::size_t geometry_edge_index(const FemMeshRuntimeState &mesh, uint32_t a, uint32_t b)
{
    const Edge key{std::min(a,b), std::max(a,b)};
    const std::size_t count = mesh.geometry_edges.size() / 2;
    std::size_t first = 0, last = count;
    while (first < last) {
        const auto mid = first + (last - first) / 2;
        if (edge_at(mesh, mid) < key) first = mid + 1;
        else last = mid;
    }
    return first < count && edge_at(mesh, first) == key ? first : count;
}

bool quadratic_tet_p1_mass(const FemMeshRuntimeState &mesh, std::size_t element,
                           std::array<double, 16> &mass, std::string &error,
                           std::array<double, 20> *determinant)
{
    if (element >= mesh.cell_types.size() || mesh.cell_types[element] != FULLMAG_FEM_CELL_TET4 ||
        element+1 >= mesh.cell_offsets.size() || mesh.cell_offsets[element+1] > mesh.cell_nodes.size() ||
        mesh.cell_offsets[element+1] - mesh.cell_offsets[element] != 4u) {
        error = "Curved P1 mass requires a validated Tet4 cell";
        return false;
    }
    const auto *v = mesh.cell_nodes.data() + mesh.cell_offsets[element];
    for (int i = 0; i < 4; ++i) {
        if (v[i] >= mesh.nodes_xyz.size()/3) {
            error = "Curved P1 mass has an invalid vertex";
            return false;
        }
    }
    mass.fill(0.);
    if (!certify_cell(mesh, v, nullptr, error, &mass, determinant)) return false;
    for (double entry : mass) {
        if (!std::isfinite(entry) || !(entry > 0.)) {
            error = "Curved P1 mass is outside the positive finite FP64 range";
            return false;
        }
    }
    return true;
}

bool validate_quadratic_geometry(const FemMeshRuntimeState &mesh, std::string &error)
{
    if (mesh.geometry_edges.empty() && mesh.geometry_points_m.empty()) return true;
    const auto count = mesh.geometry_edges.size() / 2;
    if (count == 0 || count + mesh.n_nodes > std::numeric_limits<int>::max() / 3u ||
        mesh.geometry_edges.size() != 2*count || mesh.geometry_points_m.size() != 3*count) {
        error = "FEM quadratic geometry has inconsistent edge and point extents";
        return false;
    }
    if (std::any_of(mesh.cell_types.begin(), mesh.cell_types.end(),
                    [](uint32_t t) { return t != FULLMAG_FEM_CELL_TET4; }) ||
        std::any_of(mesh.facet_types.begin(), mesh.facet_types.end(),
                    [](uint32_t t) { return t != FULLMAG_FEM_FACET_TRI3; })) {
        error = "FEM quadratic geometry requires Tet4 cells and Tri3 facets";
        return false;
    }
    if (!mesh.periodic_node_pairs.empty() || !mesh.periodic_boundary_pair_markers.empty() ||
        std::find(mesh.facet_roles.begin(), mesh.facet_roles.end(),
                  FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM) != mesh.facet_roles.end()) {
        error = "FEM quadratic geometry does not support periodic topology";
        return false;
    }
    for (std::size_t i = 0; i < count; ++i) {
        const auto edge = edge_at(mesh, i);
        if (edge.first >= edge.second || edge.second >= mesh.n_nodes ||
            (i > 0 && !(edge_at(mesh, i-1) < edge))) {
            error = "FEM quadratic geometry requires sorted unique endpoint pairs a < b at edge " +
                    std::to_string(i);
            return false;
        }
    }
    for (double coordinate : mesh.geometry_points_m) {
        if (!std::isfinite(coordinate)) {
            error = "FEM quadratic geometry requires finite Lagrange positions in metres";
            return false;
        }
    }
    // Three existing edges do not imply that a marked triangle is a cell
    // face. Track only marked faces here. The MFEM builder checks ownership.
    const auto face = [](uint32_t a, uint32_t b, uint32_t c) {
        std::array<uint32_t, 3> key{a, b, c};
        std::sort(key.begin(), key.end());
        return key;
    };
    std::set<std::array<uint32_t, 3>> missing;
    for (std::size_t f = 0; f < mesh.n_boundary_faces; ++f) {
        const auto *v = mesh.facet_nodes.data() + mesh.facet_offsets[f];
        if (!missing.insert(face(v[0], v[1], v[2])).second) {
            error = "FEM quadratic geometry has a duplicate marked Tri3 facet";
            return false;
        }
    }

    // Keep storage bounded even for millions of edges. No per-cell allocation.
    std::vector<uint8_t> used(count, 0);
    for (std::size_t e = 0; e < mesh.n_elements; ++e) {
        const auto *v = mesh.cell_nodes.data() + mesh.cell_offsets[e];
        if (!missing.empty()) {
            missing.erase(face(v[0], v[1], v[2]));
            missing.erase(face(v[0], v[1], v[3]));
            missing.erase(face(v[0], v[2], v[3]));
            missing.erase(face(v[1], v[2], v[3]));
        }
        if (!certify_cell(mesh, v, &used, error)) {
            error = "FEM quadratic geometry at cell " + std::to_string(e) + ": " + error;
            return false;
        }
    }
    if (!missing.empty()) {
        error = "FEM quadratic geometry marked Tri3 facet is not a Tet4 face";
        return false;
    }
    if (std::find(used.begin(), used.end(), 0) != used.end()) {
        error = "FEM quadratic geometry has an edge outside the Tet4 topology";
        return false;
    }
    return true;
}

} // namespace fullmag::fem
