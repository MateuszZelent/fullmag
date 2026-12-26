/*
 * FEM CPU Intel oneMKL PARDISO direct & Frozen-Factor PCG elastic solver implementation.
 */

#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"

#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
#include <mkl_pardiso.h>
#include <mkl_service.h>
#include <mkl_spblas.h>
#endif

#if defined(_OPENMP)
#include <omp.h>
#endif

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <limits>
#include <map>
#include <mutex>
#include <sstream>

#if defined(__linux__)
#include <unistd.h>
#endif

namespace fullmag::fem {

namespace {

std::atomic<uint64_t> g_fem_ooc_dir_seq{0u};
std::mutex g_fem_ooc_env_mutex;

struct ScopedOocEnvGuard {
    bool active = false;
    std::unique_lock<std::mutex> lock;
    bool had_cfg = false;
    bool had_path = false;
    bool had_keep = false;
    std::string prev_cfg;
    std::string prev_path;
    std::string prev_keep;

    ScopedOocEnvGuard(bool enable, const std::string &cfg_path, const std::string &data_prefix)
        : active(enable && !cfg_path.empty())
    {
        if (!active) {
            return;
        }
        lock = std::unique_lock<std::mutex>(g_fem_ooc_env_mutex);
#if defined(__linux__)
        if (const char *v = std::getenv("MKL_PARDISO_OOC_CFG_FILE")) {
            had_cfg = true;
            prev_cfg = v;
        }
        if (const char *v = std::getenv("MKL_PARDISO_OOC_PATH")) {
            had_path = true;
            prev_path = v;
        }
        if (const char *v = std::getenv("MKL_PARDISO_OOC_KEEP_FILE")) {
            had_keep = true;
            prev_keep = v;
        }
        ::setenv("MKL_PARDISO_OOC_CFG_FILE", cfg_path.c_str(), 1);
        ::setenv("MKL_PARDISO_OOC_PATH", data_prefix.c_str(), 1);
        ::setenv("MKL_PARDISO_OOC_KEEP_FILE", "0", 1);
#else
        (void)data_prefix;
#endif
    }

    ~ScopedOocEnvGuard() {
        if (!active) {
            return;
        }
#if defined(__linux__)
        if (had_cfg) {
            ::setenv("MKL_PARDISO_OOC_CFG_FILE", prev_cfg.c_str(), 1);
        } else {
            ::unsetenv("MKL_PARDISO_OOC_CFG_FILE");
        }
        if (had_path) {
            ::setenv("MKL_PARDISO_OOC_PATH", prev_path.c_str(), 1);
        } else {
            ::unsetenv("MKL_PARDISO_OOC_PATH");
        }
        if (had_keep) {
            ::setenv("MKL_PARDISO_OOC_KEEP_FILE", prev_keep.c_str(), 1);
        } else {
            ::unsetenv("MKL_PARDISO_OOC_KEEP_FILE");
        }
#endif
    }

    ScopedOocEnvGuard(const ScopedOocEnvGuard &) = delete;
    ScopedOocEnvGuard &operator=(const ScopedOocEnvGuard &) = delete;
};

uint64_t parse_ram_budget_mb_env() {
    const char *env = std::getenv("FULLMAG_FEM_MKL_PARDISO_RAM_BUDGET_MB");
    if (env == nullptr || *env == '\0') {
        return 0u;
    }
    char *end = nullptr;
    const unsigned long long val = std::strtoull(env, &end, 10);
    if (end == env || val == 0ull) {
        return 0u;
    }
    return static_cast<uint64_t>(val);
}

template <typename T>
void numa_first_touch_zero(std::vector<T> &buf, size_t n) {
    buf.resize(n);
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static)
#endif
    for (int64_t i = 0; i < static_cast<int64_t>(n); ++i) {
        buf[static_cast<size_t>(i)] = static_cast<T>(0);
    }
}

template <typename T, typename U>
void numa_first_touch_copy(std::vector<T> &dst, const std::vector<U> &src) {
    const size_t n = src.size();
    dst.resize(n);
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static)
#endif
    for (int64_t i = 0; i < static_cast<int64_t>(n); ++i) {
        dst[static_cast<size_t>(i)] = static_cast<T>(src[static_cast<size_t>(i)]);
    }
}

double omp_dot(const double *a, const double *b, int64_t n) {
    double sum = 0.0;
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static) reduction(+:sum)
#endif
    for (int64_t i = 0; i < n; ++i) {
        sum += a[i] * b[i];
    }
    return sum;
}

} // namespace

FemOmpRuntimeMapsReport inspect_fem_proc_self_maps_omp_hygiene() {
    FemOmpRuntimeMapsReport rep{};
#if defined(__linux__)
    std::ifstream in("/proc/self/maps");
    std::string line;
    while (std::getline(in, line)) {
        if (line.find("libgomp.so") != std::string::npos) {
            rep.has_libgomp = true;
            if (rep.libgomp_path.empty()) {
                const auto pos = line.find('/');
                if (pos != std::string::npos) {
                    rep.libgomp_path = line.substr(pos);
                }
            }
        }
        if (line.find("libiomp5.so") != std::string::npos) {
            rep.has_libiomp5 = true;
        }
        if (line.find("libmkl_gnu_thread.so") != std::string::npos) {
            rep.has_mkl_gnu_thread = true;
        }
        if (line.find("libmkl_intel_thread.so") != std::string::npos) {
            rep.has_mkl_intel_thread = true;
        }
    }
#endif
    return rep;
}

int64_t parse_fem_mkl_ooc_mode_env() {
    const char *raw = std::getenv("FULLMAG_FEM_MKL_PARDISO_OOC_MODE");
    if (raw == nullptr || *raw == '\0') {
        return 0;
    }
    std::string val(raw);
    std::transform(val.begin(), val.end(), val.begin(),
        [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    if (val == "2" || val == "forced" || val == "ooc" || val == "forced_ooc") {
        return 2;
    }
    if (val == "1" || val == "auto" || val == "auto_ooc") {
        return 1;
    }
    return 0;
}

#if FULLMAG_HAS_MFEM_STACK

bool upper_triangle_csr_with_diagonal(
    const mfem::SparseMatrix &mat,
    const std::vector<uint8_t> *ess_mask,
    double diag_scale,
    MklCsrMatrixData &out,
    std::string &error)
{
    error.clear();
    const int n = mat.Height();
    if (n <= 0 || mat.Width() != n) {
        error = "upper_triangle_csr_with_diagonal: matrix must be square and non-empty";
        return false;
    }
    if (ess_mask != nullptr && static_cast<int>(ess_mask->size()) != n) {
        error = "upper_triangle_csr_with_diagonal: ess_mask size mismatch";
        return false;
    }

    const int *I = mat.GetI();
    const int *J = mat.GetJ();
    const double *D = mat.GetData();

    out.n = static_cast<int64_t>(n);
    out.storage = MklCsrStorageKind::UpperTriangleWithDiagonal;
    out.is_complex = false;
    out.ia.assign(static_cast<size_t>(n) + 1u, 0);
    out.ja.clear();
    out.values.clear();
    out.ja.reserve(static_cast<size_t>(mat.NumNonZeroElems() / 2 + n));
    out.values.reserve(out.ja.capacity());

    std::vector<std::pair<int64_t, double>> row_entries;
    row_entries.reserve(64u);

    for (int i = 0; i < n; ++i) {
        out.ia[static_cast<size_t>(i)] = static_cast<int64_t>(out.ja.size());
        const bool row_ess = (ess_mask != nullptr && (*ess_mask)[static_cast<size_t>(i)] != 0u);
        if (row_ess) {
            out.ja.push_back(static_cast<int64_t>(i));
            out.values.push_back(diag_scale);
            continue;
        }

        row_entries.clear();
        for (int k = I[i]; k < I[i + 1]; ++k) {
            const int j = J[k];
            if (j < i || j >= n) {
                continue;
            }
            if (ess_mask != nullptr && (*ess_mask)[static_cast<size_t>(j)] != 0u) {
                continue;
            }
            row_entries.emplace_back(static_cast<int64_t>(j), D[k]);
        }
        std::sort(row_entries.begin(), row_entries.end(),
            [](const auto &a, const auto &b) { return a.first < b.first; });

        // Merge duplicate column indices and guarantee explicit diagonal j == i first in row.
        double diag_val = 0.0;
        size_t idx = 0u;
        while (idx < row_entries.size() && row_entries[idx].first == static_cast<int64_t>(i)) {
            diag_val += row_entries[idx].second;
            ++idx;
        }
        out.ja.push_back(static_cast<int64_t>(i));
        out.values.push_back(diag_val);

        while (idx < row_entries.size()) {
            const int64_t col = row_entries[idx].first;
            double v = row_entries[idx].second;
            ++idx;
            while (idx < row_entries.size() && row_entries[idx].first == col) {
                v += row_entries[idx].second;
                ++idx;
            }
            out.ja.push_back(col);
            out.values.push_back(v);
        }
    }
    out.ia[static_cast<size_t>(n)] = static_cast<int64_t>(out.ja.size());
    return true;
}

bool full_csr_with_diagonal(
    const mfem::SparseMatrix &mat,
    MklCsrMatrixData &out,
    std::string &error)
{
    error.clear();
    const int n = mat.Height();
    if (n <= 0 || mat.Width() != n) {
        error = "full_csr_with_diagonal: matrix must be square and non-empty";
        return false;
    }

    const int *I = mat.GetI();
    const int *J = mat.GetJ();
    const double *D = mat.GetData();

    out.n = static_cast<int64_t>(n);
    out.storage = MklCsrStorageKind::FullWithDiagonal;
    out.is_complex = false;
    out.ia.assign(static_cast<size_t>(n) + 1u, 0);
    out.ja.clear();
    out.values.clear();
    out.ja.reserve(static_cast<size_t>(mat.NumNonZeroElems() + n));
    out.values.reserve(out.ja.capacity());

    std::vector<std::pair<int64_t, double>> row_entries;
    row_entries.reserve(96u);

    for (int i = 0; i < n; ++i) {
        out.ia[static_cast<size_t>(i)] = static_cast<int64_t>(out.ja.size());
        row_entries.clear();
        bool has_diag = false;
        for (int k = I[i]; k < I[i + 1]; ++k) {
            const int j = J[k];
            if (j < 0 || j >= n) {
                continue;
            }
            if (j == i) {
                has_diag = true;
            }
            row_entries.emplace_back(static_cast<int64_t>(j), D[k]);
        }
        if (!has_diag) {
            row_entries.emplace_back(static_cast<int64_t>(i), 0.0);
        }
        std::sort(row_entries.begin(), row_entries.end(),
            [](const auto &a, const auto &b) { return a.first < b.first; });

        size_t idx = 0u;
        while (idx < row_entries.size()) {
            const int64_t col = row_entries[idx].first;
            double v = row_entries[idx].second;
            ++idx;
            while (idx < row_entries.size() && row_entries[idx].first == col) {
                v += row_entries[idx].second;
                ++idx;
            }
            out.ja.push_back(col);
            out.values.push_back(v);
        }
    }
    out.ia[static_cast<size_t>(n)] = static_cast<int64_t>(out.ja.size());
    return true;
}

bool build_union_upper_csr_triple(
    const mfem::SparseMatrix &m_mat,
    const mfem::SparseMatrix &d_mat,
    const mfem::SparseMatrix &k_mat,
    const mfem::SparseMatrix *k_rot_opt,
    const std::vector<uint8_t> &ess_mask,
    MklUnionUpperCsrTriple &out,
    double &out_ess_diag_m,
    std::string &error)
{
    error.clear();
    const int n = m_mat.Height();
    if (n <= 0 || m_mat.Width() != n || d_mat.Height() != n || d_mat.Width() != n ||
        k_mat.Height() != n || k_mat.Width() != n) {
        error = "build_union_upper_csr_triple: M/D/K dimension mismatch";
        return false;
    }
    if (k_rot_opt != nullptr && (k_rot_opt->Height() != n || k_rot_opt->Width() != n)) {
        error = "build_union_upper_csr_triple: K_rot dimension mismatch";
        return false;
    }
    if (!ess_mask.empty() && static_cast<int>(ess_mask.size()) != n) {
        error = "build_union_upper_csr_triple: ess_mask size mismatch";
        return false;
    }

    double max_m_diag = 0.0;
    double max_d_diag = 0.0;
    double max_k_diag = 0.0;
    for (int i = 0; i < n; ++i) {
        max_m_diag = std::max(max_m_diag, std::abs(m_mat(i, i)));
        max_d_diag = std::max(max_d_diag, std::abs(d_mat(i, i)));
        max_k_diag = std::max(max_k_diag, std::abs(k_mat(i, i)));
    }
    out_ess_diag_m = (max_m_diag > 0.0) ? max_m_diag : 1.0;
    const double ess_diag_d = max_d_diag;
    const double ess_diag_k = max_k_diag;

    out.n = static_cast<int64_t>(n);
    out.ia.assign(static_cast<size_t>(n) + 1u, 0);
    out.ja.clear();
    out.m_val.clear();
    out.d_val.clear();
    out.k_val.clear();
    out.krot_val.clear();

    const int *Im = m_mat.GetI();
    const int *Jm = m_mat.GetJ();
    const double *Dm = m_mat.GetData();
    const int *Id = d_mat.GetI();
    const int *Jd = d_mat.GetJ();
    const double *Dd = d_mat.GetData();
    const int *Ik = k_mat.GetI();
    const int *Jk = k_mat.GetJ();
    const double *Dk = k_mat.GetData();
    const int *Ir = k_rot_opt ? k_rot_opt->GetI() : nullptr;
    const int *Jr = k_rot_opt ? k_rot_opt->GetJ() : nullptr;
    const double *Dr = k_rot_opt ? k_rot_opt->GetData() : nullptr;

    struct Val4 {
        double m = 0.0;
        double d = 0.0;
        double k = 0.0;
        double kr = 0.0;
    };
    std::map<int64_t, Val4> row_map;

    for (int i = 0; i < n; ++i) {
        out.ia[static_cast<size_t>(i)] = static_cast<int64_t>(out.ja.size());
        const bool row_ess = (!ess_mask.empty() && ess_mask[static_cast<size_t>(i)] != 0u);
        if (row_ess) {
            out.ja.push_back(static_cast<int64_t>(i));
            out.m_val.push_back(out_ess_diag_m);
            out.d_val.push_back(ess_diag_d);
            out.k_val.push_back(ess_diag_k);
            if (k_rot_opt != nullptr) {
                out.krot_val.push_back(0.0);
            }
            continue;
        }

        row_map.clear();
        row_map[static_cast<int64_t>(i)] = Val4{}; // guarantee explicit diagonal

        auto accumulate = [&](const int *row_ptr, const int *col_idx, const double *vals, int slot) {
            for (int p = row_ptr[i]; p < row_ptr[i + 1]; ++p) {
                const int j = col_idx[p];
                if (j < i || j >= n) {
                    continue;
                }
                if (!ess_mask.empty() && ess_mask[static_cast<size_t>(j)] != 0u) {
                    continue;
                }
                Val4 &entry = row_map[static_cast<int64_t>(j)];
                if (slot == 0) entry.m += vals[p];
                else if (slot == 1) entry.d += vals[p];
                else if (slot == 2) entry.k += vals[p];
                else entry.kr += vals[p];
            }
        };
        accumulate(Im, Jm, Dm, 0);
        accumulate(Id, Jd, Dd, 1);
        accumulate(Ik, Jk, Dk, 2);
        if (k_rot_opt != nullptr) {
            accumulate(Ir, Jr, Dr, 3);
        }

        for (const auto &kv : row_map) {
            out.ja.push_back(kv.first);
            out.m_val.push_back(kv.second.m);
            out.d_val.push_back(kv.second.d);
            out.k_val.push_back(kv.second.k);
            if (k_rot_opt != nullptr) {
                out.krot_val.push_back(kv.second.kr);
            }
        }
    }
    out.ia[static_cast<size_t>(n)] = static_cast<int64_t>(out.ja.size());
    return true;
}

bool select_pivoted_rbm_pin_dofs(
    int n_vdofs,
    const std::vector<int> &comp_dofs,
    const std::vector<std::vector<double>> &rbm_basis_rotated,
    const std::vector<uint8_t> &ess_mask,
    std::vector<int> &out_pin_dofs,
    std::string &error)
{
    error.clear();
    out_pin_dofs.clear();
    const int d_null = static_cast<int>(rbm_basis_rotated.size());
    if (d_null == 0) {
        return true;
    }

    std::vector<int> candidates;
    candidates.reserve(comp_dofs.size());
    double max_row_norm = 0.0;
    for (int gd : comp_dofs) {
        if (gd < 0 || gd >= n_vdofs) {
            continue;
        }
        if (!ess_mask.empty() && ess_mask[static_cast<size_t>(gd)] != 0u) {
            continue;
        }
        double n2 = 0.0;
        for (int m = 0; m < d_null; ++m) {
            const double v = rbm_basis_rotated[static_cast<size_t>(m)][static_cast<size_t>(gd)];
            n2 += v * v;
        }
        if (n2 > 0.0) {
            max_row_norm = std::max(max_row_norm, std::sqrt(n2));
            candidates.push_back(gd);
        }
    }
    if (static_cast<int>(candidates.size()) < d_null || !(max_row_norm > 0.0)) {
        error = "select_pivoted_rbm_pin_dofs: insufficient independent free DOFs to pin RBM nullspace";
        return false;
    }

    std::vector<std::vector<double>> q_rows;
    q_rows.reserve(static_cast<size_t>(d_null));
    std::vector<uint8_t> chosen(candidates.size(), 0u);
    std::vector<double> tmp(static_cast<size_t>(d_null), 0.0);

    for (int step = 0; step < d_null; ++step) {
        int best_idx = -1;
        double best_norm = -1.0;
        std::vector<double> best_vec(static_cast<size_t>(d_null), 0.0);

        for (size_t ci = 0; ci < candidates.size(); ++ci) {
            if (chosen[ci] != 0u) {
                continue;
            }
            const int gd = candidates[ci];
            for (int m = 0; m < d_null; ++m) {
                tmp[static_cast<size_t>(m)] =
                    rbm_basis_rotated[static_cast<size_t>(m)][static_cast<size_t>(gd)];
            }
            // Two-pass Gram-Schmidt orthogonalization against previously selected row directions
            for (int pass = 0; pass < 2; ++pass) {
                for (const auto &q : q_rows) {
                    double proj = 0.0;
                    for (int m = 0; m < d_null; ++m) {
                        proj += q[static_cast<size_t>(m)] * tmp[static_cast<size_t>(m)];
                    }
                    for (int m = 0; m < d_null; ++m) {
                        tmp[static_cast<size_t>(m)] -= proj * q[static_cast<size_t>(m)];
                    }
                }
            }
            double n2 = 0.0;
            for (int m = 0; m < d_null; ++m) {
                n2 += tmp[static_cast<size_t>(m)] * tmp[static_cast<size_t>(m)];
            }
            const double nrm = std::sqrt(n2);
            if (nrm > best_norm) {
                best_norm = nrm;
                best_idx = static_cast<int>(ci);
                best_vec = tmp;
            }
        }

        if (best_idx < 0 || !(best_norm > 1e-10 * max_row_norm)) {
            error = "select_pivoted_rbm_pin_dofs: RBM basis is rank-deficient on free DOFs";
            return false;
        }
        chosen[static_cast<size_t>(best_idx)] = 1u;
        out_pin_dofs.push_back(candidates[static_cast<size_t>(best_idx)]);
        const double inv = 1.0 / best_norm;
        for (int m = 0; m < d_null; ++m) {
            best_vec[static_cast<size_t>(m)] *= inv;
        }
        q_rows.push_back(std::move(best_vec));
    }

    std::sort(out_pin_dofs.begin(), out_pin_dofs.end());
    return true;
}

#endif // FULLMAG_HAS_MFEM_STACK

// ============================================================================
// MklInspectorExecutorSpMV
// ============================================================================

void MklInspectorExecutorSpMV::release() noexcept {
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    if (handle_ != nullptr) {
        mkl_sparse_destroy(handle_);
        handle_ = nullptr;
    }
    rows_start_.clear();
    rows_end_.clear();
    cols_.clear();
    vals_.clear();
#endif
    ready_ = false;
    n_ = 0;
}

bool MklInspectorExecutorSpMV::initialize(
    int64_t n,
    MklCsrStorageKind storage,
    const std::vector<int64_t> &ia,
    const std::vector<int64_t> &ja,
    const std::vector<double> &values,
    int expected_calls,
    std::string &error)
{
    error.clear();
    release();
    if (n <= 0 || ia.size() != static_cast<size_t>(n) + 1u || ja.size() != values.size()) {
        error = "MklInspectorExecutorSpMV::initialize: invalid CSR dimensions";
        return false;
    }
    if (n > static_cast<int64_t>(std::numeric_limits<int>::max()) ||
        static_cast<int64_t>(ja.size()) > static_cast<int64_t>(std::numeric_limits<int>::max())) {
        error = "MklInspectorExecutorSpMV::initialize: CSR size exceeds LP64 MKL_INT range";
        return false;
    }
#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    (void)storage;
    (void)expected_calls;
    error = "MklInspectorExecutorSpMV requires Intel oneMKL (FULLMAG_WITH_MKL=1)";
    return false;
#else
    n_ = n;
    storage_ = storage;
    expected_calls_ = std::max(1, expected_calls);

    // NUMA First-Touch allocation of 0-based 32-bit MKL_INT arrays and values.
    rows_start_.resize(static_cast<size_t>(n));
    rows_end_.resize(static_cast<size_t>(n));
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static)
#endif
    for (int64_t i = 0; i < n; ++i) {
        rows_start_[static_cast<size_t>(i)] = static_cast<MKL_INT>(ia[static_cast<size_t>(i)]);
        rows_end_[static_cast<size_t>(i)] = static_cast<MKL_INT>(ia[static_cast<size_t>(i) + 1u]);
    }
    numa_first_touch_copy(cols_, ja);
    numa_first_touch_copy(vals_, values);

    descr_.type = (storage_ == MklCsrStorageKind::UpperTriangleWithDiagonal)
        ? SPARSE_MATRIX_TYPE_SYMMETRIC
        : SPARSE_MATRIX_TYPE_GENERAL;
    descr_.mode = (storage_ == MklCsrStorageKind::UpperTriangleWithDiagonal)
        ? SPARSE_FILL_MODE_UPPER
        : SPARSE_FILL_MODE_FULL;
    descr_.diag = SPARSE_DIAG_NON_UNIT;

    const sparse_status_t st_create = mkl_sparse_d_create_csr(
        &handle_,
        SPARSE_INDEX_BASE_ZERO,
        static_cast<MKL_INT>(n_),
        static_cast<MKL_INT>(n_),
        rows_start_.data(),
        rows_end_.data(),
        cols_.data(),
        vals_.data());
    if (st_create != SPARSE_STATUS_SUCCESS) {
        error = "mkl_sparse_d_create_csr failed with status=" + std::to_string(static_cast<int>(st_create));
        release();
        return false;
    }

    const sparse_status_t st_hint = mkl_sparse_set_mv_hint(
        handle_,
        SPARSE_OPERATION_NON_TRANSPOSE,
        descr_,
        static_cast<MKL_INT>(expected_calls_));
    if (st_hint != SPARSE_STATUS_SUCCESS) {
        error = "mkl_sparse_set_mv_hint failed with status=" + std::to_string(static_cast<int>(st_hint));
        release();
        return false;
    }

    const sparse_status_t st_opt = mkl_sparse_optimize(handle_);
    if (st_opt != SPARSE_STATUS_SUCCESS) {
        error = "mkl_sparse_optimize failed with status=" + std::to_string(static_cast<int>(st_opt));
        release();
        return false;
    }
    ready_ = true;
    return true;
#endif
}

bool MklInspectorExecutorSpMV::update_values(const std::vector<double> &values, std::string &error) {
    error.clear();
#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    (void)values;
    error = "MklInspectorExecutorSpMV::update_values requires FULLMAG_WITH_MKL=1";
    return false;
#else
    if (!ready_ || values.size() != vals_.size()) {
        error = "MklInspectorExecutorSpMV::update_values: not initialized or size mismatch";
        return false;
    }
    if (handle_ != nullptr) {
        mkl_sparse_destroy(handle_);
        handle_ = nullptr;
    }
    const int64_t nnz = static_cast<int64_t>(values.size());
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static)
#endif
    for (int64_t k = 0; k < nnz; ++k) {
        vals_[static_cast<size_t>(k)] = values[static_cast<size_t>(k)];
    }

    const sparse_status_t st_create = mkl_sparse_d_create_csr(
        &handle_,
        SPARSE_INDEX_BASE_ZERO,
        static_cast<MKL_INT>(n_),
        static_cast<MKL_INT>(n_),
        rows_start_.data(),
        rows_end_.data(),
        cols_.data(),
        vals_.data());
    if (st_create != SPARSE_STATUS_SUCCESS) {
        error = "mkl_sparse_d_create_csr (update) failed with status=" + std::to_string(static_cast<int>(st_create));
        ready_ = false;
        return false;
    }
    const sparse_status_t st_hint = mkl_sparse_set_mv_hint(
        handle_, SPARSE_OPERATION_NON_TRANSPOSE, descr_, static_cast<MKL_INT>(expected_calls_));
    if (st_hint != SPARSE_STATUS_SUCCESS) {
        error = "mkl_sparse_set_mv_hint (update) failed with status=" + std::to_string(static_cast<int>(st_hint));
        ready_ = false;
        return false;
    }
    const sparse_status_t st_opt = mkl_sparse_optimize(handle_);
    if (st_opt != SPARSE_STATUS_SUCCESS) {
        error = "mkl_sparse_optimize (update) failed with status=" + std::to_string(static_cast<int>(st_opt));
        ready_ = false;
        return false;
    }
    return true;
#endif
}

bool MklInspectorExecutorSpMV::apply(
    const double *x,
    double *y,
    double alpha,
    double beta,
    std::string &error) const
{
    error.clear();
#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    (void)x;
    (void)y;
    (void)alpha;
    (void)beta;
    error = "MklInspectorExecutorSpMV::apply requires FULLMAG_WITH_MKL=1";
    return false;
#else
    if (!ready_ || handle_ == nullptr || x == nullptr || y == nullptr) {
        error = "MklInspectorExecutorSpMV::apply: invalid state or null vector";
        return false;
    }
    const sparse_status_t st = mkl_sparse_d_mv(
        SPARSE_OPERATION_NON_TRANSPOSE,
        alpha,
        handle_,
        descr_,
        x,
        beta,
        y);
    if (st != SPARSE_STATUS_SUCCESS) {
        error = "mkl_sparse_d_mv failed with status=" + std::to_string(static_cast<int>(st));
        return false;
    }
    return true;
#endif
}

// ============================================================================
// CpuMklPardisoSolver
// ============================================================================

CpuMklPardisoSolver::CpuMklPardisoSolver() {
    std::memset(pt_, 0, sizeof(pt_));
    std::memset(iparm_, 0, sizeof(iparm_));
}

CpuMklPardisoSolver::~CpuMklPardisoSolver() {
    release();
}

std::string CpuMklPardisoSolver::storage_kind_label() const {
    return (storage_kind_ == MklCsrStorageKind::FullWithDiagonal)
        ? "full_csr_with_diagonal"
        : "upper_triangle_csr_with_diagonal";
}

std::string CpuMklPardisoSolver::resolved_linear_solver_label() const {
    return (ooc_mode_ == 1 || ooc_mode_ == 2) ? "mkl_pardiso_ooc" : "mkl_pardiso_incore";
}

bool CpuMklPardisoSolver::configure_ooc_scratch(int64_t ooc_mode, std::string &error) {
    cleanup_ooc_scratch();
    const uint64_t seq = ++g_fem_ooc_dir_seq;
    long pid_val = 0;
#if defined(__linux__)
    pid_val = static_cast<long>(::getpid());
#endif
    std::ostringstream dir_ss;
    dir_ss << "/tmp/fullmag-fem-mkl-ooc-" << pid_val << "-" << seq;
    ooc_temp_dir_ = dir_ss.str();
    std::error_code ec;
    std::filesystem::create_directories(ooc_temp_dir_, ec);
    if (ec) {
        error = "mkl_pardiso_ooc: failed to create scratch dir " + ooc_temp_dir_ + ": " + ec.message();
        ooc_temp_dir_.clear();
        return false;
    }
    ooc_data_prefix_ = ooc_temp_dir_ + "/pardiso_ooc_data";
    ooc_cfg_path_ = ooc_temp_dir_ + "/pardiso_ooc.cfg";
    ooc_cfg_had_16mb_cap_ = false;
    {
        std::ofstream cfg(ooc_cfg_path_, std::ios::out | std::ios::trunc);
        if (!cfg.is_open()) {
            error = "mkl_pardiso_ooc: failed to write config " + ooc_cfg_path_;
            cleanup_ooc_scratch();
            return false;
        }
        cfg << "MKL_PARDISO_OOC_PATH = " << ooc_data_prefix_ << "\n";
        // ONLY force MKL_PARDISO_OOC_MAX_CORE_SIZE = 16 when iparm[59] == 2 (Forced NVMe OOC),
        // NEVER in Auto OOC (iparm[59] == 1)!
        if (ooc_mode == 2) {
            cfg << "MKL_PARDISO_OOC_MAX_CORE_SIZE = 16\n";
            ooc_cfg_had_16mb_cap_ = true;
        }
        cfg << "MKL_PARDISO_OOC_MAX_SWAP_SIZE = 0\n";
        cfg << "MKL_PARDISO_OOC_KEEP_FILE = 0\n";
    }
    return true;
}

void CpuMklPardisoSolver::cleanup_ooc_scratch() noexcept {
    std::lock_guard<std::mutex> lock(g_fem_ooc_env_mutex);
    if (!ooc_temp_dir_.empty()) {
        std::error_code ec;
        std::filesystem::remove_all(ooc_temp_dir_, ec);
        ooc_temp_dir_.clear();
        ooc_cfg_path_.clear();
        ooc_data_prefix_.clear();
        ooc_cfg_had_16mb_cap_ = false;
    }
}

void CpuMklPardisoSolver::populate_iparm_for_mode(int64_t mtype, int64_t ooc_mode) {
    std::memset(iparm_, 0, sizeof(iparm_));
    const bool is_spd = (mtype == 2);
    const bool is_sym_indef = (mtype == -2 || mtype == 6 || mtype == -4);

    // Exact 04 §5.1 Intel oneMKL PARDISO iparm[64] contract (0-based C indexing):
    iparm_[0] = 1;         // Explicit non-default control
    iparm_[1] = 3;         // Parallel OpenMP METIS nested dissection ordering
    iparm_[17] = -1;       // Report nnz(L) after phase=11
    iparm_[18] = 0;        // Disable Mflops counting
    iparm_[26] = 1;        // Enable CSR structural checker in phase=11 (cleared to 0 before phase=22/33!)
    iparm_[34] = 1;        // 0-based C/C++ CSR indexing
    iparm_[59] = ooc_mode; // 0 = In-Core, 1 = Auto OOC, 2 = Forced NVMe OOC

    if (is_spd) {
        iparm_[7] = 0;  // 04 §5.1: no internal refinement inside phase=33 (external conditional refinement if needed)
        iparm_[9] = 8;
        iparm_[10] = 0;
        iparm_[12] = 0;
        iparm_[20] = 0;
        iparm_[23] = 1; // 2-level parallel SPD factorization (requires iparm[10]=iparm[12]=0)
        iparm_[24] = 2; // Parallel OpenMP forward/backward solve (In-Core only!)
    } else if (is_sym_indef) {
        iparm_[7] = -2; // Up to 2 refinement steps with quad-precision residual accumulation
        iparm_[9] = 8;
        iparm_[10] = 1; // Scaling
        iparm_[12] = 1; // Duff-Koster weighted matching
        iparm_[20] = 1; // 1x1 + 2x2 Bunch-Kaufman pivoting
        iparm_[23] = 0;
        iparm_[24] = 0;
    } else {
        // Non-symmetric real (11) or complex general (13)
        iparm_[7] = -2;
        iparm_[9] = 13;
        iparm_[10] = 1;
        iparm_[12] = 1;
        iparm_[20] = 0;
        iparm_[23] = 10; // 2-level parallel non-symmetric factorization (In-Core only!)
        iparm_[24] = 0;
    }

    // MANDATORY NVMe OOC RULE (04 §5.1): whenever iparm[59] in {1, 2}, MUST zero iparm[23] & iparm[24]!
    if (ooc_mode == 1 || ooc_mode == 2) {
        iparm_[23] = 0;
        iparm_[24] = 0;
    }
}

void CpuMklPardisoSolver::release() noexcept {
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    if (factorized_ && n_ > 0) {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);
        long long int maxfct = 1, mnum = 1, mtype = static_cast<long long int>(mtype_);
        long long int phase = -1, n = static_cast<long long int>(n_), nrhs = 1, msglvl = 0, error = 0;
        long long int iparm_mkl[64];
        for (int i = 0; i < 64; ++i) {
            iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
        }
        double ddum = 0.0;
        long long int idum = 0;
        pardiso_64(
            pt_, &maxfct, &mnum, &mtype, &phase, &n,
            values_.empty() ? static_cast<void *>(&ddum) : static_cast<void *>(values_.data()),
            ia_mkl_.empty() ? &idum : ia_mkl_.data(),
            ja_mkl_.empty() ? &idum : ja_mkl_.data(),
            &idum, &nrhs, iparm_mkl, &msglvl, &ddum, &ddum, &error);
    }
#endif
    std::memset(pt_, 0, sizeof(pt_));
    std::memset(iparm_, 0, sizeof(iparm_));
    factorized_ = false;
    dynamic_ready_ = false;
    ooc_mode_ = 0;
    n_ = 0;
    peak_memory_kib_ = 0;
    ia_mkl_.clear();
    ja_mkl_.clear();
    values_.clear();
    rhs_scratch_.clear();
    spmv_.release();
    dyn_triple_ = {};
    dyn_ktilde_val_.clear();
    pcg_r_.clear();
    pcg_r_true_.clear();
    pcg_z_.clear();
    pcg_p_.clear();
    pcg_q_.clear();
    pcg_ax_.clear();
    cleanup_ooc_scratch();
}

bool CpuMklPardisoSolver::factorize_csr(
    int64_t n,
    int64_t mtype,
    int64_t ooc_mode,
    const std::vector<int64_t> &ia,
    const std::vector<int64_t> &ja,
    const std::vector<double> &values,
    std::string &error,
    uint64_t ram_budget_mb,
    FactorPolicy policy)
{
    error.clear();
    // Preserve dynamic state only if called internally? No, factorize_csr resets clean.
    const bool preserve_dynamic = dynamic_ready_;
    if (!preserve_dynamic) {
        release();
    } else {
        // Release only the PARDISO handle & OOC scratch while keeping dynamic operator buffers.
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
        if (factorized_ && n_ > 0) {
            ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);
            long long int maxfct = 1, mnum = 1, mt = static_cast<long long int>(mtype_);
            long long int phase = -1, nm = static_cast<long long int>(n_), nrhs = 1, msglvl = 0, err = 0;
            long long int iparm_mkl[64];
            for (int i = 0; i < 64; ++i) iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
            double ddum = 0.0;
            long long int idum = 0;
            pardiso_64(
                pt_, &maxfct, &mnum, &mt, &phase, &nm,
                values_.empty() ? static_cast<void *>(&ddum) : static_cast<void *>(values_.data()),
                ia_mkl_.empty() ? &idum : ia_mkl_.data(),
                ja_mkl_.empty() ? &idum : ja_mkl_.data(),
                &idum, &nrhs, iparm_mkl, &msglvl, &ddum, &ddum, &err);
        }
#endif
        std::memset(pt_, 0, sizeof(pt_));
        std::memset(iparm_, 0, sizeof(iparm_));
        factorized_ = false;
        cleanup_ooc_scratch();
    }

    if (n <= 0) {
        error = "CpuMklPardisoSolver::factorize_csr: n <= 0";
        return false;
    }
    if (ia.size() != static_cast<size_t>(n) + 1u) {
        error = "CpuMklPardisoSolver::factorize_csr: ia.size() != n + 1";
        return false;
    }
    const bool is_complex = (mtype == 6 || mtype == -4 || mtype == 13);
    const bool is_nonsym = (mtype == 11 || mtype == 13);
    const bool is_spd = (mtype == 2);
    const bool is_sym_indef = (mtype == -2 || mtype == 6 || mtype == -4);
    if (!is_spd && !is_sym_indef && !is_nonsym) {
        error = "CpuMklPardisoSolver::factorize_csr: unsupported mtype=" + std::to_string(mtype);
        return false;
    }
    if (ooc_mode != 0 && ooc_mode != 1 && ooc_mode != 2) {
        error = "CpuMklPardisoSolver::factorize_csr: invalid ooc_mode=" + std::to_string(ooc_mode);
        return false;
    }
    const bool fixed_linear = policy == FactorPolicy::FixedInCore;
    if (fixed_linear && (mtype != 13 || ooc_mode != 0 || !ram_budget_mb || ram_budget_mb > UINT64_MAX/1024u)) {
        error = "Fixed complex PARDISO requires an explicit in-core memory limit";
        return false;
    }
    const size_t expected_vals = ja.size() * (is_complex ? 2u : 1u);
    if (values.size() != expected_vals) {
        error = "CpuMklPardisoSolver::factorize_csr: values size mismatch";
        return false;
    }

#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    (void)ram_budget_mb;
    error = "CpuMklPardisoSolver: libfullmag_fem was built without Intel oneMKL support";
    return false;
#else
    if (ooc_mode == 1 || ooc_mode == 2) {
        if (!configure_ooc_scratch(ooc_mode, error)) {
            return false;
        }
    }

    n_ = n;
    mtype_ = mtype;
    ooc_mode_ = ooc_mode;
    is_complex_ = is_complex;
    storage_kind_ = is_nonsym
        ? MklCsrStorageKind::FullWithDiagonal
        : MklCsrStorageKind::UpperTriangleWithDiagonal;

    // Compute exact power-of-2 scale factor so max |values_scaled| lies in [1.0, 2.0).
    // Prevents Intel oneMKL PARDISO mtype=2 internal pivot-floor error=-4 on nanometer SI mass
    // matrices (M_ii ~ 1e-21 kg) with ZERO IEEE-754 mantissa rounding error!
    double max_abs_val = 0.0;
    for (double v : values) {
        max_abs_val = std::max(max_abs_val, std::abs(v));
    }
    matrix_scale_ = (max_abs_val > 0.0 && std::isfinite(max_abs_val))
        ? std::ldexp(1.0, std::ilogb(max_abs_val))
        : 1.0;
    const double inv_scale = 1.0 / matrix_scale_;

    // Persistent NUMA First-Touch CSR arrays (zero copies inside solve_csr!).
    numa_first_touch_copy(ia_mkl_, ia);
    numa_first_touch_copy(ja_mkl_, ja);
    numa_first_touch_copy(values_, values);
    if (matrix_scale_ != 1.0) {
        const int64_t nv = static_cast<int64_t>(values_.size());
#if defined(_OPENMP)
        #pragma omp parallel for schedule(static)
#endif
        for (int64_t k = 0; k < nv; ++k) {
            values_[static_cast<size_t>(k)] *= inv_scale;
        }
    }
    numa_first_touch_zero(rhs_scratch_, static_cast<size_t>(n_) * (is_complex_ ? 2u : 1u));

    std::memset(pt_, 0, sizeof(pt_));
    populate_iparm_for_mode(mtype_, ooc_mode_);
    if (fixed_linear) {
        iparm_[1] = 2; // Sequential METIS for repeatable local RAS ordering.
        iparm_[7] = 0;
    }

#if defined(_OPENMP)
    mkl_set_num_threads_local(omp_get_max_threads());
#endif

    const uint64_t effective_budget_mb = (ram_budget_mb > 0u) ? ram_budget_mb : parse_ram_budget_mb_env();

    long long int iparm_mkl[64];
    for (int i = 0; i < 64; ++i) {
        iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
    }
    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, mkl_err = 0, idum = 0;
    double ddum = 0.0;

    bool failed = false;
    {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);

        // Phase 11: Symbolic analysis & parallel OpenMP METIS nested dissection
        long long int phase = 11;
        pardiso_64(
            pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
            values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
            iparm_mkl, &msglvl, &ddum, &ddum, &mkl_err);
        if (mkl_err != 0) {
            error = "CpuMklPardisoSolver: pardiso_64 phase 11 (analysis) failed with error=" +
                    std::to_string(mkl_err) + " (mtype=" + std::to_string(mtype_) +
                    ", ooc=" + std::to_string(ooc_mode_) + ")";
            failed = true;
        }
    }

    if (failed) {
        factorized_ = true;
        release();
        return false;
    }

    peak_memory_kib_ = std::max<int64_t>(
        static_cast<int64_t>(iparm_mkl[14]),
        static_cast<int64_t>(iparm_mkl[15]) + static_cast<int64_t>(iparm_mkl[16]));

    if (fixed_linear && (peak_memory_kib_ <= 0 ||
            static_cast<uint64_t>(peak_memory_kib_) > effective_budget_mb * 1024ull)) {
        factorized_ = true;
        release();
        error = "PARDISO factor exceeds in-core memory budget. Disk storage disabled.";
        return false;
    }
    // Optional RAM-budget auto-escalation to Forced NVMe OOC (04 §5.1 table line 1068).
    if (ooc_mode_ == 0 && effective_budget_mb > 0u &&
        static_cast<uint64_t>(std::max<int64_t>(0, peak_memory_kib_)) > effective_budget_mb * 1024ull) {
        // Release In-Core symbolic handle and re-run in Forced NVMe OOC mode (iparm[59]=2, iparm[23]=0, iparm[24]=0).
        {
            long long int phase_rel = -1;
            pardiso_64(
                pt_, &maxfct, &mnum, &mtype_mkl, &phase_rel, &n_mkl,
                values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
                iparm_mkl, &msglvl, &ddum, &ddum, &mkl_err);
        }
        std::memset(pt_, 0, sizeof(pt_));
        ooc_mode_ = 2;
        if (!configure_ooc_scratch(ooc_mode_, error)) {
            release();
            return false;
        }
        populate_iparm_for_mode(mtype_, ooc_mode_);
        for (int i = 0; i < 64; ++i) {
            iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
        }
        {
            ScopedOocEnvGuard env_guard(true, ooc_cfg_path_, ooc_data_prefix_);
            long long int phase = 11;
            pardiso_64(
                pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
                values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
                iparm_mkl, &msglvl, &ddum, &ddum, &mkl_err);
            if (mkl_err != 0) {
                error = "CpuMklPardisoSolver: pardiso_64 OOC phase 11 failed with error=" +
                        std::to_string(mkl_err);
                failed = true;
            }
        }
        if (failed) {
            factorized_ = true;
            release();
            return false;
        }
        peak_memory_kib_ = std::max<int64_t>(
            static_cast<int64_t>(iparm_mkl[14]),
            static_cast<int64_t>(iparm_mkl[15]) + static_cast<int64_t>(iparm_mkl[16]));
    }

    // Clear CSR structural checker after phase=11 per 04:1066 (`iparm[26]=1 w phase=11, potem 0`).
    iparm_mkl[26] = 0;

    {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);
        // Phase 22: Numerical factorization
        long long int phase = 22;
        pardiso_64(
            pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
            values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
            iparm_mkl, &msglvl, &ddum, &ddum, &mkl_err);
        if (mkl_err != 0) {
            error = "CpuMklPardisoSolver: pardiso_64 phase 22 (factorize) failed with error=" +
                    std::to_string(mkl_err) + " (mtype=" + std::to_string(mtype_) +
                    ", ooc=" + std::to_string(ooc_mode_) + ")";
            failed = true;
        }
    }

    if (failed) {
        factorized_ = true;
        release();
        return false;
    }

    if (fixed_linear && iparm_mkl[13] != 0) {
        factorized_ = true;
        release();
        error = "PARDISO perturbed a pivot in a fixed local correction";
        return false;
    }
    for (int i = 0; i < 64; ++i) {
        iparm_[i] = static_cast<int64_t>(iparm_mkl[i]);
    }
    factorized_ = true;
    return true;
#endif
}

#if FULLMAG_HAS_MFEM_STACK
bool CpuMklPardisoSolver::factorize_sparse_matrix(
    const mfem::SparseMatrix &mat,
    int64_t mtype,
    int64_t ooc_mode,
    const std::vector<uint8_t> *ess_mask,
    double diag_scale,
    std::string &error,
    uint64_t ram_budget_mb)
{
    MklCsrMatrixData csr;
    const bool is_nonsym = (mtype == 11 || mtype == 13);
    if (is_nonsym) {
        if (!full_csr_with_diagonal(mat, csr, error)) {
            return false;
        }
    } else {
        if (!upper_triangle_csr_with_diagonal(mat, ess_mask, diag_scale, csr, error)) {
            return false;
        }
    }
    return factorize_csr(csr.n, mtype, ooc_mode, csr.ia, csr.ja, csr.values, error, ram_budget_mb);
}
#endif

bool CpuMklPardisoSolver::refactorize_numeric(
    const std::vector<double> &new_values,
    std::string &error)
{
    error.clear();
    if (!factorized_ || n_ <= 0) {
        error = "CpuMklPardisoSolver::refactorize_numeric: solver not factorized";
        return false;
    }
    if (new_values.size() != values_.size()) {
        error = "CpuMklPardisoSolver::refactorize_numeric: values size mismatch";
        return false;
    }
#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    error = "CpuMklPardisoSolver::refactorize_numeric: built without Intel oneMKL";
    return false;
#else
    double max_abs_val = 0.0;
    for (double v : new_values) {
        max_abs_val = std::max(max_abs_val, std::abs(v));
    }
    matrix_scale_ = (max_abs_val > 0.0 && std::isfinite(max_abs_val))
        ? std::ldexp(1.0, std::ilogb(max_abs_val))
        : 1.0;
    const double inv_scale = 1.0 / matrix_scale_;

    const int64_t nv = static_cast<int64_t>(new_values.size());
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static)
#endif
    for (int64_t k = 0; k < nv; ++k) {
        values_[static_cast<size_t>(k)] = new_values[static_cast<size_t>(k)] * inv_scale;
    }

    long long int iparm_mkl[64];
    for (int i = 0; i < 64; ++i) {
        iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
    }
    iparm_mkl[26] = 0;

    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int phase = 22; // Skip phase=11 symbolic analysis!
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, mkl_err = 0, idum = 0;
    double ddum = 0.0;

    {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);
        pardiso_64(
            pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
            values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
            iparm_mkl, &msglvl, &ddum, &ddum, &mkl_err);
    }
    if (mkl_err != 0) {
        error = "CpuMklPardisoSolver: pardiso_64 phase 22 (refactorize) failed with error=" +
                std::to_string(mkl_err);
        return false;
    }
    for (int i = 0; i < 64; ++i) {
        iparm_[i] = static_cast<int64_t>(iparm_mkl[i]);
    }
    return true;
#endif
}

bool CpuMklPardisoSolver::solve_csr(
    const double *rhs,
    double *sol,
    std::string &error)
{
    error.clear();
    if (!factorized_ || n_ <= 0) {
        error = "CpuMklPardisoSolver::solve_csr: solver not factorized";
        return false;
    }
    if (rhs == nullptr || sol == nullptr) {
        error = "CpuMklPardisoSolver::solve_csr: null rhs or sol";
        return false;
    }
#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    error = "CpuMklPardisoSolver::solve_csr: built without Intel oneMKL";
    return false;
#else
    const size_t vec_doubles = static_cast<size_t>(n_) * (is_complex_ ? 2u : 1u);
    // Persistent rhs_scratch_ already sized during factorize_csr -> ZERO heap allocations here!
    std::memcpy(rhs_scratch_.data(), rhs, vec_doubles * sizeof(double));
    std::memset(sol, 0, vec_doubles * sizeof(double));

    long long int iparm_mkl[64];
    for (int i = 0; i < 64; ++i) {
        iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
    }
    iparm_mkl[26] = 0;

    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int phase = 33;
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, mkl_err = 0, idum = 0;

    {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);
        pardiso_64(
            pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
            values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
            iparm_mkl, &msglvl, rhs_scratch_.data(), sol, &mkl_err);
    }
    if (mkl_err != 0) {
        error = "CpuMklPardisoSolver: pardiso_64 phase 33 (solve) failed with error=" +
                std::to_string(mkl_err);
        return false;
    }
    if (matrix_scale_ != 1.0) {
        const double inv_scale = 1.0 / matrix_scale_;
        for (size_t k = 0; k < vec_doubles; ++k) {
            sol[k] *= inv_scale;
        }
    }
    return true;
#endif
}

void CpuMklPardisoSolver::assemble_ktilde_values(
    double cM,
    double cD,
    double cK,
    bool use_krot)
{
    const int64_t nnz = static_cast<int64_t>(dyn_triple_.ja.size());
    const bool has_kr = use_krot && (dyn_triple_.krot_val.size() == dyn_triple_.ja.size());
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static)
#endif
    for (int64_t k = 0; k < nnz; ++k) {
        const size_t idx = static_cast<size_t>(k);
        double v = cM * dyn_triple_.m_val[idx] + cD * dyn_triple_.d_val[idx] + cK * dyn_triple_.k_val[idx];
        if (has_kr) {
            v += cK * dyn_triple_.krot_val[idx];
        }
        dyn_ktilde_val_[idx] = v;
    }
    last_assembled_cM_ = cM;
    last_assembled_cD_ = cD;
    last_assembled_cK_ = cK;
    last_assembled_use_krot_ = has_kr;
}

bool CpuMklPardisoSolver::initialize_dynamic_operators(
    const MklUnionUpperCsrTriple &triple,
    const CpuMklPardisoConfig &config,
    double cM_ref,
    double cD_ref,
    double cK_ref,
    double dt_ref,
    bool use_krot,
    std::string &error)
{
    error.clear();
    release();

    if (triple.n <= 0 || triple.ia.size() != static_cast<size_t>(triple.n) + 1u ||
        triple.m_val.size() != triple.ja.size() || triple.d_val.size() != triple.ja.size() ||
        triple.k_val.size() != triple.ja.size()) {
        error = "CpuMklPardisoSolver::initialize_dynamic_operators: invalid union CSR triple";
        return false;
    }
    if (!(dt_ref > 0.0) || !std::isfinite(dt_ref)) {
        error = "CpuMklPardisoSolver::initialize_dynamic_operators: dt_ref must be finite positive";
        return false;
    }

    dyn_config_ = config;
    dyn_triple_.n = triple.n;
    numa_first_touch_copy(dyn_triple_.ia, triple.ia);
    numa_first_touch_copy(dyn_triple_.ja, triple.ja);
    numa_first_touch_copy(dyn_triple_.m_val, triple.m_val);
    numa_first_touch_copy(dyn_triple_.d_val, triple.d_val);
    numa_first_touch_copy(dyn_triple_.k_val, triple.k_val);
    if (!triple.krot_val.empty()) {
        numa_first_touch_copy(dyn_triple_.krot_val, triple.krot_val);
    } else {
        dyn_triple_.krot_val.clear();
    }

    numa_first_touch_zero(dyn_ktilde_val_, triple.ja.size());
    assemble_ktilde_values(cM_ref, cD_ref, cK_ref, use_krot);

    // Pre-allocate ALL Frozen-Factor PCG work vectors ONCE with NUMA First-Touch.
    const size_t ns = static_cast<size_t>(triple.n);
    numa_first_touch_zero(pcg_r_, ns);
    numa_first_touch_zero(pcg_r_true_, ns);
    numa_first_touch_zero(pcg_z_, ns);
    numa_first_touch_zero(pcg_p_, ns);
    numa_first_touch_zero(pcg_q_, ns);
    numa_first_touch_zero(pcg_ax_, ns);

    // Set dynamic_ready_ before calling factorize_csr so factorize_csr preserves dynamic buffers.
    dynamic_ready_ = true;
    if (!factorize_csr(
            dyn_triple_.n,
            /*mtype=*/2,
            dyn_config_.ooc_mode,
            dyn_triple_.ia,
            dyn_triple_.ja,
            dyn_ktilde_val_,
            error,
            dyn_config_.ram_budget_mb)) {
        release();
        return false;
    }

    if (!spmv_.initialize(
            dyn_triple_.n,
            MklCsrStorageKind::UpperTriangleWithDiagonal,
            dyn_triple_.ia,
            dyn_triple_.ja,
            dyn_ktilde_val_,
            /*expected_calls=*/10000,
            error)) {
        release();
        return false;
    }

    dt_ref_ = dt_ref;
    cM_ref_ = cM_ref;
    cD_ref_ = cD_ref;
    cK_ref_ = cK_ref;
    dyn_krot_dirty_ = false;
    max_pcg_iters_observed_ = 0u;
    dt_refactor_count_ = 1u;
    max_rel_residual_observed_ = 0.0;
    return true;
}

bool CpuMklPardisoSolver::update_dynamic_krot_values(
    const std::vector<double> &new_krot_val,
    std::string &error)
{
    error.clear();
    if (!dynamic_ready_ || new_krot_val.size() != dyn_triple_.ja.size()) {
        error = "CpuMklPardisoSolver::update_dynamic_krot_values: size mismatch or not initialized";
        return false;
    }
    numa_first_touch_copy(dyn_triple_.krot_val, new_krot_val);
    dyn_krot_dirty_ = true;
    return true;
}

bool CpuMklPardisoSolver::apply_current_spmv(
    const double *x,
    double *y,
    std::string &error) const
{
    return spmv_.apply(x, y, 1.0, 0.0, error);
}

bool CpuMklPardisoSolver::solve_dynamic_frozen_pcg(
    const double *rhs,
    double *sol,
    bool has_initial_guess,
    double dt_s,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    bool force_pcg,
    bool record_history,
    CpuMklFrozenPcgResult &out_result,
    std::string &error)
{
    error.clear();
    out_result = {};
    if (!dynamic_ready_ || !factorized_ || n_ <= 0) {
        error = "CpuMklPardisoSolver::solve_dynamic_frozen_pcg: dynamic operators not initialized";
        return false;
    }
    if (rhs == nullptr || sol == nullptr) {
        error = "CpuMklPardisoSolver::solve_dynamic_frozen_pcg: null rhs or sol";
        return false;
    }

    const int64_t n = n_;
    const bool has_kr = use_krot && (dyn_triple_.krot_val.size() == dyn_triple_.ja.size());
    auto coeff_differs = [](double a, double b, double rel_tol) -> bool {
        const double scale = std::max(std::abs(a), std::abs(b));
        if (scale == 0.0) {
            return false;
        }
        return std::abs(a - b) > rel_tol * scale;
    };
    const bool coeffs_changed =
        dyn_krot_dirty_ ||
        coeff_differs(cM, last_assembled_cM_, 1e-14) ||
        coeff_differs(cD, last_assembled_cD_, 1e-14) ||
        coeff_differs(cK, last_assembled_cK_, 1e-14) ||
        (has_kr != last_assembled_use_krot_);

    if (coeffs_changed) {
        assemble_ktilde_values(cM, cD, cK, has_kr);
        if (!spmv_.update_values(dyn_ktilde_val_, error)) {
            return false;
        }
    }

    const double b_norm = std::sqrt(omp_dot(rhs, rhs, n));
    if (b_norm == 0.0) {
        std::memset(sol, 0, static_cast<size_t>(n) * sizeof(double));
        out_result.converged = true;
        return true;
    }

    const double tol_abs = dyn_config_.rel_tol * b_norm + dyn_config_.abs_tol;
    const double dt_ratio = (dt_ref_ > 0.0) ? (dt_s / dt_ref_) : 1.0;
    const bool exact_ref_match =
        !dyn_krot_dirty_ &&
        !force_pcg &&
        std::abs(dt_ratio - 1.0) <= 1e-12 &&
        !coeff_differs(cM, cM_ref_, 1e-13) &&
        !coeff_differs(cD, cD_ref_, 1e-13) &&
        !coeff_differs(cK, cK_ref_, 1e-13);

    auto verify_direct_residual = [&](double &out_abs_r, double &out_rel_r) -> bool {
        if (!spmv_.apply(sol, pcg_ax_.data(), 1.0, 0.0, error)) {
            return false;
        }
        double r2 = 0.0;
#if defined(_OPENMP)
        #pragma omp parallel for schedule(static) reduction(+:r2)
#endif
        for (int64_t i = 0; i < n; ++i) {
            const double ri = rhs[i] - pcg_ax_[static_cast<size_t>(i)];
            pcg_r_true_[static_cast<size_t>(i)] = ri;
            r2 += ri * ri;
        }
        out_abs_r = std::sqrt(r2);
        out_rel_r = out_abs_r / b_norm;
        return true;
    };

    auto perform_refactor_and_direct_solve = [&]() -> bool {
        if (!refactorize_numeric(dyn_ktilde_val_, error)) {
            return false;
        }
        dt_ref_ = dt_s;
        cM_ref_ = cM;
        cD_ref_ = cD;
        cK_ref_ = cK;
        dyn_krot_dirty_ = false;
        dt_refactor_count_ += 1u;
        out_result.triggered_refactor = true;

        if (!solve_csr(rhs, sol, error)) {
            return false;
        }
        double abs_r = 0.0, rel_r = 0.0;
        if (!verify_direct_residual(abs_r, rel_r)) {
            return false;
        }
        // Optional 1-step iterative refinement if direct residual > tol_abs (e.g. high condition number)
        if (abs_r > tol_abs) {
            if (!solve_csr(pcg_r_true_.data(), pcg_z_.data(), error)) {
                return false;
            }
#if defined(_OPENMP)
            #pragma omp parallel for schedule(static)
#endif
            for (int64_t i = 0; i < n; ++i) {
                sol[i] += pcg_z_[static_cast<size_t>(i)];
            }
            if (!verify_direct_residual(abs_r, rel_r)) {
                return false;
            }
        }
        out_result.true_abs_residual = abs_r;
        out_result.true_rel_residual = rel_r;
        out_result.converged = std::isfinite(rel_r) && (abs_r <= tol_abs || rel_r <= std::max(dyn_config_.rel_tol * 10.0, 1e-10));
        max_rel_residual_observed_ = std::max(max_rel_residual_observed_, rel_r);
        if (!out_result.converged) {
            error = "CpuMklPardisoSolver direct solve after refactor failed residual certification: rel_res=" +
                    std::to_string(rel_r);
            return false;
        }
        return true;
    };

    // Fast path 1: Exact match with reference factorization -> direct phase=33 (0 PCG iters, 0 refactors!)
    if (exact_ref_match) {
        if (!solve_csr(rhs, sol, error)) {
            return false;
        }
        double abs_r = 0.0, rel_r = 0.0;
        if (!verify_direct_residual(abs_r, rel_r)) {
            return false;
        }
        if (abs_r > tol_abs) {
            if (!solve_csr(pcg_r_true_.data(), pcg_z_.data(), error)) {
                return false;
            }
#if defined(_OPENMP)
            #pragma omp parallel for schedule(static)
#endif
            for (int64_t i = 0; i < n; ++i) {
                sol[i] += pcg_z_[static_cast<size_t>(i)];
            }
            if (!verify_direct_residual(abs_r, rel_r)) {
                return false;
            }
        }
        out_result.true_abs_residual = abs_r;
        out_result.true_rel_residual = rel_r;
        out_result.converged = std::isfinite(rel_r) && (abs_r <= tol_abs || rel_r <= std::max(dyn_config_.rel_tol * 10.0, 1e-10));
        max_rel_residual_observed_ = std::max(max_rel_residual_observed_, rel_r);
        if (!out_result.converged) {
            error = "CpuMklPardisoSolver direct solve failed residual certification: rel_res=" +
                    std::to_string(rel_r);
            return false;
        }
        return true;
    }

    // Fast path 2: dt ratio outside configured Frozen-Factor PCG window (or K_rot updated) -> phase=22 refactor!
    const bool outside_window =
        !force_pcg &&
        (dyn_krot_dirty_ ||
         dt_ratio < dyn_config_.dt_refactor_min_ratio ||
         dt_ratio > dyn_config_.dt_refactor_max_ratio);
    if (outside_window) {
        return perform_refactor_and_direct_solve();
    }

    // Frozen-Factor PCG with frozen PARDISO factor (phase=33) + Inspector-Executor mkl_sparse_d_mv!
    // ONLY acceptance criterion: explicitly recomputed Euclidean residual
    //   ||b - K_tilde * x_k||_2 <= rel_tol * ||b||_2 + abs_tol
    out_result.used_frozen_pcg = true;
    if (!has_initial_guess) {
        std::memset(sol, 0, static_cast<size_t>(n) * sizeof(double));
        std::memcpy(pcg_r_.data(), rhs, static_cast<size_t>(n) * sizeof(double));
    } else {
        if (!spmv_.apply(sol, pcg_ax_.data(), 1.0, 0.0, error)) {
            return false;
        }
#if defined(_OPENMP)
        #pragma omp parallel for schedule(static)
#endif
        for (int64_t i = 0; i < n; ++i) {
            pcg_r_[static_cast<size_t>(i)] = rhs[i] - pcg_ax_[static_cast<size_t>(i)];
        }
    }

    const double r0_abs = std::sqrt(omp_dot(pcg_r_.data(), pcg_r_.data(), n));
    if (record_history) {
        out_result.iter_rel_residual_history.push_back(r0_abs / b_norm);
    }
    if (r0_abs <= tol_abs) {
        out_result.converged = true;
        out_result.pcg_iters = 0u;
        out_result.true_abs_residual = r0_abs;
        out_result.true_rel_residual = r0_abs / b_norm;
        max_rel_residual_observed_ = std::max(max_rel_residual_observed_, out_result.true_rel_residual);
        return true;
    }

    if (!solve_csr(pcg_r_.data(), pcg_z_.data(), error)) {
        return false;
    }
    std::memcpy(pcg_p_.data(), pcg_z_.data(), static_cast<size_t>(n) * sizeof(double));
    double rz = omp_dot(pcg_r_.data(), pcg_z_.data(), n);

    const uint32_t max_iters = std::max<uint32_t>(1u, dyn_config_.max_frozen_pcg_iters);
    bool pcg_converged = false;
    uint32_t iters_done = 0u;
    double last_true_abs = r0_abs;
    double last_true_rel = r0_abs / b_norm;

    for (uint32_t it = 1u; it <= max_iters; ++it) {
        if (!spmv_.apply(pcg_p_.data(), pcg_q_.data(), 1.0, 0.0, error)) {
            return false;
        }
        const double pAp = omp_dot(pcg_p_.data(), pcg_q_.data(), n);
        if (!std::isfinite(pAp) || !(pAp > 0.0)) {
            break; // Trigger auto-refactorization below
        }
        const double alpha = rz / pAp;
#if defined(_OPENMP)
        #pragma omp parallel for schedule(static)
#endif
        for (int64_t i = 0; i < n; ++i) {
            const size_t idx = static_cast<size_t>(i);
            sol[i] += alpha * pcg_p_[idx];
            pcg_r_[idx] -= alpha * pcg_q_[idx];
        }

        // Explicitly recompute true Euclidean residual ||b - K_tilde * x_k||_2!
        if (!spmv_.apply(sol, pcg_ax_.data(), 1.0, 0.0, error)) {
            return false;
        }
        double true_r2 = 0.0;
#if defined(_OPENMP)
        #pragma omp parallel for schedule(static) reduction(+:true_r2)
#endif
        for (int64_t i = 0; i < n; ++i) {
            const double ri = rhs[i] - pcg_ax_[static_cast<size_t>(i)];
            pcg_r_true_[static_cast<size_t>(i)] = ri;
            true_r2 += ri * ri;
        }
        last_true_abs = std::sqrt(true_r2);
        last_true_rel = last_true_abs / b_norm;
        iters_done = it;
        if (record_history) {
            out_result.iter_rel_residual_history.push_back(last_true_rel);
        }
        if (std::isfinite(last_true_abs) && last_true_abs <= tol_abs) {
            pcg_converged = true;
            break;
        }

        if (it == max_iters) {
            break;
        }

        if (!solve_csr(pcg_r_.data(), pcg_z_.data(), error)) {
            return false;
        }
        const double rz_new = omp_dot(pcg_r_.data(), pcg_z_.data(), n);
        if (!std::isfinite(rz_new) || !(rz_new > 0.0)) {
            break;
        }
        const double beta = rz_new / rz;
#if defined(_OPENMP)
        #pragma omp parallel for schedule(static)
#endif
        for (int64_t i = 0; i < n; ++i) {
            const size_t idx = static_cast<size_t>(i);
            pcg_p_[idx] = pcg_z_[idx] + beta * pcg_p_[idx];
        }
        rz = rz_new;
    }

    out_result.pcg_iters = iters_done;
    max_pcg_iters_observed_ = std::max(max_pcg_iters_observed_, iters_done);

    if (pcg_converged) {
        out_result.converged = true;
        out_result.true_abs_residual = last_true_abs;
        out_result.true_rel_residual = last_true_rel;
        max_rel_residual_observed_ = std::max(max_rel_residual_observed_, last_true_rel);
        return true;
    }

    // Budget exhausted without meeting explicit Euclidean residual criterion ->
    // automatically refactorize via phase = 22 (skipping phase = 11!) and solve directly!
    return perform_refactor_and_direct_solve();
}

} // namespace fullmag::fem
