#pragma once

#if FULLMAG_HAS_MFEM_STACK
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/runtime/curved_tet_quadrature.hpp"
#include "fem_common.hpp"

#include <array>
#include <cmath>
#include <cstddef>
#include <numeric>
#include <stdexcept>
#include <vector>

namespace fullmag::fem {

struct CurvedAnisotropyLaw {
    using Vec = std::array<double, 3>;
    bool cubic;
    const std::vector<double> &first;
    const std::vector<double> &second;
    const std::vector<double> &third;
    Vec uniform;
    Vec axis1, axis2;
    const AnisotropyRuntimeState *directors = nullptr;
};

inline CurvedAnisotropyLaw curved_anisotropy_law(const Context &ctx, bool cubic)
{
    const auto &a = ctx.anisotropy;
    const auto &m = ctx.material_fields;
    if (cubic) {
        return {true, m.Kc1_field, m.Kc2_field, m.Kc3_field,
                {a.cubic_Kc1, a.cubic_Kc2, a.cubic_Kc3}, a.cubic_axis1, a.cubic_axis2};
    }
    return {false, m.Ku_field, m.Ku2_field, m.Ku2_field,
            {a.uniaxial_Ku, a.uniaxial_Ku2, 0.}, a.uniaxial_axis, {}, &a};
}

struct CurvedAnisotropyPoint {
    std::array<double, 4> shape;
    std::array<double, 20> weighted_bernstein;
};

template<int N>
const std::vector<CurvedAnisotropyPoint> &curved_anisotropy_points()
{
    // Reference data are shared. Do not retain hundreds of physical
    // quadrature weights for each magnetic element.
    static const auto points = [] {
        const auto &rule = curved_tet_rule<N>();
        std::vector<CurvedAnisotropyPoint> result(rule.GetNPoints());
        for (int q = 0; q < rule.GetNPoints(); ++q) {
            const auto &ip = rule.IntPoint(q);
            auto &entry = result[q];
            const auto &s = entry.shape = {1.-ip.x-ip.y-ip.z, ip.x, ip.y, ip.z};
            int next = 0;
            for (int i = 0; i < 4; ++i) {
                for (int j = i; j < 4; ++j) {
                    for (int k = j; k < 4; ++k) {
                        const int count = i == k ? 1 : (i == j || j == k ? 3 : 6);
                        entry.weighted_bernstein[next++] = ip.weight * count * s[i]*s[j]*s[k];
                    }
                }
            }
        }
        return result;
    }();
    return points;
}

inline bool curved_dg0_anisotropy(const Context &ctx)
{
    return !ctx.mesh.geometry_edges.empty() && !ctx.material_fields.Ms_element_field.empty();
}

// Return energy, or its directional derivative if a probe is supplied.
// The optional field is the negative first variation in the lumped Ms metric.
inline double curved_anisotropy_integral(
    const P1TetrahedralMaterialRealization &material,
    const std::vector<double> &m,
    const CurvedAnisotropyLaw &law,
    const std::vector<double> *probe = nullptr,
    std::vector<double> *field = nullptr,
    long double *work_scale = nullptr)
{
    using Vec = CurvedAnisotropyLaw::Vec;
    const auto &active = material.active_element_ordinals();
    const auto &det = material.active_determinants();
    const std::size_t n = material.node_count();
    const auto valid = [n](const auto &v) { return v.empty() || v.size() == n; };
    const auto *a = law.directors;
    const bool spatial = a && (!a->uniaxial_axis_x_field.empty() ||
        !a->uniaxial_axis_y_field.empty() || !a->uniaxial_axis_z_field.empty());
    if (material.ms_location() != MaterialCoefficientLocation::element_dg0 ||
        active.empty() || active.size() != det.size() || m.size() != 3*n ||
        (probe && probe->size() != m.size()) || !valid(law.first) || !valid(law.second) ||
        !valid(law.third) || (spatial && (a->uniaxial_axis_x_field.size() != n ||
        a->uniaxial_axis_y_field.size() != n || a->uniaxial_axis_z_field.size() != n))) {
        throw std::invalid_argument("Curved DG0 anisotropy requires mapped active P1 fields and moments");
    }
    if (field) field->assign(3*n, 0.);
    const auto &points = law.cubic ? curved_anisotropy_points<8>() : curved_anisotropy_points<6>();
    const Vec &u = law.axis1, &v = law.axis2;
    const Vec axes[3] = {u, v, {u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]}};
    long double total = 0.;
    for (std::size_t cell = 0; cell < active.size(); ++cell) {
        const auto &ids = material.mixed_element_topology(active[cell]).node_ids;
        for (const auto &entry : points) {
            const auto &shape = entry.shape;
            const double w = std::inner_product(det[cell].begin(), det[cell].end(),
                                                 entry.weighted_bernstein.begin(), 0.);
            if (!(w > 0.) || !std::isfinite(w)) {
                throw std::runtime_error("Invalid curved anisotropy weight");
            }
            Vec value{}, gradient{}, k{}, direction{};
            double density = 0.;
            for (int i = 0; i < 4; ++i) {
                const auto id = ids[i];
                for (int j = 0; j < 3; ++j) {
                    value[j] += shape[i] * m[3*id+j];
                    if (probe) direction[j] += shape[i] * (*probe)[3*id+j];
                }
                if (!spatial) {
                    k[0] += shape[i] * (law.first.empty() ? law.uniform[0] : law.first[id]);
                    k[1] += shape[i] * (law.second.empty() ? law.uniform[1] : law.second[id]);
                    if (law.cubic) k[2] += shape[i] * (law.third.empty() ? law.uniform[2] : law.third[id]);
                }
            }
            if (law.cubic) {
                Vec t{}, square{};
                for (int j = 0; j < 3; ++j) {
                    t[j] = std::inner_product(value.begin(), value.end(), axes[j].begin(), 0.);
                    square[j] = t[j]*t[j];
                }
                const double sigma = square[0]*square[1] + square[1]*square[2] + square[2]*square[0];
                density = k[0]*sigma + k[1]*square[0]*square[1]*square[2] + k[2]*sigma*sigma;
                for (int j = 0; j < 3; ++j) {
                    const double b = square[(j+1)%3], c = square[(j+2)%3];
                    const double g = 2.*t[j]*((k[0]+2.*k[2]*sigma)*(b+c)+k[1]*b*c);
                    for (int d = 0; d < 3; ++d) gradient[d] += g * axes[j][d];
                }
            } else {
                // A director and its negative describe the same easy axis.
                // Interpolate the anisotropy densities, not the signed axes.
                for (int i = 0; i < (spatial ? 4 : 1); ++i) {
                    const auto id = ids[i];
                    const Vec axis = spatial ? Vec{a->uniaxial_axis_x_field[id],
                        a->uniaxial_axis_y_field[id], a->uniaxial_axis_z_field[id]} : u;
                    const double k1 = spatial
                        ? shape[i]*(law.first.empty() ? law.uniform[0] : law.first[id]) : k[0];
                    const double k2 = spatial
                        ? shape[i]*(law.second.empty() ? law.uniform[1] : law.second[id]) : k[1];
                    const double q = std::inner_product(value.begin(), value.end(), axis.begin(), 0.);
                    density -= (k1+k2*q*q)*q*q;
                    const double g = -(2.*k1+4.*k2*q*q)*q;
                    for (int d = 0; d < 3; ++d) gradient[d] += g*axis[d];
                }
            }
            if (field) {
                for (int i = 0; i < 4; ++i) {
                    for (int d = 0; d < 3; ++d) {
                        (*field)[3*ids[i]+d] -= w * shape[i] * gradient[d];
                    }
                }
            }
            if (probe) {
                density = std::inner_product(gradient.begin(), gradient.end(), direction.begin(), 0.);
                if (work_scale) {
                    // Absolute uniaxial work before directional cancellations.
                    // A unit director has each component bounded by one.
                    long double q = 0., p = 0., k1 = 0., k2 = 0.;
                    for (int i = 0; i < 4; ++i) {
                        const auto id = ids[i];
                        for (int d = 0; d < 3; ++d) {
                            q += shape[i]*std::abs(m[3*id+d]);
                            p += shape[i]*std::abs((*probe)[3*id+d]);
                        }
                        k1 += shape[i]*std::abs(law.first.empty() ? law.uniform[0] : law.first[id]);
                        k2 += shape[i]*std::abs(law.second.empty() ? law.uniform[1] : law.second[id]);
                    }
                    *work_scale += w*p*(2.*k1*q+4.*k2*q*q*q);
                }
            }
            total += static_cast<long double>(w) * density;
        }
    }
    if (field) {
        const auto mass = material.ms_weighted_nodal_mass();
        for (std::size_t i = 0; i < n; ++i) {
            if (mass.at(i) == 0.) {
                if ((*field)[3*i] != 0. || (*field)[3*i+1] != 0. || (*field)[3*i+2] != 0.) {
                    throw std::runtime_error("Curved anisotropy residual has no material weight");
                }
                continue;
            }
            if (!(mass[i] > 0.) || !std::isfinite(mass[i])) {
                throw std::runtime_error("Invalid curved anisotropy mass");
            }
            const double inv = 1. / (kMu0 * mass[i]);
            for (int j = 0; j < 3; ++j) {
                (*field)[3*i+j] *= inv;
                if (!std::isfinite((*field)[3*i+j])) {
                    throw std::runtime_error("Nonfinite curved anisotropy field");
                }
            }
        }
    }
    if (!std::isfinite(static_cast<double>(total))) {
        throw std::runtime_error("Nonfinite curved anisotropy integral");
    }
    return static_cast<double>(total);
}

inline const P1TetrahedralMaterialRealization &curved_anisotropy_material(const Context &ctx)
{
    if (!ctx.material_fields.runtime || ctx.exchange.mfem.use_consistent_mass ||
        ctx.base_plan.fe_order != 1 || !ctx.mesh.periodic_reduced_node.empty() ||
        (mfem::Device::IsConfigured() && mfem::Device::Allows(mfem::Backend::CUDA_MASK))) {
        throw std::invalid_argument("Curved DG0 anisotropy requires CPU P1 and lumped material mass");
    }
    return ctx.material_fields.runtime->realization();
}

} // namespace fullmag::fem
#endif
