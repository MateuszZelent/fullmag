#include "../cpu/distributed/exchange.hpp"
#ifdef FULLMAG_FDM_HAS_FFTW_MPI
#include "../cpu/distributed/llg.hpp"
#include "../cpu/distributed/demag_fft.hpp"
#include "../cpu/distributed/newell.hpp"
#include "mpi_demag_oracle.hpp"
#endif

#include "fullmag_cpu_mpi.h"
#include "fullmag_mpi_consensus.hpp"
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>
#include <stdexcept>
#include <vector>

using namespace fullmag::fdm::distributed;

namespace {
constexpr double mu0 = 4.0 * 3.14159265358979323846e-7;

bool close_to(double a, double b, double atol, double rtol) {
    return std::isfinite(a) && std::isfinite(b) &&
           std::abs(a - b) <= atol + rtol * std::abs(b);
}

struct Result {
    std::vector<Vec3> field;
    double energy = 0.0;
};

Result reference(const GridPlan& p, const std::vector<CellMaterial>& mat,
                 const std::vector<Vec3>& m) {
    Result r{std::vector<Vec3>(m.size()), 0.0};
    const auto [nx, ny, nz] = p.shape;
    const double volume = p.spacing[0] * p.spacing[1] * p.spacing[2];
    for (size_t z = 0; z < nz; ++z) for (size_t y = 0; y < ny; ++y)
        for (size_t x = 0; x < nx; ++x) {
            const size_t i = x + nx * (y + ny * z);
            if (!mat[i].active || mat[i].ms == 0.0) continue;
            const size_t coord[3] = {x, y, z};
            for (size_t d = 0; d < 3; ++d) for (int sign : {-1, 1}) {
                if ((sign < 0 && coord[d] == 0) ||
                    (sign > 0 && coord[d] + 1 == p.shape[d])) continue;
                size_t n[3] = {x, y, z};
                if (sign < 0) --n[d]; else ++n[d];
                const size_t j = n[0] + nx * (n[1] + ny * n[2]);
                if (!mat[j].active || mat[j].ms == 0.0 ||
                    mat[i].a == 0.0 || mat[j].a == 0.0) continue;
                const double af = 2.0 * mat[i].a * mat[j].a / (mat[i].a + mat[j].a);
                const double w = af / (p.spacing[d] * p.spacing[d]);
                for (size_t c = 0; c < 3; ++c) {
                    const double diff = m[j][c] - m[i][c];
                    r.field[i][c] += 2.0 * w * diff / (mu0 * mat[i].ms);
                    if (sign > 0) r.energy += w * volume * diff * diff;
                }
            }
        }
    return r;
}

#ifdef FULLMAG_FDM_HAS_FFTW_MPI
#include "mpi_llg_cases.hpp"
#include "mpi_demag_cases.hpp"
#endif

bool run_case(MPI_Comm comm, const GridPlan& plan, int rank, int size, bool hole, bool constant) {
    const auto part = build_grid_partition(plan, rank, size);
    const auto [nx, ny, nz] = plan.shape;
    std::vector<CellMaterial> global_mat(nx * ny * nz);
    std::vector<Vec3> global_m(nx * ny * nz, Vec3{1.0, 0.0, 0.0});
    // Rotate one cell immediately across a partition boundary from rank zero.
    const size_t cut_x = part.px > 1 ? build_grid_partition(plan, 0, size).x1 : 0;
    const size_t cut_y = part.py > 1 ? build_grid_partition(plan, 0, size).y1 : 0;
    const size_t impulse = cut_x + nx * ((part.px > 1 ? 0 : cut_y) + ny * (nz / 2));
    if (!constant) global_m[impulse] = {std::cos(0.1), std::sin(0.1), 0.0};
    for (size_t i = 0; i < global_mat.size(); ++i) {
        global_mat[i] = {1.3e-11 * (1.0 + 0.1 * (i % 3)),
                         8.0e5 * (1.0 + 0.05 * (i % 2)),
                         !hole || i != (nx * ny * nz / 3)};
    }
    const auto ref = reference(plan, global_mat, global_m);
    std::vector<CellMaterial> mat(part.local_count());
    std::vector<Vec3> m(part.local_count());
    for (size_t i = 0; i < m.size(); ++i) {
        const size_t g = part.global_id(i);
        mat[i] = global_mat[g]; m[i] = global_m[g];
    }
    ExchangeOperator op(part, mat, comm);
    std::vector<Vec3> field;
    double energy = 0.0;
    HaloMetrics metrics{};
    if (!op.apply(m, 17, field, energy, metrics)) return false;
    bool ok = field.size() == m.size();
    if (ok) for (size_t i = 0; i < m.size(); ++i) for (size_t c = 0; c < 3; ++c)
        ok = close_to(field[i][c], ref.field[part.global_id(i)][c], 1e-6, 1e-11) && ok;
    double total = 0.0;
    MPI_Allreduce(&energy, &total, 1, MPI_DOUBLE, MPI_SUM, comm);
    ok = close_to(total, ref.energy, 1e-28, 1e-11) && ok;
    // The operator must collectively reject malformed data and mismatched stage IDs.
    auto bad = m;
    if (rank == 0) bad.pop_back();
    ok = !op.apply(bad, 18, field, energy, metrics) && ok;
    if (size > 1) ok = !op.apply(m, rank == 0 ? 19 : 20, field, energy, metrics) && ok;
    // Uniform Zeeman field and its energy are local to the same owned cells.
    const Vec3 external{0.0, 0.0, 1.0e4};
    double zeeman = 0.0, zeeman_global = 0.0, zeeman_ref = 0.0;
    ok = op.apply_zeeman(m, external, field, zeeman) && ok;
    for (size_t i = 0; i < m.size(); ++i) {
        const auto g = part.global_id(i);
        const bool active = global_mat[g].active && global_mat[g].ms > 0.0;
        for (size_t c = 0; c < 3; ++c)
            ok = close_to(field[i][c], active ? external[c] : 0.0, 0.0, 0.0) && ok;
    }
    const double cell_volume = plan.spacing[0] * plan.spacing[1] * plan.spacing[2];
    for (size_t g = 0; g < global_m.size(); ++g) if (global_mat[g].active)
        for (size_t c = 0; c < 3; ++c)
            zeeman_ref -= mu0 * global_mat[g].ms * cell_volume * global_m[g][c] * external[c];
    MPI_Allreduce(&zeeman, &zeeman_global, 1, MPI_DOUBLE, MPI_SUM, comm);
    ok = close_to(zeeman_global, zeeman_ref, 1e-28, 1e-11) && ok;
    if (size > 1) {
        Vec3 inconsistent = external;
        if (rank == 0) inconsistent[0] = 1.0;
        ok = !op.apply_zeeman(m, inconsistent, field, zeeman) && ok;
    }
    // Finite difference of global energy along a component at the cut.
    const double eps = 1e-6;
    auto plus = m, minus = m;
    for (size_t i = 0; i < m.size(); ++i) if (part.global_id(i) == impulse) {
        plus[i][1] += eps; minus[i][1] -= eps;
    }
    double ep = 0.0, em = 0.0, gp = 0.0, gm = 0.0;
    ok = op.apply(plus, 21, field, ep, metrics) && ok;
    ok = op.apply(minus, 22, field, em, metrics) && ok;
    MPI_Allreduce(&ep, &gp, 1, MPI_DOUBLE, MPI_SUM, comm);
    MPI_Allreduce(&em, &gm, 1, MPI_DOUBLE, MPI_SUM, comm);
    const double volume = plan.spacing[0] * plan.spacing[1] * plan.spacing[2];
    const double deriv = -mu0 * global_mat[impulse].ms * volume * ref.field[impulse][1];
    ok = close_to((gp - gm) / (2 * eps), deriv, 1e-25, 1e-8) && ok;
    return ok;
}
bool material_contract(MPI_Comm comm, int rank, int size) {
    const GridPlan plan{{17, 13, 1}, {2e-9, 3e-9, 4e-9}};
    const auto part = build_grid_partition(plan, rank, size);
    std::vector<CellMaterial> material(part.local_count(), {1.3e-11, 8.0e5, true});
    if (rank == 0) material[0].ms = 0.0;
    bool rejected = false;
    try {
        ExchangeOperator invalid(part, material, comm);
    } catch (const std::invalid_argument&) {
        rejected = true;
    }
    int local = rejected ? 1 : 0, global = 0;
    if (MPI_Allreduce(&local, &global, 1, MPI_INT, MPI_MIN, comm) != MPI_SUCCESS || !global)
        return false;
    // A geometrically active cell with both Ms and A zero is supported.
    if (rank == 0) material[0].a = 0.0;
    ExchangeOperator valid(part, material, comm);
    std::vector<Vec3> m(part.local_count(), Vec3{1.0, 0.0, 0.0}), field;
    double energy = 0.0;
    HaloMetrics metrics{};
    if (!valid.apply(m, 1, field, energy, metrics)) return false;
    bool ok = std::isfinite(energy) && energy == 0.0;
    if (rank == 0) ok = ok && field[0] == Vec3{0.0, 0.0, 0.0};
    return ok;
}
} // namespace

int main(int argc, char** argv) {
    if ((argc != 2 && argc != 3) || argv[1][0] < '1' || argv[1][0] > '4' || argv[1][1]) return 2;
    const fullmag_cpu_mpi_desc_v1 desc{1, static_cast<uint32_t>(argv[1][0] - '0')};
    fullmag_cpu_mpi_handle handle = 0;
    fullmag_cpu_mpi_info_v1 info{};
    if (fullmag_cpu_mpi_open_v1(&desc, &handle, &info) != FULLMAG_MPI_OK) return 2;
    const auto comm = fullmag::mpi::communicator(handle);
    const int rank = info.rank, size = info.size;
    bool ok = true;
    if (argc == 3) {
#ifdef FULLMAG_FDM_HAS_FFTW_MPI
        if (std::strcmp(argv[2], "--newell-far") == 0)
            ok = demag_test::far_field_contract();
        else if (std::strncmp(argv[2], "--demag-", 8) == 0)
            ok = demag_test::run(comm, rank, size, argv[2]);
        else
            ok = llg_test::run(comm, rank, size, argv[2]);
#else
        ok = false;
#endif
    } else for (const GridPlan p : {GridPlan{{17, 13, 1}, {2e-9, 3e-9, 4e-9}},
                             GridPlan{{11, 9, 5}, {2e-9, 3e-9, 4e-9}},
                             GridPlan{{4, 3, 2}, {2e-9, 3e-9, 4e-9}}}) {
        for (bool hole : {false, true}) for (bool constant : {false, true})
            ok = run_case(comm, p, rank, size, hole, constant) && ok;
    }
    if (argc == 2) ok = material_contract(comm, rank, size) && ok;
    int local = ok ? 1 : 0, global = 0;
    const int rc = MPI_Allreduce(&local, &global, 1, MPI_INT, MPI_MIN, comm);
    if (rank == 0) std::fprintf(stderr, "FDM MPI exchange (%d ranks): %s\n", size,
                                rc == MPI_SUCCESS && global ? "PASS" : "FAIL");
    const auto closed = fullmag_cpu_mpi_close_v1(handle);
    return rc == MPI_SUCCESS && closed == FULLMAG_MPI_OK && global ? 0 : 1;
}
