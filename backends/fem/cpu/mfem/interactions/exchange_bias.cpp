#include "cpu/mfem/interactions/exchange_bias.hpp"

#include "context.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag::fem {

bool configure_exchange_bias(
    Context &ctx,
    const fullmag_fem_mtj_exchange_bias_desc_v1 *terms,
    uint64_t term_count,
    const std::vector<double> &ms_weighted_node_volumes,
    std::string &error)
{
    ctx.exchange_bias.enabled = false;
    ctx.exchange_bias.af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL;
    ctx.exchange_bias.facets.clear();
    ctx.exchange_bias.h_xyz.clear();
    ctx.exchange_bias.energy_joules = 0.0;
    ctx.exchange_bias.max_field_apm = 0.0;
    ctx.exchange_bias.ms_weighted_node_volumes = ms_weighted_node_volumes;
    ctx.exchange_bias.gpu.reset();
    ++ctx.exchange_bias.config_revision;

    if (term_count == 0u) {
        return true;
    }
    if (terms == nullptr) {
        error = "exchange_bias term_count > 0 requires non-null terms pointer";
        return false;
    }

    std::vector<ExchangeBiasFacet> flattened;
    for (uint64_t t = 0; t < term_count; ++t) {
        const auto &desc = terms[t];
        if (!validate_mtj_abi_prefix_v1(
                desc.prefix,
                FULLMAG_FEM_MTJ_EXCHANGE_BIAS_DESC_V1_MIN_SIZE_V1,
                FULLMAG_MTJ_KNOWN_FEATURES_V1,
                "exchange_bias descriptor",
                error)) {
            return false;
        }
        if (desc.af_model != FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL) {
            error =
                "exchange_bias af_model is unimplemented in M2; only "
                "static_unidirectional is qualified (M3 AF models fail closed)";
            return false;
        }
        if (!std::isfinite(desc.j_eb_j_per_m2) || !std::isfinite(desc.k_rot_j_per_m2)) {
            error = "exchange_bias J_eb/K_rot must be finite";
            return false;
        }
        const double ux = desc.direction[0];
        const double uy = desc.direction[1];
        const double uz = desc.direction[2];
        const double unorm = std::sqrt(ux * ux + uy * uy + uz * uz);
        if (!std::isfinite(ux) || !std::isfinite(uy) || !std::isfinite(uz) ||
            !std::isfinite(unorm) || unorm <= 1.0e-15) {
            error = "exchange_bias direction must be finite and non-zero";
            return false;
        }
        const std::array<double, 3> u_hat{ux / unorm, uy / unorm, uz / unorm};
        if (desc.facet_count == 0u || desc.facet_nodes == nullptr ||
            desc.facet_nodes_len != desc.facet_count * 3u) {
            error = "exchange_bias facet descriptor spans are invalid";
            return false;
        }
        if (desc.facet_areas_m2 != nullptr && desc.facet_areas_m2_len != desc.facet_count) {
            error = "exchange_bias facet_areas_m2_len mismatch";
            return false;
        }

        flattened.reserve(flattened.size() + static_cast<size_t>(desc.facet_count));
        for (uint64_t f = 0; f < desc.facet_count; ++f) {
            const std::array<uint32_t, 3> tri{
                desc.facet_nodes[3u * f + 0u],
                desc.facet_nodes[3u * f + 1u],
                desc.facet_nodes[3u * f + 2u],
            };
            if (!mtj_validate_active_facet_nodes(
                    ctx, tri, ms_weighted_node_volumes, "exchange_bias", error)) {
                return false;
            }
            const double area = mtj_triangle_area_from_nodes(ctx.mesh.nodes_xyz, tri);
            if (!std::isfinite(area) || area <= 0.0) {
                error = "exchange_bias triangle facet has zero or non-finite area";
                return false;
            }
            if (desc.facet_areas_m2 != nullptr) {
                const double claimed = desc.facet_areas_m2[f];
                if (!std::isfinite(claimed) || claimed <= 0.0 ||
                    std::abs(claimed - area) > 1.0e-4 * std::max(1.0e-30, area)) {
                    error = "exchange_bias supplied facet area disagrees with vertex geometry";
                    return false;
                }
            }
            flattened.push_back(ExchangeBiasFacet{
                tri,
                u_hat,
                desc.j_eb_j_per_m2,
                desc.k_rot_j_per_m2,
                area,
            });
        }
    }

    ctx.exchange_bias.facets = std::move(flattened);
    ctx.exchange_bias.enabled = true;
    ctx.exchange_bias.h_xyz.assign(static_cast<size_t>(ctx.mesh.n_nodes) * 3u, 0.0);
    return true;
}

bool compute_exchange_bias_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_eb_xyz,
    double &energy_joules,
    std::string &error)
{
    energy_joules = 0.0;
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t dof_len = n_nodes * 3u;
    h_eb_xyz.assign(dof_len, 0.0);
    if (!ctx.exchange_bias.enabled || ctx.exchange_bias.facets.empty()) {
        ctx.exchange_bias.energy_joules = 0.0;
        ctx.exchange_bias.max_field_apm = 0.0;
        return true;
    }
    if (ctx.exchange_bias.af_model != FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL) {
        error = "exchange_bias AF model is unsupported at runtime";
        return false;
    }
    if (m_xyz.size() != dof_len ||
        ctx.exchange_bias.ms_weighted_node_volumes.size() != n_nodes) {
        error = "exchange_bias state/mass extent mismatch";
        return false;
    }

    std::vector<double> residual_xyz(dof_len, 0.0);
    double energy = 0.0;

    for (const auto &facet : ctx.exchange_bias.facets) {
        const double jeb = facet.j_eb_j_per_m2;
        const double krot = facet.k_rot_j_per_m2;
        const auto &u = facet.direction_unit;
        const double area = facet.area_m2;
        for (size_t q = 0; q < 6u; ++q) {
            const auto &lam = kMtjTri3Dunavant6Bary[q];
            const double wq = area * kMtjTri3Dunavant6Weights[q];

            double mq[3] = {0.0, 0.0, 0.0};
            for (size_t a = 0; a < 3u; ++a) {
                const size_t base = static_cast<size_t>(facet.nodes[a]) * 3u;
                const double na = lam[a];
                mq[0] += na * m_xyz[base + 0u];
                mq[1] += na * m_xyz[base + 1u];
                mq[2] += na * m_xyz[base + 2u];
            }
            const double s = mq[0] * u[0] + mq[1] * u[1] + mq[2] * u[2];
            energy -= wq * (jeb * s + krot * s * s);
            const double coeff = wq * (jeb + 2.0 * krot * s);
            for (size_t a = 0; a < 3u; ++a) {
                const size_t base = static_cast<size_t>(facet.nodes[a]) * 3u;
                const double scale = coeff * lam[a];
                residual_xyz[base + 0u] += scale * u[0];
                residual_xyz[base + 1u] += scale * u[1];
                residual_xyz[base + 2u] += scale * u[2];
            }
        }
    }

    double max_h = 0.0;
    for (size_t i = 0; i < n_nodes; ++i) {
        if (!ctx.mesh.magnetic_node_mask.empty() && ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const double w_ms = ctx.exchange_bias.ms_weighted_node_volumes[i];
        if (w_ms <= 0.0) {
            continue;
        }
        const double inv_denom = 1.0 / (kMu0 * w_ms);
        const size_t b = i * 3u;
        const double hx = residual_xyz[b + 0u] * inv_denom;
        const double hy = residual_xyz[b + 1u] * inv_denom;
        const double hz = residual_xyz[b + 2u] * inv_denom;
        h_eb_xyz[b + 0u] = hx;
        h_eb_xyz[b + 1u] = hy;
        h_eb_xyz[b + 2u] = hz;
        max_h = std::max(max_h, std::sqrt(hx * hx + hy * hy + hz * hz));
    }

    energy_joules = energy;
    ctx.exchange_bias.energy_joules = energy;
    ctx.exchange_bias.max_field_apm = max_h;
    return true;
}

MtjDirectEnergyDifference exchange_bias_energy_difference(
    const Context &ctx,
    const std::vector<double> &current_m_xyz,
    const std::vector<double> &trial_m_xyz)
{
    MtjDirectEnergyDifference diff{};
    if (!ctx.exchange_bias.enabled || ctx.exchange_bias.facets.empty()) {
        return diff;
    }
    const size_t dof_len = static_cast<size_t>(ctx.mesh.n_nodes) * 3u;
    if (current_m_xyz.size() != dof_len || trial_m_xyz.size() != dof_len) {
        diff.delta_joules = diff.absolute_term_sum_joules =
            std::numeric_limits<double>::quiet_NaN();
        return diff;
    }

    for (const auto &facet : ctx.exchange_bias.facets) {
        const double jeb = facet.j_eb_j_per_m2;
        const double krot = facet.k_rot_j_per_m2;
        const auto &u = facet.direction_unit;
        const double area = facet.area_m2;
        for (size_t q = 0; q < 6u; ++q) {
            const auto &lam = kMtjTri3Dunavant6Bary[q];
            const double wq = area * kMtjTri3Dunavant6Weights[q];

            double mb[3] = {0.0, 0.0, 0.0};
            double mt[3] = {0.0, 0.0, 0.0};
            double dm[3] = {0.0, 0.0, 0.0};
            for (size_t a = 0; a < 3u; ++a) {
                const size_t base = static_cast<size_t>(facet.nodes[a]) * 3u;
                const double na = lam[a];
                for (size_t c = 0; c < 3u; ++c) {
                    const double vb = current_m_xyz[base + c];
                    const double vt = trial_m_xyz[base + c];
                    mb[c] += na * vb;
                    mt[c] += na * vt;
                    dm[c] += na * (vt - vb);
                }
            }
            const double sb = mb[0] * u[0] + mb[1] * u[1] + mb[2] * u[2];
            const double st = mt[0] * u[0] + mt[1] * u[1] + mt[2] * u[2];
            const double ds = dm[0] * u[0] + dm[1] * u[1] + dm[2] * u[2];
            const double term = -wq * (jeb + krot * (st + sb)) * ds;
            diff.delta_joules += term;
            diff.absolute_term_sum_joules += std::abs(term);
            diff.scalar_term_count += 8u;
        }
    }
    return diff;
}

} // namespace fullmag::fem
