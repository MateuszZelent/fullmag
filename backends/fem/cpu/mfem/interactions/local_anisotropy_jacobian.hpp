#pragma once

#include "context.hpp"
#include "fem_common.hpp"

#include <array>
#include <cstddef>

// Unconstrained nodal dH/dm, in A/m. Project or contract the tensor only
// after assembly: relaxation needs the curvature, Floquet the complex JVP.
namespace fullmag::fem::local_anisotropy {

inline std::array<double, 3> easy_axis(const Context &ctx, std::size_t node)
{
    const auto &a = ctx.anisotropy;
    if (a.uniaxial_axis_x_field.empty() || a.uniaxial_axis_y_field.empty() ||
        a.uniaxial_axis_z_field.empty()) {
        return a.uniaxial_axis;
    }
    return {a.uniaxial_axis_x_field[node], a.uniaxial_axis_y_field[node],
            a.uniaxial_axis_z_field[node]};
}

inline double dot_array3(
    const std::array<double, 3> &a,
    const std::array<double, 3> &b)
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

inline std::array<double, 3> crystal_axis3(const Context &ctx)
{
    const auto &a = ctx.anisotropy.cubic_axis1;
    const auto &b = ctx.anisotropy.cubic_axis2;
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

using Matrix3 = std::array<std::array<double, 3>, 3>;

inline void add_outer_scaled(
    Matrix3 &matrix,
    const std::array<double, 3> &a,
    const std::array<double, 3> &b,
    double scale)
{
    for (size_t row = 0; row < 3u; ++row) {
        for (size_t col = 0; col < 3u; ++col) {
            matrix[row][col] += scale * a[row] * b[col];
        }
    }
}

inline void add_uniaxial_anisotropy_jacobian(
    const Context &ctx,
    const std::array<double, 3> &m,
    size_t node,
    Matrix3 &jacobian,
    std::array<double, 3> &h_ani)
{
    if (!ctx.anisotropy.uniaxial_enabled) {
        return;
    }
    const double ms = scalar_field_value(
        ctx.material_fields.Ms_field,
        node,
        ctx.material_fields.material.saturation_magnetisation);
    if (ms <= 0.0) {
        return;
    }
    const double ku = scalar_field_value(
        ctx.material_fields.Ku_field,
        node,
        ctx.anisotropy.uniaxial_Ku);
    const double ku2 = scalar_field_value(
        ctx.material_fields.Ku2_field,
        node,
        ctx.anisotropy.uniaxial_Ku2);
    if (ku == 0.0 && ku2 == 0.0) {
        return;
    }
    const auto u = easy_axis(ctx, node);
    const double s = m[0] * u[0] + m[1] * u[1] + m[2] * u[2];
    const double prefactor1 = 2.0 * ku / (kMu0 * ms);
    const double prefactor2 = ku2 != 0.0 ? 4.0 * ku2 / (kMu0 * ms) : 0.0;
    const double h_coeff = prefactor1 * s + prefactor2 * s * s * s;
    const double dh_coeff = prefactor1 + 3.0 * prefactor2 * s * s;
    for (size_t component = 0; component < 3u; ++component) {
        h_ani[component] += h_coeff * u[component];
    }
    add_outer_scaled(jacobian, u, u, dh_coeff);
}

inline void add_cubic_anisotropy_jacobian(
    const Context &ctx,
    const std::array<double, 3> &m,
    size_t node,
    Matrix3 &jacobian,
    std::array<double, 3> &h_ani)
{
    if (!ctx.anisotropy.cubic_enabled) {
        return;
    }
    const double ms = scalar_field_value(
        ctx.material_fields.Ms_field,
        node,
        ctx.material_fields.material.saturation_magnetisation);
    if (ms <= 0.0) {
        return;
    }
    const double kc1 = scalar_field_value(
        ctx.material_fields.Kc1_field,
        node,
        ctx.anisotropy.cubic_Kc1);
    const double kc2 = scalar_field_value(
        ctx.material_fields.Kc2_field,
        node,
        ctx.anisotropy.cubic_Kc2);
    const double kc3 = scalar_field_value(
        ctx.material_fields.Kc3_field,
        node,
        ctx.anisotropy.cubic_Kc3);
    if (kc1 == 0.0 && kc2 == 0.0 && kc3 == 0.0) {
        return;
    }
    const std::array<std::array<double, 3>, 3> axis = {
        ctx.anisotropy.cubic_axis1,
        ctx.anisotropy.cubic_axis2,
        crystal_axis3(ctx),
    };
    const double mc[3] = {
        dot_array3(m, axis[0]),
        dot_array3(m, axis[1]),
        dot_array3(m, axis[2]),
    };
    const double m2[3] = {
        mc[0] * mc[0],
        mc[1] * mc[1],
        mc[2] * mc[2],
    };
    const double sigma = m2[0] * m2[1] + m2[1] * m2[2] + m2[0] * m2[2];
    const double inv_mu0_ms = 1.0 / (kMu0 * ms);
    const double pf1 = -2.0 * kc1 * inv_mu0_ms;
    const double pf2 = -2.0 * kc2 * inv_mu0_ms;
    const double pf3 = -4.0 * kc3 * inv_mu0_ms;

    double h_crystal[3] = {0.0, 0.0, 0.0};
    double j_crystal[3][3] = {{0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}};
    const double dsigma[3] = {
        2.0 * mc[0] * (m2[1] + m2[2]),
        2.0 * mc[1] * (m2[0] + m2[2]),
        2.0 * mc[2] * (m2[0] + m2[1]),
    };
    for (size_t row = 0; row < 3u; ++row) {
        const size_t a = (row + 1u) % 3u;
        const size_t b = (row + 2u) % 3u;
        const double t = m2[a] + m2[b];
        h_crystal[row] += pf1 * mc[row] * t;
        j_crystal[row][row] += pf1 * t;
        j_crystal[row][a] += pf1 * 2.0 * mc[row] * mc[a];
        j_crystal[row][b] += pf1 * 2.0 * mc[row] * mc[b];

        h_crystal[row] += pf2 * mc[row] * m2[a] * m2[b];
        j_crystal[row][row] += pf2 * m2[a] * m2[b];
        j_crystal[row][a] += pf2 * 2.0 * mc[row] * mc[a] * m2[b];
        j_crystal[row][b] += pf2 * 2.0 * mc[row] * m2[a] * mc[b];

        h_crystal[row] += pf3 * sigma * mc[row] * t;
        j_crystal[row][row] += pf3 * (dsigma[row] * mc[row] * t + sigma * t);
        j_crystal[row][a] += pf3 *
            (dsigma[a] * mc[row] * t + sigma * mc[row] * 2.0 * mc[a]);
        j_crystal[row][b] += pf3 *
            (dsigma[b] * mc[row] * t + sigma * mc[row] * 2.0 * mc[b]);
    }

    for (size_t crystal = 0; crystal < 3u; ++crystal) {
        for (size_t component = 0; component < 3u; ++component) {
            h_ani[component] += h_crystal[crystal] * axis[crystal][component];
        }
    }
    for (size_t row = 0; row < 3u; ++row) {
        for (size_t col = 0; col < 3u; ++col) {
            add_outer_scaled(jacobian, axis[row], axis[col], j_crystal[row][col]);
        }
    }
}

} // namespace fullmag::fem::local_anisotropy
