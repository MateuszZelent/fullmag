#include "solve.hpp"
#include "advance.hpp"
#include "model_io.hpp"
#include "cpu/mfem/distributed/llg.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <mfem.hpp>
#include <mpi.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <limits>
#include <memory>
#include <fstream>
#include <map>
#include <set>
#include <numeric>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::mpi::solve {
namespace {
using namespace fullmag::fem::distributed;
using Field = std::array<mfem::Vector, 3>;

// A failed MPI collective cannot be recovered with another collective.
void checked(MPI_Comm comm, int status) {
    if (status != MPI_SUCCESS) {
        MPI_Abort(comm, status);
        std::abort();
    }
}

bool same_input(MPI_Comm comm, const Input &in) {
    const std::array<int, 5> integers{in.cells[0], in.cells[1], in.cells[2],
                                      in.steps, in.demag ? 1 : 0};
    std::array<int, 5> lo_i{}, hi_i{};
    checked(comm, MPI_Allreduce(integers.data(), lo_i.data(), 5, MPI_INT, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(integers.data(), hi_i.data(), 5, MPI_INT, MPI_MAX, comm));
    const std::array<double, 14> values{
        in.spacing[0], in.spacing[1], in.spacing[2], in.dt, in.ms, in.exchange,
        in.alpha, in.gamma0, in.m0[0], in.m0[1], in.m0[2],
        in.field[0], in.field[1], in.field[2]};
    bool valid = lo_i == hi_i && in.steps > 0;
    for (int n : in.cells) valid = valid && (in.spatial ? n == 0 : n > 0);
    for (double v : values) valid = valid && std::isfinite(v);
    valid = valid && in.dt > 0 && (in.spatial || in.ms > 0) && in.exchange >= 0 &&
        in.alpha >= 0 && std::isfinite(in.alpha * in.alpha) && in.gamma0 > 0 &&
        std::isfinite(in.dt * static_cast<double>(in.steps)) &&
        (in.spatial || model_io::unit(in.m0));
    for (double h : in.spacing) valid = valid && (in.spatial || h > 0);
    if (!fullmag::mpi::all_ok(comm, valid)) return false;
    std::array<double, 14> lo{}, hi{};
    checked(comm, MPI_Allreduce(values.data(), lo.data(), 14, MPI_DOUBLE, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(values.data(), hi.data(), 14, MPI_DOUBLE, MPI_MAX, comm));
    return lo == hi;
}

// MFEM's Cartesian mesh starts at zero. The magnetic cells occupy indices
// [1,n] on each axis, with one air cell on both ends.
bool make_mesh(const Input &in, int ranks, std::unique_ptr<mfem::Mesh> &mesh,
               std::vector<int> &partition, std::vector<double> &exchange,
               std::vector<double> &saturation) {
    // MFEM stores element and vertex counts as int. Bound the Cartesian
    // products before asking MFEM to allocate its replicated mesh.
    std::uint64_t cells = 1;
    std::array<double, 3> length{};
    for (int d = 0; d < 3; ++d) {
        if (in.cells[d] < 1 || in.cells[d] > std::numeric_limits<int>::max() - 2 ||
            !std::isfinite(in.spacing[d]) || in.spacing[d] <= 0.0) return false;
        const auto count = static_cast<std::uint64_t>(in.cells[d]) + 2;
        if (cells > static_cast<std::uint64_t>(std::numeric_limits<int>::max() / 6) / count)
            return false;
        cells *= count;
        length[d] = static_cast<double>(count) * in.spacing[d];
        if (!std::isfinite(length[d]) || length[d] <= 0.0) return false;
    }
    const std::uint64_t magnetic_cells = static_cast<std::uint64_t>(in.cells[0]) *
        static_cast<std::uint64_t>(in.cells[1]) * static_cast<std::uint64_t>(in.cells[2]);
    if (ranks < 1 || static_cast<std::uint64_t>(ranks) > magnetic_cells) return false;

    mesh = std::make_unique<mfem::Mesh>(mfem::Mesh::MakeCartesian3D(
        in.cells[0]+2, in.cells[1]+2, in.cells[2]+2, mfem::Element::TETRAHEDRON,
        length[0], length[1], length[2]));
    const int ne = mesh->GetNE();
    if (ne <= 0 || static_cast<std::uint64_t>(ne) != 6*cells) return false;
    partition.resize(ne);
    exchange.resize(ne);
    saturation.resize(ne);
    std::vector<int> magnetic_per_rank(static_cast<std::size_t>(ranks), 0);
    mfem::Array<int> vertices;
    for (int e = 0; e < ne; ++e) {
        if (mesh->GetElementBaseGeometry(e) != mfem::Geometry::TETRAHEDRON) return false;
        mesh->GetElementVertices(e, vertices);
        if (vertices.Size() != 4) return false;
        // Work in grid coordinates to avoid tiny SI determinants.
        double x[4][3] = {};
        for (int v = 0; v < 4; ++v) {
            if (vertices[v] < 0 || vertices[v] >= mesh->GetNV()) return false;
            for (int d = 0; d < 3; ++d) {
                x[v][d] = mesh->GetVertex(vertices[v])[d] / in.spacing[d];
                if (!std::isfinite(x[v][d])) return false;
            }
        }
        double a[3], b[3], c[3];
        for (int d = 0; d < 3; ++d) {
            a[d] = x[1][d]-x[0][d];
            b[d] = x[2][d]-x[0][d];
            c[d] = x[3][d]-x[0][d];
        }
        const double det = a[0]*(b[1]*c[2]-b[2]*c[1]) -
            a[1]*(b[0]*c[2]-b[2]*c[0]) + a[2]*(b[0]*c[1]-b[1]*c[0]);
        if (!std::isfinite(det) || det <= 0.0) return false;
        std::array<int, 3> cell{}, clamped{};
        bool magnetic = true;
        for (int d = 0; d < 3; ++d) {
            const double center = (x[0][d]+x[1][d]+x[2][d]+x[3][d]) * 0.25;
            if (!(center >= 0.0 && center < static_cast<double>(in.cells[d]+2))) return false;
            cell[d] = static_cast<int>(std::floor(center));
            magnetic = magnetic && cell[d] >= 1 && cell[d] <= in.cells[d];
            clamped[d] = std::clamp(cell[d]-1, 0, in.cells[d]-1);
        }
        // Split along x first. When there are more ranks than x cells,
        // subdivide each yz plane in deterministic order.
        std::uint64_t ordinal = static_cast<std::uint64_t>(clamped[0]);
        std::uint64_t count = static_cast<std::uint64_t>(in.cells[0]);
        if (ranks > in.cells[0]) {
            ordinal = (ordinal * static_cast<std::uint64_t>(in.cells[1]) +
                static_cast<std::uint64_t>(clamped[1])) * static_cast<std::uint64_t>(in.cells[2]) +
                static_cast<std::uint64_t>(clamped[2]);
            count = magnetic_cells;
        }
        const int owner = static_cast<int>(ordinal * static_cast<std::uint64_t>(ranks) / count);
        if (owner < 0 || owner >= ranks) return false;
        partition[e] = owner;
        exchange[e] = magnetic ? in.exchange : 0.0;
        saturation[e] = magnetic ? in.ms : 0.0;
        if (magnetic) ++magnetic_per_rank[static_cast<std::size_t>(owner)];
    }
    return std::all_of(magnetic_per_rank.begin(), magnetic_per_rank.end(),
                       [](int n) { return n > 0; });
}

using Coordinates = std::array<double, 3>;
using VertexIds = std::map<Coordinates, std::uint64_t>;

// MFEM's ParMesh constructor takes a replicated *mesh*. This temporary
// topology is discarded after partitioning. State and operators remain owned
// by true DOF on each rank. No rank evolves a replicated model.
bool load_mesh(const Input &in, int ranks, std::unique_ptr<mfem::Mesh> &mesh,
               std::vector<int> &partition, std::vector<double> &a,
               std::vector<double> &ms, VertexIds &vertex_ids) {
    if (ranks < 1 || static_cast<std::uint64_t>(ranks) > in.tets) return false;
    std::ifstream file("model.bin", std::ios::binary);
    if (!file) return false;
    auto source = std::make_unique<mfem::Mesh>(3, static_cast<int>(in.vertices),
                                               static_cast<int>(in.tets), 0, 3);
    std::vector<Coordinates> xyz(static_cast<std::size_t>(in.vertices));
    for (std::uint64_t i = 0; i < in.vertices; ++i) {
        Coordinates m{};
        if (!model_io::reals(file, xyz[i]) || !model_io::reals(file, m) ||
            !vertex_ids.emplace(xyz[i], i).second) return false;
        source->AddVertex(xyz[i].data());
    }
    std::vector<bool> used(static_cast<std::size_t>(in.vertices), false);
    std::vector<bool> magnetic(static_cast<std::size_t>(in.vertices), false);
    using Face = std::array<std::uint64_t, 3>;
    struct FaceInfo { int count; bool magnetic; int side; };
    std::map<Face, FaceInfo> faces;
    std::set<std::array<std::uint64_t, 4>> unique;
    std::vector<Coordinates> centers(static_cast<std::size_t>(in.tets));
    a.resize(static_cast<std::size_t>(in.tets));
    ms.resize(static_cast<std::size_t>(in.tets));
    for (std::uint64_t e = 0; e < in.tets; ++e) {
        std::array<std::uint64_t, 4> ids{};
        for (auto &id : ids) if (!model_io::word(file, id) || id >= in.vertices) return false;
        if (!model_io::real(file, a[e]) || !model_io::real(file, ms[e]) ||
            a[e] < 0 || a[e] > 1e-6 || ms[e] < 0 || ms[e] > 1e8 ||
            (ms[e] == 0 && a[e] != 0)) return false;
        auto sorted = ids;
        std::sort(sorted.begin(), sorted.end());
        if (std::adjacent_find(sorted.begin(), sorted.end()) != sorted.end() ||
            !unique.insert(sorted).second) return false;
        // Test in extended precision relative to one vertex. Reorient negative
        // tetrahedra without changing their original element identity.
        long double d[3][3]{};
        for (int j = 0; j < 3; ++j)
            for (int k = 0; k < 3; ++k)
                d[j][k] = static_cast<long double>(xyz[ids[j+1]][k]) - xyz[ids[0]][k];
        const long double det = d[0][0]*(d[1][1]*d[2][2]-d[1][2]*d[2][1]) -
            d[0][1]*(d[1][0]*d[2][2]-d[1][2]*d[2][0]) +
            d[0][2]*(d[1][0]*d[2][1]-d[1][1]*d[2][0]);
        if (!std::isfinite(det) || det == 0) return false;
        if (det < 0) std::swap(ids[1], ids[2]);
        int tet[4];
        for (int j = 0; j < 4; ++j) {
            tet[j] = static_cast<int>(ids[j]);
            used[ids[j]] = true;
            magnetic[ids[j]] = magnetic[ids[j]] || ms[e] > 0;
            for (int k = 0; k < 3; ++k) centers[e][k] += xyz[ids[j]][k] * 0.25;
            Face face{};
            for (int q = 0, r = 0; q < 4; ++q) if (q != j) face[r++] = ids[q];
            std::sort(face.begin(), face.end());
            // Adjacent tetrahedra must lie on opposite sides of a shared
            // face. Reject overlapping neighbors before MFEM sees the mesh.
            long double u[3], v[3], w[3];
            for (int k = 0; k < 3; ++k) {
                u[k] = static_cast<long double>(xyz[face[1]][k]) - xyz[face[0]][k];
                v[k] = static_cast<long double>(xyz[face[2]][k]) - xyz[face[0]][k];
                w[k] = static_cast<long double>(xyz[ids[j]][k]) - xyz[face[0]][k];
            }
            const long double side = u[0]*(v[1]*w[2]-v[2]*w[1]) -
                u[1]*(v[0]*w[2]-v[2]*w[0]) + u[2]*(v[0]*w[1]-v[1]*w[0]);
            if (!std::isfinite(side) || side == 0) return false;
            auto &entry = faces[face];
            const int sign = side > 0 ? 1 : -1;
            if (++entry.count > 2 || (entry.count == 2 && entry.side == sign)) return false;
            entry.side = sign;
            entry.magnetic = entry.magnetic || ms[e] > 0;
        }
        source->AddTet(tet, 1);
    }
    if (!std::all_of(used.begin(), used.end(), [](bool b) { return b; }) ||
        std::none_of(magnetic.begin(), magnetic.end(), [](bool b) { return b; })) return false;
    // The distributed Poisson operator imposes zero potential on the exterior.
    // Require a layer of explicit air at every exterior face for demag.
    if (in.demag) for (const auto &face : faces)
        if (face.second.count == 1 && face.second.magnetic) return false;
    if (!model_io::seek(file, 0)) return false;
    for (std::uint64_t i = 0; i < in.vertices; ++i) {
        Coordinates pos{}, m{};
        if (!model_io::reals(file, pos) || !model_io::reals(file, m) ||
            (magnetic[i] ? !model_io::unit(m) : !model_io::zero(m))) return false;
    }
    source->FinalizeTetMesh(1, 0, true);
    if (source->GetNE() != static_cast<int>(in.tets)) return false;
    // Spatially contiguous ordering gives deterministic ownership for any
    // input numbering. Every rank owns at least one element, including air.
    std::vector<int> order(static_cast<std::size_t>(in.tets));
    std::iota(order.begin(), order.end(), 0);
    std::sort(order.begin(), order.end(), [&](int x, int y) {
        if (centers[x] != centers[y]) return centers[x] < centers[y];
        return x < y;
    });
    partition.resize(order.size());
    for (std::size_t j = 0; j < order.size(); ++j)
        partition[order[j]] = static_cast<int>(j * static_cast<std::size_t>(ranks) / order.size());
    mesh = std::move(source);
    return true;
}

bool map_spatial_points(const VertexIds &vertex_ids, ParallelSpaces &spaces,
                        const ParallelExchange &exchange, std::vector<std::uint64_t> &ids,
                        Field &state) {
    auto &fes = spaces.scalar_space();
    auto &mesh = spaces.mesh();
    const auto &active = exchange.active_true_dofs();
    std::vector<int> index(static_cast<std::size_t>(fes.GetTrueVSize()), -1);
    ids.resize(active.size());
    std::vector<bool> seen(active.size(), false);
    for (std::size_t i = 0; i < active.size(); ++i) {
        if (active[i] < 0 || active[i] >= fes.GetTrueVSize() || index[active[i]] != -1) return false;
        index[active[i]] = static_cast<int>(i);
    }
    std::ifstream file("model.bin", std::ios::binary);
    if (!file) return false;
    mfem::Array<int> dofs;
    for (int v = 0; v < mesh.GetNV(); ++v) {
        fes.GetVertexDofs(v, dofs);
        if (dofs.Size() != 1 || dofs[0] < 0) return false;
        const int tdof = fes.GetLocalTDofNumber(dofs[0]);
        if (tdof < 0) continue;
        if (tdof >= fes.GetTrueVSize()) return false;
        const int i = index[tdof];
        if (i < 0) continue;
        const double *p = mesh.GetVertex(v);
        const auto it = vertex_ids.find(Coordinates{p[0], p[1], p[2]});
        if (it == vertex_ids.end() || seen[static_cast<std::size_t>(i)]) return false;
        Coordinates pos{}, m{};
        if (!model_io::seek(file, it->second * 48) || !model_io::reals(file, pos) ||
            !model_io::reals(file, m) || !model_io::unit(m)) return false;
        const double n = std::hypot(m[0], m[1], m[2]);
        for (int c = 0; c < 3; ++c) state[c][i] = m[c] / n;
        ids[static_cast<std::size_t>(i)] = it->second;
        seen[static_cast<std::size_t>(i)] = true;
    }
    return std::all_of(seen.begin(), seen.end(), [](bool b) { return b; });
}

// Associate owned magnetic true DOFs with the original Cartesian vertex IDs.
// The MFEM local vertex numbering and true-DOF numbering can change with rank
// count. A nonnegative local true-DOF number identifies its unique owner.
bool map_points(const Input &in, ParallelSpaces &spaces, const ParallelExchange &exchange,
                std::vector<std::uint64_t> &ids) {
    auto &fes = spaces.scalar_space();
    auto &mesh = spaces.mesh();
    const auto &active = exchange.active_true_dofs();
    std::vector<int> index(static_cast<std::size_t>(fes.GetTrueVSize()), -1);
    ids.resize(active.size());
    std::vector<bool> seen(active.size(), false);
    for (std::size_t i = 0; i < active.size(); ++i) {
        if (active[i] < 0 || active[i] >= fes.GetTrueVSize() || index[active[i]] != -1) return false;
        index[active[i]] = static_cast<int>(i);
    }
    mfem::Array<int> dofs;
    for (int v = 0; v < mesh.GetNV(); ++v) {
        fes.GetVertexDofs(v, dofs);
        if (dofs.Size() != 1 || dofs[0] < 0) return false;
        const int tdof = fes.GetLocalTDofNumber(dofs[0]);
        if (tdof < 0) continue;
        if (tdof >= fes.GetTrueVSize()) return false;
        const int i = index[tdof];
        if (i < 0) continue;
        std::array<std::uint64_t, 3> xyz{};
        for (int d = 0; d < 3; ++d) {
            const double q = mesh.GetVertex(v)[d] / in.spacing[d];
            const double nearest = std::round(q);
            const double tol = 128.0 * std::numeric_limits<double>::epsilon() *
                std::max(1.0, std::abs(q));
            // Magnetic vertices lie at grid coordinates 1 through n+1.
            if (!std::isfinite(q) || std::abs(q-nearest) > tol ||
                nearest < 1.0 || nearest > static_cast<double>(in.cells[d]+1)) return false;
            xyz[d] = static_cast<std::uint64_t>(nearest - 1.0);
        }
        if (seen[static_cast<std::size_t>(i)]) return false;
        seen[static_cast<std::size_t>(i)] = true;
        ids[static_cast<std::size_t>(i)] = xyz[0] +
            (static_cast<std::uint64_t>(in.cells[0])+1) *
            (xyz[1] + (static_cast<std::uint64_t>(in.cells[1])+1)*xyz[2]);
    }
    return !active.empty() && std::all_of(seen.begin(), seen.end(), [](bool b) { return b; });
}
} // namespace

bool solve_fem(MPI_Comm comm, const Input &in, Output &out, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    if (!same_input(comm, in)) {
        error = "invalid or inconsistent FEM input across ranks";
        return false;
    }
    int ranks = 0;
    checked(comm, MPI_Comm_size(comm, &ranks));
    std::unique_ptr<mfem::Mesh> mesh;
    std::vector<int> partition;
    std::vector<double> stiffness, saturation;
    VertexIds vertex_ids;
    bool ok = false;
    try {
        ok = in.spatial ? load_mesh(in, ranks, mesh, partition, stiffness, saturation, vertex_ids)
                        : make_mesh(in, ranks, mesh, partition, stiffness, saturation);
    } catch (const std::exception &) {
        ok = false;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid Cartesian mesh, orientation or magnetic partition";
        return false;
    }

    ParallelSpaces spaces;
    ParallelExchange exchange;
    ParallelPoisson poisson;
    if (!build_parallel_spaces(comm, *mesh, partition, stiffness, saturation, spaces, error) ||
        !exchange.initialize(comm, spaces, error) ||
        (in.demag && !poisson.initialize(comm, spaces, error))) return false;
    // The partitioned spaces own their topology and material arrays.
    mesh.reset();
    partition.clear(); stiffness.clear(); saturation.clear();
    LlgStepper exchange_stepper(exchange);
    LlgStepper demag_stepper(exchange, poisson);
    LlgStepper &stepper = in.demag ? demag_stepper : exchange_stepper;
    if (!stepper.prepare(comm, error)) return false;

    std::vector<std::uint64_t> ids;
    Field state;
    Output result{};
    try {
        if (in.spatial) {
            ids.resize(exchange.active_true_dofs().size());
            for (auto &component : state) component.SetSize(static_cast<int>(ids.size()));
            ok = map_spatial_points(vertex_ids, spaces, exchange, ids, state);
            vertex_ids.clear(); // Release the replicated import index before evolution.
        } else {
            ok = map_points(in, spaces, exchange, ids);
            if (ok) {
                const int n = static_cast<int>(ids.size());
                for (int c = 0; c < 3; ++c) {
                    state[c].SetSize(n);
                    state[c] = in.m0[c];
                }
            }
        }
        if (ok) {
            result.samples.reserve(static_cast<std::size_t>(in.steps));
            result.points.reserve(ids.size());
        }
    } catch (const std::exception &) {
        ok = false;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "cannot map owned magnetic true DOFs or allocate output";
        return false;
    }
    const LlgPolicy policy{in.alpha, in.gamma0, in.field, true};
    const auto &volume = exchange.volume_weights();
    double time = 0.0;
    double next_dt = in.adaptive ? std::min(in.dt, in.dt_max) : in.dt;
    const AdaptiveLlgPolicy adaptive{{4, in.dt_min, in.dt_max, in.safety,
        in.growth_limit, in.shrink_limit}, in.atol, in.rtol, 0, 0};
    AdaptiveHistory history;
    checked(comm, MPI_Barrier(comm));
    const double start = MPI_Wtime();
    for (int step = 0; step < in.steps; ++step) {
        LlgMetrics metrics;
        const auto advance = [&](double dt, bool bounded, double &suggested) {
            if (!in.adaptive)
                return stepper.rk4(comm, state, time, dt, policy, metrics, error)
                    ? Attempt::accepted : Attempt::failed;
            const auto status = stepper.rk45(comm, state, time, dt, policy, adaptive,
                                              history, metrics, error, false, bounded);
            suggested = metrics.dt_next;
            if (status == StepResult::accepted) return Attempt::accepted;
            return status == StepResult::retry ? Attempt::retry : Attempt::failed;
        };
        if (!advance_sample(in, (step + 1) * in.dt, time, next_dt, advance, error)) return false;
        double local[4] = {}, global[4] = {};
        ok = volume.Size() == static_cast<int>(ids.size()) &&
            std::isfinite(metrics.exchange_energy) && std::isfinite(metrics.zeeman_energy) &&
            std::isfinite(metrics.demag_energy) && std::isfinite(metrics.max_torque) &&
            std::isfinite(metrics.max_unit_error) && std::isfinite(time);
        if (ok) for (int i = 0; i < volume.Size(); ++i) {
            const double w = volume[i];
            ok = ok && std::isfinite(w) && w > 0.0;
            local[3] += w;
            for (int c = 0; c < 3; ++c) local[c] += w*state[c][i];
        }
        for (double v : local) ok = ok && std::isfinite(v);
        if (!fullmag::mpi::all_ok(comm, ok)) {
            error = "non-finite FEM endpoint metrics or volume";
            return false;
        }
        checked(comm, MPI_Allreduce(local, global, 4, MPI_DOUBLE, MPI_SUM, comm));
        ok = global[3] > 0.0;
        Sample sample{};
        sample.time = time;
        sample.exchange = metrics.exchange_energy;
        sample.zeeman = metrics.zeeman_energy;
        sample.demag = metrics.demag_energy;
        sample.max_torque = metrics.max_torque;
        sample.max_unit_error = metrics.max_unit_error;
        for (int c = 0; c < 3; ++c) {
            sample.mean[c] = global[c] / global[3];
            ok = ok && std::isfinite(sample.mean[c]);
        }
        if (!fullmag::mpi::all_ok(comm, ok)) {
            error = "non-finite global FEM volume mean";
            return false;
        }
        result.samples.push_back(sample);
    }
    result.seconds = MPI_Wtime() - start;
    ok = std::isfinite(result.seconds) && result.seconds >= 0.0;
    for (std::size_t i = 0; i < ids.size(); ++i) {
        Point p{};
        p.id = ids[i];
        for (int c = 0; c < 3; ++c) {
            p.m[c] = state[c][static_cast<int>(i)];
            ok = ok && std::isfinite(p.m[c]);
        }
        result.points.push_back(p);
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "non-finite FEM final state or timing";
        return false;
    }
    out = std::move(result);
    error.clear();
    return true;
}
} // namespace fullmag::mpi::solve
