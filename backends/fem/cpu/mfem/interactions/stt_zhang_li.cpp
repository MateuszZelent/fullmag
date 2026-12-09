/*
 * Zhang-Li CIP STT source contract.
 *
 * This source owns CIP drift/beta torque, tetrahedral magnetization gradients,
 * nodal projection, reusable RHS/weight scratch, per-element Ms fallback, and
 * additive RHS composition. It does not import plan fields or compute Slonczewski CPP torque.
 */
#include "cpu/mfem/interactions/stt_zhang_li.hpp"

#include "context.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <utility>

namespace fullmag::fem {
namespace {

using Vec3 = std::array<double, 3>;

constexpr double kGeomEps = 1e-30;

struct NodalStencilTerm {
    uint32_t col;
    double gx;
    double gy;
    double gz;
};

double dot3(const Vec3 &a, const Vec3 &b)
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

Vec3 cross3(const Vec3 &a, const Vec3 &b)
{
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

Vec3 add3(const Vec3 &a, const Vec3 &b)
{
    return {a[0] + b[0], a[1] + b[1], a[2] + b[2]};
}

Vec3 sub3(const Vec3 &a, const Vec3 &b)
{
    return {a[0] - b[0], a[1] - b[1], a[2] - b[2]};
}

Vec3 scale3(const Vec3 &a, double s)
{
    return {a[0] * s, a[1] * s, a[2] * s};
}

Vec3 node_coords(const Context &ctx, uint32_t node)
{
    const size_t base = static_cast<size_t>(node) * 3u;
    return {
        ctx.mesh.nodes_xyz[base + 0],
        ctx.mesh.nodes_xyz[base + 1],
        ctx.mesh.nodes_xyz[base + 2],
    };
}

bool tetrahedron_gradients(
    const Vec3 &p0,
    const Vec3 &p1,
    const Vec3 &p2,
    const Vec3 &p3,
    Vec3 (&grads)[4],
    double &volume)
{
    const Vec3 d1 = sub3(p1, p0);
    const Vec3 d2 = sub3(p2, p0);
    const Vec3 d3 = sub3(p3, p0);
    const Vec3 c23 = cross3(d2, d3);
    const double det = dot3(d1, c23);
    if (!(std::abs(det) > kGeomEps) || !std::isfinite(det)) {
        volume = 0.0;
        return false;
    }
    volume = std::abs(det) / 6.0;

    const double inv_det = 1.0 / det;
    const double a00 =  (d2[1] * d3[2] - d2[2] * d3[1]) * inv_det;
    const double a01 = -(d2[0] * d3[2] - d2[2] * d3[0]) * inv_det;
    const double a02 =  (d2[0] * d3[1] - d2[1] * d3[0]) * inv_det;
    const double a10 = -(d1[1] * d3[2] - d1[2] * d3[1]) * inv_det;
    const double a11 =  (d1[0] * d3[2] - d1[2] * d3[0]) * inv_det;
    const double a12 = -(d1[0] * d3[1] - d1[1] * d3[0]) * inv_det;
    const double a20 =  (d1[1] * d2[2] - d1[2] * d2[1]) * inv_det;
    const double a21 = -(d1[0] * d2[2] - d1[2] * d2[0]) * inv_det;
    const double a22 =  (d1[0] * d2[1] - d1[1] * d2[0]) * inv_det;

    grads[1] = {a00, a01, a02};
    grads[2] = {a10, a11, a12};
    grads[3] = {a20, a21, a22};
    grads[0] = scale3(add3(add3(grads[1], grads[2]), grads[3]), -1.0);
    return true;
}

void ensure_zhang_li_stencil_cache(
    const Context &ctx,
    ZhangLiSttWorkspace &workspace)
{
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t n_elements = static_cast<size_t>(ctx.mesh.n_elements);
    const double *nodes_ptr = ctx.mesh.nodes_xyz.empty() ? nullptr : ctx.mesh.nodes_xyz.data();
    const uint32_t *cells_ptr = ctx.mesh.cell_nodes.empty() ? nullptr : ctx.mesh.cell_nodes.data();
    const uint8_t *mag_mask_ptr =
        ctx.mesh.magnetic_element_mask.empty() ? nullptr : ctx.mesh.magnetic_element_mask.data();
    const uint8_t *active_mask_ptr =
        ctx.stt.active_element_mask.empty() ? nullptr : ctx.stt.active_element_mask.data();
    const double *ms_ptr =
        ctx.material_fields.Ms_field.empty() ? nullptr : ctx.material_fields.Ms_field.data();
    const double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
    const double first_coord_x = ctx.mesh.nodes_xyz.empty() ? 0.0 : ctx.mesh.nodes_xyz.front();
    const double last_coord_z = ctx.mesh.nodes_xyz.empty() ? 0.0 : ctx.mesh.nodes_xyz.back();
    const uint8_t first_active = ctx.stt.active_element_mask.empty() ? 0u : ctx.stt.active_element_mask.front();
    const uint8_t last_active = ctx.stt.active_element_mask.empty() ? 0u : ctx.stt.active_element_mask.back();
    const double first_ms = ctx.material_fields.Ms_field.empty() ? uniform_ms : ctx.material_fields.Ms_field.front();
    const double last_ms = ctx.material_fields.Ms_field.empty() ? uniform_ms : ctx.material_fields.Ms_field.back();

    auto &cache = workspace.stencil;
    if (cache.valid &&
        cache.n_nodes == n_nodes &&
        cache.n_elements == n_elements &&
        cache.nodes_xyz_ptr == nodes_ptr &&
        cache.nodes_xyz_len == ctx.mesh.nodes_xyz.size() &&
        cache.cell_nodes_ptr == cells_ptr &&
        cache.cell_nodes_len == ctx.mesh.cell_nodes.size() &&
        cache.mag_elem_mask_ptr == mag_mask_ptr &&
        cache.mag_elem_mask_len == ctx.mesh.magnetic_element_mask.size() &&
        cache.active_elem_mask_ptr == active_mask_ptr &&
        cache.active_elem_mask_len == ctx.stt.active_element_mask.size() &&
        cache.ms_field_ptr == ms_ptr &&
        cache.ms_field_len == ctx.material_fields.Ms_field.size() &&
        cache.uniform_ms == uniform_ms &&
        cache.first_coord_x == first_coord_x &&
        cache.last_coord_z == last_coord_z &&
        cache.first_active_mask == first_active &&
        cache.last_active_mask == last_active &&
        cache.first_ms == first_ms &&
        cache.last_ms == last_ms) {
        return;
    }

    workspace.node_weight.assign(n_nodes, 0.0);
    std::vector<std::vector<NodalStencilTerm>> rows(n_nodes);

    for (size_t element_index = 0; element_index < n_elements; ++element_index) {
        if (!ctx.mesh.magnetic_element_mask.empty() && ctx.mesh.magnetic_element_mask[element_index] == 0u) {
            continue;
        }
        if (!ctx.stt.active_element_mask.empty() && ctx.stt.active_element_mask[element_index] == 0u) {
            continue;
        }
        const size_t ebase = element_index * 4u;
        const uint32_t n0 = ctx.mesh.cell_nodes[ebase + 0];
        const uint32_t n1 = ctx.mesh.cell_nodes[ebase + 1];
        const uint32_t n2 = ctx.mesh.cell_nodes[ebase + 2];
        const uint32_t n3 = ctx.mesh.cell_nodes[ebase + 3];
        Vec3 grads[4];
        double volume = 0.0;
        if (!tetrahedron_gradients(
                node_coords(ctx, n0),
                node_coords(ctx, n1),
                node_coords(ctx, n2),
                node_coords(ctx, n3),
                grads,
                volume)) {
            continue;
        }

        const uint32_t nodes[4] = {n0, n1, n2, n3};
        double elem_ms = 0.0;
        for (int local = 0; local < 4; ++local) {
            elem_ms += scalar_field_value(
                ctx.material_fields.Ms_field,
                nodes[local],
                uniform_ms);
        }
        elem_ms /= 4.0;
        if (!(elem_ms > 0.0)) {
            continue;
        }

        const double nodal_weight = volume * 0.25;
        const double weight_over_ms = nodal_weight / elem_ms;
        for (int a = 0; a < 4; ++a) {
            const uint32_t row = nodes[a];
            workspace.node_weight[row] += nodal_weight;
            auto &entries = rows[row];
            for (int b = 0; b < 4; ++b) {
                entries.push_back({
                    nodes[b],
                    weight_over_ms * grads[b][0],
                    weight_over_ms * grads[b][1],
                    weight_over_ms * grads[b][2],
                });
            }
        }
    }

    cache.row_offsets.assign(n_nodes + 1u, 0u);
    cache.col_indices.clear();
    cache.grad_x.clear();
    cache.grad_y.clear();
    cache.grad_z.clear();

    for (size_t i = 0; i < n_nodes; ++i) {
        cache.row_offsets[i] = static_cast<uint32_t>(cache.col_indices.size());
        const double total_weight = workspace.node_weight[i];
        auto &entries = rows[i];
        if (!(total_weight > kGeomEps) || entries.empty()) {
            continue;
        }
        const double inv_w = 1.0 / total_weight;
        std::sort(
            entries.begin(),
            entries.end(),
            [](const NodalStencilTerm &lhs, const NodalStencilTerm &rhs) {
                return lhs.col < rhs.col;
            });
        size_t idx = 0;
        while (idx < entries.size()) {
            const uint32_t col = entries[idx].col;
            double gx = 0.0;
            double gy = 0.0;
            double gz = 0.0;
            while (idx < entries.size() && entries[idx].col == col) {
                gx += entries[idx].gx;
                gy += entries[idx].gy;
                gz += entries[idx].gz;
                ++idx;
            }
            cache.col_indices.push_back(col);
            cache.grad_x.push_back(gx * inv_w);
            cache.grad_y.push_back(gy * inv_w);
            cache.grad_z.push_back(gz * inv_w);
        }
    }
    cache.row_offsets[n_nodes] = static_cast<uint32_t>(cache.col_indices.size());

    cache.valid = true;
    cache.n_nodes = n_nodes;
    cache.n_elements = n_elements;
    cache.nodes_xyz_ptr = nodes_ptr;
    cache.nodes_xyz_len = ctx.mesh.nodes_xyz.size();
    cache.cell_nodes_ptr = cells_ptr;
    cache.cell_nodes_len = ctx.mesh.cell_nodes.size();
    cache.mag_elem_mask_ptr = mag_mask_ptr;
    cache.mag_elem_mask_len = ctx.mesh.magnetic_element_mask.size();
    cache.active_elem_mask_ptr = active_mask_ptr;
    cache.active_elem_mask_len = ctx.stt.active_element_mask.size();
    cache.ms_field_ptr = ms_ptr;
    cache.ms_field_len = ctx.material_fields.Ms_field.size();
    cache.uniform_ms = uniform_ms;
    cache.first_coord_x = first_coord_x;
    cache.last_coord_z = last_coord_z;
    cache.first_active_mask = first_active;
    cache.last_active_mask = last_active;
    cache.first_ms = first_ms;
    cache.last_ms = last_ms;
    cache.cache_builds += 1u;
}

} // namespace

void prepare_zhang_li_stt_workspace(
    ZhangLiSttWorkspace &workspace,
    std::size_t dof_len,
    std::size_t n_nodes)
{
    workspace.rhs_xyz.resize(dof_len, 0.0);
    workspace.node_weight.resize(n_nodes, 0.0);
}

void add_zhang_li_stt_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &rhs_xyz)
{
    ZhangLiSttWorkspace workspace;
    prepare_zhang_li_stt_workspace(workspace, rhs_xyz.size(), static_cast<size_t>(ctx.mesh.n_nodes));
    add_zhang_li_stt_rhs_aos(ctx, m_xyz, rhs_xyz, workspace);
}

void add_zhang_li_stt_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &rhs_xyz,
    ZhangLiSttWorkspace &workspace)
{
    if (!ctx.stt.zhang_li_enabled) {
        return;
    }

    constexpr double MU_B = 9.274009994e-24;
    constexpr double E_CHARGE_LEGACY = 1.60217662e-19;
    constexpr double E_CHARGE_EXACT = 1.602176634e-19;

    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    if (workspace.rhs_xyz.size() != rhs_xyz.size() ||
        workspace.node_weight.size() != n_nodes) {
        prepare_zhang_li_stt_workspace(
            workspace,
            rhs_xyz.size(),
            n_nodes);
    }

    const double beta = ctx.stt.beta;
    const bool canonical_v1 =
        ctx.stt.formula_version == FULLMAG_FEM_STT_FORMULA_ZHANG_LI_V1;
    const bool canonical_v2 =
        ctx.stt.formula_version == FULLMAG_FEM_STT_FORMULA_ZHANG_LI_V2;
    const double drift_scalar = (canonical_v1 || canonical_v2)
        ? (ctx.stt.lande_g * MU_B * ctx.stt.degree) / (2.0 * E_CHARGE_EXACT)
        : (ctx.stt.degree * MU_B) / (E_CHARGE_LEGACY * (1.0 + beta * beta));
    const double jx_scaled = ctx.stt.current_density_am2[0] * drift_scalar;
    const double jy_scaled = ctx.stt.current_density_am2[1] * drift_scalar;
    const double jz_scaled = ctx.stt.current_density_am2[2] * drift_scalar;
    if (jx_scaled == 0.0 && jy_scaled == 0.0 && jz_scaled == 0.0) {
        return;
    }

    ensure_zhang_li_stencil_cache(ctx, workspace);

    const auto &cache = workspace.stencil;
    // zhang_li.fullmag.v1 preserves the historical -1 sign; zhang_li.fullmag.v2
    // uses the physically correct +1 electron-drift sign for conventional J_c
    // (u_e = -(g mu_B P / (2 e Ms)) J_c, matching Zhang-Li 2004 / Thiaville 2005 / Najafi SP5).
    const double direction = canonical_v1 ? -1.0 : 1.0;
    const double uniform_alpha = ctx.material_fields.material.damping;
    const auto &alpha_field = ctx.material_fields.alpha_field;

    for (size_t i = 0; i < n_nodes; ++i) {
        const uint32_t begin = cache.row_offsets[i];
        const uint32_t end = cache.row_offsets[i + 1u];
        if (begin >= end) {
            continue;
        }
        double dm_x = 0.0;
        double dm_y = 0.0;
        double dm_z = 0.0;
        for (uint32_t p = begin; p < end; ++p) {
            const double w =
                jx_scaled * cache.grad_x[p] +
                jy_scaled * cache.grad_y[p] +
                jz_scaled * cache.grad_z[p];
            const size_t col_base = static_cast<size_t>(cache.col_indices[p]) * 3u;
            dm_x += w * m_xyz[col_base + 0u];
            dm_y += w * m_xyz[col_base + 1u];
            dm_z += w * m_xyz[col_base + 2u];
        }
        const size_t base = i * 3u;
        const Vec3 m = {m_xyz[base + 0u], m_xyz[base + 1u], m_xyz[base + 2u]};
        const Vec3 dm = {dm_x, dm_y, dm_z};
        const double alpha = scalar_field_value(alpha_field, i, uniform_alpha);
        const double inv_gilbert = 1.0 / (1.0 + alpha * alpha);
        const Vec3 c = cross3(m, dm);
        const Vec3 dc = cross3(m, c);
        const double adiabatic_scale =
            direction * (1.0 + alpha * beta) * inv_gilbert;
        const double cross_scale =
            direction * (alpha - beta) * inv_gilbert;
        rhs_xyz[base + 0u] += adiabatic_scale * (-dc[0]) + cross_scale * c[0];
        rhs_xyz[base + 1u] += adiabatic_scale * (-dc[1]) + cross_scale * c[1];
        rhs_xyz[base + 2u] += adiabatic_scale * (-dc[2]) + cross_scale * c[2];
    }
}

} // namespace fullmag::fem
