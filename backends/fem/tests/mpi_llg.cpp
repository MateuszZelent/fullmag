#include "cpu/mfem/distributed/llg.hpp"
#include <memory>
#include "fullmag_mpi_consensus.hpp"

#include <mfem.hpp>
#include <mpi.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <limits>
#include <string>
#include <stdexcept>
#include <vector>

namespace {
using namespace fullmag::fem::distributed;
using Field = std::array<mfem::Vector,3>;
constexpr double mu0 = 4e-7 * 3.14159265358979323846;
constexpr double length = 1e-8;

bool close(double a, double b, double rel, double abs) {
    return std::isfinite(a) && std::isfinite(b) &&
        std::abs(a-b) <= abs + rel * std::max(std::abs(a), std::abs(b));
}

double direction(int c, const mfem::Vector &x) {
    const double theta = 0.25*x[0]/length + 0.13*x[1]/length + 0.07*x[2]/length;
    return c == 0 ? std::cos(theta) : c == 1 ? std::sin(theta) : 0.0;
}

void cross(const double a[3], const double b[3], double out[3]) {
    out[0] = a[1]*b[2]-a[2]*b[1];
    out[1] = a[2]*b[0]-a[0]*b[2];
    out[2] = a[0]*b[1]-a[1]*b[0];
}

mfem::Vector coefficients(const std::vector<double> &values) {
    mfem::Vector result(static_cast<int>(values.size()));
    for (int i = 0; i < result.Size(); ++i) result[i] = values[i];
    return result;
}

// Serial reference source and element-gradient projection. This uses the
// serial mesh and assembled serial system independently of the MPI operator.
class SerialSource final : public mfem::VectorCoefficient {
public:
    SerialSource(const std::array<std::unique_ptr<mfem::GridFunction>,3> &m,
                 const mfem::Vector &ms, const mfem::Mesh &mesh)
        : VectorCoefficient(3), m_(m), ms_(ms), mesh_(mesh) {}
    void Eval(mfem::Vector &v, mfem::ElementTransformation &t,
              const mfem::IntegrationPoint &ip) override {
        v.SetSize(3);
        const double ms = ms_[mesh_.GetAttribute(t.ElementNo)-1];
        for (int c = 0; c < 3; ++c) v[c] = ms * m_[c]->GetValue(t, ip);
    }
private:
    const std::array<std::unique_ptr<mfem::GridFunction>,3> &m_;
    const mfem::Vector &ms_;
    const mfem::Mesh &mesh_;
};

// Independent serial stiffness and lumped mass assembly, with a deliberately
// frozen second-stage field option to detect missing stage refreshes.
class SerialReference {
public:
    SerialReference(mfem::Mesh &mesh, const std::vector<double> &a,
                    const std::vector<double> &ms, mfem::FiniteElementSpace &fes)
        : a_values_(coefficients(a)), ms_values_(coefficients(ms)),
          a_coeff_(a_values_), ms_coeff_(ms_values_), stiffness_(&fes), mass_(&fes),
          mesh_(mesh), fes_(fes) {
        // Element attributes are assigned unique ordinals in the fixture.
        (void)mesh;
        stiffness_.AddDomainIntegrator(new mfem::DiffusionIntegrator(a_coeff_));
        stiffness_.Assemble(); stiffness_.Finalize();
        mass_.AddDomainIntegrator(new mfem::DomainLFIntegrator(ms_coeff_));
        mass_.Assemble();
    }
    bool magnetic(int dof) const { return mass_[dof] > 0.0; }
    double magnetic_mass(int dof) const { return mass_[dof]; }
    Field demag(const Field &m) {
        std::array<std::unique_ptr<mfem::GridFunction>,3> grid;
        for (int c = 0; c < 3; ++c) {
            grid[c] = std::make_unique<mfem::GridFunction>(&fes_);
            static_cast<mfem::Vector &>(*grid[c]) = m[c];
        }
        SerialSource source(grid, ms_values_, mesh_);
        mfem::ConstantCoefficient one(1.0);
        mfem::BilinearForm stiffness(&fes_);
        stiffness.AddDomainIntegrator(new mfem::DiffusionIntegrator(one));
        stiffness.Assemble();
        mfem::LinearForm rhs(&fes_);
        rhs.AddDomainIntegrator(new mfem::DomainLFGradIntegrator(source));
        rhs.Assemble();
        mfem::Array<int> boundary(mesh_.bdr_attributes.Max()), essential;
        boundary = 1;
        fes_.GetEssentialTrueDofs(boundary, essential);
        mfem::GridFunction u(&fes_);
        u = 0.0;
        mfem::OperatorPtr matrix;
        mfem::Vector x, b;
        stiffness.FormLinearSystem(essential, u, rhs, matrix, x, b);
        auto *sparse = dynamic_cast<mfem::SparseMatrix *>(matrix.Ptr());
        if (!sparse) throw std::runtime_error("serial Poisson matrix unavailable");
        mfem::GSSmoother pre(*sparse);
        mfem::CGSolver cg;
        cg.SetOperator(*sparse); cg.SetPreconditioner(pre);
        cg.SetRelTol(1e-13); cg.SetAbsTol(0); cg.SetMaxIter(500); cg.SetPrintLevel(0);
        cg.Mult(b, x);
        if (!cg.GetConverged()) throw std::runtime_error("serial Poisson failed");
        stiffness.RecoverFEMSolution(x, rhs, u);
        Field h;
        mfem::Vector weight(fes_.GetVSize()); weight = 0.0;
        for (auto &v : h) { v.SetSize(fes_.GetVSize()); v = 0.0; }
        for (int e = 0; e < mesh_.GetNE(); ++e) {
            const double ms = ms_values_[mesh_.GetAttribute(e)-1];
            if (ms == 0) continue;
            auto *t = mesh_.GetElementTransformation(e);
            const auto &ip = mfem::Geometries.GetCenter(mfem::Geometry::TETRAHEDRON);
            t->SetIntPoint(&ip);
            mfem::Vector grad(3); u.GetGradient(*t, grad);
            const double w = ms * t->Weight() / 24.0;
            mfem::Array<int> dofs; fes_.GetElementDofs(e, dofs);
            for (int j = 0; j < dofs.Size(); ++j) {
                const int d = dofs[j]; weight[d] += w;
                for (int c = 0; c < 3; ++c) h[c][d] -= w * grad[c];
            }
        }
        for (int i = 0; i < weight.Size(); ++i)
            if (weight[i] > 0) for (auto &v : h) v[i] /= weight[i];
        return h;
    }
    void rhs(const Field &m, const LlgPolicy &p, Field &k, const Field *frozen = nullptr,
             bool with_demag = false, bool freeze_demag = false) {
        const int n = mass_.Size();
        Field hd;
        if (with_demag) hd = demag(freeze_demag && frozen ? *frozen : m);
        Field km;
        for (int c = 0; c < 3; ++c) {
            km[c].SetSize(n);
            stiffness_.Mult(frozen && !freeze_demag ? (*frozen)[c] : m[c], km[c]);
            k[c].SetSize(n); k[c] = 0.0;
        }
        for (int i = 0; i < n; ++i) {
            if (mass_[i] <= 0) continue;
            double v[3], h[3], mxh[3], damp[3];
            for (int c = 0; c < 3; ++c) {
                v[c] = m[c][i];
                h[c] = -2.0 * km[c][i] / (mu0 * mass_[i]) + p.external[c] +
                    (with_demag ? hd[c][i] : 0.0);
            }
            cross(v,h,mxh); cross(v,mxh,damp);
            for (int c = 0; c < 3; ++c)
                k[c][i] = -p.gamma0 / (1+p.alpha*p.alpha) *
                    ((p.precession ? mxh[c] : 0.0) + p.alpha*damp[c]);
        }
    }
    Field step(const Field &start, const LlgPolicy &p, double dt, bool stale, bool with_demag) {
        const int n = mass_.Size();
        Field k[4], stage = start, out = start;
        const double factors[3] = {0.5, 0.5, 1.0};
        for (int s = 0; s < 4; ++s) {
            rhs(stage, p, k[s], stale && s == 1 ? &start : nullptr,
                with_demag, stale && s == 1 && with_demag);
            if (s == 3) break;
            for (int i = 0; i < n; ++i) {
                if (mass_[i] <= 0) continue;
                double norm2 = 0.0;
                for (int c = 0; c < 3; ++c) {
                    stage[c][i] = start[c][i] + dt*factors[s]*k[s][c][i];
                    norm2 += stage[c][i]*stage[c][i];
                }
                for (int c = 0; c < 3; ++c) stage[c][i] /= std::sqrt(norm2);
            }
        }
        for (int i = 0; i < n; ++i) {
            if (mass_[i] <= 0) continue;
            double norm2 = 0.0;
            for (int c = 0; c < 3; ++c) {
                out[c][i] = start[c][i] + dt/6.0 *
                    (k[0][c][i]+2*k[1][c][i]+2*k[2][c][i]+k[3][c][i]);
                norm2 += out[c][i]*out[c][i];
            }
            for (int c = 0; c < 3; ++c) out[c][i] /= std::sqrt(norm2);
        }
        return out;
    }
private:
    mfem::Vector a_values_, ms_values_;
    mfem::PWConstCoefficient a_coeff_, ms_coeff_;
    mfem::BilinearForm stiffness_;
    mfem::LinearForm mass_;
    mfem::Mesh &mesh_;
    mfem::FiniteElementSpace &fes_;
};

// Independent fixed-state check: uniform m has zero exchange field, and
// the oblique applied field gives a nonzero Zeeman energy and torque.
bool evaluate_contract(MPI_Comm comm, LlgStepper &stepper, const Field &shape) {
    int rank = 0;
    MPI_Comm_rank(comm, &rank);
    Field fixed = shape, output = shape;
    for (int c = 0; c < 3; ++c) {
        fixed[c] = c == 0 ? 1.0 : 0.0;
        output[c] = -17.0;
    }
    const Field original = fixed;
    const LlgPolicy policy{0.1, 2.211e5, {3000.0, 0.0, 4000.0}, true};
    LlgMetrics metrics;
    std::string error;
    bool ok = stepper.evaluate(comm, fixed, policy, output, metrics, error);
    const double expected_zeeman = -mu0 * 8e5 * (0.75 * length * length * length) * 3000.0;
    ok = ok && close(metrics.exchange_energy, 0.0, 0.0, 1e-30) &&
        close(metrics.zeeman_energy, expected_zeeman, 2e-12, 1e-32) &&
        metrics.demag_energy == 0.0 && close(metrics.max_torque, 4000.0, 1e-9, 1e-6) &&
        metrics.max_unit_error == 0.0;
    const double expected_h[3] = {3000.0, 0.0, 4000.0};
    for (int c = 0; c < 3; ++c)
        for (int i = 0; i < fixed[c].Size(); ++i)
            ok = ok && fixed[c][i] == original[c][i] &&
                close(output[c][i], expected_h[c], 1e-12, 1e-6);
    // Every rank participates even when only one rank has invalid data.
    for (auto &v : output) v = -17.0;
    metrics.exchange_energy = 27.0;
    metrics.max_torque = 28.0;
    Field invalid = fixed;
    if (rank == 0 && invalid[0].Size() > 0)
        invalid[0][0] = std::numeric_limits<double>::quiet_NaN();
    const bool bad_state = stepper.evaluate(comm, invalid, policy, output, metrics, error);
    ok = ok && !bad_state && metrics.exchange_energy == 27.0 && metrics.max_torque == 28.0;
    for (const auto &v : output)
        for (int i = 0; i < v.Size(); ++i) ok = ok && v[i] == -17.0;
    Field wrong_size = output;
    if (rank == 0) wrong_size[0].SetSize(wrong_size[0].Size() + 1);
    const bool bad_size = stepper.evaluate(comm, fixed, policy, wrong_size, metrics, error);
    ok = ok && !bad_size && metrics.exchange_energy == 27.0 && metrics.max_torque == 28.0;
    // Aliasing must never allow an output write to mutate the input.
    Field &alias = rank == 0 ? fixed : output;
    const bool bad_alias = stepper.evaluate(comm, fixed, policy, alias, metrics, error);
    ok = ok && !bad_alias && metrics.exchange_energy == 27.0 && metrics.max_torque == 28.0;
    for (int c = 0; c < 3; ++c)
        for (int i = 0; i < fixed[c].Size(); ++i)
            ok = ok && fixed[c][i] == original[c][i] && output[c][i] == -17.0;
    auto inconsistent = policy;
    if (rank == 0) inconsistent.external[0] += 1.0;
    const bool bad_policy = stepper.evaluate(comm, fixed, inconsistent, output, metrics, error);
    ok = ok && !bad_policy && metrics.exchange_energy == 27.0 && metrics.max_torque == 28.0;
    return fullmag::mpi::all_ok(comm, ok);
}

// Compare the fixed-state demag field and energy to independently assembled
// serial MFEM for a uniform magnet, where the exchange contribution vanishes.
bool evaluate_demag_contract(MPI_Comm comm, LlgStepper &stepper, const Field &shape,
    SerialReference &serial, mfem::Mesh &mesh, mfem::FiniteElementSpace &serial_space,
    ParallelSpaces &spaces, const ParallelExchange &exchange) {
    Field fixed = shape, output = shape, serial_m;
    const int n = serial_space.GetVSize();
    for (int c = 0; c < 3; ++c) {
        fixed[c] = c == 0 ? 1.0 : 0.0;
        serial_m[c].SetSize(n);
        serial_m[c] = c == 0 ? 1.0 : 0.0;
    }
    const Field original = fixed;
    const LlgPolicy policy{0.1, 2.211e5, {3000.0, 0.0, 4000.0}, true};
    LlgMetrics metrics;
    std::string error;
    if (!stepper.evaluate(comm, fixed, policy, output, metrics, error)) return false;
    const Field hd = serial.demag(serial_m);
    double expected_energy = 0.0, expected_torque = 0.0;
    for (int i = 0; i < n; ++i) {
        if (!serial.magnetic(i)) continue;
        expected_energy -= 0.5 * mu0 * serial.magnetic_mass(i) * hd[0][i];
        expected_torque = std::max(expected_torque,
            std::hypot(hd[1][i], hd[2][i] + policy.external[2]));
    }
    bool ok = close(metrics.demag_energy, expected_energy, 2e-8, 1e-34) &&
        close(metrics.max_torque, expected_torque, 2e-8, 1e-4) &&
        close(metrics.exchange_energy, 0.0, 0.0, 1e-30) &&
        close(metrics.zeeman_energy, -mu0 * 8e5 * (0.75 * length * length * length) * 3000.0,
            2e-12, 1e-32);
    const auto &active = exchange.active_true_dofs();
    for (int c = 0; c < 3; ++c) {
        mfem::Vector full(spaces.scalar_space().GetTrueVSize());
        full = 0.0;
        for (int i = 0; i < output[c].Size(); ++i) {
            full[active[i]] = output[c][i];
            ok = ok && fixed[c][i] == original[c][i];
        }
        mfem::ParGridFunction field(&spaces.scalar_space());
        field.SetFromTrueDofs(full);
        for (int v = 0; v < spaces.mesh().GetNV(); ++v) {
            const double *x = spaces.mesh().GetVertex(v);
            int sv = -1;
            for (int j = 0; j < mesh.GetNV(); ++j) {
                const double *y = mesh.GetVertex(j);
                if (x[0] == y[0] && x[1] == y[1] && x[2] == y[2]) { sv = j; break; }
            }
            mfem::Array<int> pd, sd;
            if (sv < 0) { ok = false; continue; }
            spaces.scalar_space().GetVertexDofs(v, pd); serial_space.GetVertexDofs(sv, sd);
            if (pd.Size() != 1 || sd.Size() != 1) { ok = false; continue; }
            if (!serial.magnetic(sd[0])) continue;
            ok = ok && close(field[pd[0]], hd[c][sd[0]] + policy.external[c], 2e-8, 1e-4);
        }
    }
    return fullmag::mpi::all_ok(comm, ok);
}

bool compare(MPI_Comm comm, bool air_rank, bool reject, bool with_demag, int mode) {
    int rank = 0, size = 0;
    MPI_Comm_rank(comm, &rank); MPI_Comm_size(comm, &size);
    auto mesh = mfem::Mesh::MakeCartesian3D(4,3,3,mfem::Element::TETRAHEDRON,
                                            length,length,length);
    std::vector<int> partition(mesh.GetNE());
    std::vector<double> a(mesh.GetNE()), ms(mesh.GetNE());
    for (int e = 0; e < mesh.GetNE(); ++e) {
        auto *t = mesh.GetElementTransformation(e);
        mfem::Vector x(3);
        t->Transform(mfem::Geometries.GetCenter(mfem::Geometry::TETRAHEDRON), x);
        const bool magnetic = mode == 2 || x[0] < 0.75*length;
        a[e] = magnetic && mode != 2 ? 1.3e-11 : 0.0;
        ms[e] = magnetic ? 8e5 : 0.0;
        mesh.SetAttribute(e, e+1); // serial coefficient reference
        partition[e] = air_rank && size == 3
            ? (!magnetic ? 2 : x[0] < 0.5*length ? 0 : 1)
            : (x[0] < 0.5*length ? 0 : size-1);
    }
    mesh.SetAttributes();
    ParallelSpaces spaces;
    std::string error;
    if (!build_parallel_spaces(comm, mesh, partition, a, ms, spaces, error)) return false;
    ParallelExchange exchange;
    if (!exchange.initialize(comm, spaces, error)) return false;
    ParallelPoisson poisson;
    if (with_demag && !poisson.initialize(comm, spaces, error)) return false;
    PoissonPolicy poisson_policy;
    poisson_policy.relative_tolerance = 1e-12;
    std::unique_ptr<LlgStepper> stepper;
    if (with_demag) stepper = std::make_unique<LlgStepper>(exchange, poisson, poisson_policy);
    else stepper = std::make_unique<LlgStepper>(exchange);
    if (reject && with_demag) {
        // One rank lacks a prepared exchange operator. Preparation must
        // reject on every rank before accessing its unbound spaces.
        ParallelExchange uninitialized;
        ParallelExchange &selected = rank == 0 ? uninitialized : exchange;
        LlgStepper invalid(selected, poisson, poisson_policy);
        const bool accepted = invalid.prepare(comm, error);
        if (!fullmag::mpi::all_ok(comm, !accepted)) return false;
    }
    if (!stepper->prepare(comm, error)) return false;
    mfem::H1_FECollection fec(1,3);
    mfem::FiniteElementSpace serial_space(&mesh, &fec);
    SerialReference serial(mesh, a, ms, serial_space);
    Field initial, local;
    for (int c = 0; c < 3; ++c) {
        mfem::FunctionCoefficient coeff([c, mode](const mfem::Vector &x) {
            return mode == 2 ? (c == 0 ? 1.0 : 0.0) : direction(c,x);
        });
        mfem::GridFunction s(&serial_space);
        s.ProjectCoefficient(coeff);
        initial[c] = s;
        mfem::ParGridFunction p(&spaces.scalar_space());
        p.ProjectCoefficient(coeff);
        mfem::Vector full;
        p.GetTrueDofs(full);
        const auto &active = exchange.active_true_dofs();
        local[c].SetSize(static_cast<int>(active.size()));
        for (int i = 0; i < local[c].Size(); ++i) local[c][i] = full[active[i]];
    }
    if (!with_demag && mode == 0 && !evaluate_contract(comm, *stepper, local)) return false;
    if (with_demag && mode == 0 && !evaluate_demag_contract(comm, *stepper, local,
            serial, mesh, serial_space, spaces, exchange)) return false;
    const LlgPolicy policy{mode == 2 ? 0.0 : 0.1, 2.211e5, {0.0,0.0,1e4}, true};
    const double dt = mode == 1 ? 1e-15 : 1e-13;
    double time = 0.0;
    LlgMetrics metrics;
    bool ok = true;
    if (reject) {
        if (with_demag) {
            // A bad policy on one rank must reject collectively without changing
            // the accepted state or time, and a subsequent valid step must work.
            auto invalid_policy = poisson_policy;
            if (rank == 0) invalid_policy.max_iterations = 0;
            LlgStepper invalid_stepper(exchange, poisson, invalid_policy);
            if (!invalid_stepper.prepare(comm, error)) return false;
            Field output = local;
            for (auto &v : output) v = -17.0;
            LlgMetrics untouched;
            untouched.demag_energy = 27.0;
            const bool evaluated = invalid_stepper.evaluate(comm, local, policy, output, untouched, error);
            ok = !evaluated && untouched.demag_energy == 27.0;
            for (const auto &v : output)
                for (int i = 0; i < v.Size(); ++i) ok = ok && v[i] == -17.0;
            if (!fullmag::mpi::all_ok(comm, ok)) return false;
            auto unchanged = local;
            const bool accepted = invalid_stepper.rk4(comm, unchanged, time, dt, policy, metrics, error);
            ok = !accepted && time == 0.0;
            for (int c = 0; c < 3; ++c)
                for (int i = 0; i < local[c].Size(); ++i)
                    ok = ok && unchanged[c][i] == local[c][i];
            if (!fullmag::mpi::all_ok(comm, ok)) return false;
        }
        auto bad = local;
        if (rank == 0 && bad[0].Size()) bad[0][0] = std::numeric_limits<double>::quiet_NaN();
        const bool accepted = stepper->rk4(comm, bad, time, dt, policy, metrics, error);
        ok = !accepted && time == 0.0 &&
             (rank != 0 || !bad[0].Size() || std::isnan(bad[0][0]));
        auto inconsistent = policy;
        if (rank == 0) inconsistent.alpha += 0.01;
        auto unchanged = local;
        const bool mismatch = stepper->rk4(comm, unchanged, time, dt, inconsistent, metrics, error);
        ok = ok && !mismatch && time == 0.0;
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
    }
    const int steps = mode == 0 ? 1 : 100;
    Field expected = initial;
    if (mode == 2) {
        // Uniform undamped precession around +z has an exact rotation.
        const double angle = policy.gamma0 * policy.external[2] * dt * steps;
        for (int i = 0; i < serial_space.GetVSize(); ++i) {
            expected[0][i] = std::cos(angle);
            expected[1][i] = std::sin(angle);
            expected[2][i] = 0.0;
        }
    } else {
        if (mode == 0) {
            const auto one_step = serial.step(initial, policy, dt, false, with_demag);
            const auto stale = serial.step(initial, policy, dt, true, with_demag);
            double stale_difference = 0.0;
            for (int c = 0; c < 3; ++c)
                for (int i = 0; i < one_step[c].Size(); ++i)
                    stale_difference = std::max(stale_difference, std::abs(one_step[c][i]-stale[c][i]));
            ok = stale_difference > 1e-14;
            expected = one_step;
        } else {
            for (int i = 0; i < steps; ++i) expected = serial.step(expected, policy, dt, false, with_demag);
        }
    }
    for (int i = 0; i < steps; ++i)
        if (!stepper->rk4(comm, local, time, dt, policy, metrics, error)) return false;
    ok = ok && close(time, dt*steps, 1e-14, 0.0) && std::isfinite(metrics.exchange_energy) &&
         std::isfinite(metrics.zeeman_energy) && metrics.max_unit_error < 1e-12 &&
         (with_demag ? metrics.demag_energy > 0.0 : metrics.demag_energy == 0.0);
    Field full;
    const auto &active = exchange.active_true_dofs();
    for (int c = 0; c < 3; ++c) {
        full[c].SetSize(spaces.scalar_space().GetTrueVSize()); full[c] = 0.0;
        for (int i = 0; i < local[c].Size(); ++i) full[c][active[i]] = local[c][i];
        mfem::ParGridFunction p(&spaces.scalar_space());
        p.SetFromTrueDofs(full[c]);
        for (int v = 0; v < spaces.mesh().GetNV(); ++v) {
            const double *x = spaces.mesh().GetVertex(v);
            int sv = -1;
            for (int j = 0; j < mesh.GetNV(); ++j) {
                const double *y = mesh.GetVertex(j);
                if (x[0] == y[0] && x[1] == y[1] && x[2] == y[2]) { sv = j; break; }
            }
            mfem::Array<int> pd, sd;
            if (sv < 0) { ok = false; continue; }
            spaces.scalar_space().GetVertexDofs(v, pd); serial_space.GetVertexDofs(sv, sd);
            if (pd.Size() != 1 || sd.Size() != 1) { ok = false; continue; }
            // Air-only nodes have no magnetic state and are omitted.
            if (!serial.magnetic(sd[0])) continue;
            ok = ok && close(p[pd[0]], expected[c][sd[0]], 2e-11, 2e-12);
        }
    }
    return fullmag::mpi::all_ok(comm, ok);
}
} // namespace

bool run_llg_contract(MPI_Comm comm, bool air_rank, bool reject, bool with_demag, int mode) {
    return compare(comm, air_rank, reject, with_demag, mode);
}
