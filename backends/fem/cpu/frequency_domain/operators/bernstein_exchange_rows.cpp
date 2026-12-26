#include "cpu/frequency_domain/operators/bernstein_exchange_rows.hpp"
#include "core/fem_mesh.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <exception>
#include <limits>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include "cpu/mfem/runtime/curved_tet_quadrature.hpp"
#include "core/fem_marker_map.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include <mfem.hpp>
#endif

extern "C" FULLMAG_FEM_API int fullmag_fem_curved_p1_cell_weights_v1(
    const fullmag_fem_mesh_desc *mesh, uint32_t entries_per_cell,
    double *weights_m3, uint64_t weights_len,
    char *message, size_t message_size)
{
    const auto fail = [&](const char *detail) {
        if (message && message_size) std::snprintf(message, message_size, "%s", detail);
        return -1;
    };
    if (!mesh || !weights_m3) return fail("Missing curved P1 mesh or weight buffer");
    try {
        fullmag::fem::FemMeshRuntimeState source;
        std::string error;
        if (!fullmag::fem::import_mesh_descriptor(*mesh, source, error)) return fail(error.c_str());
        if (source.geometry_edges.empty() || source.cell_nodes.size() != 4ull * source.n_elements ||
            (entries_per_cell != 4u && entries_per_cell != 10u) ||
            weights_len != static_cast<uint64_t>(entries_per_cell) * source.n_elements) {
            return fail("Expected four row sums or ten P1 entries for every quadratic tetrahedron");
        }
        std::vector<double> weights(weights_len, 0.);
        std::size_t next = 0;
        for (std::size_t e = 0; e < source.n_elements; ++e) {
            std::array<double, 16> mass;
            if (!fullmag::fem::quadratic_tet_p1_mass(source, e, mass, error)) {
                return fail(("Curved P1 mass at element " + std::to_string(e) + ": " + error).c_str());
            }
            for (int i = 0; i < 4; ++i) {
                if (entries_per_cell == 4u) {
                    for (int j = 0; j < 4; ++j) weights[next] += mass[4*i+j];
                    ++next;
                } else {
                    for (int j = i; j < 4; ++j) weights[next++] = mass[4*i+j];
                }
            }
        }
        std::copy(weights.begin(), weights.end(), weights_m3);
        return 0;
    } catch (const std::exception &exception) {
        return fail(exception.what());
    } catch (...) {
        return fail("Unknown error integrating curved P1 mass");
    }
}

// The driven operator takes signed off-diagonal entries. Constant fields
// lie in the null space by partition of unity, so the omitted diagonal is
// the negative sum of the off-diagonal entries, just as for P1.
extern "C" FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v1(
    const fullmag_fem_mesh_desc *input,
    double exchange_j_per_m,
    const uint64_t *compact_to_full,
    uint64_t compact_count,
    uint64_t full_count,
    fullmag_fem_rf_rows_sink_v1 sink,
    void *user_data,
    char *message,
    size_t message_size)
{
    return fullmag_fem_bernstein_rf_rows_v2(input, 2u, exchange_j_per_m, compact_to_full,
                                             compact_count, full_count, sink, user_data,
                                             message, message_size);
}

namespace {

struct CellwiseRfData {
    const double *exchange;
    uint64_t exchange_count;
    const double *ms;
    uint64_t ms_count;
    fullmag_fem_rf_rows_sink_v3 sink;
    // The internal C++ caller can also receive W by swap after its v1 sink.
    std::vector<double> *moments;
};

struct TransferTarget {
    const std::vector<fullmag::fem::frequency_domain::TangentFrameNode> &frames;
    fullmag::fem::frequency_domain::BernsteinTangentTransfer &output;
};

int assemble_bernstein_rf_rows(
    const fullmag_fem_mesh_desc *input,
    uint32_t fe_order,
    double exchange_j_per_m,
    const CellwiseRfData *cells,
    const uint64_t *compact_to_full,
    uint64_t compact_count,
    uint64_t full_count,
    fullmag_fem_rf_rows_sink_v1 sink,
    void *user_data,
    char *message,
    size_t message_size,
    const TransferTarget *transfer = nullptr)
{
    const auto fail = [&](const char *detail) {
        if (message != nullptr && message_size > 0) {
            std::snprintf(message, message_size, "%s", detail);
        }
        return -1;
    };
#if FULLMAG_HAS_MFEM_STACK
    if (transfer && (fe_order != 2u || !cells || transfer->frames.size() != compact_count)) {
        return fail("Bernstein RF transfer needs a frame per active P2 coefficient and DG0 data");
    }
    if ((fe_order != 1u && fe_order != 2u) || !input || !compact_to_full ||
        (!sink && !(cells && cells->sink)) || !user_data ||
        !std::isfinite(exchange_j_per_m) || exchange_j_per_m < 0. ||
        compact_count == 0 || compact_count > full_count ||
        full_count > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        return fail("Invalid Bernstein RF exchange arguments or field order");
    }
    try {
        using namespace fullmag::fem;
        // Operator assembly has no solver state. Validate the complete
        // geometry before reducing to the requested magnetic coefficients.
        FemMeshRuntimeState source;
        std::string error;
        if (!import_mesh_descriptor(*input, source, error)) {
            return fail(error.c_str());
        }
        const bool curved = !source.geometry_edges.empty();
        if (cells && (!curved || !cells->exchange || !cells->ms ||
                      cells->exchange_count != source.n_elements || cells->ms_count != source.n_elements ||
                      !input->cell_markers || input->cell_markers_len != source.n_elements)) {
            return fail("Cellwise RF needs a mapped tetrahedral mesh and complete DG0 arrays");
        }
        if (curved && mfem::Device::IsConfigured() && mfem::Device::Allows(mfem::Backend::CUDA_MASK)) {
            return fail("Curved RF row assembly requires CPU MFEM");
        }
        if (!std::all_of(source.cell_types.begin(), source.cell_types.end(),
                         [](uint32_t t) { return t == FULLMAG_FEM_CELL_TET4; }) ||
            !source.periodic_node_pairs.empty() || !source.periodic_boundary_pair_markers.empty() ||
            std::find(source.facet_roles.begin(), source.facet_roles.end(),
                      FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM) != source.facet_roles.end()) {
            return fail("RF requires a nonperiodic Tet4 domain");
        }
        std::unique_ptr<mfem::Mesh> mesh;
        FemMarkerMaps markers;
        if (!build_mfem_mesh(source, mesh, error, &markers)) {
            return fail(error.c_str());
        }
        if (mesh->Dimension() != 3 || source.cell_markers.size() != source.n_elements ||
            static_cast<size_t>(mesh->GetNE()) != source.n_elements ||
            static_cast<uint64_t>(mesh->GetNV()) +
                (fe_order == 2u ? mesh->GetNEdges() : 0) != full_count) {
            return fail("RF requires all MFEM coefficients for the declared field order");
        }
        mfem::H1_FECollection collection(static_cast<int>(fe_order), 3,
            fe_order == 2u ? mfem::BasisType::Positive : mfem::BasisType::GaussLobatto);
        mfem::FiniteElementSpace space(mesh.get(), &collection);
        if (!verify_mfem_magnetization_ordering(source, space, fe_order, error)) {
            return fail(error.c_str());
        }
        std::vector<int> index(full_count, -1);
        for (uint64_t i = 0; i < compact_count; ++i) {
            const auto full = compact_to_full[i];
            if (full >= full_count || (i != 0 && full <= compact_to_full[i-1])) {
                return fail("Noncanonical compact RF coefficient map");
            }
            index[full] = static_cast<int>(i);
        }

        // Assemble only the magnetic block, never a dense N x N object or
        // a matrix on the air DOFs. Preserve the affine fast path only
        // when there are no geometric edge coordinates.
        const int n = static_cast<int>(compact_count);
        mfem::SparseMatrix stiffness(n);
        // DG0 coefficients are constant on the cell. Integrate the unit
        // diffusion matrix with the same mapped rule, then scale locally.
        mfem::ConstantCoefficient a(cells ? 1. : exchange_j_per_m);
        std::unique_ptr<mfem::DiffusionIntegrator> diffusion;
        mfem::MassIntegrator volume;
        if (curved) {
            diffusion = std::make_unique<CurvedTetDiffusionIntegrator>(a);
            volume.SetIntRule(&curved_tet_mass_rule(fe_order, false));
        } else {
            diffusion = std::make_unique<mfem::DiffusionIntegrator>(a);
            diffusion->SetIntRule(&mfem::IntRules.Get(mfem::Geometry::TETRAHEDRON, 2));
        }
        const int arity = fe_order == 2u ? 10 : 4;
        mfem::DenseMatrix local, mass;
        mfem::Array<int> dofs, compact_dofs(arity);
        std::vector<double> volumes(n, 0.);
        std::vector<double> moments(cells ? n : 0, 0.);
        for (int e = 0; e < mesh->GetNE(); ++e) {
            if (mesh->GetElementType(e) != mfem::Element::TETRAHEDRON) {
                return fail("RF requires only Tet4 cells");
            }
            if (cells && (!std::isfinite(cells->exchange[e]) || cells->exchange[e] < 0. ||
                          !std::isfinite(cells->ms[e]) || cells->ms[e] < 0. ||
                          (source.cell_markers[e] != 0u
                              ? !(cells->ms[e] > 0.)
                              : cells->ms[e] != 0. || cells->exchange[e] != 0.))) {
                return fail("Invalid cellwise RF material");
            }
            if (source.cell_markers[e] == 0u) {
                continue;
            }
            space.GetElementDofs(e, dofs);
            if (dofs.Size() != arity) return fail("Invalid RF element basis");
            const double share = curved ? 0. : mesh->GetElementVolume(e) / arity;
            const auto &fe = *space.GetFE(e);
            auto &transformation = *space.GetElementTransformation(e);
            if (curved) volume.AssembleElementMatrix(fe, transformation, mass);
            for (int i = 0; i < dofs.Size(); ++i) {
                const int full = dofs[i];
                if (full < 0 || static_cast<uint64_t>(full) >= full_count || index[full] < 0) {
                    return fail("Missing active RF coefficient");
                }
                compact_dofs[i] = index[full];
                double w = share;
                if (curved) {
                    for (int j = 0; j < arity; ++j) w += mass(i,j);
                }
                if (!std::isfinite(w) || w <= 0.) return fail("Invalid RF magnetic mass");
                volumes[compact_dofs[i]] += w;
                if (cells) {
                    const double contribution = w * cells->ms[e];
                    if (!std::isfinite(contribution) || contribution <= 0.) {
                        return fail("Invalid cellwise RF moment");
                    }
                    moments[compact_dofs[i]] += contribution;
                }
            }
            diffusion->AssembleElementMatrix(fe, transformation, local);
            if (cells) {
                for (int j = 0; j < arity; ++j) for (int i = 0; i < arity; ++i) {
                    local(i,j) *= cells->exchange[e];
                    if (!std::isfinite(local(i,j))) return fail("Invalid cellwise RF stiffness");
                }
            }
            stiffness.AddSubMatrix(compact_dofs, compact_dofs, local, 0);
        }
        stiffness.Finalize(0);
        if (stiffness.NumNonZeroElems() <= 0) {
            return fail("Empty RF exchange matrix");
        }
        for (double w : volumes) {
            if (!std::isfinite(w) || w <= 0.) {
                return fail("Inactive RF coefficient in magnetic index map");
            }
        }
        for (double moment : moments) {
            if (!std::isfinite(moment) || moment <= 0.) return fail("Invalid RF magnetic moment");
        }
        if (cells) {
            for (int i = 0; i < stiffness.NumNonZeroElems(); ++i) {
                if (!std::isfinite(stiffness.GetData()[i])) return fail("Invalid RF stiffness sum");
            }
        }
        frequency_domain::BernsteinTangentTransfer pending;
        if (transfer) {
            // verify_mfem_magnetization_ordering established full=NV+edge.
            // Use this very same mesh: no second import, chord-based search
            // or inference from the sparsity pattern of the exchange matrix.
            using Transfer = frequency_domain::BernsteinTangentTransfer;
            std::vector<Transfer::Endpoints> pairs;
            const auto nv = static_cast<std::uint64_t>(mesh->GetNV());
            const auto first = std::lower_bound(compact_to_full, compact_to_full+compact_count, nv);
            const auto magnetic_vertices = static_cast<std::uint64_t>(first-compact_to_full);
            pairs.reserve(compact_count-magnetic_vertices);
            mfem::Array<int> ends;
            for (std::uint64_t i = magnetic_vertices; i < compact_count; ++i) {
                mesh->GetEdgeVertices(static_cast<int>(compact_to_full[i]-nv), ends);
                if (ends.Size() != 2 || ends[0] < 0 || ends[1] < 0 ||
                    ends[0] >= mesh->GetNV() || ends[1] >= mesh->GetNV() ||
                    index[ends[0]] < 0 || index[ends[1]] < 0) {
                    return fail("Missing active endpoint of a Bernstein RF edge");
                }
                const auto a = static_cast<std::uint32_t>(index[ends[0]]);
                const auto b = static_cast<std::uint32_t>(index[ends[1]]);
                pairs.push_back({std::min(a,b),std::max(a,b)});
            }
            char reason[128]{};
            if (pending.prepare(pairs,transfer->frames,volumes,moments,reason)
                != frequency_domain::FrequencyDomainStatus::ok) {
                return fail(reason);
            }
        }
        static_assert(sizeof(int) == sizeof(int32_t));
        const int status = cells && cells->sink
            ? cells->sink(user_data, compact_count, volumes.data(), moments.data(), stiffness.GetI(),
                          stiffness.GetJ(), stiffness.GetData(), stiffness.NumNonZeroElems())
            : sink(user_data, compact_count, volumes.data(), stiffness.GetI(),
                   stiffness.GetJ(), stiffness.GetData(), stiffness.NumNonZeroElems());
        if (status != 0) return fail("Invalid compact RF rows");
        if (cells && cells->moments) cells->moments->swap(moments);
        if (transfer) transfer->output = std::move(pending);
        return 0;
    } catch (const std::exception &e) {
        return fail(e.what());
    } catch (...) {
        return fail("Unknown error assembling Bernstein RF rows");
    }
#else
    (void)input;
    (void)fe_order;
    (void)exchange_j_per_m;
    (void)cells;
    (void)transfer;
    (void)compact_to_full;
    (void)compact_count;
    (void)full_count;
    (void)sink;
    (void)user_data;
    return fail("RF requires the native MFEM stack");
#endif
}

} // namespace

extern "C" FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v2(
    const fullmag_fem_mesh_desc *input,
    uint32_t fe_order,
    double exchange_j_per_m,
    const uint64_t *compact_to_full,
    uint64_t compact_count,
    uint64_t full_count,
    fullmag_fem_rf_rows_sink_v1 sink,
    void *user_data,
    char *message,
    size_t message_size)
{
    return assemble_bernstein_rf_rows(input, fe_order, exchange_j_per_m, nullptr,
        compact_to_full, compact_count, full_count, sink, user_data, message, message_size);
}

extern "C" FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v3(
    const fullmag_fem_mesh_desc *input, uint32_t fe_order,
    const double *exchange_j_per_m, uint64_t exchange_count,
    const double *ms_a_per_m, uint64_t ms_count,
    const uint64_t *compact_to_full, uint64_t compact_count, uint64_t full_count,
    fullmag_fem_rf_rows_sink_v3 sink, void *user_data,
    char *message, size_t message_size)
{
    const CellwiseRfData cells{exchange_j_per_m, exchange_count, ms_a_per_m, ms_count,
                               sink, nullptr};
    return assemble_bernstein_rf_rows(input, fe_order, 0., &cells,
        compact_to_full, compact_count, full_count, nullptr, user_data, message, message_size);
}

int fullmag::fem::assemble_bernstein_dg0_rf_rows(
    const fullmag_fem_mesh_desc &mesh, std::uint32_t order,
    const std::vector<double> &exchange_j_per_m,
    const std::vector<double> &ms_a_per_m,
    const std::vector<std::uint64_t> &compact_to_full,
    std::uint64_t full_count, fullmag_fem_rf_rows_sink_v1 sink, void *user_data,
    std::vector<double> &moments_am2, char *message, std::size_t message_size)
{
    const CellwiseRfData cells{exchange_j_per_m.data(), exchange_j_per_m.size(),
                               ms_a_per_m.data(), ms_a_per_m.size(), nullptr, &moments_am2};
    return assemble_bernstein_rf_rows(&mesh, order, 0., &cells,
        compact_to_full.data(), compact_to_full.size(), full_count, sink, user_data, message, message_size);
}

int fullmag::fem::assemble_bernstein_transfer_rf_rows(
    const fullmag_fem_mesh_desc &mesh,
    const std::vector<double> &exchange_j_per_m,
    const std::vector<double> &ms_a_per_m,
    const std::vector<std::uint64_t> &compact_to_full,
    std::uint64_t full_count,
    const std::vector<frequency_domain::TangentFrameNode> &frames,
    frequency_domain::BernsteinTangentTransfer &transfer,
    fullmag_fem_rf_rows_sink_v1 sink, void *user_data,
    char *message, std::size_t message_size)
{
    transfer = {};
    const TransferTarget target{frames, transfer};
    const CellwiseRfData cells{exchange_j_per_m.data(), exchange_j_per_m.size(),
                               ms_a_per_m.data(), ms_a_per_m.size(), nullptr, nullptr};
    return assemble_bernstein_rf_rows(&mesh, 2u, 0., &cells,
        compact_to_full.data(), compact_to_full.size(), full_count, sink, user_data,
        message, message_size, &target);
}
