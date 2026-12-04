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
};

} // namespace

struct TunnelBarrierRobinSession {
    uint32_t n_nodes = 0u;
    std::vector<double> element_sigma_spm;
    std::vector<bool> active_dof;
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
                if (active_dof[i]) {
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
        cfg.cpu_backend = multiphysics::SparseCpuBackendPolicy::Hypre;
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
                "FEM MTJ tunnel Robin hypre PCG+BoomerAMG linear solve did not converge");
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
        int *error_code_out = nullptr)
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

        try {
            phi_dir = 0.0;
            clamp_dirichlet(phi_dir, v_minus, v_plus);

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
            const double applied_dv = v_minus - v_plus;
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

    if (barrier.barrier_formulation != FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN) {
        return set_invalid(
            error,
            error_code_out,
            "FEM broken-H1 Robin transport supports barrier_formulation=broken_h1_robin (0) only");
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
    session->element_sigma_spm.resize(n_elements);
    session->active_dof.assign(static_cast<size_t>(n_nodes), false);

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
    int *error_code_out)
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

    const bool gpu_requested =
        ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
        ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE ||
        ctx.gpu_state.device.lifecycle.allocated;
    if (gpu_requested) {
        return set_error(
            error,
            error_code_out,
            FULLMAG_FEM_ERR_UNAVAILABLE,
            "FEM MTJ broken-H1 tunnel transport supports CPU FP64 execution only (strict GPU lane refused without CPU fallback)");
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
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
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
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_mtj_tunnel_barrier_desc_v1",
            error)) {
        return set_invalid(error, error_code_out, error);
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
    tt.session = session;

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

bool evaluate_tunnel_transport_stage(
    Context &ctx,
    const std::vector<double> &m_xyz,
    double evaluation_time_s,
    uint64_t stage_identity,
    std::string &error)
{
    (void)evaluation_time_s;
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

    bool skip_solve = false;
    if (tt.barrier.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD &&
        tt.has_valid_solution &&
        tt.refresh_ref_m.size() == tt.barrier_node_indices.size() * 3u) {
        double max_dm_sq = 0.0;
        const size_t n_bn = tt.barrier_node_indices.size();
        if (m_xyz.size() != static_cast<size_t>(tt.session->n_nodes) * 3u) {
            error = "tunnel transport stage m_xyz length mismatch";
            return false;
        }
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
        const double max_dm = std::sqrt(max_dm_sq);
        if (max_dm < tt.barrier.refresh_epsilon_m) {
            skip_solve = true;
            tt.cache_hit_count += 1u;
        }
    }

    if (!skip_solve) {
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
                tt.unit_potential_v = std::move(sol.potential_v);
                tt.unit_current_a = sol.current_a;
                tt.unit_terminal_current_a = sol.terminal_current_a;
                tt.unit_mean_delta_phi_v = sol.mean_delta_phi_v;
                tt.unit_max_abs_delta_phi_v = sol.max_abs_delta_phi_v;
                tt.unit_resistance_ohm = sol.resistance_ohm;
                tt.unit_flux_balance_rel_error = sol.flux_balance_rel_error;
                tt.unit_potential_valid = true;
                tt.last_linear_iterations = sol.linear_iterations_total;
                tt.resolved_solver = std::move(sol.resolved_solver);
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

    publish_vcma_voltage_view(ctx);

    if (tt.interface_stt_enabled) {
        if (!assemble_interface_stt_gilbert_source(
                ctx, tt.stt, m_xyz, tt.delta_phi_per_facet, error)) {
            return false;
        }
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
    int *error_code_out)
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
    int *error_code_out)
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

} // namespace fullmag::fem::transport

#endif
