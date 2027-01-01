#include "cpu/mfem/distributed/poisson.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <mfem.hpp>
#include <mpi.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <limits>
#include <string>
#include <vector>

namespace {
using namespace fullmag::fem::distributed;
constexpr double mu0 = 4e-7 * 3.14159265358979323846;

bool close(double a, double b, double rel, double abs) {
    return std::isfinite(a) && std::isfinite(b) &&
        std::abs(a-b) <= abs + rel * std::max(std::abs(a), std::abs(b));
}

double direction(int c, const mfem::Vector &x) {
    return c == 0 ? 0.6 + 0.2*x[0] :
           c == 1 ? 0.15*x[1] : -0.3 + 0.1*x[2];
}

// Serial reference evaluates the analytic source directly in physical space.
class ReferenceSource : public mfem::VectorCoefficient {
public:
    explicit ReferenceSource(const std::vector<double> &ms) : VectorCoefficient(3), ms_(ms) {}
    void Eval(mfem::Vector &v, mfem::ElementTransformation &t,
              const mfem::IntegrationPoint &ip) override {
        mfem::Vector x(3);
        t.Transform(ip, x);
        v.SetSize(3);
        for (int c = 0; c < 3; ++c) v[c] = ms_[t.ElementNo] * direction(c, x);
    }
private:
    const std::vector<double> &ms_;
};

bool serial_reference(mfem::Mesh &mesh, const std::vector<double> &ms,
                      mfem::GridFunction &u, double &energy,
                      std::array<mfem::Vector,3> &field) {
    auto &fes = *u.FESpace();
    mfem::ConstantCoefficient one(1.0);
    mfem::BilinearForm stiffness(&fes);
    stiffness.AddDomainIntegrator(new mfem::DiffusionIntegrator(one));
    stiffness.Assemble();
    ReferenceSource source(ms);
    mfem::LinearForm rhs(&fes);
    rhs.AddDomainIntegrator(new mfem::DomainLFGradIntegrator(source));
    rhs.Assemble();
    mfem::Array<int> boundary(mesh.bdr_attributes.Max()), ess;
    boundary = 1;
    fes.GetEssentialTrueDofs(boundary, ess);
    u = 0.0;
    mfem::OperatorPtr A;
    mfem::Vector X, B;
    stiffness.FormLinearSystem(ess, u, rhs, A, X, B);
    auto *sparse = dynamic_cast<mfem::SparseMatrix *>(A.Ptr());
    if (!sparse) return false;
    mfem::GSSmoother pre(*sparse);
    mfem::CGSolver cg;
    cg.SetOperator(*sparse);
    cg.SetPreconditioner(pre);
    cg.SetRelTol(1e-13);
    cg.SetAbsTol(0.0);
    cg.SetMaxIter(500);
    cg.SetPrintLevel(0);
    cg.Mult(B, X);
    if (!cg.GetConverged()) return false;
    stiffness.RecoverFEMSolution(X, rhs, u);
    energy = 0.5 * mu0 * (B * X);

    // Independent element-volume lumping, restricted to magnetic elements.
    mfem::Vector weight(fes.GetVSize());
    weight = 0.0;
    for (auto &component : field) { component.SetSize(fes.GetVSize()); component = 0.0; }
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (ms[e] == 0.0) continue;
        auto *t = mesh.GetElementTransformation(e);
        const auto &ip = mfem::Geometries.GetCenter(mfem::Geometry::TETRAHEDRON);
        t->SetIntPoint(&ip);
        mfem::Vector gradient(3);
        u.GetGradient(*t, gradient);
        const double w = ms[e] * t->Weight() / 24.0;
        mfem::Array<int> dofs;
        fes.GetElementDofs(e, dofs);
        for (int i = 0; i < dofs.Size(); ++i) {
            const int d = dofs[i];
            if (d < 0) return false;
            weight[d] += w;
            for (int c = 0; c < 3; ++c) field[c][d] -= w * gradient[c];
        }
    }
    for (int i = 0; i < weight.Size(); ++i)
        if (weight[i] > 0) for (auto &component : field) component[i] /= weight[i];
    return std::isfinite(energy) && energy > 0.0;
}

bool compare(MPI_Comm comm, bool air_rank, bool reject) {
    int rank = 0, size = 0;
    MPI_Comm_rank(comm, &rank);
    MPI_Comm_size(comm, &size);
    auto mesh = mfem::Mesh::MakeCartesian3D(4, 3, 3, mfem::Element::TETRAHEDRON,
                                            1.0, 1.0, 1.0);
    std::vector<int> partition(mesh.GetNE());
    std::vector<double> ms(mesh.GetNE()), stiffness(mesh.GetNE());
    bool ok = true;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        auto *t = mesh.GetElementTransformation(e);
        const auto &ip = mfem::Geometries.GetCenter(mfem::Geometry::TETRAHEDRON);
        mfem::Vector x(3);
        t->Transform(ip, x);
        const bool magnetic = x[0] < 0.5;
        ms[e] = magnetic ? 8e5 : 0.0;
        stiffness[e] = magnetic ? 1e-11 : 0.0;
        mesh.SetAttribute(e, magnetic ? 1 : 2);
        // In the three-rank case the last rank contains air only.
        partition[e] = air_rank && size == 3
            ? (magnetic ? (x[1] < 0.5 ? 0 : 1) : 2)
            : (x[0] < 0.5 ? 0 : size-1);
    }
    mesh.SetAttributes();
    ParallelSpaces spaces;
    std::string error;
    if (!build_parallel_spaces(comm, mesh, partition, stiffness, ms, spaces, error)) {
        if (rank == 0) std::fprintf(stderr, "Poisson spaces: %s\n", error.c_str());
        return false;
    }
    ParallelPoisson op;
    if (!op.initialize(comm, spaces, error)) {
        if (rank == 0) std::fprintf(stderr, "Poisson initialization: %s\n", error.c_str());
        return false;
    }
    std::array<mfem::Vector,3> m;
    for (int c = 0; c < 3; ++c) {
        mfem::FunctionCoefficient coeff([c](const mfem::Vector &x) { return direction(c,x); });
        mfem::ParGridFunction projected(&spaces.scalar_space());
        projected.ProjectCoefficient(coeff);
        projected.GetTrueDofs(m[c]);
    }
    PoissonResult result;
    PoissonPolicy policy;
    if (reject) {
        auto bad = m;
        if (rank == 0) {
            if (bad[0].Size()) bad[0][0] = std::numeric_limits<double>::quiet_NaN();
            else bad[0].SetSize(1);
        }
        bool accepted = op.solve_poisson_dirichlet(comm, bad, policy, result, error);
        ok = fullmag::mpi::all_ok(comm, !accepted);
        if (!ok) return false;
        auto inconsistent = policy;
        if (rank == 0) inconsistent.max_iterations += 1;
        accepted = op.solve_poisson_dirichlet(comm, m, inconsistent, result, error);
        if (!fullmag::mpi::all_ok(comm, !accepted)) return false;
        inconsistent = policy;
        if (rank == 0) inconsistent.amg_iteration_limit = 1;
        accepted = op.solve_poisson_dirichlet(comm, m, inconsistent, result, error);
        if (!fullmag::mpi::all_ok(comm, !accepted)) return false;
        // A zero source must converge without dividing by the RHS norm.
        auto zero = m;
        for (auto &component : zero) component = 0.0;
        if (!op.solve_poisson_dirichlet(comm, zero, policy, result, error)) return false;
        ok = close(result.energy, 0.0, 0.0, 1e-25) &&
             close(result.rhs_norm, 0.0, 0.0, 1e-25) &&
             close(result.residual_norm, 0.0, 0.0, 1e-25);
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
    }
    if (reject) {
        PoissonPolicy exhausted = policy;
        exhausted.max_iterations = 1;
        result.iterations = -1;
        const bool accepted = op.solve_poisson_dirichlet(comm, m, exhausted, result, error);
        if (!fullmag::mpi::all_ok(comm, !accepted && result.iterations == -1)) return false;
        // Force a real correction and compare the combined solution with serial MFEM.
        policy.amg_iteration_limit = 1;
    }
    if (!op.solve_poisson_dirichlet(comm, m, policy, result, error)) {
        if (rank == 0) std::fprintf(stderr, "Poisson solve: %s\n", error.c_str());
        return false;
    }
    mfem::H1_FECollection fec(1,3);
    mfem::FiniteElementSpace serial_space(&mesh, &fec);
    mfem::GridFunction serial_u(&serial_space);
    std::array<mfem::Vector,3> serial_h;
    double serial_energy = 0.0;
    ok = serial_reference(mesh, ms, serial_u, serial_energy, serial_h);
    ok = ok && close(result.energy, serial_energy, 2e-10, 1e-20) &&
         close(result.field_energy, result.energy, 2e-10, 1e-20) &&
         result.rhs_norm > 0 && result.residual_norm <= policy.relative_tolerance * result.rhs_norm &&
         result.iterations <= policy.max_iterations &&
         (!reject || (result.correction_iterations > 0 &&
                      result.iterations == 1 + result.correction_iterations));
    mfem::ParGridFunction potential(&spaces.potential_space());
    potential.SetFromTrueDofs(result.potential);
    std::array<mfem::ParGridFunction,3> h = {
        mfem::ParGridFunction(&spaces.scalar_space()), mfem::ParGridFunction(&spaces.scalar_space()),
        mfem::ParGridFunction(&spaces.scalar_space())};
    for (int c = 0; c < 3; ++c) h[c].SetFromTrueDofs(result.h[c]);
    bool air_potential = false;
    for (int v = 0; v < spaces.mesh().GetNV(); ++v) {
        const double *p = spaces.mesh().GetVertex(v);
        int sv = -1;
        for (int j = 0; j < mesh.GetNV(); ++j) {
            const double *q = mesh.GetVertex(j);
            if (p[0] == q[0] && p[1] == q[1] && p[2] == q[2]) { sv = j; break; }
        }
        if (sv < 0) { ok = false; continue; }
        mfem::Array<int> pd, sd;
        spaces.potential_space().GetVertexDofs(v, pd);
        serial_space.GetVertexDofs(sv, sd);
        if (pd.Size() != 1 || sd.Size() != 1) { ok = false; continue; }
        const int a = pd[0], b = sd[0];
        ok = ok && close(potential[a], serial_u[b], 2e-9, 1e-8);
        if (p[0] > 0.5 && p[0] < 1.0 && std::abs(potential[a]) > 1e-5) air_potential = true;
        for (int c = 0; c < 3; ++c)
            ok = ok && close(h[c][a], serial_h[c][b], 2e-9, 1e-7);
    }
    int local_air = air_potential ? 1 : 0, global_air = 0;
    if (MPI_Allreduce(&local_air, &global_air, 1, MPI_INT, MPI_MAX, comm) != MPI_SUCCESS) ok = false;
    ok = ok && global_air != 0;
    if (reject) {
        // A geometric change can leave topology and DOF counts unchanged.
        // Notify MFEM after modifying vertex coordinates directly.
        const long topology_sequence = spaces.mesh().GetSequence();
        const long nodes_sequence = spaces.mesh().GetNodesSequence();
        for (int v = 0; v < spaces.mesh().GetNV(); ++v) spaces.mesh().GetVertex(v)[0] *= 1.01;
        spaces.mesh().NodesUpdated();
        ok = ok && spaces.mesh().GetSequence() == topology_sequence &&
             spaces.mesh().GetNodesSequence() != nodes_sequence;
        const bool accepted = op.solve_poisson_dirichlet(comm, m, policy, result, error);
        ok = ok && !accepted;
        // Recovery can also be called directly. The old potential still has
        // the old space size, so size alone is insufficient.
        std::array<mfem::Vector,3> unchanged;
        double energy = 123.0;
        const bool recovered = recover_parallel_demag(comm, spaces, result.potential,
                                                     unchanged, energy, error);
        ok = ok && !recovered && energy == 123.0;
        for (const auto &v : unchanged) ok = ok && v.Size() == 0;
    }
    return fullmag::mpi::all_ok(comm, ok);
}
} // namespace

bool run_poisson_contract(MPI_Comm comm, bool air_rank, bool reject) {
    return compare(comm, air_rank, reject);
}
