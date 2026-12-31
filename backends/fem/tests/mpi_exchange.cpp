#include "cpu/mfem/distributed/exchange.hpp"
#include "fullmag_cpu_mpi.h"
#include "fullmag_mpi_consensus.hpp"

#include <mfem.hpp>
#include <mpi.h>

#include <algorithm>
#include <array>
#include <limits>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <vector>

bool run_poisson_contract(MPI_Comm comm, bool air_rank, bool reject);
bool run_llg_contract(MPI_Comm comm, bool air_rank, bool reject, bool with_demag, int mode);
bool run_adaptive_contract(MPI_Comm comm, bool air_rank, int mode);

namespace {
constexpr double mu0 = 4.0e-7 * 3.14159265358979323846;

mfem::Mesh fixture(bool permuted, bool air) {
    const int vertex_count = air ? 6 : 5;
    mfem::Mesh mesh(3, vertex_count, air ? 3 : 2, 0, 3);
    const double points[6][3] = {
        {0,0,0}, {1,0,0}, {0,1,0}, {0,0,1}, {0,0,-1}, {1,1,-1}
    };
    for (int i = 0; i < vertex_count; ++i) mesh.AddVertex(points[i]);
    int cells[3][4] = {{0,1,2,3}, {0,2,1,4}, {1,2,4,5}};
    const int count = air ? 3 : 2;
    for (int i = 0; i < count; ++i) {
        const int e = permuted ? count - 1 - i : i;
        mesh.AddTet(cells[e], e + 1);
    }
    mesh.FinalizeTetMesh(1, 0, true);
    return mesh;
}

double value(int component, const mfem::Vector &x, bool direction) {
    if (direction) {
        return component == 0 ? 0.3 * x[0] + 0.1 * x[1] :
               component == 1 ? -0.2 * x[1] + 0.1 * x[2] : 0.4 * x[2] + 0.1 * x[0];
    }
    return component == 0 ? 0.4 + 0.2 * x[0] :
           component == 1 ? -0.3 + 0.17 * x[1] : 0.1 + 0.23 * x[2];
}

bool close(double a, double b, double rel, double abs) {
    return std::abs(a-b) <= abs + rel * std::max(std::abs(a), std::abs(b));
}

bool run(MPI_Comm comm, bool permuted, bool air) {
    int rank = 0, size = 0;
    MPI_Comm_rank(comm, &rank);
    MPI_Comm_size(comm, &size);
    auto mesh = fixture(permuted, air);
    std::vector<int> part(mesh.GetNE());
    std::vector<double> stiffness(mesh.GetNE()), ms(mesh.GetNE());
    for (int e = 0; e < mesh.GetNE(); ++e) {
        const int attr = mesh.GetAttribute(e);
        part[e] = (attr - 1) % size;
        stiffness[e] = attr == 1 ? 1.2e-11 : attr == 2 ? 0.7e-11 : 0.0;
        ms[e] = attr == 1 ? 8.0e5 : attr == 2 ? 6.0e5 : 0.0;
    }
    // A bad local partition and a different valid material must be rejected
    // collectively before any rank enters the ParMesh constructor.
    std::string error;
    {
        fullmag::fem::distributed::ParallelSpaces rejected;
        auto nan_mesh = fixture(permuted, air);
        if (rank == 0) nan_mesh.GetVertex(0)[0] = std::numeric_limits<double>::quiet_NaN();
        const bool nan_accepted = fullmag::fem::distributed::build_parallel_spaces(
            comm, nan_mesh, part, stiffness, ms, rejected, error);
        if (!fullmag::mpi::all_ok(comm, !nan_accepted)) return false;
        auto flat_mesh = fixture(permuted, air);
        if (rank == 0) flat_mesh.GetVertex(3)[2] = 0.0;
        const bool flat_accepted = fullmag::fem::distributed::build_parallel_spaces(
            comm, flat_mesh, part, stiffness, ms, rejected, error);
        if (!fullmag::mpi::all_ok(comm, !flat_accepted)) return false;
        auto invalid_part = part;
        if (rank == 0) invalid_part[0] = size;
        const bool accepted = fullmag::fem::distributed::build_parallel_spaces(
            comm, mesh, invalid_part, stiffness, ms, rejected, error);
        if (!fullmag::mpi::all_ok(comm, !accepted)) return false;
        auto different_a = stiffness;
        if (rank == 0) different_a[0] *= 2.0;
        const bool matched = fullmag::fem::distributed::build_parallel_spaces(
            comm, mesh, part, different_a, ms, rejected, error);
        if (!fullmag::mpi::all_ok(comm, !matched)) return false;
    }
    fullmag::fem::distributed::ParallelSpaces spaces;
    if (!fullmag::fem::distributed::build_parallel_spaces(
            comm, mesh, part, stiffness, ms, spaces, error)) {
        if (rank == 0) std::fprintf(stderr, "build: %s\n", error.c_str());
        return false;
    }
    fullmag::fem::distributed::ParallelExchange exchange;
    if (!exchange.initialize(comm, spaces, error)) {
        if (rank == 0) std::fprintf(stderr, "initialize: %s\n", error.c_str());
        return false;
    }

    // Independent serial MFEM reference on exactly the same mesh and materials.
    mfem::H1_FECollection fec(1, 3);
    mfem::FiniteElementSpace serial_space(&mesh, &fec);
    mfem::Vector a_values(3), ms_values(3);
    a_values[0] = 1.2e-11; a_values[1] = 0.7e-11; a_values[2] = 0.0;
    ms_values[0] = 8.0e5; ms_values[1] = 6.0e5; ms_values[2] = 0.0;
    mfem::PWConstCoefficient a_coeff(a_values), ms_coeff(ms_values);
    mfem::BilinearForm k(&serial_space);
    k.AddDomainIntegrator(new mfem::DiffusionIntegrator(a_coeff));
    k.Assemble(); k.Finalize();
    mfem::LinearForm mass(&serial_space);
    mass.AddDomainIntegrator(new mfem::DomainLFIntegrator(ms_coeff));
    mass.Assemble();

    std::array<mfem::Vector,3> m, h, eta;
    double serial_energy = 0.0, serial_derivative = 0.0;
    bool ok = true;
    for (int c = 0; c < 3; ++c) {
        mfem::FunctionCoefficient mc([c](const mfem::Vector &x) { return value(c,x,false); });
        mfem::FunctionCoefficient ec([c](const mfem::Vector &x) { return value(c,x,true); });
        mfem::ParGridFunction pm(&spaces.scalar_space()), pe(&spaces.scalar_space());
        pm.ProjectCoefficient(mc); pe.ProjectCoefficient(ec);
        mfem::Vector full_m, full_eta;
        pm.GetTrueDofs(full_m); pe.GetTrueDofs(full_eta);
        const auto &active = exchange.active_true_dofs();
        m[c].SetSize(static_cast<int>(active.size()));
        eta[c].SetSize(static_cast<int>(active.size()));
        for (int i = 0; i < m[c].Size(); ++i) {
            m[c][i] = full_m[active[i]];
            eta[c][i] = full_eta[active[i]];
        }
        mfem::GridFunction sm(&serial_space), se(&serial_space);
        sm.ProjectCoefficient(mc); se.ProjectCoefficient(ec);
        mfem::Vector km(serial_space.GetVSize());
        k.Mult(sm, km);
        serial_energy += sm * km;
        serial_derivative += 2.0 * (se * km);
    }
    // One invalid true-DOF vector must reject the whole apply before Mult.
    auto invalid_m = m;
    if (rank == 0) {
        if (invalid_m[0].Size() > 0) invalid_m[0][0] = std::numeric_limits<double>::quiet_NaN();
        else invalid_m[0].SetSize(invalid_m[0].Size() + 1);
    }
    double energy = 0.0;
    std::array<mfem::Vector,3> invalid_h;
    const bool invalid_accepted = exchange.apply(comm, invalid_m, invalid_h, energy, error);
    if (!fullmag::mpi::all_ok(comm, !invalid_accepted)) return false;
    if (!exchange.apply(comm, m, h, energy, error)) {
        if (rank == 0) std::fprintf(stderr, "apply: %s\n", error.c_str());
        return false;
    }
    ok = ok && close(energy, serial_energy, 2e-12, 1e-25);
    for (int c = 0; c < 3; ++c) {
        mfem::FunctionCoefficient mc([c](const mfem::Vector &x) { return value(c,x,false); });
        mfem::GridFunction sm(&serial_space);
        sm.ProjectCoefficient(mc);
        mfem::Vector km(serial_space.GetVSize());
        k.Mult(sm, km);
        mfem::ParGridFunction ph(&spaces.scalar_space());
        mfem::Vector full_h(spaces.scalar_space().GetTrueVSize());
        full_h = 0.0;
        const auto &active = exchange.active_true_dofs();
        for (int i = 0; i < h[c].Size(); ++i) full_h[active[i]] = h[c][i];
        ph.SetFromTrueDofs(full_h);
        auto &pm = spaces.mesh();
        for (int v = 0; v < pm.GetNV(); ++v) {
            const double *p = pm.GetVertex(v);
            int sv = -1;
            for (int j = 0; j < mesh.GetNV(); ++j) {
                const double *q = mesh.GetVertex(j);
                if (p[0] == q[0] && p[1] == q[1] && p[2] == q[2]) { sv = j; break; }
            }
            if (sv < 0) { ok = false; continue; }
            mfem::Array<int> pd, sd;
            spaces.scalar_space().GetVertexDofs(v, pd);
            serial_space.GetVertexDofs(sv, sd);
            if (pd.Size() != 1 || sd.Size() != 1) { ok = false; continue; }
            const double expected = mass[sd[0]] > 0.0
                ? -(2.0 / mu0) * km[sd[0]] / mass[sd[0]] : 0.0;
            ok = ok && close(ph[pd[0]], expected, 3e-11, 1e-12);
        }
    }
    // Independent directional derivative, including the shared interface.
    const double eps = 1e-5;
    auto plus = m, minus = m;
    for (int c = 0; c < 3; ++c) {
        plus[c].Add(eps, eta[c]); minus[c].Add(-eps, eta[c]);
    }
    double ep = 0.0, em = 0.0;
    std::array<mfem::Vector,3> unused;
    ok = exchange.apply(comm, plus, unused, ep, error) && ok;
    ok = exchange.apply(comm, minus, unused, em, error) && ok;
    ok = ok && close((ep-em)/(2*eps), serial_derivative, 2e-8, 1e-21);
    if (!fullmag::mpi::all_ok(comm, ok)) return false;
    // A changed mesh invalidates the previously assembled exchange operator.
    spaces.mesh().UniformRefinement();
    const bool stale_accepted = exchange.apply(comm, m, invalid_h, energy, error);
    return fullmag::mpi::all_ok(comm, !stale_accepted);
}
} // namespace

int main(int argc, char **argv) {
    const bool adaptive = argc == 2 && std::strncmp(argv[1], "--rk45", 6) == 0;
    const bool adaptive_air = adaptive && std::strcmp(argv[1], "--rk45-air-only-rank") == 0;
    const bool adaptive_endpoint = adaptive && std::strcmp(argv[1], "--rk45-endpoint-failure") == 0;
    const int adaptive_mode = adaptive && std::strcmp(argv[1], "--rk45-retry") == 0 ? 1 :
        adaptive && std::strcmp(argv[1], "--rk45-collective-reject") == 0 ? 2 :
        adaptive_endpoint ? 3 : 0;
    const bool adaptive_valid = adaptive_air || adaptive_mode != 0 ||
        (adaptive && std::strcmp(argv[1], "--rk45-accept") == 0);
    const bool llg = !adaptive && argc == 2 && std::strncmp(argv[1], "--rk4", 5) == 0;
    const bool demag = llg && std::strncmp(argv[1], "--rk4-demag", 11) == 0;
    const bool llg_air = llg && (std::strcmp(argv[1], "--rk4-air-only-rank") == 0 ||
        std::strcmp(argv[1], "--rk4-demag-air-only-rank") == 0);
    const bool llg_reject = llg && (std::strcmp(argv[1], "--rk4-collective-reject") == 0 ||
        std::strcmp(argv[1], "--rk4-demag-collective-reject") == 0);
    const int llg_mode = llg && std::strcmp(argv[1], "--rk4-100-steps") == 0 ? 1 :
        llg && std::strcmp(argv[1], "--rk4-uniform-precession") == 0 ? 2 : 0;
    const bool llg_valid = llg_air || llg_reject || llg_mode != 0 ||
        (llg && (std::strcmp(argv[1], "--rk4") == 0 || std::strcmp(argv[1], "--rk4-demag") == 0));
    const bool poisson = argc == 2 && std::strncmp(argv[1], "--poisson-", 10) == 0;
    const bool poisson_air = poisson && std::strcmp(argv[1], "--poisson-air-only-rank") == 0;
    const bool poisson_reject = poisson && std::strcmp(argv[1], "--poisson-collective-reject") == 0;
    const bool poisson_valid = poisson_air || poisson_reject ||
        (poisson && std::strcmp(argv[1], "--poisson-dirichlet") == 0);
    const bool air = adaptive_air || adaptive_endpoint || llg_air || poisson_air || (argc == 2 && std::strcmp(argv[1], "--air-only-rank") == 0);
    const bool permuted = argc == 2 && std::strcmp(argv[1], "--permuted-element-ids") == 0;
    const fullmag_cpu_mpi_desc_v1 desc{1, air ? 3u : 2u};
    fullmag_cpu_mpi_handle handle = 0;
    fullmag_cpu_mpi_info_v1 info{};
    if (fullmag_cpu_mpi_open_v1(&desc, &handle, &info) != FULLMAG_MPI_OK) return 2;
    const auto comm = fullmag::mpi::communicator(handle);
    const bool valid = argc == 2 && (adaptive_valid || llg_valid || poisson_valid || air || permuted ||
        std::strcmp(argv[1], "--shared-vertex-exchange") == 0);
    bool ok = fullmag::mpi::all_ok(comm, valid);
    if (ok) {
        mfem::Hypre::Init();
        ok = adaptive ? run_adaptive_contract(comm, air, adaptive_mode) :
            llg ? run_llg_contract(comm, llg_air, llg_reject, demag, llg_mode) :
            poisson ? run_poisson_contract(comm, poisson_air, poisson_reject) : run(comm, permuted, air);
        mfem::Hypre::Finalize();
    }
    ok = fullmag::mpi::all_ok(comm, ok);
    if (info.rank == 0) std::fprintf(stderr, "FEM MPI contract: %s\n", ok ? "PASS" : "FAIL");
    return fullmag_cpu_mpi_close_v1(handle) == FULLMAG_MPI_OK && ok ? 0 : 1;
}
