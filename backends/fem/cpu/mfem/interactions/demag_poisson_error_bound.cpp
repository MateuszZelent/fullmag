/*
 * Poisson algebraic error bound source contract.
 *
 * This source owns the diagonal lower bound of the airbox operator and the
 * weighted residual norm of one solve. It does not solve Poisson, assemble
 * operators, recover fields, or decide whether a relaxation step is accepted.
 */

#include "cpu/mfem/interactions/demag_poisson_error_bound.hpp"
#include "cpu/mfem/interactions/curved_poisson.hpp"

#include "context.hpp"

#include <cstdint>
#include <utility>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
namespace {

// Every exterior face must carry the selected open-boundary condition.
// A seam, a crack or an unmarked face would invalidate the surface estimate.
bool exterior_faces_carry_attribute(mfem::Mesh &mesh, int attribute,
                                    const FemMeshRuntimeState *source = nullptr)
{
    std::vector<bool> marked(static_cast<std::size_t>(mesh.GetNumFaces()), false);
    for (int element = 0; element < mesh.GetNBE(); ++element) {
        if (mesh.GetBdrAttribute(element) == attribute) {
            const int face = mesh.GetBdrElementFaceIndex(element);
            if (source) {
                if (face < 0 || face >= mesh.GetNumFaces() || mesh.FaceIsInterior(face) ||
                    marked[static_cast<std::size_t>(face)]) return false;
                int left = -1, right = -1;
                mesh.GetFaceElements(face, &left, &right);
                if (left < 0 || right >= 0 ||
                    static_cast<size_t>(left) >= source->cell_markers.size() ||
                    source->cell_markers[static_cast<size_t>(left)] != 0u) return false;
            }
            marked[static_cast<std::size_t>(face)] = true;
        }
    }
    for (int face = 0; face < mesh.GetNumFaces(); ++face) {
        if (!mesh.FaceIsInterior(face) && !marked[static_cast<std::size_t>(face)]) {
            return false;
        }
    }
    return true;
}

// Tetrahedral P2 maps lie in the convex hull of their Bernstein controls.
// Use the actual map at the ten reference nodes. The mesh vertex array can
// be stale after an MFEM coordinate GridFunction has been transformed.
bool extend_curved_radius(mfem::ElementTransformation &map,
                          const mfem::Vector &lower, const mfem::Vector &upper,
                          double &radius_squared)
{
    if (map.Order() != 2) return false;
    mfem::Vector x(3);
    std::array<std::array<double, 3>, 4> vertices{};
    for (int i = 0; i < 4; ++i) {
        for (int j = i; j >= 0; --j) {
            mfem::IntegrationPoint ref;
            ref.Set3(.5 * ((i == 1) + (j == 1)), .5 * ((i == 2) + (j == 2)),
                     .5 * ((i == 3) + (j == 3)));
            map.Transform(ref, x);
            double distance = 0.;
            for (int axis = 0; axis < 3; ++axis) {
                const double centered = x[axis] - .5 * (lower[axis] + upper[axis]);
                if (i == j) vertices[i][axis] = centered;
                const double control = i == j ? centered :
                    2. * centered - .5 * (vertices[i][axis] + vertices[j][axis]);
                distance += control * control;
            }
            if (!std::isfinite(distance)) return false;
            radius_squared = std::max(radius_squared, distance);
        }
    }
    return true;
}

// The mapped mass integrand det(J) u^2 has degree <= 7. Lower-bound
// that exact positive quadrature by the minimum determinant times the
// reference mass. Mean volume would overestimate this floor on Tet10.
double curved_mass_volume_floor(mfem::ElementTransformation &map)
{
    const auto &rule = curved_tet_rule<5>();
    const double reserve = relaxation::reduction_roundoff_bound(128u);
    double minimum = std::numeric_limits<double>::infinity();
    for (int q = 0; q < rule.GetNPoints(); ++q) {
        map.SetIntPoint(&rule.IntPoint(q));
        const auto &jacobian = map.Jacobian();
        double scale = 0.;
        for (int j = 0; j < 3; ++j) {
            for (int i = 0; i < 3; ++i) scale += jacobian(i,j) * jacobian(i,j);
        }
        const double determinant = jacobian.Det() - reserve * scale * std::sqrt(scale);
        if (!std::isfinite(determinant) || !(determinant > 0.)) return 0.;
        minimum = std::min(minimum, determinant);
    }
    return minimum / 6.;
}

} // namespace
#endif

bool mapped_airbox_boundary_is_complete(const Context &ctx)
{
#if FULLMAG_HAS_MFEM_STACK
    auto *mesh = static_cast<mfem::Mesh *>(ctx.mfem_context.mesh);
    const auto &poisson = ctx.poisson_demag;
    if (!mesh || !poisson_curved(*mesh) || poisson.potential_order != 2 ||
        poisson.potential_true_dof_count !=
            static_cast<uint64_t>(ctx.mesh.n_nodes) + ctx.mesh.geometry_edges.size() / 2u ||
        poisson.boundary_marker <= 0 ||
        static_cast<uint64_t>(poisson.boundary_marker) > std::numeric_limits<uint32_t>::max()) {
        return false;
    }
    const int attribute = ctx.mfem_context.marker_maps.boundary.attribute(
        static_cast<uint32_t>(poisson.boundary_marker));
    return attribute > 0 && exterior_faces_carry_attribute(*mesh, attribute, &ctx.mesh);
#else
    (void)ctx;
    return false;
#endif
}

void build_demag_poisson_error_weights(Context &ctx)
{
#if FULLMAG_HAS_MFEM_STACK
    auto &poisson = ctx.poisson_demag;
    poisson.error_inverse_diagonal.clear();
    poisson.last_residual_dual_norm = std::numeric_limits<double>::quiet_NaN();

    auto *mesh = static_cast<mfem::Mesh *>(ctx.mfem_context.mesh);
    auto *fes = static_cast<mfem::FiniteElementSpace *>(poisson.potential_fes);
    auto *matrix = static_cast<mfem::SparseMatrix *>(poisson.poisson_bc_op);
    const bool dirichlet = ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    const bool robin = ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    const double mass_floor = tetrahedral_mass_floor(poisson.potential_order);
    if (mesh == nullptr || fes == nullptr || matrix == nullptr || !matrix->Finalized() ||
        (!dirichlet && !robin) || !(mass_floor > 0.0) ||
        poisson.periodic_reduced_ready || poisson.tie_reduced_ready ||
        !ctx.mesh.periodic_node_pairs.empty() ||
        !ctx.mesh.periodic_boundary_marker_set.empty() ||
        // The local-dipole coefficient varies along the boundary.
        (robin && (poisson.robin_beta_mode == 4 || !poisson.ess_tdof_list.empty())) ||
        poisson.boundary_marker <= 0 ||
        static_cast<std::uint64_t>(poisson.boundary_marker) >
            std::numeric_limits<std::uint32_t>::max() ||
        mesh->Dimension() != 3 || mesh->SpaceDimension() != 3 ||
        (mesh->GetNodes() != nullptr && !poisson_curved(*mesh)) || mesh->Nonconforming() ||
        fes->GetNDofs() != fes->GetTrueVSize() || matrix->Height() != fes->GetNDofs()) {
        return;
    }
    for (int element = 0; element < mesh->GetNE(); ++element) {
        if (mesh->GetElementBaseGeometry(element) != mfem::Geometry::TETRAHEDRON) {
            return;
        }
    }
    const int attribute = ctx.mfem_context.marker_maps.boundary.attribute(
        static_cast<std::uint32_t>(poisson.boundary_marker));
    if (attribute <= 0 || !exterior_faces_carry_attribute(*mesh, attribute)) {
        return;
    }

    mfem::Vector lower, upper;
    mesh->GetBoundingBox(lower, upper);
    double radius_squared = 0.0;
    const bool curved = poisson_curved(*mesh);
    if (curved) {
        for (int element = 0; element < mesh->GetNE(); ++element) {
            if (!extend_curved_radius(*mesh->GetElementTransformation(element),
                                      lower, upper, radius_squared)) return;
        }
    }
    for (int vertex = 0; !curved && vertex < mesh->GetNV(); ++vertex) {
        const double *x = mesh->GetVertex(vertex);
        double distance = 0.0;
        for (int axis = 0; axis < 3; ++axis) {
            const double offset = x[axis] - 0.5 * (lower(axis) + upper(axis));
            distance += offset * offset;
        }
        radius_squared = std::max(radius_squared, distance);
    }
    const double radius = std::sqrt(radius_squared) *
        (1.0 + relaxation::reduction_roundoff_bound(curved ? 128u : 16u));
    const double coercivity = poisson_airbox_coercivity(
        radius, dirichlet ? std::numeric_limits<double>::infinity()
                          : poisson.robin_effective_beta);
    if (!(coercivity > 0.0)) {
        return;
    }

    const int size = matrix->Height();
    std::vector<double> diagonal(static_cast<std::size_t>(size), 0.0);
    mfem::Array<int> dofs;
    for (int element = 0; element < mesh->GetNE(); ++element) {
        const double volume = curved
            ? curved_mass_volume_floor(*mesh->GetElementTransformation(element))
            : mesh->GetElementVolume(element);
        if (!std::isfinite(volume) || !(volume > 0.0)) {
            return;
        }
        fes->GetElementDofs(element, dofs);
        for (int local = 0; local < dofs.Size(); ++local) {
            const int dof = dofs[local] >= 0 ? dofs[local] : -1 - dofs[local];
            diagonal[static_cast<std::size_t>(dof)] += coercivity * mass_floor * volume;
        }
    }
    const int *offsets = matrix->HostReadI();
    const double *values = matrix->HostReadData();
    // An eliminated identity row has no volume-quadrature error. Subtracting
    // a dimensionless roundoff allowance from its SI mass floor can invalidate
    // the whole nanometre-scale certificate. Check exact zeros below instead.
    std::vector<bool> eliminated;
    if (curved && !poisson.ess_tdof_list.empty()) {
        eliminated.resize(diagonal.size(), false);
        for (const int essential : poisson.ess_tdof_list) {
            if (essential < 0 || essential >= size) return;
            eliminated[static_cast<std::size_t>(essential)] = true;
        }
    }
    for (int row = 0; row < size; ++row) {
        if (!eliminated.empty() && eliminated[static_cast<std::size_t>(row)]) continue;
        // Reserve the rounding of the assembled coefficients in this row.
        double magnitude = 0.0;
        for (int p = offsets[row]; p < offsets[row + 1]; ++p) {
            magnitude += std::abs(values[p]);
        }
        double &entry = diagonal[static_cast<std::size_t>(row)];
        // A curved local diffusion sum uses at most 24^3 positive points.
        const std::size_t terms = curved ? 2u * 24u * 24u * 24u + 128u : 64u;
        entry -= relaxation::reduction_roundoff_bound(terms) * magnitude;
        if (!std::isfinite(entry) || !(entry > 0.0)) {
            return;
        }
        entry = std::nextafter(1.0 / entry, std::numeric_limits<double>::infinity());
        if (!std::isfinite(entry)) {
            return;
        }
    }
    // Eliminated rows are exact. Their solution and test values are zero.
    for (const int essential : poisson.ess_tdof_list) {
        diagonal[static_cast<std::size_t>(essential)] = 0.0;
    }
    poisson.error_inverse_diagonal = std::move(diagonal);
#else
    (void)ctx;
#endif
}

double demag_poisson_error_norm(
    const Context &ctx,
    const double *rhs,
    const double *solution)
{
#if FULLMAG_HAS_MFEM_STACK
    const auto &poisson = ctx.poisson_demag;
    const auto *matrix = static_cast<const mfem::SparseMatrix *>(poisson.poisson_bc_op);
    if (matrix == nullptr || rhs == nullptr || solution == nullptr ||
        poisson.error_inverse_diagonal.empty() ||
        poisson.error_inverse_diagonal.size() != static_cast<std::size_t>(matrix->Height())) {
        return std::numeric_limits<double>::quiet_NaN();
    }
    if (!ctx.mesh.geometry_edges.empty()) {
        for (const int essential : poisson.ess_tdof_list) {
            if (essential < 0 || essential >= matrix->Height() ||
                rhs[essential] != 0. || solution[essential] != 0.) {
                return std::numeric_limits<double>::quiet_NaN();
            }
        }
    }
    return poisson_residual_dual_norm(
        matrix->Height(), matrix->HostReadI(), matrix->HostReadJ(), matrix->HostReadData(),
        rhs, solution, poisson.error_inverse_diagonal);
#else
    (void)ctx;
    (void)rhs;
    (void)solution;
    return std::numeric_limits<double>::quiet_NaN();
#endif
}

double published_demag_poisson_error_norm(const Context &ctx)
{
#if FULLMAG_HAS_MFEM_STACK
    if (!ctx.poisson_demag.error_inverse_diagonal.empty()) {
        return ctx.poisson_demag.last_residual_dual_norm;
    }
#else
    (void)ctx;
#endif
    return std::numeric_limits<double>::quiet_NaN();
}

bool demag_poisson_error_norm_available(const Context &ctx)
{
    return std::isfinite(published_demag_poisson_error_norm(ctx));
}

} // namespace fullmag::fem
