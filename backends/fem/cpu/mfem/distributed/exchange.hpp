#pragma once

#include "cpu/mfem/distributed/mesh.hpp"

#include <array>
#include <memory>
#include <string>

namespace fullmag::fem::distributed {

// Each component contains only owned magnetic true DOFs, in the order
// returned by active_true_dofs(). Air-only true DOFs are excluded.
class ParallelExchange {
public:
    bool initialize(MPI_Comm comm, ParallelSpaces &spaces, std::string &error);
    // A changed mesh or space invalidates the assembled stiffness and mass.
    bool ready(MPI_Comm comm) const;
    ParallelSpaces *spaces() const { return spaces_; }
    const std::vector<int> &active_true_dofs() const { return active_; }
    const mfem::Vector &magnetic_weights() const { return mass_; }
    const mfem::Vector &volume_weights() const { return volume_; }
    bool apply(MPI_Comm comm, const std::array<mfem::Vector, 3> &m,
               std::array<mfem::Vector, 3> &h, double &energy, std::string &error);
private:
    ParallelSpaces *spaces_ = nullptr; // borrowed
    long mesh_sequence_ = -1, space_sequence_ = -1;
    std::unique_ptr<mfem::HypreParMatrix> stiffness_;
    std::vector<int> active_;
    mfem::Vector mass_, volume_, input_, work_;
};
} // namespace fullmag::fem::distributed
