#include "exchange.hpp"
#include "halo.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <stdexcept>
#include <utility>

namespace fullmag::fdm::distributed {
namespace {
constexpr double mu0 = 4.0 * 3.14159265358979323846e-7;

void checked(MPI_Comm comm, int rc) {
    if (rc != MPI_SUCCESS) {
        MPI_Abort(comm, rc);
        std::abort();
    }
}

bool same_plan(MPI_Comm comm, const GridPlan& plan) {
    std::uint64_t dims[3], lo[3], hi[3];
    for (int d = 0; d < 3; ++d) dims[d] = static_cast<std::uint64_t>(plan.shape[d]);
    checked(comm, MPI_Allreduce(dims, lo, 3, MPI_UINT64_T, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(dims, hi, 3, MPI_UINT64_T, MPI_MAX, comm));
    double slo[3], shi[3];
    checked(comm, MPI_Allreduce(plan.spacing.data(), slo, 3, MPI_DOUBLE, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(plan.spacing.data(), shi, 3, MPI_DOUBLE, MPI_MAX, comm));
    for (int d = 0; d < 3; ++d) if (lo[d] != hi[d] || slo[d] != shi[d]) return false;
    return true;
}

// The returned value belongs to the local array or to the matching face halo.
// Missing physical neighbors have no exchange bond.
const Vec3* neighbor(const GridPartition& p, const std::vector<Vec3>& v,
                     const detail::Halo& halo, std::size_t i, int d) {
    const std::size_t nx = p.x1 - p.x0, ny = p.y1 - p.y0, nz = p.plan.shape[2];
    const std::size_t x = i % nx, y = (i / nx) % ny, z = i / (nx * ny);
    switch (d) {
    case 0:
        if (x) return &v[i - 1];
        return p.cx ? &halo.recv[0][z * ny + y] : nullptr;
    case 1:
        if (x + 1 < nx) return &v[i + 1];
        return p.cx + 1 < p.px ? &halo.recv[1][z * ny + y] : nullptr;
    case 2:
        if (y) return &v[i - nx];
        return p.cy ? &halo.recv[2][z * nx + x] : nullptr;
    case 3:
        if (y + 1 < ny) return &v[i + nx];
        return p.cy + 1 < p.py ? &halo.recv[3][z * nx + x] : nullptr;
    case 4:
        return z ? &v[i - nx * ny] : nullptr;
    default:
        return z + 1 < nz ? &v[i + nx * ny] : nullptr;
    }
}

double harmonic(double a, double b) {
    if (a == 0.0 || b == 0.0) return 0.0;
    const double lo = std::min(a, b), hi = std::max(a, b);
    return lo * (2.0 / (1.0 + lo / hi));
}
}

struct ExchangeOperator::Workspace {
    detail::Halo halo;
    std::vector<Vec3> out;
};

ExchangeOperator::~ExchangeOperator() = default;

ExchangeOperator::ExchangeOperator(GridPartition part, const std::vector<CellMaterial>& material,
                                   MPI_Comm comm)
    : part_(std::move(part)), comm_(comm) {
    int rank = -1, size = 0;
    checked(comm_, MPI_Comm_rank(comm_, &rank));
    checked(comm_, MPI_Comm_size(comm_, &size));
    bool valid = true;
    try {
        const auto canonical = build_grid_partition(part_.plan, rank, size);
        valid = part_.rank == rank && part_.size == size && part_.px == canonical.px &&
            part_.py == canonical.py && part_.cx == canonical.cx && part_.cy == canonical.cy &&
            part_.x0 == canonical.x0 && part_.x1 == canonical.x1 &&
            part_.y0 == canonical.y0 && part_.y1 == canonical.y1 &&
            material.size() == canonical.local_count();
    } catch (const std::exception&) { valid = false; }
    for (const auto& m : material) {
        // The reference treats geometric activity separately from Ms. A
        // positive exchange stiffness at Ms=0 has ambiguous field/energy
        // semantics, so the candidate rejects it explicitly.
        valid = valid && std::isfinite(m.a) && m.a >= 0.0 && std::isfinite(m.ms) && m.ms >= 0.0 &&
                !(m.active && m.ms == 0.0 && m.a > 0.0);
    }
    if (!fullmag::mpi::all_ok(comm_, valid))
        throw std::invalid_argument("invalid partition or material on an MPI rank");
    if (!same_plan(comm_, part_.plan))
        throw std::invalid_argument("inconsistent grid plan across MPI ranks");

    std::vector<Vec3> encoded;
    try {
        workspace_ = std::make_unique<Workspace>();
        workspace_->out.resize(material.size());
        material_ = material;
        weights_.resize(material.size());
        encoded.resize(material.size());
        for (std::size_t i = 0; i < material.size(); ++i)
            encoded[i] = {material[i].a, material[i].ms, material[i].active ? 1.0 : 0.0};
        valid = detail::prepare_halo(part_, encoded, workspace_->halo);
    } catch (const std::exception&) { valid = false; }
    if (!fullmag::mpi::all_ok(comm_, valid))
        throw std::runtime_error("cannot allocate material halo on an MPI rank");
    detail::begin_halo(part_, encoded, comm_, 901, workspace_->halo);
    detail::finish_halo(comm_, workspace_->halo);
    valid = true;
    for (std::size_t i = 0; i < material.size(); ++i) {
        for (int d = 0; d < 6; ++d) {
            const Vec3* nb = neighbor(part_, encoded, workspace_->halo, i, d);
            double w = 0.0;
            if (material[i].active && material[i].ms > 0.0 && nb && (*nb)[2] > 0.0 && (*nb)[1] > 0.0) {
                const double h = part_.plan.spacing[static_cast<std::size_t>(d / 2)];
                w = harmonic(material[i].a, (*nb)[0]) / (h * h);
                valid = valid && std::isfinite(w);
            }
            weights_[i][d] = w;
        }
    }
    if (!fullmag::mpi::all_ok(comm_, valid))
        throw std::invalid_argument("nonfinite exchange coefficient on an MPI rank");
}

bool ExchangeOperator::apply(const std::vector<Vec3>& m, std::uint64_t stage,
                             std::vector<Vec3>& field, double& local_energy,
                             HaloMetrics& metrics) const {
    bool valid = m.size() == part_.local_count();
    for (const auto& v : m) for (double x : v) valid = valid && std::isfinite(x);
    if (!fullmag::mpi::all_ok(comm_, valid)) return false;
    std::uint64_t lo = 0, hi = 0;
    checked(comm_, MPI_Allreduce(&stage, &lo, 1, MPI_UINT64_T, MPI_MIN, comm_));
    checked(comm_, MPI_Allreduce(&stage, &hi, 1, MPI_UINT64_T, MPI_MAX, comm_));
    if (lo != hi) return false;

    auto& halo = workspace_->halo;
    auto& out = workspace_->out;
    std::fill(out.begin(), out.end(), Vec3{});
    halo.sent_bytes = 0;
    valid = detail::prepare_halo(part_, m, halo);
    if (!fullmag::mpi::all_ok(comm_, valid)) return false;
    detail::begin_halo(part_, m, comm_, 911, halo);

    const double volume = part_.plan.spacing[0] * part_.plan.spacing[1] * part_.plan.spacing[2];
    double energy = 0.0;
    const std::size_t nx = part_.x1 - part_.x0, ny = part_.y1 - part_.y0;
    auto evaluate = [&](std::size_t i) {
        if (!material_[i].active || material_[i].ms == 0.0) return;
        for (int d = 0; d < 6; ++d) {
            const double w = weights_[i][d];
            if (w == 0.0) continue;
            const Vec3* nb = neighbor(part_, m, halo, i, d);
            if (!nb) continue;
            for (int c = 0; c < 3; ++c) {
                const double diff = (*nb)[c] - m[i][c];
                out[i][c] += (2.0 * w / (mu0 * material_[i].ms)) * diff;
                if (d % 2 == 1) energy += w * volume * diff * diff;
            }
        }
    };
    // Only cells with no remote neighbor are evaluated during communication.
    auto interior = [&](std::size_t i) {
        const std::size_t x = i % nx, y = (i / nx) % ny;
        return (!part_.cx || x > 0) && (part_.cx + 1 == part_.px || x + 1 < nx) &&
               (!part_.cy || y > 0) && (part_.cy + 1 == part_.py || y + 1 < ny);
    };
    for (std::size_t i = 0; i < m.size(); ++i) if (interior(i)) evaluate(i);
    detail::finish_halo(comm_, halo);
    for (std::size_t i = 0; i < m.size(); ++i) if (!interior(i)) evaluate(i);
    valid = std::isfinite(energy);
    for (const auto& v : out) for (double x : v) valid = valid && std::isfinite(x);
    if (!fullmag::mpi::all_ok(comm_, valid)) return false;
    HaloMetrics next{};
    next.owned_cells = m.size();
    next.sent_bytes = halo.sent_bytes;
    for (const auto& face : halo.recv) next.ghost_cells += face.size();
    bool output_ok = true;
    try { field.resize(out.size()); } catch (const std::exception&) { output_ok = false; }
    if (!fullmag::mpi::all_ok(comm_, output_ok)) return false;
    std::copy(out.begin(), out.end(), field.begin());
    local_energy = energy;
    metrics = next;
    return true;
}
bool ExchangeOperator::apply_zeeman(const std::vector<Vec3>& m, const Vec3& external,
                                    std::vector<Vec3>& field, double& local_energy) const {
    bool valid = m.size() == part_.local_count();
    for (double x : external) valid = valid && std::isfinite(x);
    for (const auto& v : m) for (double x : v) valid = valid && std::isfinite(x);
    if (!fullmag::mpi::all_ok(comm_, valid)) return false;
    double lo[3], hi[3];
    checked(comm_, MPI_Allreduce(external.data(), lo, 3, MPI_DOUBLE, MPI_MIN, comm_));
    checked(comm_, MPI_Allreduce(external.data(), hi, 3, MPI_DOUBLE, MPI_MAX, comm_));
    for (int c = 0; c < 3; ++c) if (lo[c] != hi[c]) return false;
    const double volume = part_.plan.spacing[0] * part_.plan.spacing[1] * part_.plan.spacing[2];
    double energy = 0.0;
    for (std::size_t i = 0; i < m.size(); ++i) {
        if (!material_[i].active || material_[i].ms == 0.0) continue;
        for (int c = 0; c < 3; ++c)
            energy -= mu0 * material_[i].ms * volume * m[i][c] * external[c];
    }
    valid = std::isfinite(energy);
    if (!fullmag::mpi::all_ok(comm_, valid)) return false;
    try { field.resize(m.size()); } catch (const std::exception&) { valid = false; }
    if (!fullmag::mpi::all_ok(comm_, valid)) return false;
    for (std::size_t i = 0; i < m.size(); ++i)
        field[i] = material_[i].active && material_[i].ms > 0.0 ? external : Vec3{};
    local_energy = energy;
    return true;
}

} // namespace fullmag::fdm::distributed
