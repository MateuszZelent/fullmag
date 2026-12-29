#include "cpu/mfem/transport/tier2_spin_transport.hpp"

#include "context.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/transport/tier2_spin_transport_gpu.hpp"

#if FULLMAG_HAS_MFEM_STACK

#include "cpu/mfem/common/sparse_linear_solver.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"

#include <mfem.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <memory>
#include <stdexcept>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

namespace fullmag::fem::transport {
namespace {

constexpr double kHbarJs = 1.054571817e-34;
constexpr double kElementaryChargeC = 1.602176634e-19;
constexpr double kPiConst = 3.141592653589793238462643383279502884;

inline double levi_civita(int i, int j, int k) noexcept
{
    if (i == j || j == k || i == k) {
        return 0.0;
    }
    const int d = (j - i + 3) % 3;
    return (d == 1) ? 1.0 : -1.0;
}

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

inline double dot3(
    const std::array<double, 3> &a,
    const std::array<double, 3> &b) noexcept
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

inline double norm3(const std::array<double, 3> &a) noexcept
{
    return std::sqrt(dot3(a, a));
}

bool set_error(
    std::string &error,
    int *code_out,
    int code,
    const std::string &msg)
{
    error = msg;
    if (code_out != nullptr) {
        *code_out = code;
    }
    return false;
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
    const std::array<double, 3> a{p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]};
    const std::array<double, 3> b{p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]};
    return 0.5 * norm3(cross3(a, b));
}

double mesh_characteristic_length(const FemMeshRuntimeState &mesh) noexcept
{
    if (mesh.nodes_xyz.size() < 3u) {
        return 1.0;
    }
    double min_c[3]{
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
    };
    double max_c[3]{
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
    };
    for (uint32_t i = 0u; i < mesh.n_nodes; ++i) {
        const size_t b = static_cast<size_t>(i) * 3u;
        for (size_t c = 0u; c < 3u; ++c) {
            min_c[c] = std::min(min_c[c], mesh.nodes_xyz[b + c]);
            max_c[c] = std::max(max_c[c], mesh.nodes_xyz[b + c]);
        }
    }
    const double dx = max_c[0] - min_c[0];
    const double dy = max_c[1] - min_c[1];
    const double dz = max_c[2] - min_c[2];
    const double diag = std::sqrt(dx * dx + dy * dy + dz * dz);
    return (std::isfinite(diag) && diag > 0.0) ? diag : 1.0;
}

bool validate_coincident_facet_pair(
    const FemMeshRuntimeState &mesh,
    const std::array<uint32_t, 3> &minus_tri,
    const std::array<uint32_t, 3> &plus_tri,
    double tol,
    const char *label,
    std::string &error)
{
    for (size_t a = 0u; a < 3u; ++a) {
        const uint32_t u = minus_tri[a];
        const uint32_t v = plus_tri[a];
        if (u >= mesh.n_nodes || v >= mesh.n_nodes) {
            error = std::string(label) + " facet node index out of range";
            return false;
        }
        if (u == v) {
            error = std::string(label) +
                    " broken-H1 requires split coincident facets (minus and plus nodes must be distinct)";
            return false;
        }
        const size_t ub = static_cast<size_t>(u) * 3u;
        const size_t vb = static_cast<size_t>(v) * 3u;
        const double dist = std::sqrt(
            (mesh.nodes_xyz[ub + 0u] - mesh.nodes_xyz[vb + 0u]) *
                (mesh.nodes_xyz[ub + 0u] - mesh.nodes_xyz[vb + 0u]) +
            (mesh.nodes_xyz[ub + 1u] - mesh.nodes_xyz[vb + 1u]) *
                (mesh.nodes_xyz[ub + 1u] - mesh.nodes_xyz[vb + 1u]) +
            (mesh.nodes_xyz[ub + 2u] - mesh.nodes_xyz[vb + 2u]) *
                (mesh.nodes_xyz[ub + 2u] - mesh.nodes_xyz[vb + 2u]));
        if (!std::isfinite(dist) || dist > tol) {
            error = std::string(label) + " split facet vertices do not coincide within tolerance";
            return false;
        }
    }
    return true;
}

bool validate_element_material(
    const fullmag_fem_tier2_element_material_v1 &m,
    uint32_t elem_idx,
    bool is_2b_barrier,
    std::string &error)
{
    const double vals[11] = {
        m.sigma_spm,
        m.sigma_parallel_spm,
        m.sigma_perpendicular_spm,
        m.sigma_ahe_spm,
        m.sigma_s_spm,
        m.polarization_p,
        m.theta_sh,
        m.inv_2_lambda_sf_sq,
        m.inv_2_lambda_j_sq,
        m.inv_2_lambda_phi_sq,
        m.ms_apm,
    };
    for (double v : vals) {
        if (!std::isfinite(v)) {
            error = "tier2 element_materials[" + std::to_string(elem_idx) + "] contains non-finite value";
            return false;
        }
    }
    if (m.sigma_spm < 0.0 ||
        m.sigma_parallel_spm < 0.0 ||
        m.sigma_perpendicular_spm < 0.0 ||
        m.sigma_s_spm < 0.0 ||
        m.inv_2_lambda_sf_sq < 0.0 ||
        m.inv_2_lambda_j_sq < 0.0 ||
        m.inv_2_lambda_phi_sq < 0.0 ||
        m.ms_apm < 0.0) {
        error = "tier2 element_materials[" + std::to_string(elem_idx) + "] contains negative dissipative parameter";
        return false;
    }
    if (!is_2b_barrier && m.sigma_spm > 0.0) {
        if (!(m.sigma_parallel_spm > 0.0) ||
            !(m.sigma_perpendicular_spm > 0.0) ||
            !(m.sigma_s_spm > 0.0)) {
            error = "tier2 conducting element_materials[" + std::to_string(elem_idx) +
                    "] requires strictly positive sigma_parallel, sigma_perpendicular, and sigma_s";
            return false;
        }
        const double schur =
            std::min(m.sigma_parallel_spm, m.sigma_perpendicular_spm) * m.sigma_s_spm -
            m.polarization_p * m.polarization_p * m.sigma_spm * m.sigma_spm;
        if (!(schur > 0.0)) {
            error = "tier2 element_materials[" + std::to_string(elem_idx) +
                    "] violates positive Schur complement min(sigma_par, sigma_perp)*sigma_s - P^2*sigma^2 > 0";
            return false;
        }
    }
    if (m.is_torque_target != 0u && m.is_magnetic == 0u) {
        error = "tier2 element_materials[" + std::to_string(elem_idx) +
                "] sets is_torque_target on a non-magnetic element";
        return false;
    }
    if (m.is_magnetic != 0u && !(m.ms_apm > 0.0)) {
        error = "tier2 magnetic element_materials[" + std::to_string(elem_idx) +
                "] requires ms_apm > 0";
        return false;
    }
    return true;
}

inline size_t tier2_global_csr_slot(
    uint32_t n_nodes,
    uint32_t nnz_nodal,
    const std::vector<int> &node_row_ptr,
    uint32_t row_comp,
    uint32_t node_i,
    uint32_t col_comp,
    uint32_t nodal_pair_p) noexcept
{
    const uint32_t r_begin = static_cast<uint32_t>(node_row_ptr[node_i]);
    const uint32_t r_deg = static_cast<uint32_t>(node_row_ptr[node_i + 1u]) - r_begin;
    const uint32_t k = nodal_pair_p - r_begin;
    return static_cast<size_t>(row_comp) * 4u * static_cast<size_t>(nnz_nodal) +
           4u * static_cast<size_t>(r_begin) +
           static_cast<size_t>(col_comp) * static_cast<size_t>(r_deg) +
           static_cast<size_t>(k);
}

bool compute_facet_m(
    const std::array<uint32_t, 3> &tri,
    const std::vector<double> &m_xyz,
    const std::array<double, 3> &lam,
    std::array<double, 3> &out_m,
    std::string &error)
{
    std::array<double, 3> m{0.0, 0.0, 0.0};
    for (size_t a = 0u; a < 3u; ++a) {
        const size_t b = static_cast<size_t>(tri[a]) * 3u;
        for (size_t c = 0u; c < 3u; ++c) {
            m[c] += lam[a] * m_xyz[b + c];
        }
    }
    const double nrm = norm3(m);
    if (!std::isfinite(nrm) || nrm <= 1.0e-12) {
        error = "tier2 encountered non-finite or zero magnetization on ferromagnetic interface facet";
        return false;
    }
    out_m = {m[0] / nrm, m[1] / nrm, m[2] / nrm};
    return true;
}

void compute_effective_element_material_and_m_at_q(
    const Tier2PrecomputedData &data,
    uint32_t active_elem_idx,
    const std::vector<double> &m_xyz,
    double &out_sigma_par,
    double &out_sigma_perp,
    double &out_sigma,
    double &out_sigma_ahe,
    double &out_sigma_s,
    double &out_p,
    double &out_theta_sh,
    double &out_c_sf,
    double &out_c_j,
    double &out_c_phi,
    bool &out_use_elem_uniform_m,
    std::array<double, 3> &out_uniform_m,
    bool &ok,
    std::string &error)
{
    ok = true;
    const auto &m = data.active_elem_materials[active_elem_idx];
    const uint32_t bar_f = data.active_elem_barrier_facet[active_elem_idx];
    if (bar_f == UINT32_MAX) {
        out_sigma_par = m.sigma_parallel_spm;
        out_sigma_perp = m.sigma_perpendicular_spm;
        out_sigma = m.sigma_spm;
        out_sigma_ahe = (m.is_magnetic != 0u) ? m.sigma_ahe_spm : 0.0;
        out_sigma_s = m.sigma_s_spm;
        out_p = (m.is_magnetic != 0u) ? m.polarization_p : 0.0;
        out_theta_sh = m.theta_sh;
        out_c_sf = m.sigma_s_spm * m.inv_2_lambda_sf_sq;
        out_c_j = (m.is_magnetic != 0u) ? (m.sigma_s_spm * m.inv_2_lambda_j_sq) : 0.0;
        out_c_phi = (m.is_magnetic != 0u) ? (m.sigma_s_spm * m.inv_2_lambda_phi_sq) : 0.0;
        out_use_elem_uniform_m = false;
        out_uniform_m = {0.0, 0.0, 1.0};
        return;
    }

    const std::array<double, 3> centroid_bary{1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0};
    std::array<double, 3> m_rl{0.0, 0.0, 1.0};
    std::array<double, 3> m_fl{0.0, 0.0, 1.0};
    if (!compute_facet_m(data.tunnel_minus_facets[bar_f], m_xyz, centroid_bary, m_rl, error) ||
        !compute_facet_m(data.tunnel_plus_facets[bar_f], m_xyz, centroid_bary, m_fl, error)) {
        ok = false;
        return;
    }
    const double cos_theta = std::clamp(dot3(m_rl, m_fl), -1.0, 1.0);
    const double g_eff =
        0.5 * (data.tunnel_g_p_spm2 + data.tunnel_g_ap_spm2) +
        0.5 * (data.tunnel_g_p_spm2 - data.tunnel_g_ap_spm2) * cos_theta;
    const double sigma_eff = data.tunnel_barrier_thickness_m * g_eff;
    out_sigma_par = sigma_eff;
    out_sigma_perp = sigma_eff;
    out_sigma = sigma_eff;
    out_sigma_ahe = 0.0;
    out_theta_sh = 0.0;
    out_c_sf = 0.0;
    out_c_j = 0.0;
    out_c_phi = 0.0;
    if (data.tunnel_spin_coupling_mode == FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED) {
        out_sigma_s = sigma_eff;
        out_p = data.tunnel_polarization_t;
        out_use_elem_uniform_m = true;
        out_uniform_m = m_rl;
    } else {
        out_sigma_s = 1.0e-8 * sigma_eff;
        out_p = 0.0;
        out_use_elem_uniform_m = true;
        out_uniform_m = {0.0, 0.0, 1.0};
    }
}

bool build_precomputed_data(
    const Context &ctx,
    const fullmag_fem_tier2_spin_config_v1 &config,
    Tier2PrecomputedData &data,
    std::string &error,
    int *code_out)
{
    data = {};
    const auto &mesh = ctx.mesh;
    if (mesh.n_nodes == 0u || mesh.n_elements == 0u) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 requires non-empty mesh");
    }
    if (config.element_count != mesh.n_elements) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 element_count does not match Context mesh");
    }
    if (config.element_materials == nullptr) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 element_materials is null");
    }
    if (config.mixing_interface_count > 0u && config.mixing_interfaces == nullptr) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 mixing_interfaces pointer is null");
    }
    if (!std::isfinite(config.gamma_e_rad_per_s_t) || !(config.gamma_e_rad_per_s_t > 0.0) ||
        !std::isfinite(config.linear_rel_tol) || !(config.linear_rel_tol > 0.0) ||
        config.linear_max_iters == 0u) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 solver tolerances or gamma_e invalid");
    }

    data.n_nodes = mesh.n_nodes;
    data.n_elements = mesh.n_elements;
    data.gamma_e_rad_per_s_t = config.gamma_e_rad_per_s_t;
    data.linear_rel_tol = config.linear_rel_tol;
    data.linear_max_iters = config.linear_max_iters;
    data.apply_torque_in_rk = config.apply_torque_in_rk != 0u;

    const double char_len = mesh_characteristic_length(mesh);
    const double coord_tol = 1.0e-10 * std::max(1.0, char_len);

    // Optional tunnel coupling validation
    std::vector<uint32_t> elem_barrier_facet(mesh.n_elements, UINT32_MAX);
    if (config.tunnel_coupling != nullptr) {
        const auto &tc = *config.tunnel_coupling;
        if (!validate_mtj_abi_prefix_v1(
                tc.prefix,
                FULLMAG_FEM_TIER2_TUNNEL_COUPLING_DESC_V1_MIN_SIZE_V1,
                FULLMAG_FEM_TIER2_KNOWN_FEATURES_V1,
                "fullmag_fem_tier2_tunnel_coupling_desc_v1",
                error)) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, error);
        }
        data.tunnel_mode = tc.mode;
        data.tunnel_spin_coupling_mode = tc.spin_coupling_mode;
        data.tunnel_g_p_spm2 = tc.g_p_spm2;
        data.tunnel_g_ap_spm2 = tc.g_ap_spm2;
        data.tunnel_barrier_thickness_m = tc.barrier_thickness_m;
        data.tunnel_polarization_t = tc.polarization_t;
        if (tc.mode != FULLMAG_FEM_TIER2_TUNNEL_NONE) {
            if (tc.mode != FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A &&
                tc.mode != FULLMAG_FEM_TIER2_TUNNEL_VOLUMETRIC_2B) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 tunnel_coupling.mode invalid");
            }
            if (tc.spin_coupling_mode != FULLMAG_FEM_TIER2_TUNNEL_SPIN_INSULATING &&
                tc.spin_coupling_mode != FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 tunnel_coupling.spin_coupling_mode invalid");
            }
            if (!std::isfinite(tc.g_p_spm2) || !(tc.g_p_spm2 > 0.0) ||
                !std::isfinite(tc.g_ap_spm2) || !(tc.g_ap_spm2 > 0.0) ||
                tc.g_ap_spm2 > tc.g_p_spm2 ||
                !std::isfinite(tc.polarization_t) || std::abs(tc.polarization_t) >= 1.0) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 tunnel conductance or polarization_t invalid (must have |P_t| < 1)");
            }
            if (tc.facet_count == 0u || tc.minus_facet_nodes == nullptr || tc.plus_facet_nodes == nullptr) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 tunnel_coupling requires paired facets");
            }
            data.tunnel_minus_facets.resize(tc.facet_count);
            data.tunnel_plus_facets.resize(tc.facet_count);
            data.tunnel_facet_areas_m2.resize(tc.facet_count);
            data.total_tunnel_facets = tc.facet_count;
            for (uint32_t f = 0u; f < tc.facet_count; ++f) {
                for (size_t a = 0u; a < 3u; ++a) {
                    data.tunnel_minus_facets[f][a] = tc.minus_facet_nodes[f * 3u + a];
                    data.tunnel_plus_facets[f][a] = tc.plus_facet_nodes[f * 3u + a];
                }
                if (!validate_coincident_facet_pair(
                        mesh,
                        data.tunnel_minus_facets[f],
                        data.tunnel_plus_facets[f],
                        (tc.mode == FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A)
                            ? coord_tol
                            : std::numeric_limits<double>::infinity(),
                        "tier2 tunnel barrier",
                        error)) {
                    return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, error);
                }
                for (size_t a = 0u; a < 3u; ++a) {
                    if (data.tunnel_minus_facets[f][a] >= mesh.n_nodes ||
                        data.tunnel_plus_facets[f][a] >= mesh.n_nodes ||
                        data.tunnel_minus_facets[f][a] == data.tunnel_plus_facets[f][a]) {
                        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 tunnel facet node IDs invalid");
                    }
                }
                const double area = triangle_area_from_xyz(mesh.nodes_xyz, data.tunnel_minus_facets[f]);
                if (!std::isfinite(area) || !(area > 0.0)) {
                    return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 tunnel facet has non-positive area");
                }
                data.tunnel_facet_areas_m2[f] = area;
            }
            if (tc.mode == FULLMAG_FEM_TIER2_TUNNEL_VOLUMETRIC_2B) {
                if (!std::isfinite(tc.barrier_thickness_m) || !(tc.barrier_thickness_m > 0.0) ||
                    tc.barrier_element_count == 0u ||
                    tc.barrier_element_indices == nullptr ||
                    tc.barrier_element_to_facet == nullptr) {
                    return set_error(
                        error,
                        code_out,
                        FULLMAG_FEM_ERR_INVALID,
                        "tier2 volumetric_2b tunnel coupling requires barrier_thickness_m > 0 and barrier element map");
                }
                for (uint32_t k = 0u; k < tc.barrier_element_count; ++k) {
                    const uint32_t e = tc.barrier_element_indices[k];
                    const uint32_t f = tc.barrier_element_to_facet[k];
                    if (e >= mesh.n_elements || f >= tc.facet_count) {
                        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 volumetric_2b barrier element/facet index out of range");
                    }
                    if (elem_barrier_facet[e] != UINT32_MAX) {
                        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 duplicate barrier_element_indices entry");
                    }
                    elem_barrier_facet[e] = f;
                }
            }
        }
    }

    // Build MFEM mesh and linear H1 space once to extract exact quadrature geometry
    std::unique_ptr<mfem::Mesh> mfem_mesh;
    if (!build_mfem_mesh(mesh, mfem_mesh, error)) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INTERNAL, error);
    }
    if (mfem_mesh->Dimension() != 3) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 requires 3D FEM mesh");
    }
    mfem::H1_FECollection fec(1, 3);
    mfem::FiniteElementSpace fes(mfem_mesh.get(), &fec);
    if (!verify_mfem_local_node_ordering(mesh, fes, error)) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INTERNAL, error);
    }
    if (static_cast<uint32_t>(fes.GetVSize()) != mesh.n_nodes) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INTERNAL, "tier2 H1 space size mismatch");
    }

    data.active_node.assign(mesh.n_nodes, 0u);
    data.ms_weighted_node_volumes.assign(mesh.n_nodes, 0.0);

    bool has_bulk_spin_flip = false;
    uint32_t ke_offset_acc = 0u;
    data.active_elem_ke_offsets.push_back(0u);
    std::vector<std::vector<uint32_t>> node_torque_elem_list(mesh.n_nodes);
    std::vector<std::vector<uint8_t>> node_torque_local_list(mesh.n_nodes);

    mfem::Array<int> elem_dofs;
    for (uint32_t e = 0u; e < mesh.n_elements; ++e) {
        const auto &mat = config.element_materials[e];
        const bool is_2b_bar = (elem_barrier_facet[e] != UINT32_MAX);
        if (!validate_element_material(mat, e, is_2b_bar, error)) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, error);
        }
        if (!(mat.sigma_spm > 0.0) && !is_2b_bar) {
            continue;
        }
        const mfem::FiniteElement *fe = fes.GetFE(static_cast<int>(e));
        mfem::ElementTransformation *T = mfem_mesh->GetElementTransformation(static_cast<int>(e));
        if (fe == nullptr || T == nullptr) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INTERNAL, "tier2 missing MFEM FE/transformation");
        }
        fes.GetElementDofs(static_cast<int>(e), elem_dofs);
        const int ndof = elem_dofs.Size();
        if (ndof <= 0 || ndof > 8) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 only supports linear H1 elements with <= 8 DOFs (Tet4/Prism6/Hex8)");
        }
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), 2);
        const int nq = ir.GetNPoints();
        if (nq <= 0 || nq > 8) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 quadrature point count > 8 unsupported");
        }

        if (mat.inv_2_lambda_sf_sq > 0.0 && !is_2b_bar) {
            has_bulk_spin_flip = true;
        }

        const uint32_t act_idx = data.active_elem_count++;
        data.active_elem_materials.push_back(mat);
        data.active_elem_ndof.push_back(static_cast<uint8_t>(ndof));
        data.active_elem_nq.push_back(static_cast<uint8_t>(nq));
        data.active_elem_barrier_facet.push_back(elem_barrier_facet[e]);

        const size_t nodes_base = data.active_elem_nodes.size();
        data.active_elem_nodes.resize(nodes_base + 8u, 0u);
        for (int a = 0; a < ndof; ++a) {
            const uint32_t node = static_cast<uint32_t>(elem_dofs[a]);
            data.active_elem_nodes[nodes_base + static_cast<size_t>(a)] = node;
            data.active_node[node] = 1u;
            if (mat.is_torque_target != 0u && mat.is_magnetic != 0u && !is_2b_bar) {
                node_torque_elem_list[node].push_back(act_idx);
                node_torque_local_list[node].push_back(static_cast<uint8_t>(a));
            }
        }

        const size_t w_base = data.active_elem_w_det_j.size();
        const size_t sh_base = data.active_elem_shape.size();
        const size_t dsh_base = data.active_elem_dshape_xyz.size();
        data.active_elem_w_det_j.resize(w_base + 8u, 0.0);
        data.active_elem_shape.resize(sh_base + 64u, 0.0);
        data.active_elem_dshape_xyz.resize(dsh_base + 192u, 0.0);

        mfem::Vector shape(ndof);
        mfem::DenseMatrix dshape(ndof, 3);
        for (int q = 0; q < nq; ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            T->SetIntPoint(&ip);
            fe->CalcShape(ip, shape);
            fe->CalcPhysDShape(*T, dshape);
            const double w = ip.weight * std::abs(T->Weight());
            if (!std::isfinite(w) || !(w > 0.0)) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 degenerate element Jacobian");
            }
            data.active_elem_w_det_j[w_base + static_cast<size_t>(q)] = w;
            for (int a = 0; a < ndof; ++a) {
                data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + static_cast<size_t>(a)] = shape[a];
                for (int d = 0; d < 3; ++d) {
                    data.active_elem_dshape_xyz[dsh_base + (static_cast<size_t>(q) * 8u + static_cast<size_t>(a)) * 3u + static_cast<size_t>(d)] = dshape(a, d);
                }
                if (mat.is_magnetic != 0u && !is_2b_bar) {
                    data.ms_weighted_node_volumes[static_cast<size_t>(elem_dofs[a])] +=
                        mat.ms_apm * w * shape[a];
                }
            }
        }
        ke_offset_acc += static_cast<uint32_t>(ndof * ndof * 16);
        data.active_elem_ke_offsets.push_back(ke_offset_acc);
    }

    if (data.active_elem_count == 0u) {
        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 requires at least one conducting or barrier element");
    }

    // Validate tunnel facets sit on active nodes
    for (uint32_t f = 0u; f < data.total_tunnel_facets; ++f) {
        for (size_t a = 0u; a < 3u; ++a) {
            if (data.active_node[data.tunnel_minus_facets[f][a]] == 0u ||
                data.active_node[data.tunnel_plus_facets[f][a]] == 0u) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 tunnel facet references inactive node");
            }
        }
    }

    // Mixing interfaces validation + flattening
    bool has_sml_dissipation = false;
    std::vector<std::vector<uint32_t>> node_torque_mix_list(mesh.n_nodes);
    std::vector<std::vector<uint8_t>> node_torque_mix_local(mesh.n_nodes);
    for (uint32_t m = 0u; m < config.mixing_interface_count; ++m) {
        const auto &mi = config.mixing_interfaces[m];
        if (!validate_mtj_abi_prefix_v1(
                mi.prefix,
                FULLMAG_FEM_TIER2_MIXING_INTERFACE_DESC_V1_MIN_SIZE_V1,
                FULLMAG_FEM_TIER2_KNOWN_FEATURES_V1,
                "fullmag_fem_tier2_mixing_interface_desc_v1",
                error)) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, error);
        }
        if (mi.facet_count == 0u || mi.minus_facet_nodes == nullptr || mi.plus_facet_nodes == nullptr) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 mixing interface requires non-empty facets");
        }
        if (!std::isfinite(mi.g_up_spm2) || mi.g_up_spm2 < 0.0 ||
            !std::isfinite(mi.g_down_spm2) || mi.g_down_spm2 < 0.0 ||
            !(mi.g_up_spm2 + mi.g_down_spm2 > 0.0) ||
            !std::isfinite(mi.g_r_spm2) || mi.g_r_spm2 < 0.0 ||
            !std::isfinite(mi.g_i_spm2)) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 mixing interface conductances invalid");
        }
        if (mi.has_sml_reservoir != 0u) {
            if (!std::isfinite(mi.sml_g_n_spm2) || mi.sml_g_n_spm2 < 0.0 ||
                !std::isfinite(mi.sml_g_f_spm2) || mi.sml_g_f_spm2 < 0.0 ||
                !std::isfinite(mi.sml_g_lattice_spm2) || !(mi.sml_g_lattice_spm2 > 0.0)) {
                return set_error(
                    error,
                    code_out,
                    FULLMAG_FEM_ERR_INVALID,
                    "tier2 SML reservoir requires G_N >= 0, G_F >= 0, and G_lattice > 0");
            }
            if (mi.sml_g_n_spm2 > 0.0 || mi.sml_g_f_spm2 > 0.0) {
                has_sml_dissipation = true;
            }
        }
        Tier2MixingInterfaceData entry{};
        entry.desc = mi;
        entry.desc.minus_facet_nodes = nullptr;
        entry.desc.plus_facet_nodes = nullptr;
        entry.global_facet_offset = data.total_mixing_facets;
        entry.minus_facets.resize(mi.facet_count);
        entry.plus_facets.resize(mi.facet_count);
        entry.facet_areas_m2.resize(mi.facet_count);

        for (uint32_t f = 0u; f < mi.facet_count; ++f) {
            for (size_t a = 0u; a < 3u; ++a) {
                entry.minus_facets[f][a] = mi.minus_facet_nodes[f * 3u + a];
                entry.plus_facets[f][a] = mi.plus_facet_nodes[f * 3u + a];
            }
            if (!validate_coincident_facet_pair(
                    mesh, entry.minus_facets[f], entry.plus_facets[f], coord_tol, "tier2 mixing interface", error)) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, error);
            }
            for (size_t a = 0u; a < 3u; ++a) {
                const uint32_t u = entry.minus_facets[f][a];
                const uint32_t v = entry.plus_facets[f][a];
                if (data.active_node[u] == 0u || data.active_node[v] == 0u) {
                    return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 mixing interface references inactive node");
                }
            }
            const double area = triangle_area_from_xyz(mesh.nodes_xyz, entry.plus_facets[f]);
            if (!std::isfinite(area) || !(area > 0.0)) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 mixing interface facet has non-positive area");
            }
            entry.facet_areas_m2[f] = area;

            const uint32_t gf = data.total_mixing_facets++;
            data.mix_facet_iface_idx.push_back(m);
            data.mix_minus_facets.push_back(entry.minus_facets[f]);
            data.mix_plus_facets.push_back(entry.plus_facets[f]);
            data.mix_facet_areas_m2.push_back(area);
            if (mi.is_torque_target_f != 0u) {
                for (size_t a = 0u; a < 3u; ++a) {
                    const uint32_t f_node = entry.plus_facets[f][a];
                    if (!(data.ms_weighted_node_volumes[f_node] > 0.0)) {
                        return set_error(
                            error,
                            code_out,
                            FULLMAG_FEM_ERR_INVALID,
                            "tier2 mixing interface torque target F-side node has zero Ms-weighted volume");
                    }
                    node_torque_mix_list[f_node].push_back(gf);
                    node_torque_mix_local[f_node].push_back(static_cast<uint8_t>(a));
                }
            }
        }
        data.mixing_interfaces.push_back(std::move(entry));
    }

    // Build torque gather CSR arrays per node
    data.node_elem_torque_offsets.push_back(0u);
    data.node_mix_torque_offsets.push_back(0u);
    for (uint32_t i = 0u; i < mesh.n_nodes; ++i) {
        for (size_t k = 0u; k < node_torque_elem_list[i].size(); ++k) {
            data.node_elem_torque_elem.push_back(node_torque_elem_list[i][k]);
            data.node_elem_torque_local_a.push_back(node_torque_local_list[i][k]);
        }
        data.node_elem_torque_offsets.push_back(static_cast<uint32_t>(data.node_elem_torque_elem.size()));
        for (size_t k = 0u; k < node_torque_mix_list[i].size(); ++k) {
            data.node_mix_torque_facet.push_back(node_torque_mix_list[i][k]);
            data.node_mix_torque_local_a.push_back(node_torque_mix_local[i][k]);
        }
        data.node_mix_torque_offsets.push_back(static_cast<uint32_t>(data.node_mix_torque_facet.size()));
    }

    // Dirichlet BCs + inactive node elimination
    const size_t n_u = static_cast<size_t>(mesh.n_nodes) * 4u;
    data.dirichlet_mask.assign(n_u, 0u);
    data.dirichlet_values.assign(n_u, 0.0);
    for (uint32_t i = 0u; i < mesh.n_nodes; ++i) {
        if (data.active_node[i] == 0u) {
            for (size_t c = 0u; c < 4u; ++c) {
                data.dirichlet_mask[c * mesh.n_nodes + i] = 1u;
                data.dirichlet_values[c * mesh.n_nodes + i] = 0.0;
            }
        }
    }
    if (config.charge_dirichlet_node_count == 0u ||
        config.charge_dirichlet_nodes == nullptr ||
        config.charge_dirichlet_values_v == nullptr) {
        return set_error(
            error,
            code_out,
            FULLMAG_FEM_ERR_INVALID,
            "tier2 requires non-empty charge Dirichlet nodes (boundary reference gauge)");
    }
    std::unordered_map<uint32_t, double> unique_charge_dir;
    for (uint32_t k = 0u; k < config.charge_dirichlet_node_count; ++k) {
        const uint32_t node = config.charge_dirichlet_nodes[k];
        const double val = config.charge_dirichlet_values_v[k];
        if (node >= mesh.n_nodes || data.active_node[node] == 0u || !std::isfinite(val)) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 charge Dirichlet node/value invalid");
        }
        auto it = unique_charge_dir.find(node);
        if (it != unique_charge_dir.end()) {
            if (std::abs(it->second - val) > 1.0e-13) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 conflicting charge Dirichlet value on node");
            }
            continue;
        }
        unique_charge_dir.emplace(node, val);
        data.charge_dirichlet_nodes.push_back(node);
        data.charge_dirichlet_values_v.push_back(val);
        data.dirichlet_mask[node] = 1u;
        data.dirichlet_values[node] = val;
    }

    if (config.spin_dirichlet_node_count > 0u) {
        if (config.spin_dirichlet_nodes == nullptr || config.spin_dirichlet_values_v == nullptr) {
            return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 spin Dirichlet arrays null");
        }
        std::unordered_map<uint32_t, std::array<double, 3>> unique_spin_dir;
        for (uint32_t k = 0u; k < config.spin_dirichlet_node_count; ++k) {
            const uint32_t node = config.spin_dirichlet_nodes[k];
            const std::array<double, 3> val{
                config.spin_dirichlet_values_v[k * 3u + 0u],
                config.spin_dirichlet_values_v[k * 3u + 1u],
                config.spin_dirichlet_values_v[k * 3u + 2u],
            };
            if (node >= mesh.n_nodes || data.active_node[node] == 0u ||
                !std::isfinite(val[0]) || !std::isfinite(val[1]) || !std::isfinite(val[2])) {
                return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 spin Dirichlet node/value invalid");
            }
            auto it = unique_spin_dir.find(node);
            if (it != unique_spin_dir.end()) {
                for (size_t c = 0u; c < 3u; ++c) {
                    if (std::abs(it->second[c] - val[c]) > 1.0e-13) {
                        return set_error(error, code_out, FULLMAG_FEM_ERR_INVALID, "tier2 conflicting spin Dirichlet value on node");
                    }
                }
                continue;
            }
            unique_spin_dir.emplace(node, val);
            for (size_t c = 0u; c < 3u; ++c) {
                const size_t dof = (1u + c) * mesh.n_nodes + node;
                data.dirichlet_mask[dof] = 1u;
                data.dirichlet_values[dof] = val[c];
            }
        }
    } else if (!has_bulk_spin_flip && !has_sml_dissipation) {
        return set_error(
            error,
            code_out,
            FULLMAG_FEM_ERR_INVALID,
            "tier2 spin operator has unremoved nullspace (requires spin Dirichlet BCs, finite lambda_sf, or active SML reservoir)");
    }

    // Build canonical symmetric nodal adjacency and sorted CSR
    std::vector<std::vector<uint32_t>> adj(mesh.n_nodes);
    for (uint32_t i = 0u; i < mesh.n_nodes; ++i) {
        adj[i].push_back(i);
    }
    const auto add_clique = [&adj](const uint32_t *nodes, size_t count) {
        for (size_t a = 0u; a < count; ++a) {
            for (size_t b = 0u; b < count; ++b) {
                adj[nodes[a]].push_back(nodes[b]);
            }
        }
    };
    for (uint32_t e_act = 0u; e_act < data.active_elem_count; ++e_act) {
        const size_t ndof = data.active_elem_ndof[e_act];
        add_clique(&data.active_elem_nodes[static_cast<size_t>(e_act) * 8u], ndof);
    }
    for (uint32_t gf = 0u; gf < data.total_mixing_facets; ++gf) {
        const uint32_t nodes6[6]{
            data.mix_minus_facets[gf][0],
            data.mix_minus_facets[gf][1],
            data.mix_minus_facets[gf][2],
            data.mix_plus_facets[gf][0],
            data.mix_plus_facets[gf][1],
            data.mix_plus_facets[gf][2],
        };
        add_clique(nodes6, 6u);
    }
    if (data.tunnel_mode == FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A) {
        for (uint32_t tf = 0u; tf < data.total_tunnel_facets; ++tf) {
            const uint32_t nodes6[6]{
                data.tunnel_minus_facets[tf][0],
                data.tunnel_minus_facets[tf][1],
                data.tunnel_minus_facets[tf][2],
                data.tunnel_plus_facets[tf][0],
                data.tunnel_plus_facets[tf][1],
                data.tunnel_plus_facets[tf][2],
            };
            add_clique(nodes6, 6u);
        }
    }

    data.node_row_ptr.resize(static_cast<size_t>(mesh.n_nodes) + 1u, 0);
    for (uint32_t i = 0u; i < mesh.n_nodes; ++i) {
        auto &row = adj[i];
        std::sort(row.begin(), row.end());
        row.erase(std::unique(row.begin(), row.end()), row.end());
        data.node_row_ptr[i + 1u] = data.node_row_ptr[i] + static_cast<int>(row.size());
    }
    data.nnz_nodal = static_cast<uint32_t>(data.node_row_ptr.back());
    data.nnz_global = 16u * data.nnz_nodal;
    data.node_col_idx.reserve(data.nnz_nodal);
    for (uint32_t i = 0u; i < mesh.n_nodes; ++i) {
        for (uint32_t j : adj[i]) {
            data.node_col_idx.push_back(static_cast<int>(j));
        }
    }

    // Build global byNODES CSR row_ptr & col_idx matching O(1) slot formula
    data.global_row_ptr.resize(n_u + 1u, 0);
    data.global_col_idx.resize(data.nnz_global, 0);
    for (uint32_t row_c = 0u; row_c < 4u; ++row_c) {
        for (uint32_t i = 0u; i < mesh.n_nodes; ++i) {
            const size_t dof_r = static_cast<size_t>(row_c) * mesh.n_nodes + i;
            const int r_begin = data.node_row_ptr[i];
            const int r_end = data.node_row_ptr[i + 1u];
            const int r_deg = r_end - r_begin;
            data.global_row_ptr[dof_r] =
                static_cast<int>(row_c * 4u * data.nnz_nodal) + 4 * r_begin;
            for (uint32_t col_c = 0u; col_c < 4u; ++col_c) {
                for (int k = 0; k < r_deg; ++k) {
                    const size_t slot = tier2_global_csr_slot(
                        mesh.n_nodes,
                        data.nnz_nodal,
                        data.node_row_ptr,
                        row_c,
                        i,
                        col_c,
                        static_cast<uint32_t>(r_begin + k));
                    data.global_col_idx[slot] =
                        static_cast<int>(col_c * mesh.n_nodes) +
                        data.node_col_idx[static_cast<size_t>(r_begin + k)];
                }
            }
        }
    }
    data.global_row_ptr[n_u] = static_cast<int>(data.nnz_global);

    // Build atomic-free deterministic gather maps indexed by nodal pair p in [0, nnz_nodal)
    const auto find_nodal_pair = [&](uint32_t u, uint32_t v) -> uint32_t {
        const auto begin = data.node_col_idx.begin() + data.node_row_ptr[u];
        const auto end = data.node_col_idx.begin() + data.node_row_ptr[u + 1u];
        const auto it = std::lower_bound(begin, end, static_cast<int>(v));
        return static_cast<uint32_t>(std::distance(data.node_col_idx.begin(), it));
    };

    std::vector<std::vector<Tier2CsrGatherRef>> pair_elem(data.nnz_nodal);
    for (uint32_t e_act = 0u; e_act < data.active_elem_count; ++e_act) {
        const size_t ndof = data.active_elem_ndof[e_act];
        const uint32_t *nodes = &data.active_elem_nodes[static_cast<size_t>(e_act) * 8u];
        for (size_t a = 0u; a < ndof; ++a) {
            for (size_t b = 0u; b < ndof; ++b) {
                const uint32_t p = find_nodal_pair(nodes[a], nodes[b]);
                pair_elem[p].push_back(Tier2CsrGatherRef{
                    e_act, static_cast<uint8_t>(a), static_cast<uint8_t>(b), 0u});
            }
        }
    }
    std::vector<std::vector<Tier2CsrGatherRef>> pair_mix(data.nnz_nodal);
    for (uint32_t gf = 0u; gf < data.total_mixing_facets; ++gf) {
        const uint32_t nodes6[6]{
            data.mix_minus_facets[gf][0],
            data.mix_minus_facets[gf][1],
            data.mix_minus_facets[gf][2],
            data.mix_plus_facets[gf][0],
            data.mix_plus_facets[gf][1],
            data.mix_plus_facets[gf][2],
        };
        for (size_t a = 0u; a < 6u; ++a) {
            for (size_t b = 0u; b < 6u; ++b) {
                const uint32_t p = find_nodal_pair(nodes6[a], nodes6[b]);
                pair_mix[p].push_back(Tier2CsrGatherRef{
                    gf, static_cast<uint8_t>(a), static_cast<uint8_t>(b), 0u});
            }
        }
    }
    std::vector<std::vector<Tier2CsrGatherRef>> pair_tun(data.nnz_nodal);
    if (data.tunnel_mode == FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A) {
        for (uint32_t tf = 0u; tf < data.total_tunnel_facets; ++tf) {
            const uint32_t nodes6[6]{
                data.tunnel_minus_facets[tf][0],
                data.tunnel_minus_facets[tf][1],
                data.tunnel_minus_facets[tf][2],
                data.tunnel_plus_facets[tf][0],
                data.tunnel_plus_facets[tf][1],
                data.tunnel_plus_facets[tf][2],
            };
            for (size_t a = 0u; a < 6u; ++a) {
                for (size_t b = 0u; b < 6u; ++b) {
                    const uint32_t p = find_nodal_pair(nodes6[a], nodes6[b]);
                    pair_tun[p].push_back(Tier2CsrGatherRef{
                        tf, static_cast<uint8_t>(a), static_cast<uint8_t>(b), 0u});
                }
            }
        }
    }

    auto flatten_refs = [](const std::vector<std::vector<Tier2CsrGatherRef>> &src,
                           std::vector<uint32_t> &offsets,
                           std::vector<Tier2CsrGatherRef> &refs) {
        offsets.resize(src.size() + 1u, 0u);
        size_t total = 0u;
        for (size_t p = 0u; p < src.size(); ++p) {
            offsets[p] = static_cast<uint32_t>(total);
            total += src[p].size();
        }
        offsets[src.size()] = static_cast<uint32_t>(total);
        refs.reserve(total);
        for (const auto &v : src) {
            refs.insert(refs.end(), v.begin(), v.end());
        }
    };
    flatten_refs(pair_elem, data.pair_elem_offsets, data.pair_elem_refs);
    flatten_refs(pair_mix, data.pair_mix_offsets, data.pair_mix_refs);
    flatten_refs(pair_tun, data.pair_tun_offsets, data.pair_tun_refs);

    return true;
}

} // namespace

void tier2_compute_post_solve_diagnostics(
    const Tier2PrecomputedData &data,
    const std::vector<double> &m_xyz,
    const std::vector<double> &solution_4n,
    const std::vector<double> &uneliminated_charge_flux,
    std::vector<double> &out_potential_v,
    std::vector<double> &out_mu_s_xyz,
    std::vector<fullmag_fem_tier2_interface_obs_v1> &out_interface_obs,
    double &out_max_onsager_asymmetry,
    double &out_total_charge_current_a,
    double &out_max_torque_per_s,
    double &out_torque_balance_rel_error,
    const std::vector<double> &torque_g_xyz_per_s)
{
    const uint32_t n = data.n_nodes;
    out_potential_v.resize(n);
    out_mu_s_xyz.resize(static_cast<size_t>(n) * 3u);
    for (uint32_t i = 0u; i < n; ++i) {
        out_potential_v[i] = solution_4n[i];
        out_mu_s_xyz[static_cast<size_t>(i) * 3u + 0u] = solution_4n[static_cast<size_t>(n) + i];
        out_mu_s_xyz[static_cast<size_t>(i) * 3u + 1u] = solution_4n[2u * static_cast<size_t>(n) + i];
        out_mu_s_xyz[static_cast<size_t>(i) * 3u + 2u] = solution_4n[3u * static_cast<size_t>(n) + i];
    }

    // Weak charge current entering higher-voltage Dirichlet terminal(s)
    double v_min = std::numeric_limits<double>::infinity();
    double v_max = -std::numeric_limits<double>::infinity();
    for (double v : data.charge_dirichlet_values_v) {
        v_min = std::min(v_min, v);
        v_max = std::max(v_max, v);
    }
    const double v_mid = 0.5 * (v_min + v_max);
    double high_terminal_current = 0.0;
    for (size_t k = 0u; k < data.charge_dirichlet_nodes.size(); ++k) {
        if (data.charge_dirichlet_values_v[k] > v_mid || v_max == v_min) {
            high_terminal_current += uneliminated_charge_flux[data.charge_dirichlet_nodes[k]];
        }
    }

    // Torque conservation check: compare integral of nodal W_i * T_G against integral of -(hbar*gamma_e/(2e))*(R_J + R_phi + q_abs)
    const double prefactor = -(data.gamma_e_rad_per_s_t * kHbarJs) / (2.0 * kElementaryChargeC);
    std::array<double, 3> nodal_sum_wt{0.0, 0.0, 0.0};
    double max_t_sq = 0.0;
    for (uint32_t i = 0u; i < n; ++i) {
        const size_t b = static_cast<size_t>(i) * 3u;
        const std::array<double, 3> tg{
            torque_g_xyz_per_s[b + 0u],
            torque_g_xyz_per_s[b + 1u],
            torque_g_xyz_per_s[b + 2u],
        };
        max_t_sq = std::max(max_t_sq, dot3(tg, tg));
        const double wi = data.ms_weighted_node_volumes[i];
        if (wi > 0.0) {
            for (size_t c = 0u; c < 3u; ++c) {
                nodal_sum_wt[c] += wi * tg[c];
            }
        }
    }
    out_max_torque_per_s = std::sqrt(max_t_sq);

    std::vector<double> expected_node_f(static_cast<size_t>(n) * 3u, 0.0);
    for (uint32_t e_act = 0u; e_act < data.active_elem_count; ++e_act) {
        const auto &mat = data.active_elem_materials[e_act];
        if (mat.is_torque_target == 0u || mat.is_magnetic == 0u ||
            data.active_elem_barrier_facet[e_act] != UINT32_MAX) {
            continue;
        }
        const double c_j = mat.sigma_s_spm * mat.inv_2_lambda_j_sq;
        const double c_phi = mat.sigma_s_spm * mat.inv_2_lambda_phi_sq;
        if (c_j == 0.0 && c_phi == 0.0) {
            continue;
        }
        const uint8_t ndof = data.active_elem_ndof[e_act];
        const uint8_t nq = data.active_elem_nq[e_act];
        const uint32_t *nodes = &data.active_elem_nodes[static_cast<size_t>(e_act) * 8u];
        const size_t w_base = static_cast<size_t>(e_act) * 8u;
        const size_t sh_base = static_cast<size_t>(e_act) * 64u;
        for (uint8_t q = 0u; q < nq; ++q) {
            const double w = data.active_elem_w_det_j[w_base + q];
            std::array<double, 3> m_q{0.0, 0.0, 0.0};
            std::array<double, 3> mu_q{0.0, 0.0, 0.0};
            for (uint8_t a = 0u; a < ndof; ++a) {
                const double sh = data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + a];
                const uint32_t node = nodes[a];
                for (size_t c = 0u; c < 3u; ++c) {
                    m_q[c] += sh * m_xyz[static_cast<size_t>(node) * 3u + c];
                    mu_q[c] += sh * out_mu_s_xyz[static_cast<size_t>(node) * 3u + c];
                }
            }
            const double mn = norm3(m_q);
            if (mn > 1.0e-12) {
                m_q = {m_q[0] / mn, m_q[1] / mn, m_q[2] / mn};
            }
            const auto mu_x_m = cross3(mu_q, m_q);
            const auto m_x_muxm = cross3(m_q, mu_x_m);
            for (uint8_t a = 0u; a < ndof; ++a) {
                const double sh_a =
                    data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + a];
                const size_t nb = static_cast<size_t>(nodes[a]) * 3u;
                for (size_t c = 0u; c < 3u; ++c) {
                    expected_node_f[nb + c] +=
                        prefactor * w * sh_a * (c_j * mu_x_m[c] + c_phi * m_x_muxm[c]);
                }
            }
        }
    }

    // Per-interface observations + Onsager symmetry metric
    out_interface_obs.assign(data.mixing_interfaces.size(), fullmag_fem_tier2_interface_obs_v1{});
    out_max_onsager_asymmetry = 0.0;
    std::string dummy_err;
    for (size_t mi = 0u; mi < data.mixing_interfaces.size(); ++mi) {
        const auto &iface = data.mixing_interfaces[mi];
        auto &obs = out_interface_obs[mi];
        const double g_up = iface.desc.g_up_spm2;
        const double g_down = iface.desc.g_down_spm2;
        const double g_sum = g_up + g_down;
        const double g_diff = g_up - g_down;
        const double g_r = iface.desc.g_r_spm2;
        const double g_i = iface.desc.g_i_spm2;
        const bool has_sml = iface.desc.has_sml_reservoir != 0u;
        const double g_n = has_sml ? iface.desc.sml_g_n_spm2 : 0.0;
        const double g_f = has_sml ? iface.desc.sml_g_f_spm2 : 0.0;
        const double g_r_lat = has_sml ? iface.desc.sml_g_lattice_spm2 : 1.0;
        const double g_tot = has_sml ? (g_n + g_f + g_r_lat) : 1.0;

        for (size_t f = 0u; f < iface.minus_facets.size(); ++f) {
            const auto &m_tri = iface.minus_facets[f];
            const auto &p_tri = iface.plus_facets[f];
            const double area = iface.facet_areas_m2[f];
            for (size_t q = 0u; q < 6u; ++q) {
                const auto &lam = kMtjTri3Dunavant6Bary[q];
                const double wq = kMtjTri3Dunavant6Weights[q] * area;
                std::array<double, 3> m_q{0.0, 0.0, 1.0};
                compute_facet_m(p_tri, m_xyz, lam, m_q, dummy_err);

                double v_n = 0.0;
                double v_f = 0.0;
                std::array<double, 3> mu_n{0.0, 0.0, 0.0};
                std::array<double, 3> mu_f{0.0, 0.0, 0.0};
                for (size_t a = 0u; a < 3u; ++a) {
                    const uint32_t un = m_tri[a];
                    const uint32_t vp = p_tri[a];
                    v_n += lam[a] * out_potential_v[un];
                    v_f += lam[a] * out_potential_v[vp];
                    for (size_t c = 0u; c < 3u; ++c) {
                        mu_n[c] += lam[a] * out_mu_s_xyz[static_cast<size_t>(un) * 3u + c];
                        mu_f[c] += lam[a] * out_mu_s_xyz[static_cast<size_t>(vp) * 3u + c];
                    }
                }
                const double dv = v_n - v_f;
                const std::array<double, 3> dmu{mu_n[0] - mu_f[0], mu_n[1] - mu_f[1], mu_n[2] - mu_f[2]};
                const double m_dot_dmu = dot3(m_q, dmu);

                // Discrete 8x8 local mortar longitudinal+SML block scaled by D = diag(1, 0.5, 0.5, 0.5, 1, 0.5, 0.5, 0.5)
                // Check exact symmetry (D*B)_{AB} vs (D*B)_{BA}
                double b8[8][8]{};
                b8[0][0] = g_sum;
                b8[0][4] = -g_sum;
                b8[4][0] = -g_sum;
                b8[4][4] = g_sum;
                for (size_t a = 0u; a < 3u; ++a) {
                    b8[0][1 + a] = 0.5 * g_diff * m_q[a];
                    b8[0][5 + a] = -0.5 * g_diff * m_q[a];
                    b8[4][1 + a] = -0.5 * g_diff * m_q[a];
                    b8[4][5 + a] = 0.5 * g_diff * m_q[a];

                    b8[1 + a][0] = 0.5 * g_diff * m_q[a];
                    b8[5 + a][0] = -0.5 * g_diff * m_q[a];
                    b8[1 + a][4] = -0.5 * g_diff * m_q[a];
                    b8[5 + a][4] = 0.5 * g_diff * m_q[a];
                }
                const double s_nn = has_sml ? (g_n * (g_f + g_r_lat) / g_tot) : 0.0;
                const double s_nf = has_sml ? (-g_n * g_f / g_tot) : 0.0;
                const double s_ff = has_sml ? (g_f * (g_n + g_r_lat) / g_tot) : 0.0;
                for (size_t a = 0u; a < 3u; ++a) {
                    for (size_t b = 0u; b < 3u; ++b) {
                        const double p_ab = 0.25 * g_sum * m_q[a] * m_q[b];
                        const double d_ab = (a == b) ? 1.0 : 0.0;
                        b8[1 + a][1 + b] = p_ab + 0.5 * s_nn * d_ab;
                        b8[1 + a][5 + b] = -p_ab + 0.5 * s_nf * d_ab;
                        b8[5 + a][1 + b] = -p_ab + 0.5 * s_nf * d_ab;
                        b8[5 + a][5 + b] = p_ab + 0.5 * s_ff * d_ab;
                    }
                }
                double max_entry = 1.0e-30;
                double max_asym = 0.0;
                for (size_t r = 0u; r < 8u; ++r) {
                    for (size_t c = 0u; c < 8u; ++c) {
                        max_entry = std::max(max_entry, std::abs(b8[r][c]));
                        max_asym = std::max(max_asym, std::abs(b8[r][c] - b8[c][r]));
                    }
                }
                obs.onsager_matrix_asymmetry = std::max(obs.onsager_matrix_asymmetry, max_asym / max_entry);

                obs.charge_current_a += wq * (g_sum * dv + 0.5 * g_diff * m_dot_dmu);
                const std::array<double, 3> inc{
                    g_diff * dv * m_q[0], g_diff * dv * m_q[1], g_diff * dv * m_q[2]};
                const std::array<double, 3> back{
                    0.5 * g_sum * m_dot_dmu * m_q[0],
                    0.5 * g_sum * m_dot_dmu * m_q[1],
                    0.5 * g_sum * m_dot_dmu * m_q[2],
                };
                const auto dmu_x_m = cross3(dmu, m_q);
                const auto m_x_dmuxm = cross3(m_q, dmu_x_m);
                const std::array<double, 3> abs_perp{
                    g_r * m_x_dmuxm[0] + g_i * dmu_x_m[0],
                    g_r * m_x_dmuxm[1] + g_i * dmu_x_m[1],
                    g_r * m_x_dmuxm[2] + g_i * dmu_x_m[2],
                };
                std::array<double, 3> q_nr{0.0, 0.0, 0.0};
                std::array<double, 3> q_fr{0.0, 0.0, 0.0};
                std::array<double, 3> q_rl{0.0, 0.0, 0.0};
                double p_surf = 0.0;
                if (has_sml) {
                    const std::array<double, 3> mu_res{
                        (g_n * mu_n[0] + g_f * mu_f[0]) / g_tot,
                        (g_n * mu_n[1] + g_f * mu_f[1]) / g_tot,
                        (g_n * mu_n[2] + g_f * mu_f[2]) / g_tot,
                    };
                    for (size_t c = 0u; c < 3u; ++c) {
                        q_nr[c] = g_n * (mu_n[c] - mu_res[c]);
                        q_fr[c] = g_f * (mu_f[c] - mu_res[c]);
                        q_rl[c] = g_r_lat * mu_res[c];
                    }
                    const std::array<double, 3> dn{mu_n[0] - mu_res[0], mu_n[1] - mu_res[1], mu_n[2] - mu_res[2]};
                    const std::array<double, 3> df{mu_f[0] - mu_res[0], mu_f[1] - mu_res[1], mu_f[2] - mu_res[2]};
                    p_surf = 0.5 * (g_n * dot3(dn, dn) + g_f * dot3(df, df) + g_r_lat * dot3(mu_res, mu_res));
                }
                for (size_t c = 0u; c < 3u; ++c) {
                    const double q_out_c = inc[c] + back[c] + abs_perp[c] + q_nr[c];
                    const double q_to_c = inc[c] + back[c] - q_fr[c];
                    obs.incoming_longitudinal_a[c] += wq * inc[c];
                    obs.backflow_longitudinal_a[c] += wq * back[c];
                    obs.absorbed_transverse_a[c] += wq * abs_perp[c];
                    obs.normal_to_reservoir_a[c] += wq * q_nr[c];
                    obs.ferromagnet_to_reservoir_a[c] += wq * q_fr[c];
                    obs.reservoir_to_lattice_a[c] += wq * q_rl[c];
                    obs.from_side_outgoing_a[c] += wq * q_out_c;
                    obs.to_side_transmitted_a[c] += wq * q_to_c;
                }
                obs.sml_surface_power_w += wq * p_surf;
                if (iface.desc.is_torque_target_f != 0u) {
                    for (size_t a = 0u; a < 3u; ++a) {
                        const double w_lam = wq * lam[a];
                        const size_t nb = static_cast<size_t>(p_tri[a]) * 3u;
                        for (size_t c = 0u; c < 3u; ++c) {
                            expected_node_f[nb + c] += prefactor * w_lam * abs_perp[c];
                        }
                    }
                }
            }
        }
        double max_bal = 0.0;
        for (size_t c = 0u; c < 3u; ++c) {
            const double diff =
                obs.from_side_outgoing_a[c] -
                (obs.to_side_transmitted_a[c] + obs.absorbed_transverse_a[c] + obs.reservoir_to_lattice_a[c]);
            max_bal = std::max(max_bal, std::abs(diff));
        }
        obs.flux_balance_abs_error_a = max_bal;
        out_max_onsager_asymmetry = std::max(out_max_onsager_asymmetry, obs.onsager_matrix_asymmetry);
    }

    if (data.tunnel_mode != FULLMAG_FEM_TIER2_TUNNEL_NONE) {
        // Report tunnel barrier current as total charge current
        double tunnel_i = 0.0;
        for (size_t f = 0u; f < data.tunnel_minus_facets.size(); ++f) {
            const auto &m_tri = data.tunnel_minus_facets[f];
            const auto &p_tri = data.tunnel_plus_facets[f];
            const double area = data.tunnel_facet_areas_m2[f];
            for (size_t q = 0u; q < 6u; ++q) {
                const auto &lam = kMtjTri3Dunavant6Bary[q];
                const double wq = kMtjTri3Dunavant6Weights[q] * area;
                std::array<double, 3> m_rl{0.0, 0.0, 1.0};
                std::array<double, 3> m_fl{0.0, 0.0, 1.0};
                compute_facet_m(m_tri, m_xyz, lam, m_rl, dummy_err);
                compute_facet_m(p_tri, m_xyz, lam, m_fl, dummy_err);
                const double cos_theta = std::clamp(dot3(m_rl, m_fl), -1.0, 1.0);
                const double g_eff =
                    0.5 * (data.tunnel_g_p_spm2 + data.tunnel_g_ap_spm2) +
                    0.5 * (data.tunnel_g_p_spm2 - data.tunnel_g_ap_spm2) * cos_theta;
                double dv = 0.0;
                std::array<double, 3> dmu{0.0, 0.0, 0.0};
                for (size_t a = 0u; a < 3u; ++a) {
                    dv += lam[a] * (out_potential_v[m_tri[a]] - out_potential_v[p_tri[a]]);
                    for (size_t c = 0u; c < 3u; ++c) {
                        dmu[c] += lam[a] * (out_mu_s_xyz[static_cast<size_t>(m_tri[a]) * 3u + c] -
                                            out_mu_s_xyz[static_cast<size_t>(p_tri[a]) * 3u + c]);
                    }
                }
                double jc = g_eff * dv;
                if (data.tunnel_spin_coupling_mode == FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED) {
                    jc += 0.5 * data.tunnel_polarization_t * g_eff * dot3(m_rl, dmu);
                }
                tunnel_i += wq * jc;
            }
        }
        out_total_charge_current_a = (std::abs(high_terminal_current) > 0.0) ? high_terminal_current : tunnel_i;
    } else {
        out_total_charge_current_a = high_terminal_current;
    }

    std::array<double, 3> integral_expected_wt{0.0, 0.0, 0.0};
    for (uint32_t i = 0u; i < n; ++i) {
        if (!(data.ms_weighted_node_volumes[i] > 0.0)) {
            continue;
        }
        const size_t b = static_cast<size_t>(i) * 3u;
        std::array<double, 3> fi{
            expected_node_f[b + 0u],
            expected_node_f[b + 1u],
            expected_node_f[b + 2u],
        };
        const std::array<double, 3> mi{m_xyz[b + 0u], m_xyz[b + 1u], m_xyz[b + 2u]};
        const double mn = norm3(mi);
        if (mn > 1.0e-12) {
            const std::array<double, 3> m_hat{mi[0] / mn, mi[1] / mn, mi[2] / mn};
            const double f_dot_m = dot3(fi, m_hat);
            for (size_t c = 0u; c < 3u; ++c) {
                fi[c] -= f_dot_m * m_hat[c];
            }
        }
        for (size_t c = 0u; c < 3u; ++c) {
            integral_expected_wt[c] += fi[c];
        }
    }

    const std::array<double, 3> diff_wt{
        nodal_sum_wt[0] - integral_expected_wt[0],
        nodal_sum_wt[1] - integral_expected_wt[1],
        nodal_sum_wt[2] - integral_expected_wt[2],
    };
    const double exp_norm = norm3(integral_expected_wt);
    out_torque_balance_rel_error =
        norm3(diff_wt) / std::max(exp_norm, 1.0e-30);
}

struct Tier2SpinTransportSession {
    Tier2PrecomputedData data;
    std::vector<double> csr_vals;
    std::vector<double> uneliminated_row0_flux;
    mfem::Vector rhs;
    mfem::Vector solution;

    explicit Tier2SpinTransportSession(Tier2PrecomputedData &&precomputed)
        : data(std::move(precomputed)),
          csr_vals(data.nnz_global, 0.0),
          uneliminated_row0_flux(data.n_nodes, 0.0),
          rhs(static_cast<int>(static_cast<size_t>(data.n_nodes) * 4u)),
          solution(static_cast<int>(static_cast<size_t>(data.n_nodes) * 4u))
    {
        rhs = 0.0;
        solution = 0.0;
    }

    bool evaluate(
        const std::vector<double> &m_xyz,
        double /*evaluation_time_s*/,
        std::vector<double> &out_potential_v,
        std::vector<double> &out_mu_s_xyz,
        std::vector<double> &out_torque_g_xyz_per_s,
        std::vector<fullmag_fem_tier2_interface_obs_v1> &out_interface_obs,
        double &out_relative_residual,
        uint32_t &out_linear_iterations,
        double &out_max_onsager_asymmetry,
        double &out_total_charge_current_a,
        double &out_max_torque_per_s,
        double &out_torque_balance_rel_error,
        std::string &out_resolved_solver,
        std::string &error)
    {
        const uint32_t n = data.n_nodes;
        const size_t n_u = static_cast<size_t>(n) * 4u;
        if (m_xyz.size() != static_cast<size_t>(n) * 3u) {
            error = "tier2 magnetization vector length mismatch";
            return false;
        }
        std::fill(csr_vals.begin(), csr_vals.end(), 0.0);
        rhs = 0.0;

        const auto find_nodal_pair = [&](uint32_t u, uint32_t v) -> uint32_t {
            const auto begin = data.node_col_idx.begin() + data.node_row_ptr[u];
            const auto end = data.node_col_idx.begin() + data.node_row_ptr[u + 1u];
            const auto it = std::lower_bound(begin, end, static_cast<int>(v));
            return static_cast<uint32_t>(std::distance(data.node_col_idx.begin(), it));
        };

        // 1. Bulk element assembly
        for (uint32_t e_act = 0u; e_act < data.active_elem_count; ++e_act) {
            double sigma_par = 0.0, sigma_perp = 0.0, sigma = 0.0, sigma_ahe = 0.0, sigma_s = 0.0;
            double p_pol = 0.0, theta_sh = 0.0, c_sf = 0.0, c_j = 0.0, c_phi = 0.0;
            bool use_uniform_m = false;
            std::array<double, 3> uniform_m{0.0, 0.0, 1.0};
            bool ok = true;
            compute_effective_element_material_and_m_at_q(
                data, e_act, m_xyz,
                sigma_par, sigma_perp, sigma, sigma_ahe, sigma_s, p_pol, theta_sh,
                c_sf, c_j, c_phi, use_uniform_m, uniform_m, ok, error);
            if (!ok) {
                return false;
            }
            const auto &mat = data.active_elem_materials[e_act];
            const bool need_q_mag = !use_uniform_m && (mat.is_magnetic != 0u);
            const uint8_t ndof = data.active_elem_ndof[e_act];
            const uint8_t nq = data.active_elem_nq[e_act];
            const uint32_t *nodes = &data.active_elem_nodes[static_cast<size_t>(e_act) * 8u];
            const size_t w_base = static_cast<size_t>(e_act) * 8u;
            const size_t sh_base = static_cast<size_t>(e_act) * 64u;
            const size_t dsh_base = static_cast<size_t>(e_act) * 192u;

            double ke[8][8][4][4]{};
            for (uint8_t q = 0u; q < nq; ++q) {
                std::array<double, 3> mq = uniform_m;
                if (need_q_mag) {
                    std::array<double, 3> raw{0.0, 0.0, 0.0};
                    for (uint8_t a = 0u; a < ndof; ++a) {
                        const double sh = data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + a];
                        const uint32_t node = nodes[a];
                        for (size_t c = 0u; c < 3u; ++c) {
                            raw[c] += sh * m_xyz[static_cast<size_t>(node) * 3u + c];
                        }
                    }
                    const double mn = norm3(raw);
                    if (!std::isfinite(mn) || mn <= 1.0e-12) {
                        error = "tier2 magnetic bulk element quadrature magnetization is zero or non-finite";
                        return false;
                    }
                    mq = {raw[0] / mn, raw[1] / mn, raw[2] / mn};
                }

                double coef[4][4][3][3]{};
                for (int i = 0; i < 3; ++i) {
                    for (int j = 0; j < 3; ++j) {
                        double c00 = sigma_perp * (i == j ? 1.0 : 0.0) +
                                     (sigma_par - sigma_perp) * mq[i] * mq[j];
                        for (int k = 0; k < 3; ++k) {
                            c00 += sigma_ahe * levi_civita(i, k, j) * mq[k];
                        }
                        coef[0][0][i][j] = c00;
                    }
                }
                for (int s = 0; s < 3; ++s) {
                    for (int i = 0; i < 3; ++i) {
                        for (int j = 0; j < 3; ++j) {
                            const double e_ijs = levi_civita(i, j, s);
                            const double pm_d = p_pol * sigma * mq[s] * (i == j ? 1.0 : 0.0);
                            coef[0][1 + s][i][j] = 0.5 * (pm_d + theta_sh * sigma * e_ijs);
                            coef[1 + s][0][i][j] = pm_d + theta_sh * sigma * e_ijs;
                            coef[1 + s][1 + s][i][j] = 0.5 * sigma_s * (i == j ? 1.0 : 0.0);
                        }
                    }
                }
                double react[3][3]{};
                for (int r = 0; r < 3; ++r) {
                    for (int c = 0; c < 3; ++c) {
                        react[r][c] = (r == c ? (c_sf + c_phi) : 0.0) - c_phi * mq[r] * mq[c];
                    }
                }
                react[0][1] += c_j * mq[2];
                react[0][2] -= c_j * mq[1];
                react[1][0] -= c_j * mq[2];
                react[1][2] += c_j * mq[0];
                react[2][0] += c_j * mq[1];
                react[2][1] -= c_j * mq[0];

                const double w = data.active_elem_w_det_j[w_base + q];
                for (uint8_t a = 0u; a < ndof; ++a) {
                    const double sh_a = data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + a];
                    const double *da = &data.active_elem_dshape_xyz[dsh_base + (static_cast<size_t>(q) * 8u + a) * 3u];
                    for (uint8_t b = 0u; b < ndof; ++b) {
                        const double sh_b = data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + b];
                        const double *db = &data.active_elem_dshape_xyz[dsh_base + (static_cast<size_t>(q) * 8u + b) * 3u];
                        for (int rc = 0; rc < 4; ++rc) {
                            for (int cc = 0; cc < 4; ++cc) {
                                double val = 0.0;
                                for (int i = 0; i < 3; ++i) {
                                    for (int j = 0; j < 3; ++j) {
                                        val += da[i] * coef[rc][cc][i][j] * db[j];
                                    }
                                }
                                if (rc >= 1 && cc >= 1) {
                                    val += sh_a * react[rc - 1][cc - 1] * sh_b;
                                }
                                ke[a][b][rc][cc] += w * val;
                            }
                        }
                    }
                }
            }

            for (uint8_t a = 0u; a < ndof; ++a) {
                for (uint8_t b = 0u; b < ndof; ++b) {
                    const uint32_t p = find_nodal_pair(nodes[a], nodes[b]);
                    for (uint32_t rc = 0u; rc < 4u; ++rc) {
                        for (uint32_t cc = 0u; cc < 4u; ++cc) {
                            const size_t slot = tier2_global_csr_slot(
                                n, data.nnz_nodal, data.node_row_ptr, rc, nodes[a], cc, p);
                            csr_vals[slot] += ke[a][b][rc][cc];
                        }
                    }
                }
            }
        }

        // 2. Broken-H1 mixing + SML mortar assembly
        for (size_t mi = 0u; mi < data.mixing_interfaces.size(); ++mi) {
            const auto &iface = data.mixing_interfaces[mi];
            const double g_up = iface.desc.g_up_spm2;
            const double g_down = iface.desc.g_down_spm2;
            const double g_sum = g_up + g_down;
            const double g_diff = g_up - g_down;
            const double g_r = iface.desc.g_r_spm2;
            const double g_i = iface.desc.g_i_spm2;
            const bool has_sml = iface.desc.has_sml_reservoir != 0u;
            const double g_n = has_sml ? iface.desc.sml_g_n_spm2 : 0.0;
            const double g_f = has_sml ? iface.desc.sml_g_f_spm2 : 0.0;
            const double g_r_lat = has_sml ? iface.desc.sml_g_lattice_spm2 : 1.0;
            const double g_tot = has_sml ? (g_n + g_f + g_r_lat) : 1.0;
            const double s_nn = has_sml ? (g_n * (g_f + g_r_lat) / g_tot) : 0.0;
            const double s_nf = has_sml ? (-g_n * g_f / g_tot) : 0.0;
            const double s_ff = has_sml ? (g_f * (g_n + g_r_lat) / g_tot) : 0.0;

            for (size_t f = 0u; f < iface.minus_facets.size(); ++f) {
                const auto &m_tri = iface.minus_facets[f];
                const auto &p_tri = iface.plus_facets[f];
                const uint32_t nodes6[6]{
                    m_tri[0], m_tri[1], m_tri[2], p_tri[0], p_tri[1], p_tri[2]};
                const double area = iface.facet_areas_m2[f];
                double mf[6][6][4][4]{};

                for (size_t q = 0u; q < 6u; ++q) {
                    const auto &lam = kMtjTri3Dunavant6Bary[q];
                    const double wq = kMtjTri3Dunavant6Weights[q] * area;
                    std::array<double, 3> mq{0.0, 0.0, 1.0};
                    if (!compute_facet_m(p_tri, m_xyz, lam, mq, error)) {
                        return false;
                    }

                    // Local 8x8 flux coupling between N=(0..3) and F=(4..7)
                    double b8[8][8]{};
                    // Row 0: +j_{c,n}, Row 4: -j_{c,n}
                    b8[0][0] = g_sum;
                    b8[0][4] = -g_sum;
                    b8[4][0] = -g_sum;
                    b8[4][4] = g_sum;
                    for (int a = 0; a < 3; ++a) {
                        b8[0][1 + a] = 0.5 * g_diff * mq[a];
                        b8[0][5 + a] = -0.5 * g_diff * mq[a];
                        b8[4][1 + a] = -0.5 * g_diff * mq[a];
                        b8[4][5 + a] = 0.5 * g_diff * mq[a];

                        // N spin rows (+q_par + q_abs + q_NR)
                        b8[1 + a][0] = g_diff * mq[a];
                        b8[1 + a][4] = -g_diff * mq[a];
                        // F spin rows (-q_par + q_FR)
                        b8[5 + a][0] = -g_diff * mq[a];
                        b8[5 + a][4] = g_diff * mq[a];

                        for (int b = 0; b < 3; ++b) {
                            const double d_ab = (a == b) ? 1.0 : 0.0;
                            const double p_par = 0.5 * g_sum * mq[a] * mq[b];
                            const double p_perp_sym = g_r * (d_ab - mq[a] * mq[b]);
                            double p_perp_skew = 0.0;
                            for (int c = 0; c < 3; ++c) {
                                p_perp_skew += g_i * levi_civita(a, b, c) * mq[c];
                            }
                            const double q_abs_ab = p_perp_sym + p_perp_skew;
                            b8[1 + a][1 + b] = p_par + q_abs_ab + s_nn * d_ab;
                            b8[1 + a][5 + b] = -p_par - q_abs_ab + s_nf * d_ab;
                            b8[5 + a][1 + b] = -p_par + s_nf * d_ab;
                            b8[5 + a][5 + b] = p_par + s_ff * d_ab;
                        }
                    }

                    for (size_t la = 0u; la < 6u; ++la) {
                        const int sa = (la < 3u) ? 0 : 1;
                        const double na = lam[la % 3u];
                        for (size_t lb = 0u; lb < 6u; ++lb) {
                            const int sb = (lb < 3u) ? 0 : 1;
                            const double nb = lam[lb % 3u];
                            const double w_ab = wq * na * nb;
                            for (int rc = 0; rc < 4; ++rc) {
                                for (int cc = 0; cc < 4; ++cc) {
                                    mf[la][lb][rc][cc] += w_ab * b8[sa * 4 + rc][sb * 4 + cc];
                                }
                            }
                        }
                    }
                }

                for (size_t la = 0u; la < 6u; ++la) {
                    for (size_t lb = 0u; lb < 6u; ++lb) {
                        const uint32_t p = find_nodal_pair(nodes6[la], nodes6[lb]);
                        for (uint32_t rc = 0u; rc < 4u; ++rc) {
                            for (uint32_t cc = 0u; cc < 4u; ++cc) {
                                const size_t slot = tier2_global_csr_slot(
                                    n, data.nnz_nodal, data.node_row_ptr, rc, nodes6[la], cc, p);
                                csr_vals[slot] += mf[la][lb][rc][cc];
                            }
                        }
                    }
                }
            }
        }

        // 3. Optional Broken-H1 2A tunnel barrier mortar assembly
        if (data.tunnel_mode == FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A) {
            for (size_t f = 0u; f < data.tunnel_minus_facets.size(); ++f) {
                const auto &m_tri = data.tunnel_minus_facets[f];
                const auto &p_tri = data.tunnel_plus_facets[f];
                const uint32_t nodes6[6]{
                    m_tri[0], m_tri[1], m_tri[2], p_tri[0], p_tri[1], p_tri[2]};
                const double area = data.tunnel_facet_areas_m2[f];
                double mt[6][6][4][4]{};

                for (size_t q = 0u; q < 6u; ++q) {
                    const auto &lam = kMtjTri3Dunavant6Bary[q];
                    const double wq = kMtjTri3Dunavant6Weights[q] * area;
                    std::array<double, 3> m_rl{0.0, 0.0, 1.0};
                    std::array<double, 3> m_fl{0.0, 0.0, 1.0};
                    if (!compute_facet_m(m_tri, m_xyz, lam, m_rl, error) ||
                        !compute_facet_m(p_tri, m_xyz, lam, m_fl, error)) {
                        return false;
                    }
                    const double cos_theta = std::clamp(dot3(m_rl, m_fl), -1.0, 1.0);
                    const double g_eff =
                        0.5 * (data.tunnel_g_p_spm2 + data.tunnel_g_ap_spm2) +
                        0.5 * (data.tunnel_g_p_spm2 - data.tunnel_g_ap_spm2) * cos_theta;

                    double b8[8][8]{};
                    b8[0][0] = g_eff;
                    b8[0][4] = -g_eff;
                    b8[4][0] = -g_eff;
                    b8[4][4] = g_eff;
                    if (data.tunnel_spin_coupling_mode == FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED) {
                        const double pt = data.tunnel_polarization_t;
                        for (int a = 0; a < 3; ++a) {
                            b8[0][1 + a] = 0.5 * pt * g_eff * m_rl[a];
                            b8[0][5 + a] = -0.5 * pt * g_eff * m_rl[a];
                            b8[4][1 + a] = -0.5 * pt * g_eff * m_rl[a];
                            b8[4][5 + a] = 0.5 * pt * g_eff * m_rl[a];

                            b8[1 + a][0] = pt * g_eff * m_rl[a];
                            b8[1 + a][4] = -pt * g_eff * m_rl[a];
                            b8[5 + a][0] = -pt * g_eff * m_rl[a];
                            b8[5 + a][4] = pt * g_eff * m_rl[a];

                            b8[1 + a][1 + a] = 0.5 * g_eff;
                            b8[1 + a][5 + a] = -0.5 * g_eff;
                            b8[5 + a][1 + a] = -0.5 * g_eff;
                            b8[5 + a][5 + a] = 0.5 * g_eff;
                        }
                    }

                    for (size_t la = 0u; la < 6u; ++la) {
                        const int sa = (la < 3u) ? 0 : 1;
                        const double na = lam[la % 3u];
                        for (size_t lb = 0u; lb < 6u; ++lb) {
                            const int sb = (lb < 3u) ? 0 : 1;
                            const double nb = lam[lb % 3u];
                            const double w_ab = wq * na * nb;
                            for (int rc = 0; rc < 4; ++rc) {
                                for (int cc = 0; cc < 4; ++cc) {
                                    mt[la][lb][rc][cc] += w_ab * b8[sa * 4 + rc][sb * 4 + cc];
                                }
                            }
                        }
                    }
                }

                for (size_t la = 0u; la < 6u; ++la) {
                    for (size_t lb = 0u; lb < 6u; ++lb) {
                        const uint32_t p = find_nodal_pair(nodes6[la], nodes6[lb]);
                        for (uint32_t rc = 0u; rc < 4u; ++rc) {
                            for (uint32_t cc = 0u; cc < 4u; ++cc) {
                                const size_t slot = tier2_global_csr_slot(
                                    n, data.nnz_nodal, data.node_row_ptr, rc, nodes6[la], cc, p);
                                csr_vals[slot] += mt[la][lb][rc][cc];
                            }
                        }
                    }
                }
            }
        }

        // Save uneliminated charge CSR rows for conservative boundary terminal flux check
        const std::vector<double> charge_csr_uneliminated(
            csr_vals.begin(),
            csr_vals.begin() + static_cast<ptrdiff_t>(4u * data.nnz_nodal));

        // 4. Compute diag_scale on active non-Dirichlet rows and apply Dirichlet row elimination
        double diag_sum = 0.0;
        size_t diag_count = 0u;
        for (uint32_t rc = 0u; rc < 4u; ++rc) {
            for (uint32_t i = 0u; i < n; ++i) {
                const size_t dof_r = static_cast<size_t>(rc) * n + i;
                if (data.dirichlet_mask[dof_r] != 0u) {
                    continue;
                }
                const uint32_t p_diag = find_nodal_pair(i, i);
                const size_t slot = tier2_global_csr_slot(
                    n, data.nnz_nodal, data.node_row_ptr, rc, i, rc, p_diag);
                const double d = csr_vals[slot];
                if (std::isfinite(d) && d > 0.0) {
                    diag_sum += d;
                    diag_count += 1u;
                }
            }
        }
        double diag_scale = (diag_count > 0u) ? (diag_sum / static_cast<double>(diag_count)) : 1.0;
        if (!std::isfinite(diag_scale) || !(diag_scale > 0.0)) {
            diag_scale = 1.0;
        }

        for (uint32_t rc = 0u; rc < 4u; ++rc) {
            for (uint32_t i = 0u; i < n; ++i) {
                const size_t dof_r = static_cast<size_t>(rc) * n + i;
                if (data.dirichlet_mask[dof_r] == 0u) {
                    continue;
                }
                const double scale_val = (data.active_node[i] != 0u) ? diag_scale : 1.0;
                const int r_start = data.global_row_ptr[dof_r];
                const int r_end = data.global_row_ptr[dof_r + 1u];
                for (int idx = r_start; idx < r_end; ++idx) {
                    csr_vals[static_cast<size_t>(idx)] =
                        (data.global_col_idx[static_cast<size_t>(idx)] == static_cast<int>(dof_r))
                            ? scale_val
                            : 0.0;
                }
                rhs[static_cast<int>(dof_r)] = scale_val * data.dirichlet_values[dof_r];
            }
        }

        // 5. Linear solve using SparseLinearSolver (PETSc/MUMPS -> HYPRE -> MFEM serial)
        mfem::SparseMatrix sys_mat(
            data.global_row_ptr.data(),
            data.global_col_idx.data(),
            csr_vals.data(),
            static_cast<int>(n_u),
            static_cast<int>(n_u),
            false,
            false,
            true);

        multiphysics::SparseSolveConfig solve_cfg{};
        solve_cfg.kind = multiphysics::SparseMatrixKind::GeneralNonsymmetric;
        solve_cfg.execution_target = multiphysics::SparseExecutionTarget::Cpu;
        solve_cfg.cpu_backend = multiphysics::SparseCpuBackendPolicy::Auto;
        solve_cfg.relative_tolerance = data.linear_rel_tol;
        solve_cfg.absolute_tolerance = 0.0;
        solve_cfg.maximum_iterations = static_cast<int>(data.linear_max_iters);
        solve_cfg.gmres_kdim = 100;
        solve_cfg.by_nodes_component_count = 4;
        solve_cfg.max_refinement_sweeps = 2;

        multiphysics::SparseSolveStats stats{};
        try {
            multiphysics::SparseLinearSolver solver(sys_mat, solve_cfg);
            stats = solver.solve(rhs, solution, 0.0);
        } catch (const std::exception &ex) {
            error = std::string("tier2 CPU sparse linear solve failed: ") + ex.what();
            return false;
        }
        out_resolved_solver = stats.resolved_solver;
        out_linear_iterations = static_cast<uint32_t>(std::max(0, stats.iterations));
        out_relative_residual = stats.independent_relative_residual;
        if (!stats.converged) {
            error = "tier2 CPU coupled linear solve did not converge (residual=" +
                    std::to_string(stats.independent_relative_residual) + ")";
            return false;
        }

        std::vector<double> sol_vec(n_u, 0.0);
        const double *sol_ptr = solution.HostRead();
        std::copy(sol_ptr, sol_ptr + n_u, sol_vec.begin());

        // Evaluate uneliminated charge residual K_0 * u for conservative terminal current
        for (uint32_t i = 0u; i < n; ++i) {
            const int r_start = data.global_row_ptr[i];
            const int r_end = data.global_row_ptr[i + 1u];
            double acc = 0.0;
            for (int idx = r_start; idx < r_end; ++idx) {
                const int col = data.global_col_idx[static_cast<size_t>(idx)];
                acc += charge_csr_uneliminated[static_cast<size_t>(idx)] * sol_vec[static_cast<size_t>(col)];
            }
            uneliminated_row0_flux[i] = acc;
        }

        // 6. Extract DG0-W_i torque T_G on magnetic nodes
        const double prefactor = -(data.gamma_e_rad_per_s_t * kHbarJs) / (2.0 * kElementaryChargeC);
        out_torque_g_xyz_per_s.assign(static_cast<size_t>(n) * 3u, 0.0);

        for (uint32_t e_act = 0u; e_act < data.active_elem_count; ++e_act) {
            const auto &mat = data.active_elem_materials[e_act];
            if (mat.is_torque_target == 0u || mat.is_magnetic == 0u ||
                data.active_elem_barrier_facet[e_act] != UINT32_MAX) {
                continue;
            }
            const double c_j = mat.sigma_s_spm * mat.inv_2_lambda_j_sq;
            const double c_phi = mat.sigma_s_spm * mat.inv_2_lambda_phi_sq;
            if (c_j == 0.0 && c_phi == 0.0) {
                continue;
            }
            const uint8_t ndof = data.active_elem_ndof[e_act];
            const uint8_t nq = data.active_elem_nq[e_act];
            const uint32_t *nodes = &data.active_elem_nodes[static_cast<size_t>(e_act) * 8u];
            const size_t w_base = static_cast<size_t>(e_act) * 8u;
            const size_t sh_base = static_cast<size_t>(e_act) * 64u;
            for (uint8_t q = 0u; q < nq; ++q) {
                const double w = data.active_elem_w_det_j[w_base + q];
                std::array<double, 3> mq{0.0, 0.0, 0.0};
                std::array<double, 3> mu_q{0.0, 0.0, 0.0};
                for (uint8_t a = 0u; a < ndof; ++a) {
                    const double sh = data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + a];
                    const uint32_t node = nodes[a];
                    for (size_t c = 0u; c < 3u; ++c) {
                        mq[c] += sh * m_xyz[static_cast<size_t>(node) * 3u + c];
                        mu_q[c] += sh * sol_vec[static_cast<size_t>(1u + c) * n + node];
                    }
                }
                const double mn = norm3(mq);
                mq = {mq[0] / mn, mq[1] / mn, mq[2] / mn};
                const auto mu_x_m = cross3(mu_q, mq);
                const auto m_x_muxm = cross3(mq, mu_x_m);
                const std::array<double, 3> sink{
                    c_j * mu_x_m[0] + c_phi * m_x_muxm[0],
                    c_j * mu_x_m[1] + c_phi * m_x_muxm[1],
                    c_j * mu_x_m[2] + c_phi * m_x_muxm[2],
                };
                for (uint8_t a = 0u; a < ndof; ++a) {
                    const double w_sh = w * data.active_elem_shape[sh_base + static_cast<size_t>(q) * 8u + a];
                    const size_t nb = static_cast<size_t>(nodes[a]) * 3u;
                    for (size_t c = 0u; c < 3u; ++c) {
                        out_torque_g_xyz_per_s[nb + c] += prefactor * w_sh * sink[c];
                    }
                }
            }
        }

        for (size_t mi = 0u; mi < data.mixing_interfaces.size(); ++mi) {
            const auto &iface = data.mixing_interfaces[mi];
            if (iface.desc.is_torque_target_f == 0u) {
                continue;
            }
            const double g_r = iface.desc.g_r_spm2;
            const double g_i = iface.desc.g_i_spm2;
            if (g_r == 0.0 && g_i == 0.0) {
                continue;
            }
            for (size_t f = 0u; f < iface.minus_facets.size(); ++f) {
                const auto &m_tri = iface.minus_facets[f];
                const auto &p_tri = iface.plus_facets[f];
                const double area = iface.facet_areas_m2[f];
                for (size_t q = 0u; q < 6u; ++q) {
                    const auto &lam = kMtjTri3Dunavant6Bary[q];
                    const double wq = kMtjTri3Dunavant6Weights[q] * area;
                    std::array<double, 3> mq{0.0, 0.0, 1.0};
                    if (!compute_facet_m(p_tri, m_xyz, lam, mq, error)) {
                        return false;
                    }
                    std::array<double, 3> dmu{0.0, 0.0, 0.0};
                    for (size_t a = 0u; a < 3u; ++a) {
                        const uint32_t un = m_tri[a];
                        const uint32_t vp = p_tri[a];
                        for (size_t c = 0u; c < 3u; ++c) {
                            dmu[c] += lam[a] * (sol_vec[static_cast<size_t>(1u + c) * n + un] -
                                                sol_vec[static_cast<size_t>(1u + c) * n + vp]);
                        }
                    }
                    const auto dmu_x_m = cross3(dmu, mq);
                    const auto m_x_dmuxm = cross3(mq, dmu_x_m);
                    const std::array<double, 3> abs_perp{
                        g_r * m_x_dmuxm[0] + g_i * dmu_x_m[0],
                        g_r * m_x_dmuxm[1] + g_i * dmu_x_m[1],
                        g_r * m_x_dmuxm[2] + g_i * dmu_x_m[2],
                    };
                    for (size_t a = 0u; a < 3u; ++a) {
                        const double w_lam = wq * lam[a];
                        const size_t nb = static_cast<size_t>(p_tri[a]) * 3u;
                        for (size_t c = 0u; c < 3u; ++c) {
                            out_torque_g_xyz_per_s[nb + c] += prefactor * w_lam * abs_perp[c];
                        }
                    }
                }
            }
        }

        // Divide by DG0 W_i and project perpendicular to nodal unit magnetization m_i
        for (uint32_t i = 0u; i < n; ++i) {
            const size_t b = static_cast<size_t>(i) * 3u;
            const double wi = data.ms_weighted_node_volumes[i];
            if (!(wi > 0.0)) {
                out_torque_g_xyz_per_s[b + 0u] = 0.0;
                out_torque_g_xyz_per_s[b + 1u] = 0.0;
                out_torque_g_xyz_per_s[b + 2u] = 0.0;
                continue;
            }
            const double inv_wi = 1.0 / wi;
            std::array<double, 3> tg{
                out_torque_g_xyz_per_s[b + 0u] * inv_wi,
                out_torque_g_xyz_per_s[b + 1u] * inv_wi,
                out_torque_g_xyz_per_s[b + 2u] * inv_wi,
            };
            const std::array<double, 3> mi{m_xyz[b + 0u], m_xyz[b + 1u], m_xyz[b + 2u]};
            const double mn = norm3(mi);
            if (mn > 1.0e-12) {
                const std::array<double, 3> m_hat{mi[0] / mn, mi[1] / mn, mi[2] / mn};
                const double t_dot_m = dot3(tg, m_hat);
                for (size_t c = 0u; c < 3u; ++c) {
                    tg[c] -= t_dot_m * m_hat[c];
                }
            }
            out_torque_g_xyz_per_s[b + 0u] = tg[0];
            out_torque_g_xyz_per_s[b + 1u] = tg[1];
            out_torque_g_xyz_per_s[b + 2u] = tg[2];
        }

        tier2_compute_post_solve_diagnostics(
            data,
            m_xyz,
            sol_vec,
            uneliminated_row0_flux,
            out_potential_v,
            out_mu_s_xyz,
            out_interface_obs,
            out_max_onsager_asymmetry,
            out_total_charge_current_a,
            out_max_torque_per_s,
            out_torque_balance_rel_error,
            out_torque_g_xyz_per_s);
        return true;
    }
};

bool configure_tier2_spin_transport(
    Context &ctx,
    const fullmag_fem_tier2_spin_config_v1 *config,
    std::string &error,
    int *error_code_out)
{
    auto &t2 = ctx.tier2_spin_transport;
    if (config == nullptr) {
        gpu_tier2_spin_transport_release(ctx);
        t2 = {};
        return true;
    }

    if (config->execution_lane != FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE &&
        config->execution_lane != FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE) {
        return set_error(error, error_code_out, FULLMAG_FEM_ERR_INVALID, "tier2 invalid execution_lane");
    }

    Tier2PrecomputedData precomputed;
    if (!build_precomputed_data(ctx, *config, precomputed, error, error_code_out)) {
        return false;
    }

    const bool want_gpu =
        (config->execution_lane == FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE);
    if (want_gpu) {
        if (!gpu_tier2_spin_transport_available()) {
            return set_error(
                error,
                error_code_out,
                FULLMAG_FEM_ERR_UNAVAILABLE,
                "FEM GPU Tier-2 spin transport requested, but CUDA + cuDSS is unavailable (zero CPU fallback)");
        }
        if (!ctx.gpu_state.device.lifecycle.allocated) {
            return set_error(
                error,
                error_code_out,
                FULLMAG_FEM_ERR_INVALID,
                "FEM GPU Tier-2 spin transport requires initialized FemGpuState (strict device residency)");
        }
        gpu_tier2_spin_transport_release(ctx);
        t2 = {};
        if (!gpu_tier2_spin_transport_initialize(ctx, precomputed, error, error_code_out)) {
            return false;
        }
        t2.enabled = true;
        t2.apply_torque_in_rk = precomputed.apply_torque_in_rk;
        t2.resolved_on_gpu = true;
        t2.execution_lane = FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE;
        t2.potential_v.assign(precomputed.n_nodes, 0.0);
        t2.mu_s_xyz.assign(static_cast<size_t>(precomputed.n_nodes) * 3u, 0.0);
        t2.torque_g_xyz_per_s.assign(static_cast<size_t>(precomputed.n_nodes) * 3u, 0.0);
        t2.interface_obs.resize(precomputed.mixing_interfaces.size());
        ctx.stepper.workspace.fsal_valid = false;
        ctx.gpu_state.device.rk.fsal_valid = false;
        return true;
    }

    gpu_tier2_spin_transport_release(ctx);
    t2 = {};
    t2.enabled = true;
    t2.apply_torque_in_rk = precomputed.apply_torque_in_rk;
    t2.resolved_on_gpu = false;
    t2.execution_lane = FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE;
    t2.potential_v.assign(precomputed.n_nodes, 0.0);
    t2.mu_s_xyz.assign(static_cast<size_t>(precomputed.n_nodes) * 3u, 0.0);
    t2.torque_g_xyz_per_s.assign(static_cast<size_t>(precomputed.n_nodes) * 3u, 0.0);
    t2.interface_obs.resize(precomputed.mixing_interfaces.size());
    t2.session = std::make_shared<Tier2SpinTransportSession>(std::move(precomputed));
    ctx.stepper.workspace.fsal_valid = false;
    return true;
}

bool clone_tier2_spin_transport_for_snapshot(
    const Tier2SpinTransportRuntimeState &source,
    Tier2SpinTransportRuntimeState &snapshot,
    std::string &error)
{
    if (!source.enabled) {
        snapshot = source;
        return true;
    }
    if (source.resolved_on_gpu || source.gpu != nullptr || source.session == nullptr) {
        error = "tier2 CPU snapshot requires an initialized CPU session";
        return false;
    }
    snapshot = source;
    // The precomputed arrays own their storage. The new session owns independent
    // assembly buffers and the previous solution used by the live solver.
    Tier2PrecomputedData data = source.session->data;
    auto session = std::make_shared<Tier2SpinTransportSession>(std::move(data));
    session->solution = source.session->solution;
    snapshot.session = std::move(session);
    return true;
}

bool evaluate_tier2_spin_transport_stage(
    Context &ctx,
    const std::vector<double> &m_xyz,
    double evaluation_time_s,
    uint64_t /*stage_identity*/,
    std::string &error)
{
    auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled) {
        return true;
    }
    if (t2.resolved_on_gpu || t2.gpu != nullptr) {
        error = "tier2 GPU spin transport cannot run via CPU host stage evaluation (strict GPU residency)";
        return false;
    }
    if (t2.session == nullptr) {
        error = "tier2 CPU session is uninitialized";
        return false;
    }
    t2.has_valid_solution = false;
    t2.last_converged = false;
    if (!t2.session->evaluate(
            m_xyz,
            evaluation_time_s,
            t2.potential_v,
            t2.mu_s_xyz,
            t2.torque_g_xyz_per_s,
            t2.interface_obs,
            t2.relative_residual,
            t2.last_linear_iterations,
            t2.max_onsager_asymmetry,
            t2.total_charge_current_a,
            t2.max_torque_per_s,
            t2.torque_balance_rel_error,
            t2.resolved_solver,
            error)) {
        return false;
    }
    t2.solve_count += 1u;
    t2.has_valid_solution = true;
    t2.last_converged = true;
    return true;
}

void add_tier2_spin_transport_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &out_k,
    double &max_rhs)
{
    const auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled || !t2.apply_torque_in_rk || t2.torque_g_xyz_per_s.empty()) {
        return;
    }
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t dof_len = n_nodes * 3u;
    if (m_xyz.size() < dof_len || out_k.size() < dof_len || t2.torque_g_xyz_per_s.size() < dof_len) {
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
        const std::array<double, 3> tg{
            t2.torque_g_xyz_per_s[b + 0u],
            t2.torque_g_xyz_per_s[b + 1u],
            t2.torque_g_xyz_per_s[b + 2u],
        };
        if (tg[0] == 0.0 && tg[1] == 0.0 && tg[2] == 0.0) {
            continue;
        }
        const std::array<double, 3> raw_m{m_xyz[b + 0u], m_xyz[b + 1u], m_xyz[b + 2u]};
        const double mn = norm3(raw_m);
        if (!(mn > 1.0e-15)) {
            continue;
        }
        const std::array<double, 3> m_hat{raw_m[0] / mn, raw_m[1] / mn, raw_m[2] / mn};
        const double alpha = has_alpha_field ? ctx.material_fields.alpha_field[i] : uniform_alpha;
        const double inv_gilbert = 1.0 / (1.0 + alpha * alpha);
        const auto m_cross_tg = cross3(m_hat, tg);
        for (size_t c = 0u; c < 3u; ++c) {
            out_k[b + c] += (tg[c] + alpha * m_cross_tg[c]) * inv_gilbert;
        }
        const double nrm = vector_norm3(out_k[b + 0u], out_k[b + 1u], out_k[b + 2u]);
        if (nrm > max_rhs) {
            max_rhs = nrm;
        }
    }
}

bool query_tier2_spin_transport_state(
    Context &ctx,
    fullmag_fem_tier2_spin_state_v1 *out_state,
    fullmag_fem_tier2_interface_obs_v1 *out_interface_obs,
    uint32_t interface_obs_cap,
    std::string &error)
{
    auto &t2 = ctx.tier2_spin_transport;
    if (t2.enabled && t2.resolved_on_gpu && t2.gpu != nullptr) {
        if (!gpu_tier2_spin_transport_sync_host_state(ctx, error)) {
            return false;
        }
    }
    if (out_state != nullptr) {
        out_state->enabled = t2.enabled ? 1u : 0u;
        out_state->last_converged = t2.last_converged ? 1u : 0u;
        out_state->last_linear_iterations = t2.last_linear_iterations;
        out_state->resolved_on_gpu = t2.resolved_on_gpu ? 1u : 0u;
        out_state->solve_count = t2.solve_count;
        out_state->relative_residual = t2.relative_residual;
        out_state->max_onsager_asymmetry = t2.max_onsager_asymmetry;
        out_state->total_charge_current_a = t2.total_charge_current_a;
        out_state->max_torque_per_s = t2.max_torque_per_s;
        out_state->torque_balance_rel_error = t2.torque_balance_rel_error;
        std::memset(out_state->resolved_solver, 0, sizeof(out_state->resolved_solver));
        const size_t copy_len = std::min(t2.resolved_solver.size(), sizeof(out_state->resolved_solver) - 1u);
        if (copy_len > 0u) {
            std::memcpy(out_state->resolved_solver, t2.resolved_solver.data(), copy_len);
        }
    }
    if (out_interface_obs != nullptr) {
        const size_t count = std::min(static_cast<size_t>(interface_obs_cap), t2.interface_obs.size());
        if (count > 0u) {
            std::memcpy(
                out_interface_obs,
                t2.interface_obs.data(),
                count * sizeof(fullmag_fem_tier2_interface_obs_v1));
        }
    }
    return true;
}

bool copy_tier2_spin_transport_fields(
    Context &ctx,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_xyz,
    uint64_t torque_len,
    std::string &error)
{
    auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled) {
        error = "tier2 spin transport is not enabled";
        return false;
    }
    if (t2.resolved_on_gpu && t2.gpu != nullptr) {
        if (!gpu_tier2_spin_transport_sync_host_state(ctx, error)) {
            return false;
        }
    }
    if (!t2.has_valid_solution) {
        error = "tier2 spin transport has no evaluated solution yet";
        return false;
    }
    if (out_potential_v != nullptr) {
        if (potential_len != t2.potential_v.size()) {
            error = "tier2 out_potential_v length mismatch";
            return false;
        }
        std::memcpy(out_potential_v, t2.potential_v.data(), t2.potential_v.size() * sizeof(double));
    }
    if (out_mu_s_xyz != nullptr) {
        if (mu_s_len != t2.mu_s_xyz.size()) {
            error = "tier2 out_mu_s_xyz length mismatch";
            return false;
        }
        std::memcpy(out_mu_s_xyz, t2.mu_s_xyz.data(), t2.mu_s_xyz.size() * sizeof(double));
    }
    if (out_torque_xyz != nullptr) {
        if (torque_len != t2.torque_g_xyz_per_s.size()) {
            error = "tier2 out_torque_xyz length mismatch";
            return false;
        }
        std::memcpy(out_torque_xyz, t2.torque_g_xyz_per_s.data(), t2.torque_g_xyz_per_s.size() * sizeof(double));
    }
    return true;
}

} // namespace fullmag::fem::transport

#else

namespace fullmag::fem::transport {

bool configure_tier2_spin_transport(
    Context &ctx,
    const fullmag_fem_tier2_spin_config_v1 *config,
    std::string &error,
    int *error_code_out)
{
    if (config == nullptr) {
        ctx.tier2_spin_transport = {};
        return true;
    }
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    error = "FEM Tier-2 spin transport requires FULLMAG_USE_MFEM_STACK=ON";
    return false;
}

bool clone_tier2_spin_transport_for_snapshot(
    const Tier2SpinTransportRuntimeState &source,
    Tier2SpinTransportRuntimeState &snapshot,
    std::string &error)
{
    if (source.enabled) {
        error = "FEM Tier-2 spin transport requires FULLMAG_USE_MFEM_STACK=ON";
        return false;
    }
    snapshot = source;
    return true;
}

bool evaluate_tier2_spin_transport_stage(
    Context &ctx,
    const std::vector<double> &,
    double,
    uint64_t,
    std::string &error)
{
    if (!ctx.tier2_spin_transport.enabled) {
        return true;
    }
    error = "FEM Tier-2 spin transport requires FULLMAG_USE_MFEM_STACK=ON";
    return false;
}

void add_tier2_spin_transport_rhs_aos(
    const Context &,
    const std::vector<double> &,
    std::vector<double> &,
    double &) {}

bool query_tier2_spin_transport_state(
    Context &,
    fullmag_fem_tier2_spin_state_v1 *,
    fullmag_fem_tier2_interface_obs_v1 *,
    uint32_t,
    std::string &error)
{
    error = "FEM Tier-2 spin transport requires FULLMAG_USE_MFEM_STACK=ON";
    return false;
}

bool copy_tier2_spin_transport_fields(
    Context &,
    double *,
    uint64_t,
    double *,
    uint64_t,
    double *,
    uint64_t,
    std::string &error)
{
    error = "FEM Tier-2 spin transport requires FULLMAG_USE_MFEM_STACK=ON";
    return false;
}

} // namespace fullmag::fem::transport

#endif
