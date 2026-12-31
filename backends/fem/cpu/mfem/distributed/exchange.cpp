#include "cpu/mfem/distributed/exchange.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <cmath>
#include <memory>

namespace fullmag::fem::distributed {
namespace {
constexpr double kMu0 = 4e-7 * 3.14159265358979323846;

class ElementCoefficient final : public mfem::Coefficient {
public:
    explicit ElementCoefficient(const std::vector<double> &values) : values_(values) {}
    double Eval(mfem::ElementTransformation &t, const mfem::IntegrationPoint &) override {
        return values_[static_cast<std::size_t>(t.ElementNo)];
    }
private:
    const std::vector<double> &values_;
};
} // namespace

bool ParallelExchange::ready(MPI_Comm comm) const {
    return comm != MPI_COMM_NULL && spaces_ && spaces_->current() && spaces_->comm() == comm && stiffness_ &&
        spaces_->mesh().GetSequence() == mesh_sequence_ &&
        spaces_->scalar_space().GetSequence() == space_sequence_;
}

bool ParallelExchange::initialize(MPI_Comm comm, ParallelSpaces &spaces, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    const bool valid = spaces.current() && spaces.comm() == comm && !spaces_ &&
        spaces.stiffness().size() == static_cast<std::size_t>(spaces.mesh().GetNE()) &&
        spaces.saturation().size() == spaces.stiffness().size();
    if (!fullmag::mpi::all_ok(comm, valid)) {
        error = "invalid parallel exchange initialization"; return false;
    }
    std::vector<double> magnetic_volume(spaces.saturation().size());
    for (std::size_t i = 0; i < magnetic_volume.size(); ++i)
        magnetic_volume[i] = spaces.saturation()[i] > 0 ? 1.0 : 0.0;
    ElementCoefficient a(spaces.stiffness()), ms(spaces.saturation()), volume_coeff(magnetic_volume);
    mfem::ParBilinearForm k(&spaces.scalar_space());
    k.AddDomainIntegrator(new mfem::DiffusionIntegrator(a));
    k.Assemble(); k.Finalize();
    std::unique_ptr<mfem::HypreParMatrix> matrix(k.ParallelAssemble());
    mfem::ParLinearForm w(&spaces.scalar_space());
    w.AddDomainIntegrator(new mfem::DomainLFIntegrator(ms));
    w.Assemble();
    std::unique_ptr<mfem::HypreParVector> lumped(w.ParallelAssemble());
    mfem::ParLinearForm v(&spaces.scalar_space());
    v.AddDomainIntegrator(new mfem::DomainLFIntegrator(volume_coeff));
    v.Assemble();
    std::unique_ptr<mfem::HypreParVector> volumes(v.ParallelAssemble());
    const int n = spaces.scalar_space().GetTrueVSize();
    bool ok = matrix && lumped && volumes && matrix->Height() == n &&
        lumped->Size() == n && volumes->Size() == n;
    if (ok) for (int i = 0; i < n; ++i)
        if (!std::isfinite((*lumped)[i]) || (*lumped)[i] < 0 ||
            !std::isfinite((*volumes)[i]) || (*volumes)[i] < 0 ||
            (((*lumped)[i] > 0) != ((*volumes)[i] > 0))) { ok = false; break; }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid assembled exchange stiffness or magnetic mass"; return false;
    }
    active_.clear();
    for (int i = 0; i < n; ++i) if ((*lumped)[i] > 0) active_.push_back(i);
    mass_.SetSize(static_cast<int>(active_.size()));
    volume_.SetSize(mass_.Size());
    for (int i = 0; i < mass_.Size(); ++i) {
        mass_[i] = (*lumped)[active_[i]];
        volume_[i] = (*volumes)[active_[i]];
    }
    input_.SetSize(n);
    work_.SetSize(n);
    stiffness_ = std::move(matrix);
    mesh_sequence_ = spaces.mesh().GetSequence();
    space_sequence_ = spaces.scalar_space().GetSequence();
    spaces_ = &spaces;
    error.clear();
    return true;
}

bool ParallelExchange::apply(MPI_Comm comm, const std::array<mfem::Vector, 3> &m,
    std::array<mfem::Vector, 3> &h, double &energy, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    const int n = mass_.Size();
    bool ok = ready(comm);
    for (const auto &component : m) {
        if (component.Size() != n) { ok = false; continue; }
        for (int i = 0; i < n; ++i)
            if (!std::isfinite(component[i])) { ok = false; break; }
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid true-DOF magnetization on at least one rank"; return false;
    }
    double local_energy = 0;
    for (int c = 0; c < 3; ++c) {
        input_ = 0.0;
        for (int i = 0; i < n; ++i) input_[active_[i]] = m[c][i];
        stiffness_->Mult(input_, work_); // Hypre exchanges off-rank true DOFs.
        h[c].SetSize(n);
        for (int i = 0; i < n; ++i) {
            const double ki = work_[active_[i]];
            local_energy += m[c][i] * ki;
            h[c][i] = -(2.0 / kMu0) * ki / mass_[i];
            if (!std::isfinite(h[c][i])) ok = false;
        }
    }
    ok = ok && std::isfinite(local_energy);
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "non-finite distributed exchange result"; return false;
    }
    const int rc = MPI_Allreduce(&local_energy, &energy, 1, MPI_DOUBLE, MPI_SUM, comm);
    if (rc != MPI_SUCCESS || !std::isfinite(energy)) {
        error = "exchange energy reduction failed"; return false;
    }
    error.clear();
    return true;
}
} // namespace fullmag::fem::distributed
