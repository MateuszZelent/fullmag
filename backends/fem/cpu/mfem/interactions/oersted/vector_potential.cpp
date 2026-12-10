#include "cpu/mfem/interactions/oersted/vector_potential.hpp"

#include "cpu/mfem/runtime/hypre_host_policy.hpp"

#include <mfem.hpp>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <list>
#include <memory>
#include <mutex>
#include <optional>
#include <sstream>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#if defined(FULLMAG_FEM_CUDSS_POISSON_ENABLED) && FULLMAG_FEM_CUDSS_POISSON_ENABLED && \
    defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
#define FULLMAG_OEF2_HAS_CUDSS 1
#include <cuda_runtime.h>
#else
#define FULLMAG_OEF2_HAS_CUDSS 0
#endif

#if defined(FULLMAG_OET0_DISABLE_MPI) && FULLMAG_OET0_DISABLE_MPI
#define FULLMAG_OEF2_DISABLE_MPI 1
#else
#define FULLMAG_OEF2_DISABLE_MPI 0
#endif

#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK && \
    defined(MFEM_USE_MPI) && !FULLMAG_OEF2_DISABLE_MPI
#define FULLMAG_OEF2_HAS_MPI 1
#include "cpu/mfem/runtime/mpi_init.hpp"
#include <mpi.h>
#else
#define FULLMAG_OEF2_HAS_MPI 0
#endif

#if defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC && \
    !FULLMAG_OEF2_DISABLE_MPI
#define FULLMAG_OEF2_HAS_PETSC 1
#else
#define FULLMAG_OEF2_HAS_PETSC 0
#endif

#if FULLMAG_OEF2_HAS_MPI && defined(__unix__)
#include <sys/socket.h>
#include <unistd.h>
#endif

namespace fullmag::fem::oersted {
namespace {

using SteadyClock = std::chrono::steady_clock;
using fullmag::fem::multiphysics::SparseCpuBackendPolicy;
using fullmag::fem::multiphysics::SparseExecutionTarget;
using fullmag::fem::multiphysics::SparseLinearSolver;
using fullmag::fem::multiphysics::SparseMatrixKind;
using fullmag::fem::multiphysics::SparseSolveConfig;
using fullmag::fem::multiphysics::assemble_equilibrated_saddle_point_csr;
using fullmag::fem::multiphysics::compute_saddle_point_equilibration_beta;

double elapsed_ms(SteadyClock::time_point start) noexcept
{
    return std::chrono::duration<double, std::milli>(SteadyClock::now() - start).count();
}

void require(bool condition, const std::string &message)
{
    if (!condition) {
        throw std::invalid_argument(message);
    }
}

// Negative entries hold component sizes. Volume cells join across faces and
// boundary faces join across edges, so a shared vertex cannot connect shells.
int component_root(std::vector<int> &parents, int node)
{
    int root = node;
    while (parents[root] >= 0) {
        root = parents[root];
    }
    while (node != root) {
        const int next = parents[node];
        parents[node] = root;
        node = next;
    }
    return root;
}

bool join_components(std::vector<int> &parents, int left, int right)
{
    left = component_root(parents, left);
    right = component_root(parents, right);
    if (left == right) {
        return false;
    }
    if (parents[left] > parents[right]) {
        std::swap(left, right);
    }
    parents[left] += parents[right];
    parents[right] = left;
    return true;
}

void validate_options(
    const VectorPotentialOptions &options,
    const mfem::Mesh &mesh,
    const fullmag::fem::transport::ConservativeCurrentView &source)
{
    require(options.boundary_gauge_variant == "tangential_A_h1_0.v1",
        "OE-F2 only implements the baseline tangential_A_h1_0.v1 gauge");
    require(std::isfinite(options.mu0_si) && options.mu0_si > 0.0,
        "OE-F2 mu0 must be finite and positive");
    require(std::isfinite(options.relative_tolerance) &&
            options.relative_tolerance > 0.0,
        "OE-F2 relative tolerance must be finite and positive");
    require(options.maximum_nd_dofs > 0 && options.maximum_h1_dofs > 0,
        "OE-F2 DOF limits must be positive");
    require(options.execution_target == SparseExecutionTarget::Cpu ||
            options.execution_target == SparseExecutionTarget::GpuCudss,
        "OE-F2 received an unsupported SparseExecutionTarget");
    require(options.cpu_backend == SparseCpuBackendPolicy::Auto ||
            options.cpu_backend == SparseCpuBackendPolicy::PetscMumps ||
            options.cpu_backend == SparseCpuBackendPolicy::Hypre ||
            options.cpu_backend == SparseCpuBackendPolicy::MfemSerial,
        "OE-F2 received an unsupported SparseCpuBackendPolicy");
    require(source.space().GetMesh() == &mesh,
        "OE-F2 source view and airbox must use the same mesh");
    require(mesh.Dimension() == 3,
        "OE-F2 exact-sequence baseline requires a three-dimensional mesh");
    require(source.field().FESpace() != nullptr &&
            source.field().FESpace()->FEColl() != nullptr &&
            source.field().FESpace()->FEColl()->Name() ==
                std::string("RT_3D_P0"),
        "OE-F2 requires the certified RT0 current view");
}

struct MeshBounds {
    std::array<double, 3> min_xyz{0.0, 0.0, 0.0};
    double diameter = 0.0;
};

MeshBounds compute_mesh_bounds(const mfem::Mesh &mesh)
{
    const int nv = mesh.GetNV();
    require(nv > 0, "OE-F2 mesh has no vertices");
    std::array<double, 3> min_xyz{
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity()};
    std::array<double, 3> max_xyz{
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity()};
    for (int v = 0; v < nv; ++v) {
        const double *coord = mesh.GetVertex(v);
        for (int d = 0; d < 3; ++d) {
            require(std::isfinite(coord[d]), "OE-F2 mesh vertex coordinate is non-finite");
            min_xyz[static_cast<std::size_t>(d)] =
                std::min(min_xyz[static_cast<std::size_t>(d)], coord[d]);
            max_xyz[static_cast<std::size_t>(d)] =
                std::max(max_xyz[static_cast<std::size_t>(d)], coord[d]);
        }
    }
    const double dx = max_xyz[0] - min_xyz[0];
    const double dy = max_xyz[1] - min_xyz[1];
    const double dz = max_xyz[2] - min_xyz[2];
    const double diameter = std::sqrt(dx * dx + dy * dy + dz * dz);
    require(std::isfinite(diameter) && diameter > 0.0,
        "OE-F2 mesh bounding diameter must be finite and positive");
    return MeshBounds{min_xyz, diameter};
}

// Extract interior submatrix in O(nnz) with canonical sorted, duplicate-free CSR.
mfem::SparseMatrix extract_submatrix_csr(
    const mfem::SparseMatrix &source,
    const std::vector<int> &row_int_to_full,
    const std::vector<int> &col_full_to_int,
    int out_ncols,
    double scale = 1.0)
{
    require(source.Finalized(), "OE-F2 submatrix extraction requires a finalized CSR matrix");
    const int out_nrows = static_cast<int>(row_int_to_full.size());
    require(out_nrows > 0 && out_ncols > 0,
        "OE-F2 submatrix extraction requires non-empty dimensions");

    const int *src_i = source.HostReadI();
    const int *src_j = source.HostReadJ();
    const double *src_a = source.HostReadData();

    auto row_offsets = std::make_unique<int[]>(static_cast<std::size_t>(out_nrows) + 1u);
    std::vector<int> cols;
    std::vector<double> vals;
    cols.reserve(static_cast<std::size_t>(src_i[source.Height()]));
    vals.reserve(static_cast<std::size_t>(src_i[source.Height()]));

    std::vector<std::pair<int, double>> row_buf;
    row_offsets[0] = 0;
    for (int r = 0; r < out_nrows; ++r) {
        const int full_r = row_int_to_full[static_cast<std::size_t>(r)];
        row_buf.clear();
        for (int p = src_i[full_r]; p < src_i[full_r + 1]; ++p) {
            const int mapped_c = col_full_to_int[static_cast<std::size_t>(src_j[p])];
            if (mapped_c >= 0) {
                row_buf.emplace_back(mapped_c, scale * src_a[p]);
            }
        }
        std::sort(row_buf.begin(), row_buf.end(),
            [](const auto &lhs, const auto &rhs) { return lhs.first < rhs.first; });
        for (std::size_t k = 0; k < row_buf.size(); ++k) {
            if (k > 0 && row_buf[k].first == row_buf[k - 1].first) {
                vals.back() += row_buf[k].second;
            } else {
                cols.push_back(row_buf[k].first);
                vals.push_back(row_buf[k].second);
            }
        }
        if (cols.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
            throw std::overflow_error("OE-F2 interior CSR nnz overflows 32-bit int");
        }
        row_offsets[static_cast<std::size_t>(r) + 1u] = static_cast<int>(cols.size());
    }

    const std::size_t alloc_nnz = std::max<std::size_t>(1u, cols.size());
    auto col_indices = std::make_unique<int[]>(alloc_nnz);
    auto values = std::make_unique<double[]>(alloc_nnz);
    if (!cols.empty()) {
        std::copy(cols.begin(), cols.end(), col_indices.get());
        std::copy(vals.begin(), vals.end(), values.get());
    } else {
        col_indices[0] = 0;
        values[0] = 0.0;
    }

    return mfem::SparseMatrix(
        row_offsets.release(),
        col_indices.release(),
        values.release(),
        out_nrows,
        out_ncols,
        true,
        true,
        true);
}

// Single-pass O(nnz) essential-row/col elimination with canonical sorted CSR.
// If `diag_on_elim != 0.0` (square symmetric blocks), writes `diag_on_elim` on
// eliminated rows; otherwise eliminated rows are left empty.
mfem::SparseMatrix build_eliminated_csr(
    const mfem::SparseMatrix &source,
    const std::vector<bool> &row_elim_mask,
    const std::vector<bool> &col_elim_mask,
    double diag_on_elim,
    double scale = 1.0)
{
    require(source.Finalized(), "OE-F2 CSR elimination requires a finalized matrix");
    const int nrows = source.Height();
    const int ncols = source.Width();
    require(static_cast<int>(row_elim_mask.size()) == nrows &&
            static_cast<int>(col_elim_mask.size()) == ncols,
        "OE-F2 CSR elimination mask size mismatch");
    if (diag_on_elim != 0.0) {
        require(nrows == ncols, "OE-F2 diagonal imposition requires a square matrix");
    }

    const int *src_i = source.HostReadI();
    const int *src_j = source.HostReadJ();
    const double *src_a = source.HostReadData();

    auto row_offsets = std::make_unique<int[]>(static_cast<std::size_t>(nrows) + 1u);
    std::vector<int> cols;
    std::vector<double> vals;
    cols.reserve(static_cast<std::size_t>(src_i[nrows]));
    vals.reserve(static_cast<std::size_t>(src_i[nrows]));

    std::vector<std::pair<int, double>> row_buf;
    row_offsets[0] = 0;
    for (int r = 0; r < nrows; ++r) {
        if (row_elim_mask[static_cast<std::size_t>(r)]) {
            if (diag_on_elim != 0.0) {
                cols.push_back(r);
                vals.push_back(diag_on_elim);
            }
        } else {
            row_buf.clear();
            for (int p = src_i[r]; p < src_i[r + 1]; ++p) {
                const int c = src_j[p];
                if (!col_elim_mask[static_cast<std::size_t>(c)]) {
                    row_buf.emplace_back(c, scale * src_a[p]);
                }
            }
            std::sort(row_buf.begin(), row_buf.end(),
                [](const auto &lhs, const auto &rhs) { return lhs.first < rhs.first; });
            for (std::size_t k = 0; k < row_buf.size(); ++k) {
                if (k > 0 && row_buf[k].first == row_buf[k - 1].first) {
                    vals.back() += row_buf[k].second;
                } else {
                    cols.push_back(row_buf[k].first);
                    vals.push_back(row_buf[k].second);
                }
            }
        }
        if (cols.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
            throw std::overflow_error("OE-F2 eliminated CSR nnz overflows 32-bit int");
        }
        row_offsets[static_cast<std::size_t>(r) + 1u] = static_cast<int>(cols.size());
    }

    const std::size_t alloc_nnz = std::max<std::size_t>(1u, cols.size());
    auto col_indices = std::make_unique<int[]>(alloc_nnz);
    auto values = std::make_unique<double[]>(alloc_nnz);
    if (!cols.empty()) {
        std::copy(cols.begin(), cols.end(), col_indices.get());
        std::copy(vals.begin(), vals.end(), values.get());
    } else {
        col_indices[0] = 0;
        values[0] = 0.0;
    }

    return mfem::SparseMatrix(
        row_offsets.release(),
        col_indices.release(),
        values.release(),
        nrows,
        ncols,
        true,
        true,
        true);
}

// Sparse diagonal matrix with 1.0 on essential H1 boundary DOFs and 0.0 in the interior.
// Keeps the full-space (1,1) saddle-point block non-singular on Gamma_{H1} for MINRES.
mfem::SparseMatrix build_boundary_identity_csr(
    int size,
    const std::vector<bool> &essential_mask)
{
    require(size > 0 && static_cast<int>(essential_mask.size()) == size,
        "OE-F2 boundary identity mask size mismatch");
    auto row_offsets = std::make_unique<int[]>(static_cast<std::size_t>(size) + 1u);
    std::vector<int> cols;
    std::vector<double> vals;
    cols.reserve(static_cast<std::size_t>(size));
    vals.reserve(static_cast<std::size_t>(size));

    row_offsets[0] = 0;
    for (int r = 0; r < size; ++r) {
        if (essential_mask[static_cast<std::size_t>(r)]) {
            cols.push_back(r);
            vals.push_back(1.0);
        }
        row_offsets[static_cast<std::size_t>(r) + 1u] = static_cast<int>(cols.size());
    }

    const std::size_t alloc_nnz = std::max<std::size_t>(1u, cols.size());
    auto col_indices = std::make_unique<int[]>(alloc_nnz);
    auto values = std::make_unique<double[]>(alloc_nnz);
    if (!cols.empty()) {
        std::copy(cols.begin(), cols.end(), col_indices.get());
        std::copy(vals.begin(), vals.end(), values.get());
    } else {
        col_indices[0] = 0;
        values[0] = 0.0;
    }

    return mfem::SparseMatrix(
        row_offsets.release(),
        col_indices.release(),
        values.release(),
        size,
        size,
        true,
        true,
        true);
}

// Strictly host-resident CSR matvecs so CPU/hybrid OE-F2 assembly, residual
// verification, and exact-sequence checks stay immune to an active CUDA
// mfem::Device (avoiding stale host/device Memory<T> buffers).
void host_sparse_mult(
    const mfem::SparseMatrix &matrix,
    const mfem::Vector &x,
    mfem::Vector &y)
{
    const int rows = matrix.Height();
    const int *row_ptr = matrix.HostReadI();
    const int *col_idx = matrix.HostReadJ();
    const double *values = matrix.HostReadData();
    const double *xp = x.HostRead();
    y.SetSize(rows);
    double *yp = y.HostWrite();
    for (int r = 0; r < rows; ++r) {
        double sum = 0.0;
        for (int p = row_ptr[r]; p < row_ptr[r + 1]; ++p) {
            sum += values[p] * xp[col_idx[p]];
        }
        yp[r] = sum;
    }
}

void host_sparse_add_mult(
    const mfem::SparseMatrix &matrix,
    const mfem::Vector &x,
    mfem::Vector &y)
{
    const int rows = matrix.Height();
    const int *row_ptr = matrix.HostReadI();
    const int *col_idx = matrix.HostReadJ();
    const double *values = matrix.HostReadData();
    const double *xp = x.HostRead();
    double *yp = y.HostReadWrite();
    for (int r = 0; r < rows; ++r) {
        double sum = yp[r];
        for (int p = row_ptr[r]; p < row_ptr[r + 1]; ++p) {
            sum += values[p] * xp[col_idx[p]];
        }
        yp[r] = sum;
    }
}

void host_sparse_mult_transpose(
    const mfem::SparseMatrix &matrix,
    const mfem::Vector &x,
    mfem::Vector &y)
{
    const int rows = matrix.Height();
    const int cols = matrix.Width();
    const int *row_ptr = matrix.HostReadI();
    const int *col_idx = matrix.HostReadJ();
    const double *values = matrix.HostReadData();
    const double *xp = x.HostRead();
    y.SetSize(cols);
    double *yp = y.HostWrite();
    std::fill(yp, yp + cols, 0.0);
    for (int r = 0; r < rows; ++r) {
        const double xr = xp[r];
        for (int p = row_ptr[r]; p < row_ptr[r + 1]; ++p) {
            yp[col_idx[p]] += values[p] * xr;
        }
    }
}

// Compute r = b - A_block * x in extended precision (long double) in O(nnz).
bool compute_equilibrated_block_residual_ld(
    const mfem::SparseMatrix &k_curl_elim,
    const mfem::SparseMatrix &g_beta_elim,
    const std::vector<bool> &essential_h1_mask,
    const mfem::Vector &sol_block,
    const mfem::Vector &rhs_block,
    mfem::Vector &residual_out,
    long double &res_norm_out,
    long double &rhs_norm_out)
{
    const int nd_dofs = k_curl_elim.Height();
    const int h1_dofs = g_beta_elim.Width();
    const int total = nd_dofs + h1_dofs;
    const double *x = sol_block.HostRead();
    const double *b = rhs_block.HostRead();
    for (int i = 0; i < total; ++i) {
        if (!std::isfinite(x[i])) {
            res_norm_out = std::numeric_limits<long double>::infinity();
            rhs_norm_out = 0.0L;
            return false;
        }
    }

    const int *ki = k_curl_elim.HostReadI();
    const int *kj = k_curl_elim.HostReadJ();
    const double *ka = k_curl_elim.HostReadData();

    const int *gi = g_beta_elim.HostReadI();
    const int *gj = g_beta_elim.HostReadJ();
    const double *ga = g_beta_elim.HostReadData();

    residual_out.SetSize(total);
    double *res_p = residual_out.HostWrite();

    std::vector<long double> gt_a(static_cast<std::size_t>(h1_dofs), 0.0L);
    long double res_sq = 0.0L;
    long double rhs_sq = 0.0L;

    for (int r = 0; r < nd_dofs; ++r) {
        long double ax = 0.0L;
        for (int p = ki[r]; p < ki[r + 1]; ++p) {
            ax += static_cast<long double>(ka[p]) * static_cast<long double>(x[kj[p]]);
        }
        const long double a_r = static_cast<long double>(x[r]);
        for (int p = gi[r]; p < gi[r + 1]; ++p) {
            const int c = gj[p];
            const long double g_val = static_cast<long double>(ga[p]);
            ax += g_val * static_cast<long double>(x[nd_dofs + c]);
            gt_a[static_cast<std::size_t>(c)] += g_val * a_r;
        }
        const long double b_r = static_cast<long double>(b[r]);
        const long double diff = b_r - ax;
        res_p[r] = static_cast<double>(diff);
        res_sq += diff * diff;
        rhs_sq += b_r * b_r;
    }

    for (int c = 0; c < h1_dofs; ++c) {
        long double row_val = gt_a[static_cast<std::size_t>(c)];
        if (essential_h1_mask[static_cast<std::size_t>(c)]) {
            row_val += static_cast<long double>(x[nd_dofs + c]);
        }
        const long double b_c = static_cast<long double>(b[nd_dofs + c]);
        const long double diff = b_c - row_val;
        res_p[nd_dofs + c] = static_cast<double>(diff);
        res_sq += diff * diff;
        rhs_sq += b_c * b_c;
    }

    res_norm_out = std::sqrt(res_sq);
    rhs_norm_out = std::sqrt(rhs_sq);
    return std::isfinite(static_cast<double>(res_norm_out));
}

struct LinearSolveOutcome {
    std::string resolved_solver;
    int iterations = 0;
    double solve_ms = 0.0;
};

// Solve equilibrated full-size saddle-point block system with MINRES + SPD
// block-diagonal preconditioner and up to 2 long-double refinement passes.
void run_minres_with_refinement(
    const mfem::BlockOperator &saddle_op,
    const mfem::Solver &preconditioner,
    const mfem::SparseMatrix &k_curl_elim,
    const mfem::SparseMatrix &g_beta_elim,
    const std::vector<bool> &essential_h1_mask,
    const mfem::Vector &rhs_block,
    mfem::Vector &sol_block,
    double relative_tolerance,
    int max_iterations,
    int &total_iterations)
{
    const int total = rhs_block.Size();
    sol_block.SetSize(total);
    sol_block = 0.0;
    total_iterations = 0;

    if (rhs_block.Norml2() == 0.0) {
        return;
    }

    const double internal_rtol = std::clamp(0.01 * relative_tolerance, 1.0e-14, 1.0e-13);
    mfem::MINRESSolver minres;
    minres.iterative_mode = false;
    minres.SetRelTol(internal_rtol);
    minres.SetAbsTol(0.0);
    minres.SetMaxIter(max_iterations);
    minres.SetPrintLevel(0);
    minres.SetOperator(saddle_op);
    minres.SetPreconditioner(const_cast<mfem::Solver &>(preconditioner));
    minres.Mult(rhs_block, sol_block);
    total_iterations += minres.GetNumIterations();

    mfem::Vector res_vec(total);
    long double res_norm = 0.0L;
    long double rhs_norm = 0.0L;
    if (!compute_equilibrated_block_residual_ld(
            k_curl_elim, g_beta_elim, essential_h1_mask,
            sol_block, rhs_block, res_vec, res_norm, rhs_norm)) {
        return;
    }

    const long double target_res =
        static_cast<long double>(std::min(0.1 * relative_tolerance, 1.0e-11)) * rhs_norm;
    mfem::Vector dx(total);
    mfem::Vector candidate(total);
    for (int sweep = 0; sweep < 2 && res_norm > target_res; ++sweep) {
        dx = 0.0;
        minres.Mult(res_vec, dx);
        total_iterations += minres.GetNumIterations();

        const double *cur = sol_block.HostRead();
        const double *delta = dx.HostRead();
        double *cand = candidate.HostWrite();
        for (int i = 0; i < total; ++i) {
            cand[i] = cur[i] + delta[i];
        }

        mfem::Vector next_res_vec(total);
        long double next_res_norm = 0.0L;
        long double next_rhs_norm = 0.0L;
        if (compute_equilibrated_block_residual_ld(
                k_curl_elim, g_beta_elim, essential_h1_mask,
                candidate, rhs_block, next_res_vec, next_res_norm, next_rhs_norm) &&
            next_res_norm < res_norm) {
            sol_block = candidate;
            res_vec = next_res_vec;
            res_norm = next_res_norm;
        } else {
            break;
        }
    }
}

#if FULLMAG_OEF2_HAS_MPI
bool can_initialize_openmpi_singleton() noexcept
{
#if defined(__unix__)
    const int fd = ::socket(AF_INET, SOCK_STREAM, 0);
    if (fd >= 0) {
        ::close(fd);
        return true;
    }
    return false;
#else
    return true;
#endif
}

// Strictly SPD preconditioner M_0 = alpha_A * D_int * P^T * B_AMS * P * D_int + D_bdr
// where P is the signed edge bijection between serial nd_space and 1-rank ParMesh
// par_nd_space (exact even when ParMesh renumbers vertices/edges).
class ScaledHypreAmsPreconditioner final : public mfem::Solver {
public:
    ScaledHypreAmsPreconditioner(
        MPI_Comm comm,
        int nd_dofs,
        const mfem::HypreAMS &ams,
        const std::vector<bool> &essential_mask,
        const std::vector<int> &par_to_ser,
        const std::vector<int> &par_sign,
        double interior_scale)
        : mfem::Solver(nd_dofs),
          ams_(ams),
          essential_mask_(essential_mask),
          par_to_ser_(par_to_ser),
          par_sign_(par_sign),
          interior_scale_(interior_scale),
          row_starts_{0, static_cast<HYPRE_BigInt>(nd_dofs)},
          b_par_(comm, static_cast<HYPRE_BigInt>(nd_dofs), row_starts_),
          y_par_(comm, static_cast<HYPRE_BigInt>(nd_dofs), row_starts_)
    {}

    void SetOperator(const mfem::Operator &) override {}

    void Mult(const mfem::Vector &x, mfem::Vector &y) const override
    {
        const double *xp = x.HostRead();
        double *bp = b_par_.HostWrite();
        double *yp_par = y_par_.HostWrite();
        for (int p = 0; p < height; ++p) {
            const int s = par_to_ser_[static_cast<std::size_t>(p)];
            bp[p] = essential_mask_[static_cast<std::size_t>(s)]
                ? 0.0
                : (static_cast<double>(par_sign_[static_cast<std::size_t>(p)]) * xp[s]);
            yp_par[p] = 0.0;
        }
        ams_.Mult(b_par_, y_par_);
        const double *out_par = y_par_.HostRead();
        double *yp = y.HostWrite();
        for (int p = 0; p < height; ++p) {
            const int s = par_to_ser_[static_cast<std::size_t>(p)];
            if (essential_mask_[static_cast<std::size_t>(s)]) {
                yp[s] = xp[s];
            } else {
                yp[s] = interior_scale_ *
                    static_cast<double>(par_sign_[static_cast<std::size_t>(p)]) *
                    out_par[p];
            }
        }
    }

private:
    const mfem::HypreAMS &ams_;
    const std::vector<bool> &essential_mask_;
    const std::vector<int> &par_to_ser_;
    const std::vector<int> &par_sign_;
    double interior_scale_ = 1.0;
    HYPRE_BigInt row_starts_[2];
    mutable mfem::HypreParVector b_par_;
    mutable mfem::HypreParVector y_par_;
};

// Strictly SPD preconditioner M_1 = alpha_p * D_int * B_AMG * D_int + D_bdr.
class ScaledHypreAmgPreconditioner final : public mfem::Solver {
public:
    ScaledHypreAmgPreconditioner(
        MPI_Comm comm,
        int h1_dofs,
        const mfem::HypreBoomerAMG &amg,
        const std::vector<bool> &essential_mask,
        double interior_scale)
        : mfem::Solver(h1_dofs),
          amg_(amg),
          essential_mask_(essential_mask),
          interior_scale_(interior_scale),
          row_starts_{0, static_cast<HYPRE_BigInt>(h1_dofs)},
          b_par_(comm, static_cast<HYPRE_BigInt>(h1_dofs), row_starts_),
          y_par_(comm, static_cast<HYPRE_BigInt>(h1_dofs), row_starts_)
    {}

    void SetOperator(const mfem::Operator &) override {}

    void Mult(const mfem::Vector &x, mfem::Vector &y) const override
    {
        const double *xp = x.HostRead();
        double *bp = b_par_.HostWrite();
        double *yp_par = y_par_.HostWrite();
        for (int i = 0; i < height; ++i) {
            bp[i] = essential_mask_[static_cast<std::size_t>(i)] ? 0.0 : xp[i];
            yp_par[i] = 0.0;
        }
        amg_.Mult(b_par_, y_par_);
        const double *out_par = y_par_.HostRead();
        double *yp = y.HostWrite();
        for (int i = 0; i < height; ++i) {
            yp[i] = essential_mask_[static_cast<std::size_t>(i)]
                ? xp[i]
                : (interior_scale_ * out_par[i]);
        }
    }

private:
    const mfem::HypreBoomerAMG &amg_;
    const std::vector<bool> &essential_mask_;
    double interior_scale_ = 1.0;
    HYPRE_BigInt row_starts_[2];
    mutable mfem::HypreParVector b_par_;
    mutable mfem::HypreParVector y_par_;
};

// Build signed ND DOF bijection between 1-rank ParMesh space and serial nd_space.
bool build_nd_par_to_ser_map(
    const mfem::Mesh &ser_mesh,
    const mfem::ParMesh &par_mesh,
    const mfem::FiniteElementSpace &ser_nd,
    const mfem::ParFiniteElementSpace &par_nd,
    const MeshBounds &bounds,
    bool scaled_par_coords,
    std::vector<int> &par_to_ser,
    std::vector<int> &par_sign,
    std::string &reason)
{
    const int nd_dofs = ser_nd.GetVSize();
    if (par_mesh.GetNE() != ser_mesh.GetNE() ||
        par_nd.GetVSize() != nd_dofs ||
        par_nd.GetTrueVSize() != nd_dofs) {
        reason = "1-rank ParMesh ND space dimensions do not match serial ND space";
        return false;
    }

    par_to_ser.assign(static_cast<std::size_t>(nd_dofs), -1);
    par_sign.assign(static_cast<std::size_t>(nd_dofs), 0);
    std::vector<bool> ser_seen(static_cast<std::size_t>(nd_dofs), false);

    mfem::Array<int> ser_verts;
    mfem::Array<int> par_verts;
    mfem::Array<int> ser_dofs;
    mfem::Array<int> par_dofs;
    for (int e = 0; e < ser_mesh.GetNE(); ++e) {
        ser_mesh.GetElementVertices(e, ser_verts);
        par_mesh.GetElementVertices(e, par_verts);
        if (ser_verts.Size() != par_verts.Size()) {
            reason = "ParMesh element vertex count mismatch";
            return false;
        }
        for (int k = 0; k < ser_verts.Size(); ++k) {
            const double *sv = ser_mesh.GetVertex(ser_verts[k]);
            const double *pv = par_mesh.GetVertex(par_verts[k]);
            for (int d = 0; d < 3; ++d) {
                const double expected = scaled_par_coords
                    ? ((sv[d] - bounds.min_xyz[static_cast<std::size_t>(d)]) / bounds.diameter)
                    : sv[d];
                const double tol = scaled_par_coords ? 1.0e-11 : (1.0e-11 * bounds.diameter);
                if (std::abs(pv[d] - expected) > tol) {
                    reason = "ParMesh element local vertex ordering does not match serial mesh";
                    return false;
                }
            }
        }

        ser_nd.GetElementDofs(e, ser_dofs);
        par_nd.GetElementDofs(e, par_dofs);
        if (ser_dofs.Size() != par_dofs.Size()) {
            reason = "ParMesh element ND DOF count mismatch";
            return false;
        }
        for (int k = 0; k < ser_dofs.Size(); ++k) {
            const int s_raw = ser_dofs[k];
            const int p_raw = par_dofs[k];
            const int s_sign = (s_raw < 0) ? -1 : 1;
            const int p_sign = (p_raw < 0) ? -1 : 1;
            const int s_idx = (s_raw < 0) ? (-1 - s_raw) : s_raw;
            const int p_idx = (p_raw < 0) ? (-1 - p_raw) : p_raw;
            if (s_idx < 0 || s_idx >= nd_dofs || p_idx < 0 || p_idx >= nd_dofs) {
                reason = "ParMesh ND DOF index out of bounds";
                return false;
            }
            const int rel_sign = s_sign * p_sign;
            if (par_to_ser[static_cast<std::size_t>(p_idx)] == -1) {
                par_to_ser[static_cast<std::size_t>(p_idx)] = s_idx;
                par_sign[static_cast<std::size_t>(p_idx)] = rel_sign;
                ser_seen[static_cast<std::size_t>(s_idx)] = true;
            } else if (par_to_ser[static_cast<std::size_t>(p_idx)] != s_idx ||
                       par_sign[static_cast<std::size_t>(p_idx)] != rel_sign) {
                reason = "Inconsistent signed ND DOF mapping between serial and ParMesh";
                return false;
            }
        }
    }

    for (int i = 0; i < nd_dofs; ++i) {
        if (par_to_ser[static_cast<std::size_t>(i)] < 0 ||
            !ser_seen[static_cast<std::size_t>(i)]) {
            reason = "Incomplete ND DOF bijection between serial and ParMesh";
            return false;
        }
    }
    return true;
}

bool should_pin_hypre_single_thread() noexcept
{
    // Pin HYPRE OpenMP threads to 1 by default to guarantee bit-exact
    // HYPRE 3.1.0 reductions (see sparse_linear_solver.hpp) and thread safety
    // under MPI_THREAD_FUNNELED. Only allow multi-threaded HYPRE when
    // explicitly opted in AND MPI supports MPI_THREAD_MULTIPLE.
    const char *allow_mt = std::getenv("FULLMAG_HYPRE_ALLOW_MULTITHREAD");
    if (allow_mt != nullptr && allow_mt[0] == '1' && allow_mt[1] == '\0') {
        int mpi_thread_provided = MPI_THREAD_SINGLE;
        MPI_Query_thread(&mpi_thread_provided);
        if (mpi_thread_provided >= MPI_THREAD_MULTIPLE) {
            return false;
        }
    }
    return true;
}

struct CachedHypreSaddle {
    MPI_Comm comm = MPI_COMM_SELF;
    double beta = 1.0;
    double alpha_a = 1.0;
    double alpha_p = 1.0;

    // Destruction runs in reverse order: preconditioners/operators -> HYPRE
    // solvers -> HypreParMatrices -> CSR storage & forms -> ParFESpace -> ParMesh.
    std::unique_ptr<mfem::ParMesh> pmesh;
    std::unique_ptr<mfem::ParFiniteElementSpace> par_nd_space;
    std::vector<int> nd_par_to_ser;
    std::vector<int> nd_par_sign;

    std::unique_ptr<mfem::ConstantCoefficient> par_curl_coeff;
    std::unique_ptr<mfem::ConstantCoefficient> par_mass_coeff;
    std::unique_ptr<mfem::ParBilinearForm> p_a_form;
    mfem::OperatorPtr p_a_op;
    std::unique_ptr<mfem::HypreAMS> hypre_ams;

    std::unique_ptr<mfem::ConstantCoefficient> h1_inv_diam_coeff;
    std::unique_ptr<mfem::BilinearForm> h1_lap_form;
    mfem::SparseMatrix h1_lap_elim;
    HYPRE_BigInt h1_row_starts[2] = {0, 0};
    std::unique_ptr<mfem::HypreParMatrix> hypre_h1_lap;
    std::unique_ptr<mfem::HypreBoomerAMG> hypre_amg;

    mfem::SparseMatrix k_curl_elim;
    mfem::SparseMatrix g_beta_elim;
    mfem::SparseMatrix h1_bdr_identity;
    mfem::Array<int> block_offsets;
    std::unique_ptr<mfem::TransposeOperator> g_beta_t;
    std::unique_ptr<mfem::BlockOperator> saddle_op;

    std::unique_ptr<ScaledHypreAmsPreconditioner> ams_precond;
    std::unique_ptr<ScaledHypreAmgPreconditioner> amg_precond;
    std::unique_ptr<mfem::BlockDiagonalPreconditioner> block_precond;
};

bool build_cached_hypre_saddle(
    const mfem::Mesh &mesh,
    const MeshBounds &bounds,
    const mfem::ND_FECollection &nd_fec,
    const mfem::FiniteElementSpace &nd_space,
    mfem::FiniteElementSpace &h1_space,
    const mfem::SparseMatrix &curl_matrix,
    const mfem::SparseMatrix &gradient_matrix,
    const std::vector<bool> &essential_nd_mask,
    const std::vector<bool> &essential_h1_mask,
    double mu0_si,
    double beta,
    std::unique_ptr<CachedHypreSaddle> &out,
    std::string &reason)
{
    int mpi_initialized = 0;
    MPI_Initialized(&mpi_initialized);
    if (mpi_initialized == 0 && !can_initialize_openmpi_singleton()) {
        reason = "OpenMPI singleton socket creation is unavailable";
        return false;
    }

    std::string policy_error;
    if (!fullmag::fem::configure_hypre_host_policy(policy_error)) {
        reason = policy_error;
        return false;
    }
    const auto snapshot = fullmag::fem::current_hypre_host_policy();
    if (!snapshot.memory_location_host || !snapshot.execution_policy_host) {
        reason = std::string("HYPRE runtime is bound to device policy (memory=") +
                 fullmag::fem::hypre_memory_location_name(snapshot) +
                 ", exec=" + fullmag::fem::hypre_execution_policy_name(snapshot) + ")";
        return false;
    }

    fullmag::fem::ensure_mpi_initialized();
    mfem::Hypre::Init();
    std::optional<fullmag::fem::multiphysics::ScopedHypreSingleThread> omp_guard;
    if (should_pin_hypre_single_thread()) {
        omp_guard.emplace();
    }

    const int nd_dofs = nd_space.GetVSize();
    const int h1_dofs = h1_space.GetVSize();
    const double diameter = bounds.diameter;
    // h-independent Poincare-Friedrichs shift gamma = 1 / (mu0 * L^2):
    // keeps solenoidal eigenvalues of (K_curl + gamma*M_ND)^{-1} K_curl in
    // [C_P/(C_P+1), 1) uniformly in h, L, and mu0, and exact Schur eigenvalues +/-1.
    const double gamma = 1.0 / (mu0_si * diameter * diameter);
    if (!std::isfinite(gamma) || gamma <= 0.0) {
        reason = "OE-F2 Tier-2 AMS shift gamma is not finite and positive";
        return false;
    }
    const double alpha_a = mu0_si * diameter;
    const double alpha_p = (gamma / beta) / (beta * diameter);
    if (!std::isfinite(alpha_a) || alpha_a <= 0.0 ||
        !std::isfinite(alpha_p) || alpha_p <= 0.0) {
        reason = "OE-F2 Tier-2 preconditioner scaling is not finite and positive";
        return false;
    }

    auto state = std::make_unique<CachedHypreSaddle>();
    state->comm = fullmag::fem::fullmag_serial_comm();
    state->beta = beta;
    state->alpha_a = alpha_a;
    state->alpha_p = alpha_p;

    // Build 1-rank ParMesh with explicit zero partition (MFEM_USE_METIS=NO).
    // Rescaling straight mesh coordinates by 1/L puts all AMS coordinates and
    // Galerkin operators at O(1) even for nanometer domains (L = 1e-7 m), with
    // exact covariant identity: hat(P_A) = (mu0 * L) * (K_curl + gamma * M_ND).
    mfem::Mesh mesh_copy(mesh);
    const bool scaled_par_coords = (mesh_copy.GetNodes() == nullptr);
    if (scaled_par_coords) {
        for (int v = 0; v < mesh_copy.GetNV(); ++v) {
            double *coord = mesh_copy.GetVertex(v);
            for (int d = 0; d < 3; ++d) {
                coord[d] = (coord[d] - bounds.min_xyz[static_cast<std::size_t>(d)]) / diameter;
            }
        }
    }

    std::vector<int> part(static_cast<std::size_t>(mesh_copy.GetNE()), 0);
    state->pmesh = std::make_unique<mfem::ParMesh>(state->comm, mesh_copy, part.data());
    state->par_nd_space = std::make_unique<mfem::ParFiniteElementSpace>(
        state->pmesh.get(), const_cast<mfem::ND_FECollection *>(&nd_fec));

    if (!build_nd_par_to_ser_map(
            mesh, *state->pmesh, nd_space, *state->par_nd_space, bounds, scaled_par_coords,
            state->nd_par_to_ser, state->nd_par_sign, reason)) {
        return false;
    }

    mfem::Array<int> par_ess_nd;
    par_ess_nd.Reserve(nd_dofs);
    for (int p = 0; p < nd_dofs; ++p) {
        if (essential_nd_mask[static_cast<std::size_t>(
                state->nd_par_to_ser[static_cast<std::size_t>(p)])]) {
            par_ess_nd.Append(p);
        }
    }

    state->par_curl_coeff = std::make_unique<mfem::ConstantCoefficient>(
        scaled_par_coords ? 1.0 : diameter);
    state->par_mass_coeff = std::make_unique<mfem::ConstantCoefficient>(
        scaled_par_coords ? 1.0 : (1.0 / diameter));
    state->p_a_form = std::make_unique<mfem::ParBilinearForm>(state->par_nd_space.get());
    state->p_a_form->AddDomainIntegrator(new mfem::CurlCurlIntegrator(*state->par_curl_coeff));
    state->p_a_form->AddDomainIntegrator(new mfem::VectorFEMassIntegrator(*state->par_mass_coeff));
    state->p_a_form->Assemble();
    state->p_a_form->FormSystemMatrix(par_ess_nd, state->p_a_op);

    auto *hypre_p_a = state->p_a_op.As<mfem::HypreParMatrix>();
    if (hypre_p_a == nullptr || hypre_p_a->Height() != nd_dofs || hypre_p_a->Width() != nd_dofs) {
        reason = "OE-F2 Tier-2 ParBilinearForm did not produce a matching HypreParMatrix";
        return false;
    }

    state->hypre_ams = std::make_unique<mfem::HypreAMS>(*hypre_p_a, state->par_nd_space.get());
    state->hypre_ams->SetPrintLevel(0);

    // Dimensionless H1 Laplacian tilde(L_H1) = (1 / L) * L_H1 so interior entries
    // are O(h/L) ~ O(1) and decoupled boundary diagonals are 1.0.
    state->h1_inv_diam_coeff = std::make_unique<mfem::ConstantCoefficient>(1.0 / diameter);
    state->h1_lap_form = std::make_unique<mfem::BilinearForm>(&h1_space);
    state->h1_lap_form->AddDomainIntegrator(new mfem::DiffusionIntegrator(*state->h1_inv_diam_coeff));
    state->h1_lap_form->Assemble();
    state->h1_lap_form->Finalize();

    state->h1_lap_elim = build_eliminated_csr(
        state->h1_lap_form->SpMat(), essential_h1_mask, essential_h1_mask, 1.0, 1.0);
    state->h1_lap_elim.HostReadI();
    state->h1_lap_elim.HostReadJ();
    state->h1_lap_elim.HostReadData();

    state->h1_row_starts[0] = 0;
    state->h1_row_starts[1] = static_cast<HYPRE_BigInt>(h1_dofs);
    state->hypre_h1_lap = std::make_unique<mfem::HypreParMatrix>(
        state->comm,
        static_cast<HYPRE_BigInt>(h1_dofs),
        state->h1_row_starts,
        &state->h1_lap_elim);
    state->hypre_amg = std::make_unique<mfem::HypreBoomerAMG>(*state->hypre_h1_lap);
    state->hypre_amg->SetPrintLevel(0);
    state->hypre_amg->SetMaxIter(1);
    state->hypre_amg->SetTol(0.0);

    // Full-space symmetric equilibrated saddle-point block operator with
    // diagonal 1.0 on Gamma_{ND} in (0,0) and h1_bdr_identity (1.0 on Gamma_{H1})
    // in (1,1) so boundary rows are non-singular and decoupled from interior.
    state->k_curl_elim = build_eliminated_csr(
        curl_matrix, essential_nd_mask, essential_nd_mask, 1.0, 1.0);
    state->g_beta_elim = build_eliminated_csr(
        gradient_matrix, essential_nd_mask, essential_h1_mask, 0.0, beta);
    state->h1_bdr_identity = build_boundary_identity_csr(h1_dofs, essential_h1_mask);

    state->block_offsets.SetSize(3);
    state->block_offsets[0] = 0;
    state->block_offsets[1] = nd_dofs;
    state->block_offsets[2] = nd_dofs + h1_dofs;

    state->g_beta_t = std::make_unique<mfem::TransposeOperator>(&state->g_beta_elim);
    state->saddle_op = std::make_unique<mfem::BlockOperator>(state->block_offsets);
    state->saddle_op->SetDiagonalBlock(0, &state->k_curl_elim);
    state->saddle_op->SetBlock(0, 1, &state->g_beta_elim);
    state->saddle_op->SetBlock(1, 0, state->g_beta_t.get());
    state->saddle_op->SetDiagonalBlock(1, &state->h1_bdr_identity);

    state->ams_precond = std::make_unique<ScaledHypreAmsPreconditioner>(
        state->comm, nd_dofs, *state->hypre_ams, essential_nd_mask,
        state->nd_par_to_ser, state->nd_par_sign, alpha_a);
    state->amg_precond = std::make_unique<ScaledHypreAmgPreconditioner>(
        state->comm, h1_dofs, *state->hypre_amg, essential_h1_mask, alpha_p);

    state->block_precond = std::make_unique<mfem::BlockDiagonalPreconditioner>(state->block_offsets);
    state->block_precond->SetDiagonalBlock(0, state->ams_precond.get());
    state->block_precond->SetDiagonalBlock(1, state->amg_precond.get());

    out = std::move(state);
    return true;
}

void solve_cached_hypre_saddle(
    CachedHypreSaddle &state,
    const mfem::Vector &current_load,
    const std::vector<bool> &essential_nd_mask,
    const std::vector<bool> &essential_h1_mask,
    double relative_tolerance,
    mfem::Vector &a_dofs,
    mfem::Vector &p_dofs,
    LinearSolveOutcome &outcome)
{
    const auto start = SteadyClock::now();
    std::optional<fullmag::fem::multiphysics::ScopedHypreSingleThread> omp_guard;
    if (should_pin_hypre_single_thread()) {
        omp_guard.emplace();
    }

    const int nd_dofs = static_cast<int>(essential_nd_mask.size());
    const int h1_dofs = static_cast<int>(essential_h1_mask.size());

    mfem::Vector rhs_block(nd_dofs + h1_dofs);
    {
        const double *load_p = current_load.HostRead();
        double *rhs_p = rhs_block.HostWrite();
        std::fill(rhs_p, rhs_p + nd_dofs + h1_dofs, 0.0);
        for (int dof = 0; dof < nd_dofs; ++dof) {
            if (!essential_nd_mask[static_cast<std::size_t>(dof)]) {
                rhs_p[dof] = load_p[dof];
            }
        }
    }

    mfem::Vector sol_block(nd_dofs + h1_dofs);
    int total_iterations = 0;
    run_minres_with_refinement(
        *state.saddle_op, *state.block_precond,
        state.k_curl_elim, state.g_beta_elim, essential_h1_mask,
        rhs_block, sol_block, relative_tolerance, 2000, total_iterations);

    a_dofs.SetSize(nd_dofs);
    p_dofs.SetSize(h1_dofs);
    {
        const double *sol_p = sol_block.HostRead();
        double *ap = a_dofs.HostWrite();
        double *pp = p_dofs.HostWrite();
        for (int dof = 0; dof < nd_dofs; ++dof) {
            ap[dof] = essential_nd_mask[static_cast<std::size_t>(dof)] ? 0.0 : sol_p[dof];
        }
        for (int dof = 0; dof < h1_dofs; ++dof) {
            pp[dof] = essential_h1_mask[static_cast<std::size_t>(dof)]
                ? 0.0
                : (state.beta * sol_p[nd_dofs + dof]);
        }
    }

    outcome.resolved_solver = "hypre_ams_boomeramg_minres";
    outcome.iterations = total_iterations;
    outcome.solve_ms = elapsed_ms(start);
}
#endif // FULLMAG_OEF2_HAS_MPI

// Strictly linear & SPD multi-sweep symmetric Gauss-Seidel block preconditioner
// for Tier-3 serial MINRES (TSan / non-MPI).  Running 4 symmetric GS sweeps
// remains strictly linear and SPD (eigenvalues of I - (I - A^{1/2} B A^{1/2})^k
// lie in (0, 1]) while materially improving block conditioning over 1 sweep.
class ScaledSerialGsPreconditioner final : public mfem::Solver {
public:
    ScaledSerialGsPreconditioner(
        const mfem::SparseMatrix &matrix,
        const std::vector<bool> &essential_mask,
        double interior_scale,
        int sweeps = 4)
        : mfem::Solver(matrix.Height()),
          gs_(matrix, 0, sweeps),
          essential_mask_(essential_mask),
          interior_scale_(interior_scale),
          tmp_in_(matrix.Height()),
          tmp_out_(matrix.Height())
    {}

    void SetOperator(const mfem::Operator &) override {}

    void Mult(const mfem::Vector &x, mfem::Vector &y) const override
    {
        const double *xp = x.HostRead();
        double *in_p = tmp_in_.HostWrite();
        for (int i = 0; i < height; ++i) {
            in_p[i] = essential_mask_[static_cast<std::size_t>(i)] ? 0.0 : xp[i];
        }
        tmp_out_ = 0.0;
        gs_.Mult(tmp_in_, tmp_out_);
        const double *out_p = tmp_out_.HostRead();
        double *yp = y.HostWrite();
        for (int i = 0; i < height; ++i) {
            yp[i] = essential_mask_[static_cast<std::size_t>(i)]
                ? xp[i]
                : (interior_scale_ * out_p[i]);
        }
    }

private:
    mfem::GSSmoother gs_;
    const std::vector<bool> &essential_mask_;
    double interior_scale_ = 1.0;
    mutable mfem::Vector tmp_in_;
    mutable mfem::Vector tmp_out_;
};

struct CachedSerialSaddle {
    double beta = 1.0;
    mfem::SparseMatrix p_a_elim;
    mfem::SparseMatrix h1_lap_elim;
    mfem::SparseMatrix k_curl_elim;
    mfem::SparseMatrix g_beta_elim;
    mfem::SparseMatrix h1_bdr_identity;
    mfem::Array<int> block_offsets;
    std::unique_ptr<mfem::TransposeOperator> g_beta_t;
    std::unique_ptr<mfem::BlockOperator> saddle_op;
    std::unique_ptr<ScaledSerialGsPreconditioner> p_a_gs;
    std::unique_ptr<ScaledSerialGsPreconditioner> p_h1_gs;
    std::unique_ptr<mfem::BlockDiagonalPreconditioner> block_precond;
};

std::unique_ptr<CachedSerialSaddle> build_cached_serial_saddle(
    const MeshBounds &bounds,
    mfem::FiniteElementSpace &nd_space,
    mfem::FiniteElementSpace &h1_space,
    const mfem::SparseMatrix &curl_matrix,
    const mfem::SparseMatrix &gradient_matrix,
    const std::vector<bool> &essential_nd_mask,
    const std::vector<bool> &essential_h1_mask,
    double mu0_si,
    double beta)
{
    const int nd_dofs = nd_space.GetVSize();
    const int h1_dofs = h1_space.GetVSize();
    const double diameter = bounds.diameter;
    const double gamma = 1.0 / (mu0_si * diameter * diameter);
    require(std::isfinite(gamma) && gamma > 0.0,
        "OE-F2 Tier-3 shift gamma must be finite and positive");

    auto state = std::make_unique<CachedSerialSaddle>();
    state->beta = beta;

    mfem::ConstantCoefficient curl_coeff(diameter);
    mfem::ConstantCoefficient mass_coeff(1.0 / diameter);
    mfem::BilinearForm p_a_form(&nd_space);
    p_a_form.AddDomainIntegrator(new mfem::CurlCurlIntegrator(curl_coeff));
    p_a_form.AddDomainIntegrator(new mfem::VectorFEMassIntegrator(mass_coeff));
    p_a_form.Assemble();
    p_a_form.Finalize();
    state->p_a_elim = build_eliminated_csr(
        p_a_form.SpMat(), essential_nd_mask, essential_nd_mask, 1.0, 1.0);

    mfem::ConstantCoefficient inv_diam_coeff(1.0 / diameter);
    mfem::BilinearForm h1_lap_form(&h1_space);
    h1_lap_form.AddDomainIntegrator(new mfem::DiffusionIntegrator(inv_diam_coeff));
    h1_lap_form.Assemble();
    h1_lap_form.Finalize();
    state->h1_lap_elim = build_eliminated_csr(
        h1_lap_form.SpMat(), essential_h1_mask, essential_h1_mask, 1.0, 1.0);

    state->k_curl_elim = build_eliminated_csr(
        curl_matrix, essential_nd_mask, essential_nd_mask, 1.0, 1.0);
    state->g_beta_elim = build_eliminated_csr(
        gradient_matrix, essential_nd_mask, essential_h1_mask, 0.0, beta);
    state->h1_bdr_identity = build_boundary_identity_csr(h1_dofs, essential_h1_mask);

    state->block_offsets.SetSize(3);
    state->block_offsets[0] = 0;
    state->block_offsets[1] = nd_dofs;
    state->block_offsets[2] = nd_dofs + h1_dofs;

    state->g_beta_t = std::make_unique<mfem::TransposeOperator>(&state->g_beta_elim);
    state->saddle_op = std::make_unique<mfem::BlockOperator>(state->block_offsets);
    state->saddle_op->SetDiagonalBlock(0, &state->k_curl_elim);
    state->saddle_op->SetBlock(0, 1, &state->g_beta_elim);
    state->saddle_op->SetBlock(1, 0, state->g_beta_t.get());
    state->saddle_op->SetDiagonalBlock(1, &state->h1_bdr_identity);

    const double alpha_a = mu0_si * diameter;
    const double alpha_p = (gamma / beta) / (beta * diameter);
    state->p_a_gs = std::make_unique<ScaledSerialGsPreconditioner>(
        state->p_a_elim, essential_nd_mask, alpha_a, /*sweeps=*/4);
    state->p_h1_gs = std::make_unique<ScaledSerialGsPreconditioner>(
        state->h1_lap_elim, essential_h1_mask, alpha_p, /*sweeps=*/4);

    state->block_precond = std::make_unique<mfem::BlockDiagonalPreconditioner>(state->block_offsets);
    state->block_precond->SetDiagonalBlock(0, state->p_a_gs.get());
    state->block_precond->SetDiagonalBlock(1, state->p_h1_gs.get());

    return state;
}

void solve_cached_serial_saddle(
    CachedSerialSaddle &state,
    const mfem::Vector &current_load,
    const std::vector<bool> &essential_nd_mask,
    const std::vector<bool> &essential_h1_mask,
    double relative_tolerance,
    mfem::Vector &a_dofs,
    mfem::Vector &p_dofs,
    LinearSolveOutcome &outcome)
{
    const auto start = SteadyClock::now();
    const int nd_dofs = static_cast<int>(essential_nd_mask.size());
    const int h1_dofs = static_cast<int>(essential_h1_mask.size());

    mfem::Vector rhs_block(nd_dofs + h1_dofs);
    {
        const double *load_p = current_load.HostRead();
        double *rhs_p = rhs_block.HostWrite();
        std::fill(rhs_p, rhs_p + nd_dofs + h1_dofs, 0.0);
        for (int dof = 0; dof < nd_dofs; ++dof) {
            if (!essential_nd_mask[static_cast<std::size_t>(dof)]) {
                rhs_p[dof] = load_p[dof];
            }
        }
    }

    const int max_iters = std::min(20000, std::max(4000, (nd_dofs + h1_dofs) * 2));
    mfem::Vector sol_block(nd_dofs + h1_dofs);
    int total_iterations = 0;
    run_minres_with_refinement(
        *state.saddle_op, *state.block_precond,
        state.k_curl_elim, state.g_beta_elim, essential_h1_mask,
        rhs_block, sol_block, relative_tolerance, max_iters, total_iterations);

    a_dofs.SetSize(nd_dofs);
    p_dofs.SetSize(h1_dofs);
    {
        const double *sol_p = sol_block.HostRead();
        double *ap = a_dofs.HostWrite();
        double *pp = p_dofs.HostWrite();
        for (int dof = 0; dof < nd_dofs; ++dof) {
            ap[dof] = essential_nd_mask[static_cast<std::size_t>(dof)] ? 0.0 : sol_p[dof];
        }
        for (int dof = 0; dof < h1_dofs; ++dof) {
            pp[dof] = essential_h1_mask[static_cast<std::size_t>(dof)]
                ? 0.0
                : (state.beta * sol_p[nd_dofs + dof]);
        }
    }

    outcome.resolved_solver = "mfem_block_gs_minres";
    outcome.iterations = total_iterations;
    outcome.solve_ms = elapsed_ms(start);
}

std::unique_ptr<SparseLinearSolver> build_cached_direct_saddle_solver(
    const mfem::SparseMatrix &k_curl_int,
    const mfem::SparseMatrix &g_int,
    double beta,
    double relative_tolerance,
    SparseExecutionTarget execution_target,
    SparseCpuBackendPolicy cpu_backend,
    bool allow_failure_return)
{
    const mfem::SparseMatrix saddle_beta =
        assemble_equilibrated_saddle_point_csr(k_curl_int, g_int, beta);

    SparseSolveConfig cfg;
    cfg.kind = SparseMatrixKind::SymmetricIndefinite;
    cfg.execution_target = execution_target;
    cfg.cpu_backend = cpu_backend;
    cfg.relative_tolerance = std::clamp(0.1 * relative_tolerance, 1.0e-13, 1.0e-12);
    cfg.absolute_tolerance = 0.0;
    cfg.maximum_iterations = 2000;
    cfg.max_refinement_sweeps = 2;

    if (allow_failure_return) {
        try {
            return std::make_unique<SparseLinearSolver>(saddle_beta, cfg);
        } catch (const std::runtime_error &) {
            return nullptr;
        }
    }
    return std::make_unique<SparseLinearSolver>(saddle_beta, cfg);
}

bool solve_cached_direct_saddle(
    const SparseLinearSolver &solver,
    const std::vector<int> &nd_int_to_full,
    const std::vector<int> &h1_int_to_full,
    const mfem::Vector &current_load,
    int nd_dofs,
    int h1_dofs,
    double beta,
    bool allow_failure_return,
    mfem::Vector &a_dofs,
    mfem::Vector &p_dofs,
    LinearSolveOutcome &outcome)
{
    const auto start = SteadyClock::now();
    const int n_nd_int = static_cast<int>(nd_int_to_full.size());
    const int n_h1_int = static_cast<int>(h1_int_to_full.size());

    mfem::Vector rhs_int(n_nd_int + n_h1_int);
    rhs_int.UseDevice(false);
    rhs_int = 0.0;
    {
        const double *load_p = current_load.HostRead();
        for (int i = 0; i < n_nd_int; ++i) {
            rhs_int[i] = load_p[nd_int_to_full[static_cast<std::size_t>(i)]];
        }
    }

    mfem::Vector sol_int(n_nd_int + n_h1_int);
    sol_int.UseDevice(false);
    const auto stats = solver.solve(rhs_int, sol_int, 0.0);
    if (!stats.converged) {
        if (allow_failure_return) {
            return false;
        }
        std::ostringstream message;
        message.setf(std::ios::scientific);
        message.precision(17);
        message << "OE-F2 sparse direct equilibrated solver (" << stats.resolved_solver
                << ") did not converge: rel_res=" << stats.independent_relative_residual;
        throw std::runtime_error(message.str());
    }

    a_dofs.SetSize(nd_dofs);
    p_dofs.SetSize(h1_dofs);
    {
        const double *sol_p = sol_int.HostRead();
        double *ap = a_dofs.HostWrite();
        double *pp = p_dofs.HostWrite();
        std::fill(ap, ap + nd_dofs, 0.0);
        std::fill(pp, pp + h1_dofs, 0.0);
        for (int i = 0; i < n_nd_int; ++i) {
            ap[nd_int_to_full[static_cast<std::size_t>(i)]] = sol_p[i];
        }
        for (int j = 0; j < n_h1_int; ++j) {
            pp[h1_int_to_full[static_cast<std::size_t>(j)]] = beta * sol_p[n_nd_int + j];
        }
    }

    outcome.resolved_solver = stats.resolved_solver;
    outcome.iterations = stats.iterations;
    outcome.solve_ms = elapsed_ms(start);
    return true;
}

std::uint64_t double_canonical_bits(double value) noexcept
{
    if (value == 0.0) {
        value = 0.0; // Canonicalize -0.0 to +0.0.
    }
    std::uint64_t bits = 0;
    std::memcpy(&bits, &value, sizeof(bits));
    return bits;
}

void fnv1a_mix_u64(std::uint64_t &hash, std::uint64_t value) noexcept
{
    constexpr std::uint64_t kFnvPrime = 1099511628211ULL;
    for (int byte = 0; byte < 8; ++byte) {
        hash ^= (value >> (byte * 8)) & 0xffULL;
        hash *= kFnvPrime;
    }
}

std::uint64_t compute_mesh_geometry_hash(const mfem::Mesh &mesh)
{
    std::uint64_t hash = 14695981039346656037ULL;
    const int nv = mesh.GetNV();
    const int ne = mesh.GetNE();
    const int nbe = mesh.GetNBE();
    fnv1a_mix_u64(hash, static_cast<std::uint64_t>(nv));
    fnv1a_mix_u64(hash, static_cast<std::uint64_t>(ne));
    fnv1a_mix_u64(hash, static_cast<std::uint64_t>(nbe));
    fnv1a_mix_u64(hash, static_cast<std::uint64_t>(mesh.GetNEdges()));
    fnv1a_mix_u64(hash, static_cast<std::uint64_t>(mesh.GetNFaces()));
    fnv1a_mix_u64(hash, mesh.GetNodes() != nullptr ? 1ULL : 0ULL);

    for (int v = 0; v < nv; ++v) {
        const double *coord = mesh.GetVertex(v);
        fnv1a_mix_u64(hash, double_canonical_bits(coord[0]));
        fnv1a_mix_u64(hash, double_canonical_bits(coord[1]));
        fnv1a_mix_u64(hash, double_canonical_bits(coord[2]));
    }
    if (const mfem::GridFunction *nodes = mesh.GetNodes(); nodes != nullptr) {
        const double *data = nodes->HostRead();
        const int sz = nodes->Size();
        fnv1a_mix_u64(hash, static_cast<std::uint64_t>(sz));
        for (int i = 0; i < sz; ++i) {
            fnv1a_mix_u64(hash, double_canonical_bits(data[i]));
        }
    }
    mfem::Array<int> verts;
    for (int e = 0; e < ne; ++e) {
        mesh.GetElementVertices(e, verts);
        fnv1a_mix_u64(hash, static_cast<std::uint64_t>(mesh.GetAttribute(e)));
        fnv1a_mix_u64(hash, static_cast<std::uint64_t>(verts.Size()));
        for (int k = 0; k < verts.Size(); ++k) {
            fnv1a_mix_u64(hash, static_cast<std::uint64_t>(verts[k]));
        }
    }
    for (int b = 0; b < nbe; ++b) {
        mesh.GetBdrElementVertices(b, verts);
        fnv1a_mix_u64(hash, static_cast<std::uint64_t>(mesh.GetBdrAttribute(b)));
        fnv1a_mix_u64(hash, static_cast<std::uint64_t>(verts.Size()));
        for (int k = 0; k < verts.Size(); ++k) {
            fnv1a_mix_u64(hash, static_cast<std::uint64_t>(verts[k]));
        }
    }
    return hash;
}

struct VpCacheKey {
    int nv = 0;
    int ne = 0;
    int nbe = 0;
    int nedges = 0;
    int nfaces = 0;
    std::uint64_t geometry_hash = 0;
    std::uint64_t mu0_bits = 0;
    std::uint64_t rtol_bits = 0;
    SparseExecutionTarget execution_target = SparseExecutionTarget::Cpu;
    SparseCpuBackendPolicy cpu_backend = SparseCpuBackendPolicy::Auto;
    int cuda_device = -1;
    std::string boundary_gauge_variant;

    bool operator==(const VpCacheKey &other) const noexcept
    {
        return nv == other.nv &&
               ne == other.ne &&
               nbe == other.nbe &&
               nedges == other.nedges &&
               nfaces == other.nfaces &&
               geometry_hash == other.geometry_hash &&
               mu0_bits == other.mu0_bits &&
               rtol_bits == other.rtol_bits &&
               execution_target == other.execution_target &&
               cpu_backend == other.cpu_backend &&
               cuda_device == other.cuda_device &&
               boundary_gauge_variant == other.boundary_gauge_variant;
    }
};

VpCacheKey make_cache_key(
    const mfem::Mesh &mesh,
    const VectorPotentialOptions &options)
{
    VpCacheKey key;
    key.nv = mesh.GetNV();
    key.ne = mesh.GetNE();
    key.nbe = mesh.GetNBE();
    key.nedges = mesh.GetNEdges();
    key.nfaces = mesh.GetNFaces();
    key.geometry_hash = compute_mesh_geometry_hash(mesh);
    key.mu0_bits = double_canonical_bits(options.mu0_si);
    key.rtol_bits = double_canonical_bits(options.relative_tolerance);
    key.execution_target = options.execution_target;
    key.cpu_backend = options.cpu_backend;
    key.cuda_device = -1;
#if FULLMAG_OEF2_HAS_CUDSS
    if (options.execution_target == SparseExecutionTarget::GpuCudss) {
        int active_device = -1;
        if (cudaGetDevice(&active_device) == cudaSuccess) {
            key.cuda_device = active_device;
        } else {
            (void)cudaGetLastError();
        }
    }
#endif
    key.boundary_gauge_variant = options.boundary_gauge_variant;
    return key;
}

enum class CachedSolverRegime {
    TrivialZeroInterior,
    SpdInteriorOnly,
    DirectSaddlePoint,
    HypreAmsSaddlePoint,
    MfemSerialSaddlePoint,
};

struct CachedVpEntry {
    // Serializes concurrent Evaluate() calls that hit the same cached entry
    // (protects owned_mesh ElementTransformation and HYPRE/serial scratch).
    std::mutex eval_mutex;

    // Owned mesh copy so cached FE spaces/operators never dangle if the caller
    // destroys its input mfem::Mesh before cache eviction or process exit.
    // Declared FIRST so it is destroyed LAST.
    std::unique_ptr<mfem::Mesh> owned_mesh;
    MeshBounds bounds;

    std::unique_ptr<mfem::ND_FECollection> nd_fec;
    std::unique_ptr<mfem::H1_FECollection> h1_fec;
    std::unique_ptr<mfem::RT_FECollection> rt_fec;
    std::unique_ptr<mfem::L2_FECollection> l2_fec;

    std::unique_ptr<mfem::FiniteElementSpace> nd_space;
    std::unique_ptr<mfem::FiniteElementSpace> h1_space;
    std::unique_ptr<mfem::FiniteElementSpace> rt_space;
    std::unique_ptr<mfem::FiniteElementSpace> l2_space;
    std::unique_ptr<mfem::FiniteElementSpace> scalar_h1_space;

    int nd_dofs = 0;
    int h1_dofs = 0;
    int block_size = 0;
    int essential_nd_count = 0;
    int essential_h1_count = 0;

    std::vector<bool> essential_nd_mask;
    std::vector<bool> essential_h1_mask;
    std::vector<int> nd_full_to_int;
    std::vector<int> nd_int_to_full;
    std::vector<int> h1_full_to_int;
    std::vector<int> h1_int_to_full;

    std::unique_ptr<mfem::ConstantCoefficient> inverse_mu0_coeff;
    std::unique_ptr<mfem::BilinearForm> curl_form;
    std::unique_ptr<mfem::MixedBilinearForm> gradient_form;
    std::unique_ptr<mfem::DiscreteLinearOperator> curl_to_rt;
    std::unique_ptr<mfem::DiscreteLinearOperator> divergence;

    CachedSolverRegime regime = CachedSolverRegime::TrivialZeroInterior;
    double spd_alpha_a = 1.0;
    double saddle_beta = 1.0;
    std::unique_ptr<SparseLinearSolver> spd_solver;
    std::unique_ptr<SparseLinearSolver> saddle_direct_solver;
#if FULLMAG_OEF2_HAS_MPI
    std::unique_ptr<CachedHypreSaddle> hypre_saddle;
#endif
    std::unique_ptr<CachedSerialSaddle> serial_saddle;

    double proj_vol_scale = 1.0;
    double proj_inv_vol_scale = 1.0;
    std::unique_ptr<mfem::ConstantCoefficient> mass_scale_coeff;
    std::unique_ptr<mfem::BilinearForm> mass_form;
    std::unique_ptr<SparseLinearSolver> mass_solver;
};

// Process-wide serialization mutex guarding MPI/HYPRE/PETSc/cuDSS solver
// construction, evaluation, and cache invalidation across distinct cache keys.
// Lock ordering is strictly: vp_eval_mutex() -> vp_cache().mutex.
std::mutex &vp_eval_mutex() noexcept
{
    static std::mutex m;
    return m;
}

void vp_cache_atexit_cleanup()
{
    VectorPotentialCache::Invalidate();
}

struct VpLruCache {
    static constexpr std::size_t kMaxEntries = 4;

    struct Node {
        VpCacheKey key;
        std::shared_ptr<CachedVpEntry> entry;
    };

    std::mutex mutex;
    std::list<Node> lru;
    std::uint64_t hits = 0;
    std::uint64_t misses = 0;

    std::shared_ptr<CachedVpEntry> find(const VpCacheKey &key)
    {
        std::lock_guard<std::mutex> lock(mutex);
        for (auto it = lru.begin(); it != lru.end(); ++it) {
            if (it->key == key) {
                ++hits;
                if (it != lru.begin()) {
                    lru.splice(lru.begin(), lru, it);
                }
                return it->entry;
            }
        }
        ++misses;
        return nullptr;
    }

    void insert(const VpCacheKey &key, const std::shared_ptr<CachedVpEntry> &entry)
    {
        // Register LIFO atexit cleanup AFTER MPI/PETSc/HYPRE have been
        // initialized (and register a second idempotent hook once CUDA/cuDSS
        // has been initialized) so cached solver handles are destroyed while
        // those runtimes are still live.
        static const bool cpu_atexit_registered = []() {
            std::atexit(&vp_cache_atexit_cleanup);
            return true;
        }();
        (void)cpu_atexit_registered;
        if (key.execution_target == SparseExecutionTarget::GpuCudss) {
            static const bool cuda_atexit_registered = []() {
                std::atexit(&vp_cache_atexit_cleanup);
                return true;
            }();
            (void)cuda_atexit_registered;
        }

        std::list<Node> evicted;
        {
            std::lock_guard<std::mutex> lock(mutex);
            for (auto it = lru.begin(); it != lru.end(); ++it) {
                if (it->key == key) {
                    evicted.push_back(Node{it->key, std::move(it->entry)});
                    it->entry = entry;
                    if (it != lru.begin()) {
                        lru.splice(lru.begin(), lru, it);
                    }
                    break;
                }
            }
            if (evicted.empty()) {
                lru.push_front(Node{key, entry});
                while (lru.size() > kMaxEntries) {
                    evicted.splice(evicted.end(), lru, std::prev(lru.end()));
                }
            }
        }
        // Destroy any evicted HYPRE/PETSc/cuDSS entries outside the cache mutex.
        evicted.clear();
    }

    void clear() noexcept
    {
        std::list<Node> doomed;
        {
            std::lock_guard<std::mutex> lock(mutex);
            doomed.swap(lru);
        }
        // Destroy cached entries outside the cache mutex.
        doomed.clear();
    }

    VectorPotentialCacheStats stats() noexcept
    {
        std::lock_guard<std::mutex> lock(mutex);
        return VectorPotentialCacheStats{hits, misses, lru.size()};
    }
};

VpLruCache &vp_cache() noexcept
{
    static VpLruCache cache;
    return cache;
}

std::shared_ptr<CachedVpEntry> build_cached_vp_entry(
    const mfem::Mesh &input_mesh,
    const MeshBounds &bounds,
    const VectorPotentialOptions &options)
{
    auto entry = std::make_shared<CachedVpEntry>();
    entry->owned_mesh = std::make_unique<mfem::Mesh>(input_mesh);
    entry->bounds = bounds;
    mfem::Mesh &mesh = *entry->owned_mesh;
    require(has_trivial_vector_potential_topology(mesh),
        "OE-F2 topology certificate requires one connected domain with a closed spherical boundary");

    entry->nd_fec = std::make_unique<mfem::ND_FECollection>(1, 3);
    entry->h1_fec = std::make_unique<mfem::H1_FECollection>(1, 3);
    entry->nd_space = std::make_unique<mfem::FiniteElementSpace>(&mesh, entry->nd_fec.get());
    entry->h1_space = std::make_unique<mfem::FiniteElementSpace>(&mesh, entry->h1_fec.get());

    const int nd_dofs = entry->nd_space->GetVSize();
    const int h1_dofs = entry->h1_space->GetVSize();
    require(nd_dofs > 0 && h1_dofs > 0,
        "OE-F2 assembled an empty exact-sequence space");
    require(nd_dofs <= options.maximum_nd_dofs,
        "OE-F2 ND system exceeds the bounded CPU reference size");
    require(h1_dofs <= options.maximum_h1_dofs,
        "OE-F2 H1 system exceeds the bounded CPU reference size");
    require(nd_dofs <= std::numeric_limits<int>::max() - h1_dofs,
        "OE-F2 mixed system dimension overflows 32-bit int");
    entry->nd_dofs = nd_dofs;
    entry->h1_dofs = h1_dofs;
    entry->block_size = nd_dofs + h1_dofs;

    entry->inverse_mu0_coeff = std::make_unique<mfem::ConstantCoefficient>(1.0 / options.mu0_si);
    entry->curl_form = std::make_unique<mfem::BilinearForm>(entry->nd_space.get());
    entry->curl_form->AddDomainIntegrator(
        new mfem::CurlCurlIntegrator(*entry->inverse_mu0_coeff));
    entry->curl_form->Assemble();
    entry->curl_form->Finalize();

    entry->gradient_form = std::make_unique<mfem::MixedBilinearForm>(
        entry->h1_space.get(), entry->nd_space.get());
    entry->gradient_form->AddDomainIntegrator(
        new mfem::MixedVectorGradientIntegrator());
    entry->gradient_form->Assemble();
    entry->gradient_form->Finalize();

    const mfem::SparseMatrix &curl_matrix = entry->curl_form->SpMat();
    const mfem::SparseMatrix &gradient_matrix = entry->gradient_form->SpMat();
    require(curl_matrix.Height() == nd_dofs &&
            curl_matrix.Width() == nd_dofs,
        "OE-F2 curl block has an unexpected dimension");
    require(gradient_matrix.Height() == nd_dofs &&
            gradient_matrix.Width() == h1_dofs,
        "OE-F2 gradient block has an unexpected dimension");

    mfem::Array<int> essential_nd;
    mfem::Array<int> essential_h1;
    entry->nd_space->GetBoundaryTrueDofs(essential_nd);
    entry->h1_space->GetBoundaryTrueDofs(essential_h1);
    entry->essential_nd_count = essential_nd.Size();
    entry->essential_h1_count = essential_h1.Size();

    entry->essential_nd_mask.assign(static_cast<std::size_t>(nd_dofs), false);
    entry->essential_h1_mask.assign(static_cast<std::size_t>(h1_dofs), false);
    for (int index = 0; index < essential_nd.Size(); ++index) {
        const int dof = essential_nd[index];
        require(dof >= 0 && dof < nd_dofs, "OE-F2 essential ND DOF is out of range");
        entry->essential_nd_mask[static_cast<std::size_t>(dof)] = true;
    }
    for (int index = 0; index < essential_h1.Size(); ++index) {
        const int dof = essential_h1[index];
        require(dof >= 0 && dof < h1_dofs, "OE-F2 essential H1 DOF is out of range");
        entry->essential_h1_mask[static_cast<std::size_t>(dof)] = true;
    }

    entry->nd_full_to_int.assign(static_cast<std::size_t>(nd_dofs), -1);
    entry->nd_int_to_full.reserve(static_cast<std::size_t>(nd_dofs));
    for (int dof = 0; dof < nd_dofs; ++dof) {
        if (!entry->essential_nd_mask[static_cast<std::size_t>(dof)]) {
            entry->nd_full_to_int[static_cast<std::size_t>(dof)] =
                static_cast<int>(entry->nd_int_to_full.size());
            entry->nd_int_to_full.push_back(dof);
        }
    }

    entry->h1_full_to_int.assign(static_cast<std::size_t>(h1_dofs), -1);
    entry->h1_int_to_full.reserve(static_cast<std::size_t>(h1_dofs));
    for (int dof = 0; dof < h1_dofs; ++dof) {
        if (!entry->essential_h1_mask[static_cast<std::size_t>(dof)]) {
            entry->h1_full_to_int[static_cast<std::size_t>(dof)] =
                static_cast<int>(entry->h1_int_to_full.size());
            entry->h1_int_to_full.push_back(dof);
        }
    }

    const int n_nd_int = static_cast<int>(entry->nd_int_to_full.size());
    const int n_h1_int = static_cast<int>(entry->h1_int_to_full.size());

    if (n_nd_int == 0) {
        entry->regime = CachedSolverRegime::TrivialZeroInterior;
    } else if (n_h1_int == 0) {
        entry->regime = CachedSolverRegime::SpdInteriorOnly;
        entry->spd_alpha_a = options.mu0_si * bounds.diameter;
        const mfem::SparseMatrix k_scaled = extract_submatrix_csr(
            curl_matrix, entry->nd_int_to_full, entry->nd_full_to_int, n_nd_int,
            entry->spd_alpha_a);

        SparseSolveConfig spd_cfg;
        spd_cfg.kind = SparseMatrixKind::Spd;
        spd_cfg.execution_target = options.execution_target;
        spd_cfg.cpu_backend = options.cpu_backend;
        spd_cfg.relative_tolerance =
            std::clamp(0.1 * options.relative_tolerance, 1.0e-13, 1.0e-12);
        spd_cfg.absolute_tolerance = 0.0;
        spd_cfg.maximum_iterations = std::min(100000, std::max(2000, n_nd_int * 4));
        spd_cfg.max_refinement_sweeps = 2;

        entry->spd_solver = std::make_unique<SparseLinearSolver>(k_scaled, spd_cfg);
    } else {
        const mfem::SparseMatrix k_curl_int = extract_submatrix_csr(
            curl_matrix, entry->nd_int_to_full, entry->nd_full_to_int, n_nd_int, 1.0);
        const mfem::SparseMatrix g_int = extract_submatrix_csr(
            gradient_matrix, entry->nd_int_to_full, entry->h1_full_to_int, n_h1_int, 1.0);
        const double beta = compute_saddle_point_equilibration_beta(k_curl_int, g_int);
        entry->saddle_beta = beta;

        if (options.execution_target == SparseExecutionTarget::GpuCudss) {
            entry->saddle_direct_solver = build_cached_direct_saddle_solver(
                k_curl_int, g_int, beta, options.relative_tolerance,
                SparseExecutionTarget::GpuCudss, options.cpu_backend,
                /*allow_failure_return=*/false);
            entry->regime = CachedSolverRegime::DirectSaddlePoint;
        } else {
            switch (options.cpu_backend) {
            case SparseCpuBackendPolicy::PetscMumps:
                entry->saddle_direct_solver = build_cached_direct_saddle_solver(
                    k_curl_int, g_int, beta, options.relative_tolerance,
                    SparseExecutionTarget::Cpu, SparseCpuBackendPolicy::PetscMumps,
                    /*allow_failure_return=*/false);
                entry->regime = CachedSolverRegime::DirectSaddlePoint;
                break;
            case SparseCpuBackendPolicy::Hypre: {
#if FULLMAG_OEF2_HAS_MPI
                std::string hypre_reason;
                if (!build_cached_hypre_saddle(
                        mesh, bounds, *entry->nd_fec, *entry->nd_space, *entry->h1_space,
                        curl_matrix, gradient_matrix,
                        entry->essential_nd_mask, entry->essential_h1_mask,
                        options.mu0_si, beta, entry->hypre_saddle, hypre_reason)) {
                    throw std::runtime_error(
                        "OE-F2 explicit Hypre AMS+BoomerAMG backend unavailable: " +
                        hypre_reason);
                }
                entry->regime = CachedSolverRegime::HypreAmsSaddlePoint;
                break;
#else
                throw std::runtime_error(
                    "OE-F2 explicit Hypre AMS+BoomerAMG backend unavailable "
                    "(MFEM_USE_MPI off or FULLMAG_OET0_DISABLE_MPI=1)");
#endif
            }
            case SparseCpuBackendPolicy::MfemSerial:
                entry->serial_saddle = build_cached_serial_saddle(
                    bounds, *entry->nd_space, *entry->h1_space,
                    curl_matrix, gradient_matrix,
                    entry->essential_nd_mask, entry->essential_h1_mask,
                    options.mu0_si, beta);
                entry->regime = CachedSolverRegime::MfemSerialSaddlePoint;
                break;
            case SparseCpuBackendPolicy::Auto: {
                bool built = false;
#if FULLMAG_OEF2_HAS_PETSC
                entry->saddle_direct_solver = build_cached_direct_saddle_solver(
                    k_curl_int, g_int, beta, options.relative_tolerance,
                    SparseExecutionTarget::Cpu, SparseCpuBackendPolicy::PetscMumps,
                    /*allow_failure_return=*/true);
                if (entry->saddle_direct_solver != nullptr) {
                    entry->regime = CachedSolverRegime::DirectSaddlePoint;
                    built = true;
                }
#endif
#if FULLMAG_OEF2_HAS_MPI
                if (!built) {
                    std::string hypre_reason;
                    if (build_cached_hypre_saddle(
                            mesh, bounds, *entry->nd_fec, *entry->nd_space, *entry->h1_space,
                            curl_matrix, gradient_matrix,
                            entry->essential_nd_mask, entry->essential_h1_mask,
                            options.mu0_si, beta, entry->hypre_saddle, hypre_reason)) {
                        entry->regime = CachedSolverRegime::HypreAmsSaddlePoint;
                        built = true;
                    }
                }
#endif
                if (!built) {
                    entry->serial_saddle = build_cached_serial_saddle(
                        bounds, *entry->nd_space, *entry->h1_space,
                        curl_matrix, gradient_matrix,
                        entry->essential_nd_mask, entry->essential_h1_mask,
                        options.mu0_si, beta);
                    entry->regime = CachedSolverRegime::MfemSerialSaddlePoint;
                }
                break;
            }
            }
        }
    }

    // Compatible exact-sequence curl and divergence operators.
    entry->rt_fec = std::make_unique<mfem::RT_FECollection>(0, 3);
    entry->rt_space = std::make_unique<mfem::FiniteElementSpace>(&mesh, entry->rt_fec.get());
    entry->curl_to_rt = std::make_unique<mfem::DiscreteLinearOperator>(
        entry->nd_space.get(), entry->rt_space.get());
    entry->curl_to_rt->AddDomainInterpolator(new mfem::CurlInterpolator());
    entry->curl_to_rt->Assemble();
    entry->curl_to_rt->Finalize();

    entry->l2_fec = std::make_unique<mfem::L2_FECollection>(0, 3);
    entry->l2_space = std::make_unique<mfem::FiniteElementSpace>(&mesh, entry->l2_fec.get());
    entry->divergence = std::make_unique<mfem::DiscreteLinearOperator>(
        entry->rt_space.get(), entry->l2_space.get());
    entry->divergence->AddDomainInterpolator(new mfem::DivergenceInterpolator());
    entry->divergence->Assemble();
    entry->divergence->Finalize();

    // H1 nodal-projection mass matrix & factor-once SPD solver.
    entry->scalar_h1_space = std::make_unique<mfem::FiniteElementSpace>(
        &mesh, entry->h1_fec.get(), 1, mfem::Ordering::byNODES);
    const int scalar_dofs = entry->scalar_h1_space->GetVSize();
    require(scalar_dofs == mesh.GetNV(),
        "OE-F2 nodal projection requires a P1 H1 space with one DOF per vertex");

    const double vol_scale = bounds.diameter * bounds.diameter * bounds.diameter;
    require(std::isfinite(vol_scale) && vol_scale > 0.0,
        "OE-F2 mesh volume scale must be finite and positive");
    entry->proj_vol_scale = vol_scale;
    entry->proj_inv_vol_scale = 1.0 / vol_scale;

    entry->mass_scale_coeff = std::make_unique<mfem::ConstantCoefficient>(
        entry->proj_inv_vol_scale);
    entry->mass_form = std::make_unique<mfem::BilinearForm>(entry->scalar_h1_space.get());
    entry->mass_form->AddDomainIntegrator(
        new mfem::MassIntegrator(*entry->mass_scale_coeff));
    entry->mass_form->Assemble();
    entry->mass_form->Finalize();

    const double proj_rel_tol = std::max(options.relative_tolerance, 1.0e-12);
    SparseSolveConfig mass_config;
    mass_config.kind = SparseMatrixKind::Spd;
    mass_config.execution_target = options.execution_target;
    mass_config.cpu_backend = options.cpu_backend;
    mass_config.relative_tolerance = std::clamp(0.1 * proj_rel_tol, 1.0e-13, 1.0e-12);
    mass_config.absolute_tolerance = 0.0;
    mass_config.maximum_iterations = std::min(20000, std::max(2000, scalar_dofs * 2));
    mass_config.max_refinement_sweeps = 2;

    entry->mass_solver = std::make_unique<SparseLinearSolver>(
        entry->mass_form->SpMat(), mass_config);

    return entry;
}

std::vector<double> project_compatible_h_to_nodes_cached(
    CachedVpEntry &entry,
    const mfem::Vector &compatible_h,
    double relative_tolerance,
    double &maximum_residual)
{
    mfem::Mesh &mesh = *entry.owned_mesh;
    mfem::GridFunction rt_h(entry.rt_space.get());
    require(rt_h.Size() == compatible_h.Size(),
        "OE-F2 compatible H coefficient count does not match RT0 space");
    rt_h.UseDevice(false);
    {
        const double *src_h = compatible_h.HostRead();
        double *dst_h = rt_h.HostWrite();
        std::copy(src_h, src_h + compatible_h.Size(), dst_h);
    }

    mfem::FiniteElementSpace &scalar_space = *entry.scalar_h1_space;
    const int scalar_dofs = scalar_space.GetVSize();
    const double vol_scale = entry.proj_vol_scale;
    const double inv_vol_scale = entry.proj_inv_vol_scale;

    // Single-pass element/quadrature assembly for all three Cartesian RHS vectors.
    std::array<mfem::Vector, 3> rhs_components;
    for (int c = 0; c < 3; ++c) {
        rhs_components[static_cast<std::size_t>(c)].SetSize(scalar_dofs);
        rhs_components[static_cast<std::size_t>(c)].UseDevice(false);
        rhs_components[static_cast<std::size_t>(c)] = 0.0;
    }

    mfem::Array<int> element_dofs;
    mfem::Vector shape;
    mfem::Vector h_value(3);
    shape.UseDevice(false);
    h_value.UseDevice(false);
    for (int element = 0; element < mesh.GetNE(); ++element) {
        const mfem::FiniteElement *fe = scalar_space.GetFE(element);
        mfem::ElementTransformation *tr = mesh.GetElementTransformation(element);
        scalar_space.GetElementDofs(element, element_dofs);
        const int nd = fe->GetDof();
        shape.SetSize(nd);
        const int order = std::max(2, 2 * fe->GetOrder() + tr->OrderW());
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), order);
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            const double weight = tr->Weight() * ip.weight * inv_vol_scale;
            fe->CalcShape(ip, shape);
            rt_h.GetVectorValue(*tr, ip, h_value);
            for (int c = 0; c < 3; ++c) {
                const double comp = h_value[c];
                require(std::isfinite(comp),
                    "OE-F2 compatible H field is non-finite during nodal projection");
                const double scaled = comp * weight;
                mfem::Vector &rhs_c = rhs_components[static_cast<std::size_t>(c)];
                for (int local = 0; local < nd; ++local) {
                    const int dof = element_dofs[local];
                    require(dof >= 0 && dof < scalar_dofs,
                        "OE-F2 H1 element DOF index is out of bounds");
                    rhs_c[dof] += shape[local] * scaled;
                }
            }
        }
    }

    mfem::Vector solution(scalar_dofs);
    mfem::Vector residual(scalar_dofs);
    solution.UseDevice(false);
    residual.UseDevice(false);
    std::vector<double> nodal(static_cast<std::size_t>(scalar_dofs) * 3u, 0.0);
    maximum_residual = 0.0;
    for (int component = 0; component < 3; ++component) {
        const mfem::Vector &rhs = rhs_components[static_cast<std::size_t>(component)];
        solution = 0.0;
        const auto stats = entry.mass_solver->solve(rhs, solution, 0.0);
        if (!stats.converged) {
            std::ostringstream message;
            message.setf(std::ios::scientific);
            message.precision(17);
            message << "OE-F2 nodal H1 projection solver (" << stats.resolved_solver
                    << ") did not converge: rel_res=" << stats.independent_relative_residual;
            throw std::invalid_argument(message.str());
        }
        host_sparse_mult(entry.mass_form->SpMat(), solution, residual);
        const double *rhs_p = rhs.HostRead();
        const double *sol_p = solution.HostRead();
        double *res_p = residual.HostReadWrite();
        for (int i = 0; i < scalar_dofs; ++i) {
            res_p[i] -= rhs_p[i];
        }
        const double scaled_res_norm = residual.Norml2();
        const double scaled_rhs_norm = rhs.Norml2();
        const double unscaled_res_norm = scaled_res_norm * vol_scale;
        const double unscaled_rhs_norm = scaled_rhs_norm * vol_scale;
        const double residual_scale = std::max(1.0, unscaled_rhs_norm);
        if (!(std::isfinite(unscaled_res_norm) &&
                unscaled_res_norm <= relative_tolerance * residual_scale)) {
            std::ostringstream message;
            message.setf(std::ios::scientific);
            message.precision(17);
            message << "OE-F2 nodal H1 projection residual exceeds the declared tolerance: "
                    << unscaled_res_norm << " > "
                    << relative_tolerance * residual_scale;
            throw std::invalid_argument(message.str());
        }
        maximum_residual = std::max(maximum_residual, unscaled_res_norm / residual_scale);
        for (int node = 0; node < scalar_dofs; ++node) {
            nodal[static_cast<std::size_t>(node) * 3u +
                static_cast<std::size_t>(component)] = sol_p[node];
        }
    }
    for (double value : nodal) {
        require(std::isfinite(value),
            "OE-F2 nodal H1 projection produced a non-finite value");
    }
    return nodal;
}

} // namespace

bool has_trivial_vector_potential_topology(const mfem::Mesh &mesh)
{
    if (mesh.Dimension() != 3 || mesh.SpaceDimension() != 3 || mesh.Nonconforming() ||
        mesh.GetNE() == 0 || static_cast<int64_t>(mesh.GetNV()) - mesh.GetNEdges() +
            mesh.GetNFaces() - mesh.GetNE() != 1) {
        return false;
    }

    std::vector<int> cells(mesh.GetNE(), -1);
    std::vector<int> surface(mesh.GetNFaces(), -1);
    // Each boundary edge has exactly two incident boundary faces. Store the
    // first face until paired (-2); -1 denotes an edge outside the boundary.
    std::vector<int> edge_face(mesh.GetNEdges(), -1);
    std::vector<bool> boundary_vertex(mesh.GetNV());
    mfem::Array<int> edges, orientations, vertices;
    int cell_components = mesh.GetNE();
    int boundary_components = 0;
    int64_t boundary_faces = 0, boundary_edges = 0, boundary_vertices = 0;
    for (int face = 0; face < mesh.GetNFaces(); ++face) {
        int first, second;
        mesh.GetFaceElements(face, &first, &second);
        if (second >= 0) {
            if (join_components(cells, first, second)) {
                --cell_components;
            }
            continue;
        }
        ++boundary_components;
        ++boundary_faces;
        mesh.GetFaceVertices(face, vertices);
        for (int vertex : vertices) {
            if (!boundary_vertex[vertex]) {
                boundary_vertex[vertex] = true;
                ++boundary_vertices;
            }
        }
        mesh.GetFaceEdges(face, edges, orientations);
        for (int edge : edges) {
            int &incident = edge_face[edge];
            if (incident == -2) {
                return false;
            }
            if (incident == -1) {
                incident = face;
                ++boundary_edges;
            } else {
                if (join_components(surface, incident, face)) {
                    --boundary_components;
                }
                incident = -2;
            }
        }
    }

    // A connected closed boundary of Euler characteristic two bounds a ball
    // for the conforming polyhedral domains embedded in R^3 accepted here.
    return cell_components == 1 && boundary_components == 1 &&
        boundary_vertices - boundary_edges + boundary_faces == 2 &&
        std::none_of(edge_face.begin(), edge_face.end(), [](int face) { return face >= 0; });
}

VectorPotentialResult VectorPotentialSolver::Evaluate(
    const fullmag::fem::transport::ConservativeCurrentView &source,
    const VectorPotentialOptions &options)
{
    const mfem::Mesh &mesh = *source.space().GetMesh();
    validate_options(options, mesh, source);
    const MeshBounds bounds = compute_mesh_bounds(mesh);

    // Serialize across distinct cache keys so concurrent threads never invoke
    // MPI/HYPRE/PETSc/cuDSS simultaneously or race with cache invalidation.
    std::lock_guard<std::mutex> global_eval_lock(vp_eval_mutex());

    const VpCacheKey key = make_cache_key(mesh, options);
    std::shared_ptr<CachedVpEntry> entry = vp_cache().find(key);
    if (entry == nullptr) {
        entry = build_cached_vp_entry(mesh, bounds, options);
        vp_cache().insert(key, entry);
    }

    const int nd_dofs = entry->nd_dofs;
    const int h1_dofs = entry->h1_dofs;
    const int block_size = entry->block_size;
    require(nd_dofs <= options.maximum_nd_dofs,
        "OE-F2 ND system exceeds the bounded CPU reference size");
    require(h1_dofs <= options.maximum_h1_dofs,
        "OE-F2 H1 system exceeds the bounded CPU reference size");

    std::lock_guard<std::mutex> eval_lock(entry->eval_mutex);

    mfem::VectorGridFunctionCoefficient current_coefficient(&source.field());
    mfem::LinearForm current_load(entry->nd_space.get());
    current_load.AddDomainIntegrator(
        new mfem::VectorFEDomainLFIntegrator(current_coefficient));
    current_load.Assemble();

    const mfem::SparseMatrix &curl_matrix = entry->curl_form->SpMat();
    const mfem::SparseMatrix &gradient_matrix = entry->gradient_form->SpMat();
    const int n_nd_int = static_cast<int>(entry->nd_int_to_full.size());

    mfem::Vector a_dofs(nd_dofs);
    mfem::Vector p_dofs(h1_dofs);
    a_dofs.UseDevice(false);
    p_dofs.UseDevice(false);
    a_dofs = 0.0;
    p_dofs = 0.0;
    LinearSolveOutcome linear_outcome{};

    switch (entry->regime) {
    case CachedSolverRegime::TrivialZeroInterior:
        // Every ND edge lies on the essential boundary; A == 0, p == 0 identically.
        linear_outcome.resolved_solver = "trivial_zero_interior";
        linear_outcome.iterations = 0;
        linear_outcome.solve_ms = 0.0;
        break;
    case CachedSolverRegime::SpdInteriorOnly: {
        const auto start = SteadyClock::now();
        mfem::Vector f_scaled(n_nd_int);
        f_scaled.UseDevice(false);
        {
            const double *load_p = current_load.HostRead();
            for (int i = 0; i < n_nd_int; ++i) {
                f_scaled[i] = entry->spd_alpha_a *
                    load_p[entry->nd_int_to_full[static_cast<std::size_t>(i)]];
            }
        }
        mfem::Vector a_int(n_nd_int);
        a_int.UseDevice(false);
        const auto stats = entry->spd_solver->solve(f_scaled, a_int, 0.0);
        if (!stats.converged) {
            std::ostringstream message;
            message.setf(std::ios::scientific);
            message.precision(17);
            message << "OE-F2 SPD interior curl solve (" << stats.resolved_solver
                    << ") did not converge: rel_res=" << stats.independent_relative_residual;
            throw std::runtime_error(message.str());
        }
        {
            const double *a_int_p = a_int.HostRead();
            double *a_full_p = a_dofs.HostReadWrite();
            for (int i = 0; i < n_nd_int; ++i) {
                a_full_p[entry->nd_int_to_full[static_cast<std::size_t>(i)]] = a_int_p[i];
            }
        }
        linear_outcome.resolved_solver = stats.resolved_solver;
        linear_outcome.iterations = stats.iterations;
        linear_outcome.solve_ms = elapsed_ms(start);
        break;
    }
    case CachedSolverRegime::DirectSaddlePoint: {
        const bool allow_fallback =
            options.execution_target == SparseExecutionTarget::Cpu &&
            options.cpu_backend == SparseCpuBackendPolicy::Auto;
        const bool solved = solve_cached_direct_saddle(
            *entry->saddle_direct_solver,
            entry->nd_int_to_full, entry->h1_int_to_full, current_load,
            nd_dofs, h1_dofs, entry->saddle_beta,
            allow_fallback, a_dofs, p_dofs, linear_outcome);
        if (!solved) {
            // Runtime Auto fallback if direct solve ever failed to converge on a new RHS.
            bool recovered = false;
#if FULLMAG_OEF2_HAS_MPI
            if (entry->hypre_saddle == nullptr) {
                std::string hypre_reason;
                (void)build_cached_hypre_saddle(
                    *entry->owned_mesh, entry->bounds,
                    *entry->nd_fec, *entry->nd_space, *entry->h1_space,
                    curl_matrix, gradient_matrix,
                    entry->essential_nd_mask, entry->essential_h1_mask,
                    options.mu0_si, entry->saddle_beta,
                    entry->hypre_saddle, hypre_reason);
            }
            if (entry->hypre_saddle != nullptr) {
                solve_cached_hypre_saddle(
                    *entry->hypre_saddle, current_load,
                    entry->essential_nd_mask, entry->essential_h1_mask,
                    options.relative_tolerance, a_dofs, p_dofs, linear_outcome);
                recovered = true;
            }
#endif
            if (!recovered) {
                if (entry->serial_saddle == nullptr) {
                    entry->serial_saddle = build_cached_serial_saddle(
                        entry->bounds, *entry->nd_space, *entry->h1_space,
                        curl_matrix, gradient_matrix,
                        entry->essential_nd_mask, entry->essential_h1_mask,
                        options.mu0_si, entry->saddle_beta);
                }
                solve_cached_serial_saddle(
                    *entry->serial_saddle, current_load,
                    entry->essential_nd_mask, entry->essential_h1_mask,
                    options.relative_tolerance, a_dofs, p_dofs, linear_outcome);
            }
        }
        break;
    }
    case CachedSolverRegime::HypreAmsSaddlePoint:
#if FULLMAG_OEF2_HAS_MPI
        solve_cached_hypre_saddle(
            *entry->hypre_saddle, current_load,
            entry->essential_nd_mask, entry->essential_h1_mask,
            options.relative_tolerance, a_dofs, p_dofs, linear_outcome);
        break;
#else
        throw std::runtime_error(
            "OE-F2 Hypre AMS+BoomerAMG regime selected without MPI support");
#endif
    case CachedSolverRegime::MfemSerialSaddlePoint:
        solve_cached_serial_saddle(
            *entry->serial_saddle, current_load,
            entry->essential_nd_mask, entry->essential_h1_mask,
            options.relative_tolerance, a_dofs, p_dofs, linear_outcome);
        break;
    }

    const double *a_host = a_dofs.HostRead();
    const double *p_host = p_dofs.HostRead();
    for (int index = 0; index < nd_dofs; ++index) {
        require(std::isfinite(a_host[index]),
            "OE-F2 mixed solve produced a non-finite A coefficient");
    }
    for (int index = 0; index < h1_dofs; ++index) {
        require(std::isfinite(p_host[index]),
            "OE-F2 mixed solve produced a non-finite gauge coefficient");
    }

    // Recompute the physical weak-form residual blocks in O(nnz) using the
    // unmodified curl and gradient matrices so diagnostics stay tied to the
    // actual weak form rather than algebraic boundary-condition rows.
    const double *load_host = current_load.HostRead();
    mfem::Vector first_block(nd_dofs);
    first_block.UseDevice(false);
    host_sparse_mult(curl_matrix, a_dofs, first_block);
    host_sparse_add_mult(gradient_matrix, p_dofs, first_block);
    {
        double *fb = first_block.HostReadWrite();
        for (int row = 0; row < nd_dofs; ++row) {
            fb[row] = entry->essential_nd_mask[static_cast<std::size_t>(row)]
                ? 0.0
                : (fb[row] - load_host[row]);
        }
    }

    mfem::Vector constraint_block(h1_dofs);
    constraint_block.UseDevice(false);
    host_sparse_mult_transpose(gradient_matrix, a_dofs, constraint_block);
    {
        double *cb = constraint_block.HostReadWrite();
        for (int row = 0; row < h1_dofs; ++row) {
            if (entry->essential_h1_mask[static_cast<std::size_t>(row)]) {
                cb[row] = 0.0;
            }
        }
    }

    mfem::Vector compatible_b(entry->rt_space->GetVSize());
    compatible_b.UseDevice(false);
    host_sparse_mult(entry->curl_to_rt->SpMat(), a_dofs, compatible_b);

    mfem::Vector divergence_values(entry->l2_space->GetVSize());
    divergence_values.UseDevice(false);
    host_sparse_mult(entry->divergence->SpMat(), compatible_b, divergence_values);

    const double *cb_host = compatible_b.HostRead();
    VectorPotentialResult result;
    result.a_dofs_t_m.assign(a_host, a_host + nd_dofs);
    result.gauge_dofs_apm.assign(p_host, p_host + h1_dofs);
    result.compatible_b_dofs_t.assign(cb_host, cb_host + compatible_b.Size());
    result.compatible_h_dofs_apm.resize(static_cast<std::size_t>(compatible_b.Size()));
    mfem::Vector compatible_h(compatible_b.Size());
    compatible_h.UseDevice(false);
    for (int index = 0; index < compatible_b.Size(); ++index) {
        const double h_val = cb_host[index] / options.mu0_si;
        result.compatible_h_dofs_apm[static_cast<std::size_t>(index)] = h_val;
        compatible_h[index] = h_val;
    }

    double nodal_projection_residual = 0.0;
    const auto projection_start = SteadyClock::now();
    result.nodal_h_xyz_apm = project_compatible_h_to_nodes_cached(
        *entry, compatible_h,
        std::max(options.relative_tolerance, 1.0e-12),
        nodal_projection_residual);
    const double nodal_projection_ms = elapsed_ms(projection_start);

    result.diagnostics.nd_dofs = nd_dofs;
    result.diagnostics.h1_dofs = h1_dofs;
    result.diagnostics.block_size = block_size;
    result.diagnostics.harmonic_count = 0;
    result.diagnostics.essential_nd_dof_count = entry->essential_nd_count;
    result.diagnostics.essential_h1_dof_count = entry->essential_h1_count;
    result.diagnostics.first_block_residual = first_block.Norml2();
    result.diagnostics.constraint_residual = constraint_block.Norml2();
    result.diagnostics.weak_ampere_residual = first_block.Norml2();
    result.diagnostics.compatible_divergence_residual = divergence_values.Norml2();
    result.diagnostics.source_pairing_norm = current_load.Norml2();
    result.diagnostics.nodal_projection_residual = nodal_projection_residual;
    result.diagnostics.resolved_linear_solver = linear_outcome.resolved_solver;
    result.diagnostics.linear_iterations = linear_outcome.iterations;
    result.diagnostics.linear_solve_ms = linear_outcome.solve_ms;
    result.diagnostics.nodal_projection_ms = nodal_projection_ms;
    result.operator_version = operator_version;
    result.source_view_identity_digest = source.identity().view_identity_digest;
    result.boundary_gauge_variant = options.boundary_gauge_variant;

    const double scale = std::max(1.0, result.diagnostics.source_pairing_norm);
    const double tolerance = std::max(
        options.relative_tolerance * scale,
        128.0 * std::numeric_limits<double>::epsilon() * scale);
    require(result.diagnostics.first_block_residual <= tolerance,
        "OE-F2 first-block residual exceeds the declared tolerance");
    require(result.diagnostics.constraint_residual <= tolerance,
        "OE-F2 B^T A constraint residual exceeds the declared tolerance");
    require(result.diagnostics.compatible_divergence_residual <= tolerance,
        "OE-F2 compatible RT0 divergence exceeds the declared tolerance");
    return result;
}

void VectorPotentialCache::Invalidate() noexcept
{
    try {
        std::lock_guard<std::mutex> global_eval_lock(vp_eval_mutex());
        vp_cache().clear();
    } catch (...) {
        vp_cache().clear();
    }
}

VectorPotentialCacheStats VectorPotentialCache::Stats() noexcept
{
    return vp_cache().stats();
}

fullmag::fem::multiphysics::SparseExecutionTarget
resolve_oersted_execution_target(bool force_cpu_deterministic)
{
    if (force_cpu_deterministic) {
        return SparseExecutionTarget::Cpu;
    }
    for (const char *name : {"FULLMAG_OERSTED_FORCE_CPU", "FULLMAG_FEM_OERSTED_FORCE_CPU"}) {
        if (const char *env = std::getenv(name)) {
            if (env[0] == '1' && env[1] == '\0') {
                return SparseExecutionTarget::Cpu;
            }
        }
    }
#if FULLMAG_OEF2_HAS_CUDSS
    int device_count = 0;
    const cudaError_t status = cudaGetDeviceCount(&device_count);
    if (status == cudaSuccess && device_count > 0) {
        return SparseExecutionTarget::GpuCudss;
    }
    if (status != cudaSuccess) {
        (void)cudaGetLastError();
    }
#endif
    return SparseExecutionTarget::Cpu;
}

} // namespace fullmag::fem::oersted
