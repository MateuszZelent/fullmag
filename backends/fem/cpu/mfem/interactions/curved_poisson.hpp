#pragma once

#if FULLMAG_HAS_MFEM_STACK
#include "cpu/mfem/runtime/curved_tet_quadrature.hpp"

#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <stdexcept>

namespace fullmag::fem {

// The native importer validates homogeneous, conforming Tet10 geometry.
// Query the coordinates space without replacing MFEM's active transformation.
inline bool poisson_curved(mfem::Mesh &mesh)
{
    const auto *nodes = mesh.GetNodes();
    return nodes && mesh.GetNE() > 0 &&
           mesh.GetElementBaseGeometry(0) == mfem::Geometry::TETRAHEDRON &&
           nodes->FESpace()->GetFE(0)->GetOrder() == 2;
}

inline mfem::DiffusionIntegrator *poisson_diffusion_integrator(mfem::Mesh &mesh)
{
    if (poisson_curved(mesh)) return new CurvedTetDiffusionIntegrator();
    return new mfem::DiffusionIntegrator();
}

template <typename Integrator>
Integrator *poisson_boundary_mass(mfem::Mesh &mesh, Integrator *integrator)
{
    std::unique_ptr<Integrator> owned(integrator);
    if (poisson_curved(mesh)) owned->SetIntRule(&curved_tri_rule<5>());
    return owned.release();
}

inline const mfem::IntegrationRule &poisson_transfer_rule(
    mfem::Mesh &mesh, const mfem::FiniteElement &potential)
{
    // det(J) grad(N) is polynomial even on Tet10. Two P2 factors for
    // m and Ms bring the degree to seven, shared by source and recovery.
    if (poisson_curved(mesh)) return curved_tet_rule<5>();
    return mfem::IntRules.Get(potential.GetGeomType(), 2 * potential.GetOrder());
}

inline std::array<double, 3> poisson_curved_centroid(
    mfem::Mesh &mesh, const std::uint8_t *mask, std::size_t count)
{
    if (mask && count != static_cast<std::size_t>(mesh.GetNE())) {
        throw std::invalid_argument("Incomplete magnetic element mask for curved Robin origin");
    }
    const auto &rule = curved_tet_rule<5>();
    long double volume = 0.;
    std::array<long double, 3> moments{};
    mfem::Vector x(3);
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (mask && !mask[e]) continue;
        auto *transformation = mesh.GetElementTransformation(e);
        for (int q = 0; q < rule.GetNPoints(); ++q) {
            const auto &point = rule.IntPoint(q);
            transformation->SetIntPoint(&point);
            transformation->Transform(point, x);
            const double w = point.weight * transformation->Jacobian().Det();
            if (!(w > 0.) || !std::isfinite(w)) {
                throw std::runtime_error("Invalid Jacobian for curved Robin origin");
            }
            volume += w;
            for (int i = 0; i < 3; ++i) moments[i] += static_cast<long double>(w) * x[i];
        }
    }
    if (!(volume > 0.) || !std::isfinite(volume)) {
        throw std::runtime_error("No positive magnetic volume for curved Robin origin");
    }
    std::array<double, 3> center{};
    for (int i = 0; i < 3; ++i) {
        center[i] = static_cast<double>(moments[i] / volume);
        if (!std::isfinite(center[i])) throw std::runtime_error("Nonfinite curved Robin origin");
    }
    return center;
}

// For an oriented tetrahedron, cross(01,02) points towards vertex 3.
// Set the sign once on the reference face. A dot product with a physical
// element center need not keep its sign on a curved face.
inline bool poisson_flip_normal(mfem::Mesh &mesh, int boundary, int element)
{
    mfem::Array<int> face, cell;
    mesh.GetBdrElementVertices(boundary, face);
    mesh.GetElementVertices(element, cell);
    if (face.Size() != 3 || cell.Size() != 4) {
        throw std::invalid_argument("Curved Robin face must belong to a tetrahedron");
    }
    int order[4] = {0, 0, 0, 6};
    for (int i = 0; i < 3; ++i) {
        while (order[i] < 4 && cell[order[i]] != face[i]) ++order[i];
        if (order[i] == 4) throw std::invalid_argument("Inconsistent curved Robin face");
        order[3] -= order[i];
    }
    int inversions = 0;
    for (int i = 0; i < 4; ++i) {
        for (int j = 0; j < i; ++j) inversions += order[j] > order[i];
    }
    return inversions % 2 == 0;
}

} // namespace fullmag::fem
#endif
