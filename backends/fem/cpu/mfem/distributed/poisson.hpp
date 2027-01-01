#pragma once

#include "cpu/mfem/distributed/mesh.hpp"

#include <array>
#include <memory>
#include <string>

namespace fullmag::fem::distributed {

// Fixed homogeneous exterior Dirichlet conditions. All sizes are local owned
// scalar true DOFs; m and h use the full space, with zero field in air-only DOFs.
struct PoissonPolicy {
    double relative_tolerance = 1e-10;
    double absolute_tolerance = 0.0;
    int max_iterations = 500;
    int amg_iteration_limit = 64; // Remaining iterations can correct the true residual.
};

struct PoissonResult {
    mfem::Vector potential;
    std::array<mfem::Vector,3> h;
    double energy = 0.0;       // J, 0.5 mu0 b^T u
    double field_energy = 0.0; // J, 0.5 mu0 integral |grad u|^2
    double rhs_norm = 0.0;
    double residual_norm = 0.0;
    int iterations = 0; // Total across both phases.
    int correction_iterations = 0;
};

bool recover_parallel_demag(MPI_Comm comm, ParallelSpaces &spaces,
    const mfem::Vector &potential, std::array<mfem::Vector,3> &h,
    double &field_energy, std::string &error);

// Collective. Spaces and communicator must outlive the operator. Mesh changes
// invalidate the operator and its AMG hierarchy.
class ParallelPoisson {
public:
    bool initialize(MPI_Comm comm, ParallelSpaces &spaces, std::string &error);
    bool ready_for(MPI_Comm comm, const ParallelSpaces *spaces) const;
    bool solve_poisson_dirichlet(MPI_Comm comm, const std::array<mfem::Vector,3> &m,
        const PoissonPolicy &policy, PoissonResult &result, std::string &error);
private:
    ParallelSpaces *spaces_ = nullptr;
    long mesh_sequence_ = -1;
    long space_sequence_ = -1;
    mfem::Array<int> essential_;
    std::unique_ptr<mfem::HypreParMatrix> matrix_;
    std::unique_ptr<mfem::HypreBoomerAMG> amg_;
};

} // namespace fullmag::fem::distributed
