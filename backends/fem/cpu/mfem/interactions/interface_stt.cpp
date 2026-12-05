#include "cpu/mfem/interactions/interface_stt.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>

namespace fullmag::fem {
namespace {

inline std::array<double, 3> cross3(
    const std::array<double, 3> &a,
    const std::array<double, 3> &b) noexcept
{
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

inline std::array<double, 3> unit_node_mag(
    const std::vector<double> &m_xyz,
    uint32_t node) noexcept
{
    const size_t base = static_cast<size_t>(node) * 3u;
    const double mx = m_xyz[base + 0u];
    const double my = m_xyz[base + 1u];
    const double mz = m_xyz[base + 2u];
    const double norm = std::sqrt(mx * mx + my * my + mz * mz);
    if (norm <= 1.0e-15 || !std::isfinite(norm)) {
        return {0.0, 0.0, 0.0};
    }
    const double inv = 1.0 / norm;
    return {mx * inv, my * inv, mz * inv};
}

} // namespace

bool configure_interface_stt(
    const Context &ctx,
    InterfaceSttRuntimeState &stt,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    const std::vector<double> &facet_areas_m2,
    std::string &error)
{
    stt = {};
    if (minus_facets.empty() ||
        minus_facets.size() != plus_facets.size() ||
        minus_facets.size() != facet_areas_m2.size()) {
        error = "interface_stt requires matching non-empty paired barrier facets";
        return false;
    }

    const double params[5] = {
        barrier.torkance_dl_a1,
        barrier.torkance_dl_a2,
        barrier.torkance_fl_b0,
        barrier.torkance_fl_b1,
        barrier.torkance_fl_b2,
    };
    for (double val : params) {
        if (!std::isfinite(val)) {
            error = "interface_stt torkance coefficients must be finite";
            return false;
        }
    }

    if (!compute_ms_weighted_nodal_mass(ctx, stt.ms_weighted_node_volumes, error)) {
        return false;
    }
    for (size_t f = 0u; f < minus_facets.size(); ++f) {
        if (!mtj_validate_active_facet_nodes(
                ctx, minus_facets[f], stt.ms_weighted_node_volumes, "interface_stt minus", error)) {
            return false;
        }
        if (!mtj_validate_active_facet_nodes(
                ctx, plus_facets[f], stt.ms_weighted_node_volumes, "interface_stt plus", error)) {
            return false;
        }
    }

    const size_t dof_len = static_cast<size_t>(ctx.mesh.n_nodes) * 3u;
    stt.enabled = true;
    stt.reaction_on_reference = barrier.reaction_on_reference != 0u;
    stt.dl_a1 = barrier.torkance_dl_a1;
    stt.dl_a2 = barrier.torkance_dl_a2;
    stt.fl_b0 = barrier.torkance_fl_b0;
    stt.fl_b1 = barrier.torkance_fl_b1;
    stt.fl_b2 = barrier.torkance_fl_b2;
    stt.minus_facets = minus_facets;
    stt.plus_facets = plus_facets;
    stt.facet_areas_m2 = facet_areas_m2;
    stt.nodal_q_plus_j.assign(dof_len, 0.0);
    stt.nodal_p_plus_j.assign(dof_len, 0.0);
    stt.nodal_q_minus_j.assign(dof_len, 0.0);
    stt.nodal_p_minus_j.assign(dof_len, 0.0);
    stt.torque_g_xyz_per_s.assign(dof_len, 0.0);
    stt.max_torque_per_s = 0.0;
    return true;
}

bool assemble_interface_stt_gilbert_source(
    const Context &ctx,
    InterfaceSttRuntimeState &stt,
    const std::vector<double> &m_xyz,
    const std::vector<double> &delta_phi_per_facet,
    std::string &error)
{
    if (!stt.enabled) {
        return true;
    }
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t dof_len = n_nodes * 3u;
    if (m_xyz.size() != dof_len) {
        error = "interface_stt magnetization length mismatch";
        return false;
    }
    if (delta_phi_per_facet.size() != stt.plus_facets.size()) {
        error = "interface_stt barrier delta_phi_per_facet length mismatch";
        return false;
    }
    if (stt.ms_weighted_node_volumes.size() != n_nodes) {
        error = "interface_stt nodal mass buffer size mismatch";
        return false;
    }
    if (stt.nodal_q_plus_j.size() != dof_len ||
        stt.nodal_p_plus_j.size() != dof_len ||
        stt.nodal_q_minus_j.size() != dof_len ||
        stt.nodal_p_minus_j.size() != dof_len ||
        stt.torque_g_xyz_per_s.size() != dof_len) {
        error = "interface_stt scratch buffer size mismatch";
        return false;
    }

    std::fill(stt.nodal_q_plus_j.begin(), stt.nodal_q_plus_j.end(), 0.0);
    std::fill(stt.nodal_p_plus_j.begin(), stt.nodal_p_plus_j.end(), 0.0);
    std::fill(stt.nodal_q_minus_j.begin(), stt.nodal_q_minus_j.end(), 0.0);
    std::fill(stt.nodal_p_minus_j.begin(), stt.nodal_p_minus_j.end(), 0.0);
    std::fill(stt.torque_g_xyz_per_s.begin(), stt.torque_g_xyz_per_s.end(), 0.0);
    stt.max_torque_per_s = 0.0;

    for (size_t f = 0u; f < stt.plus_facets.size(); ++f) {
        const double v = delta_phi_per_facet[f];
        if (!std::isfinite(v)) {
            error = "interface_stt received non-finite facet voltage drop";
            return false;
        }
        const double tau_dl = stt.dl_a1 * v + stt.dl_a2 * v * v;
        const double tau_fl = stt.fl_b0 + stt.fl_b1 * v + stt.fl_b2 * v * v;
        if (tau_dl == 0.0 && tau_fl == 0.0) {
            continue;
        }

        const auto &m_tri = stt.minus_facets[f];
        const auto &p_tri = stt.plus_facets[f];
        const double area = stt.facet_areas_m2[f];

        for (size_t q_idx = 0u; q_idx < kMtjTri3Dunavant6Bary.size(); ++q_idx) {
            const auto &lam = kMtjTri3Dunavant6Bary[q_idx];
            const double wq_area = kMtjTri3Dunavant6Weights[q_idx] * area;

            // Raw P1 magnetization traces matching interlayer_exchange.cpp to
            // preserve exact b0 = -J1 equivalence and global FL angular momentum balance.
            std::array<double, 3> m_minus_q{{0.0, 0.0, 0.0}};
            std::array<double, 3> m_plus_q{{0.0, 0.0, 0.0}};
            for (size_t a = 0u; a < 3u; ++a) {
                const size_t mb = static_cast<size_t>(m_tri[a]) * 3u;
                const size_t pb = static_cast<size_t>(p_tri[a]) * 3u;
                for (size_t c = 0u; c < 3u; ++c) {
                    m_minus_q[c] += lam[a] * m_xyz[mb + c];
                    m_plus_q[c] += lam[a] * m_xyz[pb + c];
                }
            }

            const double dl_wq = wq_area * tau_dl;
            const double fl_wq = wq_area * tau_fl;
            for (size_t a = 0u; a < 3u; ++a) {
                const size_t pb = static_cast<size_t>(p_tri[a]) * 3u;
                const double la_dl = lam[a] * dl_wq;
                const double la_fl = lam[a] * fl_wq;
                for (size_t c = 0u; c < 3u; ++c) {
                    stt.nodal_q_plus_j[pb + c] += la_dl * m_minus_q[c];
                    stt.nodal_p_plus_j[pb + c] += la_fl * m_minus_q[c];
                }
                if (stt.reaction_on_reference) {
                    const size_t mb = static_cast<size_t>(m_tri[a]) * 3u;
                    for (size_t c = 0u; c < 3u; ++c) {
                        stt.nodal_q_minus_j[mb + c] += la_dl * m_plus_q[c];
                        stt.nodal_p_minus_j[mb + c] += la_fl * m_plus_q[c];
                    }
                }
            }
        }
    }

    const double gamma_e = ctx.material_fields.material.gyromagnetic_ratio / kMu0;
    double max_sq = 0.0;
    for (size_t i = 0u; i < n_nodes; ++i) {
        const double w_i = stt.ms_weighted_node_volumes[i];
        if (w_i <= 0.0) {
            continue;
        }
        const size_t b = i * 3u;
        const std::array<double, 3> qp{
            stt.nodal_q_plus_j[b + 0u],
            stt.nodal_q_plus_j[b + 1u],
            stt.nodal_q_plus_j[b + 2u],
        };
        const std::array<double, 3> pp{
            stt.nodal_p_plus_j[b + 0u],
            stt.nodal_p_plus_j[b + 1u],
            stt.nodal_p_plus_j[b + 2u],
        };
        const std::array<double, 3> qm{
            stt.nodal_q_minus_j[b + 0u],
            stt.nodal_q_minus_j[b + 1u],
            stt.nodal_q_minus_j[b + 2u],
        };
        const std::array<double, 3> pm{
            stt.nodal_p_minus_j[b + 0u],
            stt.nodal_p_minus_j[b + 1u],
            stt.nodal_p_minus_j[b + 2u],
        };
        const bool has_plus = (qp[0] != 0.0 || qp[1] != 0.0 || qp[2] != 0.0 ||
                               pp[0] != 0.0 || pp[1] != 0.0 || pp[2] != 0.0);
        const bool has_minus = stt.reaction_on_reference &&
            (qm[0] != 0.0 || qm[1] != 0.0 || qm[2] != 0.0 ||
             pm[0] != 0.0 || pm[1] != 0.0 || pm[2] != 0.0);
        if (!has_plus && !has_minus) {
            continue;
        }

        const std::array<double, 3> m_i = unit_node_mag(m_xyz, static_cast<uint32_t>(i));
        const double scale = gamma_e / w_i;
        std::array<double, 3> t_g{{0.0, 0.0, 0.0}};

        if (has_plus) {
            const auto mxq = cross3(m_i, qp);
            const auto mxmxq = cross3(m_i, mxq);
            const auto mxp = cross3(m_i, pp);
            for (size_t c = 0u; c < 3u; ++c) {
                t_g[c] += scale * (mxmxq[c] + mxp[c]);
            }
        }
        if (has_minus) {
            const auto mxq = cross3(m_i, qm);
            const auto mxmxq = cross3(m_i, mxq);
            const auto mxp = cross3(m_i, pm);
            for (size_t c = 0u; c < 3u; ++c) {
                t_g[c] += scale * (-mxmxq[c] + mxp[c]);
            }
        }

        stt.torque_g_xyz_per_s[b + 0u] = t_g[0];
        stt.torque_g_xyz_per_s[b + 1u] = t_g[1];
        stt.torque_g_xyz_per_s[b + 2u] = t_g[2];
        const double sq = t_g[0] * t_g[0] + t_g[1] * t_g[1] + t_g[2] * t_g[2];
        if (sq > max_sq) {
            max_sq = sq;
        }
    }
    stt.max_torque_per_s = std::sqrt(max_sq);
    return true;
}

void add_interface_stt_rhs_aos(
    const Context &ctx,
    const InterfaceSttRuntimeState &stt,
    const std::vector<double> &m_xyz,
    std::vector<double> &out_k,
    double &max_rhs)
{
    if (!stt.enabled || stt.torque_g_xyz_per_s.empty()) {
        return;
    }
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t dof_len = n_nodes * 3u;
    if (m_xyz.size() < dof_len ||
        out_k.size() < dof_len ||
        stt.torque_g_xyz_per_s.size() < dof_len) {
        return;
    }

    const bool has_mag_mask = ctx.mesh.magnetic_node_mask.size() == n_nodes;
    const double uniform_alpha = ctx.material_fields.material.damping;
    const bool has_alpha_field = ctx.material_fields.alpha_field.size() == n_nodes;

    for (size_t i = 0u; i < n_nodes; ++i) {
        if (has_mag_mask && ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const size_t b = i * 3u;
        const double tx = stt.torque_g_xyz_per_s[b + 0u];
        const double ty = stt.torque_g_xyz_per_s[b + 1u];
        const double tz = stt.torque_g_xyz_per_s[b + 2u];
        if (tx == 0.0 && ty == 0.0 && tz == 0.0) {
            continue;
        }

        const double alpha = has_alpha_field ? ctx.material_fields.alpha_field[i] : uniform_alpha;
        const double inv_gilbert = 1.0 / (1.0 + alpha * alpha);
        const std::array<double, 3> m_i = unit_node_mag(m_xyz, static_cast<uint32_t>(i));
        const std::array<double, 3> t_g{tx, ty, tz};
        const auto m_cross_tg = cross3(m_i, t_g);

        for (size_t c = 0u; c < 3u; ++c) {
            out_k[b + c] += (t_g[c] + alpha * m_cross_tg[c]) * inv_gilbert;
        }
        const double norm = vector_norm3(out_k[b + 0u], out_k[b + 1u], out_k[b + 2u]);
        if (norm > max_rhs) {
            max_rhs = norm;
        }
    }
}

} // namespace fullmag::fem
