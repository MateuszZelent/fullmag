#pragma once

#include <mfem.hpp>
#include <mpi.h>

#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem::distributed {

// Qualification import. The input mesh is replicated; the resulting ParMesh
// owns only its partition. Original element ordinals refer to the input mesh.
class ParallelSpaces {
public:
    mfem::ParMesh &mesh() const { return *mesh_; }
    mfem::ParFiniteElementSpace &scalar_space() const { return *magnetic_space_; }
    mfem::ParFiniteElementSpace &potential_space() const { return *potential_space_; }
    MPI_Comm comm() const { return comm_; }
    const std::vector<int> &element_ids() const { return element_ids_; }
    const std::vector<double> &stiffness() const { return stiffness_; }
    const std::vector<double> &saturation() const { return saturation_; }
    bool ready() const { return static_cast<bool>(magnetic_space_); }
    // Material arrays and all assembled operators belong to this mesh revision.
    bool current() const {
        return ready() && mesh_ && potential_space_ &&
            mesh_->GetSequence() == mesh_sequence_ &&
            mesh_->GetNodesSequence() == nodes_sequence_ &&
            magnetic_space_->GetSequence() == magnetic_sequence_ &&
            potential_space_->GetSequence() == potential_sequence_;
    }

private:
    friend bool build_parallel_spaces(MPI_Comm, const mfem::Mesh &,
        const std::vector<int> &, const std::vector<double> &, const std::vector<double> &,
        ParallelSpaces &, std::string &);
    MPI_Comm comm_ = MPI_COMM_NULL; // borrowed, must outlive the spaces
    long mesh_sequence_ = -1, nodes_sequence_ = -1;
    long magnetic_sequence_ = -1, potential_sequence_ = -1;
    std::unique_ptr<mfem::ParMesh> mesh_;
    std::unique_ptr<mfem::H1_FECollection> fec_;
    std::unique_ptr<mfem::ParFiniteElementSpace> magnetic_space_, potential_space_;
    std::vector<int> element_ids_;
    std::vector<double> stiffness_, saturation_;
};

bool build_parallel_spaces(MPI_Comm comm, const mfem::Mesh &mesh,
    const std::vector<int> &partition, const std::vector<double> &stiffness,
    const std::vector<double> &saturation, ParallelSpaces &out, std::string &error);

} // namespace fullmag::fem::distributed
