/*
 * mkl_pardiso_elastic_solver.cpp — Intel oneMKL PARDISO Sparse Direct Solver
 * (`Fullmag::MklGnuThread`, strictly GNU `libgomp.so`, ZERO `libiomp5.so`)
 * with exact `iparm[64]` contracts (`03` §5.2):
 *
 *   - SPD `mtype = 2` In-Core (`iparm[59] = 0`):
 *       `upper_triangle_csr_with_diagonal`, `iparm[23] = 1`, `iparm[24] = 2`,
 *       `iparm[10] = 0`, `iparm[12] = 0`, `iparm[1] = 3`, `iparm[34] = 1` (0-based CSR).
 *   - Symmetric indefinite `mtype in {-2, 6, -4}`:
 *       `upper_triangle_csr_with_diagonal`, `iparm[23] = 0`, `iparm[24] = 0`,
 *       `iparm[10] = 1`, `iparm[12] = 1`.
 *   - Non-symmetric `mtype in {11, 13}` (incl. complex general `mtype = 13`) In-Core:
 *       `full_csr_with_diagonal`, `iparm[23] = 10`, `iparm[24] = 0`,
 *       `iparm[10] = 1`, `iparm[12] = 1`.
 *   - NVMe Out-Of-Core `iparm[59] in {1, 2}`:
 *       MUST zero `iparm[23] = 0` AND `iparm[24] = 0` + isolated temp scratch dir
 *       (never polluting the repository!).
 */

#include "elastodynamics_cpu.hpp"

#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
#include <mkl_pardiso.h>
#include <mkl_service.h>
#endif

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
#include <omp.h>
#endif

#include <algorithm>
#include <atomic>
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
#include <string>
#include <vector>

#if defined(__linux__)
#include <unistd.h>
#endif

namespace fullmag {
namespace fdm {
namespace cpu {

/* ============================================================================
 * Live `/proc/self/maps` OpenMP Runtime Hygiene Inspector
 * Proves GNU `libgomp.so` is loaded and Intel `libiomp5.so` is ABSENT!
 * ============================================================================ */

OmpRuntimeMapsReport inspect_proc_self_maps_omp_hygiene() {
    OmpRuntimeMapsReport rep{};
#if defined(__linux__)
    std::ifstream in("/proc/self/maps");
    std::string line;
    while (std::getline(in, line)) {
        if (line.find("libgomp.so") != std::string::npos) {
            rep.has_libgomp = true;
            if (rep.libgomp_path.empty()) {
                const auto pos = line.find('/');
                if (pos != std::string::npos) rep.libgomp_path = line.substr(pos);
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

namespace {

std::atomic<uint64_t> g_ooc_dir_seq{0u};

/* Sparse symmetric host matrix builder matching elastic_cudss_solver.cu 1-to-1 */
struct SymSparseBuilder {
    uint32_t n = 0;
    std::vector<std::map<uint32_t, double>> rows;

    explicit SymSparseBuilder(uint32_t n_) : n(n_), rows(n_) {}

    inline void add(uint32_t r, uint32_t c, double v) {
        if (v == 0.0) return;
        rows[r][c] += v;
    }

    void add_rank1(double coeff, const int32_t *dofs, const double *w, int count) {
        for (int a = 0; a < count; ++a) {
            if (dofs[a] < 0) continue;
            for (int b = 0; b < count; ++b) {
                if (dofs[b] < 0) continue;
                add(static_cast<uint32_t>(dofs[a]), static_cast<uint32_t>(dofs[b]), coeff * w[a] * w[b]);
            }
        }
    }

    void add_bilinear(
        double coeff,
        const int32_t *dofs_a, const double *wa, int ca,
        const int32_t *dofs_b, const double *wb, int cb)
    {
        for (int a = 0; a < ca; ++a) {
            if (dofs_a[a] < 0) continue;
            for (int b = 0; b < cb; ++b) {
                if (dofs_b[b] < 0) continue;
                add(static_cast<uint32_t>(dofs_a[a]), static_cast<uint32_t>(dofs_b[b]), coeff * wa[a] * wb[b]);
            }
        }
    }
};

SymSparseBuilder assemble_base_stiffness_cpu(const CpuHpcWorkspace &ws) {
    SymSparseBuilder mat(ws.n_dof);
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;

    auto fx_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix].dof_idx;
    };
    auto fy_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix].dof_idx;
    };
    auto fz_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dof_idx;
    };
    auto face_dof = [&](uint8_t axis, int32_t f) -> int32_t {
        if (f < 0) return -1;
        if (axis == 0u) return ws.faces_x[f].dof_idx;
        if (axis == 1u) return ws.faces_y[f].dof_idx;
        return ws.faces_z[f].dof_idx;
    };

    /* 1. Cell normal stiffness contributions: V_c * sum_{a,b} C_{ab} B_a^T B_b */
    for (uint32_t iz = 0; iz < nz; ++iz) {
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
        for (uint32_t iy = 0; iy < ny; ++iy) {
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) continue;
                const auto &m = ws.materials[mid];
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);

                int32_t d[3][2] = {
                    {fx_dof(ix, iy, iz), fx_dof(ixp, iy, iz)},
                    {fy_dof(ix, iy, iz), fy_dof(ix, iyp, iz)},
                    {ws.plane_stress_2d ? -1 : fz_dof(ix, iy, iz),
                     ws.plane_stress_2d ? -1 : fz_dof(ix, iy, izp)},
                };
                double w[3][2] = {
                    {-ws.inv_dx, +ws.inv_dx},
                    {-ws.inv_dy, +ws.inv_dy},
                    {-ws.inv_dz, +ws.inv_dz},
                };
                const int n_ax = ws.plane_stress_2d ? 2 : 3;
                for (int a = 0; a < n_ax; ++a) {
                    for (int b = 0; b < n_ax; ++b) {
                        const double cab = ws.plane_stress_2d ? m.ps2d_c_in_eff[a][b] : m.c_voigt[a][b];
                        if (cab != 0.0) {
                            mat.add_bilinear(ws.vc * cab, d[a], w[a], 2, d[b], w[b], 2);
                        }
                    }
                }
            }
        }
    }

    /* 2. Edge shear stiffness contributions: c_eff * V_e * (g1 + g2)^T (g1 + g2) */
    for (int fam = 0; fam < 3; ++fam) {
        if (ws.plane_stress_2d && fam != kEdgeXy) continue;
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        const double inv_dq = (q == 0u) ? ws.inv_dx : ((q == 1u) ? ws.inv_dy : ws.inv_dz);
        const double inv_dp = (p == 0u) ? ws.inv_dx : ((p == 1u) ? ws.inv_dy : ws.inv_dz);
        for (const auto &e : ws.edges[fam]) {
            if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeGhostP ||
                e.kind == kEdgeCornerBothFree || e.c_eff <= 0.0 || e.volume <= 0.0) {
                continue;
            }
            int32_t edofs[4] = {-1, -1, -1, -1};
            double ew[4] = {0.0, 0.0, 0.0, 0.0};
            int cnt = 0;

            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_m); ew[cnt++] = -inv_dq;
                    edofs[cnt] = face_dof(p, e.f_p_p); ew[cnt++] = +inv_dq;
                } else if (e.f_p_m >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_m); ew[cnt++] = -2.0 * inv_dq;
                } else if (e.f_p_p >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_p); ew[cnt++] = +2.0 * inv_dq;
                }
            } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_p_m >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_m); ew[cnt++] = -2.0 * inv_dq;
                } else if (e.f_p_p >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_p); ew[cnt++] = +2.0 * inv_dq;
                }
            }

            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ) {
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_m); ew[cnt++] = -inv_dp;
                    edofs[cnt] = face_dof(q, e.f_q_p); ew[cnt++] = +inv_dp;
                } else if (e.f_q_m >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_m); ew[cnt++] = -2.0 * inv_dp;
                } else if (e.f_q_p >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_p); ew[cnt++] = +2.0 * inv_dp;
                }
            } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_q_m >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_m); ew[cnt++] = -2.0 * inv_dp;
                } else if (e.f_q_p >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_p); ew[cnt++] = +2.0 * inv_dp;
                }
            }

            if (cnt > 0) mat.add_rank1(e.c_eff * e.volume, edofs, ew, cnt);
        }
    }
    return mat;
}

} // namespace

namespace {

std::mutex g_ooc_env_mutex;

struct ScopedOocEnvGuard {
    bool active = false;
    std::unique_lock<std::mutex> lock;
    bool had_cfg = false, had_path = false, had_keep = false;
    std::string prev_cfg, prev_path, prev_keep;

    ScopedOocEnvGuard(bool enable, const std::string &cfg_path, const std::string &data_prefix)
        : active(enable && !cfg_path.empty())
    {
        if (!active) return;
        lock = std::unique_lock<std::mutex>(g_ooc_env_mutex);
#if defined(__linux__)
        if (const char *v = std::getenv("MKL_PARDISO_OOC_CFG_FILE")) { had_cfg = true; prev_cfg = v; }
        if (const char *v = std::getenv("MKL_PARDISO_OOC_PATH")) { had_path = true; prev_path = v; }
        if (const char *v = std::getenv("MKL_PARDISO_OOC_KEEP_FILE")) { had_keep = true; prev_keep = v; }
        ::setenv("MKL_PARDISO_OOC_CFG_FILE", cfg_path.c_str(), 1);
        ::setenv("MKL_PARDISO_OOC_PATH", data_prefix.c_str(), 1);
        ::setenv("MKL_PARDISO_OOC_KEEP_FILE", "0", 1);
#else
        (void)data_prefix;
#endif
    }

    ~ScopedOocEnvGuard() {
        if (!active) return;
#if defined(__linux__)
        if (had_cfg) ::setenv("MKL_PARDISO_OOC_CFG_FILE", prev_cfg.c_str(), 1);
        else ::unsetenv("MKL_PARDISO_OOC_CFG_FILE");
        if (had_path) ::setenv("MKL_PARDISO_OOC_PATH", prev_path.c_str(), 1);
        else ::unsetenv("MKL_PARDISO_OOC_PATH");
        if (had_keep) ::setenv("MKL_PARDISO_OOC_KEEP_FILE", prev_keep.c_str(), 1);
        else ::unsetenv("MKL_PARDISO_OOC_KEEP_FILE");
#endif
    }

    ScopedOocEnvGuard(const ScopedOocEnvGuard &) = delete;
    ScopedOocEnvGuard &operator=(const ScopedOocEnvGuard &) = delete;
};

/* Exact symmetric Jacobi eigensolver for small N x N Rayleigh matrix G_{ab} = b_a^T (K_FDM + K_rot) b_b */
void symmetric_jacobi_eigen(
    std::vector<std::vector<double>> &a,
    std::vector<double> &eigs,
    std::vector<std::vector<double>> &vecs)
{
    const size_t n = a.size();
    eigs.assign(n, 0.0);
    vecs.assign(n, std::vector<double>(n, 0.0));
    for (size_t i = 0; i < n; ++i) vecs[i][i] = 1.0;
    for (int sweep = 0; sweep < 64; ++sweep) {
        double max_off = 0.0;
        for (size_t p = 0; p < n; ++p) {
            for (size_t q = p + 1u; q < n; ++q) {
                const double apq = a[p][q];
                max_off = std::max(max_off, std::fabs(apq));
                if (std::fabs(apq) <= 1.0e-18) continue;
                const double tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                const double t = (tau >= 0.0)
                    ? (1.0 / (tau + std::sqrt(1.0 + tau * tau)))
                    : (-1.0 / (-tau + std::sqrt(1.0 + tau * tau)));
                const double c = 1.0 / std::sqrt(1.0 + t * t);
                const double s = t * c;
                a[p][p] -= t * apq;
                a[q][q] += t * apq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for (size_t r = 0; r < n; ++r) {
                    if (r != p && r != q) {
                        const double arp = a[r][p], arq = a[r][q];
                        a[r][p] = c * arp - s * arq;
                        a[p][r] = a[r][p];
                        a[r][q] = s * arp + c * arq;
                        a[q][r] = a[r][q];
                    }
                }
                for (size_t r = 0; r < n; ++r) {
                    const double vrp = vecs[r][p], vrq = vecs[r][q];
                    vecs[r][p] = c * vrp - s * vrq;
                    vecs[r][q] = s * vrp + c * vrq;
                }
            }
        }
        if (max_off <= 1.0e-16) break;
    }
    for (size_t i = 0; i < n; ++i) eigs[i] = a[i][i];
}

void project_out_basis(
    const std::vector<std::vector<double>> &basis,
    std::vector<double> &vec)
{
    const uint64_t n = static_cast<uint64_t>(vec.size());
    for (const auto &q : basis) {
        if (q.size() != vec.size()) continue;
        const double d = deterministic_tree_dot_f64(q.data(), vec.data(), n);
        if (d == 0.0) continue;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t i = 0; i < n; ++i) vec[i] -= d * q[i];
    }
}

} // namespace

MklPardisoElasticSolver::MklPardisoElasticSolver() {
    std::memset(pt_, 0, sizeof(pt_));
    std::memset(iparm_, 0, sizeof(iparm_));
}

MklPardisoElasticSolver::~MklPardisoElasticSolver() {
    release();
}

bool MklPardisoElasticSolver::configure_ooc_scratch(int64_t ooc_mode, std::string &err_out) {
    cleanup_ooc_scratch();
    const uint64_t seq = ++g_ooc_dir_seq;
    long pid_val = 0;
#if defined(__linux__)
    pid_val = static_cast<long>(::getpid());
#endif
    std::ostringstream dir_ss;
    dir_ss << "/tmp/fullmag-mkl-ooc-" << pid_val << "-" << seq;
    ooc_temp_dir_ = dir_ss.str();
    std::error_code ec;
    std::filesystem::create_directories(ooc_temp_dir_, ec);
    if (ec) {
        err_out = "mkl_pardiso_ooc: failed to create scratch dir " + ooc_temp_dir_ + ": " + ec.message();
        ooc_temp_dir_.clear();
        return false;
    }

    ooc_data_prefix_ = ooc_temp_dir_ + "/pardiso_ooc_data";
    ooc_cfg_path_ = ooc_temp_dir_ + "/pardiso_ooc.cfg";
    {
        std::ofstream cfg(ooc_cfg_path_, std::ios::out | std::ios::trunc);
        if (!cfg.is_open()) {
            err_out = "mkl_pardiso_ooc: failed to write config " + ooc_cfg_path_;
            cleanup_ooc_scratch();
            return false;
        }
        cfg << "MKL_PARDISO_OOC_PATH = " << ooc_data_prefix_ << "\n";
        /* Only cap in-core RAM to 16 MB when iparm[59] == 2 (forced NVMe OOC);
         * leave Auto OOC (iparm[59] == 1) free to use MKL's default RAM threshold! */
        if (ooc_mode == 2) {
            cfg << "MKL_PARDISO_OOC_MAX_CORE_SIZE = 16\n";
        }
        cfg << "MKL_PARDISO_OOC_MAX_SWAP_SIZE = 0\n";
        cfg << "MKL_PARDISO_OOC_KEEP_FILE = 0\n";
    }
    return true;
}

void MklPardisoElasticSolver::cleanup_ooc_scratch() {
    std::lock_guard<std::mutex> lock(g_ooc_env_mutex);
    if (!ooc_temp_dir_.empty()) {
        std::error_code ec;
        std::filesystem::remove_all(ooc_temp_dir_, ec);
        ooc_temp_dir_.clear();
        ooc_cfg_path_.clear();
        ooc_data_prefix_.clear();
    }
}

void MklPardisoElasticSolver::release() {
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    if ((analyzed_ || factorized_) && n_ > 0) {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);
        long long int maxfct = 1, mnum = 1, mtype = static_cast<long long int>(mtype_);
        long long int phase = -1, n = static_cast<long long int>(n_), nrhs = 1, msglvl = 0, error = 0;
        long long int iparm_mkl[64];
        for (int i = 0; i < 64; ++i) iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
        double ddum = 0.0;
        long long int idum = 0;
        pardiso_64(pt_, &maxfct, &mnum, &mtype, &phase, &n,
                   values_.empty() ? static_cast<void *>(&ddum) : static_cast<void *>(values_.data()),
                   ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs, iparm_mkl, &msglvl,
                   &ddum, &ddum, &error);
    }
#endif
    std::memset(pt_, 0, sizeof(pt_));
    std::memset(iparm_, 0, sizeof(iparm_));
    analyzed_ = false;
    factorized_ = false;
    phase11_count_ = 0u;
    phase22_count_ = 0u;
    ooc_mode_ = 0;
    n_ = 0;
    ia_.clear();
    ja_.clear();
    ia_mkl_.clear();
    ja_mkl_.clear();
    values_.clear();
    rhs_scratch_.clear();
    pinned_flags_.clear();
    work_rhs_.clear();
    work_sol_.clear();
    cleanup_ooc_scratch();
}

bool MklPardisoElasticSolver::analyze_csr(
    int64_t n,
    int64_t mtype,
    int64_t ooc_mode,
    const std::vector<int64_t> &ia,
    const std::vector<int64_t> &ja,
    const std::vector<double> &values,
    std::string &err_out)
{
    release();
    if (n <= 0) {
        err_out = "MklPardisoElasticSolver::analyze_csr: n <= 0";
        return false;
    }
    if (ia.size() != static_cast<size_t>(n) + 1u) {
        err_out = "MklPardisoElasticSolver::analyze_csr: ia.size() != n + 1";
        return false;
    }
    const bool is_complex = (mtype == 6 || mtype == -4 || mtype == 13);
    const bool is_nonsym = (mtype == 11 || mtype == 13);
    const bool is_spd = (mtype == 2);
    const bool is_sym_indef = (mtype == -2 || mtype == 6 || mtype == -4);
    if (!is_spd && !is_sym_indef && !is_nonsym) {
        err_out = "MklPardisoElasticSolver::analyze_csr: unsupported mtype=" + std::to_string(mtype);
        return false;
    }
    if (ooc_mode != 0 && ooc_mode != 1 && ooc_mode != 2) {
        err_out = "MklPardisoElasticSolver::analyze_csr: invalid ooc_mode=" + std::to_string(ooc_mode);
        return false;
    }

    const size_t expected_vals = ja.size() * (is_complex ? 2u : 1u);
    if (values.size() != expected_vals) {
        err_out = "MklPardisoElasticSolver::analyze_csr: values size mismatch";
        return false;
    }

#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    err_out = "MklPardisoElasticSolver: libfullmag_fdm was built without Intel oneMKL support";
    return false;
#else
    /* Configure OOC scratch directory strictly under /tmp before calling pardiso_64! */
    if (ooc_mode == 1 || ooc_mode == 2) {
        if (!configure_ooc_scratch(ooc_mode, err_out)) return false;
    }

    n_ = n;
    mtype_ = mtype;
    ooc_mode_ = ooc_mode;
    is_complex_ = is_complex;
    storage_kind_ = is_nonsym
        ? CsrStorageKind::FullWithDiagonal
        : CsrStorageKind::UpperTriangleWithDiagonal;
    ia_ = ia;
    ja_ = ja;
    ia_mkl_.assign(ia_.begin(), ia_.end());
    ja_mkl_.assign(ja_.begin(), ja_.end());
    values_ = values;
    rhs_scratch_.assign(static_cast<size_t>(n_) * (is_complex_ ? 2u : 1u), 0.0);

    std::memset(pt_, 0, sizeof(pt_));
    std::memset(iparm_, 0, sizeof(iparm_));

    /* Exact Intel oneMKL PARDISO `iparm[64]` contract (`03` §5.2): */
    iparm_[0] = 1;   /* Non-default iparm values */
    iparm_[1] = 3;   /* Parallel OpenMP METIS nested dissection fill-reducing ordering */
    iparm_[7] = 2;   /* Max 2 iterative refinement steps */
    iparm_[17] = -1; /* Report nnz in factors */
    iparm_[18] = 0;  /* Disable Mflops report */
    iparm_[26] = 1;  /* Enable MKL CSR structure checker */
    iparm_[34] = 1;  /* 0-based C CSR indexing! */
    iparm_[59] = ooc_mode; /* 0 = In-Core, 1 = Auto OOC, 2 = Forced NVMe OOC */

    if (is_spd) {
        iparm_[9]  = 8;
        iparm_[10] = 0;
        iparm_[12] = 0;
        iparm_[20] = 0;
        iparm_[23] = 1; /* 2-level parallel SPD factorization */
        iparm_[24] = 2; /* Parallel forward/backward solve */
    } else if (is_sym_indef) {
        iparm_[9]  = 8;
        iparm_[10] = 1;
        iparm_[12] = 1;
        iparm_[20] = 1; /* 1x1 + 2x2 Bunch-Kaufman pivoting */
        iparm_[23] = 0;
        iparm_[24] = 0;
    } else { /* Non-symmetric mtype in {11, 13} */
        iparm_[9]  = 13;
        iparm_[10] = 1;
        iparm_[12] = 1;
        iparm_[20] = 0;
        iparm_[23] = 10; /* 2-level parallel non-symmetric factorization */
        iparm_[24] = 0;
    }

    /* MANDATORY OOC RULE (`03` §5.2): when iparm[59] in {1, 2}, MUST zero iparm[23] and iparm[24]! */
    if (ooc_mode == 1 || ooc_mode == 2) {
        iparm_[23] = 0;
        iparm_[24] = 0;
    }

    /* Explicitly bind MKL GNU OpenMP thread count to current OMP max threads */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    mkl_set_num_threads_local(omp_get_max_threads());
#endif

    long long int iparm_mkl[64];
    for (int i = 0; i < 64; ++i) iparm_mkl[i] = static_cast<long long int>(iparm_[i]);

    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, error = 0, idum = 0;
    double ddum = 0.0;

    {
        ScopedOocEnvGuard env_guard(ooc_mode == 1 || ooc_mode == 2, ooc_cfg_path_, ooc_data_prefix_);

        /* Phase 11: Symbolic analysis & METIS reordering (run ONCE per fixed sparsity pattern) */
        long long int phase = 11;
        pardiso_64(pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
                   values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
                   iparm_mkl, &msglvl, &ddum, &ddum, &error);
        if (error != 0) {
            err_out = "MklPardisoElasticSolver: pardiso_64 phase 11 (analysis) failed with error=" +
                      std::to_string(error) + " (mtype=" + std::to_string(mtype_) +
                      ", ooc=" + std::to_string(ooc_mode_) + ")";
            analyzed_ = true;
            goto fail_cleanup;
        }
    }

    for (int i = 0; i < 64; ++i) iparm_[i] = static_cast<int64_t>(iparm_mkl[i]);
    analyzed_ = true;
    factorized_ = false;
    phase11_count_ = 1u;
    phase22_count_ = 0u;
    return true;

fail_cleanup:
    release();
    return false;
#endif
}

bool MklPardisoElasticSolver::refactorize_values_csr(
    const std::vector<double> &values,
    std::string &err_out)
{
    if (!analyzed_ || n_ <= 0) {
        err_out = "MklPardisoElasticSolver::refactorize_values_csr: symbolic analysis not initialized";
        return false;
    }
    const size_t expected_vals = ja_.size() * (is_complex_ ? 2u : 1u);
    if (values.size() != expected_vals) {
        err_out = "MklPardisoElasticSolver::refactorize_values_csr: values size mismatch";
        return false;
    }
#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    err_out = "MklPardisoElasticSolver: libfullmag_fdm was built without Intel oneMKL support";
    return false;
#else
    values_ = values;

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    mkl_set_num_threads_local(omp_get_max_threads());
#endif

    long long int iparm_mkl[64];
    for (int i = 0; i < 64; ++i) iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
    iparm_mkl[26] = 0; /* Pattern already verified in Phase 11 */

    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, error = 0, idum = 0;
    double ddum = 0.0;

    {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);

        /* Phase 22 ONLY: Numerical factorization reusing Phase 11 symbolic ordering */
        long long int phase = 22;
        pardiso_64(pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
                   values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
                   iparm_mkl, &msglvl, &ddum, &ddum, &error);
        if (error != 0) {
            err_out = "MklPardisoElasticSolver: pardiso_64 phase 22 (factorize) failed with error=" +
                      std::to_string(error) + " (mtype=" + std::to_string(mtype_) +
                      ", ooc=" + std::to_string(ooc_mode_) + ")";
            factorized_ = false;
            return false;
        }
    }

    for (int i = 0; i < 64; ++i) iparm_[i] = static_cast<int64_t>(iparm_mkl[i]);
    factorized_ = true;
    ++phase22_count_;
    return true;
#endif
}

bool MklPardisoElasticSolver::factorize_csr(
    int64_t n,
    int64_t mtype,
    int64_t ooc_mode,
    const std::vector<int64_t> &ia,
    const std::vector<int64_t> &ja,
    const std::vector<double> &values,
    std::string &err_out)
{
    if (!analyze_csr(n, mtype, ooc_mode, ia, ja, values, err_out)) {
        return false;
    }
    if (!refactorize_values_csr(values, err_out)) {
        release();
        return false;
    }
    return true;
}

bool MklPardisoElasticSolver::solve_csr(
    const double *rhs,
    double *sol,
    std::string &err_out)
{
    if (!factorized_ || n_ <= 0) {
        err_out = "MklPardisoElasticSolver::solve_csr: solver not factorized";
        return false;
    }
    if (rhs == nullptr || sol == nullptr) {
        err_out = "MklPardisoElasticSolver::solve_csr: null rhs or sol";
        return false;
    }
#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    err_out = "MklPardisoElasticSolver: built without MKL";
    return false;
#else
    const size_t vec_doubles = static_cast<size_t>(n_) * (is_complex_ ? 2u : 1u);
    if (rhs_scratch_.size() != vec_doubles) rhs_scratch_.resize(vec_doubles);
    std::memcpy(rhs_scratch_.data(), rhs, vec_doubles * sizeof(double));
    std::memset(sol, 0, vec_doubles * sizeof(double));

    long long int iparm_mkl[64];
    for (int i = 0; i < 64; ++i) iparm_mkl[i] = static_cast<long long int>(iparm_[i]);

    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int phase = 33;
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, error = 0, idum = 0;

    {
        ScopedOocEnvGuard env_guard(ooc_mode_ == 1 || ooc_mode_ == 2, ooc_cfg_path_, ooc_data_prefix_);
        pardiso_64(pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
                   values_.data(), ia_mkl_.data(), ja_mkl_.data(), &idum, &nrhs,
                   iparm_mkl, &msglvl, rhs_scratch_.data(), sol, &error);
    }
    if (error != 0) {
        err_out = "MklPardisoElasticSolver: pardiso_64 phase 33 (solve) failed with error=" +
                  std::to_string(error);
        return false;
    }
    return true;
#endif
}

bool MklPardisoElasticSolver::init_elastic(
    CpuHpcWorkspace &ws,
    int64_t ooc_mode,
    std::string &err_out)
{
    release();
    if (ws.n_dof == 0u) return true;

    /* 1. Assemble exact symmetric SPD base stiffness K_base */
    SymSparseBuilder k_mat = assemble_base_stiffness_cpu(ws);

    /* Characteristic diagonal scale for 3-2-1 isostatic SPD pinning */
    double diag_scale = 0.0;
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        auto it = k_mat.rows[d].find(d);
        if (it != k_mat.rows[d].end()) diag_scale = std::max(diag_scale, std::fabs(it->second));
    }
    if (diag_scale <= 0.0) diag_scale = 1.0;

    /* 2. Apply exact 3-2-1 SPD pinning on ws.rbm.pinned_dofs */
    pinned_flags_.assign(ws.n_dof, 0);
    for (int32_t pd : ws.rbm.pinned_dofs) {
        if (pd >= 0 && static_cast<uint32_t>(pd) < ws.n_dof) {
            pinned_flags_[pd] = 1;
        }
    }
    for (uint32_t r = 0; r < ws.n_dof; ++r) {
        if (pinned_flags_[r]) {
            k_mat.rows[r].clear();
            k_mat.rows[r][r] = diag_scale;
        } else {
            for (auto it = k_mat.rows[r].begin(); it != k_mat.rows[r].end(); ) {
                if (pinned_flags_[it->first]) it = k_mat.rows[r].erase(it);
                else ++it;
            }
        }
    }

    /* 3. Convert to strict 0-based `upper_triangle_csr_with_diagonal` (col >= row, diagonal present!) */
    std::vector<int64_t> ia(static_cast<size_t>(ws.n_dof) + 1u, 0);
    std::vector<int64_t> ja;
    std::vector<double> vals;
    size_t est_nnz = 0;
    for (uint32_t r = 0; r < ws.n_dof; ++r) est_nnz += k_mat.rows[r].size();
    ja.reserve(est_nnz);
    vals.reserve(est_nnz);

    for (uint32_t r = 0; r < ws.n_dof; ++r) {
        ia[r] = static_cast<int64_t>(ja.size());
        bool has_diag = false;
        for (const auto &kv : k_mat.rows[r]) {
            if (kv.first < r) continue;
            if (kv.first == r) {
                has_diag = true;
                double dv = kv.second;
                if (dv <= 0.0) dv = 1.0e-12 * diag_scale;
                ja.push_back(static_cast<int64_t>(r));
                vals.push_back(dv);
            } else {
                if (!has_diag) {
                    has_diag = true;
                    ja.push_back(static_cast<int64_t>(r));
                    vals.push_back(1.0e-12 * diag_scale);
                }
                ja.push_back(static_cast<int64_t>(kv.first));
                vals.push_back(kv.second);
            }
        }
        if (!has_diag) {
            ja.push_back(static_cast<int64_t>(r));
            vals.push_back(diag_scale);
        }
    }
    ia[ws.n_dof] = static_cast<int64_t>(ja.size());

    /* 4. Factorize SPD mtype=2 via Intel oneMKL PARDISO! */
    if (!factorize_csr(static_cast<int64_t>(ws.n_dof), 2, ooc_mode, ia, ja, vals, err_out)) {
        return false;
    }
    work_rhs_.assign(ws.n_dof, 0.0);
    work_sol_.assign(ws.n_dof, 0.0);
    return true;
}

bool MklPardisoElasticSolver::solve_elastic(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    double &out_rel_residual,
    std::string &err_out)
{
    out_rel_residual = 0.0;
    if (ws.n_dof == 0u) return true;
    if (!factorized_) {
        if (!init_elastic(ws, ws.mkl_ooc_mode, err_out)) return false;
    }

    /* 1. Assemble exact quasistatic RHS (including symmetric + rotational MEL & static loads) */
    std::vector<double> rhs;
    if (!cpu_hpc_assemble_quasistatic_rhs(ws, m_mech, time_s, rhs)) {
        err_out = ws.last_error.empty()
            ? "MklPardisoElasticSolver::solve_elastic: boundary ghost closure failed during RHS assembly"
            : ws.last_error;
        return false;
    }

    double raw_rhs_norm = 0.0;
    for (double force : rhs) raw_rhs_norm = std::hypot(raw_rhs_norm, force);
    if (!std::isfinite(raw_rhs_norm)) {
        err_out = "MklPardisoElasticSolver: non-finite equilibrium load";
        return false;
    }

    /* 2. Resolve exact active RBM nullspace of K_stat = K_FDM + K_rot(m) & check rotational stability */
    const std::vector<std::vector<double>> *active_rbm_ptr = &ws.rbm.basis;
    std::vector<std::vector<double>> active_rbm_rot;
    std::vector<std::vector<double>> stiff_rbm;
    std::vector<double> stiff_eigs;

    if (ws.include_rotation && m_mech != nullptr && !ws.rbm.basis.empty()) {
        std::vector<double> elastic_action, action;
        size_t first = 0;
        for (const size_t end : ws.rbm.component_ends) {
            const size_t m_dim = end - first;
            std::vector<std::vector<double>> g_mat(m_dim, std::vector<double>(m_dim, 0.0));
            double scale = 0.0;
            for (size_t b = 0; b < m_dim; ++b) {
                const auto &column = ws.rbm.basis[first + b];
                if (!cpu_hpc_apply_stiffness_matvec(ws, column, elastic_action, nullptr, 0.0) ||
                    !cpu_hpc_apply_stiffness_matvec(ws, column, action, m_mech, 0.0)) {
                    err_out = ws.last_error.empty() ? "rigid curvature stiffness action failed" : ws.last_error;
                    return false;
                }
                for (uint32_t d = 0; d < ws.n_dof; ++d) action[d] -= elastic_action[d];
                const double base2 = deterministic_tree_dot_f64(elastic_action.data(), elastic_action.data(), ws.n_dof);
                const double diff2 = deterministic_tree_dot_f64(action.data(), action.data(), ws.n_dof);
                const double column_scale = std::sqrt(base2 + diff2);
                if (!std::isfinite(column_scale)) { err_out = "non-finite rigid curvature action"; return false; }
                scale = std::max(scale, column_scale);
                for (size_t a = 0; a < m_dim; ++a) {
                    g_mat[a][b] = deterministic_tree_dot_f64(ws.rbm.basis[first + a].data(), action.data(), ws.n_dof);
                }
            }
            for (size_t a = 0; a < m_dim; ++a) for (size_t b = a; b < m_dim; ++b) {
                const double v = scale > 0.0 ? 0.5 * (g_mat[a][b] / scale + g_mat[b][a] / scale) : 0.0;
                g_mat[a][b] = g_mat[b][a] = v;
            }
            const double tol = 128.0 * m_dim * std::numeric_limits<double>::epsilon();
            std::vector<double> eigs;
            std::vector<std::vector<double>> evecs;
            symmetric_jacobi_eigen(g_mat, eigs, evecs);
            for (size_t k = 0; k < m_dim; ++k) {
                if (!std::isfinite(eigs[k]) || eigs[k] < -tol) {
                    std::ostringstream oss;
                    oss << "quasistatic rotational instability: K_FDM + K_rot(m) has negative rigid-body eigenvalue "
                        << eigs[k] * scale << " (scale " << scale
                        << "); constrain rotations with a Dirichlet BC or switch to elastodynamics";
                    err_out = oss.str();
                    return false;
                }
                std::vector<double> mode(ws.n_dof, 0.0);
                for (size_t a = 0; a < m_dim; ++a) {
                    const double w = evecs[a][k];
                    if (w == 0.0) continue;
                    for (uint32_t d = 0; d < ws.n_dof; ++d) mode[d] += w * ws.rbm.basis[first + a][d];
                }
                const double nrm = std::sqrt(std::max(deterministic_tree_dot_f64(mode.data(), mode.data(), ws.n_dof), 0.0));
                if (nrm <= 1.0e-14) continue;
                const double inv = 1.0 / nrm;
                for (double &v : mode) v *= inv;
                if (std::fabs(eigs[k]) <= tol) {
                    active_rbm_rot.push_back(std::move(mode));
                } else {
                    stiff_rbm.push_back(std::move(mode));
                    stiff_eigs.push_back(eigs[k] * scale);
                }
            }
            first = end;
        }
        active_rbm_ptr = &active_rbm_rot;
    }

    /* 3. Strict Fredholm compatibility check BEFORE projecting out RBM modes! (`03` §3.3.C, `quasistatic.rs:626`) */
    std::vector<int32_t> component(ws.n_dof);
    std::map<int32_t, double> load_norm;
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        const auto &faces = ws.dof_axis[d] == 0 ? ws.faces_x : (ws.dof_axis[d] == 1 ? ws.faces_y : ws.faces_z);
        component[d] = faces[ws.dof_face_idx[d]].comp_id;
        auto &norm = load_norm[component[d]];
        norm = std::hypot(norm, rhs[d]);
    }
    for (size_t k = 0; k < active_rbm_ptr->size(); ++k) {
        const auto &mode = (*active_rbm_ptr)[k];
        const auto pivot = std::max_element(mode.begin(), mode.end(), [](double a, double b) {
            return std::abs(a) < std::abs(b);
        });
        const double local_norm = load_norm[component[pivot - mode.begin()]];
        const double fredholm_tol = 1.0e-6 * local_norm + 1.0e-22;
        const double proj = deterministic_tree_dot_f64(mode.data(), rhs.data(), ws.n_dof);
        if (!std::isfinite(local_norm) || !std::isfinite(proj) || std::fabs(proj) > fredholm_tol) {
            std::ostringstream oss;
            oss << "quasistatic Fredholm compatibility violation on RBM mode " << k
                << ": |q^T f| = " << std::fabs(proj) << " > " << fredholm_tol
                << " (component load norm = " << local_norm
                << "); add mechanical constraints or switch to elastodynamics";
            err_out = oss.str();
            return false;
        }
    }
    if (raw_rhs_norm == 0.0) {
        std::vector<double> zero_u(ws.n_dof, 0.0);
        cpu_hpc_scatter_dof_to_u(ws, zero_u);
        ws.last_residual_norm = 0.0;
        if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true)) {
            err_out = ws.last_error.empty() ? "MklPardisoElasticSolver::solve_elastic: energy eval failed" : ws.last_error;
            return false;
        }
        return true;
    }
    const double rhs_norm = raw_rhs_norm;

    /* Preconditioner: MKL PARDISO pinned K_base^{-1} + exact coarse-space inverse on K_rot-stiffened RBM modes */
    auto apply_precond = [&](const std::vector<double> &in_vec, std::vector<double> &out_vec) -> bool {
        work_rhs_ = in_vec;
        for (uint32_t d = 0; d < ws.n_dof; ++d) {
            if (pinned_flags_[d]) work_rhs_[d] = 0.0;
        }
        out_vec.assign(ws.n_dof, 0.0);
        if (!solve_csr(work_rhs_.data(), out_vec.data(), err_out)) return false;
        for (size_t k = 0; k < stiff_rbm.size(); ++k) {
            const double proj = deterministic_tree_dot_f64(stiff_rbm[k].data(), in_vec.data(), ws.n_dof);
            const double coeff = proj / stiff_eigs[k];
            for (uint32_t d = 0; d < ws.n_dof; ++d) out_vec[d] += coeff * stiff_rbm[k][d];
        }
        project_out_basis(*active_rbm_ptr, out_vec);
        return true;
    };

    /* 4. Direct MKL PARDISO solve (exact in 1 shot for all orthotropic/isotropic/cubic systems without K_rot!) */
    std::vector<double> x(ws.n_dof, 0.0);
    if (!apply_precond(rhs, x)) return false;

    /* 5. Verify true residual against exact full operator (K_FDM + K_rot(m))_elim */
    std::vector<double> kx(ws.n_dof, 0.0);
    if (!cpu_hpc_apply_stiffness_matvec(ws, x, kx, m_mech, 0.0)) {
        err_out = ws.last_error.empty() ? "MklPardisoElasticSolver: initial residual matvec failed" : ws.last_error;
        return false;
    }
    std::vector<double> r(ws.n_dof, 0.0);
    for (uint32_t d = 0; d < ws.n_dof; ++d) r[d] = rhs[d] - kx[d];
    double res_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), ws.n_dof), 0.0));
    double rel_res = res_norm / rhs_norm;

    /* 6. MKL-PARDISO-preconditioned projected PCG refinement for rotated DeltaC_anis / ghost coupling / K_rot(m) */
    const double requested_rtol = ws.elastic_rtol;
    const double target_rtol = std::min(requested_rtol, 1.0e-13);
    if (rel_res > target_rtol) {
        std::vector<double> z(ws.n_dof, 0.0), p(ws.n_dof, 0.0), ap(ws.n_dof, 0.0);
        if (!apply_precond(r, z)) return false;
        p = z;
        double rz = deterministic_tree_dot_f64(r.data(), z.data(), ws.n_dof);
        const uint32_t max_it = std::min<uint32_t>(std::max<uint32_t>(ws.elastic_max_iter, 256u), 2048u);
        for (uint32_t it = 0; it < max_it; ++it) {
            if (!cpu_hpc_apply_stiffness_matvec(ws, p, ap, m_mech, 0.0)) {
                err_out = ws.last_error.empty() ? "MklPardisoElasticSolver: PCG matvec failed" : ws.last_error;
                return false;
            }
            project_out_basis(*active_rbm_ptr, ap);
            const double pap = deterministic_tree_dot_f64(p.data(), ap.data(), ws.n_dof);
            if (!std::isfinite(pap) || pap <= 1.0e-300) {
                if (rel_res <= requested_rtol) break;
                std::ostringstream oss;
                oss << "MklPardisoElasticSolver: PCG breakdown at iter " << it
                    << " (p^T K p = " << pap << ", rel_res = " << rel_res
                    << " > rtol = " << requested_rtol << ")";
                err_out = oss.str();
                return false;
            }
            const double alpha = rz / pap;
            for (uint32_t d = 0; d < ws.n_dof; ++d) {
                x[d] += alpha * p[d];
                r[d] -= alpha * ap[d];
            }
            project_out_basis(*active_rbm_ptr, r);
            res_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), ws.n_dof), 0.0));
            rel_res = res_norm / rhs_norm;
            if (rel_res <= target_rtol) break;
            if (!apply_precond(r, z)) return false;
            const double rz_new = deterministic_tree_dot_f64(r.data(), z.data(), ws.n_dof);
            if (!std::isfinite(rz_new) || std::fabs(rz) <= 1.0e-300) {
                if (rel_res <= requested_rtol) break;
                std::ostringstream oss;
                oss << "MklPardisoElasticSolver: PCG stagnation at iter " << it
                    << " (rz = " << rz << ", rel_res = " << rel_res << ")";
                err_out = oss.str();
                return false;
            }
            const double beta = rz_new / rz;
            for (uint32_t d = 0; d < ws.n_dof; ++d) p[d] = z[d] + beta * p[d];
            rz = rz_new;
        }
        project_out_basis(*active_rbm_ptr, x);
        if (!cpu_hpc_apply_stiffness_matvec(ws, x, kx, m_mech, 0.0)) {
            err_out = "MklPardisoElasticSolver: final equilibrium residual matvec failed";
            return false;
        }
        for (uint32_t d = 0; d < ws.n_dof; ++d) r[d] = rhs[d] - kx[d];
        rel_res = std::sqrt(deterministic_tree_dot_f64(r.data(), r.data(), ws.n_dof)) / rhs_norm;
    }

    if (!std::isfinite(rel_res) || rel_res > requested_rtol) {
        std::ostringstream oss;
        oss << "MklPardisoElasticSolver: quasistatic PCG failed to converge: rel_res="
            << rel_res << " > elastic_rtol=" << requested_rtol;
        err_out = oss.str();
        return false;
    }

    cpu_hpc_scatter_dof_to_u(ws, x);
    ws.last_residual_norm = rel_res;
    out_rel_residual = rel_res;
    ws.forces_valid = false;
    if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true)) {
        err_out = ws.last_error.empty() ? "MklPardisoElasticSolver::solve_elastic: energy eval failed" : ws.last_error;
        return false;
    }
    return true;
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
