#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"

#include "cpu/mfem/transport/tunnel_barrier_conductance.hpp"

#if FULLMAG_HAS_MFEM_STACK

#include "core/fem_marker_map.hpp"
#include "cpu/mfem/common/sparse_linear_solver.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"

#include <mfem.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <memory>
#include <stdexcept>
#include <string>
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

bool set_invalid(std::string &error, int *code_out, const std::string &msg)
{
    error = msg;
    if (code_out != nullptr) {
        *code_out = FULLMAG_FEM_ERR_INVALID;
    }
    return false;
}

} // namespace

bool solve_tunnel_barrier_robin_cpu(
    const fullmag_fem_tunnel_robin_problem_v1 &problem,
    const FemMeshRuntimeState &mesh_state,
    TunnelBarrierRobinSolution &out,
    std::string &error,
    int *error_code_out)
{
    out = {};
    error.clear();
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_OK;
    }

    if (problem.barrier == nullptr) {
        return set_invalid(error, error_code_out, "tunnel robin problem barrier pointer is null");
    }
    const auto &barrier = *problem.barrier;
    if (barrier.barrier_formulation != FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN) {
        return set_invalid(
            error,
            error_code_out,
            "FEM M2.2a steady charge oracle supports barrier_formulation=broken_h1_robin (0) only");
    }

    if (mesh_state.n_nodes == 0u || mesh_state.n_elements == 0u) {
        return set_invalid(error, error_code_out, "tunnel robin mesh has no nodes or elements");
    }
    if (problem.node_count != mesh_state.n_nodes ||
        problem.element_count != mesh_state.n_elements) {
        return set_invalid(
            error,
            error_code_out,
            "tunnel robin node_count/element_count mismatch with mesh descriptor");
    }
    if (problem.element_sigma_spm == nullptr || problem.node_m_xyz == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "tunnel robin element_sigma_spm and node_m_xyz must be non-null");
    }
    if (problem.facet_count == 0u ||
        problem.minus_facet_nodes == nullptr ||
        problem.plus_facet_nodes == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "tunnel robin requires facet_count > 0 and non-null facet node arrays");
    }
    if (problem.minus_terminal_node_count == 0u ||
        problem.plus_terminal_node_count == 0u ||
        problem.minus_terminal_nodes == nullptr ||
        problem.plus_terminal_nodes == nullptr) {
        return set_invalid(
            error,
            error_code_out,
            "tunnel robin requires non-empty minus and plus terminal node lists");
    }
    if (!std::isfinite(problem.minus_terminal_potential_v) ||
        !std::isfinite(problem.plus_terminal_potential_v)) {
        return set_invalid(
            error, error_code_out, "tunnel robin terminal potentials must be finite");
    }
    if (!std::isfinite(problem.linear_rel_tol) || problem.linear_rel_tol <= 0.0 ||
        !std::isfinite(problem.newton_rel_tol) || problem.newton_rel_tol <= 0.0 ||
        problem.linear_max_iters == 0u || problem.newton_max_iters == 0u) {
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

    for (uint32_t e = 0u; e < n_elements; ++e) {
        const double sig = problem.element_sigma_spm[e];
        if (!std::isfinite(sig) || sig < 0.0) {
            return set_invalid(
                error,
                error_code_out,
                "element_sigma_spm entries must be finite and non-negative");
        }
    }

    std::vector<bool> active_dof(static_cast<size_t>(n_nodes), false);
    for (uint32_t e = 0u; e < n_elements; ++e) {
        if (problem.element_sigma_spm[e] <= 0.0) {
            continue;
        }
        const uint32_t begin = mesh_state.cell_offsets[e];
        const uint32_t end = mesh_state.cell_offsets[e + 1u];
        for (uint32_t idx = begin; idx < end; ++idx) {
            const uint32_t v = mesh_state.cell_nodes[idx];
            if (v >= n_nodes) {
                return set_invalid(error, error_code_out, "mesh cell node out of bounds");
            }
            active_dof[static_cast<size_t>(v)] = true;
        }
    }

    std::vector<double> unit_m_xyz(static_cast<size_t>(n_nodes) * 3u, 0.0);
    for (uint32_t i = 0u; i < n_nodes; ++i) {
        const size_t b = static_cast<size_t>(i) * 3u;
        const double mx = problem.node_m_xyz[b + 0u];
        const double my = problem.node_m_xyz[b + 1u];
        const double mz = problem.node_m_xyz[b + 2u];
        const double nrm = std::sqrt(mx * mx + my * my + mz * mz);
        if (!std::isfinite(mx) || !std::isfinite(my) || !std::isfinite(mz) || nrm <= 1.0e-12) {
            if (active_dof[i]) {
                return set_invalid(
                    error,
                    error_code_out,
                    "node_m_xyz contains non-finite or zero-length vector on conducting node");
            }
            unit_m_xyz[b + 2u] = 1.0;
        } else {
            unit_m_xyz[b + 0u] = mx / nrm;
            unit_m_xyz[b + 1u] = my / nrm;
            unit_m_xyz[b + 2u] = mz / nrm;
        }
    }

    std::vector<uint32_t> minus_term_nodes;
    std::vector<uint32_t> plus_term_nodes;
    std::unordered_set<uint32_t> minus_term_set;
    std::unordered_set<uint32_t> plus_term_set;
    minus_term_nodes.reserve(static_cast<size_t>(problem.minus_terminal_node_count));
    for (uint64_t i = 0u; i < problem.minus_terminal_node_count; ++i) {
        const uint32_t node = problem.minus_terminal_nodes[i];
        if (node >= n_nodes) {
            return set_invalid(error, error_code_out, "minus_terminal_nodes entry out of range");
        }
        if (!active_dof[node]) {
            return set_invalid(
                error,
                error_code_out,
                "minus_terminal_nodes touches element with non-positive sigma");
        }
        if (minus_term_set.insert(node).second) {
            minus_term_nodes.push_back(node);
        }
    }
    plus_term_nodes.reserve(static_cast<size_t>(problem.plus_terminal_node_count));
    for (uint64_t i = 0u; i < problem.plus_terminal_node_count; ++i) {
        const uint32_t node = problem.plus_terminal_nodes[i];
        if (node >= n_nodes) {
            return set_invalid(error, error_code_out, "plus_terminal_nodes entry out of range");
        }
        if (!active_dof[node]) {
            return set_invalid(
                error,
                error_code_out,
                "plus_terminal_nodes touches element with non-positive sigma");
        }
        if (minus_term_set.count(node) > 0u) {
            return set_invalid(
                error, error_code_out, "minus and plus terminals share a node");
        }
        if (plus_term_set.insert(node).second) {
            plus_term_nodes.push_back(node);
        }
    }

    const size_t n_facets = static_cast<size_t>(problem.facet_count);
    std::vector<std::array<uint32_t, 3>> minus_facets(n_facets);
    std::vector<std::array<uint32_t, 3>> plus_facets(n_facets);
    std::vector<double> facet_areas(n_facets, 0.0);
    double total_area = 0.0;
    std::unordered_set<uint32_t> minus_facet_node_set;
    std::unordered_set<uint32_t> plus_facet_node_set;

    for (size_t f = 0u; f < n_facets; ++f) {
        for (size_t a = 0u; a < 3u; ++a) {
            const uint32_t mn = problem.minus_facet_nodes[3u * f + a];
            const uint32_t pn = problem.plus_facet_nodes[3u * f + a];
            if (mn >= n_nodes || pn >= n_nodes) {
                return set_invalid(
                    error, error_code_out, "tunnel facet node index out of range");
            }
            if (!active_dof[mn] || !active_dof[pn]) {
                return set_invalid(
                    error, error_code_out, "tunnel facet attaches to non-conducting element");
            }
            minus_facets[f][a] = mn;
            plus_facets[f][a] = pn;
            minus_facet_node_set.insert(mn);
            plus_facet_node_set.insert(pn);
        }
        for (size_t a = 0u; a < 3u; ++a) {
            for (size_t b = a + 1u; b < 3u; ++b) {
                if (minus_facets[f][a] == minus_facets[f][b] ||
                    plus_facets[f][a] == plus_facets[f][b]) {
                    return set_invalid(
                        error, error_code_out, "tunnel facet contains repeated local vertices");
                }
            }
        }
        const double am = triangle_area_from_xyz(mesh_state.nodes_xyz, minus_facets[f]);
        const double ap = triangle_area_from_xyz(mesh_state.nodes_xyz, plus_facets[f]);
        if (!std::isfinite(am) || am <= 0.0 || !std::isfinite(ap) || ap <= 0.0) {
            return set_invalid(error, error_code_out, "tunnel facet has non-positive area");
        }
        if (std::abs(am - ap) > 1.0e-6 * std::max(am, ap)) {
            return set_invalid(
                error, error_code_out, "paired tunnel facets have mismatched triangle areas");
        }
        facet_areas[f] = 0.5 * (am + ap);
        total_area += facet_areas[f];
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
        std::unique_ptr<mfem::Mesh> mfem_mesh;
        FemMarkerMaps marker_maps;
        if (!build_mfem_mesh(mesh_state, mfem_mesh, error, &marker_maps)) {
            if (error_code_out != nullptr) {
                *error_code_out = FULLMAG_FEM_ERR_INVALID;
            }
            return false;
        }
        mfem::H1_FECollection fec(1, 3);
        mfem::FiniteElementSpace fes(mfem_mesh.get(), &fec);
        if (!verify_mfem_local_node_ordering(mesh_state, fes, error)) {
            if (error_code_out != nullptr) {
                *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
            }
            return false;
        }

        ElementConductivityCoefficient sigma_coeff(problem.element_sigma_spm, n_elements);
        mfem::BilinearForm bulk_form(&fes);
        bulk_form.AddDomainIntegrator(new mfem::DiffusionIntegrator(sigma_coeff));
        bulk_form.Assemble();
        bulk_form.Finalize();
        const mfem::SparseMatrix &k_bulk = bulk_form.SpMat();

        std::vector<bool> is_essential(static_cast<size_t>(n_nodes), false);
        std::vector<int> essential_dofs;
        mfem::Vector phi_dir(static_cast<int>(n_nodes));
        phi_dir = 0.0;
        for (uint32_t d : minus_term_nodes) {
            is_essential[d] = true;
            phi_dir[static_cast<int>(d)] = problem.minus_terminal_potential_v;
        }
        for (uint32_t d : plus_term_nodes) {
            is_essential[d] = true;
            phi_dir[static_cast<int>(d)] = problem.plus_terminal_potential_v;
        }
        for (uint32_t d = 0u; d < n_nodes; ++d) {
            if (!active_dof[d]) {
                is_essential[d] = true;
                phi_dir[static_cast<int>(d)] = 0.0;
            }
            if (is_essential[d]) {
                essential_dofs.push_back(static_cast<int>(d));
            }
        }

        const Tri7Quadrature quad = make_tri7_quadrature();

        const auto solve_linear_system = [&](
                                             const mfem::SparseMatrix &r_mat,
                                             const mfem::Vector &rhs_full,
                                             mfem::Vector &delta_phi,
                                             uint32_t &iters_out,
                                             std::string &solver_name_out) -> bool {
            std::unique_ptr<mfem::SparseMatrix> sys(mfem::Add(k_bulk, r_mat));
            mfem::Vector sys_rhs(rhs_full);
            for (int ess_d : essential_dofs) {
                sys->EliminateRowCol(ess_d, mfem::Operator::DIAG_ONE);
                sys_rhs[ess_d] = 0.0;
            }
            multiphysics::SparseSolveConfig cfg;
            cfg.kind = multiphysics::SparseMatrixKind::Spd;
            cfg.execution_target = multiphysics::SparseExecutionTarget::Cpu;
            cfg.cpu_backend = multiphysics::SparseCpuBackendPolicy::Hypre;
            cfg.relative_tolerance = problem.linear_rel_tol;
            cfg.absolute_tolerance = 0.0;
            cfg.maximum_iterations = static_cast<int>(problem.linear_max_iters);
            cfg.gmres_kdim = 100;
            cfg.by_nodes_component_count = 1;
            cfg.max_refinement_sweeps = 2;

            multiphysics::SparseLinearSolver solver(*sys, cfg);
            const multiphysics::SparseSolveStats stats = solver.solve(sys_rhs, delta_phi, 0.0);
            solver_name_out = stats.resolved_solver;
            iters_out = static_cast<uint32_t>(std::max(0, stats.iterations));
            if (!stats.converged) {
                error = "FEM MTJ tunnel Robin hypre PCG+BoomerAMG linear solve did not converge";
                if (error_code_out != nullptr) {
                    *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
                }
                return false;
            }
            // One cheap defect-correction reuse of the assembled Hypre hierarchy drives
            // Euclidean residual near machine epsilon even across high bulk/barrier contrast.
            mfem::Vector lin_residual(sys_rhs.Size());
            sys->Mult(delta_phi, lin_residual);
            lin_residual.Neg();
            lin_residual += sys_rhs;
            const double rhs_l2 = sys_rhs.Norml2();
            const double res_l2 = lin_residual.Norml2();
            if (rhs_l2 > 0.0 && res_l2 > 1.0e-15 * rhs_l2) {
                mfem::Vector corr(sys_rhs.Size());
                const multiphysics::SparseSolveStats refine_stats =
                    solver.solve(lin_residual, corr, 0.0);
                if (refine_stats.converged) {
                    delta_phi += corr;
                    iters_out += static_cast<uint32_t>(std::max(0, refine_stats.iterations));
                }
            }
            for (int ess_d : essential_dofs) {
                delta_phi[ess_d] = 0.0;
            }
            return true;
        };

        const int vsize = static_cast<int>(n_nodes);
        mfem::Vector phi(phi_dir);
        mfem::Vector k_phi(vsize);
        mfem::Vector r_vec(vsize);
        mfem::Vector res_total(vsize);
        mfem::Vector delta_phi(vsize);

        // Compute scale reference norm from uncoupled essential boundary load on free DOFs.
        mfem::SparseMatrix r_picard(vsize, vsize);
        RobinIntegrals robin_tmp{};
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
            nullptr,
            true,
            nullptr,
            &r_picard,
            robin_tmp);

        k_bulk.Mult(phi, k_phi);
        r_picard.Mult(phi, r_vec);
        res_total = k_phi;
        res_total += r_vec;
        const double ref_scale = std::max(1.0e-30, free_dof_l2_norm(res_total, is_essential));

        // Step 0: exact linear Picard initialization with g(theta, 0).
        res_total.Neg();
        uint32_t lin_iters = 0u;
        if (!solve_linear_system(r_picard, res_total, delta_phi, lin_iters, out.resolved_solver)) {
            return false;
        }
        out.linear_iterations_total += lin_iters;
        phi += delta_phi;
        for (uint32_t d : minus_term_nodes) {
            phi[static_cast<int>(d)] = problem.minus_terminal_potential_v;
        }
        for (uint32_t d : plus_term_nodes) {
            phi[static_cast<int>(d)] = problem.plus_terminal_potential_v;
        }
        for (uint32_t d = 0u; d < n_nodes; ++d) {
            if (!active_dof[d]) {
                phi[static_cast<int>(d)] = 0.0;
            }
        }

        // Nonlinear damped Newton-Raphson iterations using exact G_diff Jacobian.
        double cur_free_res = std::numeric_limits<double>::infinity();
        bool newton_converged = false;
        for (uint32_t it = 0u; it <= problem.newton_max_iters; ++it) {
            mfem::SparseMatrix r_jac(vsize, vsize);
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
                &phi,
                it < problem.newton_max_iters,
                &r_vec,
                (it < problem.newton_max_iters) ? &r_jac : nullptr,
                robin_tmp);

            k_bulk.Mult(phi, k_phi);
            res_total = k_phi;
            res_total += r_vec;
            cur_free_res = free_dof_l2_norm(res_total, is_essential);

            const double cur_tol = std::min(
                problem.newton_rel_tol * ref_scale,
                std::max(1.0e-15 * ref_scale,
                         problem.newton_rel_tol * std::max(1.0e-30, std::abs(robin_tmp.current_a))));
            if (cur_free_res <= cur_tol) {
                out.newton_iterations = it;
                newton_converged = true;
                break;
            }
            if (it == problem.newton_max_iters) {
                out.newton_iterations = it;
                break;
            }

            mfem::Vector neg_res(res_total);
            neg_res.Neg();
            if (!solve_linear_system(r_jac, neg_res, delta_phi, lin_iters, out.resolved_solver)) {
                return false;
            }
            out.linear_iterations_total += lin_iters;

            double step_norm = 0.0;
            for (int i = 0; i < vsize; ++i) {
                step_norm += delta_phi[i] * delta_phi[i];
            }
            step_norm = std::sqrt(step_norm);
            if (step_norm == 0.0) {
                out.newton_iterations = it + 1u;
                newton_converged = true;
                break;
            }

            // Backtracking line search on free-DOF residual norm.
            double alpha = 1.0;
            bool accepted = false;
            mfem::Vector phi_cand(vsize);
            mfem::Vector r_cand(vsize);
            mfem::Vector res_cand(vsize);
            RobinIntegrals cand_integrals{};
            for (int ls = 0; ls < 12; ++ls) {
                phi_cand = phi;
                phi_cand.Add(alpha, delta_phi);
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
                    &phi_cand,
                    false,
                    &r_cand,
                    nullptr,
                    cand_integrals);
                k_bulk.Mult(phi_cand, k_phi);
                res_cand = k_phi;
                res_cand += r_cand;
                const double cand_norm = free_dof_l2_norm(res_cand, is_essential);
                if (cand_norm < cur_free_res ||
                    cand_norm <= problem.newton_rel_tol * ref_scale) {
                    phi = phi_cand;
                    accepted = true;
                    break;
                }
                alpha *= 0.5;
            }
            if (!accepted) {
                phi.Add(alpha, delta_phi);
            }
        }

        // Final exact residual, barrier current, and terminal reaction current.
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
            &phi,
            false,
            &r_vec,
            nullptr,
            robin_tmp);
        k_bulk.Mult(phi, k_phi);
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
        const double applied_dv =
            problem.minus_terminal_potential_v - problem.plus_terminal_potential_v;
        out.resistance_ohm =
            (std::abs(out.current_a) > 1.0e-30) ? (applied_dv / out.current_a) : 0.0;
        out.converged =
            newton_converged || (out.final_residual_norm <= problem.newton_rel_tol * ref_scale);

        if (!out.converged) {
            error = "FEM MTJ tunnel Robin Newton solver failed to reach newton_rel_tol";
            if (error_code_out != nullptr) {
                *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
            }
            return false;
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
        error = ex.what();
        if (error_code_out != nullptr) {
            *error_code_out = FULLMAG_FEM_ERR_INTERNAL;
        }
        return false;
    }
}

} // namespace fullmag::fem::transport

#else

namespace fullmag::fem::transport {

bool solve_tunnel_barrier_robin_cpu(
    const fullmag_fem_tunnel_robin_problem_v1 &,
    const FemMeshRuntimeState &,
    TunnelBarrierRobinSolution &out,
    std::string &error,
    int *error_code_out)
{
    out = {};
    error = "FEM MTJ broken-H1 Robin solver requires FULLMAG_USE_MFEM_STACK=ON";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

} // namespace fullmag::fem::transport

#endif
