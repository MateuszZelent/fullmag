/* Material-runtime adapter source contract: topology/material realization only. */

#include "core/fem_material_runtime.hpp"

#include "context.hpp"
#include "core/fem_mesh.hpp"
#include "fem_common.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <exception>
#include <utility>

namespace fullmag::fem {
namespace {

double tetrahedron_volume(const FemMeshRuntimeState &mesh, std::size_t element) {
    const auto coord = [&mesh](std::uint32_t node, std::size_t axis) {
        return mesh.nodes_xyz[static_cast<std::size_t>(node) * 3u + axis];
    };
    const std::size_t base = mesh.cell_offsets[element];
    const std::uint32_t n0 = mesh.cell_nodes[base + 0u];
    const std::uint32_t n1 = mesh.cell_nodes[base + 1u];
    const std::uint32_t n2 = mesh.cell_nodes[base + 2u];
    const std::uint32_t n3 = mesh.cell_nodes[base + 3u];
    const double ax = coord(n1, 0u) - coord(n0, 0u);
    const double ay = coord(n1, 1u) - coord(n0, 1u);
    const double az = coord(n1, 2u) - coord(n0, 2u);
    const double bx = coord(n2, 0u) - coord(n0, 0u);
    const double by = coord(n2, 1u) - coord(n0, 1u);
    const double bz = coord(n2, 2u) - coord(n0, 2u);
    const double cx = coord(n3, 0u) - coord(n0, 0u);
    const double cy = coord(n3, 1u) - coord(n0, 1u);
    const double cz = coord(n3, 2u) - coord(n0, 2u);
    return std::abs(ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) +
                    az * (bx * cy - by * cx)) / 6.0;
}

MaterialCoefficientValues material_values(
    const std::vector<double> &nodal,
    const std::vector<double> &element,
    double scalar)
{
    if (!element.empty()) {
        return {MaterialCoefficientLocation::element_dg0, element};
    }
    if (!nodal.empty()) {
        return {MaterialCoefficientLocation::nodal_p1, nodal};
    }
    return {MaterialCoefficientLocation::uniform, {scalar}};
}

} // namespace

FemMaterialRuntimeAdapter::FemMaterialRuntimeAdapter(P1TetrahedralMaterialRealization realization)
    : realization_(std::move(realization)) {}

const P1TetrahedralMaterialRealization &FemMaterialRuntimeAdapter::realization() const noexcept {
    return realization_;
}

bool FemMaterialRuntimeAdapter::has_elementwise_ms() const noexcept {
    return realization_.ms_location() == MaterialCoefficientLocation::element_dg0;
}

double FemMaterialRuntimeAdapter::ms_weighted_aos3_mass_bilinear(
    const std::vector<double> &left_aos3_nodal_values,
    const std::vector<double> &right_aos3_nodal_values) const
{
    return realization_.ms_weighted_aos3_mass_bilinear(
        left_aos3_nodal_values, right_aos3_nodal_values);
}

Aos3MassBilinearTermwiseResult
FemMaterialRuntimeAdapter::ms_weighted_aos3_mass_bilinear_termwise(
    const std::vector<double> &left_aos3_nodal_values,
    const std::vector<double> &right_aos3_nodal_values) const
{
    return realization_.ms_weighted_aos3_mass_bilinear_termwise(
        left_aos3_nodal_values, right_aos3_nodal_values);
}

MsWeightedAos3AverageReduction
FemMaterialRuntimeAdapter::ms_weighted_aos3_average_reduction(
    const std::vector<double> &aos3_nodal_values) const
{
    return realization_.ms_weighted_aos3_average_reduction(aos3_nodal_values);
}

MsWeightedAos3AverageReduction
FemMaterialRuntimeAdapter::ms_weighted_aos3_average_reduction_for_node_set(
    const std::vector<double> &aos3_nodal_values,
    const std::vector<std::uint8_t> &node_member_mask) const
{
    return realization_.ms_weighted_aos3_average_reduction_for_node_set(
        aos3_nodal_values, node_member_mask);
}

MsWeightedAos3AverageReduction
FemMaterialRuntimeAdapter::ms_weighted_aos3_average_reduction_for_element_set(
    const std::vector<double> &aos3_nodal_values,
    std::vector<std::size_t> element_ordinals) const
{
    return realization_.ms_weighted_aos3_average_reduction_for_element_set(
        aos3_nodal_values, std::move(element_ordinals));
}

std::vector<double> FemMaterialRuntimeAdapter::ms_weighted_nodal_mass() const {
    return realization_.ms_weighted_nodal_mass();
}

namespace {

bool build_mixed_realization_from_context(
    const Context &ctx,
    std::vector<MixedP1ElementMaterialTopology> &topology,
    std::vector<std::size_t> &active,
    std::string &error,
    std::vector<std::array<double, 20>> *determinants = nullptr)
{
    if (ctx.mesh.cell_types.size() != static_cast<std::size_t>(ctx.mesh.n_elements) ||
        ctx.mesh.cell_offsets.size() != static_cast<std::size_t>(ctx.mesh.n_elements) + 1u ||
        ctx.mesh.cell_offsets.empty() || ctx.mesh.cell_offsets.front() != 0u ||
        ctx.mesh.cell_offsets.back() != ctx.mesh.cell_nodes.size() ||
        ctx.mesh.nodes_xyz.size() != static_cast<std::size_t>(ctx.mesh.n_nodes) * 3u ||
        ctx.mesh.magnetic_element_mask.size() != static_cast<std::size_t>(ctx.mesh.n_elements)) {
        error = "FEM material runtime requires imported ordered mesh topology and magnetic-element mask";
        return false;
    }

    topology.clear();
    active.clear();
    topology.reserve(ctx.mesh.n_elements);
    active.reserve(ctx.mesh.n_elements);
    for (std::size_t element = 0; element < ctx.mesh.n_elements; ++element) {
        const std::size_t base = ctx.mesh.cell_offsets[element];
        const std::size_t arity = ctx.mesh.cell_offsets[element + 1u] - base;
        const bool is_magnetic = ctx.mesh.magnetic_element_mask[element] != 0u;
        const std::uint32_t cell_type = ctx.mesh.cell_types[element];
        MixedElementKind kind = MixedElementKind::inactive_nonmagnetic;
        if (cell_type == FULLMAG_FEM_CELL_TET4) {
            if (arity != 4u) {
                error = "FEM material runtime received tet4 cell with non-4 arity";
                return false;
            }
            kind = MixedElementKind::tet4;
        } else if (cell_type == FULLMAG_FEM_CELL_PRISM6) {
            if (arity != 6u) {
                error = "FEM material runtime received prism6 cell with non-6 arity";
                return false;
            }
            kind = MixedElementKind::prism6;
        } else if (is_magnetic) {
            error = "FEM active magnetic elements must be tet4 or prism6";
            return false;
        }

        std::array<std::uint64_t, 8> node_ids{};
        if (arity == 0u || arity > 8u) {
            error = "FEM material runtime encountered unsupported cell arity";
            return false;
        }
        for (std::size_t a = 0; a < arity; ++a) {
            node_ids[a] = ctx.mesh.cell_nodes[base + a];
        }
        MixedP1ElementMaterialTopology entry{};
        if (!ctx.mesh.geometry_edges.empty()) {
            std::array<double, 16> mass;
            auto *det = is_magnetic && determinants ? &determinants->emplace_back() : nullptr;
            if (!quadratic_tet_p1_mass(ctx.mesh, element, mass, error, det)) {
                error = "Curved P1 mass at element " + std::to_string(element) + ": " + error;
                return false;
            }
            entry.kind = MixedElementKind::tet4;
            entry.node_ids = node_ids;
            entry.arity = 4;
            entry.mapped_mass = true;
            std::copy(mass.begin(), mass.end(), entry.mass_matrix_m3.begin());
            for (std::size_t i = 0; i < 4; ++i) {
                for (std::size_t j = 0; j < 4; ++j) entry.nodal_volumes_m3[i] += mass[4*i+j];
                entry.volume_m3 += entry.nodal_volumes_m3[i];
            }
        } else if (!build_mixed_p1_element_topology(
                kind,
                node_ids.data(),
                arity,
                ctx.mesh.nodes_xyz.data(),
                ctx.mesh.n_nodes,
                entry)) {
            error = "FEM element topology/quadrature build failed at element " +
                    std::to_string(element);
            return false;
        }
        topology.push_back(entry);
        if (is_magnetic) {
            active.push_back(element);
        }
    }
    if (active.empty()) {
        error = "FEM material runtime requires at least one magnetic element";
        return false;
    }
    return true;
}

} // namespace

bool compute_ms_weighted_nodal_mass(
    const Context &ctx,
    std::vector<double> &out_weights,
    std::string &error)
{
    if (ctx.base_plan.fe_order == 2u && !ctx.mesh.geometry_edges.empty() && ctx.material_fields.runtime.has_value()) {
        error = "P2 cannot use the P1 DG0 mass adapter";
        return false;
    }
    if (ctx.material_fields.runtime.has_value()) {
        out_weights = ctx.material_fields.runtime->ms_weighted_nodal_mass();
        return true;
    }
    const size_t dof_count = ctx.mesh.magnetization_dof_count();
    if (!ctx.integration_weights.mfem_lumped_mass.empty() &&
        ctx.integration_weights.mfem_lumped_mass.size() == dof_count &&
        ctx.material_fields.Ms_element_field.empty()) {
        out_weights.assign(dof_count, 0.0);
        for (std::size_t i = 0; i < dof_count; ++i) {
            if (!ctx.mesh.magnetic_node_mask.empty() &&
                ctx.mesh.magnetic_node_mask[i] == 0u) {
                continue;
            }
            const double ms = scalar_field_value(
                ctx.material_fields.Ms_field,
                i,
                ctx.material_fields.material.saturation_magnetisation);
            out_weights[i] = ms * ctx.integration_weights.mfem_lumped_mass[i];
        }
        return true;
    }
    if (ctx.base_plan.fe_order == 2u) {
        error = "P2 magnetic mass requires assembled Bernstein integration weights";
        return false;
    }

    try {
        std::vector<MixedP1ElementMaterialTopology> topology;
        std::vector<std::size_t> active;
        if (!build_mixed_realization_from_context(ctx, topology, active, error)) {
            return false;
        }
        P1TetrahedralMaterialRealization realization(
            ctx.mesh.n_nodes,
            std::move(topology),
            std::move(active),
            material_values(
                ctx.material_fields.Ms_field,
                ctx.material_fields.Ms_element_field,
                ctx.material_fields.material.saturation_magnetisation),
            material_values(
                ctx.material_fields.A_field,
                ctx.material_fields.A_element_field,
                ctx.material_fields.material.exchange_stiffness));
        out_weights = realization.ms_weighted_nodal_mass();
        return true;
    } catch (const std::exception &ex) {
        error = std::string("compute_ms_weighted_nodal_mass failed: ") + ex.what();
        return false;
    }
}

bool initialize_material_runtime(Context &ctx, std::string &error) {
    if (ctx.material_fields.runtime.has_value()) {
        return true;
    }
    if (ctx.mesh.cell_types.size() != static_cast<std::size_t>(ctx.mesh.n_elements) ||
        ctx.mesh.cell_offsets.size() != static_cast<std::size_t>(ctx.mesh.n_elements) + 1u ||
        ctx.mesh.cell_offsets.empty() || ctx.mesh.cell_offsets.front() != 0u ||
        ctx.mesh.cell_offsets.back() != ctx.mesh.cell_nodes.size() ||
        ctx.mesh.nodes_xyz.size() != static_cast<std::size_t>(ctx.mesh.n_nodes) * 3u ||
        ctx.mesh.magnetic_element_mask.size() != static_cast<std::size_t>(ctx.mesh.n_elements)) {
        error = "FEM material runtime requires imported ordered mesh topology and magnetic-element mask";
        return false;
    }

    const bool has_element_dg0 =
        !ctx.material_fields.Ms_element_field.empty() ||
        !ctx.material_fields.A_element_field.empty();
    if (!has_element_dg0) {
        // Uniform and nodal-P1 coefficients are realized directly as MFEM
        // GridFunctionCoefficient objects.  The exact quadrature adapter is
        // reserved for sharp element-DG0 coefficients.
        return true;
    }
    if (!ctx.mesh.geometry_edges.empty() && ctx.base_plan.fe_order == 2u) {
        error = "Curved element-DG0 material projection currently requires P1";
        return false;
    }
    const bool all_tet4 = std::all_of(
        ctx.mesh.cell_types.begin(),
        ctx.mesh.cell_types.end(),
        [](std::uint32_t type) { return type == FULLMAG_FEM_CELL_TET4; });
    bool tetrahedral_csr = all_tet4;
    for (std::size_t element = 0; tetrahedral_csr && element < ctx.mesh.n_elements; ++element) {
        tetrahedral_csr =
            ctx.mesh.cell_offsets[element + 1u] - ctx.mesh.cell_offsets[element] == 4u;
    }

    try {
        if (tetrahedral_csr && ctx.mesh.geometry_edges.empty()) {
            std::vector<P1TetrahedronMaterialTopology> topology;
            std::vector<std::size_t> active;
            topology.reserve(ctx.mesh.n_elements);
            active.reserve(ctx.mesh.n_elements);
            for (std::size_t element = 0; element < ctx.mesh.n_elements; ++element) {
                const std::size_t base = ctx.mesh.cell_offsets[element];
                topology.push_back({{
                    ctx.mesh.cell_nodes[base + 0u], ctx.mesh.cell_nodes[base + 1u],
                    ctx.mesh.cell_nodes[base + 2u], ctx.mesh.cell_nodes[base + 3u]},
                    tetrahedron_volume(ctx.mesh, element)});
                if (ctx.mesh.magnetic_element_mask[element] != 0u) {
                    active.push_back(element);
                }
            }
            FemMaterialRuntimeAdapter adapter(P1TetrahedralMaterialRealization(
                ctx.mesh.n_nodes,
                std::move(topology),
                std::move(active),
                material_values(
                    ctx.material_fields.Ms_field,
                    ctx.material_fields.Ms_element_field,
                    ctx.material_fields.material.saturation_magnetisation),
                material_values(
                    ctx.material_fields.A_field,
                    ctx.material_fields.A_element_field,
                    ctx.material_fields.material.exchange_stiffness)));
            ctx.material_fields.runtime.emplace(std::move(adapter));
            return true;
        }

        // Mapped Tet4 and mixed DG0 require full moments, not equal vertex shares.
        std::vector<MixedP1ElementMaterialTopology> topology;
        std::vector<std::size_t> active;
        std::vector<std::array<double, 20>> determinants;
        const bool local = !ctx.mesh.geometry_edges.empty() &&
            !ctx.material_fields.Ms_element_field.empty() &&
            (ctx.anisotropy.uniaxial_enabled || ctx.anisotropy.cubic_enabled);
        if (local) {
            determinants.reserve(std::count_if(ctx.mesh.magnetic_element_mask.begin(),
                ctx.mesh.magnetic_element_mask.end(), [](auto flag) { return flag != 0; }));
        }
        if (!build_mixed_realization_from_context(
                ctx, topology, active, error, local ? &determinants : nullptr)) {
            return false;
        }
        FemMaterialRuntimeAdapter adapter(P1TetrahedralMaterialRealization(
            ctx.mesh.n_nodes,
            std::move(topology),
            std::move(active),
            material_values(
                ctx.material_fields.Ms_field,
                ctx.material_fields.Ms_element_field,
                ctx.material_fields.material.saturation_magnetisation),
            material_values(
                ctx.material_fields.A_field,
                ctx.material_fields.A_element_field,
                ctx.material_fields.material.exchange_stiffness),
            std::move(determinants)));
        ctx.material_fields.runtime.emplace(std::move(adapter));
        return true;
    } catch (const std::exception &exception) {
        error = std::string("FEM material runtime construction failed: ") + exception.what();
        return false;
    }
}

} // namespace fullmag::fem
