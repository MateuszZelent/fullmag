#include "cpu/mfem/distributed/poisson.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <cmath>
#include <memory>
#include <vector>

namespace fullmag::fem::distributed {
namespace {
constexpr double kMu0 = 4e-7 * 3.14159265358979323846;
class ElementValues final : public mfem::Coefficient {
public:
    explicit ElementValues(const std::vector<double> &v) : v_(v) {}
    double Eval(mfem::ElementTransformation &t, const mfem::IntegrationPoint &) override {
        return v_[static_cast<std::size_t>(t.ElementNo)];
    }
private:
    const std::vector<double> &v_;
};
} // namespace

bool recover_parallel_demag(MPI_Comm comm, ParallelSpaces &spaces,
    const mfem::Vector &potential, std::array<mfem::Vector,3> &h,
    double &field_energy, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    bool ok = spaces.current() && spaces.comm() == comm &&
        potential.Size() == spaces.potential_space().GetTrueVSize();
    if (ok) for (int i = 0; i < potential.Size(); ++i)
        if (!std::isfinite(potential[i])) ok = false;
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid potential for parallel field recovery"; return false;
    }
    mfem::ParGridFunction u(&spaces.potential_space());
    u.SetFromTrueDofs(potential);
    const int ne = spaces.mesh().GetNE();
    std::array<std::vector<double>,3> weighted;
    for (auto &v : weighted) v.resize(ne);
    double local_energy = 0.0;
    for (int e = 0; e < ne; ++e) {
        auto *t = spaces.mesh().GetElementTransformation(e);
        const auto &ip = mfem::Geometries.GetCenter(mfem::Geometry::TETRAHEDRON);
        t->SetIntPoint(&ip);
        mfem::Vector grad(3);
        u.GetGradient(*t, grad);
        const double volume = t->Weight() / 6.0;
        const double ms = spaces.saturation()[static_cast<std::size_t>(e)];
        ok = ok && std::isfinite(volume) && volume > 0;
        for (int c = 0; c < 3; ++c) {
            local_energy += volume * grad[c] * grad[c];
            weighted[c][e] = -ms * grad[c];
            ok = ok && std::isfinite(weighted[c][e]);
        }
    }
    ok = ok && std::isfinite(local_energy);
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid element gradient in parallel field recovery"; return false;
    }
    double global_energy = 0.0;
    if (MPI_Allreduce(&local_energy, &global_energy, 1, MPI_DOUBLE, MPI_SUM, comm) != MPI_SUCCESS ||
        !std::isfinite(global_energy)) {
        error = "field energy reduction failed"; return false;
    }
    ElementValues ms_coeff(spaces.saturation());
    mfem::ParLinearForm mass(&spaces.scalar_space());
    mass.AddDomainIntegrator(new mfem::DomainLFIntegrator(ms_coeff));
    mass.Assemble();
    std::unique_ptr<mfem::HypreParVector> weights(mass.ParallelAssemble());
    std::array<mfem::Vector,3> staged;
    for (int c = 0; c < 3; ++c) {
        ElementValues coeff(weighted[c]);
        mfem::ParLinearForm numerator(&spaces.scalar_space());
        numerator.AddDomainIntegrator(new mfem::DomainLFIntegrator(coeff));
        numerator.Assemble();
        std::unique_ptr<mfem::HypreParVector> values(numerator.ParallelAssemble());
        const int n = weights->Size();
        staged[c].SetSize(n);
        for (int i = 0; i < n; ++i) {
            const double w = (*weights)[i];
            ok = ok && std::isfinite(w) && w >= 0 && std::isfinite((*values)[i]);
            staged[c][i] = w > 0 ? (*values)[i] / w : 0.0;
            ok = ok && std::isfinite(staged[c][i]);
        }
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid shared magnetic field projection"; return false;
    }
    h = std::move(staged);
    field_energy = 0.5 * kMu0 * global_energy;
    error.clear();
    return true;
}
} // namespace fullmag::fem::distributed
