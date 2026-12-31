#pragma once

#include <mpi.h>
#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <vector>

namespace fullmag::fdm::distributed {

using Vec3 = std::array<double, 3>;

// Open boundaries only. Every rank must use the same plan and a dedicated
// communicator. MPI calls must be made from the MPI initialization thread.
struct GridPlan {
    std::array<std::size_t, 3> shape;
    std::array<double, 3> spacing;
};

struct GridPartition {
    GridPlan plan;
    int rank, size, px, py, cx, cy;
    std::size_t x0, x1, y0, y1;
    std::size_t local_count() const;
    std::size_t global_id(std::size_t local) const;
};

GridPartition build_grid_partition(const GridPlan& plan, int rank, int size);

struct CellMaterial {
    double a;     // J/m, nonnegative
    double ms;    // A/m, nonnegative
    bool active;
};

struct HaloMetrics {
    std::size_t owned_cells = 0;
    std::size_t ghost_cells = 0;
    std::size_t sent_bytes = 0;
};

// Collective construction and apply. The communicator is borrowed and must
// remain valid and dedicated to this operator until all calls have completed.
// Calls on one operator are serialized and made on the MPI initialization thread.
// Energy is the rank-local contribution, with each positive face counted once.
class ExchangeOperator {
public:
    ExchangeOperator(GridPartition part, const std::vector<CellMaterial>& material,
                     MPI_Comm comm);
    ~ExchangeOperator();
    ExchangeOperator(const ExchangeOperator&) = delete;
    ExchangeOperator& operator=(const ExchangeOperator&) = delete;
    bool apply(const std::vector<Vec3>& m, std::uint64_t stage,
               std::vector<Vec3>& field, double& local_energy, HaloMetrics& metrics) const;
    const GridPartition& partition() const { return part_; }
    const std::vector<CellMaterial>& material() const { return material_; }
    MPI_Comm communicator() const { return comm_; }
    // Uniform external field in A/m. Local Zeeman energy is in joules.
    bool apply_zeeman(const std::vector<Vec3>& m, const Vec3& external,
                      std::vector<Vec3>& field, double& local_energy) const;
private:
    GridPartition part_;
    MPI_Comm comm_;
    std::vector<CellMaterial> material_;
    // For each cell, weights A_face / h^2 in -x,+x,-y,+y,-z,+z order.
    std::vector<std::array<double, 6>> weights_;
    struct Workspace;
    std::unique_ptr<Workspace> workspace_;
};

} // namespace fullmag::fdm::distributed
