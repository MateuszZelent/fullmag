#include "cpu/mfem/interactions/demag_poisson_rf_blocks.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include "context.hpp"
#include "cpu/mfem/interactions/curved_poisson.hpp"
#include "cpu/mfem/interactions/demag_poisson_ready.hpp"
#include "cpu/mfem/interactions/demag_poisson_runtime.hpp"
#include "cpu/mfem/interactions/operator_dependency.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "frequency_domain/checked_extent.hpp"

#include <mfem.hpp>

#include <algorithm>
#include <cmath>
#include <stdexcept>
#include <utility>

namespace fullmag::fem {
namespace {

namespace fd = frequency_domain;
using Blocks = fd::BernsteinPoissonBlocks;
using Transfer = fd::BernsteinTangentTransfer;
using Index = std::uint32_t;
using Size = std::size_t;
using Indices = std::vector<Index>;
using Frames = std::vector<fd::TangentFrameNode>;
constexpr Index fixed = Blocks::fixed;
constexpr int local_size = 10;

void require(bool ok, const char *reason)
{
    if (!ok) throw std::invalid_argument(reason);
}

// All mesh-sized vectors are sized exactly once. Charge even non-overlapping
// temporaries to a conservative extraction bound, separately from any
// resident transfer cache. No linked sparse rows, dense global matrices or
// all-cell triplet buffers are needed.
struct Budget {
    Size left;
    Size stored = 0;

    template<class T>
    void allocate(std::vector<T> &target, Size n, bool persistent = false)
    {
        Size bytes = 0;
        const auto limit = std::min<std::uint64_t>(left, fd::kMaxFrequencyDomainWorkspaceBytes);
        require(fd::checked_bytes_limited(n, sizeof(T), limit, bytes) ==
                    fd::CheckedExtentStatus::ok && n <= target.max_size(),
                "RF Poisson block workspace exceeds byte budget");
        left -= bytes;
        if (persistent) stored += bytes;
        target.resize(n);
    }
};

bool positive(double x)
{
    return std::isfinite(x) && x > 0.;
}

void validate_context(Context &ctx)
{
    auto &p = ctx.poisson_demag;
    auto *mesh = ctx.mfem_context.mesh;
    auto *source = ctx.mfem_context.fes;
    auto *phi = p.potential_fes;
    const auto &material = ctx.material_fields;
    require(ctx.base_plan.fe_order == 2u &&
            ctx.base_plan.precision == FULLMAG_FEM_PRECISION_DOUBLE &&
            !mfem_device_requests_gpu(ctx) && !ctx.gpu_state.device.lifecycle.allocated &&
            !p.gpu_workspace_ready && mesh && source && phi && ctx.exchange.enabled &&
            ctx.mfem_context.ready && ctx.exchange.mfem.operator_lifecycle.setup_complete &&
            !ctx.exchange.mfem.use_consistent_mass,
            "RF Poisson blocks require a ready lumped P2 FP64 CPU context");
    require(positive(material.material.saturation_magnetisation) &&
            material.Ms_field.empty() && material.Ms_element_field.empty() &&
            material.A_element_field.empty() && material.A_field.empty() &&
            material.alpha_field.empty() && !material.has_exchange_stiffness_perp &&
            !(material.runtime && material.runtime->has_elementwise_ms()),
            "RF Poisson blocks require a scalar magnetic material");
    std::string reason;
    require(ctx.demag.enabled && p.ready && p.operator_lifecycle.setup_complete &&
            !p.periodic_reduced_ready && !p.tie_reduced_ready &&
            ctx.mesh.periodic_node_pairs.empty() &&
            ctx.mesh.periodic_boundary_pair_markers.empty() &&
            ctx.mesh.scalar_potential_tie_pairs.empty() &&
            p.poisson_bc_op && p.rhs_workspace && p.recovery_workspace,
            "RF Poisson blocks require an open, initialized magnetic airbox");
    if (!demag_poisson_operator_ready_for_fresh_solve(ctx.demag.realization, p.ready, reason)) {
        throw std::invalid_argument(reason);
    }
    const bool robin = ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    require(robin ? p.ess_tdof_list.empty() && p.robin_boundary_mass && positive(p.robin_effective_beta)
                  : ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET &&
                        !p.ess_tdof_list.empty(),
            "RF Poisson block boundary condition is incomplete");
    require(source->GetMesh() == mesh && phi->GetMesh() == mesh &&
            !ctx.mesh.geometry_edges.empty() && poisson_curved(*mesh) &&
            ctx.mesh.magnetic_element_mask.size() == static_cast<Size>(mesh->GetNE()) &&
            mesh->SpaceDimension() == 3 && mesh->Dimension() == 3,
            "RF Poisson blocks require the same curved Tet4 mesh in both spaces");
    if (!verify_mfem_magnetization_ordering(ctx.mesh, *source, 2u, reason)) {
        throw std::invalid_argument(reason);
    }
    const Size n = static_cast<Size>(source->GetNDofs());
    require(n == ctx.mesh.magnetization_dof_count() &&
            ctx.mesh.magnetic_node_mask.size() == n && ctx.state.m_xyz.size() == 3*n &&
            ctx.integration_weights.mfem_lumped_mass.size() == n &&
            ctx.mesh.geometry_edges.size() == 2u*static_cast<Size>(mesh->GetNEdges()) &&
            ctx.mesh.geometry_points_m.size() == 3u*static_cast<Size>(mesh->GetNEdges()),
            "RF Poisson blocks require complete active, geometric and volume data");
    require(p.potential_order == 2 && p.potential_true_dof_count == n &&
            phi->GetNDofs() == source->GetNDofs() && phi->GetVDim() == 1 &&
            phi->GetTrueVSize() == phi->GetNDofs() && !phi->GetRestrictionMatrix() &&
            phi->GetFE(0)->GetOrder() == 2 && phi->GetFE(0)->GetDof() == local_size,
            "RF Poisson blocks require conforming P2 scalar potential");
    // A vertex shape at the reference centroid is -1/8 for Lagrange P2,
    // +1/16 for Bernstein P2. Matching sizes alone are insufficient.
    mfem::IntegrationPoint center;
    center.Set3(.25, .25, .25);
    mfem::Vector shape(local_size);
    phi->GetFE(0)->CalcShape(center, shape);
    int vertices = 0;
    for (int i = 0; i < local_size; ++i) {
        if (std::abs(shape[i]+.125) < 1.e-14) ++vertices;
        else require(std::abs(shape[i]-.25) < 1.e-14, "RF potential requires Lagrange P2");
    }
    require(vertices == 4, "RF potential requires four Lagrange vertex functions");
    // Pure inspection: dependency mismatch must not tear down the live provider.
    require(make_poisson_operator_dependency_key(ctx, *mesh, mfem::Device::IsEnabled()) ==
                p.operator_lifecycle.active_key,
            "RF Poisson block operator is stale");
    require(make_exchange_operator_dependency_key(ctx, *mesh, mfem::Device::IsEnabled()) ==
                ctx.exchange.mfem.operator_lifecycle.active_key,
            "RF Poisson block magnetic mass operator is stale");
}

void check_frame(const fd::TangentFrameNode &f, const double *m)
{
    constexpr double eps = 1.e-8;
    const auto unit = [](const double *u) { return std::abs(fd::dot3(u,u)-1.) <= 1.e-8; };
    require(unit(f.m) && unit(f.e1) && unit(f.e2) && unit(m) &&
            std::abs(fd::dot3(f.e1,f.e2)) <= eps,
            "RF Poisson blocks require finite orthonormal frames");
    for (int d = 0; d < 3; ++d) {
        const int a = (d+1)%3, b = (d+2)%3;
        require(std::abs(f.m[d]-m[d]) <= eps &&
                std::abs(f.e1[a]*f.e2[b] - f.e1[b]*f.e2[a] - f.m[d]) <= eps,
                "RF Poisson block frame differs from the active equilibrium or orientation");
    }
}

struct Numbering {
    Indices magnetic; // full Bernstein -> compact
    Indices potential; // full Lagrange -> free
    Indices raw; // free -> full Lagrange
};

Numbering build_numbering(
    Context &ctx, const std::uint64_t *map, std::uint64_t count,
    const Frames &frames, const std::vector<Transfer::Endpoints> &pairs,
    const Transfer::Measures &fine, Blocks &out, Budget &budget)
{
    auto &mesh = *ctx.mfem_context.mesh;
    auto &phi = *ctx.poisson_demag.potential_fes;
    const auto &ess = ctx.poisson_demag.ess_tdof_list;
    const Size n = static_cast<Size>(phi.GetNDofs());
    require(map && count > 0 && count <= n && count == frames.size() &&
            count == fine.volume_m3.size() && count == fine.moment_am2.size() &&
            pairs.size() >= 6 && count >= pairs.size()+4 && ess.size() < n,
            "RF Poisson block map or measure extent mismatch");
    const Size active = frames.size();
    const Size nv = active - pairs.size();
    const Size rows = n - ess.size();
    const auto ms = ctx.material_fields.material.saturation_magnetisation;
    Numbering index;
    budget.allocate(index.magnetic, n);
    budget.allocate(index.potential, n);
    budget.allocate(index.raw, rows);
    budget.allocate(out.q_vertices, rows, true);
    budget.allocate(out.magnetic_to_potential, active, true);
    constexpr Index unseen = fixed-1, prescribed = fixed-2;
    std::fill(index.magnetic.begin(), index.magnetic.end(), fixed);
    std::fill(index.potential.begin(), index.potential.end(), unseen);
    for (int raw : ess) {
        require(raw >= 0 && static_cast<Size>(raw) < n && index.potential[raw] == unseen,
                "RF Poisson block essential DOF is invalid or repeated");
        index.potential[raw] = prescribed;
    }

    // Visit entities in vertex then edge order but query the potential space
    // independently. Bernstein and Lagrange local basis permutations can differ.
    Indices vertices;
    budget.allocate(vertices, static_cast<Size>(mesh.GetNV()));
    mfem::Array<int> dofs, ends;
    Index free_row = 0;
    Size compact = 0;
    for (int full = 0; full < phi.GetNDofs(); ++full) {
        const bool vertex = full < mesh.GetNV();
        const int edge = full - mesh.GetNV();
        if (vertex) {
            phi.GetVertexDofs(full, dofs);
        } else {
            phi.GetEdgeInteriorDofs(edge, dofs);
            mesh.GetEdgeVertices(edge, ends);
            require(ends.Size() == 2 && ends[0] != ends[1] &&
                    ends[0] >= 0 && ends[1] >= 0 &&
                    ends[0] < mesh.GetNV() && ends[1] < mesh.GetNV(),
                    "Invalid P2 potential edge endpoints");
        }
        require(dofs.Size() == 1 && dofs[0] >= 0 && dofs[0] < phi.GetNDofs(),
                "P2 potential must have one DOF per vertex and edge");
        const int raw = dofs[0];
        auto &row = index.potential[raw];
        require(row == unseen || row == prescribed, "Duplicate P2 potential DOF");
        if (row == prescribed) {
            row = fixed;
        } else {
            require(free_row < rows, "P2 free potential count mismatch");
            row = free_row++;
            index.raw[row] = static_cast<Index>(raw);
            if (vertex) {
                out.q_vertices[row] = {row,row};
                ++out.coarse_count;
            } else {
                out.q_vertices[row] = {vertices[ends[0]],vertices[ends[1]]};
            }
        }
        if (vertex) vertices[full] = row;

        const double volume = ctx.integration_weights.mfem_lumped_mass[full];
        if (!ctx.mesh.magnetic_node_mask[full]) {
            require(volume == 0., "Nonzero RF volume at inactive coefficient");
            continue;
        }
        require(compact < active && map[compact] == static_cast<std::uint64_t>(full) &&
                vertex == (compact < nv),
                "RF compact map must match every active Bernstein coefficient in MFEM order");
        check_frame(frames[compact], &ctx.state.m_xyz[3u*static_cast<Size>(full)]);
        const double v = fine.volume_m3[compact], w = fine.moment_am2[compact];
        require(positive(v) && positive(w) && positive(volume) &&
                std::abs(v/volume-1.) <= 1.e-10 && std::abs(w/(ms*volume)-1.) <= 1.e-10,
                "RF Poisson block W or V does not match the live mapped mass");
        if (!vertex) {
            const Index a = index.magnetic[ends[0]], b = index.magnetic[ends[1]];
            require(a != fixed && b != fixed &&
                    pairs[compact-nv] == Transfer::Endpoints{std::min(a,b),std::max(a,b)},
                    "RF Bernstein endpoints disagree with the live MFEM edge");
        }
        index.magnetic[full] = static_cast<Index>(compact);
        out.magnetic_to_potential[compact++] = row;
    }
    require(compact == active && free_row == rows && out.coarse_count > 0,
            "Incomplete RF magnetic or free potential numbering");
    return index;
}

void copy_conditioned_stiffness(const mfem::SparseMatrix &k, const Numbering &index,
                                Blocks &out, Budget &budget)
{
    require(k.Finalized() && k.Width() == k.Height() &&
            k.Height() == static_cast<int>(index.potential.size()),
            "RF Poisson blocks require the finalized full P2 BC operator");
    const int *offset = k.GetI(), *col = k.GetJ();
    const double *value = k.GetData();
    require(offset && col && value && !offset[0] && offset[k.Height()] > 0,
            "Invalid RF Poisson CSR data");
    Size capacity = 0, longest = 0;
    for (int i = 0; i < k.Height(); ++i) {
        require(offset[i] >= 0 && offset[i] <= offset[i+1] && offset[i+1] <= offset[k.Height()],
                "Invalid RF Poisson CSR offsets");
        const Size before = capacity;
        for (int p = offset[i]; p < offset[i+1]; ++p) {
            require(col[p] >= 0 && col[p] < k.Width() && std::isfinite(value[p]),
                    "Invalid RF Poisson CSR entry");
            if (index.potential[i] != fixed && index.potential[col[p]] != fixed && value[p] != 0.) {
                ++capacity;
            }
        }
        longest = std::max(longest, capacity-before);
    }
    const Size rows = index.raw.size();
    budget.allocate(out.k_row_ptr, rows+1, true);
    budget.allocate(out.k_col, capacity, true);
    budget.allocate(out.k_value, capacity, true);
    std::vector<std::pair<Index, double>> row;
    budget.allocate(row, longest);
    Size cursor = 0;
    for (Size i = 0; i < rows; ++i) {
        const auto raw = index.raw[i];
        Size n = 0;
        for (int p = offset[raw]; p < offset[raw+1]; ++p) {
            const Index j = index.potential[col[p]];
            if (j != fixed && value[p] != 0.) row[n++] = {j, value[p]};
        }
        std::sort(row.begin(), row.begin()+n);
        bool has_diagonal = false;
        for (Size p = 0; p < n;) {
            const Index j = row[p].first;
            double sum = 0.;
            do {
                sum += row[p++].second;
            } while (p < n && row[p].first == j);
            require(std::isfinite(sum), "Nonfinite RF Poisson stiffness");
            if (i == j) has_diagonal = sum > 0.;
            if (sum == 0.) continue;
            out.k_col[cursor] = j;
            out.k_value[cursor++] = sum;
        }
        require(has_diagonal, "Nonpositive RF Poisson stiffness diagonal");
        out.k_row_ptr[i+1] = cursor;
    }
    out.k_col.resize(cursor);
    out.k_value.resize(cursor);
}

void element_dofs(mfem::FiniteElementSpace &space, int e, mfem::Array<int> &dofs)
{
    require(space.GetElementDofs(e, dofs) == nullptr && dofs.Size() == local_size &&
            space.GetFE(e)->GetOrder() == 2 &&
            space.GetFE(e)->GetGeomType() == mfem::Geometry::TETRAHEDRON,
            "RF Poisson blocks require ordinary scalar P2 tetrahedra");
    for (int d : dofs) {
        require(d >= 0 && d < space.GetNDofs(), "Invalid RF Poisson scalar DOF");
    }
}

void add_size(Size &count, Size increment)
{
    require(increment <= std::numeric_limits<Size>::max()-count,
            "RF Poisson block extent overflow");
    count += increment;
}

struct IncidentCells {
    std::vector<Size> starts;
    std::vector<int> cells;
};

// S uses the free scalar rows and magnetic cells only. RAS instead starts
// at magnetic controls (even where phi is prescribed) and visits both media.
// Store one cell index per incidence, never a global list of DOF pairs.
template<bool include_air>
IncidentCells incident_cells(Context &ctx, const Numbering &index, Size rows, Budget &budget)
{
    auto &mesh = *ctx.mfem_context.mesh;
    auto &space = include_air ? *ctx.mfem_context.fes : *ctx.poisson_demag.potential_fes;
    const auto &to_row = include_air ? index.magnetic : index.potential;
    const auto &mask = ctx.mesh.magnetic_element_mask;
    IncidentCells result;
    auto &starts = result.starts;
    budget.allocate(starts, rows+1);
    mfem::Array<int> dofs;
    int magnets = 0;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (!include_air && !mask[e]) continue;
        ++magnets;
        element_dofs(space, e, dofs);
        for (int raw : dofs) {
            const Index i = to_row[raw];
            if (i != fixed) ++starts[i];
        }
    }
    if (!include_air) {
        require(magnets > 0 && magnets < mesh.GetNE(),
                "RF Poisson blocks require both a magnetic domain and air");
    }
    for (Size i = 0; i < rows; ++i) add_size(starts[i+1], starts[i]);
    budget.allocate(result.cells, starts.back());
    // Each cursor starts at its exclusive end. The final cursors are the
    // starts of the grouped rows, and starts.back() remains the total.
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (!include_air && !mask[e]) continue;
        element_dofs(space, e, dofs);
        for (int raw : dofs) {
            const Index i = to_row[raw];
            if (i != fixed) result.cells[--starts[i]] = e;
        }
    }
    return result;
}

enum class Graph { source, magnetic_halo, potential_halo };

// Discover each column once per row. A second traversal fills exactly
// sized CSR vectors. Neither stiffness zeros nor BC elimination define
// which elements touch a magnetic control.
template<Graph graph>
void collect_columns(Context &ctx, const Numbering &index, const IncidentCells &incident,
                     Size columns, std::vector<Size> &ptr, Indices &col, Budget &budget)
{
    constexpr bool scalar = graph == Graph::potential_halo;
    auto &space = scalar ? *ctx.poisson_demag.potential_fes : *ctx.mfem_context.fes;
    const auto &to_col = scalar ? index.potential : index.magnetic;
    const auto &starts = incident.starts;
    const Size rows = starts.size()-1;
    mfem::Array<int> dofs;
    Indices seen;
    budget.allocate(seen, columns);
    budget.allocate(ptr, rows+1, true);
    for (int pass = 0; pass < 2; ++pass) {
        std::fill(seen.begin(), seen.end(), fixed);
        Size nnz = 0;
        for (Size row = 0; row < rows; ++row) {
            for (Size p = starts[row]; p < starts[row+1]; ++p) {
                const int e = incident.cells[p];
                if (graph == Graph::magnetic_halo && !ctx.mesh.magnetic_element_mask[e]) continue;
                element_dofs(space, e, dofs);
                for (int raw : dofs) {
                    const Index j = to_col[raw];
                    if (scalar && j == fixed) continue;
                    require(j < columns, "Invalid RF graph column inside an incident element");
                    if (seen[j] == row) continue;
                    seen[j] = static_cast<Index>(row);
                    if (pass) {
                        require(nnz < ptr[row+1], "RF element incidence changed");
                        col[nnz] = j;
                    }
                    add_size(nnz, 1);
                }
            }
            if (pass) {
                require(nnz == ptr[row+1], "RF element incidence changed");
                std::sort(col.begin()+ptr[row], col.begin()+nnz);
            } else {
                ptr[row+1] = nnz;
            }
        }
        if (!pass) {
            require(nnz != 0, "Empty RF potential source graph");
            budget.allocate(col, nnz, true);
        }
    }
}

void build_source_graph(Context &ctx, const Numbering &index, Blocks &out, Budget &budget)
{
    const auto incidence = incident_cells<false>(ctx, index, index.raw.size(), budget);
    collect_columns<Graph::source>(ctx, index, incidence, out.magnetic_to_potential.size(),
                                   out.s_row_ptr, out.s_col, budget);
    budget.allocate(out.s_value, out.s_col.size(), true);
}

void build_ras_halo(Context &ctx, const Numbering &index, Blocks &out, Budget &budget)
{
    const auto active = out.magnetic_to_potential.size();
    budget.allocate(out.positions, active, true);
    // Geometry is Lagrange Q2. Read its own entity DOFs, without assuming
    // its vector ordering or taking the chord midpoint on a curved edge.
    auto &mesh = *ctx.mfem_context.mesh;
    auto *nodes = mesh.GetNodes();
    auto *space = nodes ? nodes->FESpace() : nullptr;
    require(space && space->GetVDim() == 3 &&
            static_cast<Size>(space->GetNDofs()) == index.magnetic.size() &&
            static_cast<Size>(nodes->Size()) == 3*index.magnetic.size(),
            "Invalid RAS geometry DOF layout");
    const auto *xyz = nodes->HostRead();
    require(xyz, "Missing RAS geometry coordinates");
    mfem::Array<int> dofs;
    for (int full = 0; full < space->GetNDofs(); ++full) {
        const Index i = index.magnetic[full];
        if (i == fixed) continue;
        if (full < mesh.GetNV()) space->GetVertexDofs(full, dofs);
        else space->GetEdgeInteriorDofs(full-mesh.GetNV(), dofs);
        require(dofs.Size() == 1 && dofs[0] >= 0 && dofs[0] < space->GetNDofs(),
                "Invalid RAS Q2 entity");
        for (int d = 0; d < 3; ++d) {
            const int j = space->DofToVDof(dofs[0], d);
            require(j >= 0 && j < nodes->Size() && std::isfinite(xyz[j]),
                    "Invalid RAS Q2 coordinate");
            out.positions[i][d] = xyz[j];
        }
    }
    const auto incidence = incident_cells<true>(ctx, index, active, budget);
    collect_columns<Graph::magnetic_halo>(ctx, index, incidence, active,
                                          out.mag_ptr, out.mag_neighbors, budget);
    collect_columns<Graph::potential_halo>(ctx, index, incidence, index.raw.size(),
                                           out.phi_ptr, out.phi_neighbors, budget);
}

// S[k,j,d] = integral Ms B_j e_{j,d}.grad(psi_k) dV in A m.
// The physical (not visual) recovery in the tangent frame is -W^-1 S^T.
// Use the exact FE spaces, transformation and rule used by both CPU oracles.
void integrate_source(Context &ctx, const Numbering &index, const Frames &frames,
                      const Transfer::Measures &fine, Blocks &out, Budget &budget)
{
    auto &source = *ctx.mfem_context.fes;
    auto &phi = *ctx.poisson_demag.potential_fes;
    auto &mesh = *ctx.mfem_context.mesh;
    const double ms = ctx.material_fields.material.saturation_magnetisation;
    std::vector<double> volume;
    budget.allocate(volume, frames.size());
    mfem::Array<int> trial, test;
    mfem::Vector shape(local_size);
    mfem::DenseMatrix grad(local_size, 3);
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (!ctx.mesh.magnetic_element_mask[e]) continue;
        element_dofs(source, e, trial);
        element_dofs(phi, e, test);
        const auto *basis = source.GetFE(e);
        const auto *potential = phi.GetFE(e);
        auto *transformation = mesh.GetElementTransformation(e);
        const auto &rule = poisson_transfer_rule(mesh, *potential);
        double local[local_size][local_size][3]{};
        double local_volume[local_size]{};
        Index columns[local_size];
        for (int j = 0; j < local_size; ++j) {
            columns[j] = index.magnetic[trial[j]];
            require(columns[j] != fixed, "RF source cell lacks a compact coefficient");
        }
        for (int q = 0; q < rule.GetNPoints(); ++q) {
            const auto &point = rule.IntPoint(q);
            transformation->SetIntPoint(&point);
            const double dv = point.weight * transformation->Weight();
            require(positive(dv) && positive(transformation->Jacobian().Det()),
                    "Invalid curved RF source Jacobian");
            basis->CalcShape(point, shape);
            potential->CalcPhysDShape(*transformation, grad);
            for (int j = 0; j < local_size; ++j) {
                const double w = dv * shape[j];
                local_volume[j] += w;
                const double moment = w * ms;
                for (int k = 0; k < local_size; ++k) {
                    local[k][j][0] += moment * grad(k,0);
                    local[k][j][1] += moment * grad(k,1);
                    local[k][j][2] += moment * grad(k,2);
                }
            }
        }
        for (int j = 0; j < local_size; ++j) volume[columns[j]] += local_volume[j];
        for (int k = 0; k < local_size; ++k) {
            const Index row = index.potential[test[k]];
            if (row == fixed) continue;
            const auto first = out.s_col.begin()+out.s_row_ptr[row];
            const auto last = out.s_col.begin()+out.s_row_ptr[row+1];
            for (int j = 0; j < local_size; ++j) {
                const Index col = columns[j];
                const auto p = std::lower_bound(first, last, col);
                require(p != last && *p == col, "Missing RF source graph entry");
                auto &pair = out.s_value[static_cast<Size>(p-out.s_col.begin())];
                pair[0] += fd::dot3(local[k][j], frames[col].e1);
                pair[1] += fd::dot3(local[k][j], frames[col].e2);
            }
        }
    }
    for (const auto &pair : out.s_value) {
        require(std::isfinite(pair[0]) && std::isfinite(pair[1]),
                "Nonfinite RF source coupling");
    }
    for (Size j = 0; j < volume.size(); ++j) {
        require(positive(volume[j]) && std::abs(volume[j]/fine.volume_m3[j]-1.) <= 1.e-10,
                "RF source quadrature and Bernstein volume disagree");
    }
}

} // namespace

bool extract_demag_poisson_rf_blocks(
    Context &ctx,
    const std::uint64_t *compact_to_full, std::uint64_t count,
    const std::vector<frequency_domain::TangentFrameNode> &frames,
    const std::vector<frequency_domain::BernsteinTangentTransfer::Endpoints> &edge_vertices,
    const frequency_domain::BernsteinTangentTransfer::Measures &fine,
    frequency_domain::BernsteinPoissonBlocks &out, std::string &error,
    std::size_t budget_bytes, bool ras)
{
    out = {};
    error.clear();
    try {
        validate_context(ctx);
        Budget budget{budget_bytes};
        Blocks result;
        const auto index = build_numbering(ctx, compact_to_full, count, frames,
                                            edge_vertices, fine, result, budget);
        copy_conditioned_stiffness(*ctx.poisson_demag.poisson_bc_op, index, result, budget);
        build_source_graph(ctx, index, result, budget);
        if (ras) build_ras_halo(ctx, index, result, budget);
        integrate_source(ctx, index, frames, fine, result, budget);
        result.storage_bytes = budget.stored;
        out = std::move(result);
        return true;
    } catch (const std::exception &ex) {
        error = std::string("RF Poisson block extraction failed: ") + ex.what();
    } catch (...) {
        error = "RF Poisson block extraction failed with an unknown exception";
    }
    return false;
}

} // namespace fullmag::fem
#endif
