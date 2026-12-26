#include "cpu/mfem/interactions/interlayer_exchange.hpp"

#include "context.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>
#include <unordered_set>

namespace fullmag::fem {

namespace {

uint64_t mix_iec_coefficient(uint64_t seed, double value) noexcept
{
    // Normalize signed zero so equivalent coefficients have the same fingerprint.
    if (value == 0.0) {
        value = 0.0;
    }
    uint64_t bits = 0u;
    std::memcpy(&bits, &value, sizeof(bits));
    return seed ^ (bits + 0x9e3779b97f4a7c15ULL + (seed << 6u) + (seed >> 2u));
}

} // namespace

double mtj_triangle_area_from_nodes(
    const std::vector<double> &nodes_xyz,
    const std::array<uint32_t, 3> &tri)
{
    const auto pt = [&nodes_xyz](uint32_t node) -> std::array<double, 3> {
        const size_t b = static_cast<size_t>(node) * 3u;
        return {nodes_xyz[b + 0u], nodes_xyz[b + 1u], nodes_xyz[b + 2u]};
    };
    const auto p0 = pt(tri[0]);
    const auto p1 = pt(tri[1]);
    const auto p2 = pt(tri[2]);
    const double ax = p1[0] - p0[0], ay = p1[1] - p0[1], az = p1[2] - p0[2];
    const double bx = p2[0] - p0[0], by = p2[1] - p0[1], bz = p2[2] - p0[2];
    const double cx = ay * bz - az * by;
    const double cy = az * bx - ax * bz;
    const double cz = ax * by - ay * bx;
    return 0.5 * std::sqrt(cx * cx + cy * cy + cz * cz);
}

bool mtj_validate_active_facet_nodes(
    const Context &ctx,
    const std::array<uint32_t, 3> &tri,
    const std::vector<double> &ms_weighted_node_volumes,
    const char *label,
    std::string &error)
{
    for (size_t a = 0; a < 3u; ++a) {
        const uint32_t node = tri[a];
        if (node >= ctx.mesh.n_nodes) {
            error = std::string(label) + " references node outside mesh node_count";
            return false;
        }
        for (size_t prev = 0; prev < a; ++prev) {
            if (tri[prev] == node) {
                error = std::string(label) + " facet contains duplicate node IDs";
                return false;
            }
        }
        if (!ctx.mesh.magnetic_node_mask.empty() &&
            ctx.mesh.magnetic_node_mask[node] == 0u) {
            error = std::string(label) + " facet attaches to a nonmagnetic node";
            return false;
        }
        if (node >= ms_weighted_node_volumes.size() ||
            !std::isfinite(ms_weighted_node_volumes[node]) ||
            ms_weighted_node_volumes[node] <= 0.0) {
            error = std::string(label) + " facet node has non-positive Ms-weighted nodal volume";
            return false;
        }
    }
    return true;
}

bool configure_interlayer_exchange(
    Context &ctx,
    const fullmag_fem_mtj_interlayer_coupling_desc_v1 *terms,
    uint64_t term_count,
    const std::vector<double> &ms_weighted_node_volumes,
    std::string &error,
    uint64_t quadrature_count,
    const double *quadrature_j1,
    const double *quadrature_j2)
{
    const bool mapped = quadrature_j1 != nullptr || quadrature_j2 != nullptr || quadrature_count != 0u;
    if (mapped && (quadrature_j1 == nullptr || quadrature_j2 == nullptr ||
                   quadrature_count == 0u || term_count == 0u)) {
        error = "interlayer_exchange quadrature coefficients require both arrays and at least one pair";
        return false;
    }
    if (term_count != 0u && terms == nullptr) {
        error = "interlayer_exchange term_count > 0 requires non-null terms pointer";
        return false;
    }
    if (mapped) {
        uint64_t expected = 0u;
        for (uint64_t t = 0; t < term_count; ++t) {
            if (terms[t].pair_count > (std::numeric_limits<uint64_t>::max() - expected) / 6u) {
                error = "interlayer_exchange quadrature count overflow";
                return false;
            }
            expected += 6u * terms[t].pair_count;
        }
        if (expected != quadrature_count || expected > std::numeric_limits<size_t>::max() / sizeof(double)) {
            error = "interlayer_exchange quadrature count mismatch";
            return false;
        }
    }

    ctx.interlayer_exchange.enabled = false;
    ctx.interlayer_exchange.facet_pairs.clear();
    ctx.interlayer_exchange.h_xyz.clear();
    ctx.interlayer_exchange.energy_joules = 0.0;
    ctx.interlayer_exchange.max_field_apm = 0.0;
    ctx.interlayer_exchange.ms_weighted_node_volumes = ms_weighted_node_volumes;
    ctx.interlayer_exchange.gpu.reset();
    ctx.interlayer_exchange.coefficient_fingerprint = 0u;
    ++ctx.interlayer_exchange.config_revision;

    if (term_count == 0u) {
        return true;
    }
    if (terms == nullptr) {
        error = "interlayer_exchange term_count > 0 requires non-null terms pointer";
        return false;
    }

    std::vector<InterlayerExchangeFacetPair> flattened;
    size_t quadrature_index = 0u;
    uint64_t coefficient_fingerprint = 0x71d67fffad92c3e1ULL;
    for (uint64_t t = 0; t < term_count; ++t) {
        const auto &desc = terms[t];
        if (!validate_mtj_abi_prefix_v1(
                desc.prefix,
                FULLMAG_FEM_MTJ_INTERLAYER_COUPLING_DESC_V1_MIN_SIZE_V1,
                FULLMAG_MTJ_KNOWN_FEATURES_V1,
                "interlayer_exchange descriptor",
                error)) {
            return false;
        }
        if (!mapped && (!std::isfinite(desc.j1_j_per_m2) || !std::isfinite(desc.j2_j_per_m2))) {
            error = "interlayer_exchange J1/J2 must be finite";
            return false;
        }
        if (desc.pair_count == 0u ||
            desc.pair_count > std::numeric_limits<uint64_t>::max() / 3u ||
            desc.pair_count > std::numeric_limits<size_t>::max() - flattened.size() ||
            desc.minus_nodes == nullptr || desc.plus_nodes == nullptr ||
            desc.minus_nodes_len != desc.pair_count * 3u ||
            desc.plus_nodes_len != desc.pair_count * 3u) {
            error = "interlayer_exchange facet pair descriptor spans are invalid";
            return false;
        }
        if (desc.facet_areas_m2 != nullptr && desc.facet_areas_m2_len != desc.pair_count) {
            error = "interlayer_exchange facet_areas_m2_len mismatch";
            return false;
        }

        std::unordered_set<uint32_t> minus_vertex_set;
        std::unordered_set<uint32_t> plus_vertex_set;
        flattened.reserve(flattened.size() + static_cast<size_t>(desc.pair_count));
        for (uint64_t p = 0; p < desc.pair_count; ++p) {
            const std::array<uint32_t, 3> minus_tri{
                desc.minus_nodes[3u * p + 0u],
                desc.minus_nodes[3u * p + 1u],
                desc.minus_nodes[3u * p + 2u],
            };
            const std::array<uint32_t, 3> plus_tri{
                desc.plus_nodes[3u * p + 0u],
                desc.plus_nodes[3u * p + 1u],
                desc.plus_nodes[3u * p + 2u],
            };
            if (!mtj_validate_active_facet_nodes(
                    ctx, minus_tri, ms_weighted_node_volumes, "interlayer_exchange minus", error) ||
                !mtj_validate_active_facet_nodes(
                    ctx, plus_tri, ms_weighted_node_volumes, "interlayer_exchange plus", error)) {
                return false;
            }
            for (uint32_t n : minus_tri) {
                minus_vertex_set.insert(n);
            }
            for (uint32_t n : plus_tri) {
                plus_vertex_set.insert(n);
            }
            const double area_minus = mtj_triangle_area_from_nodes(ctx.mesh.nodes_xyz, minus_tri);
            const double area_plus = mtj_triangle_area_from_nodes(ctx.mesh.nodes_xyz, plus_tri);
            if (!std::isfinite(area_minus) || area_minus <= 0.0 ||
                !std::isfinite(area_plus) || area_plus <= 0.0) {
                error = "interlayer_exchange triangle facet has zero or non-finite area";
                return false;
            }
            const double area_sym = 0.5 * (area_minus + area_plus);
            if (desc.facet_areas_m2 != nullptr) {
                const double claimed = desc.facet_areas_m2[p];
                const double lo = 0.5 * std::min(area_minus, area_plus);
                const double hi = 1.5 * std::max(area_minus, area_plus);
                if (!std::isfinite(claimed) || claimed <= 0.0 || claimed < lo || claimed > hi) {
                    error = "interlayer_exchange supplied facet area disagrees with vertex geometry";
                    return false;
                }
            }
            InterlayerExchangeFacetPair pair{};
            pair.minus_nodes = minus_tri;
            pair.plus_nodes = plus_tri;
            pair.area_m2 = area_sym;
            for (size_t q = 0; q < 6u; ++q) {
                const double j1 = mapped ? quadrature_j1[quadrature_index] : desc.j1_j_per_m2;
                const double j2 = mapped ? quadrature_j2[quadrature_index] : desc.j2_j_per_m2;
                if (!std::isfinite(j1) || !std::isfinite(j2)) {
                    error = "interlayer_exchange quadrature J1/J2 must be finite";
                    return false;
                }
                pair.j1_j_per_m2[q] = j1;
                pair.j2_j_per_m2[q] = j2;
                coefficient_fingerprint = mix_iec_coefficient(coefficient_fingerprint, j1);
                coefficient_fingerprint = mix_iec_coefficient(coefficient_fingerprint, j2);
                ++quadrature_index;
            }
            flattened.push_back(pair);
        }
        // Reject RKKY coupling across shared-node touching_conformal interfaces.
        for (uint32_t node : minus_vertex_set) {
            if (plus_vertex_set.find(node) != plus_vertex_set.end()) {
                error = "interlayer_exchange is forbidden across conformal shared vertices; use spacer_coupled or split interface";
                return false;
            }
        }
    }

    ctx.interlayer_exchange.facet_pairs = std::move(flattened);
    ctx.interlayer_exchange.coefficient_fingerprint = coefficient_fingerprint;
    ctx.interlayer_exchange.enabled = true;
    ctx.interlayer_exchange.h_xyz.assign(static_cast<size_t>(ctx.mesh.n_nodes) * 3u, 0.0);
    return true;
}

bool compute_interlayer_exchange_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_iec_xyz,
    double &energy_joules,
    std::string &error)
{
    energy_joules = 0.0;
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t dof_len = n_nodes * 3u;
    h_iec_xyz.assign(dof_len, 0.0);
    if (!ctx.interlayer_exchange.enabled || ctx.interlayer_exchange.facet_pairs.empty()) {
        ctx.interlayer_exchange.energy_joules = 0.0;
        ctx.interlayer_exchange.max_field_apm = 0.0;
        return true;
    }
    if (m_xyz.size() != dof_len ||
        ctx.interlayer_exchange.ms_weighted_node_volumes.size() != n_nodes) {
        error = "interlayer_exchange state/mass extent mismatch";
        return false;
    }

    std::vector<double> residual_xyz(dof_len, 0.0);
    double energy = 0.0;

    for (const auto &pair : ctx.interlayer_exchange.facet_pairs) {
        const double area = pair.area_m2;
        for (size_t q = 0; q < 6u; ++q) {
            const double j1 = pair.j1_j_per_m2[q];
            const double j2 = pair.j2_j_per_m2[q];
            const auto &lam = kMtjTri3Dunavant6Bary[q];
            const double wq = area * kMtjTri3Dunavant6Weights[q];

            double m1[3] = {0.0, 0.0, 0.0};
            double m2[3] = {0.0, 0.0, 0.0};
            for (size_t a = 0; a < 3u; ++a) {
                const size_t u_base = static_cast<size_t>(pair.minus_nodes[a]) * 3u;
                const size_t v_base = static_cast<size_t>(pair.plus_nodes[a]) * 3u;
                const double na = lam[a];
                for (size_t c = 0; c < 3u; ++c) {
                    m1[c] += na * m_xyz[u_base + c];
                    m2[c] += na * m_xyz[v_base + c];
                }
            }
            const double c_dot = m1[0] * m2[0] + m1[1] * m2[1] + m1[2] * m2[2];
            energy -= wq * (j1 * c_dot + j2 * c_dot * c_dot);
            const double coeff = wq * (j1 + 2.0 * j2 * c_dot);
            for (size_t a = 0; a < 3u; ++a) {
                const size_t u_base = static_cast<size_t>(pair.minus_nodes[a]) * 3u;
                const size_t v_base = static_cast<size_t>(pair.plus_nodes[a]) * 3u;
                const double scale = coeff * lam[a];
                for (size_t c = 0; c < 3u; ++c) {
                    residual_xyz[u_base + c] += scale * m2[c];
                    residual_xyz[v_base + c] += scale * m1[c];
                }
            }
        }
    }

    double max_h = 0.0;
    for (size_t i = 0; i < n_nodes; ++i) {
        if (!ctx.mesh.magnetic_node_mask.empty() && ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const double w_ms = ctx.interlayer_exchange.ms_weighted_node_volumes[i];
        if (w_ms <= 0.0) {
            continue;
        }
        const double inv_denom = 1.0 / (kMu0 * w_ms);
        const size_t b = i * 3u;
        const double hx = residual_xyz[b + 0u] * inv_denom;
        const double hy = residual_xyz[b + 1u] * inv_denom;
        const double hz = residual_xyz[b + 2u] * inv_denom;
        h_iec_xyz[b + 0u] = hx;
        h_iec_xyz[b + 1u] = hy;
        h_iec_xyz[b + 2u] = hz;
        max_h = std::max(max_h, std::sqrt(hx * hx + hy * hy + hz * hz));
    }

    energy_joules = energy;
    ctx.interlayer_exchange.energy_joules = energy;
    ctx.interlayer_exchange.max_field_apm = max_h;
    return true;
}

MtjDirectEnergyDifference interlayer_exchange_energy_difference(
    const Context &ctx,
    const std::vector<double> &current_m_xyz,
    const std::vector<double> &trial_m_xyz)
{
    MtjDirectEnergyDifference diff{};
    if (!ctx.interlayer_exchange.enabled || ctx.interlayer_exchange.facet_pairs.empty()) {
        return diff;
    }
    const size_t dof_len = static_cast<size_t>(ctx.mesh.n_nodes) * 3u;
    if (current_m_xyz.size() != dof_len || trial_m_xyz.size() != dof_len) {
        diff.delta_joules = diff.absolute_term_sum_joules =
            std::numeric_limits<double>::quiet_NaN();
        return diff;
    }

    for (const auto &pair : ctx.interlayer_exchange.facet_pairs) {
        const double area = pair.area_m2;
        for (size_t q = 0; q < 6u; ++q) {
            const double j1 = pair.j1_j_per_m2[q];
            const double j2 = pair.j2_j_per_m2[q];
            const auto &lam = kMtjTri3Dunavant6Bary[q];
            const double wq = area * kMtjTri3Dunavant6Weights[q];

            double m1_b[3] = {0.0, 0.0, 0.0};
            double m2_b[3] = {0.0, 0.0, 0.0};
            double m1_t[3] = {0.0, 0.0, 0.0};
            double m2_t[3] = {0.0, 0.0, 0.0};
            double dm1[3] = {0.0, 0.0, 0.0};
            double dm2[3] = {0.0, 0.0, 0.0};
            for (size_t a = 0; a < 3u; ++a) {
                const size_t u_base = static_cast<size_t>(pair.minus_nodes[a]) * 3u;
                const size_t v_base = static_cast<size_t>(pair.plus_nodes[a]) * 3u;
                const double na = lam[a];
                for (size_t c = 0; c < 3u; ++c) {
                    const double u_b = current_m_xyz[u_base + c];
                    const double u_t = trial_m_xyz[u_base + c];
                    const double v_b = current_m_xyz[v_base + c];
                    const double v_t = trial_m_xyz[v_base + c];
                    m1_b[c] += na * u_b;
                    m2_b[c] += na * v_b;
                    m1_t[c] += na * u_t;
                    m2_t[c] += na * v_t;
                    dm1[c] += na * (u_t - u_b);
                    dm2[c] += na * (v_t - v_b);
                }
            }
            const double c_base = m1_b[0] * m2_b[0] + m1_b[1] * m2_b[1] + m1_b[2] * m2_b[2];
            const double c_trial = m1_t[0] * m2_t[0] + m1_t[1] * m2_t[1] + m1_t[2] * m2_t[2];
            const double dc =
                (dm1[0] * m2_t[0] + dm1[1] * m2_t[1] + dm1[2] * m2_t[2]) +
                (m1_b[0] * dm2[0] + m1_b[1] * dm2[1] + m1_b[2] * dm2[2]);
            const double term = -wq * (j1 + j2 * (c_trial + c_base)) * dc;
            diff.delta_joules += term;
            diff.absolute_term_sum_joules += std::abs(term);
            diff.scalar_term_count += 16u;
        }
    }
    return diff;
}

} // namespace fullmag::fem
