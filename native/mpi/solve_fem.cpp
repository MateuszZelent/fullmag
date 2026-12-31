#include "solve.hpp"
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
    for (int n : in.cells) valid = valid && n > 0;
    for (double v : values) valid = valid && std::isfinite(v);
    valid = valid && in.dt > 0 && in.ms > 0 && in.exchange >= 0 &&
        in.alpha >= 0 && std::isfinite(in.alpha * in.alpha) && in.gamma0 > 0 &&
        std::isfinite(in.dt * static_cast<double>(in.steps)) &&
        std::abs(std::hypot(in.m0[0], in.m0[1], in.m0[2]) - 1.0) <= 1e-10;
    for (double h : in.spacing) valid = valid && h > 0;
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
    bool ok = false;
    try {
        ok = make_mesh(in, ranks, mesh, partition, stiffness, saturation);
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
    LlgStepper exchange_stepper(exchange);
    LlgStepper demag_stepper(exchange, poisson);
    LlgStepper &stepper = in.demag ? demag_stepper : exchange_stepper;
    if (!stepper.prepare(comm, error)) return false;

    std::vector<std::uint64_t> ids;
    Field state;
    Output result{};
    try {
        ok = map_points(in, spaces, exchange, ids);
        if (ok) {
            const int n = static_cast<int>(ids.size());
            for (int c = 0; c < 3; ++c) {
                state[c].SetSize(n);
                state[c] = in.m0[c];
            }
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
    checked(comm, MPI_Barrier(comm));
    const double start = MPI_Wtime();
    for (int step = 0; step < in.steps; ++step) {
        LlgMetrics metrics;
        if (!stepper.rk4(comm, state, time, in.dt, policy, metrics, error)) return false;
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
