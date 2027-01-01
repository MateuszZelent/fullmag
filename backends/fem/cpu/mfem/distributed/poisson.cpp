#include "cpu/mfem/distributed/poisson.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <cmath>
#include <exception>
#include <limits>
#include <utility>

namespace fullmag::fem::distributed {
namespace {
constexpr double kMu0 = 4e-7 * 3.14159265358979323846;

class MagnetizationSource final : public mfem::VectorCoefficient {
public:
    MagnetizationSource(const std::array<std::unique_ptr<mfem::ParGridFunction>,3> &m,
                        const std::vector<double> &ms)
        : VectorCoefficient(3), m_(m), ms_(ms) {}
    void Eval(mfem::Vector &v, mfem::ElementTransformation &t,
              const mfem::IntegrationPoint &ip) override {
        v.SetSize(3);
        const double ms = ms_[static_cast<std::size_t>(t.ElementNo)];
        for (int c = 0; c < 3; ++c) v[c] = ms == 0 ? 0 : ms * m_[c]->GetValue(t, ip);
    }
private:
    const std::array<std::unique_ptr<mfem::ParGridFunction>,3> &m_;
    const std::vector<double> &ms_;
};

bool finite_vector(const mfem::Vector &v) {
    for (int i = 0; i < v.Size(); ++i) if (!std::isfinite(v[i])) return false;
    return true;
}

bool matching_policy(MPI_Comm comm, const PoissonPolicy &p) {
    double values[4] = {p.relative_tolerance, p.absolute_tolerance,
                        static_cast<double>(p.max_iterations),
                        static_cast<double>(p.amg_iteration_limit)};
    double lo[4], hi[4];
    const int a = MPI_Allreduce(values, lo, 4, MPI_DOUBLE, MPI_MIN, comm);
    const int b = MPI_Allreduce(values, hi, 4, MPI_DOUBLE, MPI_MAX, comm);
    return a == MPI_SUCCESS && b == MPI_SUCCESS && std::equal(lo, lo + 4, hi);
}
} // namespace

bool ParallelPoisson::ready_for(MPI_Comm comm, const ParallelSpaces *spaces) const {
    return comm != MPI_COMM_NULL && spaces_ && spaces_ == spaces && spaces_->current() && spaces_->comm() == comm &&
        matrix_ && amg_ && spaces_->mesh().GetSequence() == mesh_sequence_ &&
        spaces_->potential_space().GetSequence() == space_sequence_;
}

bool ParallelPoisson::initialize(MPI_Comm comm, ParallelSpaces &spaces, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    const bool valid = spaces.current() && spaces.comm() == comm && !spaces_ &&
        spaces.mesh().bdr_attributes.Size() > 0;
    // A partition may have no exterior boundary. Check existence globally.
    const bool local_ready = spaces.current() && spaces.comm() == comm && !spaces_;
    if (!fullmag::mpi::all_ok(comm, local_ready)) {
        error = "invalid parallel Poisson initialization"; return false;
    }
    int local_boundary = valid ? spaces.mesh().bdr_attributes.Max() : 0, max_boundary = 0;
    if (MPI_Allreduce(&local_boundary, &max_boundary, 1, MPI_INT, MPI_MAX, comm) != MPI_SUCCESS ||
        max_boundary <= 0) {
        error = "Dirichlet Poisson requires an exterior boundary"; return false;
    }
    mfem::Array<int> marker(max_boundary), essential;
    marker = 1;
    spaces.potential_space().GetEssentialTrueDofs(marker, essential);
    int count = essential.Size(), global_count = 0;
    if (MPI_Allreduce(&count, &global_count, 1, MPI_INT, MPI_SUM, comm) != MPI_SUCCESS ||
        global_count <= 0) {
        error = "Dirichlet Poisson has no essential true DOFs"; return false;
    }
    mfem::ConstantCoefficient one(1.0);
    mfem::ParBilinearForm form(&spaces.potential_space());
    form.AddDomainIntegrator(new mfem::DiffusionIntegrator(one));
    form.Assemble();
    form.Finalize();
    std::unique_ptr<mfem::HypreParMatrix> matrix(form.ParallelAssemble());
    // Eliminate only exterior true DOFs. Shared partition faces remain interior.
    std::unique_ptr<mfem::HypreParMatrix> eliminated(matrix->EliminateRowsCols(essential));
    auto amg = std::make_unique<mfem::HypreBoomerAMG>(*matrix);
    amg->SetPrintLevel(0);
    essential_ = essential;
    matrix_ = std::move(matrix);
    amg_ = std::move(amg);
    mesh_sequence_ = spaces.mesh().GetSequence();
    space_sequence_ = spaces.potential_space().GetSequence();
    spaces_ = &spaces;
    error.clear();
    return true;
}

bool ParallelPoisson::solve_poisson_dirichlet(MPI_Comm comm,
    const std::array<mfem::Vector,3> &m, const PoissonPolicy &policy,
    PoissonResult &result, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    bool ok = ready_for(comm, spaces_) &&
        std::isfinite(policy.relative_tolerance) && policy.relative_tolerance > 0 &&
        std::isfinite(policy.absolute_tolerance) && policy.absolute_tolerance >= 0 &&
        policy.max_iterations > 0 && policy.amg_iteration_limit > 0;
    if (ok) {
        const int n = spaces_->scalar_space().GetTrueVSize();
        for (const auto &v : m) ok = ok && v.Size() == n && finite_vector(v);
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid Poisson state, policy or magnetization on at least one rank"; return false;
    }
    if (!fullmag::mpi::all_ok(comm, matching_policy(comm, policy))) {
        error = "Poisson policy differs across ranks"; return false;
    }

    std::array<std::unique_ptr<mfem::ParGridFunction>,3> m_grid;
    for (int c = 0; c < 3; ++c) {
        m_grid[c] = std::make_unique<mfem::ParGridFunction>(&spaces_->scalar_space());
        m_grid[c]->SetFromTrueDofs(m[c]);
    }
    MagnetizationSource source(m_grid, spaces_->saturation());
    mfem::ParLinearForm rhs_form(&spaces_->potential_space());
    rhs_form.AddDomainIntegrator(new mfem::DomainLFGradIntegrator(source));
    rhs_form.Assemble();
    std::unique_ptr<mfem::HypreParVector> rhs(rhs_form.ParallelAssemble());
    for (int i = 0; i < essential_.Size(); ++i) (*rhs)[essential_[i]] = 0.0;

    const int n = rhs->Size();
    mfem::Vector x(n), residual(n);
    x = 0.0; // A rejected trial never changes the next initial guess.
    double local_b2 = 0.0, global_b2 = 0.0;
    for (int i = 0; i < n; ++i) local_b2 += (*rhs)[i] * (*rhs)[i];
    if (!fullmag::mpi::all_ok(comm, std::isfinite(local_b2)) ||
        MPI_Allreduce(&local_b2, &global_b2, 1, MPI_DOUBLE, MPI_SUM, comm) != MPI_SUCCESS ||
        !std::isfinite(global_b2)) {
        error = "non-finite Poisson right-hand side"; return false;
    }
    PoissonResult staged;
    staged.rhs_norm = std::sqrt(global_b2);
    const double threshold = std::max(policy.absolute_tolerance,
                                      policy.relative_tolerance * staged.rhs_norm);
    if (!std::isfinite(threshold)) {
        error = "non-finite Poisson acceptance threshold"; return false;
    }
    auto solve = [&](mfem::HypreSolver &preconditioner, const mfem::Vector &load,
                     mfem::Vector &solution, int budget, double relative_tol, int &used) {
        mfem::HyprePCG solver(comm);
        solver.SetOperator(*matrix_);
        solver.SetPreconditioner(preconditioner);
        solver.SetTol(relative_tol);
        solver.SetAbsTol(0.1 * policy.absolute_tolerance);
        solver.SetMaxIter(budget);
        solver.SetPrintLevel(0);
        HYPRE_PCGSetTwoNorm(static_cast<HYPRE_Solver>(solver), 1);
        solver.Mult(load, solution);
        int iterations = 0;
        solver.GetNumIterations(iterations);
        // Every rank must use the same remaining budget for the correction.
        if (iterations < 0 || iterations > budget) iterations = -1;
        const int counters[] = {iterations, -iterations};
        int bounds[2] = {};
        if (MPI_Allreduce(counters, bounds, 2, MPI_INT, MPI_MIN, comm) != MPI_SUCCESS ||
            bounds[0] < 0 || bounds[0] != -bounds[1]) return false;
        used = bounds[0];
        return true;
    };
    auto measure = [&]() {
        matrix_->Mult(x, residual);
        residual -= *rhs;
        double local[2] = {}, global[2] = {};
        for (int i = 0; i < n; ++i) {
            local[0] += residual[i] * residual[i];
            local[1] += x[i] * (*rhs)[i];
        }
        if (!fullmag::mpi::all_ok(comm, finite_vector(x) && finite_vector(residual) &&
                std::isfinite(local[0]) && std::isfinite(local[1])) ||
            MPI_Allreduce(local, global, 2, MPI_DOUBLE, MPI_SUM, comm) != MPI_SUCCESS) return false;
        staged.residual_norm = std::sqrt(global[0]);
        staged.energy = 0.5 * kMu0 * global[1];
        return std::isfinite(staged.residual_norm) && std::isfinite(staged.energy);
    };
    if (global_b2 > 0.0 && !solve(*amg_, *rhs, x,
            std::min(policy.max_iterations, policy.amg_iteration_limit),
            0.1 * policy.relative_tolerance, staged.iterations)) {
        error = "invalid distributed Poisson iteration count"; return false;
    }
    if (!measure()) {
        error = "non-finite Poisson solution or residual"; return false;
    }
    const int remaining = policy.max_iterations - staged.iterations;
    if (staged.residual_norm > threshold && remaining > 0) {
        // The AMG hierarchy depends on the partition. Correct the actual defect
        // using a positive diagonal scaling independent of the coarse grid.
        double load_norm = staged.residual_norm;
        if (load_norm >= staged.rhs_norm) {
            x = 0.0;
            residual = *rhs;
            load_norm = staged.rhs_norm;
        } else {
            residual *= -1.0; // b - A x
        }
        mfem::HypreDiagScale diagonal(*matrix_);
        mfem::Vector correction(n);
        correction = 0.0;
        if (!solve(diagonal, residual, correction, remaining,
                   0.1 * (threshold / load_norm), staged.correction_iterations)) {
            error = "invalid distributed Poisson correction count"; return false;
        }
        staged.iterations += staged.correction_iterations;
        x += correction;
        if (!measure()) {
            error = "non-finite Poisson correction or residual"; return false;
        }
    }
    if (staged.residual_norm > threshold) {
        error = "distributed Poisson CG failed its true residual tolerance after " +
                std::to_string(staged.iterations) + " iterations (" +
                std::to_string(staged.correction_iterations) + " correction)";
        return false;
    }
    if (staged.energy < 0.0) {
        error = "negative distributed Poisson variational energy"; return false;
    }
    staged.potential = x;
    if (!recover_parallel_demag(comm, *spaces_, staged.potential, staged.h,
                                staged.field_energy, error)) return false;
    ok = std::isfinite(staged.field_energy) &&
        std::abs(staged.field_energy - staged.energy) <=
            1e-7 * std::max(std::abs(staged.energy), std::abs(staged.field_energy)) + 1e-25;
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "distributed Poisson field and variational energies disagree"; return false;
    }
    result = std::move(staged);
    error.clear();
    return true;
}
} // namespace fullmag::fem::distributed
