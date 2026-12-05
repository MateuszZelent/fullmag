#include "cpu/mfem/interactions/interfacial_anisotropy.hpp"

#include "context.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag::fem {

namespace {

double effective_ks_for_facet(
    const InterfacialAnisotropyRuntimeState &state,
    size_t facet_index,
    const InterfacialAnisotropyFacet &facet)
{
    double delta_phi = facet.static_delta_phi_v;
    if (state.barrier_voltage_view.host_delta_phi != nullptr &&
        facet.xi_over_t_j_per_vm2 != 0.0) {
        if (state.barrier_voltage_view.facet_count == state.facets.size()) {
            delta_phi = state.barrier_voltage_view.host_delta_phi[facet_index];
        } else if (facet.dynamic_voltage_index >= 0 &&
                   static_cast<uint64_t>(facet.dynamic_voltage_index) <
                       state.barrier_voltage_view.facet_count) {
            delta_phi = state.barrier_voltage_view.host_delta_phi[facet.dynamic_voltage_index];
        }
    }
    return facet.ks0_j_per_m2 + facet.xi_over_t_j_per_vm2 * delta_phi;
}

} // namespace

bool configure_interfacial_anisotropy(
    Context &ctx,
    const fullmag_fem_mtj_interfacial_anisotropy_desc_v1 *terms,
    uint64_t term_count,
    const std::vector<double> &ms_weighted_node_volumes,
    const fullmag_fem_mtj_barrier_voltage_view_v1 *voltage_view,
    std::string &error)
{
    ctx.interfacial_anisotropy.enabled = false;
    ctx.interfacial_anisotropy.m_dependent_nonvariational = false;
    ctx.interfacial_anisotropy.facets.clear();
    ctx.interfacial_anisotropy.vcma_facet_count = 0;
    ctx.interfacial_anisotropy.barrier_voltage_view = {};
    ctx.interfacial_anisotropy.h_xyz.clear();
    ctx.interfacial_anisotropy.energy_joules = 0.0;
    ctx.interfacial_anisotropy.max_field_apm = 0.0;
    ctx.interfacial_anisotropy.ms_weighted_node_volumes = ms_weighted_node_volumes;
    ctx.interfacial_anisotropy.gpu.reset();
    ++ctx.interfacial_anisotropy.config_revision;

    if (term_count == 0u) {
        return true;
    }
    if (terms == nullptr) {
        error = "interfacial_anisotropy term_count > 0 requires non-null terms pointer";
        return false;
    }

    std::vector<InterfacialAnisotropyFacet> flattened;
    bool nonvariational = false;
    for (uint64_t t = 0; t < term_count; ++t) {
        const auto &desc = terms[t];
        if (!validate_mtj_abi_prefix_v1(
                desc.prefix,
                FULLMAG_FEM_MTJ_INTERFACIAL_ANISOTROPY_DESC_V1_MIN_SIZE_V1,
                FULLMAG_MTJ_KNOWN_FEATURES_V1,
                "interfacial_anisotropy descriptor",
                error)) {
            return false;
        }
        if (!std::isfinite(desc.ks0_j_per_m2) || !std::isfinite(desc.xi_vcma_j_per_vm)) {
            error = "interfacial_anisotropy Ks0/xi_VCMA must be finite";
            return false;
        }
        double xi_over_t = 0.0;
        if (desc.xi_vcma_j_per_vm != 0.0) {
            if (!std::isfinite(desc.barrier_thickness_m) || desc.barrier_thickness_m <= 0.0) {
                error = "interfacial_anisotropy nonzero VCMA requires positive barrier_thickness_m";
                return false;
            }
            xi_over_t = desc.xi_vcma_j_per_vm / desc.barrier_thickness_m;
        }
        const double nx = desc.normal[0];
        const double ny = desc.normal[1];
        const double nz = desc.normal[2];
        const double nnorm = std::sqrt(nx * nx + ny * ny + nz * nz);
        if (!std::isfinite(nx) || !std::isfinite(ny) || !std::isfinite(nz) ||
            !std::isfinite(nnorm) || nnorm <= 1.0e-15) {
            error = "interfacial_anisotropy normal must be finite and non-zero";
            return false;
        }
        const std::array<double, 3> n_hat{nx / nnorm, ny / nnorm, nz / nnorm};
        if (desc.facet_count == 0u || desc.facet_nodes == nullptr ||
            desc.facet_nodes_len != desc.facet_count * 3u) {
            error = "interfacial_anisotropy facet descriptor spans are invalid";
            return false;
        }
        if (desc.facet_areas_m2 != nullptr && desc.facet_areas_m2_len != desc.facet_count) {
            error = "interfacial_anisotropy facet_areas_m2_len mismatch";
            return false;
        }
        if (desc.static_delta_phi_len != 0u &&
            (desc.static_delta_phi_per_facet == nullptr ||
             (desc.static_delta_phi_len != 1u &&
              desc.static_delta_phi_len != desc.facet_count))) {
            error = "interfacial_anisotropy static_delta_phi_len must be 0, 1, or facet_count";
            return false;
        }
        nonvariational = nonvariational || (desc.m_dependent_nonvariational != 0);

        flattened.reserve(flattened.size() + static_cast<size_t>(desc.facet_count));
        for (uint64_t f = 0; f < desc.facet_count; ++f) {
            const std::array<uint32_t, 3> tri{
                desc.facet_nodes[3u * f + 0u],
                desc.facet_nodes[3u * f + 1u],
                desc.facet_nodes[3u * f + 2u],
            };
            if (!mtj_validate_active_facet_nodes(
                    ctx, tri, ms_weighted_node_volumes, "interfacial_anisotropy", error)) {
                return false;
            }
            const double area = mtj_triangle_area_from_nodes(ctx.mesh.nodes_xyz, tri);
            if (!std::isfinite(area) || area <= 0.0) {
                error = "interfacial_anisotropy triangle facet has zero or non-finite area";
                return false;
            }
            if (desc.facet_areas_m2 != nullptr) {
                const double claimed = desc.facet_areas_m2[f];
                if (!std::isfinite(claimed) || claimed <= 0.0 ||
                    std::abs(claimed - area) > 1.0e-4 * std::max(1.0e-30, area)) {
                    error = "interfacial_anisotropy supplied facet area disagrees with vertex geometry";
                    return false;
                }
            }
            double static_dphi = 0.0;
            if (desc.static_delta_phi_len == 1u) {
                static_dphi = desc.static_delta_phi_per_facet[0];
            } else if (desc.static_delta_phi_len == desc.facet_count) {
                static_dphi = desc.static_delta_phi_per_facet[f];
            }
            if (!std::isfinite(static_dphi)) {
                error = "interfacial_anisotropy static_delta_phi contains NaN/Inf";
                return false;
            }
            const int32_t dyn_idx = (xi_over_t != 0.0)
                ? static_cast<int32_t>(ctx.interfacial_anisotropy.vcma_facet_count++)
                : -1;
            flattened.push_back(InterfacialAnisotropyFacet{
                tri,
                n_hat,
                desc.ks0_j_per_m2,
                xi_over_t,
                static_dphi,
                area,
                dyn_idx,
            });
        }
    }

    ctx.interfacial_anisotropy.facets = std::move(flattened);
    ctx.interfacial_anisotropy.enabled = true;
    ctx.interfacial_anisotropy.m_dependent_nonvariational = nonvariational;
    ctx.interfacial_anisotropy.h_xyz.assign(static_cast<size_t>(ctx.mesh.n_nodes) * 3u, 0.0);

    if (voltage_view != nullptr) {
        if (!set_interfacial_anisotropy_barrier_voltage_view(ctx, voltage_view, error)) {
            return false;
        }
    }
    return true;
}

bool set_interfacial_anisotropy_barrier_voltage_view(
    Context &ctx,
    const fullmag_fem_mtj_barrier_voltage_view_v1 *view,
    std::string &error)
{
    if (view == nullptr) {
        ctx.interfacial_anisotropy.barrier_voltage_view = {};
        return true;
    }
    if (!validate_mtj_abi_prefix_v1(
            view->prefix,
            FULLMAG_FEM_MTJ_BARRIER_VOLTAGE_VIEW_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "barrier_voltage_view",
            error)) {
        return false;
    }
    if (view->facet_count != 0u &&
        view->facet_count != ctx.interfacial_anisotropy.facets.size() &&
        view->facet_count != ctx.interfacial_anisotropy.vcma_facet_count) {
        error = "barrier_voltage_view facet_count does not match interfacial_anisotropy or VCMA facet count";
        return false;
    }
    if (view->facet_count != 0u &&
        view->host_delta_phi_per_facet == nullptr &&
        view->device_delta_phi_per_facet == nullptr) {
        error = "barrier_voltage_view with non-zero facet_count requires host or device voltage buffer";
        return false;
    }
    if (view->host_delta_phi_per_facet != nullptr) {
        for (uint64_t f = 0; f < view->facet_count; ++f) {
            if (!std::isfinite(view->host_delta_phi_per_facet[f])) {
                error = "barrier_voltage_view host_delta_phi_per_facet contains NaN/Inf";
                return false;
            }
        }
    }

    ctx.interfacial_anisotropy.barrier_voltage_view = BarrierVoltageView{
        view->host_delta_phi_per_facet,
        view->device_delta_phi_per_facet,
        view->facet_count,
        view->revision,
        view->m_dependent_nonvariational != 0,
    };
    if (view->m_dependent_nonvariational != 0) {
        ctx.interfacial_anisotropy.m_dependent_nonvariational = true;
    }
    return true;
}

bool compute_interfacial_anisotropy_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &h_ipma_xyz,
    double &energy_joules,
    std::string &error)
{
    energy_joules = 0.0;
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t dof_len = n_nodes * 3u;
    h_ipma_xyz.assign(dof_len, 0.0);
    if (!ctx.interfacial_anisotropy.enabled || ctx.interfacial_anisotropy.facets.empty()) {
        ctx.interfacial_anisotropy.energy_joules = 0.0;
        ctx.interfacial_anisotropy.max_field_apm = 0.0;
        return true;
    }
    if (m_xyz.size() != dof_len ||
        ctx.interfacial_anisotropy.ms_weighted_node_volumes.size() != n_nodes) {
        error = "interfacial_anisotropy state/mass extent mismatch";
        return false;
    }
    if (ctx.interfacial_anisotropy.barrier_voltage_view.host_delta_phi != nullptr &&
        ctx.interfacial_anisotropy.barrier_voltage_view.facet_count !=
            ctx.interfacial_anisotropy.facets.size() &&
        ctx.interfacial_anisotropy.barrier_voltage_view.facet_count !=
            ctx.interfacial_anisotropy.vcma_facet_count) {
        error = "interfacial_anisotropy BarrierVoltageView facet_count mismatch";
        return false;
    }

    std::vector<double> residual_xyz(dof_len, 0.0);
    double energy = 0.0;

    for (size_t f = 0; f < ctx.interfacial_anisotropy.facets.size(); ++f) {
        const auto &facet = ctx.interfacial_anisotropy.facets[f];
        const double ks_eff = effective_ks_for_facet(ctx.interfacial_anisotropy, f, facet);
        if (!std::isfinite(ks_eff)) {
            error = "interfacial_anisotropy effective Ks is non-finite";
            return false;
        }
        const auto &n = facet.normal_unit;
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
            const double p = mq[0] * n[0] + mq[1] * n[1] + mq[2] * n[2];
            energy -= wq * ks_eff * p * p;
            const double coeff = wq * (2.0 * ks_eff * p);
            for (size_t a = 0; a < 3u; ++a) {
                const size_t base = static_cast<size_t>(facet.nodes[a]) * 3u;
                const double scale = coeff * lam[a];
                residual_xyz[base + 0u] += scale * n[0];
                residual_xyz[base + 1u] += scale * n[1];
                residual_xyz[base + 2u] += scale * n[2];
            }
        }
    }

    double max_h = 0.0;
    for (size_t i = 0; i < n_nodes; ++i) {
        if (!ctx.mesh.magnetic_node_mask.empty() && ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const double w_ms = ctx.interfacial_anisotropy.ms_weighted_node_volumes[i];
        if (w_ms <= 0.0) {
            continue;
        }
        const double inv_denom = 1.0 / (kMu0 * w_ms);
        const size_t b = i * 3u;
        const double hx = residual_xyz[b + 0u] * inv_denom;
        const double hy = residual_xyz[b + 1u] * inv_denom;
        const double hz = residual_xyz[b + 2u] * inv_denom;
        h_ipma_xyz[b + 0u] = hx;
        h_ipma_xyz[b + 1u] = hy;
        h_ipma_xyz[b + 2u] = hz;
        max_h = std::max(max_h, std::sqrt(hx * hx + hy * hy + hz * hz));
    }

    energy_joules = energy;
    ctx.interfacial_anisotropy.energy_joules = energy;
    ctx.interfacial_anisotropy.max_field_apm = max_h;
    return true;
}

MtjDirectEnergyDifference interfacial_anisotropy_energy_difference(
    const Context &ctx,
    const std::vector<double> &current_m_xyz,
    const std::vector<double> &trial_m_xyz)
{
    MtjDirectEnergyDifference diff{};
    if (!ctx.interfacial_anisotropy.enabled || ctx.interfacial_anisotropy.facets.empty()) {
        return diff;
    }
    if (ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        diff.delta_joules = diff.absolute_term_sum_joules =
            std::numeric_limits<double>::quiet_NaN();
        return diff;
    }
    const size_t dof_len = static_cast<size_t>(ctx.mesh.n_nodes) * 3u;
    if (current_m_xyz.size() != dof_len || trial_m_xyz.size() != dof_len) {
        diff.delta_joules = diff.absolute_term_sum_joules =
            std::numeric_limits<double>::quiet_NaN();
        return diff;
    }

    for (size_t f = 0; f < ctx.interfacial_anisotropy.facets.size(); ++f) {
        const auto &facet = ctx.interfacial_anisotropy.facets[f];
        const double ks_eff = effective_ks_for_facet(ctx.interfacial_anisotropy, f, facet);
        const auto &n = facet.normal_unit;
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
            const double pb = mb[0] * n[0] + mb[1] * n[1] + mb[2] * n[2];
            const double pt = mt[0] * n[0] + mt[1] * n[1] + mt[2] * n[2];
            const double dp = dm[0] * n[0] + dm[1] * n[1] + dm[2] * n[2];
            const double term = -wq * ks_eff * (pt + pb) * dp;
            diff.delta_joules += term;
            diff.absolute_term_sum_joules += std::abs(term);
            diff.scalar_term_count += 8u;
        }
    }
    return diff;
}

} // namespace fullmag::fem
