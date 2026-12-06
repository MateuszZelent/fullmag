#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"

#include "context.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/transport/tunnel_barrier_conductance.hpp"

#if FULLMAG_HAS_MFEM_STACK

#include "core/fem_marker_map.hpp"
#include "cpu/mfem/common/sparse_linear_solver.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "gpu/cuda/integrators/rk/rk_rhs_runtime.hpp"
#include "gpu/cuda/transport/tunnel_barrier_robin_gpu.hpp"

#include <mfem.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace fullmag::fem::transport {
namespace {

class ElementConductivityCoefficient final : public mfem::Coefficient {
public:
    ElementConductivityCoefficient(const double *element_sigma_spm, uint64_t element_count) noexcept
        : sigma_(element_sigma_spm), element_count_(element_count)
    {
    }

    mfem::real_t Eval(mfem::ElementTransformation &T, const mfem::IntegrationPoint &) override
    {
        if (T.ElementNo < 0 || static_cast<uint64_t>(T.ElementNo) >= element_count_) {
            return 0.0;
        }
        return sigma_[static_cast<size_t>(T.ElementNo)];
    }

private:
    const double *sigma_ = nullptr;
    uint64_t element_count_ = 0u;
};

struct Tri7Quadrature {
    std::array<std::array<double, 3>, 7> bary{};
    std::array<double, 7> weights{};
};

Tri7Quadrature make_tri7_quadrature() noexcept
{
    const double s15 = std::sqrt(15.0);
    const double a1 = (6.0 - s15) / 21.0;
    const double b1 = 1.0 - 2.0 * a1;
    const double w1 = (155.0 - s15) / 1200.0;
    const double a2 = (6.0 + s15) / 21.0;
    const double b2 = 1.0 - 2.0 * a2;
    const double w2 = (155.0 + s15) / 1200.0;
    const double w0 = 9.0 / 40.0;

    Tri7Quadrature q{};
    q.bary = {{
        {1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0},
        {a1, a1, b1},
        {a1, b1, a1},
        {b1, a1, a1},
        {a2, a2, b2},
        {a2, b2, a2},
        {b2, a2, a2},
    }};
    q.weights = {w0, w1, w1, w1, w2, w2, w2};
    return q;
}

double triangle_area_from_xyz(
    const std::vector<double> &nodes_xyz,
    const std::array<uint32_t, 3> &tri) noexcept
{
    const auto pt = [&nodes_xyz](uint32_t idx) -> std::array<double, 3> {
        const size_t b = static_cast<size_t>(idx) * 3u;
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

struct RobinIntegrals {
    double current_a = 0.0;
    double mean_delta_phi_v = 0.0;
    double max_abs_delta_phi_v = 0.0;
};

struct VolumetricBarrierElement {
    uint32_t elem_idx = 0u;
    uint32_t facet_idx = 0u;
    std::array<uint32_t, 6> dofs{};
    std::array<double, 36> k_unit{};
    std::array<double, 6> flux_vec{};
};

inline void compute_facet_cos_theta_and_dphi(
    size_t f,
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    const std::vector<double> &unit_m_xyz,
    const double *potential_v_or_null,
    double &out_cos_theta,
    double &out_delta_phi) noexcept
{
    const auto &m_tri = minus_facets[f];
    const auto &p_tri = plus_facets[f];
    std::array<double, 3> mm{{0.0, 0.0, 0.0}};
    std::array<double, 3> mp{{0.0, 0.0, 0.0}};
    double phi_m = 0.0;
    double phi_p = 0.0;
    for (size_t a = 0u; a < 3u; ++a) {
        const size_t mb = static_cast<size_t>(m_tri[a]) * 3u;
        const size_t pb = static_cast<size_t>(p_tri[a]) * 3u;
        for (size_t c = 0u; c < 3u; ++c) {
            mm[c] += unit_m_xyz[mb + c];
            mp[c] += unit_m_xyz[pb + c];
        }
        if (potential_v_or_null != nullptr) {
            phi_m += potential_v_or_null[static_cast<size_t>(m_tri[a])];
            phi_p += potential_v_or_null[static_cast<size_t>(p_tri[a])];
        }
    }
    const double norm_m = std::sqrt(mm[0] * mm[0] + mm[1] * mm[1] + mm[2] * mm[2]);
    const double norm_p = std::sqrt(mp[0] * mp[0] + mp[1] * mp[1] + mp[2] * mp[2]);
    double cos_theta = 1.0;
    if (norm_m > 1.0e-15 && norm_p > 1.0e-15) {
        cos_theta =
            (mm[0] * mp[0] + mm[1] * mp[1] + mm[2] * mp[2]) / (norm_m * norm_p);
    }
    out_cos_theta = std::clamp(cos_theta, -1.0, 1.0);
    out_delta_phi = (potential_v_or_null != nullptr) ? ((phi_m - phi_p) / 3.0) : 0.0;
}

void assemble_volumetric_2b_terms(
    uint32_t n_nodes,
    const std::vector<bool> &active_dof,
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    const std::vector<double> &facet_areas,
    double total_area,
    double barrier_thickness_m,
    const std::vector<VolumetricBarrierElement> &bar_elems,
    const std::vector<double> &unit_m_xyz,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    const mfem::Vector *phi_or_null,
    bool assemble_matrix,
    mfem::Vector *residual_out,
    mfem::SparseMatrix *matrix_out,
    RobinIntegrals &integrals)
{
    integrals = {};
    if (residual_out != nullptr) {
        *residual_out = 0.0;
    }
    if (assemble_matrix && matrix_out != nullptr) {
        for (uint32_t d = 0u; d < n_nodes; ++d) {
            if (!active_dof[d]) {
                matrix_out->Add(static_cast<int>(d), static_cast<int>(d), 1.0);
            }
        }
    }

    const size_t n_facets = minus_facets.size();
    std::vector<double> facet_sigma_eff(n_facets, 0.0);
    std::vector<double> facet_sigma_jac(n_facets, 0.0);
    const double *phi_ptr = (phi_or_null != nullptr) ? phi_or_null->HostRead() : nullptr;
    double weighted_delta_phi_sum = 0.0;

    for (size_t f = 0u; f < n_facets; ++f) {
        double cos_theta = 1.0;
        double delta_phi = 0.0;
        compute_facet_cos_theta_and_dphi(
            f, minus_facets, plus_facets, unit_m_xyz, phi_ptr, cos_theta, delta_phi);
        const BdrConductanceEval bdr = eval_bdr_conductance(
            barrier.g_p_s_per_m2,
            barrier.g_ap_s_per_m2,
            barrier.v_half_v,
            barrier.bdr_c1_p_per_v,
            barrier.bdr_c2_p_per_v2,
            barrier.bdr_c1_ap_per_v,
            barrier.bdr_c2_ap_per_v2,
            cos_theta,
            delta_phi);
        facet_sigma_eff[f] = barrier_thickness_m * bdr.g_chord;
        const double g_jac =
            (std::isfinite(bdr.g_diff) && bdr.g_diff > 0.0) ? bdr.g_diff : bdr.g_chord;
        facet_sigma_jac[f] = barrier_thickness_m * g_jac;
        if (phi_ptr != nullptr) {
            weighted_delta_phi_sum += facet_areas[f] * delta_phi;
            integrals.max_abs_delta_phi_v =
                std::max(integrals.max_abs_delta_phi_v, std::abs(delta_phi));
        }
    }

    for (const auto &el : bar_elems) {
        const double sigma_eff = facet_sigma_eff[el.facet_idx];
        const double sigma_jac = facet_sigma_jac[el.facet_idx];
        if (phi_ptr != nullptr && residual_out != nullptr) {
            double phi_e[6]{};
            for (int a = 0; a < 6; ++a) {
                phi_e[a] = phi_ptr[static_cast<size_t>(el.dofs[a])];
            }
            double i_e = 0.0;
            for (int a = 0; a < 6; ++a) {
                double k_phi_a = 0.0;
                for (int b = 0; b < 6; ++b) {
                    k_phi_a += el.k_unit[static_cast<size_t>(a * 6 + b)] * phi_e[b];
                }
                (*residual_out)[static_cast<int>(el.dofs[a])] += sigma_eff * k_phi_a;
                i_e += el.flux_vec[a] * phi_e[a];
            }
            integrals.current_a += sigma_eff * i_e;
        }
        if (assemble_matrix && matrix_out != nullptr) {
            for (int a = 0; a < 6; ++a) {
                for (int b = 0; b < 6; ++b) {
                    matrix_out->Add(
                        static_cast<int>(el.dofs[a]),
                        static_cast<int>(el.dofs[b]),
                        sigma_jac * el.k_unit[static_cast<size_t>(a * 6 + b)]);
                }
            }
        }
    }

    if (assemble_matrix && matrix_out != nullptr) {
        matrix_out->Finalize();
    }
    if (total_area > 0.0) {
        integrals.mean_delta_phi_v = weighted_delta_phi_sum / total_area;
    }
}

double assemble_volumetric_2b_tangent_conductance(
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    double barrier_thickness_m,
    const std::vector<VolumetricBarrierElement> &bar_elems,
    const std::vector<double> &unit_m_xyz,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    const mfem::Vector *phi_or_null,
    const mfem::Vector &psi) noexcept
{
    const size_t n_facets = minus_facets.size();
    std::vector<double> facet_sigma_jac(n_facets, 0.0);
    const double *phi_ptr = (phi_or_null != nullptr) ? phi_or_null->HostRead() : nullptr;
    for (size_t f = 0u; f < n_facets; ++f) {
        double cos_theta = 1.0;
        double delta_phi = 0.0;
        compute_facet_cos_theta_and_dphi(
            f, minus_facets, plus_facets, unit_m_xyz, phi_ptr, cos_theta, delta_phi);
        const BdrConductanceEval bdr = eval_bdr_conductance(
            barrier.g_p_s_per_m2,
            barrier.g_ap_s_per_m2,
            barrier.v_half_v,
            barrier.bdr_c1_p_per_v,
            barrier.bdr_c2_p_per_v2,
            barrier.bdr_c1_ap_per_v,
            barrier.bdr_c2_ap_per_v2,
            cos_theta,
            delta_phi);
        const double g_jac =
            (std::isfinite(bdr.g_diff) && bdr.g_diff > 0.0) ? bdr.g_diff : bdr.g_chord;
        facet_sigma_jac[f] = barrier_thickness_m * g_jac;
    }

    const double *psi_ptr = psi.HostRead();
    double g_tan = 0.0;
    for (const auto &el : bar_elems) {
        const double sigma_jac = facet_sigma_jac[el.facet_idx];
        double dot = 0.0;
        for (int a = 0; a < 6; ++a) {
            dot += el.flux_vec[a] * psi_ptr[static_cast<size_t>(el.dofs[a])];
        }
        g_tan += sigma_jac * dot;
    }
    return g_tan;
}

void assemble_robin_terms(
    uint32_t n_nodes,
    const std::vector<bool> &active_dof,
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    const std::vector<double> &facet_areas,
    const double total_area,
    const std::vector<double> &unit_m_xyz,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    const Tri7Quadrature &quad,
    const mfem::Vector *phi_or_null,
    bool assemble_matrix,
    mfem::Vector *residual_out,
    mfem::SparseMatrix *matrix_out,
    RobinIntegrals &integrals)
{
    integrals = {};
    if (residual_out != nullptr) {
        *residual_out = 0.0;
    }
    if (assemble_matrix && matrix_out != nullptr) {
        for (uint32_t d = 0u; d < n_nodes; ++d) {
            if (!active_dof[d]) {
                matrix_out->Add(static_cast<int>(d), static_cast<int>(d), 1.0);
            }
        }
    }

    const size_t n_facets = minus_facets.size();
    double weighted_delta_phi_sum = 0.0;

    for (size_t f = 0u; f < n_facets; ++f) {
        const auto &m_tri = minus_facets[f];
        const auto &p_tri = plus_facets[f];
        const double area = facet_areas[f];

        for (size_t q_idx = 0u; q_idx < 7u; ++q_idx) {
            const auto &lam = quad.bary[q_idx];
            const double wq_area = quad.weights[q_idx] * area;

            std::array<double, 3> mm{{0.0, 0.0, 0.0}};
            std::array<double, 3> mp{{0.0, 0.0, 0.0}};
            double phi_m = 0.0;
            double phi_p = 0.0;
            for (size_t a = 0u; a < 3u; ++a) {
                const size_t mb = static_cast<size_t>(m_tri[a]) * 3u;
                const size_t pb = static_cast<size_t>(p_tri[a]) * 3u;
                for (size_t c = 0u; c < 3u; ++c) {
                    mm[c] += lam[a] * unit_m_xyz[mb + c];
                    mp[c] += lam[a] * unit_m_xyz[pb + c];
                }
                if (phi_or_null != nullptr) {
                    phi_m += lam[a] * (*phi_or_null)[static_cast<int>(m_tri[a])];
                    phi_p += lam[a] * (*phi_or_null)[static_cast<int>(p_tri[a])];
                }
            }

            const double norm_m = std::sqrt(mm[0] * mm[0] + mm[1] * mm[1] + mm[2] * mm[2]);
            const double norm_p = std::sqrt(mp[0] * mp[0] + mp[1] * mp[1] + mp[2] * mp[2]);
            double cos_theta = 1.0;
            if (norm_m > 1.0e-15 && norm_p > 1.0e-15) {
                cos_theta =
                    (mm[0] * mp[0] + mm[1] * mp[1] + mm[2] * mp[2]) / (norm_m * norm_p);
            }

            // Canonical potential drop across the barrier: dPhi = Phi^- - Phi^+.
            const double delta_phi = (phi_or_null != nullptr) ? (phi_m - phi_p) : 0.0;
            const BdrConductanceEval bdr = eval_bdr_conductance(
                barrier.g_p_s_per_m2,
                barrier.g_ap_s_per_m2,
                barrier.v_half_v,
                barrier.bdr_c1_p_per_v,
                barrier.bdr_c2_p_per_v2,
                barrier.bdr_c1_ap_per_v,
                barrier.bdr_c2_ap_per_v2,
                cos_theta,
                delta_phi);

            if (phi_or_null != nullptr) {
                // Physical sign: current flows minus -> plus when delta_phi = Phi^- - Phi^+ > 0.
                integrals.current_a += wq_area * bdr.g_chord * delta_phi;
                weighted_delta_phi_sum += wq_area * delta_phi;
                integrals.max_abs_delta_phi_v =
                    std::max(integrals.max_abs_delta_phi_v, std::abs(delta_phi));
            }

            if (residual_out != nullptr && phi_or_null != nullptr) {
                const double flux_wq = wq_area * bdr.g_chord * delta_phi;
                for (size_t a = 0u; a < 3u; ++a) {
                    (*residual_out)[static_cast<int>(m_tri[a])] += flux_wq * lam[a];
                    (*residual_out)[static_cast<int>(p_tri[a])] -= flux_wq * lam[a];
                }
            }

            if (assemble_matrix && matrix_out != nullptr) {
                const double g_jac =
                    (std::isfinite(bdr.g_diff) && bdr.g_diff > 0.0) ? bdr.g_diff : bdr.g_chord;
                const double k_wq = wq_area * g_jac;
                for (size_t a = 0u; a < 3u; ++a) {
                    for (size_t b = 0u; b < 3u; ++b) {
                        const double entry = k_wq * lam[a] * lam[b];
                        const int ma = static_cast<int>(m_tri[a]);
                        const int mb = static_cast<int>(m_tri[b]);
                        const int pa = static_cast<int>(p_tri[a]);
                        const int pb = static_cast<int>(p_tri[b]);
                        matrix_out->Add(ma, mb, entry);
                        matrix_out->Add(ma, pb, -entry);
                        matrix_out->Add(pa, mb, -entry);
                        matrix_out->Add(pa, pb, entry);
                    }
                }
            }
        }
    }

    if (assemble_matrix && matrix_out != nullptr) {
        matrix_out->Finalize();
    }
    if (total_area > 0.0) {
        integrals.mean_delta_phi_v = weighted_delta_phi_sum / total_area;
    }
}

double free_dof_l2_norm(
    const mfem::Vector &vec,
    const std::vector<bool> &is_essential) noexcept
{
    long double sq = 0.0L;
    for (int i = 0; i < vec.Size(); ++i) {
        if (!is_essential[static_cast<size_t>(i)]) {
            const long double v = static_cast<long double>(vec[i]);
            sq += v * v;
        }
    }
    return static_cast<double>(std::sqrt(sq));
}

bool set_error(std::string &error, int *code_out, int code, const std::string &msg)
{
    error = msg;
    if (code_out != nullptr) {
        *code_out = code;
    }
    return false;
}

bool set_invalid(std::string &error, int *code_out, const std::string &msg)
{
    return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, msg);
}

std::array<uint32_t, 3> sorted_tri_key(const std::array<uint32_t, 3> &tri) noexcept
{
    std::array<uint32_t, 3> k = tri;
    std::sort(k.begin(), k.end());
    return k;
}

bool is_linear_barrier(const fullmag_mtj_tunnel_barrier_desc_v1 &barrier) noexcept
{
    return barrier.v_half_v <= 0.0 &&
           barrier.bdr_c1_p_per_v == 0.0 &&
           barrier.bdr_c2_p_per_v2 == 0.0 &&
           barrier.bdr_c1_ap_per_v == 0.0 &&
           barrier.bdr_c2_ap_per_v2 == 0.0;
}

double assemble_tangent_conductance(
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    const std::vector<double> &facet_areas,
    const std::vector<double> &unit_m_xyz,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    const Tri7Quadrature &quad,
    const mfem::Vector *phi_or_null,
    const mfem::Vector &psi) noexcept
{
    double g_tan = 0.0;
    const size_t n_facets = minus_facets.size();
    for (size_t f = 0u; f < n_facets; ++f) {
        const auto &m_tri = minus_facets[f];
        const auto &p_tri = plus_facets[f];
        const double area = facet_areas[f];
        for (size_t q_idx = 0u; q_idx < 7u; ++q_idx) {
            const auto &lam = quad.bary[q_idx];
            const double wq_area = quad.weights[q_idx] * area;
            std::array<double, 3> mm{{0.0, 0.0, 0.0}};
            std::array<double, 3> mp{{0.0, 0.0, 0.0}};
            double phi_m = 0.0;
            double phi_p = 0.0;
            double psi_m = 0.0;
            double psi_p = 0.0;
            for (size_t a = 0u; a < 3u; ++a) {
                const size_t mb = static_cast<size_t>(m_tri[a]) * 3u;
                const size_t pb = static_cast<size_t>(p_tri[a]) * 3u;
                for (size_t c = 0u; c < 3u; ++c) {
                    mm[c] += lam[a] * unit_m_xyz[mb + c];
                    mp[c] += lam[a] * unit_m_xyz[pb + c];
                }
                if (phi_or_null != nullptr) {
                    phi_m += lam[a] * (*phi_or_null)[static_cast<int>(m_tri[a])];
                    phi_p += lam[a] * (*phi_or_null)[static_cast<int>(p_tri[a])];
                }
                psi_m += lam[a] * psi[static_cast<int>(m_tri[a])];
                psi_p += lam[a] * psi[static_cast<int>(p_tri[a])];
            }
            const double norm_m = std::sqrt(mm[0] * mm[0] + mm[1] * mm[1] + mm[2] * mm[2]);
            const double norm_p = std::sqrt(mp[0] * mp[0] + mp[1] * mp[1] + mp[2] * mp[2]);
            double cos_theta = 1.0;
            if (norm_m > 1.0e-15 && norm_p > 1.0e-15) {
                cos_theta =
                    (mm[0] * mp[0] + mm[1] * mp[1] + mm[2] * mp[2]) / (norm_m * norm_p);
            }
            const double delta_phi = (phi_or_null != nullptr) ? (phi_m - phi_p) : 0.0;
            const BdrConductanceEval bdr = eval_bdr_conductance(
                barrier.g_p_s_per_m2,
                barrier.g_ap_s_per_m2,
                barrier.v_half_v,
                barrier.bdr_c1_p_per_v,
                barrier.bdr_c2_p_per_v2,
                barrier.bdr_c1_ap_per_v,
                barrier.bdr_c2_ap_per_v2,
                cos_theta,
                delta_phi);
            g_tan += wq_area * bdr.g_diff * (psi_m - psi_p);
        }
    }
    return g_tan;
}

struct OerstedQuadPoint {
    std::array<double, 3> pos{};
    double w_det_j = 0.0;
    std::vector<double> dshape_xyz;
};

struct OerstedElemRecord {
    double sigma = 0.0;
    std::vector<int> dofs;
    std::vector<double> center_dshape_xyz;
    std::vector<OerstedQuadPoint> qpts;
};

struct TerminalLeadQuadPoint {
    std::array<double, 3> pos{};
    double wq_area = 0.0;
    uint32_t oersted_elem_idx = 0u;
    bool is_top_lead = false;
};

struct SortedFaceKey {
    uint8_t arity = 0u;
    std::array<uint32_t, 4> sorted{};

    bool operator<(const SortedFaceKey &other) const noexcept
    {
        return arity < other.arity || (arity == other.arity && sorted < other.sorted);
    }
};

struct FaceOwnerRecord {
    uint8_t arity = 0u;
    uint32_t owner_count = 0u;
    uint32_t first_oersted_elem_idx = 0u;
    std::array<uint32_t, 4> verts{};
};

constexpr double kPiConst = 3.141592653589793238462643383279502884;
constexpr double kInvFourPi = 1.0 / (4.0 * kPiConst);

struct TunnelTopologyInputs {
    const FemMeshRuntimeState *mesh_state = nullptr;
    const double *element_sigma_spm = nullptr;
    uint64_t element_count = 0u;
    const uint32_t *minus_facet_nodes = nullptr;
    const uint32_t *plus_facet_nodes = nullptr;
    uint64_t facet_count = 0u;
    const fullmag_mtj_tunnel_barrier_desc_v1 *barrier = nullptr;
    const uint32_t *minus_terminal_nodes = nullptr;
    uint64_t minus_terminal_node_count = 0u;
    const uint32_t *plus_terminal_nodes = nullptr;
    uint64_t plus_terminal_node_count = 0u;
    double linear_rel_tol = 1.0e-12;
    uint32_t linear_max_iters = 2000u;
    uint32_t newton_max_iters = 30u;
    double newton_rel_tol = 1.0e-10;
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric = nullptr;
};

} // namespace

struct TunnelBarrierRobinSession {
    uint32_t n_nodes = 0u;
    bool is_volumetric_2b = false;
    double barrier_thickness_m = 0.0;
    std::vector<VolumetricBarrierElement> bar_elems;
    std::vector<double> element_sigma_spm;
    std::vector<bool> active_dof;
    std::vector<bool> m_validation_dof;
    std::vector<bool> is_essential;
    std::vector<int> essential_dofs;
    std::vector<uint32_t> minus_term_nodes;
    std::vector<uint32_t> plus_term_nodes;
    std::vector<std::array<uint32_t, 3>> minus_facets;
    std::vector<std::array<uint32_t, 3>> plus_facets;
    std::vector<double> facet_areas;
    double total_area = 0.0;
    Tri7Quadrature quad{};

    std::unique_ptr<mfem::Mesh> mfem_mesh;
    std::unique_ptr<mfem::H1_FECollection> fec;
    std::unique_ptr<mfem::FiniteElementSpace> fes;
    std::unique_ptr<ElementConductivityCoefficient> sigma_coeff;
    std::unique_ptr<mfem::BilinearForm> bulk_form;
    const mfem::SparseMatrix *k_bulk = nullptr;

    // Preallocated scratch buffers (reused across RK stages cleanly).
    std::vector<double> unit_m_xyz;
    mfem::Vector phi;
    mfem::Vector phi_dir;
    mfem::Vector k_phi;
    mfem::Vector r_vec;
    mfem::Vector res_total;
    mfem::Vector delta_phi;
    mfem::Vector lin_residual;
    mfem::Vector corr;
    mfem::Vector neg_res;
    mfem::Vector phi_cand;
    mfem::Vector r_cand;
    mfem::Vector res_cand;

    // Precomputed geometry & gradients for non-variational dynamic pillar Oersted.
    std::vector<double> node_coords_xyz;
    std::vector<OerstedElemRecord> oersted_elements;
    std::vector<TerminalLeadQuadPoint> terminal_lead_qpts;

    bool initialize_oersted_geometry(
        const FemMeshRuntimeState &mesh_state,
        std::string &error)
    {
        node_coords_xyz = mesh_state.nodes_xyz;
        oersted_elements.clear();
        terminal_lead_qpts.clear();

        std::unordered_set<uint32_t> minus_term_set(
            minus_term_nodes.begin(), minus_term_nodes.end());
        std::unordered_set<uint32_t> plus_term_set(
            plus_term_nodes.begin(), plus_term_nodes.end());

        std::map<SortedFaceKey, FaceOwnerRecord> conducting_faces;
        std::vector<double> elem_center_z;

        for (uint32_t e = 0u; e < mesh_state.n_elements; ++e) {
            const double sigma = element_sigma_spm[e];
            if (!(sigma > 0.0)) {
                continue;
            }
            const mfem::FiniteElement *fe = fes->GetFE(static_cast<int>(e));
            mfem::ElementTransformation *T = mfem_mesh->GetElementTransformation(static_cast<int>(e));
            if (fe == nullptr || T == nullptr) {
                error = "failed to retrieve MFEM finite element or transformation for Oersted";
                return false;
            }
            mfem::Array<int> mfem_dofs;
            fes->GetElementDofs(static_cast<int>(e), mfem_dofs);
            const int ndof = mfem_dofs.Size();
            const int dim = T->GetSpaceDim();
            if (ndof <= 0 || dim != 3) {
                error = "Oersted conducting element must have 3D positive DOFs";
                return false;
            }

            OerstedElemRecord rec{};
            rec.sigma = sigma;
            rec.dofs.resize(static_cast<size_t>(ndof));
            for (int a = 0; a < ndof; ++a) {
                rec.dofs[static_cast<size_t>(a)] = mfem_dofs[a];
            }

            const mfem::IntegrationPoint &center_ip =
                mfem::Geometries.GetCenter(fe->GetGeomType());
            T->SetIntPoint(&center_ip);
            mfem::DenseMatrix center_dshape(ndof, 3);
            fe->CalcPhysDShape(*T, center_dshape);
            rec.center_dshape_xyz.resize(static_cast<size_t>(ndof) * 3u);
            for (int a = 0; a < ndof; ++a) {
                for (int c = 0; c < 3; ++c) {
                    rec.center_dshape_xyz[static_cast<size_t>(a) * 3u + static_cast<size_t>(c)] =
                        center_dshape(a, c);
                }
            }
            mfem::Vector center_phys(3);
            T->Transform(center_ip, center_phys);
            const double center_z = center_phys[2];

            const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), 2);
            rec.qpts.reserve(static_cast<size_t>(ir.GetNPoints()));
            mfem::Vector phys(3);
            mfem::DenseMatrix dshape(ndof, 3);
            for (int q_idx = 0; q_idx < ir.GetNPoints(); ++q_idx) {
                const mfem::IntegrationPoint &ip = ir.IntPoint(q_idx);
                T->SetIntPoint(&ip);
                T->Transform(ip, phys);
                fe->CalcPhysDShape(*T, dshape);
                OerstedQuadPoint qp{};
                qp.pos = {phys[0], phys[1], phys[2]};
                qp.w_det_j = ip.weight * std::abs(T->Weight());
                qp.dshape_xyz.resize(static_cast<size_t>(ndof) * 3u);
                for (int a = 0; a < ndof; ++a) {
                    for (int c = 0; c < 3; ++c) {
                        qp.dshape_xyz[static_cast<size_t>(a) * 3u + static_cast<size_t>(c)] =
                            dshape(a, c);
                    }
                }
                rec.qpts.push_back(std::move(qp));
            }

            const uint32_t oersted_idx = static_cast<uint32_t>(oersted_elements.size());
            oersted_elements.push_back(std::move(rec));
            elem_center_z.push_back(center_z);

            ElementTopology topo{};
            if (!element_topology(mesh_state.cell_types[e], topo)) {
                error = "unsupported cell type while extracting conducting terminal faces";
                return false;
            }
            const uint32_t cell_begin = mesh_state.cell_offsets[e];
            for (uint8_t lf = 0u; lf < topo.faces.entity_count; ++lf) {
                const uint8_t f_begin = topo.faces.offsets[lf];
                const uint8_t f_end = topo.faces.offsets[lf + 1u];
                const uint8_t arity = static_cast<uint8_t>(f_end - f_begin);
                if (arity != 3u && arity != 4u) {
                    continue;
                }
                SortedFaceKey key{};
                key.arity = arity;
                std::array<uint32_t, 4> raw_verts{};
                for (uint8_t a = 0u; a < arity; ++a) {
                    const uint32_t node =
                        mesh_state.cell_nodes[cell_begin + topo.faces.nodes[f_begin + a]];
                    raw_verts[a] = node;
                    key.sorted[a] = node;
                }
                std::sort(key.sorted.begin(), key.sorted.begin() + arity);
                auto &entry = conducting_faces[key];
                if (entry.owner_count == 0u) {
                    entry.arity = arity;
                    entry.first_oersted_elem_idx = oersted_idx;
                    entry.verts = raw_verts;
                }
                entry.owner_count += 1u;
            }
        }

        const auto append_lead_tri = [&](
            const std::array<uint32_t, 3> &tri,
            uint32_t oersted_elem_idx,
            double ez) {
            const double area = triangle_area_from_xyz(node_coords_xyz, tri);
            if (!(area > 0.0) || !std::isfinite(area)) {
                return;
            }
            double tri_z = 0.0;
            for (size_t a = 0u; a < 3u; ++a) {
                tri_z += node_coords_xyz[static_cast<size_t>(tri[a]) * 3u + 2u];
            }
            tri_z /= 3.0;
            const bool is_top = tri_z > ez;
            for (size_t q_idx = 0u; q_idx < 7u; ++q_idx) {
                const auto &lam = quad.bary[q_idx];
                TerminalLeadQuadPoint lqp{};
                lqp.wq_area = quad.weights[q_idx] * area;
                lqp.oersted_elem_idx = oersted_elem_idx;
                lqp.is_top_lead = is_top;
                for (size_t a = 0u; a < 3u; ++a) {
                    const size_t b = static_cast<size_t>(tri[a]) * 3u;
                    for (size_t c = 0u; c < 3u; ++c) {
                        lqp.pos[c] += lam[a] * node_coords_xyz[b + c];
                    }
                }
                terminal_lead_qpts.push_back(lqp);
            }
        };

        for (const auto &kv : conducting_faces) {
            const FaceOwnerRecord &rec = kv.second;
            if (rec.owner_count != 1u) {
                continue;
            }
            bool all_minus = true;
            bool all_plus = true;
            for (uint8_t a = 0u; a < rec.arity; ++a) {
                const uint32_t v = rec.verts[a];
                if (minus_term_set.count(v) == 0u) {
                    all_minus = false;
                }
                if (plus_term_set.count(v) == 0u) {
                    all_plus = false;
                }
            }
            if (!all_minus && !all_plus) {
                continue;
            }
            const double ez = elem_center_z[rec.first_oersted_elem_idx];
            if (rec.arity == 3u) {
                append_lead_tri(
                    {rec.verts[0], rec.verts[1], rec.verts[2]},
                    rec.first_oersted_elem_idx,
                    ez);
            } else if (rec.arity == 4u) {
                append_lead_tri(
                    {rec.verts[0], rec.verts[1], rec.verts[2]},
                    rec.first_oersted_elem_idx,
                    ez);
                append_lead_tri(
                    {rec.verts[0], rec.verts[2], rec.verts[3]},
                    rec.first_oersted_elem_idx,
                    ez);
            }
        }
        return true;
    }

    void compute_pillar_oersted(
        const std::vector<double> &potential_v,
        const std::vector<double> &m_xyz,
        const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
        const std::vector<uint8_t> &magnetic_node_mask,
        uint32_t lead_closure,
        std::vector<double> &out_h_xyz) const
    {
        const size_t target_len = static_cast<size_t>(n_nodes) * 3u;
        out_h_xyz.assign(target_len, 0.0);
        if (potential_v.size() != static_cast<size_t>(n_nodes) || oersted_elements.empty()) {
            return;
        }

        // Precompute weighted volume currents (J_w = w_detJ * J) and element-center J_z for leads.
        struct SrcVolumeCurrent {
            std::array<double, 3> pos{};
            std::array<double, 3> j_weighted{};
        };
        std::vector<SrcVolumeCurrent> vol_sources;
        size_t total_qpts = 0u;
        for (const auto &el : oersted_elements) {
            total_qpts += el.qpts.size();
        }
        vol_sources.reserve(total_qpts + minus_facets.size());
        std::vector<double> elem_center_jz(oersted_elements.size(), 0.0);

        for (size_t ei = 0u; ei < oersted_elements.size(); ++ei) {
            const auto &el = oersted_elements[ei];
            const size_t ndof = el.dofs.size();
            double grad_center_z = 0.0;
            for (size_t a = 0u; a < ndof; ++a) {
                grad_center_z += el.center_dshape_xyz[a * 3u + 2u] * potential_v[static_cast<size_t>(el.dofs[a])];
            }
            elem_center_jz[ei] = -el.sigma * grad_center_z;

            for (const auto &qp : el.qpts) {
                double gx = 0.0;
                double gy = 0.0;
                double gz = 0.0;
                for (size_t a = 0u; a < ndof; ++a) {
                    const double phi_a = potential_v[static_cast<size_t>(el.dofs[a])];
                    gx += qp.dshape_xyz[a * 3u + 0u] * phi_a;
                    gy += qp.dshape_xyz[a * 3u + 1u] * phi_a;
                    gz += qp.dshape_xyz[a * 3u + 2u] * phi_a;
                }
                const double scale = -el.sigma * qp.w_det_j;
                SrcVolumeCurrent src{};
                src.pos = qp.pos;
                src.j_weighted = {scale * gx, scale * gy, scale * gz};
                vol_sources.push_back(src);
            }
        }

        // Physical-spacer matched_facet_pair gap closure: add I_f * gap Biot-Savart segment
        // connecting each barrier minus/plus facet centroid when |gap| > 1e-14 m.
        if (m_xyz.size() == target_len && !minus_facets.empty() &&
            minus_facets.size() == plus_facets.size() &&
            minus_facets.size() == facet_areas.size()) {
            const auto node_pt = [this](uint32_t nid) -> std::array<double, 3> {
                const size_t b = static_cast<size_t>(nid) * 3u;
                return {node_coords_xyz[b + 0u], node_coords_xyz[b + 1u], node_coords_xyz[b + 2u]};
            };
            const auto tri_centroid = [&node_pt](const std::array<uint32_t, 3> &tri) {
                const auto p0 = node_pt(tri[0]);
                const auto p1 = node_pt(tri[1]);
                const auto p2 = node_pt(tri[2]);
                return std::array<double, 3>{
                    (p0[0] + p1[0] + p2[0]) / 3.0,
                    (p0[1] + p1[1] + p2[1]) / 3.0,
                    (p0[2] + p1[2] + p2[2]) / 3.0};
            };
            std::vector<double> facet_current_2b;
            if (is_volumetric_2b && !bar_elems.empty()) {
                std::vector<double> unit_m_local(target_len, 0.0);
                for (size_t i = 0u; i < static_cast<size_t>(n_nodes); ++i) {
                    const size_t b = i * 3u;
                    const double mx = m_xyz[b + 0u];
                    const double my = m_xyz[b + 1u];
                    const double mz = m_xyz[b + 2u];
                    const double nrm = std::sqrt(mx * mx + my * my + mz * mz);
                    if (nrm > 1.0e-12) {
                        unit_m_local[b + 0u] = mx / nrm;
                        unit_m_local[b + 1u] = my / nrm;
                        unit_m_local[b + 2u] = mz / nrm;
                    } else {
                        unit_m_local[b + 2u] = 1.0;
                    }
                }
                std::vector<double> facet_sigma_eff(minus_facets.size(), 0.0);
                for (size_t f = 0u; f < minus_facets.size(); ++f) {
                    double cos_theta = 1.0;
                    double delta_phi = 0.0;
                    compute_facet_cos_theta_and_dphi(
                        f, minus_facets, plus_facets, unit_m_local, potential_v.data(), cos_theta, delta_phi);
                    const BdrConductanceEval bdr = eval_bdr_conductance(
                        barrier.g_p_s_per_m2,
                        barrier.g_ap_s_per_m2,
                        barrier.v_half_v,
                        barrier.bdr_c1_p_per_v,
                        barrier.bdr_c2_p_per_v2,
                        barrier.bdr_c1_ap_per_v,
                        barrier.bdr_c2_ap_per_v2,
                        cos_theta,
                        delta_phi);
                    facet_sigma_eff[f] = barrier_thickness_m * bdr.g_chord;
                }
                facet_current_2b.assign(minus_facets.size(), 0.0);
                for (const auto &el : bar_elems) {
                    double i_e = 0.0;
                    for (int a = 0; a < 6; ++a) {
                        i_e += el.flux_vec[a] * potential_v[static_cast<size_t>(el.dofs[a])];
                    }
                    facet_current_2b[el.facet_idx] += facet_sigma_eff[el.facet_idx] * i_e;
                }
            }
            for (size_t f = 0u; f < minus_facets.size(); ++f) {
                const auto c_m = tri_centroid(minus_facets[f]);
                const auto c_p = tri_centroid(plus_facets[f]);
                const double gx = c_p[0] - c_m[0];
                const double gy = c_p[1] - c_m[1];
                const double gz = c_p[2] - c_m[2];
                const double gap_sq = gx * gx + gy * gy + gz * gz;
                if (!(gap_sq > 1.0e-28)) {
                    continue;
                }
                double i_facet = 0.0;
                if (is_volumetric_2b) {
                    i_facet = facet_current_2b[f];
                } else {
                    const auto &m_tri = minus_facets[f];
                    const auto &p_tri = plus_facets[f];
                    const double area = facet_areas[f];
                    for (size_t q_idx = 0u; q_idx < 7u; ++q_idx) {
                        const auto &lam = quad.bary[q_idx];
                        const double wq_area = quad.weights[q_idx] * area;
                        std::array<double, 3> mm{{0.0, 0.0, 0.0}};
                        std::array<double, 3> mp{{0.0, 0.0, 0.0}};
                        double phi_m = 0.0;
                        double phi_p = 0.0;
                        for (size_t a = 0u; a < 3u; ++a) {
                            const size_t mb = static_cast<size_t>(m_tri[a]) * 3u;
                            const size_t pb = static_cast<size_t>(p_tri[a]) * 3u;
                            for (size_t c = 0u; c < 3u; ++c) {
                                mm[c] += lam[a] * m_xyz[mb + c];
                                mp[c] += lam[a] * m_xyz[pb + c];
                            }
                            phi_m += lam[a] * potential_v[static_cast<size_t>(m_tri[a])];
                            phi_p += lam[a] * potential_v[static_cast<size_t>(p_tri[a])];
                        }
                        const double nm = std::sqrt(mm[0] * mm[0] + mm[1] * mm[1] + mm[2] * mm[2]);
                        const double np = std::sqrt(mp[0] * mp[0] + mp[1] * mp[1] + mp[2] * mp[2]);
                        double cos_theta = 1.0;
                        if (nm > 1.0e-15 && np > 1.0e-15) {
                            cos_theta =
                                (mm[0] * mp[0] + mm[1] * mp[1] + mm[2] * mp[2]) / (nm * np);
                        }
                        const double delta_phi = phi_m - phi_p;
                        const BdrConductanceEval bdr = eval_bdr_conductance(
                            barrier.g_p_s_per_m2,
                            barrier.g_ap_s_per_m2,
                            barrier.v_half_v,
                            barrier.bdr_c1_p_per_v,
                            barrier.bdr_c2_p_per_v2,
                            barrier.bdr_c1_ap_per_v,
                            barrier.bdr_c2_ap_per_v2,
                            cos_theta,
                            delta_phi);
                        i_facet += wq_area * bdr.g_chord * delta_phi;
                    }
                }
                SrcVolumeCurrent gap_src{};
                gap_src.pos = {
                    0.5 * (c_m[0] + c_p[0]),
                    0.5 * (c_m[1] + c_p[1]),
                    0.5 * (c_m[2] + c_p[2])};
                gap_src.j_weighted = {i_facet * gx, i_facet * gy, i_facet * gz};
                vol_sources.push_back(gap_src);
            }
        }

        const bool use_leads =
            (lead_closure == FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z) &&
            !terminal_lead_qpts.empty();
        const std::ptrdiff_t n_nodes_s = static_cast<std::ptrdiff_t>(n_nodes);

#ifdef _OPENMP
#pragma omp parallel for schedule(static)
#endif
        for (std::ptrdiff_t i = 0; i < n_nodes_s; ++i) {
            const size_t ni = static_cast<size_t>(i);
            if (!magnetic_node_mask.empty() && magnetic_node_mask[ni] == 0u) {
                continue;
            }
            const double rx = node_coords_xyz[ni * 3u + 0u];
            const double ry = node_coords_xyz[ni * 3u + 1u];
            const double rz = node_coords_xyz[ni * 3u + 2u];
            double hx = 0.0;
            double hy = 0.0;
            double hz = 0.0;

            for (const auto &src : vol_sources) {
                const double dx = rx - src.pos[0];
                const double dy = ry - src.pos[1];
                const double dz = rz - src.pos[2];
                const double r2 = dx * dx + dy * dy + dz * dz;
                if (r2 <= 1.0e-34) {
                    continue;
                }
                const double inv_r3 = kInvFourPi / (r2 * std::sqrt(r2));
                const double jx = src.j_weighted[0];
                const double jy = src.j_weighted[1];
                const double jz = src.j_weighted[2];
                hx += inv_r3 * (jy * dz - jz * dy);
                hy += inv_r3 * (jz * dx - jx * dz);
                hz += inv_r3 * (jx * dy - jy * dx);
            }

            if (use_leads) {
                for (const auto &lqp : terminal_lead_qpts) {
                    const double dx = rx - lqp.pos[0];
                    const double dy = ry - lqp.pos[1];
                    const double rho2 = dx * dx + dy * dy;
                    if (rho2 <= 1.0e-32) {
                        continue;
                    }
                    const double s = lqp.is_top_lead ? (lqp.pos[2] - rz) : (rz - lqp.pos[2]);
                    const double r = std::sqrt(rho2 + s * s);
                    const double jz = elem_center_jz[lqp.oersted_elem_idx];
                    const double factor =
                        (jz * lqp.wq_area * kInvFourPi / rho2) * (1.0 - s / r);
                    hx -= factor * dy;
                    hy += factor * dx;
                }
            }

            out_h_xyz[ni * 3u + 0u] = hx;
            out_h_xyz[ni * 3u + 1u] = hy;
            out_h_xyz[ni * 3u + 2u] = hz;
        }
    }

    bool normalize_magnetization(
        const double *node_m_xyz,
        size_t node_m_len,
        std::string &error,
        int *error_code_out)
    {
        if (node_m_xyz == nullptr || node_m_len != static_cast<size_t>(n_nodes) * 3u) {
            return set_invalid(error, error_code_out, "tunnel robin magnetization length mismatch");
        }
        unit_m_xyz.resize(static_cast<size_t>(n_nodes) * 3u);
        for (uint32_t i = 0u; i < n_nodes; ++i) {
            const size_t b = static_cast<size_t>(i) * 3u;
            const double mx = node_m_xyz[b + 0u];
            const double my = node_m_xyz[b + 1u];
            const double mz = node_m_xyz[b + 2u];
            const double nrm = std::sqrt(mx * mx + my * my + mz * mz);
            if (!std::isfinite(mx) || !std::isfinite(my) || !std::isfinite(mz) || nrm <= 1.0e-12) {
                const bool require_mag =
                    !m_validation_dof.empty() ? m_validation_dof[i] : active_dof[i];
                if (require_mag) {
                    return set_invalid(
                        error,
                        error_code_out,
                        "node_m_xyz contains non-finite or zero-length vector on conducting node");
                }
                unit_m_xyz[b + 0u] = 0.0;
                unit_m_xyz[b + 1u] = 0.0;
                unit_m_xyz[b + 2u] = 1.0;
            } else {
                unit_m_xyz[b + 0u] = mx / nrm;
                unit_m_xyz[b + 1u] = my / nrm;
                unit_m_xyz[b + 2u] = mz / nrm;
            }
        }
        return true;
    }

    void clamp_dirichlet(mfem::Vector &vec, double v_minus, double v_plus) const noexcept
    {
        for (uint32_t d : minus_term_nodes) {
            vec[static_cast<int>(d)] = v_minus;
        }
        for (uint32_t d : plus_term_nodes) {
            vec[static_cast<int>(d)] = v_plus;
        }
        for (uint32_t d = 0u; d < n_nodes; ++d) {
            if (!active_dof[d]) {
                vec[static_cast<int>(d)] = 0.0;
            }
        }
    }

    bool solve_linear_system(
        const mfem::SparseMatrix &r_mat,
        const mfem::Vector &rhs_full,
        double linear_rel_tol,
        uint32_t linear_max_iters,
        mfem::Vector &delta_out,
        uint32_t &iters_out,
        std::string &solver_name_out,
        std::string &error,
        int *error_code_out)
    {
        std::unique_ptr<mfem::SparseMatrix> sys(mfem::Add(*k_bulk, r_mat));
        mfem::Vector sys_rhs(rhs_full);
        for (int ess_d : essential_dofs) {
            sys->EliminateRowCol(ess_d, mfem::Operator::DIAG_ONE);
            sys_rhs[ess_d] = 0.0;
        }
        multiphysics::SparseSolveConfig cfg;
        cfg.kind = multiphysics::SparseMatrixKind::Spd;
        cfg.execution_target = multiphysics::SparseExecutionTarget::Cpu;
        cfg.cpu_backend = is_volumetric_2b ? multiphysics::SparseCpuBackendPolicy::Auto
                                           : multiphysics::SparseCpuBackendPolicy::Hypre;
        cfg.relative_tolerance = linear_rel_tol;
        cfg.absolute_tolerance = 0.0;
        cfg.maximum_iterations = static_cast<int>(linear_max_iters);
        cfg.gmres_kdim = 100;
        cfg.by_nodes_component_count = 1;
        cfg.max_refinement_sweeps = 2;

        multiphysics::SparseLinearSolver solver(*sys, cfg);
        const multiphysics::SparseSolveStats stats = solver.solve(sys_rhs, delta_out, 0.0);
        solver_name_out = stats.resolved_solver;
        iters_out = static_cast<uint32_t>(std::max(0, stats.iterations));
        if (!stats.converged) {
            return set_error(
                error,
                error_code_out,
                FULLMAG_FEM_ERR_INTERNAL,
                is_volumetric_2b
                    ? "FEM MTJ volumetric 2B sparse linear solve did not converge"
                    : "FEM MTJ tunnel Robin hypre PCG+BoomerAMG linear solve did not converge");
        }
        // One defect-correction sweep reuses the assembled Hypre hierarchy cleanly
        // across high bulk/barrier conductivity contrast.
        sys->Mult(delta_out, lin_residual);
        lin_residual.Neg();
        lin_residual += sys_rhs;
        const double rhs_l2 = sys_rhs.Norml2();
        const double res_l2 = lin_residual.Norml2();
        if (rhs_l2 > 0.0 && res_l2 > 1.0e-15 * rhs_l2) {
            const multiphysics::SparseSolveStats refine_stats = solver.solve(lin_residual, corr, 0.0);
            if (refine_stats.converged) {
                delta_out += corr;
                iters_out += static_cast<uint32_t>(std::max(0, refine_stats.iterations));
            }
        }
        for (int ess_d : essential_dofs) {
            delta_out[ess_d] = 0.0;
        }
        return true;
    }

    void assemble_barrier_terms(
        const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
        const mfem::Vector *phi_or_null,
        bool assemble_matrix,
        mfem::Vector *residual_out,
        mfem::SparseMatrix *matrix_out,
        RobinIntegrals &integrals) const
    {
        if (is_volumetric_2b) {
            assemble_volumetric_2b_terms(
                n_nodes,
                active_dof,
                minus_facets,
                plus_facets,
                facet_areas,
                total_area,
                barrier_thickness_m,
                bar_elems,
                unit_m_xyz,
                barrier,
                phi_or_null,
                assemble_matrix,
                residual_out,
                matrix_out,
                integrals);
        } else {
            assemble_robin_terms(
                n_nodes,
                active_dof,
                minus_facets,
                plus_facets,
                facet_areas,
                total_area,
                unit_m_xyz,
                barrier,
                quad,
                phi_or_null,
                assemble_matrix,
                residual_out,
                matrix_out,
                integrals);
        }
    }

    double assemble_barrier_tangent_conductance(
        const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
        const mfem::Vector *phi_or_null,
        const mfem::Vector &psi) const noexcept
    {
        if (is_volumetric_2b) {
            return assemble_volumetric_2b_tangent_conductance(
                minus_facets,
                plus_facets,
                barrier_thickness_m,
                bar_elems,
                unit_m_xyz,
                barrier,
                phi_or_null,
                psi);
        }
        return assemble_tangent_conductance(
            minus_facets,
            plus_facets,
            facet_areas,
            unit_m_xyz,
            barrier,
            quad,
            phi_or_null,
            psi);
    }

    bool run_newton_loop(
        const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
        double v_minus,
        double v_plus,
        double linear_rel_tol,
        uint32_t linear_max_iters,
        double newton_rel_tol,
        uint32_t newton_max_iters,
        double ref_scale,
        uint32_t &newton_iters_out,
        uint32_t &lin_iters_total,
        bool &converged_out,
        std::string &solver_name_out,
        std::string &error,
        int *error_code_out)
    {
        const int vsize = static_cast<int>(n_nodes);
        RobinIntegrals robin_tmp{};
        converged_out = false;
        newton_iters_out = 0u;

        for (uint32_t it = 0u; it <= newton_max_iters; ++it) {
            mfem::SparseMatrix r_jac(vsize, vsize);
            assemble_barrier_terms(
                barrier,
                &phi,
                it < newton_max_iters,
                &r_vec,
                (it < newton_max_iters) ? &r_jac : nullptr,
                robin_tmp);

            k_bulk->Mult(phi, k_phi);
            res_total = k_phi;
            res_total += r_vec;
            const double cur_free_res = free_dof_l2_norm(res_total, is_essential);

            const double cur_tol = std::min(
                newton_rel_tol * ref_scale,
                std::max(
                    1.0e-15 * ref_scale,
                    newton_rel_tol * std::max(1.0e-30, std::abs(robin_tmp.current_a))));
            if (cur_free_res <= cur_tol) {
                newton_iters_out = it;
                converged_out = true;
                return true;
            }
            if (it == newton_max_iters) {
                newton_iters_out = it;
                return true;
            }

            neg_res = res_total;
            neg_res.Neg();
            uint32_t lin_iters = 0u;
            if (!solve_linear_system(
                    r_jac,
                    neg_res,
                    linear_rel_tol,
                    linear_max_iters,
                    delta_phi,
                    lin_iters,
                    solver_name_out,
                    error,
                    error_code_out)) {
                return false;
            }
            lin_iters_total += lin_iters;

            double step_norm = 0.0;
            for (int i = 0; i < vsize; ++i) {
                step_norm += delta_phi[i] * delta_phi[i];
            }
            step_norm = std::sqrt(step_norm);
            if (step_norm == 0.0) {
                newton_iters_out = it + 1u;
                converged_out = true;
                return true;
            }

            double alpha = 1.0;
            bool accepted = false;
            RobinIntegrals cand_integrals{};
            for (int ls = 0; ls < 12; ++ls) {
                phi_cand = phi;
                phi_cand.Add(alpha, delta_phi);
                assemble_barrier_terms(
                    barrier,
                    &phi_cand,
                    false,
                    &r_cand,
                    nullptr,
                    cand_integrals);
                k_bulk->Mult(phi_cand, k_phi);
                res_cand = k_phi;
                res_cand += r_cand;
                const double cand_norm = free_dof_l2_norm(res_cand, is_essential);
                if (cand_norm < cur_free_res || cand_norm <= newton_rel_tol * ref_scale) {
                    phi = phi_cand;
                    accepted = true;
                    break;
                }
                alpha *= 0.5;
            }
            if (!accepted) {
                phi.Add(alpha, delta_phi);
            }
            clamp_dirichlet(phi, v_minus, v_plus);
        }
        return true;
    }

    bool solve(
        const double *node_m_xyz,
        size_t node_m_len,
        const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
        double v_minus,
        double v_plus,
        double linear_rel_tol,
        uint32_t linear_max_iters,
        double newton_rel_tol,
        uint32_t newton_max_iters,
        bool force_linear_picard_only,
        const std::vector<double> *warm_start_phi,
        TunnelBarrierRobinSolution &out,
        std::vector<double> *out_facet_delta_phi,
        std::string &error,
        int *error_code_out = nullptr,
        double *out_tangent_conductance_s = nullptr)
    {
        if (!std::isfinite(v_minus) || !std::isfinite(v_plus)) {
            return set_invalid(error, error_code_out, "tunnel robin terminal potentials must be finite");
        }
        if (!normalize_magnetization(node_m_xyz, node_m_len, error, error_code_out)) {
            return false;
        }

        const int vsize = static_cast<int>(n_nodes);
        out.resolved_solver.clear();
        out.newton_iterations = 0u;
        out.linear_iterations_total = 0u;
        out.converged = false;
        if (out_tangent_conductance_s != nullptr) {
            *out_tangent_conductance_s = 0.0;
        }

        try {
            const double applied_dv = v_minus - v_plus;
            if (std::abs(applied_dv) <= 1.0e-30) {
                out.potential_v.assign(static_cast<size_t>(vsize), v_plus);
                for (uint32_t d = 0u; d < n_nodes; ++d) {
                    if (!active_dof[d]) {
                        out.potential_v[static_cast<size_t>(d)] = 0.0;
                    }
                }
                out.current_a = 0.0;
                out.mean_delta_phi_v = 0.0;
                out.max_abs_delta_phi_v = 0.0;
                out.terminal_current_a = 0.0;
                out.flux_balance_rel_error = 0.0;
                out.final_residual_norm = 0.0;
                out.newton_iterations = 0u;
                out.converged = true;
                out.resolved_solver = "zero_bias_tangent";
                if (out_facet_delta_phi != nullptr) {
                    out_facet_delta_phi->assign(minus_facets.size(), 0.0);
                }
                if (out_tangent_conductance_s != nullptr) {
                    mfem::SparseMatrix r_unit(vsize, vsize);
                    RobinIntegrals robin_unit{};
                    assemble_barrier_terms(
                        barrier,
                        nullptr,
                        true,
                        nullptr,
                        &r_unit,
                        robin_unit);
                    phi_dir = 0.0;
                    clamp_dirichlet(phi_dir, 1.0, 0.0);
                    k_bulk->Mult(phi_dir, k_phi);
                    r_unit.Mult(phi_dir, r_vec);
                    res_total = k_phi;
                    res_total += r_vec;
                    res_total.Neg();
                    uint32_t lin_iters = 0u;
                    if (!solve_linear_system(
                            r_unit,
                            res_total,
                            linear_rel_tol,
                            linear_max_iters,
                            delta_phi,
                            lin_iters,
                            out.resolved_solver,
                            error,
                            error_code_out)) {
                        return false;
                    }
                    out.linear_iterations_total += lin_iters;
                    phi_cand = phi_dir;
                    phi_cand += delta_phi;
                    clamp_dirichlet(phi_cand, 1.0, 0.0);
                    const double g_tan = assemble_barrier_tangent_conductance(
                        barrier,
                        nullptr,
                        phi_cand);
                    *out_tangent_conductance_s = g_tan;
                    out.resistance_ohm = (g_tan > 0.0) ? (1.0 / g_tan) : 0.0;
                } else {
                    out.resistance_ohm = 0.0;
                }
                return true;
            }

            phi_dir = 0.0;
            clamp_dirichlet(phi_dir, v_minus, v_plus);

            mfem::SparseMatrix r_picard(vsize, vsize);
            RobinIntegrals robin_tmp{};
            assemble_barrier_terms(
                barrier,
                nullptr,
                true,
                nullptr,
                &r_picard,
                robin_tmp);

            k_bulk->Mult(phi_dir, k_phi);
            r_picard.Mult(phi_dir, r_vec);
            res_total = k_phi;
            res_total += r_vec;
            const double ref_scale = std::max(1.0e-30, free_dof_l2_norm(res_total, is_essential));

            bool newton_converged = false;
            bool tried_warm = false;

            if (!force_linear_picard_only &&
                warm_start_phi != nullptr &&
                warm_start_phi->size() == static_cast<size_t>(n_nodes)) {
                tried_warm = true;
                std::copy(warm_start_phi->begin(), warm_start_phi->end(), phi.GetData());
                clamp_dirichlet(phi, v_minus, v_plus);
                if (!run_newton_loop(
                        barrier,
                        v_minus,
                        v_plus,
                        linear_rel_tol,
                        linear_max_iters,
                        newton_rel_tol,
                        newton_max_iters,
                        ref_scale,
                        out.newton_iterations,
                        out.linear_iterations_total,
                        newton_converged,
                        out.resolved_solver,
                        error,
                        error_code_out)) {
                    if (!tried_warm) {
                        return false;
                    }
                    // Fall back cleanly from a failed warm-start linear solve to fresh Picard init.
                    newton_converged = false;
                    error.clear();
                    if (error_code_out != nullptr) {
                        *error_code_out = FULLMAG_FEM_OK;
                    }
                }
            }

            if (!newton_converged) {
                phi = phi_dir;
                res_total.Neg();
                uint32_t lin_iters = 0u;
                if (!solve_linear_system(
                        r_picard,
                        res_total,
                        linear_rel_tol,
                        linear_max_iters,
                        delta_phi,
                        lin_iters,
                        out.resolved_solver,
                        error,
                        error_code_out)) {
                    return false;
                }
                out.linear_iterations_total += lin_iters;
                phi += delta_phi;
                clamp_dirichlet(phi, v_minus, v_plus);

                if (force_linear_picard_only) {
                    out.newton_iterations = 0u;
                    newton_converged = true;
                } else {
                    if (!run_newton_loop(
                            barrier,
                            v_minus,
                            v_plus,
                            linear_rel_tol,
                            linear_max_iters,
                            newton_rel_tol,
                            newton_max_iters,
                            ref_scale,
                            out.newton_iterations,
                            out.linear_iterations_total,
                            newton_converged,
                            out.resolved_solver,
                            error,
                            error_code_out)) {
                        return false;
                    }
                }
            }

            assemble_barrier_terms(
                barrier,
                &phi,
                false,
                &r_vec,
                nullptr,
                robin_tmp);
            k_bulk->Mult(phi, k_phi);
            res_total = k_phi;
            res_total += r_vec;
            out.final_residual_norm = free_dof_l2_norm(res_total, is_essential);

            double term_current = 0.0;
            for (uint32_t d : minus_term_nodes) {
                term_current += res_total[static_cast<int>(d)];
            }

            out.potential_v.assign(phi.HostRead(), phi.HostRead() + vsize);
            out.current_a = robin_tmp.current_a;
            out.mean_delta_phi_v = robin_tmp.mean_delta_phi_v;
            out.max_abs_delta_phi_v = robin_tmp.max_abs_delta_phi_v;
            out.terminal_current_a = term_current;
            out.flux_balance_rel_error =
                (std::abs(out.current_a) > 1.0e-30)
                    ? std::abs(out.terminal_current_a - out.current_a) / std::abs(out.current_a)
                    : std::abs(out.terminal_current_a);
            out.resistance_ohm =
                (std::abs(out.current_a) > 1.0e-30) ? (applied_dv / out.current_a) : 0.0;
            out.converged =
                newton_converged &&
                (force_linear_picard_only
                     ? (out.final_residual_norm <=
                        std::max(1.0e-12 * ref_scale, newton_rel_tol * ref_scale))
                     : true) ||
                (out.final_residual_norm <= newton_rel_tol * ref_scale);

            if (out_facet_delta_phi != nullptr) {
                out_facet_delta_phi->resize(minus_facets.size());
                for (size_t f = 0u; f < minus_facets.size(); ++f) {
                    double df = 0.0;
                    for (size_t a = 0u; a < 3u; ++a) {
                        df += phi[static_cast<int>(minus_facets[f][a])] -
                              phi[static_cast<int>(plus_facets[f][a])];
                    }
                    (*out_facet_delta_phi)[f] = df / 3.0;
                }
            }

            if (!out.converged) {
                return set_error(
                    error,
                    error_code_out,
                    FULLMAG_FEM_ERR_INTERNAL,
                    "FEM MTJ tunnel Robin Newton solver failed to reach newton_rel_tol");
            }
            if (out_tangent_conductance_s != nullptr) {
                if (force_linear_picard_only || is_linear_barrier(barrier)) {
                    *out_tangent_conductance_s = out.current_a / applied_dv;
                } else {
                    mfem::SparseMatrix r_jac(vsize, vsize);
                    RobinIntegrals robin_jac{};
                    assemble_barrier_terms(
                        barrier,
                        &phi,
                        true,
                        nullptr,
                        &r_jac,
                        robin_jac);
                    phi_dir = 0.0;
                    clamp_dirichlet(phi_dir, 1.0, 0.0);
                    k_bulk->Mult(phi_dir, k_phi);
                    r_jac.Mult(phi_dir, r_vec);
                    res_total = k_phi;
                    res_total += r_vec;
                    res_total.Neg();
                    uint32_t tan_lin_iters = 0u;
                    std::string tan_solver;
                    if (!solve_linear_system(
                            r_jac,
                            res_total,
                            linear_rel_tol,
                            linear_max_iters,
                            delta_phi,
                            tan_lin_iters,
                            tan_solver,
                            error,
                            error_code_out)) {
                        return false;
                    }
                    out.linear_iterations_total += tan_lin_iters;
                    phi_cand = phi_dir;
                    phi_cand += delta_phi;
                    clamp_dirichlet(phi_cand, 1.0, 0.0);
                    *out_tangent_conductance_s = assemble_barrier_tangent_conductance(
                        barrier,
                        &phi,
                        phi_cand);
                }
            }
            return true;
        } catch (const std::runtime_error &ex) {
            error = ex.what();
            if (error_code_out != nullptr) {
                const bool hypre_missing =
                    error.find("Hypre backend unavailable") != std::string::npos ||
                    error.find("unavailable") != std::string::npos;
                *error_code_out =
                    hypre_missing ? FULLMAG_FEM_ERR_UNAVAILABLE : FULLMAG_FEM_ERR_INTERNAL;
            }
            return false;
        } catch (const std::exception &ex) {
            return set_error(error, error_code_out, FULLMAG_FEM_ERR_INTERNAL, ex.what());
        }
    }
};

namespace {

bool build_session_from_inputs(
    const TunnelTopologyInputs &in,
    std::shared_ptr<TunnelBarrierRobinSession> &out_session,
    std::string &error,
    int *error_code_out)
{
    out_session.reset();
    if (in.mesh_state == nullptr || in.barrier == nullptr) {
        return set_invalid(error, error_code_out, "tunnel robin mesh/barrier inputs are null");
    }
    const auto &mesh_state = *in.mesh_state;
    const auto &barrier = *in.barrier;

    const bool is_volumetric_2b =
        (barrier.barrier_formulation == FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA);
    if (barrier.barrier_formulation != FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN && !is_volumetric_2b) {
        return set_invalid(
            error,
            error_code_out,
            "FEM MTJ transport supports barrier_formulation broken_h1_robin (0) or volumetric_effective_sigma (1) only");
    }
    if (!is_volumetric_2b && in.volumetric != nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "volumetric descriptor must be null when barrier_formulation is broken_h1_robin");
    }
    if (is_volumetric_2b) {
        if (in.volumetric == nullptr) {
            return set_invalid(
                error,
                error_code_out,
                "barrier_formulation=volumetric_effective_sigma requires volumetric barrier descriptor");
        }
        if (!validate_mtj_abi_prefix_v1(
                in.volumetric->prefix,
                FULLMAG_FEM_MTJ_VOLUMETRIC_BARRIER_DESC_V1_MIN_SIZE_V1,
                FULLMAG_MTJ_KNOWN_FEATURES_V2,
                "fullmag_fem_mtj_volumetric_barrier_desc_v1",
                error)) {
            return set_invalid(error, error_code_out, error);
        }
        if (!std::isfinite(in.volumetric->barrier_thickness_m) ||
            in.volumetric->barrier_thickness_m <= 0.0 ||
            in.volumetric->barrier_element_count == 0u ||
            in.volumetric->barrier_element_indices == nullptr ||
            in.volumetric->barrier_element_facet_indices == nullptr) {
            return set_invalid(
                error,
                error_code_out,
                "volumetric barrier descriptor requires barrier_thickness_m > 0, element_count > 0, and non-null index arrays");
        }
    }
    if (mesh_state.n_nodes == 0u || mesh_state.n_elements == 0u) {
        return set_invalid(error, error_code_out, "tunnel robin mesh has no nodes or elements");
    }
    if (in.element_count != mesh_state.n_elements || in.element_sigma_spm == nullptr) {
        return set_invalid(
            error, error_code_out, "tunnel robin element_sigma_spm length mismatch or null");
    }
    if (in.facet_count == 0u || in.minus_facet_nodes == nullptr || in.plus_facet_nodes == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "tunnel robin requires facet_count > 0 and non-null facet node arrays");
    }
    if (in.minus_terminal_node_count == 0u ||
        in.plus_terminal_node_count == 0u ||
        in.minus_terminal_nodes == nullptr ||
        in.plus_terminal_nodes == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "tunnel robin requires non-empty minus and plus terminal node lists");
    }
    if (!std::isfinite(in.linear_rel_tol) || in.linear_rel_tol <= 0.0 ||
        !std::isfinite(in.newton_rel_tol) || in.newton_rel_tol <= 0.0 ||
        in.linear_max_iters == 0u || in.newton_max_iters == 0u) {
        return set_invalid(
            error, error_code_out, "tunnel robin linear/Newton solver tolerances/limits are invalid");
    }
    if (!std::isfinite(barrier.g_p_s_per_m2) || barrier.g_p_s_per_m2 <= 0.0 ||
        !std::isfinite(barrier.g_ap_s_per_m2) || barrier.g_ap_s_per_m2 <= 0.0 ||
        !std::isfinite(barrier.v_half_v) ||
        !std::isfinite(barrier.bdr_c1_p_per_v) || !std::isfinite(barrier.bdr_c2_p_per_v2) ||
        !std::isfinite(barrier.bdr_c1_ap_per_v) || !std::isfinite(barrier.bdr_c2_ap_per_v2)) {
        return set_invalid(
            error, error_code_out, "tunnel barrier BDR conductance parameters must be finite and positive");
    }

    const uint32_t n_nodes = mesh_state.n_nodes;
    const uint32_t n_elements = mesh_state.n_elements;

    auto session = std::make_shared<TunnelBarrierRobinSession>();
    session->n_nodes = n_nodes;
    session->is_volumetric_2b = is_volumetric_2b;
    session->barrier_thickness_m = is_volumetric_2b ? in.volumetric->barrier_thickness_m : 0.0;
    session->element_sigma_spm.resize(n_elements);
    session->active_dof.assign(static_cast<size_t>(n_nodes), false);
    session->m_validation_dof.assign(static_cast<size_t>(n_nodes), false);

    for (uint32_t e = 0u; e < n_elements; ++e) {
        const double sig = in.element_sigma_spm[e];
        if (!std::isfinite(sig) || sig < 0.0) {
            return set_invalid(
                error, error_code_out, "element_sigma_spm entries must be finite and non-negative");
        }
        session->element_sigma_spm[e] = sig;
        if (sig <= 0.0) {
            continue;
        }
        const uint32_t begin = mesh_state.cell_offsets[e];
        const uint32_t end = mesh_state.cell_offsets[e + 1u];
        for (uint32_t idx = begin; idx < end; ++idx) {
            const uint32_t v = mesh_state.cell_nodes[idx];
            if (v >= n_nodes) {
                return set_invalid(error, error_code_out, "mesh cell node out of bounds");
            }
            session->active_dof[static_cast<size_t>(v)] = true;
            session->m_validation_dof[static_cast<size_t>(v)] = true;
        }
    }

    std::array<double, 3> stack_n{{0.0, 0.0, 1.0}};
    if (is_volumetric_2b) {
        const double nx = barrier.stack_normal_unit[0];
        const double ny = barrier.stack_normal_unit[1];
        const double nz = barrier.stack_normal_unit[2];
        const double nrm = std::sqrt(nx * nx + ny * ny + nz * nz);
        if (!std::isfinite(nx) || !std::isfinite(ny) || !std::isfinite(nz) || nrm <= 1.0e-12) {
            return set_invalid(
                error,
                error_code_out,
                "volumetric 2B barrier requires finite nonzero stack_normal_unit");
        }
        stack_n = {nx / nrm, ny / nrm, nz / nrm};

        const uint64_t bar_count = in.volumetric->barrier_element_count;
        session->bar_elems.reserve(static_cast<size_t>(bar_count));
        std::unordered_set<uint32_t> seen_bar_elems;
        seen_bar_elems.reserve(static_cast<size_t>(bar_count));
        for (uint64_t bi = 0u; bi < bar_count; ++bi) {
            const uint32_t elem_idx = in.volumetric->barrier_element_indices[bi];
            const uint32_t facet_idx = in.volumetric->barrier_element_facet_indices[bi];
            if (elem_idx >= n_elements) {
                return set_invalid(
                    error, error_code_out, "volumetric barrier_element_indices entry out of range");
            }
            if (facet_idx >= in.facet_count) {
                return set_invalid(
                    error,
                    error_code_out,
                    "volumetric barrier_element_facet_indices entry out of range");
            }
            if (!seen_bar_elems.insert(elem_idx).second) {
                return set_invalid(
                    error, error_code_out, "volumetric barrier_element_indices contains duplicate");
            }
            if (session->element_sigma_spm[elem_idx] != 0.0) {
                return set_invalid(
                    error,
                    error_code_out,
                    "volumetric barrier element unexpectedly carries nonzero bulk element_sigma_spm");
            }
            const uint32_t begin = mesh_state.cell_offsets[elem_idx];
            const uint32_t end = mesh_state.cell_offsets[elem_idx + 1u];
            if (end - begin != 6u ||
                mesh_state.cell_types[elem_idx] != FULLMAG_FEM_CELL_PRISM6) {
                return set_invalid(
                    error, error_code_out, "volumetric barrier element must be a Prism6 cell");
            }
            VolumetricBarrierElement be{};
            be.elem_idx = elem_idx;
            be.facet_idx = facet_idx;
            for (uint32_t a = 0u; a < 6u; ++a) {
                const uint32_t v = mesh_state.cell_nodes[begin + a];
                if (v >= n_nodes) {
                    return set_invalid(
                        error, error_code_out, "volumetric barrier element node out of range");
                }
                be.dofs[a] = v;
                session->active_dof[static_cast<size_t>(v)] = true;
            }
            session->bar_elems.push_back(be);
        }
    }

    std::unordered_set<uint32_t> minus_term_set;
    std::unordered_set<uint32_t> plus_term_set;
    session->minus_term_nodes.reserve(static_cast<size_t>(in.minus_terminal_node_count));
    for (uint64_t i = 0u; i < in.minus_terminal_node_count; ++i) {
        const uint32_t node = in.minus_terminal_nodes[i];
        if (node >= n_nodes) {
            return set_invalid(error, error_code_out, "minus_terminal_nodes entry out of range");
        }
        if (!session->active_dof[node]) {
            return set_invalid(
                error, error_code_out, "minus_terminal_nodes touches element with non-positive sigma");
        }
        if (minus_term_set.insert(node).second) {
            session->minus_term_nodes.push_back(node);
        }
    }
    session->plus_term_nodes.reserve(static_cast<size_t>(in.plus_terminal_node_count));
    for (uint64_t i = 0u; i < in.plus_terminal_node_count; ++i) {
        const uint32_t node = in.plus_terminal_nodes[i];
        if (node >= n_nodes) {
            return set_invalid(error, error_code_out, "plus_terminal_nodes entry out of range");
        }
        if (!session->active_dof[node]) {
            return set_invalid(
                error, error_code_out, "plus_terminal_nodes touches element with non-positive sigma");
        }
        if (minus_term_set.count(node) > 0u) {
            return set_invalid(error, error_code_out, "minus and plus terminals share a node");
        }
        if (plus_term_set.insert(node).second) {
            session->plus_term_nodes.push_back(node);
        }
    }

    const size_t n_facets = static_cast<size_t>(in.facet_count);
    session->minus_facets.resize(n_facets);
    session->plus_facets.resize(n_facets);
    session->facet_areas.assign(n_facets, 0.0);
    std::unordered_set<uint32_t> minus_facet_node_set;
    std::unordered_set<uint32_t> plus_facet_node_set;

    for (size_t f = 0u; f < n_facets; ++f) {
        for (size_t a = 0u; a < 3u; ++a) {
            const uint32_t mn = in.minus_facet_nodes[3u * f + a];
            const uint32_t pn = in.plus_facet_nodes[3u * f + a];
            if (mn >= n_nodes || pn >= n_nodes) {
                return set_invalid(error, error_code_out, "tunnel facet node index out of range");
            }
            if (!session->active_dof[mn] || !session->active_dof[pn]) {
                return set_invalid(
                    error, error_code_out, "tunnel facet attaches to non-conducting element");
            }
            session->minus_facets[f][a] = mn;
            session->plus_facets[f][a] = pn;
            minus_facet_node_set.insert(mn);
            plus_facet_node_set.insert(pn);
        }
        for (size_t a = 0u; a < 3u; ++a) {
            for (size_t b = a + 1u; b < 3u; ++b) {
                if (session->minus_facets[f][a] == session->minus_facets[f][b] ||
                    session->plus_facets[f][a] == session->plus_facets[f][b]) {
                    return set_invalid(
                        error, error_code_out, "tunnel facet contains repeated local vertices");
                }
            }
        }
        const double am = triangle_area_from_xyz(mesh_state.nodes_xyz, session->minus_facets[f]);
        const double ap = triangle_area_from_xyz(mesh_state.nodes_xyz, session->plus_facets[f]);
        if (!std::isfinite(am) || am <= 0.0 || !std::isfinite(ap) || ap <= 0.0) {
            return set_invalid(error, error_code_out, "tunnel facet has non-positive area");
        }
        if (std::abs(am - ap) > 1.0e-6 * std::max(am, ap)) {
            return set_invalid(
                error, error_code_out, "paired tunnel facets have mismatched triangle areas");
        }
        session->facet_areas[f] = 0.5 * (am + ap);
        session->total_area += session->facet_areas[f];
    }
    for (uint32_t mn : minus_facet_node_set) {
        if (plus_facet_node_set.count(mn) > 0u) {
            return set_invalid(
                error,
                error_code_out,
                "broken-H1 split DOF invariant violated: minus and plus facets share a node");
        }
    }

    try {
        FemMarkerMaps marker_maps;
        if (!build_mfem_mesh(mesh_state, session->mfem_mesh, error, &marker_maps)) {
            return set_invalid(error, error_code_out, error);
        }
        session->fec = std::make_unique<mfem::H1_FECollection>(1, 3);
        session->fes = std::make_unique<mfem::FiniteElementSpace>(
            session->mfem_mesh.get(), session->fec.get());
        if (!verify_mfem_local_node_ordering(mesh_state, *session->fes, error)) {
            return set_error(error, error_code_out, FULLMAG_FEM_ERR_INTERNAL, error);
        }

        if (is_volumetric_2b) {
            const double inv_tb = 1.0 / session->barrier_thickness_m;
            for (auto &be : session->bar_elems) {
                const int e = static_cast<int>(be.elem_idx);
                const mfem::FiniteElement *fe = session->fes->GetFE(e);
                mfem::ElementTransformation *T = session->mfem_mesh->GetElementTransformation(e);
                if (fe == nullptr || T == nullptr ||
                    fe->GetGeomType() != mfem::Geometry::PRISM) {
                    return set_invalid(
                        error,
                        error_code_out,
                        "volumetric 2B barrier element must have MFEM Prism geometry");
                }
                mfem::Array<int> mfem_dofs;
                session->fes->GetElementDofs(e, mfem_dofs);
                if (mfem_dofs.Size() != 6) {
                    return set_invalid(
                        error,
                        error_code_out,
                        "volumetric 2B barrier element must have 6 H1-P1 DOFs");
                }
                for (int a = 0; a < 6; ++a) {
                    be.dofs[static_cast<size_t>(a)] = static_cast<uint32_t>(mfem_dofs[a]);
                }
                const mfem::IntegrationRule &ir =
                    mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder());
                mfem::DenseMatrix dshape(6, 3);
                be.k_unit.fill(0.0);
                be.flux_vec.fill(0.0);
                for (int q_idx = 0; q_idx < ir.GetNPoints(); ++q_idx) {
                    const mfem::IntegrationPoint &ip = ir.IntPoint(q_idx);
                    T->SetIntPoint(&ip);
                    const double w_det_j = ip.weight * std::abs(T->Weight());
                    fe->CalcPhysDShape(*T, dshape);
                    for (int a = 0; a < 6; ++a) {
                        const double gx_a = dshape(a, 0);
                        const double gy_a = dshape(a, 1);
                        const double gz_a = dshape(a, 2);
                        const double gn =
                            gx_a * stack_n[0] + gy_a * stack_n[1] + gz_a * stack_n[2];
                        be.flux_vec[static_cast<size_t>(a)] -= inv_tb * w_det_j * gn;
                        for (int b = 0; b < 6; ++b) {
                            const double dot =
                                gx_a * dshape(b, 0) + gy_a * dshape(b, 1) + gz_a * dshape(b, 2);
                            be.k_unit[static_cast<size_t>(a * 6 + b)] += w_det_j * dot;
                        }
                    }
                }
            }
        }

        session->sigma_coeff = std::make_unique<ElementConductivityCoefficient>(
            session->element_sigma_spm.data(), static_cast<uint64_t>(n_elements));
        session->bulk_form = std::make_unique<mfem::BilinearForm>(session->fes.get());
        session->bulk_form->AddDomainIntegrator(
            new mfem::DiffusionIntegrator(*session->sigma_coeff));
        session->bulk_form->Assemble();
        session->bulk_form->Finalize();
        session->k_bulk = &session->bulk_form->SpMat();

        session->is_essential.assign(static_cast<size_t>(n_nodes), false);
        for (uint32_t d : session->minus_term_nodes) {
            session->is_essential[d] = true;
        }
        for (uint32_t d : session->plus_term_nodes) {
            session->is_essential[d] = true;
        }
        for (uint32_t d = 0u; d < n_nodes; ++d) {
            if (!session->active_dof[d]) {
                session->is_essential[d] = true;
            }
            if (session->is_essential[d]) {
                session->essential_dofs.push_back(static_cast<int>(d));
            }
        }
        session->quad = make_tri7_quadrature();

        const int vsize = static_cast<int>(n_nodes);
        session->phi.SetSize(vsize);
        session->phi_dir.SetSize(vsize);
        session->k_phi.SetSize(vsize);
        session->r_vec.SetSize(vsize);
        session->res_total.SetSize(vsize);
        session->delta_phi.SetSize(vsize);
        session->lin_residual.SetSize(vsize);
        session->corr.SetSize(vsize);
        session->neg_res.SetSize(vsize);
        session->phi_cand.SetSize(vsize);
        session->r_cand.SetSize(vsize);
        session->res_cand.SetSize(vsize);
        if (!session->initialize_oersted_geometry(mesh_state, error)) {
            return set_invalid(error, error_code_out, error);
        }
    } catch (const std::exception &ex) {
        return set_error(error, error_code_out, FULLMAG_FEM_ERR_INTERNAL, ex.what());
    }

    out_session = std::move(session);
    return true;
}

void populate_scaled_unit_solution(
    const std::shared_ptr<TunnelBarrierRobinSession> &session,
    double v_minus,
    double v_plus,
    TunnelTransportRuntimeState &state)
{
    const uint32_t n_nodes = session->n_nodes;
    const size_t n_facets = session->minus_facets.size();
    const double dv = v_minus - v_plus;

    state.potential_v.resize(static_cast<size_t>(n_nodes));
    if (std::abs(dv) <= 1.0e-30) {
        for (uint32_t d = 0u; d < n_nodes; ++d) {
            state.potential_v[d] = session->active_dof[d] ? v_plus : 0.0;
        }
        state.delta_phi_per_facet.assign(n_facets, 0.0);
        state.current_a = 0.0;
        state.terminal_current_a = 0.0;
        state.mean_delta_phi_v = 0.0;
        state.max_abs_delta_phi_v = 0.0;
        state.flux_balance_rel_error = 0.0;
        state.resistance_ohm = 0.0;
        state.last_newton_iterations = 0u;
        state.last_linear_iterations = 0u;
        state.last_converged = true;
        state.has_valid_solution = true;
        return;
    }

    for (uint32_t d = 0u; d < n_nodes; ++d) {
        state.potential_v[d] =
            session->active_dof[d] ? (v_plus + dv * state.unit_potential_v[d]) : 0.0;
    }
    state.delta_phi_per_facet.resize(n_facets);
    for (size_t f = 0u; f < n_facets; ++f) {
        double df = 0.0;
        for (size_t a = 0u; a < 3u; ++a) {
            df += state.potential_v[session->minus_facets[f][a]] -
                  state.potential_v[session->plus_facets[f][a]];
        }
        state.delta_phi_per_facet[f] = df / 3.0;
    }
    state.current_a = dv * state.unit_current_a;
    state.terminal_current_a = dv * state.unit_terminal_current_a;
    state.mean_delta_phi_v = dv * state.unit_mean_delta_phi_v;
    state.max_abs_delta_phi_v = std::abs(dv) * state.unit_max_abs_delta_phi_v;
    state.resistance_ohm = state.unit_resistance_ohm;
    state.flux_balance_rel_error = state.unit_flux_balance_rel_error;
    state.last_newton_iterations = 0u;
    state.last_converged = true;
    state.has_valid_solution = true;
}

void store_unit_solution(
    TunnelTransportRuntimeState &tt,
    const std::vector<std::array<uint32_t, 3>> &minus_facets,
    const std::vector<std::array<uint32_t, 3>> &plus_facets,
    TunnelBarrierRobinSolution &&sol)
{
    tt.unit_potential_v = std::move(sol.potential_v);
    tt.unit_current_a = sol.current_a;
    tt.unit_terminal_current_a = sol.terminal_current_a;
    tt.unit_mean_delta_phi_v = sol.mean_delta_phi_v;
    tt.unit_max_abs_delta_phi_v = sol.max_abs_delta_phi_v;
    tt.unit_resistance_ohm = sol.resistance_ohm;
    tt.unit_flux_balance_rel_error = sol.flux_balance_rel_error;
    tt.unit_delta_phi_per_facet.resize(minus_facets.size());
    for (size_t f = 0u; f < minus_facets.size(); ++f) {
        double df = 0.0;
        for (size_t a = 0u; a < 3u; ++a) {
            df += tt.unit_potential_v[minus_facets[f][a]] -
                  tt.unit_potential_v[plus_facets[f][a]];
        }
        tt.unit_delta_phi_per_facet[f] = df / 3.0;
    }
    tt.unit_potential_valid = true;
    tt.last_linear_iterations = sol.linear_iterations_total;
    tt.resolved_solver = std::move(sol.resolved_solver);
}

void publish_vcma_voltage_view(Context &ctx) noexcept
{
    auto &tt = ctx.tunnel_transport;
    if (!tt.vcma_bound || !ctx.interfacial_anisotropy.enabled) {
        return;
    }
    const size_t vcma_count = tt.vcma_facet_to_barrier_facet.size();
    tt.vcma_delta_phi_buffer.resize(vcma_count);
    for (size_t k = 0u; k < vcma_count; ++k) {
        const uint32_t f_idx = tt.vcma_facet_to_barrier_facet[k];
        tt.vcma_delta_phi_buffer[k] =
            (f_idx < tt.delta_phi_per_facet.size()) ? tt.delta_phi_per_facet[f_idx] : 0.0;
    }
    ctx.interfacial_anisotropy.barrier_voltage_view.host_delta_phi =
        tt.vcma_delta_phi_buffer.empty() ? nullptr : tt.vcma_delta_phi_buffer.data();
    ctx.interfacial_anisotropy.barrier_voltage_view.device_delta_phi = nullptr;
    ctx.interfacial_anisotropy.barrier_voltage_view.facet_count = static_cast<uint64_t>(vcma_count);
    ctx.interfacial_anisotropy.barrier_voltage_view.revision += 1u;
    ctx.interfacial_anisotropy.barrier_voltage_view.m_dependent_nonvariational = true;
    ctx.interfacial_anisotropy.m_dependent_nonvariational = true;
}

bool refresh_gpu_effective_fields_after_transport_config(
    Context &ctx,
    std::string &error)
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto &gpu = ctx.gpu_state.device;
    auto stream = static_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const int n = static_cast<int>(gpu.lifecycle.node_count);
    if (!gpu_rk_compute_effective_field_for_magnetization(
            ctx,
            gpu.magnetization.m,
            stream,
            n,
            ctx.state.current_time,
            "launch GPU tunnel transport refresh H_eff",
            error)) {
        return false;
    }
    const cudaError_t sync_rc = cudaStreamSynchronize(stream);
    if (sync_rc != cudaSuccess) {
        error = std::string("sync GPU tunnel transport refresh H_eff failed: ") +
                cudaGetErrorString(sync_rc);
        return false;
    }
    gpu.residency.source_of_truth = FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH;
    gpu.residency.device_state = FemGpuSyncState::DeviceDirty;
    gpu.residency.host_state = FemGpuSyncState::HostStale;
    return true;
#else
    (void)ctx;
    error = "GPU tunnel transport H_eff refresh requires FULLMAG_USE_CUDA=ON";
    return false;
#endif
}

} // namespace

bool solve_tunnel_barrier_robin_cpu(
    const fullmag_fem_tunnel_robin_problem_v1 &problem,
    const FemMeshRuntimeState &mesh_state,
    TunnelBarrierRobinSolution &out,
    std::string &error,
    int *error_code_out,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric)
{
    out = {};
    error.clear();
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_OK;
    }

    if (problem.node_count != mesh_state.n_nodes) {
        return set_invalid(
            error, error_code_out, "tunnel robin node_count mismatch with mesh descriptor");
    }

    TunnelTopologyInputs inputs{};
    inputs.mesh_state = &mesh_state;
    inputs.element_sigma_spm = problem.element_sigma_spm;
    inputs.element_count = problem.element_count;
    inputs.minus_facet_nodes = problem.minus_facet_nodes;
    inputs.plus_facet_nodes = problem.plus_facet_nodes;
    inputs.facet_count = problem.facet_count;
    inputs.barrier = problem.barrier;
    inputs.minus_terminal_nodes = problem.minus_terminal_nodes;
    inputs.minus_terminal_node_count = problem.minus_terminal_node_count;
    inputs.plus_terminal_nodes = problem.plus_terminal_nodes;
    inputs.plus_terminal_node_count = problem.plus_terminal_node_count;
    inputs.linear_rel_tol = problem.linear_rel_tol;
    inputs.linear_max_iters = problem.linear_max_iters;
    inputs.newton_max_iters = problem.newton_max_iters;
    inputs.newton_rel_tol = problem.newton_rel_tol;
    inputs.volumetric = volumetric;

    std::shared_ptr<TunnelBarrierRobinSession> session;
    if (!build_session_from_inputs(inputs, session, error, error_code_out)) {
        return false;
    }

    return session->solve(
        problem.node_m_xyz,
        static_cast<size_t>(problem.node_count) * 3u,
        *problem.barrier,
        problem.minus_terminal_potential_v,
        problem.plus_terminal_potential_v,
        problem.linear_rel_tol,
        problem.linear_max_iters,
        problem.newton_rel_tol,
        problem.newton_max_iters,
        false,
        nullptr,
        out,
        nullptr,
        error,
        error_code_out);
}

bool configure_tunnel_transport(
    Context &ctx,
    const fullmag_fem_mtj_tunnel_transport_config_v1 *config,
    std::string &error,
    int *error_code_out,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric)
{
    error.clear();
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_OK;
    }

    // Clear previous state cleanly.
    const bool had_vcma_bound = ctx.tunnel_transport.vcma_bound;
    ctx.tunnel_transport = TunnelTransportRuntimeState{};
    if (had_vcma_bound && ctx.interfacial_anisotropy.enabled) {
        ctx.interfacial_anisotropy.barrier_voltage_view = BarrierVoltageView{};
        ctx.interfacial_anisotropy.m_dependent_nonvariational = false;
    }
    ctx.stepper.workspace.fsal_valid = false;

    if (config == nullptr) {
        return true;
    }

    const bool gpu_device_active =
        (ctx.mfem_device.device_info_cache.is_gpu_enabled != 0) &&
        ctx.gpu_state.device.lifecycle.allocated;
    const bool gpu_requested =
        ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
        ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE ||
        ctx.gpu_state.device.lifecycle.allocated;
    if (gpu_requested && !gpu_device_active) {
        return set_error(
            error,
            error_code_out,
            FULLMAG_FEM_ERR_UNAVAILABLE,
            "FEM MTJ broken-H1 tunnel transport refused strict GPU request without active GPU device state");
    }
    if (gpu_device_active && !gpu_tunnel_transport_available()) {
        return set_error(
            error,
            error_code_out,
            FULLMAG_FEM_ERR_UNAVAILABLE,
            "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS (no silent CPU fallback)");
    }
    if (ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
        return set_invalid(
            error,
            error_code_out,
            "FEM MTJ broken-H1 tunnel transport requires FP64 (FULLMAG_FEM_PRECISION_DOUBLE)");
    }
    if (!validate_mtj_abi_prefix_v1(
            config->prefix,
            FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_CONFIG_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V2,
            "fullmag_fem_mtj_tunnel_transport_config_v1",
            error)) {
        return set_invalid(error, error_code_out, error);
    }
    if (config->barrier == nullptr) {
        return set_invalid(
            error, error_code_out, "fullmag_fem_mtj_tunnel_transport_config_v1.barrier is null");
    }
    if (!validate_mtj_abi_prefix_v1(
            config->barrier->prefix,
            FULLMAG_MTJ_TUNNEL_BARRIER_DESC_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V2,
            "fullmag_mtj_tunnel_barrier_desc_v1",
            error)) {
        return set_invalid(error, error_code_out, error);
    }
    if (volumetric == nullptr &&
        ((config->prefix.required_features & FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B) != 0u ||
         (config->barrier->prefix.required_features & FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B) != 0u)) {
        return set_invalid(
            error,
            error_code_out,
            "FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B requires non-null volumetric descriptor");
    }

    const auto &barrier = *config->barrier;
    if (!std::isfinite(barrier.v_breakdown_v) || barrier.v_breakdown_v <= 0.0) {
        return set_invalid(
            error, error_code_out, "tunnel barrier v_breakdown_v must be finite and positive");
    }
    if (barrier.breakdown_policy > FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD) {
        return set_invalid(
            error, error_code_out, "tunnel barrier breakdown_policy is invalid");
    }
    if (barrier.refresh_mode > FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) {
        return set_invalid(
            error, error_code_out, "tunnel barrier refresh_mode is invalid");
    }
    if (barrier.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD &&
        (!std::isfinite(barrier.refresh_epsilon_m) || barrier.refresh_epsilon_m <= 0.0)) {
        return set_invalid(
            error,
            error_code_out,
            "tunnel barrier magnetization_threshold refresh requires refresh_epsilon_m > 0");
    }
    if (barrier.refresh_mode == FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR &&
        (barrier.v_half_v > 0.0 ||
         barrier.bdr_c1_p_per_v != 0.0 ||
         barrier.bdr_c2_p_per_v2 != 0.0 ||
         barrier.bdr_c1_ap_per_v != 0.0 ||
         barrier.bdr_c2_ap_per_v2 != 0.0)) {
        return set_invalid(
            error,
            error_code_out,
            "unit_bias_linear refresh requires zero BDR coefficients and disabled v_half");
    }
    if (!std::isfinite(config->minus_terminal_potential_v) ||
        !std::isfinite(config->plus_terminal_potential_v)) {
        return set_invalid(
            error, error_code_out, "tunnel transport terminal potentials must be finite");
    }

    TunnelTopologyInputs inputs{};
    inputs.mesh_state = &ctx.mesh;
    inputs.element_sigma_spm = config->element_sigma_spm;
    inputs.element_count = config->element_count;
    inputs.minus_facet_nodes = config->minus_facet_nodes;
    inputs.plus_facet_nodes = config->plus_facet_nodes;
    inputs.facet_count = config->facet_count;
    inputs.barrier = config->barrier;
    inputs.minus_terminal_nodes = config->minus_terminal_nodes;
    inputs.minus_terminal_node_count = config->minus_terminal_node_count;
    inputs.plus_terminal_nodes = config->plus_terminal_nodes;
    inputs.plus_terminal_node_count = config->plus_terminal_node_count;
    inputs.linear_rel_tol = config->linear_rel_tol;
    inputs.linear_max_iters = config->linear_max_iters;
    inputs.newton_max_iters = config->newton_max_iters;
    inputs.newton_rel_tol = config->newton_rel_tol;
    inputs.volumetric = volumetric;

    std::shared_ptr<TunnelBarrierRobinSession> session;
    if (!build_session_from_inputs(inputs, session, error, error_code_out)) {
        return false;
    }

    auto &tt = ctx.tunnel_transport;
    tt.enabled = true;
    tt.interface_stt_enabled = config->enable_interface_stt != 0u;
    tt.vcma_bound = config->bind_vcma_voltage_view != 0u;
    tt.barrier = barrier;
    tt.minus_terminal_potential_v = config->minus_terminal_potential_v;
    tt.plus_terminal_potential_v = config->plus_terminal_potential_v;
    tt.linear_rel_tol = config->linear_rel_tol;
    tt.linear_max_iters = config->linear_max_iters;
    tt.newton_rel_tol = config->newton_rel_tol;
    tt.newton_max_iters = config->newton_max_iters;
    tt.potential_v.assign(static_cast<size_t>(ctx.mesh.n_nodes), 0.0);
    tt.unit_potential_v.assign(static_cast<size_t>(ctx.mesh.n_nodes), 0.0);
    tt.delta_phi_per_facet.assign(session->minus_facets.size(), 0.0);
    tt.unit_delta_phi_per_facet.assign(session->minus_facets.size(), 0.0);
    tt.session = session;

    // Precompute reference parallel 4T stack resistance R_{P,ref,4T} at zero bias (linearized G_P) on CPU only;
    // GPU computes R_{P,ref,4T} natively inside gpu_tunnel_transport_initialize (never touching CPU Hypre!).
    if (!gpu_device_active) {
        fullmag_mtj_tunnel_barrier_desc_v1 barrier_p0 = barrier;
        barrier_p0.v_half_v = 0.0;
        barrier_p0.bdr_c1_p_per_v = 0.0;
        barrier_p0.bdr_c2_p_per_v2 = 0.0;
        barrier_p0.bdr_c1_ap_per_v = 0.0;
        barrier_p0.bdr_c2_ap_per_v2 = 0.0;
        std::vector<double> m_parallel(static_cast<size_t>(ctx.mesh.n_nodes) * 3u, 0.0);
        for (uint32_t i = 0u; i < ctx.mesh.n_nodes; ++i) {
            m_parallel[static_cast<size_t>(i) * 3u + 2u] = 1.0;
        }
        TunnelBarrierRobinSolution sol_p;
        int p_err = FULLMAG_FEM_OK;
        if (!session->solve(
                m_parallel.data(),
                m_parallel.size(),
                barrier_p0,
                1.0,
                0.0,
                tt.linear_rel_tol,
                tt.linear_max_iters,
                tt.newton_rel_tol,
                tt.newton_max_iters,
                true,
                nullptr,
                sol_p,
                nullptr,
                error,
                &p_err)) {
            tt = TunnelTransportRuntimeState{};
            if (error_code_out != nullptr) {
                *error_code_out = (p_err == FULLMAG_FEM_OK) ? FULLMAG_FEM_ERR_INTERNAL : p_err;
            }
            return false;
        }
        tt.r_p_ref_4t_ohm = (sol_p.current_a > 0.0) ? (1.0 / sol_p.current_a) : 0.0;
    }

    // Collect sorted unique barrier interface node indices for threshold refresh checks.
    {
        std::vector<uint32_t> nodes;
        nodes.reserve(session->minus_facets.size() * 6u);
        for (const auto &tri : session->minus_facets) {
            nodes.insert(nodes.end(), tri.begin(), tri.end());
        }
        for (const auto &tri : session->plus_facets) {
            nodes.insert(nodes.end(), tri.begin(), tri.end());
        }
        std::sort(nodes.begin(), nodes.end());
        nodes.erase(std::unique(nodes.begin(), nodes.end()), nodes.end());
        tt.barrier_node_indices = std::move(nodes);
        tt.refresh_ref_m.assign(tt.barrier_node_indices.size() * 3u, 0.0);
    }

    if (tt.interface_stt_enabled) {
        if (!configure_interface_stt(
                ctx,
                tt.stt,
                barrier,
                session->minus_facets,
                session->plus_facets,
                session->facet_areas,
                error)) {
            tt = TunnelTransportRuntimeState{};
            return set_invalid(error, error_code_out, error);
        }
    }

    if (tt.vcma_bound) {
        if (!ctx.interfacial_anisotropy.enabled ||
            ctx.interfacial_anisotropy.vcma_facet_count == 0u) {
            tt = TunnelTransportRuntimeState{};
            return set_invalid(
                error,
                error_code_out,
                "bind_vcma_voltage_view requires interfacial_anisotropy configured with vcma_facet_count > 0");
        }
        std::map<std::array<uint32_t, 3>, uint32_t> facet_by_sorted_nodes;
        for (size_t f = 0u; f < session->minus_facets.size(); ++f) {
            facet_by_sorted_nodes.emplace(
                sorted_tri_key(session->minus_facets[f]), static_cast<uint32_t>(f));
            facet_by_sorted_nodes.emplace(
                sorted_tri_key(session->plus_facets[f]), static_cast<uint32_t>(f));
        }
        tt.vcma_facet_to_barrier_facet.resize(
            static_cast<size_t>(ctx.interfacial_anisotropy.vcma_facet_count));
        for (const auto &ipma_facet : ctx.interfacial_anisotropy.facets) {
            if (ipma_facet.dynamic_voltage_index < 0) {
                continue;
            }
            const auto it = facet_by_sorted_nodes.find(sorted_tri_key(ipma_facet.nodes));
            if (it == facet_by_sorted_nodes.end()) {
                tt = TunnelTransportRuntimeState{};
                return set_invalid(
                    error,
                    error_code_out,
                    "VCMA interfacial anisotropy facet could not be matched to any broken-H1 tunnel barrier facet");
            }
            tt.vcma_facet_to_barrier_facet[static_cast<size_t>(ipma_facet.dynamic_voltage_index)] =
                it->second;
        }
        tt.vcma_delta_phi_buffer.assign(
            static_cast<size_t>(ctx.interfacial_anisotropy.vcma_facet_count), 0.0);
        ctx.interfacial_anisotropy.barrier_voltage_view = BarrierVoltageView{
            tt.vcma_delta_phi_buffer.data(),
            nullptr,
            ctx.interfacial_anisotropy.vcma_facet_count,
            0u,
            true,
        };
        ctx.interfacial_anisotropy.m_dependent_nonvariational = true;
    }

    if (gpu_device_active) {
        TunnelBarrierGpuBuildInput build_in{};
        build_in.n_nodes = session->n_nodes;
        build_in.active_dof.resize(session->n_nodes, 0u);
        build_in.m_validation_dof.resize(session->n_nodes, 0u);
        build_in.is_essential.resize(session->n_nodes, 0u);
        for (uint32_t d = 0u; d < session->n_nodes; ++d) {
            build_in.active_dof[d] = session->active_dof[d] ? 1u : 0u;
            build_in.m_validation_dof[d] =
                session->m_validation_dof.empty()
                    ? build_in.active_dof[d]
                    : (session->m_validation_dof[d] ? 1u : 0u);
            build_in.is_essential[d] = session->is_essential[d] ? 1u : 0u;
        }
        build_in.minus_term_nodes = session->minus_term_nodes.data();
        build_in.minus_term_node_count = session->minus_term_nodes.size();
        build_in.plus_term_nodes = session->plus_term_nodes.data();
        build_in.plus_term_node_count = session->plus_term_nodes.size();
        build_in.barrier_node_indices =
            tt.barrier_node_indices.empty() ? nullptr : tt.barrier_node_indices.data();
        build_in.barrier_node_count = tt.barrier_node_indices.size();
        build_in.minus_facets = &session->minus_facets;
        build_in.plus_facets = &session->plus_facets;
        build_in.facet_areas = &session->facet_areas;
        build_in.total_area = session->total_area;
        build_in.vcma_facet_to_barrier_facet =
            tt.vcma_bound ? &tt.vcma_facet_to_barrier_facet : nullptr;
        build_in.k_bulk_row_ptr = session->k_bulk->HostReadI();
        build_in.k_bulk_col_idx = session->k_bulk->HostReadJ();
        build_in.k_bulk_vals = session->k_bulk->HostReadData();

        build_in.node_coords_xyz =
            session->node_coords_xyz.empty() ? nullptr : session->node_coords_xyz.data();
        build_in.elem_dof_offsets.reserve(session->oersted_elements.size() + 1u);
        build_in.elem_dof_offsets.push_back(0u);
        build_in.elem_sigma.reserve(session->oersted_elements.size());
        build_in.qpt_dshape_offsets.push_back(0u);
        for (uint32_t ei = 0u; ei < static_cast<uint32_t>(session->oersted_elements.size()); ++ei) {
            const auto &el = session->oersted_elements[ei];
            build_in.elem_sigma.push_back(el.sigma);
            for (int dof : el.dofs) {
                build_in.elem_dofs.push_back(static_cast<int32_t>(dof));
            }
            build_in.elem_dof_offsets.push_back(static_cast<uint32_t>(build_in.elem_dofs.size()));
            build_in.elem_center_dshape_xyz.insert(
                build_in.elem_center_dshape_xyz.end(),
                el.center_dshape_xyz.begin(),
                el.center_dshape_xyz.end());
            for (const auto &qp : el.qpts) {
                build_in.qpt_pos_x.push_back(qp.pos[0]);
                build_in.qpt_pos_y.push_back(qp.pos[1]);
                build_in.qpt_pos_z.push_back(qp.pos[2]);
                build_in.qpt_w_det_j.push_back(qp.w_det_j);
                build_in.qpt_elem_idx.push_back(ei);
                build_in.qpt_dshape_xyz.insert(
                    build_in.qpt_dshape_xyz.end(),
                    qp.dshape_xyz.begin(),
                    qp.dshape_xyz.end());
                build_in.qpt_dshape_offsets.push_back(
                    build_in.qpt_dshape_offsets.back() + static_cast<uint32_t>(el.dofs.size()));
            }
        }
        build_in.lead_pos_x.reserve(session->terminal_lead_qpts.size());
        build_in.lead_pos_y.reserve(session->terminal_lead_qpts.size());
        build_in.lead_pos_z.reserve(session->terminal_lead_qpts.size());
        build_in.lead_wq_area.reserve(session->terminal_lead_qpts.size());
        build_in.lead_elem_idx.reserve(session->terminal_lead_qpts.size());
        build_in.lead_is_top.reserve(session->terminal_lead_qpts.size());
        for (const auto &lqp : session->terminal_lead_qpts) {
            build_in.lead_pos_x.push_back(lqp.pos[0]);
            build_in.lead_pos_y.push_back(lqp.pos[1]);
            build_in.lead_pos_z.push_back(lqp.pos[2]);
            build_in.lead_wq_area.push_back(lqp.wq_area);
            build_in.lead_elem_idx.push_back(lqp.oersted_elem_idx);
            build_in.lead_is_top.push_back(lqp.is_top_lead ? 1u : 0u);
        }
        for (size_t f = 0u; f < session->minus_facets.size(); ++f) {
            const auto tri_c = [&](const std::array<uint32_t, 3> &tri) {
                std::array<double, 3> c{{0.0, 0.0, 0.0}};
                for (size_t a = 0u; a < 3u; ++a) {
                    const size_t b = static_cast<size_t>(tri[a]) * 3u;
                    c[0] += session->node_coords_xyz[b + 0u] / 3.0;
                    c[1] += session->node_coords_xyz[b + 1u] / 3.0;
                    c[2] += session->node_coords_xyz[b + 2u] / 3.0;
                }
                return c;
            };
            const auto cm = tri_c(session->minus_facets[f]);
            const auto cp = tri_c(session->plus_facets[f]);
            const double dx = cp[0] - cm[0];
            const double dy = cp[1] - cm[1];
            const double dz = cp[2] - cm[2];
            if (dx * dx + dy * dy + dz * dz > 1.0e-28) {
                TunnelGapFacetInput gf{};
                gf.facet_idx = static_cast<uint32_t>(f);
                gf.cx = 0.5 * (cm[0] + cp[0]);
                gf.cy = 0.5 * (cm[1] + cp[1]);
                gf.cz = 0.5 * (cm[2] + cp[2]);
                gf.dx = dx;
                gf.dy = dy;
                gf.dz = dz;
                build_in.gap_facets.push_back(gf);
            }
        }
        build_in.is_volumetric_2b = session->is_volumetric_2b;
        build_in.barrier_thickness_m = session->barrier_thickness_m;
        if (session->is_volumetric_2b) {
            const size_t nb = session->bar_elems.size();
            build_in.bar_elem_dofs.reserve(nb * 6u);
            build_in.bar_elem_facet_idx.reserve(nb);
            build_in.bar_elem_k_unit.reserve(nb * 36u);
            build_in.bar_elem_flux_vec.reserve(nb * 6u);
            for (const auto &be : session->bar_elems) {
                build_in.bar_elem_dofs.insert(
                    build_in.bar_elem_dofs.end(), be.dofs.begin(), be.dofs.end());
                build_in.bar_elem_facet_idx.push_back(be.facet_idx);
                build_in.bar_elem_k_unit.insert(
                    build_in.bar_elem_k_unit.end(), be.k_unit.begin(), be.k_unit.end());
                build_in.bar_elem_flux_vec.insert(
                    build_in.bar_elem_flux_vec.end(), be.flux_vec.begin(), be.flux_vec.end());
            }
        }
        build_in.stt = tt.interface_stt_enabled ? &tt.stt : nullptr;

        if (!gpu_tunnel_transport_initialize(ctx, build_in, error, error_code_out)) {
            const bool was_vcma = tt.vcma_bound;
            tt = TunnelTransportRuntimeState{};
            if (was_vcma && ctx.interfacial_anisotropy.enabled) {
                ctx.interfacial_anisotropy.barrier_voltage_view = BarrierVoltageView{};
                ctx.interfacial_anisotropy.m_dependent_nonvariational = false;
            }
            return false;
        }
        if (tt.vcma_bound) {
            ctx.interfacial_anisotropy.barrier_voltage_view = BarrierVoltageView{
                nullptr,
                gpu_tunnel_transport_device_vcma_delta_phi_ptr(ctx),
                ctx.interfacial_anisotropy.vcma_facet_count,
                0u,
                true,
            };
            ctx.interfacial_anisotropy.m_dependent_nonvariational = true;
        }

        if (!gpu_tunnel_transport_evaluate_stage(
                ctx,
                ctx.gpu_state.device.magnetization.m,
                ctx.gpu_state.cuda.compute_stream,
                ctx.state.current_time,
                0.0,
                true,
                error) ||
            !gpu_tunnel_transport_check_step_abort(
                ctx, ctx.gpu_state.cuda.compute_stream, error) ||
            !gpu_tunnel_transport_sync_host_state(ctx, error)) {
            const bool was_vcma = tt.vcma_bound;
            tt = TunnelTransportRuntimeState{};
            if (was_vcma && ctx.interfacial_anisotropy.enabled) {
                ctx.interfacial_anisotropy.barrier_voltage_view = BarrierVoltageView{};
                ctx.interfacial_anisotropy.m_dependent_nonvariational = false;
            }
            if (error_code_out != nullptr && *error_code_out == FULLMAG_FEM_OK) {
                *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
            }
            return false;
        }

        ctx.gpu_state.device.rk.fsal_valid = false;
        if (config->refresh_effective_fields != 0u) {
            if (!refresh_gpu_effective_fields_after_transport_config(ctx, error)) {
                if (error_code_out != nullptr) {
                    *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
                }
                return false;
            }
        }
        return true;
    }

    if (!evaluate_tunnel_transport_stage(ctx, ctx.state.m_xyz, ctx.state.current_time, 0u, error)) {
        const bool was_vcma = tt.vcma_bound;
        tt = TunnelTransportRuntimeState{};
        if (was_vcma && ctx.interfacial_anisotropy.enabled) {
            ctx.interfacial_anisotropy.barrier_voltage_view = BarrierVoltageView{};
            ctx.interfacial_anisotropy.m_dependent_nonvariational = false;
        }
        if (error_code_out != nullptr) {
            *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
        }
        return false;
    }

    if (config->refresh_effective_fields != 0u) {
        if (!compute_effective_fields_for_magnetization(
                ctx,
                ctx.state.m_xyz,
                ctx.state.current_time,
                ctx.exchange.h_xyz,
                ctx.demag.h_xyz,
                ctx.effective_field.h_xyz,
                nullptr,
                nullptr,
                false,
                nullptr,
                error,
                0u)) {
            if (error_code_out != nullptr) {
                *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
            }
            return false;
        }
    }

    return true;
}

bool configure_tunnel_circuit(
    Context &ctx,
    const fullmag_fem_mtj_circuit_config_v1 *config,
    std::string &error,
    int *error_code_out)
{
    error.clear();
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_OK;
    }

    auto &tt = ctx.tunnel_transport;
    if (config == nullptr) {
        tt.circuit_enabled = false;
        tt.oersted_enabled = false;
        tt.oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
        tt.circuit.reset();
        tt.field_line_h_basis_xyz.clear();
        tt.oersted_h_xyz.clear();
        gpu_tunnel_transport_clear_circuit_and_oersted(ctx);
        ctx.stepper.workspace.fsal_valid = false;
        ctx.gpu_state.device.rk.fsal_valid = false;
        return true;
    }

    const bool gpu_device_active =
        (ctx.mfem_device.device_info_cache.is_gpu_enabled != 0) &&
        ctx.gpu_state.device.lifecycle.allocated;
    const bool gpu_requested =
        ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
        ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE ||
        ctx.gpu_state.device.lifecycle.allocated;
    if (gpu_requested && !gpu_device_active) {
        return set_error(
            error,
            error_code_out,
            FULLMAG_FEM_ERR_UNAVAILABLE,
            "FEM MTJ ExternalCircuit DAE refused strict GPU request without active GPU device state");
    }
    if (gpu_device_active && !gpu_tunnel_transport_available()) {
        return set_error(
            error,
            error_code_out,
            FULLMAG_FEM_ERR_UNAVAILABLE,
            "FEM GPU MTJ ExternalCircuit DAE requires CUDA + cuDSS (no silent CPU fallback)");
    }
    if (!tt.enabled || tt.session == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "fullmag_fem_mtj_configure_circuit_v1 requires tunnel_transport to be configured first");
    }
    if (ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
        return set_invalid(
            error,
            error_code_out,
            "FEM MTJ ExternalCircuit DAE requires FP64 (FULLMAG_FEM_PRECISION_DOUBLE)");
    }
    if (!validate_mtj_abi_prefix_v1(
            config->prefix,
            FULLMAG_FEM_MTJ_CIRCUIT_CONFIG_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_fem_mtj_circuit_config_v1",
            error)) {
        return set_invalid(error, error_code_out, error);
    }
    const bool enable_circuit =
        (config->prefix.required_features & FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE) != 0u ||
        (config->base.prefix.required_features & FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE) != 0u;
    const bool enable_oersted = config->oersted_enabled != 0u;
    if (!enable_circuit && !enable_oersted) {
        return set_invalid(
            error,
            error_code_out,
            "fullmag_fem_mtj_configure_circuit_v1 requires external circuit and/or Oersted enabled");
    }
    if (enable_circuit &&
        !validate_mtj_abi_prefix_v1(
            config->base.prefix,
            FULLMAG_MTJ_CIRCUIT_DESC_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_mtj_circuit_desc_v1",
            error)) {
        return set_invalid(error, error_code_out, error);
    }
    if (config->oersted_lead_closure > FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z) {
        return set_invalid(
            error, error_code_out, "mtj_circuit invalid oersted_lead_closure policy");
    }
    const uint64_t expected_field_len = static_cast<uint64_t>(ctx.mesh.n_nodes) * 3ull;
    if (config->field_line_h_basis_len > 0u) {
        if (config->field_line_h_basis_xyz == nullptr ||
            config->field_line_h_basis_len != expected_field_len) {
            return set_invalid(
                error,
                error_code_out,
                "fullmag_fem_mtj_circuit_config_v1 field_line_h_basis_xyz pointer/length mismatch");
        }
        for (uint64_t i = 0u; i < config->field_line_h_basis_len; ++i) {
            if (!std::isfinite(config->field_line_h_basis_xyz[i])) {
                return set_invalid(
                    error,
                    error_code_out,
                    "fullmag_fem_mtj_circuit_config_v1 field_line_h_basis_xyz contains non-finite value");
            }
        }
    }
    if (config->dc_envelope_program_len > 0u && config->dc_envelope_program == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "fullmag_fem_mtj_circuit_config_v1 dc_envelope_program is null");
    }
    if (config->fl_ext_program_len > 0u && config->fl_ext_program == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "fullmag_fem_mtj_circuit_config_v1 fl_ext_program is null");
    }

    std::shared_ptr<MtjCircuitBridge> bridge;
    MtjCircuitBridgeConfig bcfg{};
    if (enable_circuit) {
        bcfg.topology = config->base.topology;
        bcfg.dc_source_kind = config->base.dc_source_kind;
        bcfg.rf_enabled = config->base.rf_enabled;
        bcfg.has_r_load = config->base.has_r_load;
        bcfg.ideal_bias_tee = config->ideal_bias_tee;
        bcfg.lockin_enabled = config->lockin_enabled;
        bcfg.newton_max_iters = config->newton_max_iters;
        bcfg.z0_ohm = config->base.z0_ohm;
        bcfg.r_series_ohm = config->base.r_series_ohm;
        bcfg.r_shunt_ohm = config->base.r_shunt_ohm;
        bcfg.c_pad_f = config->base.c_pad_f;
        bcfg.l_field_line_h = config->base.l_field_line_h;
        bcfg.bias_tee_c_f = config->base.bias_tee_c_f;
        bcfg.bias_tee_l_h = config->base.bias_tee_l_h;
        bcfg.r_load_ohm = config->base.r_load_ohm;
        bcfg.dc_bias_si = config->base.dc_bias_si;
        bcfg.rf_v_th_peak_v = config->base.rf_v_th_peak_v;
        bcfg.rf_frequency_hz = config->base.rf_frequency_hz;
        bcfg.rf_phase_rad = config->base.rf_phase_rad;
        bcfg.newton_tol_v = config->newton_tol_v;
        bcfg.lockin_window_start_s = config->lockin_window_start_s;
        bcfg.lockin_window_end_s = config->lockin_window_end_s;
        bcfg.fl_ext_current_a = config->fl_ext_current_a;
        bcfg.v_dc_baseline_v = config->v_dc_baseline_v;
        bcfg.r_p_ref_4t_ohm = tt.r_p_ref_4t_ohm;
        bcfg.v_breakdown_v = tt.barrier.v_breakdown_v;
        if (config->dc_envelope_program_len > 0u) {
            bcfg.dc_envelope_program.assign(
                config->dc_envelope_program,
                config->dc_envelope_program + config->dc_envelope_program_len);
        }
        if (config->fl_ext_program_len > 0u) {
            bcfg.fl_ext_program.assign(
                config->fl_ext_program,
                config->fl_ext_program + config->fl_ext_program_len);
        }

        if (!gpu_device_active) {
            bridge = std::make_shared<MtjCircuitBridge>();
            if (!bridge->initialize(bcfg, error)) {
                return set_invalid(error, error_code_out, error);
            }
        }
    }

    const auto prev_circuit = tt.circuit;
    const bool prev_circuit_enabled = tt.circuit_enabled;
    const bool prev_oersted_enabled = tt.oersted_enabled;
    const uint32_t prev_closure = tt.oersted_lead_closure;
    auto prev_basis = tt.field_line_h_basis_xyz;
    auto prev_oersted_h = tt.oersted_h_xyz;

    tt.circuit = std::move(bridge);
    tt.circuit_enabled = enable_circuit;
    tt.oersted_enabled = enable_oersted;
    tt.oersted_lead_closure = config->oersted_lead_closure;
    if (config->field_line_h_basis_len > 0u) {
        tt.field_line_h_basis_xyz.assign(
            config->field_line_h_basis_xyz,
            config->field_line_h_basis_xyz + config->field_line_h_basis_len);
    } else if (!enable_oersted ||
               (enable_circuit &&
                config->base.topology == FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL)) {
        tt.field_line_h_basis_xyz.clear();
    }
    if (tt.oersted_enabled) {
        tt.oersted_h_xyz.assign(static_cast<size_t>(expected_field_len), 0.0);
    } else {
        tt.oersted_h_xyz.clear();
    }
    tt.has_valid_solution = false;
    tt.unit_potential_valid = false;
    tt.breakdown_triggered = false;
    ctx.stepper.workspace.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_valid = false;

    if (gpu_device_active) {
        if (!gpu_tunnel_transport_configure_circuit(
                ctx,
                enable_circuit ? &bcfg : nullptr,
                enable_oersted,
                config->oersted_lead_closure,
                tt.field_line_h_basis_xyz,
                error,
                error_code_out)) {
            tt.circuit_enabled = prev_circuit_enabled;
            tt.oersted_enabled = prev_oersted_enabled;
            tt.oersted_lead_closure = prev_closure;
            tt.circuit = prev_circuit;
            tt.field_line_h_basis_xyz = std::move(prev_basis);
            tt.oersted_h_xyz = std::move(prev_oersted_h);
            return false;
        }
        if (!gpu_tunnel_transport_evaluate_stage(
                ctx,
                ctx.gpu_state.device.magnetization.m,
                ctx.gpu_state.cuda.compute_stream,
                ctx.state.current_time,
                0.0,
                true,
                error) ||
            !gpu_tunnel_transport_check_step_abort(
                ctx, ctx.gpu_state.cuda.compute_stream, error) ||
            !gpu_tunnel_transport_sync_host_state(ctx, error)) {
            tt.circuit_enabled = prev_circuit_enabled;
            tt.oersted_enabled = prev_oersted_enabled;
            tt.oersted_lead_closure = prev_closure;
            tt.circuit = prev_circuit;
            tt.field_line_h_basis_xyz = std::move(prev_basis);
            tt.oersted_h_xyz = std::move(prev_oersted_h);
            gpu_tunnel_transport_clear_circuit_and_oersted(ctx);
            if (error_code_out != nullptr) {
                *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
            }
            return false;
        }
        if (config->refresh_effective_fields != 0u) {
            if (!refresh_gpu_effective_fields_after_transport_config(ctx, error)) {
                if (error_code_out != nullptr) {
                    *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
                }
                return false;
            }
        }
        return true;
    }

    if (!evaluate_tunnel_transport_stage(ctx, ctx.state.m_xyz, ctx.state.current_time, 0u, error)) {
        tt.circuit_enabled = prev_circuit_enabled;
        tt.oersted_enabled = prev_oersted_enabled;
        tt.oersted_lead_closure = prev_closure;
        tt.circuit = prev_circuit;
        tt.field_line_h_basis_xyz = std::move(prev_basis);
        tt.oersted_h_xyz = std::move(prev_oersted_h);
        if (error_code_out != nullptr) {
            *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
        }
        return false;
    }

    if (config->refresh_effective_fields != 0u) {
        if (!compute_effective_fields_for_magnetization(
                ctx,
                ctx.state.m_xyz,
                ctx.state.current_time,
                ctx.exchange.h_xyz,
                ctx.demag.h_xyz,
                ctx.effective_field.h_xyz,
                nullptr,
                nullptr,
                false,
                nullptr,
                error,
                0u)) {
            if (error_code_out != nullptr) {
                *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
            }
            return false;
        }
    }

    return true;
}

bool evaluate_tunnel_transport_stage(
    Context &ctx,
    const std::vector<double> &m_xyz,
    double evaluation_time_s,
    uint64_t stage_identity,
    std::string &error)
{
    (void)stage_identity;

    auto &tt = ctx.tunnel_transport;
    if (!tt.enabled) {
        return true;
    }
    if (tt.session == nullptr) {
        error = "tunnel_transport enabled without an active TunnelBarrierRobinSession";
        return false;
    }
    const bool gpu_requested =
        ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
        ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE ||
        ctx.gpu_state.device.lifecycle.allocated;
    if (gpu_requested) {
        error = "FEM MTJ broken-H1 tunnel transport refused on GPU lane without CPU fallback";
        return false;
    }
    if (m_xyz.size() != static_cast<size_t>(tt.session->n_nodes) * 3u) {
        error = "tunnel transport stage m_xyz length mismatch";
        return false;
    }

    tt.last_stage_time_s = evaluation_time_s;

    auto mag_within_threshold = [&]() -> bool {
        if (tt.barrier.refresh_mode != FULLMAG_MTJ_REFRESH_MAG_THRESHOLD ||
            !tt.has_valid_solution ||
            tt.refresh_ref_m.size() != tt.barrier_node_indices.size() * 3u) {
            return false;
        }
        double max_dm_sq = 0.0;
        const size_t n_bn = tt.barrier_node_indices.size();
        for (size_t k = 0u; k < n_bn; ++k) {
            const size_t b = static_cast<size_t>(tt.barrier_node_indices[k]) * 3u;
            const size_t rb = k * 3u;
            const double dx = m_xyz[b + 0u] - tt.refresh_ref_m[rb + 0u];
            const double dy = m_xyz[b + 1u] - tt.refresh_ref_m[rb + 1u];
            const double dz = m_xyz[b + 2u] - tt.refresh_ref_m[rb + 2u];
            const double dsq = dx * dx + dy * dy + dz * dz;
            if (dsq > max_dm_sq) {
                max_dm_sq = dsq;
            }
        }
        return std::sqrt(max_dm_sq) < tt.barrier.refresh_epsilon_m;
    };

    auto update_refresh_ref_m = [&]() {
        if (tt.barrier.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) {
            const size_t n_bn = tt.barrier_node_indices.size();
            tt.refresh_ref_m.resize(n_bn * 3u);
            for (size_t k = 0u; k < n_bn; ++k) {
                const size_t b = static_cast<size_t>(tt.barrier_node_indices[k]) * 3u;
                const size_t rb = k * 3u;
                tt.refresh_ref_m[rb + 0u] = m_xyz[b + 0u];
                tt.refresh_ref_m[rb + 1u] = m_xyz[b + 1u];
                tt.refresh_ref_m[rb + 2u] = m_xyz[b + 2u];
            }
        }
    };

    if (tt.circuit_enabled) {
        if (tt.circuit == nullptr) {
            error = "tunnel_transport circuit_enabled without an active MtjCircuitBridge";
            return false;
        }
        const double dt_stage_s = std::max(0.0, evaluation_time_s - ctx.state.current_time);
        const bool linear_bar = is_linear_barrier(tt.barrier);

        if (linear_bar) {
            const bool cache_hit = mag_within_threshold() && tt.unit_potential_valid;
            if (cache_hit) {
                tt.cache_hit_count += 1u;
            } else {
                TunnelBarrierRobinSolution unit_sol;
                int err_code = FULLMAG_FEM_OK;
                if (!tt.session->solve(
                        m_xyz.data(),
                        m_xyz.size(),
                        tt.barrier,
                        1.0,
                        0.0,
                        tt.linear_rel_tol,
                        tt.linear_max_iters,
                        tt.newton_rel_tol,
                        tt.newton_max_iters,
                        true,
                        nullptr,
                        unit_sol,
                        nullptr,
                        error,
                        &err_code)) {
                    return false;
                }
                store_unit_solution(
                    tt,
                    tt.session->minus_facets,
                    tt.session->plus_facets,
                    std::move(unit_sol));
                tt.solve_count += 1u;
                update_refresh_ref_m();
            }

            struct LinearIvCtx {
                double g_unit_s = 0.0;
            } lin_ctx{tt.unit_current_a};

            const auto linear_iv_cb = [](
                void *user_data,
                double v_junc,
                double &out_i_mtj,
                double &out_g_tan) {
                const auto *c = static_cast<const LinearIvCtx *>(user_data);
                out_i_mtj = c->g_unit_s * v_junc;
                out_g_tan = c->g_unit_s;
            };

            if (!tt.circuit->solve_stage(
                    evaluation_time_s, dt_stage_s, linear_iv_cb, &lin_ctx, error)) {
                return false;
            }

            const double v_junc = tt.circuit->stage_v_junc_v();
            tt.minus_terminal_potential_v = v_junc;
            tt.plus_terminal_potential_v = 0.0;
            populate_scaled_unit_solution(tt.session, v_junc, 0.0, tt);
            if (tt.unit_resistance_ohm > 0.0) {
                tt.resistance_ohm = tt.unit_resistance_ohm;
            }
        } else {
            struct NonlinearIvCtx {
                TunnelBarrierRobinSession *session = nullptr;
                const double *m_xyz = nullptr;
                size_t m_len = 0u;
                const fullmag_mtj_tunnel_barrier_desc_v1 *barrier = nullptr;
                double linear_rel_tol = 1.0e-12;
                uint32_t linear_max_iters = 2000u;
                double newton_rel_tol = 1.0e-10;
                uint32_t newton_max_iters = 30u;
                std::vector<double> initial_warm_phi;
                bool has_initial_warm = false;
                TunnelBarrierRobinSolution last_sol{};
                std::vector<double> last_facet_dphi;
                double last_v_junc = 0.0;
                double last_g_tan = 0.0;
                bool has_last = false;
                uint32_t newton_sum = 0u;
                uint32_t lin_sum = 0u;
                uint64_t robin_calls = 0u;
                bool failed = false;
                std::string inner_error;
            } nl_ctx;

            nl_ctx.session = tt.session.get();
            nl_ctx.m_xyz = m_xyz.data();
            nl_ctx.m_len = m_xyz.size();
            nl_ctx.barrier = &tt.barrier;
            nl_ctx.linear_rel_tol = tt.linear_rel_tol;
            nl_ctx.linear_max_iters = tt.linear_max_iters;
            nl_ctx.newton_rel_tol = tt.newton_rel_tol;
            nl_ctx.newton_max_iters = tt.newton_max_iters;
            if (tt.has_valid_solution &&
                tt.potential_v.size() == static_cast<size_t>(tt.session->n_nodes)) {
                nl_ctx.initial_warm_phi = tt.potential_v;
                nl_ctx.has_initial_warm = true;
            }

            const auto nonlinear_iv_cb = [](
                void *user_data,
                double v_junc,
                double &out_i_mtj,
                double &out_g_tan) {
                auto *c = static_cast<NonlinearIvCtx *>(user_data);
                if (c->failed) {
                    out_i_mtj = 0.0;
                    out_g_tan = -1.0;
                    return;
                }
                if (c->has_last && v_junc == c->last_v_junc) {
                    out_i_mtj = c->last_sol.current_a;
                    out_g_tan = c->last_g_tan;
                    return;
                }
                const std::vector<double> *warm_ptr = nullptr;
                if (c->has_last &&
                    c->last_sol.potential_v.size() == static_cast<size_t>(c->session->n_nodes)) {
                    warm_ptr = &c->last_sol.potential_v;
                } else if (c->has_initial_warm) {
                    warm_ptr = &c->initial_warm_phi;
                }
                TunnelBarrierRobinSolution sol;
                std::vector<double> facet_dphi;
                int err_code = FULLMAG_FEM_OK;
                std::string err;
                double g_tan = 0.0;
                if (!c->session->solve(
                        c->m_xyz,
                        c->m_len,
                        *c->barrier,
                        v_junc,
                        0.0,
                        c->linear_rel_tol,
                        c->linear_max_iters,
                        c->newton_rel_tol,
                        c->newton_max_iters,
                        false,
                        warm_ptr,
                        sol,
                        &facet_dphi,
                        err,
                        &err_code,
                        &g_tan)) {
                    c->failed = true;
                    c->inner_error = std::move(err);
                    out_i_mtj = 0.0;
                    out_g_tan = -1.0;
                    return;
                }
                c->newton_sum += sol.newton_iterations;
                c->lin_sum += sol.linear_iterations_total;
                c->robin_calls += 1u;
                c->last_sol = std::move(sol);
                c->last_facet_dphi = std::move(facet_dphi);
                c->last_v_junc = v_junc;
                c->last_g_tan = g_tan;
                c->has_last = true;
                out_i_mtj = c->last_sol.current_a;
                out_g_tan = c->last_g_tan;
            };

            std::string stage_err;
            const bool circuit_ok = tt.circuit->solve_stage(
                evaluation_time_s, dt_stage_s, nonlinear_iv_cb, &nl_ctx, stage_err);
            if (nl_ctx.failed) {
                error = nl_ctx.inner_error;
                return false;
            }
            if (!circuit_ok) {
                error = std::move(stage_err);
                return false;
            }

            const double v_junc = tt.circuit->stage_v_junc_v();
            if (!nl_ctx.has_last ||
                std::abs(nl_ctx.last_v_junc - v_junc) >
                    1.0e-13 * std::max(1.0, std::abs(v_junc))) {
                const std::vector<double> *warm_ptr =
                    nl_ctx.has_last
                        ? &nl_ctx.last_sol.potential_v
                        : (nl_ctx.has_initial_warm ? &nl_ctx.initial_warm_phi : nullptr);
                int err_code = FULLMAG_FEM_OK;
                double g_tan = 0.0;
                if (!tt.session->solve(
                        m_xyz.data(),
                        m_xyz.size(),
                        tt.barrier,
                        v_junc,
                        0.0,
                        tt.linear_rel_tol,
                        tt.linear_max_iters,
                        tt.newton_rel_tol,
                        tt.newton_max_iters,
                        false,
                        warm_ptr,
                        nl_ctx.last_sol,
                        &nl_ctx.last_facet_dphi,
                        error,
                        &err_code,
                        &g_tan)) {
                    return false;
                }
                nl_ctx.robin_calls += 1u;
            }

            tt.potential_v = std::move(nl_ctx.last_sol.potential_v);
            tt.delta_phi_per_facet = std::move(nl_ctx.last_facet_dphi);
            tt.current_a = nl_ctx.last_sol.current_a;
            tt.terminal_current_a = nl_ctx.last_sol.terminal_current_a;
            tt.mean_delta_phi_v = nl_ctx.last_sol.mean_delta_phi_v;
            tt.max_abs_delta_phi_v = nl_ctx.last_sol.max_abs_delta_phi_v;
            tt.resistance_ohm = nl_ctx.last_sol.resistance_ohm;
            tt.flux_balance_rel_error = nl_ctx.last_sol.flux_balance_rel_error;
            tt.last_newton_iterations = nl_ctx.newton_sum;
            tt.last_linear_iterations = nl_ctx.lin_sum;
            tt.last_converged = nl_ctx.last_sol.converged;
            tt.has_valid_solution = true;
            tt.solve_count += nl_ctx.robin_calls;
            tt.resolved_solver = std::move(nl_ctx.last_sol.resolved_solver);
            tt.minus_terminal_potential_v = v_junc;
            tt.plus_terminal_potential_v = 0.0;
            update_refresh_ref_m();
        }

        tt.circuit->set_stage_max_barrier_voltage(tt.max_abs_delta_phi_v);
    } else {
        const bool skip_solve = mag_within_threshold();
        if (skip_solve) {
            tt.cache_hit_count += 1u;
        } else {
            if (tt.barrier.refresh_mode == FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR) {
                const double dv = tt.minus_terminal_potential_v - tt.plus_terminal_potential_v;
                if (std::abs(dv) > 1.0e-30) {
                    TunnelBarrierRobinSolution sol;
                    int err_code = FULLMAG_FEM_OK;
                    if (!tt.session->solve(
                            m_xyz.data(),
                            m_xyz.size(),
                            tt.barrier,
                            1.0,
                            0.0,
                            tt.linear_rel_tol,
                            tt.linear_max_iters,
                            tt.newton_rel_tol,
                            tt.newton_max_iters,
                            true,
                            nullptr,
                            sol,
                            nullptr,
                            error,
                            &err_code)) {
                        return false;
                    }
                    store_unit_solution(
                        tt,
                        tt.session->minus_facets,
                        tt.session->plus_facets,
                        std::move(sol));
                } else {
                    tt.last_linear_iterations = 0u;
                    tt.resolved_solver = "zero_bias_shortcut";
                }
                populate_scaled_unit_solution(
                    tt.session,
                    tt.minus_terminal_potential_v,
                    tt.plus_terminal_potential_v,
                    tt);
                tt.solve_count += 1u;
            } else {
                TunnelBarrierRobinSolution sol;
                sol.potential_v.swap(tt.potential_v);
                int err_code = FULLMAG_FEM_OK;
                const bool can_warm =
                    tt.has_valid_solution &&
                    sol.potential_v.size() == static_cast<size_t>(tt.session->n_nodes);
                // Move into local ref so warm_start_phi stays separate from out.potential_v.
                std::vector<double> warm_copy;
                const std::vector<double> *warm_ptr = nullptr;
                if (can_warm) {
                    warm_copy.swap(sol.potential_v);
                    warm_ptr = &warm_copy;
                    sol.potential_v.resize(warm_copy.size());
                }
                if (!tt.session->solve(
                        m_xyz.data(),
                        m_xyz.size(),
                        tt.barrier,
                        tt.minus_terminal_potential_v,
                        tt.plus_terminal_potential_v,
                        tt.linear_rel_tol,
                        tt.linear_max_iters,
                        tt.newton_rel_tol,
                        tt.newton_max_iters,
                        false,
                        warm_ptr,
                        sol,
                        &tt.delta_phi_per_facet,
                        error,
                        &err_code)) {
                    return false;
                }
                tt.potential_v = std::move(sol.potential_v);
                tt.current_a = sol.current_a;
                tt.terminal_current_a = sol.terminal_current_a;
                tt.mean_delta_phi_v = sol.mean_delta_phi_v;
                tt.max_abs_delta_phi_v = sol.max_abs_delta_phi_v;
                tt.resistance_ohm = sol.resistance_ohm;
                tt.flux_balance_rel_error = sol.flux_balance_rel_error;
                tt.last_newton_iterations = sol.newton_iterations;
                tt.last_linear_iterations = sol.linear_iterations_total;
                tt.last_converged = sol.converged;
                tt.has_valid_solution = true;
                tt.solve_count += 1u;
                tt.resolved_solver = std::move(sol.resolved_solver);
                update_refresh_ref_m();
            }
        }
    }

    tt.breakdown_ratio = tt.max_abs_delta_phi_v / tt.barrier.v_breakdown_v;
    if (tt.max_abs_delta_phi_v > tt.barrier.v_breakdown_v) {
        tt.breakdown_triggered = true;
        if (tt.barrier.breakdown_policy == FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE) {
            error = "mtj_barrier_breakdown_exceeded: max |DeltaPhi| (" +
                    std::to_string(tt.max_abs_delta_phi_v) + " V) exceeds v_breakdown (" +
                    std::to_string(tt.barrier.v_breakdown_v) + " V)";
            return false;
        }
        tt.breakdown_warning_count += 1u;
    }

    if (tt.oersted_enabled) {
        tt.session->compute_pillar_oersted(
            tt.potential_v,
            m_xyz,
            tt.barrier,
            ctx.mesh.magnetic_node_mask,
            tt.oersted_lead_closure,
            tt.oersted_h_xyz);
        if (tt.circuit_enabled &&
            tt.circuit != nullptr &&
            tt.field_line_h_basis_xyz.size() == tt.oersted_h_xyz.size()) {
            const double i_fl = tt.circuit->stage_i_field_line_a();
            const auto &mask = ctx.mesh.magnetic_node_mask;
            for (size_t i = 0u; i < static_cast<size_t>(tt.session->n_nodes); ++i) {
                if (!mask.empty() && mask[i] == 0u) {
                    continue;
                }
                tt.oersted_h_xyz[3u * i + 0u] += i_fl * tt.field_line_h_basis_xyz[3u * i + 0u];
                tt.oersted_h_xyz[3u * i + 1u] += i_fl * tt.field_line_h_basis_xyz[3u * i + 1u];
                tt.oersted_h_xyz[3u * i + 2u] += i_fl * tt.field_line_h_basis_xyz[3u * i + 2u];
            }
        }
    } else if (!tt.oersted_h_xyz.empty()) {
        std::fill(tt.oersted_h_xyz.begin(), tt.oersted_h_xyz.end(), 0.0);
    }

    publish_vcma_voltage_view(ctx);

    if (tt.interface_stt_enabled) {
        if (!assemble_interface_stt_gilbert_source(
                ctx, tt.stt, m_xyz, tt.delta_phi_per_facet, error)) {
            return false;
        }
    }

    return true;
}

void commit_tunnel_transport_accepted_step(
    Context &ctx,
    double t_n,
    double dt) noexcept
{
    auto &tt = ctx.tunnel_transport;
    if (tt.enabled && tt.circuit_enabled && tt.circuit != nullptr) {
        tt.circuit->commit_accepted_step(t_n, dt);
    }
}

void add_tunnel_transport_oersted_field(
    const Context &ctx,
    std::vector<double> &h_eff_xyz) noexcept
{
    const auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || !tt.oersted_enabled || tt.oersted_h_xyz.empty()) {
        return;
    }
    const size_t limit = std::min(h_eff_xyz.size(), tt.oersted_h_xyz.size());
    for (size_t i = 0u; i < limit; ++i) {
        h_eff_xyz[i] += tt.oersted_h_xyz[i];
    }
}

bool query_tunnel_electrical_observables(
    const Context &ctx,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    double *out_r_p_ref_ohm,
    std::string &error)
{
    error.clear();
    const auto &tt = ctx.tunnel_transport;
    if (!tt.enabled) {
        error = "tunnel_transport is not enabled on this FEM backend";
        return false;
    }
    if (out_stage_state != nullptr &&
        !validate_mtj_abi_prefix_v1(
            out_stage_state->prefix,
            FULLMAG_MTJ_CIRCUIT_STAGE_STATE_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_mtj_circuit_stage_state_v1",
            error)) {
        return false;
    }
    if (out_observables != nullptr &&
        !validate_mtj_abi_prefix_v1(
            out_observables->prefix,
            FULLMAG_MTJ_ELECTRICAL_OBSERVABLES_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_mtj_electrical_observables_v1",
            error)) {
        return false;
    }

    if (tt.gpu != nullptr) {
        return gpu_tunnel_transport_query_electrical_observables(
            ctx, out_stage_state, out_observables, out_r_p_ref_ohm, error);
    }

    if (tt.circuit_enabled && tt.circuit != nullptr) {
        if (out_stage_state != nullptr) {
            const MtjCircuitStageStateData st = tt.circuit->stage_state();
            out_stage_state->time_s = st.time_s;
            out_stage_state->v_c_pad_v = st.v_c_pad_v;
            out_stage_state->v_c_bias_tee_v = st.v_c_bias_tee_v;
            out_stage_state->i_l_bias_tee_a = st.i_l_bias_tee_a;
            out_stage_state->i_l_field_line_a = st.i_l_field_line_a;
            out_stage_state->v_mtj_v = st.v_mtj_v;
            out_stage_state->i_mtj_a = st.i_mtj_a;
            out_stage_state->i_field_line_a = st.i_field_line_a;
            out_stage_state->r_mtj_ohm = st.r_mtj_ohm;
            out_stage_state->g_mtj_s = st.g_mtj_s;
            out_stage_state->max_barrier_voltage_v = st.max_barrier_voltage_v;
            out_stage_state->lockin_v_dc_acc = st.lockin_v_dc_acc;
            out_stage_state->lockin_in_phase_acc = st.lockin_in_phase_acc;
            out_stage_state->lockin_quad_acc = st.lockin_quad_acc;
            out_stage_state->lockin_weight_s = st.lockin_weight_s;
        }
        if (out_observables != nullptr) {
            const MtjElectricalObservablesData obs = tt.circuit->electrical_observables();
            out_observables->time_s = obs.time_s;
            out_observables->mtj_resistance_ohm = obs.mtj_resistance_ohm;
            out_observables->mtj_conductance_s = obs.mtj_conductance_s;
            out_observables->mtj_voltage_v = obs.mtj_voltage_v;
            out_observables->mtj_current_a = obs.mtj_current_a;
            out_observables->mtj_tmr_ratio = obs.mtj_tmr_ratio;
            out_observables->mtj_joule_power_w = obs.mtj_joule_power_w;
            out_observables->mtj_breakdown_ratio = obs.mtj_breakdown_ratio;
            out_observables->spin_diode_rectified_voltage_v = obs.spin_diode_rectified_voltage_v;
            out_observables->spin_diode_in_phase_v = obs.spin_diode_in_phase_v;
            out_observables->spin_diode_quadrature_v = obs.spin_diode_quadrature_v;
            out_observables->spin_diode_sensitivity_v_per_w = obs.spin_diode_sensitivity_v_per_w;
        }
        if (out_r_p_ref_ohm != nullptr) {
            *out_r_p_ref_ohm = tt.circuit->r_p_ref_ohm();
        }
        return true;
    }

    const double dv = tt.minus_terminal_potential_v - tt.plus_terminal_potential_v;
    const double r_p_ref = tt.r_p_ref_4t_ohm;
    const double r_mtj = (tt.resistance_ohm > 0.0) ? tt.resistance_ohm : r_p_ref;
    const double g_mtj = (r_mtj > 0.0) ? (1.0 / r_mtj) : 0.0;
    const double tmr = (r_p_ref > 0.0 && r_mtj > 0.0) ? ((r_mtj - r_p_ref) / r_p_ref) : 0.0;
    const double joule = dv * tt.current_a;

    if (out_stage_state != nullptr) {
        out_stage_state->time_s = tt.last_stage_time_s;
        out_stage_state->v_c_pad_v = dv;
        out_stage_state->v_c_bias_tee_v = 0.0;
        out_stage_state->i_l_bias_tee_a = 0.0;
        out_stage_state->i_l_field_line_a = tt.current_a;
        out_stage_state->v_mtj_v = dv;
        out_stage_state->i_mtj_a = tt.current_a;
        out_stage_state->i_field_line_a = 0.0;
        out_stage_state->r_mtj_ohm = r_mtj;
        out_stage_state->g_mtj_s = g_mtj;
        out_stage_state->max_barrier_voltage_v = tt.max_abs_delta_phi_v;
        out_stage_state->lockin_v_dc_acc = 0.0;
        out_stage_state->lockin_in_phase_acc = 0.0;
        out_stage_state->lockin_quad_acc = 0.0;
        out_stage_state->lockin_weight_s = 0.0;
    }
    if (out_observables != nullptr) {
        out_observables->time_s = tt.last_stage_time_s;
        out_observables->mtj_resistance_ohm = r_mtj;
        out_observables->mtj_conductance_s = g_mtj;
        out_observables->mtj_voltage_v = dv;
        out_observables->mtj_current_a = tt.current_a;
        out_observables->mtj_tmr_ratio = tmr;
        out_observables->mtj_joule_power_w = joule;
        out_observables->mtj_breakdown_ratio = tt.breakdown_ratio;
        out_observables->spin_diode_rectified_voltage_v = 0.0;
        out_observables->spin_diode_in_phase_v = 0.0;
        out_observables->spin_diode_quadrature_v = 0.0;
        out_observables->spin_diode_sensitivity_v_per_w = 0.0;
    }
    if (out_r_p_ref_ohm != nullptr) {
        *out_r_p_ref_ohm = r_p_ref;
    }
    return true;
}

} // namespace fullmag::fem::transport

#else

namespace fullmag::fem::transport {

struct TunnelBarrierRobinSession {};

bool solve_tunnel_barrier_robin_cpu(
    const fullmag_fem_tunnel_robin_problem_v1 &,
    const FemMeshRuntimeState &,
    TunnelBarrierRobinSolution &out,
    std::string &error,
    int *error_code_out,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *)
{
    out = {};
    error = "FEM MTJ broken-H1 Robin solver requires FULLMAG_USE_MFEM_STACK=ON";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

bool configure_tunnel_transport(
    Context &,
    const fullmag_fem_mtj_tunnel_transport_config_v1 *config,
    std::string &error,
    int *error_code_out,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *)
{
    if (config == nullptr) {
        return true;
    }
    error = "FEM MTJ broken-H1 tunnel transport requires FULLMAG_USE_MFEM_STACK=ON";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

bool evaluate_tunnel_transport_stage(
    Context &ctx,
    const std::vector<double> &,
    double,
    uint64_t,
    std::string &error)
{
    if (!ctx.tunnel_transport.enabled) {
        return true;
    }
    error = "FEM MTJ broken-H1 tunnel transport requires FULLMAG_USE_MFEM_STACK=ON";
    return false;
}

bool configure_tunnel_circuit(
    Context &,
    const fullmag_fem_mtj_circuit_config_v1 *config,
    std::string &error,
    int *error_code_out)
{
    if (config == nullptr) {
        return true;
    }
    error = "FEM MTJ ExternalCircuit DAE requires FULLMAG_USE_MFEM_STACK=ON";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

void commit_tunnel_transport_accepted_step(Context &, double, double) noexcept {}

void add_tunnel_transport_oersted_field(const Context &, std::vector<double> &) noexcept {}

bool query_tunnel_electrical_observables(
    const Context &,
    fullmag_mtj_circuit_stage_state_v1 *,
    fullmag_mtj_electrical_observables_v1 *,
    double *,
    std::string &error)
{
    error = "FEM MTJ electrical observables query requires FULLMAG_USE_MFEM_STACK=ON";
    return false;
}

} // namespace fullmag::fem::transport

#endif
