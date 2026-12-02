/*
 * Distributed MPI MUMPS elastic direct & BLR solver implementation (MUMPS 5.8.1).
 */

#include "cpu/mfem/mechanics/mumps_elastic_solver.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>

namespace fullmag::fem {

void MpiMumpsElasticSolver::release() noexcept {
#if defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS && defined(MFEM_USE_MPI)
    if (mumps_initialized_) {
        int finalized = 0;
        MPI_Finalized(&finalized);
        if (!finalized) {
            id_.job = -2;
            dmumps_c(&id_);
        }
        mumps_initialized_ = false;
    }
    irn_loc_.clear();
    jcn_loc_.clear();
    a_loc_.clear();
#endif
#if defined(MFEM_USE_MPI)
    if (comm_ != MPI_COMM_NULL) {
        int finalized = 0;
        MPI_Finalized(&finalized);
        if (!finalized) {
            MPI_Comm_free(&comm_);
        }
        comm_ = MPI_COMM_NULL;
    }
    recv_counts_.clear();
    displs_.clear();
    rhs_global_rank0_.clear();
#endif
    factorized_ = false;
    global_n_ = 0;
    local_row_start_ = 0;
    local_num_rows_ = 0;
    mpi_rank_ = 0;
    mpi_size_ = 1;
    inertia_ = {};
}

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)

bool MpiMumpsElasticSolver::factorize_distributed_triplets(
    MPI_Comm comm,
    int64_t global_n,
    int64_t local_row_start,
    int64_t local_num_rows,
    const std::vector<int> &rows_0based,
    const std::vector<int> &cols_0based,
    const std::vector<double> &vals,
    const MumpsElasticConfig &config,
    std::string &error)
{
    error.clear();
    release();

    ensure_mpi_initialized();
    if (global_n <= 0 || global_n > static_cast<int64_t>(std::numeric_limits<int>::max())) {
        error = "MpiMumpsElasticSolver: global_n out of valid MUMPS_INT range";
        return false;
    }
    if (rows_0based.size() != cols_0based.size() || rows_0based.size() != vals.size()) {
        error = "MpiMumpsElasticSolver: triplet array size mismatch";
        return false;
    }

#if !defined(FULLMAG_FEM_HAS_MUMPS) || !FULLMAG_FEM_HAS_MUMPS
    (void)comm;
    (void)local_row_start;
    (void)local_num_rows;
    (void)config;
    error = "MpiMumpsElasticSolver: libfullmag_fem was built without MUMPS support";
    return false;
#else
    MPI_Comm_dup(comm, &comm_);
    MPI_Comm_rank(comm_, &mpi_rank_);
    MPI_Comm_size(comm_, &mpi_size_);

    config_ = config;
    if (config_.exact_sylvester_inertia) {
        // Mandatory exact Sylvester inertia contract (04 §5.2.2–5.2.3):
        // SYM = 2, ICNTL(13) = 1, ICNTL(24) = 1, ICNTL(35) = 0!
        config_.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
        config_.use_blr = false;
    }

    global_n_ = global_n;
    local_row_start_ = local_row_start;
    local_num_rows_ = local_num_rows;

    // Build gather/scatter counts for 1D RHS/solution vectors.
    recv_counts_.assign(static_cast<size_t>(mpi_size_), 0);
    displs_.assign(static_cast<size_t>(mpi_size_), 0);
    const int my_count = static_cast<int>(local_num_rows_);
    const int my_disp = static_cast<int>(local_row_start_);
    MPI_Allgather(&my_count, 1, MPI_INT, recv_counts_.data(), 1, MPI_INT, comm_);
    MPI_Allgather(&my_disp, 1, MPI_INT, displs_.data(), 1, MPI_INT, comm_);
    if (mpi_rank_ == 0) {
        rhs_global_rank0_.assign(static_cast<size_t>(global_n_), 0.0);
    }

    const bool is_sym = (config_.symmetry != MumpsSymmetryKind::Unsymmetric);
    irn_loc_.clear();
    jcn_loc_.clear();
    a_loc_.clear();
    irn_loc_.reserve(vals.size());
    jcn_loc_.reserve(vals.size());
    a_loc_.reserve(vals.size());

    for (size_t k = 0; k < vals.size(); ++k) {
        const int r = rows_0based[k];
        const int c = cols_0based[k];
        if (r < 0 || r >= static_cast<int>(global_n_) || c < 0 || c >= static_cast<int>(global_n_)) {
            continue;
        }
        if (is_sym && c < r) {
            // MUMPS symmetric modes require strictly one triangle (upper c >= r).
            continue;
        }
        irn_loc_.push_back(static_cast<MUMPS_INT>(r + 1)); // 1-based Fortran indexing
        jcn_loc_.push_back(static_cast<MUMPS_INT>(c + 1));
        a_loc_.push_back(vals[k]);
    }

    std::memset(&id_, 0, sizeof(id_));
    id_.comm_fortran = static_cast<MUMPS_INT>(MPI_Comm_c2f(comm_));
    id_.par = 1; // Host participates in factorization and solve
    id_.sym = static_cast<MUMPS_INT>(config_.symmetry);
    id_.job = -1; // Initialize MUMPS instance
    dmumps_c(&id_);
    mumps_initialized_ = true;

    if (id_.infog[0] < 0) {
        error = "MpiMumpsElasticSolver: MUMPS initialization (job=-1) failed with INFOG(1)=" +
                std::to_string(id_.infog[0]);
        release();
        return false;
    }

    // Silence MUMPS stdout/stderr diagnostics.
    id_.icntl[0] = -1; // ICNTL(1): error stream
    id_.icntl[1] = -1; // ICNTL(2): diagnostic stream
    id_.icntl[2] = -1; // ICNTL(3): global info stream
    id_.icntl[3] = 0;  // ICNTL(4): print level = 0

    // Distributed assembled matrix format (ICNTL(5)=0, ICNTL(18)=3).
    id_.icntl[4] = 0;
    id_.icntl[17] = 3;

    // Parallel symbolic analysis + ParMETIS ordering (ICNTL(28)=2, ICNTL(29)=2)
    // with METIS (ICNTL(7)=5) sequential ordering fallback on np=1.
    id_.icntl[6] = 5;
    id_.icntl[27] = 2; // ICNTL(28) = 2 (parallel analysis)
    id_.icntl[28] = 2; // ICNTL(29) = 2 (ParMETIS)

    // Extra workspace percentage to prevent small-workspace failures in 3D elasticity.
    id_.icntl[13] = std::max(20, config_.workspace_relaxation_pct); // ICNTL(14)

    // Centralized RHS / solution (ICNTL(20)=0, ICNTL(21)=0).
    id_.icntl[19] = 0;
    id_.icntl[20] = 0;

    if (config_.exact_sylvester_inertia) {
        // Exact lossless Sylvester inertia mode (Task 13 HBAR contract):
        //   ICNTL(13) = 1 (disable ScaLAPACK at root so INFOG(12) includes all root negative pivots)
        //   ICNTL(24) = 1 (enable null-pivot detection so INFOG(28) reports zero pivots)
        //   ICNTL(35) = 0 (disable BLR compression)
        id_.icntl[12] = 1;
        id_.icntl[23] = 1;
        id_.icntl[34] = 0;
        id_.cntl[2] = 0.0; // CNTL(3): default null-pivot threshold
        applied_icntl13_ = 1;
        applied_icntl24_ = 1;
        applied_icntl35_ = 0;
        applied_cntl7_ = 0.0;
    } else if (config_.use_blr) {
        // BLR low-rank compression mode (04 §5.2.2):
        //   ICNTL(35) = 1 (automatic BLR)
        //   CNTL(7)   = blr_tol (default 1e-9)
        id_.icntl[12] = 0;
        id_.icntl[23] = 0;
        id_.icntl[34] = 1;
        id_.cntl[6] = config_.blr_tol;
        applied_icntl13_ = 0;
        applied_icntl24_ = 0;
        applied_icntl35_ = 1;
        applied_cntl7_ = config_.blr_tol;
    } else {
        id_.icntl[12] = 0;
        id_.icntl[23] = 0;
        id_.icntl[34] = 0;
        applied_icntl13_ = 0;
        applied_icntl24_ = 0;
        applied_icntl35_ = 0;
        applied_cntl7_ = 0.0;
    }
    applied_icntl28_ = 2;
    applied_icntl29_ = 2;

    id_.n = static_cast<MUMPS_INT>(global_n_);
    id_.nnz_loc = static_cast<MUMPS_INT8>(a_loc_.size());
    id_.nz_loc = static_cast<MUMPS_INT>(a_loc_.size());
    id_.irn_loc = irn_loc_.empty() ? nullptr : irn_loc_.data();
    id_.jcn_loc = jcn_loc_.empty() ? nullptr : jcn_loc_.data();
    id_.a_loc = a_loc_.empty() ? nullptr : a_loc_.data();

    // Job 1: Symbolic analysis
    id_.job = 1;
    dmumps_c(&id_);
    if (id_.infog[0] < 0) {
        error = "MpiMumpsElasticSolver: MUMPS analysis (job=1) failed with INFOG(1)=" +
                std::to_string(id_.infog[0]) + ", INFOG(2)=" + std::to_string(id_.infog[1]);
        release();
        return false;
    }

    // Job 2: Numerical factorization (retry once with larger ICNTL(14) if workspace underestimated)
    for (int attempt = 0; attempt < 3; ++attempt) {
        id_.job = 2;
        dmumps_c(&id_);
        if (id_.infog[0] == -8 || id_.infog[0] == -9) {
            id_.icntl[13] = std::max<MUMPS_INT>(id_.icntl[13] * 2, 100);
            continue;
        }
        break;
    }
    if (id_.infog[0] < 0) {
        error = "MpiMumpsElasticSolver: MUMPS factorization (job=2) failed with INFOG(1)=" +
                std::to_string(id_.infog[0]) + ", INFOG(2)=" + std::to_string(id_.infog[1]);
        release();
        return false;
    }

    inertia_ = {};
    inertia_.infog_status = static_cast<int>(id_.infog[0]);
    if (config_.exact_sylvester_inertia &&
        applied_icntl13_ == 1 &&
        applied_icntl24_ == 1 &&
        applied_icntl35_ == 0 &&
        id_.infog[0] == 0) {
        const int64_t n_neg = static_cast<int64_t>(id_.infog[11]);  // INFOG(12)
        const int64_t n_zero = static_cast<int64_t>(id_.infog[27]); // INFOG(28)
        inertia_.valid = true;
        inertia_.n_neg = n_neg;
        inertia_.n_zero = n_zero;
        inertia_.n_pos = global_n_ - n_neg - n_zero;
    } else {
        inertia_.valid = false;
    }

    factorized_ = true;
    return true;
#endif
}

bool MpiMumpsElasticSolver::factorize_hypre_par_matrix(
    const mfem::HypreParMatrix &a_par,
    const MumpsElasticConfig &config,
    std::string &error)
{
    error.clear();
    MPI_Comm comm = a_par.GetComm();
    int myid = 0;
    MPI_Comm_rank(comm, &myid);

    const int64_t global_n = static_cast<int64_t>(a_par.GetGlobalNumRows());
    const HYPRE_BigInt *rstarts = a_par.GetRowStarts();
    const HYPRE_BigInt *cstarts = a_par.GetColStarts();
    const int64_t row_start = static_cast<int64_t>(
        HYPRE_AssumedPartitionCheck() ? rstarts[0] : rstarts[myid]);
    const int64_t col_start = static_cast<int64_t>(
        HYPRE_AssumedPartitionCheck() ? cstarts[0] : cstarts[myid]);

    mfem::SparseMatrix diag, offd;
    HYPRE_BigInt *cmap = nullptr;
    a_par.GetDiag(diag);
    a_par.GetOffd(offd, cmap);

    const int local_rows = diag.Height();
    const int *Id = diag.GetI();
    const int *Jd = diag.GetJ();
    const double *Dd = diag.GetData();

    const int *Io = offd.GetI();
    const int *Jo = offd.GetJ();
    const double *Do = offd.GetData();

    std::vector<int> rows;
    std::vector<int> cols;
    std::vector<double> vals;
    rows.reserve(static_cast<size_t>(diag.NumNonZeroElems() + offd.NumNonZeroElems()));
    cols.reserve(rows.capacity());
    vals.reserve(rows.capacity());

    for (int i = 0; i < local_rows; ++i) {
        const int gi = static_cast<int>(row_start + i);
        for (int k = Id[i]; k < Id[i + 1]; ++k) {
            const int gj = static_cast<int>(col_start + Jd[k]);
            rows.push_back(gi);
            cols.push_back(gj);
            vals.push_back(Dd[k]);
        }
        if (cmap != nullptr && offd.Height() == local_rows) {
            for (int k = Io[i]; k < Io[i + 1]; ++k) {
                const int gj = static_cast<int>(cmap[Jo[k]]);
                rows.push_back(gi);
                cols.push_back(gj);
                vals.push_back(Do[k]);
            }
        }
    }

    return factorize_distributed_triplets(
        comm, global_n, row_start, local_rows, rows, cols, vals, config, error);
}

bool MpiMumpsElasticSolver::factorize_sparse_matrix(
    MPI_Comm comm,
    const mfem::SparseMatrix &a_mat,
    const MumpsElasticConfig &config,
    std::string &error)
{
    error.clear();
    ensure_mpi_initialized();
    int rank = 0, size = 1;
    MPI_Comm_rank(comm, &rank);
    MPI_Comm_size(comm, &size);

    const int n = a_mat.Height();
    if (n <= 0 || a_mat.Width() != n) {
        error = "MpiMumpsElasticSolver::factorize_sparse_matrix: invalid matrix dimensions";
        return false;
    }

    const int base = n / size;
    const int rem = n % size;
    const int row_start = rank * base + std::min(rank, rem);
    const int local_rows = base + (rank < rem ? 1 : 0);

    const int *I = a_mat.GetI();
    const int *J = a_mat.GetJ();
    const double *D = a_mat.GetData();

    std::vector<int> rows;
    std::vector<int> cols;
    std::vector<double> vals;
    rows.reserve(static_cast<size_t>(I[row_start + local_rows] - I[row_start]));
    cols.reserve(rows.capacity());
    vals.reserve(rows.capacity());

    for (int i = row_start; i < row_start + local_rows; ++i) {
        for (int k = I[i]; k < I[i + 1]; ++k) {
            rows.push_back(i);
            cols.push_back(J[k]);
            vals.push_back(D[k]);
        }
    }

    return factorize_distributed_triplets(
        comm, n, row_start, local_rows, rows, cols, vals, config, error);
}

bool MpiMumpsElasticSolver::run_mumps_solve_gather_scatter(
    const double *b_local,
    double *x_local,
    std::string &error)
{
#if !defined(FULLMAG_FEM_HAS_MUMPS) || !FULLMAG_FEM_HAS_MUMPS
    (void)b_local;
    (void)x_local;
    error = "MpiMumpsElasticSolver: built without MUMPS";
    return false;
#else
    MPI_Gatherv(
        b_local,
        static_cast<int>(local_num_rows_),
        MPI_DOUBLE,
        mpi_rank_ == 0 ? rhs_global_rank0_.data() : nullptr,
        recv_counts_.data(),
        displs_.data(),
        MPI_DOUBLE,
        0,
        comm_);

    id_.nrhs = 1;
    id_.lrhs = static_cast<MUMPS_INT>(global_n_);
    id_.rhs = (mpi_rank_ == 0) ? rhs_global_rank0_.data() : nullptr;
    id_.job = 3;
    dmumps_c(&id_);

    if (id_.infog[0] < 0) {
        error = "MpiMumpsElasticSolver: MUMPS solve (job=3) failed with INFOG(1)=" +
                std::to_string(id_.infog[0]) + ", INFOG(2)=" + std::to_string(id_.infog[1]);
        return false;
    }

    MPI_Scatterv(
        mpi_rank_ == 0 ? rhs_global_rank0_.data() : nullptr,
        recv_counts_.data(),
        displs_.data(),
        MPI_DOUBLE,
        x_local,
        static_cast<int>(local_num_rows_),
        MPI_DOUBLE,
        0,
        comm_);
    return true;
#endif
}

bool MpiMumpsElasticSolver::solve_hypre_par_vector(
    const mfem::HypreParMatrix &a_par,
    const mfem::HypreParVector &b_par,
    mfem::HypreParVector &x_par,
    MumpsSolveDiagnostics &out_diag,
    std::string &error)
{
    error.clear();
    out_diag = {};
    if (!factorized_) {
        error = "MpiMumpsElasticSolver::solve_hypre_par_vector: solver not factorized";
        return false;
    }
    if (b_par.Size() != local_num_rows_ || x_par.Size() != local_num_rows_) {
        error = "MpiMumpsElasticSolver::solve_hypre_par_vector: local vector size mismatch";
        return false;
    }

    out_diag.global_ndofs = global_n_;
    out_diag.mpi_size = mpi_size_;
    out_diag.icntl13 = applied_icntl13_;
    out_diag.icntl24 = applied_icntl24_;
    out_diag.icntl28 = applied_icntl28_;
    out_diag.icntl29 = applied_icntl29_;
    out_diag.icntl35 = applied_icntl35_;
    out_diag.cntl7 = applied_cntl7_;
    out_diag.inertia = inertia_;

    const double *b_ptr = b_par.HostRead();
    double *x_ptr = x_par.HostWrite();
    if (!run_mumps_solve_gather_scatter(b_ptr, x_ptr, error)) {
        return false;
    }

    // Compute exact distributed Euclidean residual r = b - A * x and global force balance!
    mfem::HypreParVector ax_par(b_par);
    mfem::HypreParVector r_par(b_par);
    mfem::HypreParVector dx_par(b_par);

    auto evaluate_residual = [&](double &out_rel_res, double &out_force_bal) {
        a_par.Mult(x_par, ax_par);
        const double *bp = b_par.HostRead();
        const double *axp = ax_par.HostRead();
        double *rp = r_par.HostWrite();
        double local_r2 = 0.0;
        double local_b2 = 0.0;
        double local_fsum[3] = {0.0, 0.0, 0.0};
        for (int i = 0; i < static_cast<int>(local_num_rows_); ++i) {
            const double ri = bp[i] - axp[i];
            rp[i] = ri;
            local_r2 += ri * ri;
            local_b2 += bp[i] * bp[i];
            const int64_t gi = local_row_start_ + i;
            local_fsum[gi % 3] += ri;
        }
        double local_reduce[5] = {local_r2, local_b2, local_fsum[0], local_fsum[1], local_fsum[2]};
        double global_reduce[5] = {0.0, 0.0, 0.0, 0.0, 0.0};
        MPI_Allreduce(local_reduce, global_reduce, 5, MPI_DOUBLE, MPI_SUM, comm_);
        const double b_nrm = std::sqrt(global_reduce[1]);
        const double r_nrm = std::sqrt(global_reduce[0]);
        const double f_nrm = std::sqrt(
            global_reduce[2] * global_reduce[2] +
            global_reduce[3] * global_reduce[3] +
            global_reduce[4] * global_reduce[4]);
        out_rel_res = (b_nrm > 0.0) ? (r_nrm / b_nrm) : r_nrm;
        out_force_bal = (b_nrm > 0.0) ? (f_nrm / b_nrm) : f_nrm;
    };

    double rel_res = 0.0;
    double force_bal = 0.0;
    evaluate_residual(rel_res, force_bal);

    // Optional distributed iterative refinement (polishes BLR factor to full FP64 accuracy!).
    int ref_steps = 0;
    while (ref_steps < config_.max_refinement_steps && rel_res > config_.rel_tol * 0.1) {
        const double *rp = r_par.HostRead();
        double *dxp = dx_par.HostWrite();
        if (!run_mumps_solve_gather_scatter(rp, dxp, error)) {
            return false;
        }
        double *xp = x_par.HostReadWrite();
        const double *dxr = dx_par.HostRead();
        for (int i = 0; i < static_cast<int>(local_num_rows_); ++i) {
            xp[i] += dxr[i];
        }
        ++ref_steps;
        evaluate_residual(rel_res, force_bal);
    }

    out_diag.rel_residual = rel_res;
    out_diag.force_balance_rel = force_bal;
    out_diag.refinement_steps = ref_steps;
    out_diag.converged = std::isfinite(rel_res) && (rel_res <= std::max(config_.rel_tol * 10.0, 1e-9));
    if (!out_diag.converged) {
        error = "MpiMumpsElasticSolver residual certification failed: rel_residual=" +
                std::to_string(rel_res);
        return false;
    }
    return true;
}

bool MpiMumpsElasticSolver::solve_replicated_vector(
    const mfem::SparseMatrix &a_mat,
    const mfem::Vector &b,
    mfem::Vector &x,
    MumpsSolveDiagnostics &out_diag,
    std::string &error)
{
    error.clear();
    out_diag = {};
    if (!factorized_) {
        error = "MpiMumpsElasticSolver::solve_replicated_vector: solver not factorized";
        return false;
    }
    if (b.Size() != global_n_) {
        error = "MpiMumpsElasticSolver::solve_replicated_vector: vector size mismatch";
        return false;
    }

    out_diag.global_ndofs = global_n_;
    out_diag.mpi_size = mpi_size_;
    out_diag.icntl13 = applied_icntl13_;
    out_diag.icntl24 = applied_icntl24_;
    out_diag.icntl28 = applied_icntl28_;
    out_diag.icntl29 = applied_icntl29_;
    out_diag.icntl35 = applied_icntl35_;
    out_diag.cntl7 = applied_cntl7_;
    out_diag.inertia = inertia_;

    x.SetSize(static_cast<int>(global_n_));
    std::vector<double> b_loc(static_cast<size_t>(local_num_rows_), 0.0);
    std::vector<double> x_loc(static_cast<size_t>(local_num_rows_), 0.0);
    for (int i = 0; i < static_cast<int>(local_num_rows_); ++i) {
        b_loc[static_cast<size_t>(i)] = b(static_cast<int>(local_row_start_ + i));
    }

    if (!run_mumps_solve_gather_scatter(b_loc.data(), x_loc.data(), error)) {
        return false;
    }
    MPI_Allgatherv(
        x_loc.data(),
        static_cast<int>(local_num_rows_),
        MPI_DOUBLE,
        x.GetData(),
        recv_counts_.data(),
        displs_.data(),
        MPI_DOUBLE,
        comm_);

    mfem::Vector ax(static_cast<int>(global_n_));
    mfem::Vector r(static_cast<int>(global_n_));
    auto eval_res = [&](double &out_rel_res, double &out_force_bal) {
        a_mat.Mult(x, ax);
        double r2 = 0.0, b2 = 0.0;
        double fsum[3] = {0.0, 0.0, 0.0};
        for (int i = 0; i < static_cast<int>(global_n_); ++i) {
            const double ri = b(i) - ax(i);
            r(i) = ri;
            r2 += ri * ri;
            b2 += b(i) * b(i);
            fsum[i % 3] += ri;
        }
        const double bn = std::sqrt(b2);
        const double rn = std::sqrt(r2);
        const double fn = std::sqrt(fsum[0] * fsum[0] + fsum[1] * fsum[1] + fsum[2] * fsum[2]);
        out_rel_res = (bn > 0.0) ? (rn / bn) : rn;
        out_force_bal = (bn > 0.0) ? (fn / bn) : fn;
    };

    double rel_res = 0.0, force_bal = 0.0;
    eval_res(rel_res, force_bal);

    int ref_steps = 0;
    std::vector<double> r_loc(static_cast<size_t>(local_num_rows_), 0.0);
    std::vector<double> dx_loc(static_cast<size_t>(local_num_rows_), 0.0);
    mfem::Vector dx(static_cast<int>(global_n_));
    while (ref_steps < config_.max_refinement_steps && rel_res > config_.rel_tol * 0.1) {
        for (int i = 0; i < static_cast<int>(local_num_rows_); ++i) {
            r_loc[static_cast<size_t>(i)] = r(static_cast<int>(local_row_start_ + i));
        }
        if (!run_mumps_solve_gather_scatter(r_loc.data(), dx_loc.data(), error)) {
            return false;
        }
        MPI_Allgatherv(
            dx_loc.data(),
            static_cast<int>(local_num_rows_),
            MPI_DOUBLE,
            dx.GetData(),
            recv_counts_.data(),
            displs_.data(),
            MPI_DOUBLE,
            comm_);
        x += dx;
        ++ref_steps;
        eval_res(rel_res, force_bal);
    }

    out_diag.rel_residual = rel_res;
    out_diag.force_balance_rel = force_bal;
    out_diag.refinement_steps = ref_steps;
    out_diag.converged = std::isfinite(rel_res) && (rel_res <= std::max(config_.rel_tol * 10.0, 1e-9));
    if (!out_diag.converged) {
        error = "MpiMumpsElasticSolver (replicated) residual certification failed: rel_residual=" +
                std::to_string(rel_res);
        return false;
    }
    return true;
}

#endif // FULLMAG_HAS_MFEM_STACK && MFEM_USE_MPI

} // namespace fullmag::fem
