#include "gpu/frequency_domain/nonlinear/orbit_field_linear.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/demag_poisson_recovery.hpp"
#include "cpu/mfem/interactions/demag_poisson_rhs.hpp"
#include "cpu/mfem/interactions/periodic_potential_classes.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/orbit_field_linear.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"

#include <cuComplex.h>
#include <mfem.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <climits>
#include <complex>
#include <cstdint>
#include <limits>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem::nonlinear::gpu {
namespace {
constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
constexpr std::size_t kBatchColumns = 32u;
constexpr std::uint32_t kPoissonRealBit = FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS;
constexpr std::uint32_t kPoissonComplexBit = FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS;
constexpr std::size_t kInactive = std::numeric_limits<std::size_t>::max();
using HostComplex = std::complex<double>;

bool checked_square(std::size_t n, std::size_t &out)
{
    if (n != 0u && n > std::numeric_limits<std::size_t>::max() / n) return false;
    out = n * n;
    return true;
}

bool finite_complex(const HostComplex &z)
{
    return std::isfinite(z.real()) && std::isfinite(z.imag());
}

Complex64 to_device_complex(const HostComplex &z)
{
    return {z.real(), z.imag()};
}

void require_finite(const std::vector<double> &values, const char *what)
{
    if (!std::all_of(values.begin(), values.end(), [](double x) { return std::isfinite(x); })) {
        throw std::runtime_error(std::string(what) + " contains a non-finite value");
    }
}

void require_finite(const std::vector<HostComplex> &values, const char *what)
{
    if (!std::all_of(values.begin(), values.end(), finite_complex)) {
        throw std::runtime_error(std::string(what) + " contains a non-finite value");
    }
}

struct PotentialMap {
    std::size_t full_count = 0u;
    std::size_t reduced_count = 0u;
    std::size_t free_count = 0u;
    std::vector<std::size_t> full_to_free;
    std::vector<HostComplex> phase;
};

bool build_potential_map(
    Context &ctx, bool periodic, const double q[3], PotentialMap &map, std::string &error)
{
    const auto &poisson = ctx.poisson_demag;
    auto *space = poisson.potential_fes;
    auto *matrix = poisson.poisson_bc_op;
    if (!poisson.ready || space == nullptr || matrix == nullptr || !matrix->Finalized() ||
        matrix->Height() <= 0 || matrix->Height() != matrix->Width() ||
        matrix->Height() != space->GetTrueVSize() ||
        poisson.potential_order != 2 || space->GetFE(0)->GetOrder() != 2) {
        error = "GPU orbit P2 demag requires the ready source Dirichlet Poisson matrix and P2 true-DOF space";
        return false;
    }
    map.full_count = static_cast<std::size_t>(matrix->Height());
    map.full_to_free.assign(map.full_count, kInactive);
    map.phase.assign(map.full_count, HostComplex(1.0, 0.0));
    if (!ctx.mesh.scalar_potential_tie_pairs.empty()) {
        error = periodic
            ? "periodic GPU P2 demag does not support scalar-potential tie pairs"
            : "finite GPU P2 demag does not support scalar-potential tie pairs";
        return false;
    }
    if (!periodic) {
        if (ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET ||
            !ctx.mesh.periodic_node_pairs.empty() || !poisson.ess_tdof_list.size()) {
            error = "finite GPU P2 demag requires airbox Dirichlet boundary DOFs and a finite-cell mesh";
            return false;
        }
        std::vector<std::uint8_t> essential(map.full_count, 0u);
        for (const int dof : poisson.ess_tdof_list) {
            if (dof < 0 || static_cast<std::size_t>(dof) >= map.full_count) {
                error = "finite GPU P2 demag contains an invalid source Dirichlet DOF";
                return false;
            }
            essential[static_cast<std::size_t>(dof)] = 1u;
        }
        for (std::size_t dof = 0; dof < map.full_count; ++dof) {
            if (!essential[dof]) map.full_to_free[dof] = map.free_count++;
        }
        map.reduced_count = map.full_count;
        if (map.free_count == 0u) {
            error = "finite GPU P2 demag has no unconstrained potential DOFs";
            return false;
        }
        return true;
    }

    if (q == nullptr || ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET ||
        !poisson.periodic_reduced_ready || poisson.ess_tdof_list.empty() ||
        ctx.mesh.periodic_node_pairs.empty() ||
        ctx.mesh.periodic_node_pairs.size() % 2u != 0u ||
        ctx.mesh.periodic_reduced_node.size() != ctx.mesh.n_nodes) {
        error = "periodic GPU Bloch demag requires the source periodic Dirichlet airbox P2 operator";
        return false;
    }
    auto *mesh = space->GetMesh();
    if (mesh == nullptr || mesh->GetNV() != static_cast<int>(ctx.mesh.n_nodes)) {
        error = "periodic GPU Bloch demag P2 space does not match the P1 mesh";
        return false;
    }
    std::vector<std::array<double, 3>> vertex_translation, dof_translation;
    std::vector<std::uint32_t> dof_class;
    std::uint64_t class_count = 0u;
    if (!build_periodic_vertex_translations_from_mesh(
            *mesh, ctx.mesh.periodic_reduced_node.data(),
            ctx.mesh.periodic_reduced_node_count, ctx.mesh.periodic_node_pairs.data(),
            ctx.mesh.periodic_node_pairs.size(), vertex_translation, error) ||
        !build_periodic_potential_dof_classes(
            *mesh, *space, ctx.mesh.periodic_reduced_node.data(),
            ctx.mesh.periodic_reduced_node_count, vertex_translation,
            dof_class, dof_translation, class_count, error)) {
        return false;
    }
    if (dof_class.size() != map.full_count || dof_translation.size() != map.full_count ||
        dof_class != poisson.periodic_potential_reduced_dof ||
        class_count != poisson.periodic_potential_reduced_dof_count) {
        error = "periodic GPU Bloch P2 classes differ from the source reduced potential map";
        return false;
    }
    std::vector<std::uint8_t> essential(static_cast<std::size_t>(class_count), 0u);
    for (const int dof : poisson.ess_tdof_list) {
        if (dof < 0 || static_cast<std::size_t>(dof) >= map.full_count) {
            error = "periodic GPU Bloch demag contains an invalid source Dirichlet DOF";
            return false;
        }
        essential[dof_class[static_cast<std::size_t>(dof)]] = 1u;
    }
    std::vector<std::size_t> class_to_free(static_cast<std::size_t>(class_count), kInactive);
    for (std::size_t cls = 0; cls < class_to_free.size(); ++cls) {
        if (!essential[cls]) class_to_free[cls] = map.free_count++;
    }
    map.reduced_count = static_cast<std::size_t>(class_count);
    if (map.free_count == 0u || map.free_count > 1024u) {
        error = "periodic GPU P2 demag requires 1..1024 free potential classes";
        return false;
    }
    for (std::size_t dof = 0; dof < map.full_count; ++dof) {
        map.full_to_free[dof] = class_to_free[dof_class[dof]];
        const auto &t = dof_translation[dof];
        const double angle = q[0] * t[0] + q[1] * t[1] + q[2] * t[2];
        if (!std::isfinite(angle)) {
            error = "periodic GPU P2 Bloch phase is non-finite";
            return false;
        }
        map.phase[dof] = std::polar(1.0, -angle);
    }
    return true;
}

bool assemble_sparse_reduction(
    const mfem::SparseMatrix &source, const PotentialMap &map,
    std::vector<HostComplex> &out, std::string &error)
{
    std::size_t square = 0u;
    if (!source.Finalized() || source.Height() != static_cast<int>(map.full_count) ||
        source.Width() != static_cast<int>(map.full_count) ||
        !checked_square(map.free_count, square)) {
        error = "GPU orbit reduced P2 sparse operator has inconsistent dimensions";
        return false;
    }
    out.assign(square, HostComplex{});
    const int *row_offset = source.HostReadI();
    const int *column = source.HostReadJ();
    const double *value = source.HostReadData();
    if (row_offset == nullptr || column == nullptr || value == nullptr) {
        error = "GPU orbit reduced P2 sparse operator has no finalized CSR entries";
        return false;
    }
    for (std::size_t row = 0; row < map.full_count; ++row) {
        const auto r = map.full_to_free[row];
        if (r == kInactive) continue;
        for (int entry = row_offset[row]; entry < row_offset[row + 1u]; ++entry) {
            const int c_full = column[entry];
            if (c_full < 0 || static_cast<std::size_t>(c_full) >= map.full_count ||
                !std::isfinite(value[entry])) {
                error = "GPU orbit P2 sparse operator contains an invalid CSR entry";
                return false;
            }
            const auto c = map.full_to_free[static_cast<std::size_t>(c_full)];
            if (c != kInactive) {
                out[r * map.free_count + c] +=
                    std::conj(map.phase[row]) * value[entry] * map.phase[static_cast<std::size_t>(c_full)];
            }
        }
    }
    require_finite(out, "GPU orbit reduced P2 operator");
    return true;
}

void validate_and_symmetrize_hermitian(
    std::vector<HostComplex> &matrix, std::size_t n, const char *what)
{
    if (matrix.size() != checked_product(n, n)) {
        throw std::runtime_error(std::string(what) + " has an inconsistent square shape");
    }
    double scale = 0.0, defect = 0.0;
    for (std::size_t row = 0; row < n; ++row) {
        for (std::size_t col = 0; col < n; ++col) {
            const auto v = matrix[row * n + col];
            if (!finite_complex(v)) throw std::runtime_error(std::string(what) + " is non-finite");
            scale = std::max(scale, std::abs(v));
            defect = std::max(defect, std::abs(v - std::conj(matrix[col * n + row])));
        }
    }
    if (!(scale > 0.0) || defect > 1.0e-10 * scale) {
        throw std::runtime_error(std::string(what) + " lost Hermitian symmetry under periodic projection");
    }
    for (std::size_t row = 0; row < n; ++row) {
        for (std::size_t col = row + 1u; col < n; ++col) {
            const auto average = 0.5 * (matrix[row * n + col] +
                                        std::conj(matrix[col * n + row]));
            matrix[row * n + col] = average;
            matrix[col * n + row] = std::conj(average);
        }
        if (std::abs(matrix[row * n + row].imag()) > 1.0e-10 * scale) {
            throw std::runtime_error(std::string(what) + " has a non-real Hermitian diagonal");
        }
        matrix[row * n + row] = HostComplex(matrix[row * n + row].real(), 0.0);
    }
}

std::vector<HostComplex> project_p1_form(
    const mfem::SparseMatrix &source, const std::vector<std::size_t> &spin_index,
    const std::vector<HostComplex> &node_phase, std::size_t spins,
    std::string &error)
{
    if (!source.Finalized() || source.Height() != static_cast<int>(spin_index.size()) ||
        source.Width() != static_cast<int>(spin_index.size()) || node_phase.size() != spin_index.size()) {
        error = "periodic GPU exchange requires finalized P1 forms matching the source mesh";
        return {};
    }
    std::size_t square = 0u;
    if (!checked_square(spins, square)) {
        error = "periodic GPU exchange matrix dimensions overflow";
        return {};
    }
    std::vector<HostComplex> projected(square, HostComplex{});
    const auto inactive = std::numeric_limits<std::size_t>::max();
    const int *rows = source.HostReadI();
    const int *cols = source.HostReadJ();
    const double *values = source.HostReadData();
    if (rows == nullptr || cols == nullptr || values == nullptr) {
        error = "periodic GPU exchange P1 form has no CSR entries";
        return {};
    }
    for (std::size_t row = 0; row < spin_index.size(); ++row) {
        const auto r = spin_index[row];
        if (r >= spins) continue;
        for (int entry = rows[row]; entry < rows[row + 1u]; ++entry) {
            const int col = cols[entry];
            if (col < 0 || static_cast<std::size_t>(col) >= spin_index.size() ||
                !std::isfinite(values[entry])) {
                error = "periodic GPU exchange P1 CSR contains an invalid entry";
                return {};
            }
            const auto c = spin_index[static_cast<std::size_t>(col)];
            if (c < spins) {
                projected[r * spins + c] += std::conj(node_phase[row]) * values[entry] *
                                             node_phase[static_cast<std::size_t>(col)];
            }
        }
    }
    try { validate_and_symmetrize_hermitian(projected, spins, "periodic GPU exchange form"); }
    catch (const std::exception &e) { error = e.what(); return {}; }
    return projected;
}

std::vector<double> column_major(const std::vector<HostComplex> &row_major, std::size_t rows, std::size_t cols)
{
    std::vector<double> out(checked_product(rows, cols));
    for (std::size_t c = 0; c < cols; ++c)
        for (std::size_t r = 0; r < rows; ++r)
            out[c * rows + r] = row_major[r * cols + c].real();
    return out;
}
std::vector<Complex64> column_major_complex(
    const std::vector<HostComplex> &row_major, std::size_t rows, std::size_t cols)
{
    std::vector<Complex64> out(checked_product(rows, cols));
    for (std::size_t c = 0; c < cols; ++c)
        for (std::size_t r = 0; r < rows; ++r)
            out[c * rows + r] = to_device_complex(row_major[r * cols + c]);
    return out;
}

void factor_real(
    Workspace &ws, Buffer<double> &factor, Buffer<int> &pivots,
    const double *host, std::size_t n, const char *label)
{
    if (n == 0u || n > static_cast<std::size_t>(std::numeric_limits<int>::max()))
        throw std::length_error(std::string(label) + " dimension exceeds cuSOLVER limits");
    const auto count = checked_product(n, n);
    factor = Buffer<double>(ws, count);
    factor.upload(host, count);
    pivots = Buffer<int>(ws, n);
    Buffer<int> info(ws, 1u);
    int lwork = 0;
    check_solver(cusolverDnDgetrf_bufferSize(ws.solver(), static_cast<int>(n),
        static_cast<int>(n), factor.data(), static_cast<int>(n), &lwork), label);
    if (lwork <= 0) throw std::runtime_error(std::string(label) + " returned an invalid workspace size");
    Buffer<double> work(ws, static_cast<std::size_t>(lwork));
    check_solver(cusolverDnDgetrf(ws.solver(), static_cast<int>(n), static_cast<int>(n),
        factor.data(), static_cast<int>(n), work.data(), pivots.data(), info.data()), label);
    int host_info = 0;
    info.download(&host_info, 1u);
    if (host_info != 0) throw std::runtime_error(std::string(label) + " factorization failed with info=" + std::to_string(host_info));
}

void factor_complex(
    Workspace &ws, Buffer<Complex64> &factor, Buffer<int> &pivots,
    const Complex64 *host, std::size_t n, const char *label)
{
    static_assert(sizeof(cuDoubleComplex) == sizeof(Complex64));
    if (n == 0u || n > static_cast<std::size_t>(std::numeric_limits<int>::max()))
        throw std::length_error(std::string(label) + " dimension exceeds cuSOLVER limits");
    const auto count = checked_product(n, n);
    factor = Buffer<Complex64>(ws, count);
    factor.upload(host, count);
    pivots = Buffer<int>(ws, n);
    Buffer<int> info(ws, 1u);
    int lwork = 0;
    auto *matrix = reinterpret_cast<cuDoubleComplex *>(factor.data());
    check_solver(cusolverDnZgetrf_bufferSize(ws.solver(), static_cast<int>(n),
        static_cast<int>(n), matrix, static_cast<int>(n), &lwork), label);
    if (lwork <= 0) throw std::runtime_error(std::string(label) + " returned an invalid workspace size");
    Buffer<cuDoubleComplex> work(ws, static_cast<std::size_t>(lwork));
    check_solver(cusolverDnZgetrf(ws.solver(), static_cast<int>(n), static_cast<int>(n),
        matrix, static_cast<int>(n), work.data(), pivots.data(), info.data()), label);
    int host_info = 0;
    info.download(&host_info, 1u);
    if (host_info != 0) throw std::runtime_error(std::string(label) + " factorization failed with info=" + std::to_string(host_info));
}

void factor_spd_real(
    Workspace &ws, Buffer<double> &factor, const double *host, std::size_t n,
    const char *label)
{
    if (n == 0u || n > static_cast<std::size_t>(std::numeric_limits<int>::max()))
        throw std::length_error(std::string(label) + " dimension exceeds cuSOLVER limits");
    const auto count = checked_product(n, n);
    factor = Buffer<double>(ws, count);
    factor.upload(host, count);
    Buffer<int> info(ws, 1u);
    int lwork = 0;
    check_solver(cusolverDnDpotrf_bufferSize(ws.solver(), CUBLAS_FILL_MODE_LOWER,
        static_cast<int>(n), factor.data(), static_cast<int>(n), &lwork), label);
    if (lwork <= 0) throw std::runtime_error(std::string(label) + " returned an invalid workspace size");
    Buffer<double> work(ws, static_cast<std::size_t>(lwork));
    check_solver(cusolverDnDpotrf(ws.solver(), CUBLAS_FILL_MODE_LOWER,
        static_cast<int>(n), factor.data(), static_cast<int>(n), work.data(), lwork,
        info.data()), label);
    int host_info = 0;
    info.download(&host_info, 1u);
    if (host_info > 0) {
        throw std::runtime_error(std::string(label) + " mass matrix is not positive definite (leading minor " +
                                 std::to_string(host_info) + ")");
    }
    if (host_info < 0) {
        throw std::runtime_error(std::string(label) + " potrf rejected argument " + std::to_string(-host_info));
    }
}

void factor_spd_complex(
    Workspace &ws, Buffer<Complex64> &factor, const Complex64 *host, std::size_t n,
    const char *label)
{
    static_assert(sizeof(cuDoubleComplex) == sizeof(Complex64));
    if (n == 0u || n > static_cast<std::size_t>(std::numeric_limits<int>::max()))
        throw std::length_error(std::string(label) + " dimension exceeds cuSOLVER limits");
    const auto count = checked_product(n, n);
    factor = Buffer<Complex64>(ws, count);
    factor.upload(host, count);
    Buffer<int> info(ws, 1u);
    int lwork = 0;
    auto *matrix = reinterpret_cast<cuDoubleComplex *>(factor.data());
    check_solver(cusolverDnZpotrf_bufferSize(ws.solver(), CUBLAS_FILL_MODE_LOWER,
        static_cast<int>(n), matrix, static_cast<int>(n), &lwork), label);
    if (lwork <= 0) throw std::runtime_error(std::string(label) + " returned an invalid workspace size");
    Buffer<cuDoubleComplex> work(ws, static_cast<std::size_t>(lwork));
    check_solver(cusolverDnZpotrf(ws.solver(), CUBLAS_FILL_MODE_LOWER,
        static_cast<int>(n), matrix, static_cast<int>(n), work.data(), lwork,
        info.data()), label);
    int host_info = 0;
    info.download(&host_info, 1u);
    if (host_info > 0) {
        throw std::runtime_error(std::string(label) + " mass matrix is not positive definite (leading minor " +
                                 std::to_string(host_info) + ")");
    }
    if (host_info < 0) {
        throw std::runtime_error(std::string(label) + " potrf rejected argument " + std::to_string(-host_info));
    }
}

void solve_spd_real(
    Workspace &ws, const Buffer<double> &factor, std::size_t n,
    double *rhs, std::size_t nrhs, const char *label)
{
    if (n == 0u || nrhs == 0u || n > static_cast<std::size_t>(INT_MAX) ||
        nrhs > static_cast<std::size_t>(INT_MAX))
        throw std::length_error(std::string(label) + " solve dimensions exceed cuSOLVER limits");
    Buffer<int> info(ws, 1u);
    {
        ScopedTimer timer(ws, ws.stats().linear_solve_seconds);
        check_solver(cusolverDnDpotrs(ws.solver(), CUBLAS_FILL_MODE_LOWER,
            static_cast<int>(n), static_cast<int>(nrhs), factor.data(), static_cast<int>(n),
            rhs, static_cast<int>(n), info.data()), label);
        int host_info = 0;
        info.download(&host_info, 1u);
        if (host_info != 0)
            throw std::runtime_error(std::string(label) + " potrs failed with info=" + std::to_string(host_info));
    }
    auto &count = ws.stats().linear_solve_count;
    if (nrhs > std::numeric_limits<std::uint64_t>::max() - count)
        throw std::overflow_error("GPU consistent-mass RHS solve counter overflow");
    count += nrhs;
}

void solve_spd_complex(
    Workspace &ws, const Buffer<Complex64> &factor, std::size_t n,
    Complex64 *rhs, std::size_t nrhs, const char *label)
{
    if (n == 0u || nrhs == 0u || n > static_cast<std::size_t>(INT_MAX) ||
        nrhs > static_cast<std::size_t>(INT_MAX))
        throw std::length_error(std::string(label) + " solve dimensions exceed cuSOLVER limits");
    Buffer<int> info(ws, 1u);
    {
        ScopedTimer timer(ws, ws.stats().linear_solve_seconds);
        check_solver(cusolverDnZpotrs(ws.solver(), CUBLAS_FILL_MODE_LOWER,
            static_cast<int>(n), static_cast<int>(nrhs),
            reinterpret_cast<const cuDoubleComplex *>(factor.data()), static_cast<int>(n),
            reinterpret_cast<cuDoubleComplex *>(rhs), static_cast<int>(n), info.data()), label);
        int host_info = 0;
        info.download(&host_info, 1u);
        if (host_info != 0)
            throw std::runtime_error(std::string(label) + " potrs failed with info=" + std::to_string(host_info));
    }
    auto &count = ws.stats().linear_solve_count;
    if (nrhs > std::numeric_limits<std::uint64_t>::max() - count)
        throw std::overflow_error("GPU consistent-mass RHS solve counter overflow");
    count += nrhs;
}

} // namespace

struct OrbitFieldLinearOps::Impl {
    Workspace *workspace = nullptr;
    std::size_t spins = 0u, dofs = 0u;
    bool base_ready = false, periodic = false, base_demag = false;
    bool periodic_exchange_ready = false, periodic_demag_ready = false;
    bool bloch_q_zero = true;
    std::array<double, 3> prepared_q{};
    std::uint64_t poisson_rhs = 0u;
    double poisson_max_residual = 0.0;
    std::uint32_t poisson_mask = 0u;

    Buffer<double> poisson_p_real, poisson_lu_real, rhs_b_real, recovery_real;
    Buffer<int> poisson_pivots_real;
    Buffer<Complex64> poisson_p_complex, poisson_lu_complex, rhs_b_complex;
    Buffer<int> poisson_pivots_complex;
    std::vector<double> class_mass;
    Buffer<double> spin_mass;
    Buffer<double> real_rhs_scratch, real_solution_scratch, real_residual_scratch;
    Buffer<int> real_info_scratch;
    Buffer<Complex64> complex_rhs_scratch, complex_solution_scratch, complex_feedback_scratch;
    Buffer<double> complex_residual_scratch;
    Buffer<int> complex_info_scratch;
    std::vector<double> host_residual_scratch;
    Buffer<double> exchange_gamma_real;
    Buffer<Complex64> exchange_bloch_complex;

    Impl(Workspace &ws, std::size_t n) : workspace(&ws), spins(n), dofs(checked_product(n, 3u)) {}

    void note_residuals(const double *host, std::size_t count, std::uint32_t solver_bit)
    {
        double max_value = 0.0;
        for (std::size_t i = 0; i < count; ++i) {
            if (!std::isfinite(host[i]) || host[i] > FULLMAG_FEM_GPU_POISSON_RESIDUAL_TOLERANCE)
                throw std::runtime_error("GPU P2 Poisson solve failed independent RHS residual certification");
            max_value = std::max(max_value, host[i]);
        }
        if (count > std::numeric_limits<std::uint64_t>::max() - poisson_rhs ||
            count > std::numeric_limits<std::uint64_t>::max() - workspace->stats().linear_solve_count)
            throw std::overflow_error("GPU P2 Poisson RHS solve counter overflow");
        poisson_rhs += count;
        workspace->stats().linear_solve_count += count;
        poisson_max_residual = std::max(poisson_max_residual, max_value);
        poisson_mask |= solver_bit;
    }

    void build_real_poisson(
        Context &ctx, bool periodic_projection, const std::vector<std::size_t> &spin_map,
        const std::vector<std::size_t> &orbit_nodes,
        const double q[3], std::string &error)
    {
        PotentialMap map;
        if (!build_potential_map(ctx, periodic_projection, q, map, error))
            throw std::runtime_error(error);
        std::size_t p2 = 0u, pq = 0u;
        if (!checked_square(map.free_count, p2)) throw std::overflow_error("GPU P2 Poisson matrix size overflow");
        pq = checked_product(map.free_count, dofs);
        StorageEstimate estimate;
        estimate.add<double>(checked_product(2u, p2));
        estimate.add<double>(pq);
        estimate.add<double>(pq);
        estimate.add<double>(checked_product(checked_product(map.free_count, kBatchColumns), 2u));
        estimate.add<double>(kBatchColumns);
        estimate.require_available("GPU P2 Poisson direct field map");

        auto *source = static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.poisson_bc_op);
        std::vector<HostComplex> p_complex;
        if (!assemble_sparse_reduction(*source, map, p_complex, error)) throw std::runtime_error(error);
        validate_and_symmetrize_hermitian(p_complex, map.free_count, "GPU real P2 Poisson operator");
        std::vector<double> p = column_major(p_complex, map.free_count, map.free_count);
        std::vector<double> b(pq, 0.0);
        std::vector<double> trial(checked_product(static_cast<std::size_t>(ctx.mesh.n_nodes), 3u), 0.0);
        mfem::Vector *assembled = nullptr;
        for (std::size_t col = 0; col < dofs; ++col) {
            workspace->check_interrupt();
            std::fill(trial.begin(), trial.end(), 0.0);
            for (std::size_t node = 0; node < spin_map.size(); ++node) {
                if (spin_map[node] == col / 3u) trial[3u * node + col % 3u] = 1.0;
            }
            if (!assemble_demag_poisson_rhs(ctx, trial, assembled, error) || assembled == nullptr ||
                assembled->Size() != static_cast<int>(map.full_count)) {
                if (error.empty()) error = "GPU orbit could not assemble source P2 Poisson basis RHS";
                throw std::runtime_error(error);
            }
            // MFEM may leave the linear form/device assignment current only on CUDA.
            // operator[] does not synchronize dual storage.
            const auto *host_rhs = assembled->HostRead();
            for (std::size_t row = 0; row < map.full_count; ++row) {
                const auto reduced = map.full_to_free[row];
                if (reduced != kInactive) b[col * map.free_count + reduced] += host_rhs[row];
            }
        }
        require_finite(p, "GPU P2 Poisson matrix");
        require_finite(b, "GPU P2 Poisson source operator");
        poisson_p_real = Buffer<double>(*workspace, p.size());
        poisson_p_real.upload(p.data(), p.size());
        factor_real(*workspace, poisson_lu_real, poisson_pivots_real, p.data(), map.free_count,
                    "cusolverDnDgetrf(P2 Poisson)");
        real_rhs_scratch = Buffer<double>(*workspace, checked_product(map.free_count, kBatchColumns));
        real_solution_scratch = Buffer<double>(*workspace, checked_product(map.free_count, kBatchColumns));
        real_residual_scratch = Buffer<double>(*workspace, kBatchColumns);
        real_info_scratch = Buffer<int>(*workspace, 1u);
        host_residual_scratch.resize(kBatchColumns);
        rhs_b_real = Buffer<double>(*workspace, b.size());
        rhs_b_real.upload(b.data(), b.size());
        std::vector<double> r(pq);
        if (ctx.material_fields.Ms_field.empty() && ctx.material_fields.Ms_element_field.empty()) {
            // For scalar Ms the magnetic recovery is the negative mass-weighted
            // adjoint. B already includes Ms and both periodic restrictions.
            for (std::size_t col = 0; col < map.free_count; ++col)
                for (std::size_t row = 0; row < dofs; ++row)
                    r[col * dofs + row] = -b[row * map.free_count + col] / class_mass[row / 3u];
        } else {
            // Keep the material-specific MFEM quadrature for nodal and DG0 Ms.
            std::vector<double> zero_m(trial.size(), 0.0);
            std::vector<double> response;
            mfem::Vector potential(static_cast<int>(map.full_count));
            double energy = 0.0;
            for (std::size_t col = 0; col < map.free_count; ++col) {
                workspace->check_interrupt();
                auto *values = potential.HostWrite();
                for (std::size_t full = 0; full < map.full_count; ++full) {
                    values[full] = map.full_to_free[full] == col ? 1.0 : 0.0;
                }
                if (!recover_demag_poisson_field(ctx, potential, response, energy, zero_m,
                        nullptr, error, nullptr) || response.size() != zero_m.size()) {
                    if (error.empty()) error = "GPU P2 Poisson recovery map construction failed";
                    throw std::runtime_error(error);
                }
                for (std::size_t row = 0; row < spins; ++row) {
                    const auto node = orbit_nodes[row];
                    if (node >= static_cast<std::size_t>(ctx.mesh.n_nodes))
                        throw std::runtime_error("GPU P2 recovery spin representative is outside the mesh");
                    for (std::size_t component = 0; component < 3u; ++component)
                        r[col * dofs + row * 3u + component] = response[3u * node + component];
                }
            }
        }
        require_finite(r, "GPU P2 recovery operator");
        recovery_real = Buffer<double>(*workspace, r.size());
        recovery_real.upload(r.data(), r.size());
        base_demag = true;
    }

    void build_complex_poisson(
        Context &ctx, const std::vector<std::size_t> &spin_map,
        const double q[3], std::string &error)
    {
        PotentialMap map;
        if (!build_potential_map(ctx, true, q, map, error)) throw std::runtime_error(error);
        std::size_t p2 = 0u;
        if (!checked_square(map.free_count, p2)) throw std::overflow_error("GPU Bloch P2 matrix size overflow");
        const auto pq = checked_product(map.free_count, dofs);
        StorageEstimate estimate;
        estimate.add<Complex64>(checked_product(2u, p2));
        estimate.add<Complex64>(pq);
        estimate.add<Complex64>(checked_product(checked_product(map.free_count, kBatchColumns), 2u));
        estimate.add<Complex64>(checked_product(dofs, kBatchColumns));
        estimate.add<double>(kBatchColumns);
        estimate.require_available("GPU signed-Q P2 Poisson direct operator");
        auto *source = static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.poisson_bc_op);
        std::vector<HostComplex> p;
        if (!assemble_sparse_reduction(*source, map, p, error)) throw std::runtime_error(error);
        validate_and_symmetrize_hermitian(p, map.free_count, "GPU signed-Q P2 Poisson operator");
        auto p_col = column_major_complex(p, map.free_count, map.free_count);

        // The signed Bloch source requires uniform magnetic Ms, as in the CPU operator.
        const auto &nodal_ms = ctx.material_fields.Ms_field;
        const auto &element_ms = ctx.material_fields.Ms_element_field;
        const auto &mask = ctx.mesh.magnetic_element_mask;
        if ((!nodal_ms.empty() && nodal_ms.size() != spin_map.size()) ||
            (!element_ms.empty() && element_ms.size() != mask.size()))
            throw std::runtime_error("signed-Q P2 demag material layout disagrees with the source mesh");
        double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
        if (!nodal_ms.empty()) {
            const auto first = std::find(spin_map.begin(), spin_map.end(), 0u);
            if (first == spin_map.end()) throw std::runtime_error("signed-Q Poisson has no magnetic source nodes");
            uniform_ms = nodal_ms[static_cast<std::size_t>(first - spin_map.begin())];
        } else if (!element_ms.empty()) {
            const auto first = std::find(mask.begin(), mask.end(), 1u);
            if (first == mask.end()) throw std::runtime_error("signed-Q Poisson has no magnetic source elements");
            uniform_ms = element_ms[static_cast<std::size_t>(first - mask.begin())];
        }
        if (!std::isfinite(uniform_ms) || uniform_ms <= 0.0)
            throw std::runtime_error("signed-Q P2 demag requires positive finite uniform Ms");
        const auto uniform = [uniform_ms](double x) {
            return std::isfinite(x) && std::abs(x - uniform_ms) <= 1.0e-12 * uniform_ms;
        };
        for (std::size_t node = 0; node < nodal_ms.size(); ++node)
            if (spin_map[node] < spins && !uniform(nodal_ms[node]))
                throw std::runtime_error("signed-Q P2 demag requires uniform nodal Ms");
        for (std::size_t elem = 0; elem < element_ms.size(); ++elem)
            if (mask[elem] != 0u && !uniform(element_ms[elem]))
                throw std::runtime_error("signed-Q P2 demag requires uniform magnetic element Ms");

        const auto *mesh = ctx.poisson_demag.potential_fes->GetMesh();
        std::vector<std::array<double, 3>> vertex_translation, potential_translation;
        std::vector<std::uint32_t> potential_class;
        std::uint64_t class_count = 0u;
        if (!build_periodic_vertex_translations_from_mesh(
                *mesh, ctx.mesh.periodic_reduced_node.data(), ctx.mesh.periodic_reduced_node_count,
                ctx.mesh.periodic_node_pairs.data(), ctx.mesh.periodic_node_pairs.size(),
                vertex_translation, error) ||
            !build_periodic_potential_dof_classes(
                *mesh, *ctx.poisson_demag.potential_fes, ctx.mesh.periodic_reduced_node.data(),
                ctx.mesh.periodic_reduced_node_count, vertex_translation, potential_class,
                potential_translation, class_count, error)) throw std::runtime_error(error);
        std::vector<HostComplex> spin_phase(spin_map.size(), HostComplex(1.0, 0.0));
        auto *state_mesh = static_cast<mfem::Mesh *>(ctx.mfem_context.mesh);
        if (state_mesh == nullptr || state_mesh->GetNV() != static_cast<int>(spin_map.size()))
            throw std::runtime_error("signed-Q spin phase mesh does not match P1 state nodes");
        for (std::size_t node = 0; node < spin_map.size(); ++node) {
            const int rep = static_cast<int>(ctx.mesh.periodic_representative_nodes[
                ctx.mesh.periodic_reduced_node[node]]);
            const double *x = state_mesh->GetVertex(static_cast<int>(node));
            const double *xr = state_mesh->GetVertex(rep);
            const double angle = q[0] * (x[0] - xr[0]) + q[1] * (x[1] - xr[1]) + q[2] * (x[2] - xr[2]);
            spin_phase[node] = std::polar(1.0, -angle);
        }
        std::vector<HostComplex> b(pq, HostComplex{});
        std::vector<double> trial(checked_product(spin_map.size(), 3u), 0.0);
        mfem::Vector *assembled = nullptr;
        for (std::size_t col = 0; col < dofs; ++col) {
            workspace->check_interrupt();
            for (unsigned part = 0; part < 2u; ++part) {
                std::fill(trial.begin(), trial.end(), 0.0);
                for (std::size_t node = 0; node < spin_map.size(); ++node) {
                    if (spin_map[node] == col / 3u) {
                        trial[3u * node + col % 3u] = part == 0u ? spin_phase[node].real() : spin_phase[node].imag();
                    }
                }
                if (!assemble_demag_poisson_rhs(ctx, trial, assembled, error) || assembled == nullptr ||
                    assembled->Size() != static_cast<int>(map.full_count)) {
                    if (error.empty()) error = "signed-Q P2 Poisson source RHS assembly failed";
                    throw std::runtime_error(error);
                }
                const auto *host_rhs = assembled->HostRead();
                for (std::size_t full = 0; full < map.full_count; ++full) {
                    const auto row = map.full_to_free[full];
                    if (row == kInactive) continue;
                    const HostComplex z = std::conj(map.phase[full]) * host_rhs[full];
                    b[row * dofs + col] += part == 0u ? z : HostComplex(0.0, 1.0) * z;
                }
            }
        }
        require_finite(b, "GPU signed-Q P2 source operator");
        if (spin_mass.size() == 0u) {
            spin_mass = Buffer<double>(*workspace, class_mass.size());
            spin_mass.upload(class_mass.data(), class_mass.size());
        }
        auto b_col = column_major_complex(b, map.free_count, dofs);
        poisson_p_complex = Buffer<Complex64>(*workspace, p_col.size());
        poisson_p_complex.upload(p_col.data(), p_col.size());
        factor_complex(*workspace, poisson_lu_complex, poisson_pivots_complex,
                       p_col.data(), map.free_count, "cusolverDnZgetrf(signed-Q P2 Poisson)");
        complex_rhs_scratch = Buffer<Complex64>(*workspace, checked_product(map.free_count, kBatchColumns));
        complex_solution_scratch = Buffer<Complex64>(*workspace, checked_product(map.free_count, kBatchColumns));
        complex_feedback_scratch = Buffer<Complex64>(*workspace, checked_product(dofs, kBatchColumns));
        complex_residual_scratch = Buffer<double>(*workspace, kBatchColumns);
        complex_info_scratch = Buffer<int>(*workspace, 1u);
        host_residual_scratch.resize(kBatchColumns);
        rhs_b_complex = Buffer<Complex64>(*workspace, b_col.size());
        rhs_b_complex.upload(b_col.data(), b_col.size());
        periodic_demag_ready = true;
    }

    void apply_real(
        const Buffer<double> &p, const Buffer<double> &lu, const Buffer<int> &pivots,
        const Buffer<double> &b, const Buffer<double> *recovery,
        const double *input, std::size_t columns, double *output,
        std::uint64_t solver_bit)
    {
        if (columns == 0u) return;
        std::size_t p_count = p.size() == 0u ? 0u : static_cast<std::size_t>(std::sqrt(static_cast<double>(p.size())));
        if (p_count == 0u || p_count * p_count != p.size() || b.size() != p_count * dofs)
            throw std::runtime_error("GPU real Poisson operator storage has inconsistent dimensions");
        for (std::size_t first = 0; first < columns; first += kBatchColumns) {
            workspace->check_interrupt();
            const auto nrhs = std::min(kBatchColumns, columns - first);
            auto &rhs = real_rhs_scratch;
            auto &solution = real_solution_scratch;
            auto &residual = real_residual_scratch;
            auto &info = real_info_scratch;
            const auto used = checked_product(p_count, nrhs);
            if (rhs.size() < used || solution.size() < used || residual.size() < nrhs || info.size() != 1u)
                throw std::runtime_error("GPU real Poisson solve scratch is undersized");
            const double one = 1.0, zero = 0.0;
            check_blas(cublasDgemm(workspace->blas(), CUBLAS_OP_N, CUBLAS_OP_N,
                static_cast<int>(p_count), static_cast<int>(nrhs), static_cast<int>(dofs),
                &one, b.data(), static_cast<int>(p_count), input + first * dofs,
                static_cast<int>(dofs), &zero, rhs.data(), static_cast<int>(p_count)),
                "assemble GPU P2 Poisson RHS batch");
            solution.copy_from(rhs.data(), used);
            {
                ScopedTimer timer(*workspace, workspace->stats().linear_solve_seconds);
                check_solver(cusolverDnDgetrs(workspace->solver(), CUBLAS_OP_N,
                    static_cast<int>(p_count), static_cast<int>(nrhs), lu.data(),
                    static_cast<int>(p_count), pivots.data(), solution.data(),
                    static_cast<int>(p_count), info.data()), "cusolverDnDgetrs(P2 Poisson)");
                int host_info = 0;
                info.download(&host_info, 1u);
                if (host_info != 0) throw std::runtime_error("GPU P2 Poisson solve failed with info=" + std::to_string(host_info));
                linear_cuda::residual_real(p.data(), rhs.data(), solution.data(),
                    p_count, nrhs, residual.data(), *workspace);
                residual.download(host_residual_scratch.data(), nrhs);
                note_residuals(host_residual_scratch.data(), nrhs, static_cast<std::uint32_t>(solver_bit));
            }
            if (recovery != nullptr && recovery->size() != 0u) {
                check_blas(cublasDgemm(workspace->blas(), CUBLAS_OP_N, CUBLAS_OP_N,
                    static_cast<int>(dofs), static_cast<int>(nrhs), static_cast<int>(p_count),
                    &one, recovery->data(), static_cast<int>(dofs), solution.data(),
                    static_cast<int>(p_count), &one, output + first * dofs,
                    static_cast<int>(dofs)), "recover GPU P2 demag field batch");
            }
        }
    }

    void apply_complex(
        const Complex64 *input, std::size_t columns, Complex64 *output)
    {
        if (columns == 0u || !periodic_demag_ready) return;
        const std::size_t p_count = static_cast<std::size_t>(std::sqrt(static_cast<double>(poisson_lu_complex.size())));
        if (p_count == 0u || p_count * p_count != poisson_lu_complex.size() ||
            rhs_b_complex.size() != p_count * dofs)
            throw std::runtime_error("GPU complex Poisson operator storage has inconsistent dimensions");
        for (std::size_t first = 0; first < columns; first += kBatchColumns) {
            workspace->check_interrupt();
            const auto nrhs = std::min(kBatchColumns, columns - first);
            auto &rhs = complex_rhs_scratch;
            auto &solution = complex_solution_scratch;
            auto &residual = complex_residual_scratch;
            auto &info = complex_info_scratch;
            const auto used = checked_product(p_count, nrhs);
            if (rhs.size() < used || solution.size() < used || residual.size() < nrhs || info.size() != 1u)
                throw std::runtime_error("GPU complex Poisson solve scratch is undersized");
            const cuDoubleComplex one{1.0, 0.0}, zero{0.0, 0.0};
            check_blas(cublasZgemm(workspace->blas(), CUBLAS_OP_N, CUBLAS_OP_N,
                static_cast<int>(p_count), static_cast<int>(nrhs), static_cast<int>(dofs),
                &one, reinterpret_cast<const cuDoubleComplex *>(rhs_b_complex.data()),
                static_cast<int>(p_count), reinterpret_cast<const cuDoubleComplex *>(input + first * dofs),
                static_cast<int>(dofs), &zero, reinterpret_cast<cuDoubleComplex *>(rhs.data()),
                static_cast<int>(p_count)), "assemble signed-Q GPU P2 Poisson RHS batch");
            solution.copy_from(rhs.data(), used);
            {
                ScopedTimer timer(*workspace, workspace->stats().linear_solve_seconds);
                check_solver(cusolverDnZgetrs(workspace->solver(), CUBLAS_OP_N,
                    static_cast<int>(p_count), static_cast<int>(nrhs),
                    reinterpret_cast<const cuDoubleComplex *>(poisson_lu_complex.data()),
                    static_cast<int>(p_count), poisson_pivots_complex.data(),
                    reinterpret_cast<cuDoubleComplex *>(solution.data()),
                    static_cast<int>(p_count), info.data()), "cusolverDnZgetrs(signed-Q P2 Poisson)");
                int host_info = 0;
                info.download(&host_info, 1u);
                if (host_info != 0) throw std::runtime_error("signed-Q GPU P2 Poisson solve failed with info=" + std::to_string(host_info));
                linear_cuda::residual_complex(poisson_p_complex.data(), rhs.data(), solution.data(),
                    p_count, nrhs, residual.data(), *workspace);
                residual.download(host_residual_scratch.data(), nrhs);
                note_residuals(host_residual_scratch.data(), nrhs, kPoissonComplexBit);
            }
            auto &feedback = complex_feedback_scratch;
            if (feedback.size() < checked_product(dofs, nrhs))
                throw std::runtime_error("GPU complex Poisson feedback scratch is undersized");
            check_blas(cublasZgemm(workspace->blas(), CUBLAS_OP_C, CUBLAS_OP_N,
                static_cast<int>(dofs), static_cast<int>(nrhs), static_cast<int>(p_count),
                &one, reinterpret_cast<const cuDoubleComplex *>(rhs_b_complex.data()),
                static_cast<int>(p_count), reinterpret_cast<const cuDoubleComplex *>(solution.data()),
                static_cast<int>(p_count), &zero, reinterpret_cast<cuDoubleComplex *>(feedback.data()),
                static_cast<int>(dofs)), "apply signed-Q GPU P2 Poisson adjoint");
            linear_cuda::add_complex_field(feedback.data(), spin_mass.data(), dofs,
                first, nrhs, output, *workspace);
        }
    }
};

OrbitFieldLinearOps::OrbitFieldLinearOps(Workspace &workspace, std::size_t spin_count)
    : impl_(std::make_unique<Impl>(workspace, spin_count))
{
    if (spin_count == 0u) throw std::invalid_argument("OrbitFieldLinearOps needs at least one spin");
}
OrbitFieldLinearOps::~OrbitFieldLinearOps() = default;
OrbitFieldLinearOps::OrbitFieldLinearOps(OrbitFieldLinearOps &&) noexcept = default;
OrbitFieldLinearOps &OrbitFieldLinearOps::operator=(OrbitFieldLinearOps &&) noexcept = default;

bool OrbitFieldLinearOps::prepare_base(
    Context &context, bool periodic_cell, const std::vector<double> &nodal_ms_mass,
    const std::vector<std::size_t> &magnetic_nodes,
    const std::vector<std::size_t> &orbit_nodes,
    const std::vector<std::size_t> &spin_index_by_node,
    std::string &error)
{
    if (!impl_ || impl_->spins == 0u || orbit_nodes.size() != impl_->spins ||
        spin_index_by_node.size() != static_cast<std::size_t>(context.mesh.n_nodes) ||
        magnetic_nodes.empty() || nodal_ms_mass.size() != spin_index_by_node.size()) {
        error = "GPU orbit linear field received inconsistent prepared spin maps";
        return false;
    }
    auto &ops = *impl_;
    ops.periodic = periodic_cell;
    ops.base_ready = false;
    ops.base_demag = false;
    ops.periodic_exchange_ready = false;
    ops.periodic_demag_ready = false;
    try {
        // Reuse the exact nodal masses from orbit preparation in Gamma and
        // every signed sector. A seam contributes once for each full node.
        ops.class_mass.assign(ops.spins, 0.0);
        ops.spin_mass = Buffer<double>{};
        for (const auto node : magnetic_nodes) {
            if (node >= nodal_ms_mass.size() || spin_index_by_node[node] >= ops.spins ||
                !std::isfinite(nodal_ms_mass[node]) || nodal_ms_mass[node] <= 0.0)
                throw std::runtime_error("GPU orbit field requires positive finite magnetic nodal masses");
            ops.class_mass[spin_index_by_node[node]] += nodal_ms_mass[node];
        }
        for (const double mass : ops.class_mass)
            if (!std::isfinite(mass) || mass <= 0.0)
                throw std::runtime_error("GPU orbit field requires positive finite magnetic class masses");
        if (context.demag.enabled) {
            if (context.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET) {
                error = "GPU nonlinear orbit P2 demag supports only the Dirichlet airbox realization";
                return false;
            }
            const double q_gamma[3] = {0.0, 0.0, 0.0};
            ops.build_real_poisson(context, periodic_cell, spin_index_by_node,
                orbit_nodes, periodic_cell ? q_gamma : nullptr, error);
            ops.periodic_demag_ready = periodic_cell;
        }
        if (periodic_cell && context.exchange.enabled) {
            const std::size_t nodes = spin_index_by_node.size();
            std::vector<HostComplex> node_phase(nodes, HostComplex(1.0, 0.0));
            auto *form = static_cast<mfem::BilinearForm *>(context.exchange.mfem.exchange_form);
            auto *mass_form = static_cast<mfem::BilinearForm *>(context.exchange.mfem.mass_form);
            if (form == nullptr || !form->SpMat().Finalized() ||
                (context.exchange.mfem.use_consistent_mass && (mass_form == nullptr || !mass_form->SpMat().Finalized()))) {
                error = "periodic GPU exchange requires the source assembled P1 stiffness and selected mass forms";
                return false;
            }
            auto stiffness = project_p1_form(form->SpMat(), spin_index_by_node,
                node_phase, ops.spins, error);
            if (!error.empty()) return false;
            std::vector<double> result;
            if (context.exchange.mfem.use_consistent_mass) {
                auto mass = project_p1_form(mass_form->SpMat(), spin_index_by_node,
                    node_phase, ops.spins, error);
                if (!error.empty()) return false;
                validate_and_symmetrize_hermitian(mass, ops.spins, "periodic Gamma GPU exchange mass");
                std::vector<double> mass_real = column_major(mass, ops.spins, ops.spins);
                auto stiffness_real = column_major(stiffness, ops.spins, ops.spins);
                Buffer<double> mass_factor, k_device(*ops.workspace, stiffness_real.size());
                factor_spd_real(*ops.workspace, mass_factor, mass_real.data(), ops.spins,
                                "cusolverDnDpotrf(periodic Gamma exchange mass)");
                k_device.upload(stiffness_real.data(), stiffness_real.size());
                solve_spd_real(*ops.workspace, mass_factor, ops.spins, k_device.data(), ops.spins,
                               "cusolverDnDpotrs(periodic Gamma exchange mass)");
                Buffer<double> row_scale(*ops.workspace, ops.spins);
                std::vector<double> ones(ops.spins, 1.0);
                row_scale.upload(ones.data(), ones.size());
                linear_cuda::scale_real_matrix(k_device.data(), ops.spins, ops.spins,
                    row_scale.data(), -2.0 / kMu0, *ops.workspace);
                ops.exchange_gamma_real = std::move(k_device);
            } else {
                result = column_major(stiffness, ops.spins, ops.spins);
                for (std::size_t col = 0; col < ops.spins; ++col)
                    for (std::size_t row = 0; row < ops.spins; ++row)
                        result[col * ops.spins + row] *= (-2.0 / kMu0) / ops.class_mass[row];
                ops.exchange_gamma_real = Buffer<double>(*ops.workspace, result.size());
                ops.exchange_gamma_real.upload(result.data(), result.size());
            }
            ops.periodic_exchange_ready = true;
        }
        ops.base_ready = true;
        return true;
    } catch (const std::exception &e) {
        error = e.what();
        return false;
    }
}

bool OrbitFieldLinearOps::prepare_periodic_bloch(
    Context &context, const std::vector<std::size_t> &spin_index_by_node,
    const double q[3], std::string &error)
{
    if (!impl_ || !impl_->base_ready || !impl_->periodic || q == nullptr ||
        spin_index_by_node.size() != context.mesh.n_nodes ||
        !std::all_of(q, q + 3u, [](double x) { return std::isfinite(x); })) {
        error = "GPU periodic-cell Bloch operator requires a prepared periodic driven field and finite Q";
        return false;
    }
    auto &ops = *impl_;
    ops.prepared_q = {q[0], q[1], q[2]};
    const double q_norm = std::hypot(q[0], q[1], q[2]);
    ops.bloch_q_zero = q_norm == 0.0;
    ops.exchange_bloch_complex = Buffer<Complex64>{};
    ops.poisson_lu_complex = Buffer<Complex64>{};
    ops.poisson_p_complex = Buffer<Complex64>{};
    ops.rhs_b_complex = Buffer<Complex64>{};
    ops.poisson_pivots_complex = Buffer<int>{};
    ops.complex_rhs_scratch = Buffer<Complex64>{};
    ops.complex_solution_scratch = Buffer<Complex64>{};
    ops.complex_feedback_scratch = Buffer<Complex64>{};
    ops.complex_residual_scratch = Buffer<double>{};
    ops.complex_info_scratch = Buffer<int>{};
    ops.periodic_demag_ready = ops.base_demag;
    try {
        if (ops.bloch_q_zero) {
            ops.periodic_demag_ready = ops.base_demag;
            return true;
        }
        auto *mesh = static_cast<mfem::Mesh *>(context.mfem_context.mesh);
        if (mesh == nullptr || context.mesh.nodes_xyz.size() != 3u * spin_index_by_node.size()) {
            error = "signed-Q GPU exchange requires the prepared source P1 mesh coordinates";
            return false;
        }
        std::vector<HostComplex> node_phase(spin_index_by_node.size(), HostComplex(1.0, 0.0));
        for (std::size_t node = 0; node < spin_index_by_node.size(); ++node) {
            const auto cls = context.mesh.periodic_reduced_node[node];
            if (cls >= context.mesh.periodic_representative_nodes.size()) {
                error = "signed-Q GPU exchange found an invalid periodic P1 class";
                return false;
            }
            const auto rep = context.mesh.periodic_representative_nodes[cls];
            double angle = 0.0;
            for (std::size_t axis = 0; axis < 3u; ++axis)
                angle += q[axis] * (context.mesh.nodes_xyz[3u * node + axis] -
                                    context.mesh.nodes_xyz[3u * rep + axis]);
            if (!std::isfinite(angle)) {
                error = "signed-Q GPU exchange phase is non-finite";
                return false;
            }
            node_phase[node] = std::polar(1.0, -angle);
        }
        if (context.exchange.enabled) {
            auto *form = static_cast<mfem::BilinearForm *>(context.exchange.mfem.exchange_form);
            auto *mass_form = static_cast<mfem::BilinearForm *>(context.exchange.mfem.mass_form);
            if (form == nullptr || !form->SpMat().Finalized() ||
                (context.exchange.mfem.use_consistent_mass && (mass_form == nullptr || !mass_form->SpMat().Finalized()))) {
                error = "signed-Q GPU exchange requires the source assembled P1 stiffness and selected mass forms";
                return false;
            }
            auto stiffness = project_p1_form(form->SpMat(), spin_index_by_node, node_phase, ops.spins, error);
            if (!error.empty()) return false;
            if (context.exchange.mfem.use_consistent_mass) {
                auto mass = project_p1_form(mass_form->SpMat(), spin_index_by_node, node_phase, ops.spins, error);
                if (!error.empty()) return false;
                validate_and_symmetrize_hermitian(mass, ops.spins, "signed-Q GPU exchange mass");
                auto mass_col = column_major_complex(mass, ops.spins, ops.spins);
                auto stiffness_col = column_major_complex(stiffness, ops.spins, ops.spins);
                Buffer<Complex64> mass_factor;
                factor_spd_complex(*ops.workspace, mass_factor, mass_col.data(), ops.spins,
                                   "cusolverDnZpotrf(signed-Q exchange mass)");
                Buffer<Complex64> k_device(*ops.workspace, stiffness_col.size());
                k_device.upload(stiffness_col.data(), stiffness_col.size());
                solve_spd_complex(*ops.workspace, mass_factor, ops.spins, k_device.data(), ops.spins,
                                  "cusolverDnZpotrs(signed-Q exchange mass)");
                Buffer<double> row_scale(*ops.workspace, ops.spins);
                std::vector<double> ones(ops.spins, 1.0);
                row_scale.upload(ones.data(), ones.size());
                linear_cuda::scale_complex_matrix(k_device.data(), ops.spins, ops.spins,
                    row_scale.data(), -2.0 / kMu0, *ops.workspace);
                ops.exchange_bloch_complex = std::move(k_device);
            } else {
                auto result = column_major_complex(stiffness, ops.spins, ops.spins);
                for (std::size_t col = 0; col < ops.spins; ++col)
                    for (std::size_t row = 0; row < ops.spins; ++row) {
                        auto &value = result[col * ops.spins + row];
                        const double scale = (-2.0 / kMu0) / ops.class_mass[row];
                        value.real *= scale;
                        value.imag *= scale;
                    }
                ops.exchange_bloch_complex = Buffer<Complex64>(*ops.workspace, result.size());
                ops.exchange_bloch_complex.upload(result.data(), result.size());
            }
            ops.periodic_exchange_ready = true;
        } else {
            ops.periodic_exchange_ready = false;
        }
        if (context.demag.enabled) {
            ops.build_complex_poisson(context, spin_index_by_node, q, error);
            ops.periodic_demag_ready = true;
        } else {
            ops.periodic_demag_ready = false;
        }
        return true;
    } catch (const std::exception &e) {
        error = e.what();
        return false;
    }
}

void OrbitFieldLinearOps::add_base_field(const double *m, std::size_t phases, double *h)
{
    if (!impl_ || !impl_->base_ready || m == nullptr || h == nullptr || phases == 0u)
        throw std::runtime_error("GPU base linear field called with invalid or unprepared inputs");
    auto &ops = *impl_;
    if (ops.periodic && ops.periodic_exchange_ready)
        linear_cuda::exchange_real(ops.exchange_gamma_real.data(), m, ops.spins, 0u, phases, h, *ops.workspace);
    if (ops.base_demag)
        ops.apply_real(ops.poisson_p_real, ops.poisson_lu_real, ops.poisson_pivots_real,
            ops.rhs_b_real, &ops.recovery_real, m, phases, h, kPoissonRealBit);
}

void OrbitFieldLinearOps::add_base_jvp(
    const double *m, const double *dm, std::size_t phases,
    std::size_t directions, double *dh)
{
    if (!impl_ || !impl_->base_ready || m == nullptr || dm == nullptr || dh == nullptr ||
        phases == 0u || directions == 0u)
        throw std::runtime_error("GPU base linear JVP called with invalid or unprepared inputs");
    auto &ops = *impl_;
    const auto columns = checked_product(phases, directions);
    if (ops.periodic && ops.periodic_exchange_ready)
        linear_cuda::exchange_real(ops.exchange_gamma_real.data(), dm, ops.spins, 0u, columns, dh, *ops.workspace);
    if (ops.base_demag)
        ops.apply_real(ops.poisson_p_real, ops.poisson_lu_real, ops.poisson_pivots_real,
            ops.rhs_b_real, &ops.recovery_real, dm, columns, dh, kPoissonRealBit);
}

void OrbitFieldLinearOps::add_periodic_bloch_jvp(
    const Complex64 *dm, std::size_t phases, std::size_t directions, Complex64 *dh)
{
    if (!impl_ || !impl_->periodic || impl_->bloch_q_zero || dm == nullptr || dh == nullptr ||
        phases == 0u || directions == 0u)
        throw std::runtime_error("GPU signed-Q Bloch JVP called without its prepared nonzero-Q operator");
    auto &ops = *impl_;
    const auto columns = checked_product(phases, directions);
    if (ops.periodic_exchange_ready)
        linear_cuda::exchange_complex(ops.exchange_bloch_complex.data(), dm,
            ops.spins, 0u, columns, dh, *ops.workspace);
    if (ops.periodic_demag_ready) ops.apply_complex(dm, columns, dh);
}

bool OrbitFieldLinearOps::periodic_q_matches(const double q[3]) const noexcept
{
    return impl_ != nullptr && impl_->periodic && q != nullptr &&
        std::all_of(q, q + 3u, [](double x) { return std::isfinite(x); }) &&
        q[0] == impl_->prepared_q[0] && q[1] == impl_->prepared_q[1] && q[2] == impl_->prepared_q[2];
}
bool OrbitFieldLinearOps::has_periodic_exchange() const noexcept
{
    return impl_ != nullptr && impl_->periodic && impl_->periodic_exchange_ready;
}
bool OrbitFieldLinearOps::has_base_demag() const noexcept { return impl_ != nullptr && impl_->base_demag; }
bool OrbitFieldLinearOps::has_periodic_demag() const noexcept
{
    return impl_ != nullptr && impl_->periodic && impl_->periodic_demag_ready;
}
std::uint64_t OrbitFieldLinearOps::poisson_rhs_count() const noexcept
{
    return impl_ != nullptr ? impl_->poisson_rhs : 0u;
}
double OrbitFieldLinearOps::poisson_max_relative_residual() const noexcept
{
    return impl_ != nullptr ? impl_->poisson_max_residual : 0.0;
}
std::uint32_t OrbitFieldLinearOps::poisson_solver_mask() const noexcept
{
    return impl_ != nullptr ? impl_->poisson_mask : 0u;
}

} // namespace fullmag::fem::nonlinear::gpu
