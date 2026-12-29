/*
 * Poisson demag boundary-operator source contract.
 *
 * This source owns Dirichlet/Robin boundary-conditioned operator construction,
 * Robin beta selection, periodic seam exclusion from Robin mass, and essential
 * true-DOF policy. It does not assemble RHS, solve Poisson, recover fields, compute energy, or manage cache.
 */

#include "cpu/mfem/interactions/demag_poisson_boundary.hpp"
#include "cpu/mfem/interactions/curved_poisson.hpp"

#include "context.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <memory>
#include <limits>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
namespace {

double robin_reference_radius_for_mesh(
    const Context &ctx,
    mfem::Mesh &mesh,
    int &periodic_axis_count)
{
    mfem::Vector bb_min;
    mfem::Vector bb_max;
    mesh.GetBoundingBox(bb_min, bb_max);
    const int dimension = mesh.Dimension();
    double max_extent = 0.0;
    for (int d = 0; d < dimension; ++d) {
        max_extent = std::max(max_extent, bb_max(d) - bb_min(d));
    }

    bool periodic_axis[3] = {false, false, false};
    if (!ctx.mesh.periodic_node_pairs.empty() &&
        ctx.mesh.nodes_xyz.size() >= static_cast<size_t>(ctx.mesh.n_nodes) * 3u) {
        const double axis_tolerance = std::max(1.0e-15, 1.0e-9 * max_extent);
        const size_t n_pairs = ctx.mesh.periodic_node_pairs.size() / 2u;
        for (size_t pair_index = 0; pair_index < n_pairs; ++pair_index) {
            const uint32_t node_a = ctx.mesh.periodic_node_pairs[2u * pair_index];
            const uint32_t node_b = ctx.mesh.periodic_node_pairs[2u * pair_index + 1u];
            if (node_a >= ctx.mesh.n_nodes || node_b >= ctx.mesh.n_nodes) {
                continue;
            }
            const size_t base_a = static_cast<size_t>(node_a) * 3u;
            const size_t base_b = static_cast<size_t>(node_b) * 3u;
            for (int axis = 0; axis < dimension && axis < 3; ++axis) {
                const double delta =
                    std::abs(ctx.mesh.nodes_xyz[base_b + static_cast<size_t>(axis)] -
                             ctx.mesh.nodes_xyz[base_a + static_cast<size_t>(axis)]);
                if (delta > axis_tolerance) {
                    periodic_axis[axis] = true;
                }
            }
        }
    }

    periodic_axis_count = 0;
    double open_axis_extent = 0.0;
    for (int axis = 0; axis < dimension && axis < 3; ++axis) {
        periodic_axis_count += periodic_axis[axis] ? 1 : 0;
        if (!periodic_axis[axis]) {
            open_axis_extent = std::max(open_axis_extent, bb_max(axis) - bb_min(axis));
        }
    }

    const double reference_extent = open_axis_extent > 0.0 ? open_axis_extent : max_extent;
    double R_star = reference_extent / 2.0;
    if (R_star <= 0.0) {
        R_star = 1.0;
    }
    return R_star;
}

// Pure-Neumann gauge pin for a 2D-periodic film: one open-boundary potential
// DOF whose periodic class is a singleton, so eliminating it removes exactly
// the constant null vector of the reduced operator.
int film_neumann_gauge_pin_tdof(
    const Context &ctx,
    mfem::FiniteElementSpace &potential_fes,
    const mfem::Array<int> &open_boundary_marker)
{
    mfem::Array<int> marker(open_boundary_marker);
    mfem::Array<int> open_tdofs;
    potential_fes.GetEssentialTrueDofs(marker, open_tdofs);
    const auto &dof_map = !ctx.poisson_demag.periodic_potential_reduced_dof.empty()
        ? ctx.poisson_demag.periodic_potential_reduced_dof
        : ctx.mesh.periodic_reduced_node;
    const uint64_t reduced_dof_count = !ctx.poisson_demag.periodic_potential_reduced_dof.empty()
        ? ctx.poisson_demag.periodic_potential_reduced_dof_count
        : ctx.mesh.periodic_reduced_node_count;
    const bool reduced_classes =
        reduced_dof_count > 0 &&
        dof_map.size() == static_cast<size_t>(potential_fes.GetTrueVSize());
    if (!reduced_classes) {
        return open_tdofs.Size() > 0 ? open_tdofs[0] : -1;
    }
    std::vector<uint32_t> class_size(static_cast<size_t>(reduced_dof_count), 0u);
    for (const uint32_t reduced : dof_map) {
        if (reduced >= class_size.size()) {
            return -1;
        }
        ++class_size[reduced];
    }
    for (int i = 0; i < open_tdofs.Size(); ++i) {
        const int tdof = open_tdofs[i];
        if (tdof >= 0 && static_cast<size_t>(tdof) < dof_map.size() &&
            class_size[dof_map[static_cast<size_t>(tdof)]] == 1u) {
            return tdof;
        }
    }
    return -1;
}

class LocalDipoleRobinBoundaryIntegrator final : public mfem::BilinearFormIntegrator {
public:
    LocalDipoleRobinBoundaryIntegrator(
        mfem::Mesh &mesh,
        std::array<double, 3> origin_xyz,
        double scale)
        : mesh_(mesh), origin_xyz_(origin_xyz), scale_(scale > 0.0 ? scale : 2.0) {}

    void AssembleElementMatrix(
        const mfem::FiniteElement &el,
        mfem::ElementTransformation &Trans,
        mfem::DenseMatrix &elmat) override
    {
        const int nd = el.GetDof();
        elmat.SetSize(nd, nd);
        elmat = 0.0;
        const int be = Trans.ElementNo;
        int adj_elem = -1;
        int adj_info = 0;
        mesh_.GetBdrElementAdjacentElement(be, adj_elem, adj_info);
        if (adj_elem < 0) {
            return;
        }
        mfem::Vector elem_center(3);
        mesh_.GetElementCenter(adj_elem, elem_center);
        mfem::Vector shape(nd);
        mfem::Vector x_pt(3);
        mfem::Vector normal(3);
        const bool curved = poisson_curved(mesh_);
        const bool flip = curved && poisson_flip_normal(mesh_, be, adj_elem);
        const auto &ir = curved ? curved_tri_rule<5>() : mfem::IntRules.Get(
            el.GetGeomType(), std::max(4, 2 * el.GetOrder() + 2));
        for (int p = 0; p < ir.GetNPoints(); ++p) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(p);
            Trans.SetIntPoint(&ip);
            el.CalcShape(ip, shape);
            Trans.Transform(ip, x_pt);
            mfem::CalcOrtho(Trans.Jacobian(), normal);
            const double n_norm = normal.Norml2();
            if (!(n_norm > 0.0) || !std::isfinite(n_norm)) {
                if (curved) throw std::runtime_error("Degenerate curved Robin face");
                continue;
            }
            double n_unit[3] = {normal[0] / n_norm, normal[1] / n_norm, normal[2] / n_norm};
            const double out_dot =
                (x_pt[0] - elem_center[0]) * n_unit[0] +
                (x_pt[1] - elem_center[1]) * n_unit[1] +
                (x_pt[2] - elem_center[2]) * n_unit[2];
            if (curved ? flip : out_dot < 0.0) {
                n_unit[0] = -n_unit[0];
                n_unit[1] = -n_unit[1];
                n_unit[2] = -n_unit[2];
            }
            const double rx = x_pt[0] - origin_xyz_[0];
            const double ry = x_pt[1] - origin_xyz_[1];
            const double rz = x_pt[2] - origin_xyz_[2];
            const double r2 = rx * rx + ry * ry + rz * rz;
            if (!(r2 > 0.0) || !std::isfinite(r2)) {
                continue;
            }
            const double r_dot_n = rx * n_unit[0] + ry * n_unit[1] + rz * n_unit[2];
            const double beta_local = scale_ * std::max(0.0, r_dot_n / r2);
            if (!(beta_local > 0.0) || !std::isfinite(beta_local)) {
                continue;
            }
            const double w = Trans.Weight() * ip.weight * beta_local;
            for (int i = 0; i < nd; ++i) {
                for (int j = 0; j < nd; ++j) {
                    elmat(i, j) += w * shape[i] * shape[j];
                }
            }
        }
    }

private:
    mfem::Mesh &mesh_;
    std::array<double, 3> origin_xyz_;
    double scale_;
};

std::array<double, 3> magnetic_volume_centroid_for_mesh(const Context &ctx, mfem::Mesh &mesh)
{
    if (poisson_curved(mesh)) {
        const auto &mask = ctx.mesh.magnetic_element_mask;
        return poisson_curved_centroid(mesh, mask.empty() ? nullptr : mask.data(), mask.size());
    }
    std::array<double, 3> origin = {0.0, 0.0, 0.0};
    double total_vol = 0.0;
    const size_t n_nodes = static_cast<size_t>(ctx.mesh.n_nodes);
    // On affine Tet4 the four Bernstein vertex weights are all V/10.
    // Their common factor relative to V/4 cancels in the centroid ratio.
    const size_t controls = ctx.mesh.magnetization_dof_count();
    const bool has_mask = ctx.mesh.magnetic_node_mask.size() == controls;
    const bool has_mass = ctx.integration_weights.mfem_lumped_mass.size() == controls;
    if (ctx.mesh.nodes_xyz.size() >= n_nodes * 3u) {
        for (size_t i = 0; i < n_nodes; ++i) {
            if (has_mask && ctx.mesh.magnetic_node_mask[i] == 0u) {
                continue;
            }
            const double vol = has_mass ? ctx.integration_weights.mfem_lumped_mass[i] : 1.0;
            if (!(vol > 0.0) || !std::isfinite(vol)) {
                continue;
            }
            origin[0] += vol * ctx.mesh.nodes_xyz[3u * i + 0u];
            origin[1] += vol * ctx.mesh.nodes_xyz[3u * i + 1u];
            origin[2] += vol * ctx.mesh.nodes_xyz[3u * i + 2u];
            total_vol += vol;
        }
    }
    if (total_vol > 0.0) {
        origin[0] /= total_vol;
        origin[1] /= total_vol;
        origin[2] /= total_vol;
    }
    return origin;
}

} // namespace

bool initialize_demag_poisson_boundary_operator(
    Context &ctx,
    mfem::Mesh &mesh,
    mfem::FiniteElementSpace &potential_fes,
    mfem::BilinearForm &poisson_bilinear,
    std::string &error)
{
    const auto canonical_selector = ctx.poisson_demag.boundary_marker;
    const int selected_attribute = canonical_selector > 0 &&
        static_cast<uint64_t>(canonical_selector) <= std::numeric_limits<uint32_t>::max()
        ? ctx.mfem_context.marker_maps.boundary.attribute(static_cast<uint32_t>(canonical_selector))
        : 0;
    if (ctx.demag.realization == 2 /* AIRBOX_ROBIN */) {
        const bool is_local_dipole = ctx.poisson_demag.robin_beta_mode == 4;
        double c = ctx.poisson_demag.robin_beta_factor;
        if (ctx.poisson_demag.robin_beta_mode == 1) {
            c = 1.0;
        } else if (ctx.poisson_demag.robin_beta_mode == 2) {
            c = 2.0;
        } else if (is_local_dipole) {
            c = (std::isfinite(c) && c > 0.0) ? c : 2.0;
        }

        int periodic_axis_count = 0;
        const double R_star =
            robin_reference_radius_for_mesh(ctx, mesh, periodic_axis_count);
        ctx.poisson_demag.robin_effective_beta = is_local_dipole ? 1.0 : (c / R_star);
        // Exactly two periodic axes (a film): the G=0 potential is constant
        // in the open air, so the exact truncation is homogeneous Neumann.
        // Robin would leak a uniform stray field (N_zz = (1+beta d)/(1+beta L)).
        const bool film_pure_neumann =
            mesh.Dimension() == 3 && periodic_axis_count == 2;
        if (film_pure_neumann) {
            ctx.poisson_demag.robin_effective_beta = 0.0;
        }

        if (selected_attribute == 0) {
            error = "Robin BC: poisson_boundary_marker=" +
                    std::to_string(ctx.poisson_demag.boundary_marker) +
                    " not found among canonical exterior/seam boundary markers. "
                    "Check air_box_config boundary markers.";
            return false;
        }

        auto bdr_mass = std::make_unique<mfem::BilinearForm>(&potential_fes);
        mfem::Array<int> bdr_marker(mesh.bdr_attributes.Max());
        bdr_marker = 0;
        bdr_marker[selected_attribute - 1] = 1;
        for (uint32_t pm : ctx.mesh.periodic_boundary_marker_set) {
            const int attribute = ctx.mfem_context.marker_maps.boundary.attribute(pm);
            if (attribute > 0) {
                bdr_marker[attribute - 1] = 0;
            }
        }
        if (is_local_dipole && !film_pure_neumann) {
            const std::array<double, 3> origin = magnetic_volume_centroid_for_mesh(ctx, mesh);
            bdr_mass->AddBoundaryIntegrator(
                new LocalDipoleRobinBoundaryIntegrator(mesh, origin, c), bdr_marker);
        } else {
            bdr_mass->AddBoundaryIntegrator(
                poisson_boundary_mass(mesh, new mfem::MassIntegrator()), bdr_marker);
        }
        bdr_mass->Assemble();
        bdr_mass->Finalize();

        auto A_robin = std::unique_ptr<mfem::SparseMatrix>(mfem::Add(
            1.0,
            poisson_bilinear.SpMat(),
            ctx.poisson_demag.robin_effective_beta,
            bdr_mass->SpMat()));
        ctx.poisson_demag.ess_tdof_list.clear();
        if (film_pure_neumann) {
            const int pin = film_neumann_gauge_pin_tdof(ctx, potential_fes, bdr_marker);
            if (pin < 0) {
                error = "2D-periodic film demag: no open-boundary P1 potential DOF "
                        "outside the periodic seams is available to fix the "
                        "pure-Neumann gauge";
                return false;
            }
            A_robin->EliminateRowCol(pin);
            ctx.poisson_demag.ess_tdof_list.assign(1, pin);
            std::fprintf(stderr,
                         "[fullmag-fem] static demag 2D-periodic film: pure Neumann "
                         "outer boundary (Robin beta=0), gauge pin potential DOF %d\n",
                         pin);
        }
        ctx.poisson_demag.robin_boundary_mass = bdr_mass.release();
        ctx.poisson_demag.poisson_bc_op = A_robin.release();
        return true;
    }

    ctx.poisson_demag.ess_tdof_list.clear();
    if (ctx.poisson_demag.boundary_marker > 0) {
        if (selected_attribute == 0) {
            error = "Dirichlet BC: poisson_boundary_marker=" +
                    std::to_string(ctx.poisson_demag.boundary_marker) +
                    " not found among canonical exterior/seam boundary markers. "
                    "Check air_box_config boundary markers.";
            return false;
        }
        mfem::Array<int> bdr_attr_is_ess(mesh.bdr_attributes.Max());
        bdr_attr_is_ess = 0;
        bdr_attr_is_ess[selected_attribute - 1] = 1;
        mfem::Array<int> ess_tdof;
        potential_fes.GetEssentialTrueDofs(bdr_attr_is_ess, ess_tdof);
        ctx.poisson_demag.ess_tdof_list.assign(
            ess_tdof.GetData(),
            ess_tdof.GetData() + ess_tdof.Size());
    }

    if (ctx.poisson_demag.ess_tdof_list.empty()) {
        error = "Dirichlet BC for Poisson — no boundary DOFs found for marker=" +
                std::to_string(ctx.poisson_demag.boundary_marker) +
                ". Check that the mesh has correctly marked outer boundary faces "
                "and that air_box_config.boundary_marker matches.";
        return false;
    }

    mfem::Array<int> ess_tdof(
        ctx.poisson_demag.ess_tdof_list.data(),
        static_cast<int>(ctx.poisson_demag.ess_tdof_list.size()));
    auto A_bc = std::make_unique<mfem::SparseMatrix>(poisson_bilinear.SpMat());
    for (int i = 0; i < ess_tdof.Size(); ++i) {
        A_bc->EliminateRowCol(ess_tdof[i]);
    }
    ctx.poisson_demag.poisson_bc_op = A_bc.release();
    return true;
}
#endif

} // namespace fullmag::fem
