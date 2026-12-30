#pragma once

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <memory>
#include <stdexcept>
#include <string>

namespace fullmag::fem {

// Positive Gauss products pulled back from a unit square/cube. The Duffy
// factor adds one/two powers, giving exactness through degree 2N-2/2N-3.
// Construct immutable rules once and share across all cells and operators.
template<int N, int Dim>
const mfem::IntegrationRule &curved_simplex_rule()
{
    static_assert((Dim == 2 || Dim == 3) && N >= 2);
    static const auto rule = [] {
        const auto &line = mfem::IntRules.Get(mfem::Geometry::SEGMENT, 2*N - 1);
        if (line.GetNPoints() != N) {
            throw std::runtime_error("Unexpected MFEM segment rule for mapped simplex");
        }
        auto result = std::make_unique<mfem::IntegrationRule>(Dim == 2 ? N*N : N*N*N);
        result->SetOrder(2*N - Dim);
        int q = 0;
        for (int i = 0; i < N; ++i) {
            const auto &r = line.IntPoint(i);
            const double u = 1. - r.x;
            for (int j = 0; j < N; ++j) {
                const auto &s = line.IntPoint(j);
                const double w = r.weight * s.weight * u;
                if constexpr (Dim == 2) {
                    result->IntPoint(q++).Set2w(r.x, u*s.x, w);
                } else {
                    const double v = u * (1. - s.x);
                    for (int k = 0; k < N; ++k) {
                        const auto &t = line.IntPoint(k);
                        auto &point = result->IntPoint(q++);
                        point.Set3(r.x, u*s.x, v*t.x);
                        point.weight = w*t.weight*v;
                    }
                }
            }
        }
        return result;
    }();
    return *rule;
}

template<int N>
const mfem::IntegrationRule &curved_tet_rule()
{
    return curved_simplex_rule<N, 3>();
}

template<int N>
const mfem::IntegrationRule &curved_tri_rule()
{
    return curved_simplex_rule<N, 2>();
}

inline const mfem::IntegrationRule &curved_tet_mass_rule(int order, bool material)
{
    // B_i B_j det J has degree <= 2p+3. Interpolated Ms adds at most p.
    if (order == 1) return material ? curved_tet_rule<5>() : curved_tet_rule<4>();
    if (order == 2) return material ? curved_tet_rule<6>() : curved_tet_rule<5>();
    throw std::invalid_argument("Curved magnetic mass requires P1 or positive P2");
}

// MFEM transforms both gradients with the local inverse Jacobian. Unlike
// mass, the integrand is rational. Check each local matrix before scattering
// it into the global CSR, including tensor-valued exchange.
class CurvedTetDiffusionIntegrator final : public mfem::DiffusionIntegrator {
public:
    using mfem::DiffusionIntegrator::DiffusionIntegrator;

    void AssembleElementMatrix(const mfem::FiniteElement &fe,
                               mfem::ElementTransformation &transformation,
                               mfem::DenseMatrix &matrix) override;
};

inline void CurvedTetDiffusionIntegrator::AssembleElementMatrix(
    const mfem::FiniteElement &fe, mfem::ElementTransformation &transformation,
    mfem::DenseMatrix &matrix)
{
    const int n = fe.GetDof();
    if (fe.GetGeomType() != mfem::Geometry::TETRAHEDRON || (n != 4 && n != 10)
        || transformation.Order() != 2) {
        throw std::invalid_argument("Curved diffusion requires actual quadratic Tet4 geometry");
    }
    std::array<double, 100> scratch;
    mfem::DenseMatrix previous(scratch.data(), n, n);
    SetIntRule(&curved_tet_rule<4>());
    mfem::DiffusionIntegrator::AssembleElementMatrix(fe, transformation, previous);
    const auto converged = [&](const mfem::IntegrationRule &rule) {
        SetIntRule(&rule);
        mfem::DiffusionIntegrator::AssembleElementMatrix(fe, transformation, matrix);
        double diff = 0., scale = 0.;
        for (int j = 0; j < n; ++j) {
            for (int i = 0; i < n; ++i) {
                const double v = matrix(i,j);
                if (!std::isfinite(v) || !std::isfinite(previous(i,j))) {
                    throw std::runtime_error("Nonfinite curved diffusion at element " +
                                             std::to_string(transformation.ElementNo));
                }
                diff = std::max(diff, std::abs(v - previous(i,j)));
                scale = std::max(scale, std::abs(v));
                previous(i,j) = v;
            }
        }
        return diff <= 1.e-8 * scale;
    };
    if (converged(curved_tet_rule<6>()) || converged(curved_tet_rule<8>()) ||
        converged(curved_tet_rule<12>()) || converged(curved_tet_rule<16>()) ||
        converged(curved_tet_rule<24>())) return;

    // In a valid but strongly curved cell the inverse Jacobian can vary
    // rapidly near a corner. Only these cells pay for the larger rules.
    if (converged(curved_tet_rule<32>()) || converged(curved_tet_rule<40>()) ||
        converged(curved_tet_rule<48>())) return;
    throw std::runtime_error("Diffusion quadrature did not converge at curved element " +
                             std::to_string(transformation.ElementNo) +
                             " (40 to 48 Gauss points per axis, relative tolerance 1e-8). "
                             "Check local element quality and curvature.");
}

} // namespace fullmag::fem
#endif
