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
#include <stdexcept>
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

// Quadratic Bernstein basis functions are exactly the diagonal products
// lambda_i^2 and the doubled off-diagonal products 2 lambda_i lambda_j.
// Reuse the mapped P1 product integrals (including the cubic determinant).
template<class Visit>
void visit_bernstein_moments(const MixedP1ElementMaterialTopology &cell,
                             const std::array<std::uint32_t, 6> &edges,
                             double ms, Visit visit)
{
    std::size_t edge = 0;
    for (std::size_t i = 0; i < 4; ++i) {
        visit(cell.node_ids[i], ms * cell.mass_matrix_m3[4*i+i]);
        for (std::size_t j = i+1; j < 4; ++j) {
            visit(edges[edge++], ms * (2.*cell.mass_matrix_m3[4*i+j]));
        }
    }
}

} // namespace

FemMaterialRuntimeAdapter::FemMaterialRuntimeAdapter(
    P1TetrahedralMaterialRealization realization, bool bernstein_p2)
    : bernstein_p2_(bernstein_p2), realization_(std::move(realization)) {}

bool FemMaterialRuntimeAdapter::has_moment_layout(
    std::size_t controls, bool bernstein_p2) const noexcept
{
    return controls > 0 && bernstein_p2_ == bernstein_p2 &&
        controls == (bernstein_p2 ? bernstein_moments_.size() : realization_.node_count());
}

bool FemMaterialRuntimeAdapter::bind_bernstein_moments(
    const FemMeshRuntimeState &mesh, const std::vector<std::uint32_t> &edge_dofs,
    std::string &error)
{
    const auto n = mesh.magnetization_dof_count();
    if (!bernstein_p2_ || !realization_.has_mixed_topology() ||
        realization_.node_count() != mesh.n_nodes || realization_.element_count() != mesh.n_elements ||
        realization_.ms_location() == MaterialCoefficientLocation::nodal_p1 ||
        n <= mesh.n_nodes || edge_dofs.size() != n - mesh.n_nodes ||
        mesh.geometry_edges.size() != 2*edge_dofs.size() ||
        mesh.magnetic_node_mask.size() != n || mesh.magnetic_element_mask.size() != mesh.n_elements) {
        error = "Expected full mapped P2 control layout for cellwise materials";
        return false;
    }
    std::vector<std::uint8_t> seen(edge_dofs.size(), 0);
    for (auto id : edge_dofs) {
        if (id < mesh.n_nodes || id >= n || seen[id-mesh.n_nodes]) {
            error = "Missing or aliased Bernstein material edge coefficient";
            return false;
        }
        seen[id-mesh.n_nodes] = 1;
    }
    const auto &active = realization_.active_element_ordinals();
    if (active.size() != static_cast<std::size_t>(std::count_if(
            mesh.magnetic_element_mask.begin(), mesh.magnetic_element_mask.end(),
            [](auto flag) { return flag != 0; }))) {
        error = "Bernstein material scope does not match the magnetic mesh";
        return false;
    }
    std::vector<std::array<std::uint32_t, 6>> edges(active.size());
    std::vector<double> weights(n, 0.);
    for (std::size_t k = 0; k < active.size(); ++k) {
        const auto e = active[k];
        const auto &cell = realization_.mixed_element_topology(e);
        if (!mesh.magnetic_element_mask[e] || !cell.mapped_mass || cell.arity != 4 ||
            cell.kind != MixedElementKind::tet4) {
            error = "Bernstein material moments require an active mapped tetrahedron";
            return false;
        }
        std::size_t next = 0;
        for (std::size_t i = 0; i < 4; ++i) {
            for (std::size_t j = i+1; j < 4; ++j) {
                const auto row = geometry_edge_index(mesh, cell.node_ids[i], cell.node_ids[j]);
                if (row >= edge_dofs.size()) {
                    error = "Missing geometry edge for a Bernstein material moment";
                    return false;
                }
                edges[k][next++] = edge_dofs[row];
            }
        }
        const double ms = has_elementwise_ms()
            ? realization_.ms_a_per_m(e) : realization_.ms_values().front();
        visit_bernstein_moments(cell, edges[k], ms,
            [&](std::size_t i, double value) { weights[i] += value; });
    }
    for (std::size_t i = 0; i < weights.size(); ++i) {
        if (!std::isfinite(weights[i]) ||
            (mesh.magnetic_node_mask[i] ? weights[i] <= 0. : weights[i] != 0.)) {
            error = "Invalid Bernstein magnetic moment at control " + std::to_string(i);
            return false;
        }
    }
    active_edges_.swap(edges);
    bernstein_moments_.swap(weights);
    return true;
}

MsWeightedAos3AverageReduction FemMaterialRuntimeAdapter::bernstein_average(
    const std::vector<double> &values, const std::vector<std::uint8_t> *vertices,
    const std::vector<std::size_t> *elements) const
{
    if (!has_elementwise_ms() || bernstein_moments_.empty() ||
        values.size() != 3*bernstein_moments_.size() ||
        (vertices && vertices->size() != bernstein_moments_.size())) {
        throw std::invalid_argument("P2 material average requires bound V+E controls and DG0 Ms");
    }
    MsWeightedAos3AverageReduction out{};
    const auto add = [&](std::size_t i, double weight) {
        out.denominator += weight;
        for (std::size_t d = 0; d < 3; ++d) {
            const double v = values[3*i+d];
            if (!std::isfinite(v)) throw std::invalid_argument("Nonfinite P2 control in material average");
            out.weighted_component_integrals[d] += weight*v;
        }
    };
    if (!vertices && !elements) {
        for (std::size_t i = 0; i < bernstein_moments_.size(); ++i) {
            if (bernstein_moments_[i] > 0.) add(i, bernstein_moments_[i]);
        }
        return out;
    }
    const auto &active = realization_.active_element_ordinals();
    for (std::size_t k = 0; k < active.size(); ++k) {
        const auto e = active[k];
        if (elements && !std::binary_search(elements->begin(), elements->end(), e)) continue;
        const auto &cell = realization_.mixed_element_topology(e);
        // The established node-set API uses the four topology vertices.
        // Include all six edge contributions of each selected cell.
        if (vertices && !std::all_of(cell.node_ids.begin(), cell.node_ids.begin()+4,
                [&](auto id) { return (*vertices)[id] != 0; })) continue;
        visit_bernstein_moments(cell, active_edges_[k], realization_.ms_a_per_m(e), add);
    }
    return out;
}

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
    if (bernstein_p2_) {
        throw std::logic_error("P2 cellwise materials require lumped energy projection");
    }
    return realization_.ms_weighted_aos3_mass_bilinear(
        left_aos3_nodal_values, right_aos3_nodal_values);
}

Aos3MassBilinearTermwiseResult
FemMaterialRuntimeAdapter::ms_weighted_aos3_mass_bilinear_termwise(
    const std::vector<double> &left_aos3_nodal_values,
    const std::vector<double> &right_aos3_nodal_values) const
{
    if (bernstein_p2_) {
        throw std::logic_error("P2 cellwise materials require lumped energy projection");
    }
    return realization_.ms_weighted_aos3_mass_bilinear_termwise(
        left_aos3_nodal_values, right_aos3_nodal_values);
}

MsWeightedAos3AverageReduction
FemMaterialRuntimeAdapter::ms_weighted_aos3_average_reduction(
    const std::vector<double> &aos3_nodal_values) const
{
    if (bernstein_p2_) return bernstein_average(aos3_nodal_values, nullptr, nullptr);
    return realization_.ms_weighted_aos3_average_reduction(aos3_nodal_values);
}

MsWeightedAos3AverageReduction
FemMaterialRuntimeAdapter::ms_weighted_aos3_average_reduction_for_node_set(
    const std::vector<double> &aos3_nodal_values,
    const std::vector<std::uint8_t> &node_member_mask) const
{
    if (bernstein_p2_) return bernstein_average(aos3_nodal_values, &node_member_mask, nullptr);
    return realization_.ms_weighted_aos3_average_reduction_for_node_set(
        aos3_nodal_values, node_member_mask);
}

MsWeightedAos3AverageReduction
FemMaterialRuntimeAdapter::ms_weighted_aos3_average_reduction_for_element_set(
    const std::vector<double> &aos3_nodal_values,
    std::vector<std::size_t> element_ordinals) const
{
    if (bernstein_p2_) {
        std::sort(element_ordinals.begin(), element_ordinals.end());
        if (!element_ordinals.empty() && element_ordinals.back() >= realization_.element_count()) {
            throw std::invalid_argument("Element outside the P2 material mesh");
        }
        return bernstein_average(aos3_nodal_values, nullptr, &element_ordinals);
    }
    return realization_.ms_weighted_aos3_average_reduction_for_element_set(
        aos3_nodal_values, std::move(element_ordinals));
}

std::vector<double> FemMaterialRuntimeAdapter::ms_weighted_nodal_mass() const {
    if (bernstein_p2_) {
        if (bernstein_moments_.empty()) throw std::logic_error("P2 material controls are not bound");
        return bernstein_moments_;
    }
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
    const size_t dof_count = ctx.mesh.magnetization_dof_count();
    if (ctx.material_fields.runtime.has_value()) {
        if (!ctx.material_fields.runtime->has_moment_layout(dof_count, ctx.base_plan.fe_order == 2u)) {
            error = "Material moments have not been bound to the magnetic control layout";
            return false;
        }
        out_weights = ctx.material_fields.runtime->ms_weighted_nodal_mass();
        return true;
    }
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

bool mapped_dg0_magnetic_measures(
    const Context &ctx, std::vector<double> &moments, std::string &error)
{
    const auto &mesh = ctx.mesh;
    const auto &material = ctx.material_fields;
    const auto &ms = material.Ms_element_field;
    const auto &a = material.A_element_field;
    const auto &volume = ctx.integration_weights.mfem_lumped_mass;
    const auto n = mesh.magnetization_dof_count();
    if (mesh.geometry_edges.empty() || !mesh.n_elements || !n ||
        ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE ||
        (ctx.base_plan.fe_order != 1u && ctx.base_plan.fe_order != 2u) ||
        !ctx.zeeman.has_external_field ||
        (ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET &&
         ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_ROBIN) ||
        ctx.mfem_device.device_info_cache.is_gpu_enabled ||
        ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE ||
        !ctx.exchange.enabled || !ctx.demag.enabled || ctx.exchange.mfem.use_consistent_mass ||
        ctx.demag.field_refresh.has_demag_interval_s || material.allow_zero_ms ||
        !material.Ms_field.empty() || !material.A_field.empty() ||
        mesh.magnetic_element_mask.size() != mesh.n_elements ||
        mesh.cell_markers.size() != mesh.n_elements ||
        mesh.magnetic_node_mask.size() != n || volume.size() != n) {
        error = "Mapped FEM handoff requires CPU FP64, lumped controls, exchange, uniform field and shared Poisson";
        return false;
    }
    const bool cellwise = material.runtime.has_value() || !ms.empty() || !a.empty();
    if (cellwise) {
        if (!material.runtime || !material.runtime->has_elementwise_ms() ||
            ms.size() != mesh.n_elements || a.size() != mesh.n_elements ||
            ms != material.runtime->realization().ms_values() ||
            a != material.runtime->realization().a_values()) {
            error = "Mapped DG0 requires matching cell coefficients and the CPU lumped magnetic layout";
            return false;
        }
    } else {
        const auto &uniform = material.material;
        if (!std::isfinite(uniform.saturation_magnetisation) ||
            !(uniform.saturation_magnetisation > 0.) ||
            !std::isfinite(uniform.exchange_stiffness) || !(uniform.exchange_stiffness > 0.)) {
            error = "Mapped uniform material requires finite positive Ms and A";
            return false;
        }
    }
    std::uint32_t body = 0u;
    bool air = false;
    for (std::size_t e = 0; e < mesh.n_elements; ++e) {
        const auto marker = mesh.cell_markers[e];
        const bool active = mesh.magnetic_element_mask[e] != 0u;
        if (active != (marker != 0u) || (!cellwise && active && body && marker != body)) {
            error = "Mapped FEM handoff requires matching cell masks and explicit DG0 for multiple markers";
            return false;
        }
        if (active) body = marker;
        else air = true;
        if (cellwise && (!std::isfinite(ms[e]) || !std::isfinite(a[e]) ||
            (active ? (ms[e] <= 0. || a[e] <= 0.) : (ms[e] != 0. || a[e] != 0.)))) {
            error = "Mapped DG0 requires positive Ms and A on each magnetic cell and zero on air";
            return false;
        }
    }
    if (!air || !body) {
        error = "Mapped FEM handoff requires both air and magnetic cells";
        return false;
    }
    // Use the assembled Bernstein control volumes for uniform Ms. The
    // elementwise adapter retains both one-sided contributions at interfaces.
    if (!compute_ms_weighted_nodal_mass(ctx, moments, error)) return false;
    if (moments.size() != n) {
        error = "Mapped FEM control count differs from the magnetic measure";
        return false;
    }
    for (std::size_t i = 0; i < n; ++i) {
        const double v = volume[i], w = moments[i];
        if (!std::isfinite(v) || !std::isfinite(w) ||
            (mesh.magnetic_node_mask[i] ? (v <= 0. || w <= 0. || !std::isfinite(w/v))
                                        : (v != 0. || w != 0.))) {
            error = "Mapped FEM requires matching positive V and W on magnetic controls only";
            return false;
        }
    }
    return true;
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
    const bool bernstein = ctx.base_plan.fe_order == 2u;
    if (bernstein && (ctx.mesh.geometry_edges.empty() || ctx.exchange.mfem.use_consistent_mass ||
                      !ctx.material_fields.Ms_field.empty() || !ctx.material_fields.A_field.empty() ||
                      ctx.material_fields.allow_zero_ms || ctx.anisotropy.uniaxial_enabled ||
                      ctx.anisotropy.cubic_enabled || ctx.dmi.bulk_enabled ||
                      ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled)) {
        error = "Cellwise P2 material operators require mapped Tet4, lumped mass, scalar Ms and A, "
                "without anisotropy or DMI";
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
            std::move(determinants)), bernstein);
        ctx.material_fields.runtime.emplace(std::move(adapter));
        return true;
    } catch (const std::exception &exception) {
        error = std::string("FEM material runtime construction failed: ") + exception.what();
        return false;
    }
}

} // namespace fullmag::fem
