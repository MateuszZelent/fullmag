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

SymSparseBuilder assemble_base_stiffness_cpu(
    const CpuHpcWorkspace &ws,
    bool use_c_red = false,
    uint32_t matrix_dim = 0u)
{
    const uint32_t dim = (matrix_dim >= ws.n_dof) ? matrix_dim : ws.n_dof;
    SymSparseBuilder mat(dim);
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
                        const double cab = ws.plane_stress_2d
                            ? m.ps2d_c_in_eff[a][b]
                            : (use_c_red ? m.c_red_voigt[a][b] : m.c_voigt[a][b]);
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
    /* PR 2 (v2.1): Staggered mixed u-p incompressible saddle-point state */
    mixed_up_ = false;
    n_u_ = 0;
    n_p_ = 0;
    alpha_p_ = 1.0;
    cell_to_p_idx_.clear();
    p_idx_to_cell_.clear();

    /* Track B1: Coupled piezoelectric saddle-point state */
    piezo_coupled_ = false;
    n_phi_ = 0;
    alpha_phi_ = 1.0;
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

    const bool want_mixed_up = ws.use_mixed_up_incompressible && !ws.plane_stress_2d;
    const bool want_piezo = ws.piezo.active && !ws.plane_stress_2d && !want_mixed_up;

    /* 1. Assemble exact symmetric base stiffness K_base (C_voigt or C_red_voigt for mixed u-p) */
    std::vector<int32_t> local_cell_to_p;
    std::vector<int32_t> local_p_to_cell;
    uint32_t n_u = ws.n_dof;
    uint32_t n_p = 0u;
    uint32_t n_phi = want_piezo ? ws.piezo.n_dof : 0u;
    double local_alpha_p = 1.0;
    double local_alpha_phi = 1.0;

    if (want_mixed_up) {
        local_cell_to_p.assign(ws.n_cells, -1);
        local_p_to_cell.reserve(ws.n_cells);
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            if (ws.material_id_mask[c] != 0u) {
                local_cell_to_p[c] = static_cast<int32_t>(local_p_to_cell.size());
                local_p_to_cell.push_back(static_cast<int32_t>(c));
            }
        }
        n_p = static_cast<uint32_t>(local_p_to_cell.size());

        double mu_sum = 0.0;
        uint32_t mu_cnt = 0u;
        for (size_t mid = 1; mid < ws.materials.size(); ++mid) {
            if (ws.materials[mid].mu_eff > 0.0) {
                mu_sum += ws.materials[mid].mu_eff;
                ++mu_cnt;
            }
        }
        const double mu_ref = (mu_cnt > 0u) ? (mu_sum / static_cast<double>(mu_cnt)) : 1.0;
        const double h_ref = std::cbrt(std::max(ws.vc, 1.0e-300));
        local_alpha_p = (mu_ref > 0.0 && h_ref > 0.0) ? (mu_ref / h_ref) : 1.0;
    }

    if (want_piezo) {
        double mu_sum = 0.0;
        uint32_t mu_cnt = 0u;
        double eps_sum = 0.0;
        uint32_t eps_cnt = 0u;
        for (size_t mid = 1; mid < ws.materials.size(); ++mid) {
            const double c_diag = (ws.materials[mid].c_voigt[0][0] +
                                   ws.materials[mid].c_voigt[1][1] +
                                   ws.materials[mid].c_voigt[2][2]) / 3.0;
            if (c_diag > 0.0) {
                mu_sum += c_diag;
                ++mu_cnt;
            }
            if (mid < ws.piezo.materials.size() && ws.piezo.materials[mid].active != 0u) {
                const double e_tr = (ws.piezo.materials[mid].eps_s[0][0] +
                                     ws.piezo.materials[mid].eps_s[1][1] +
                                     ws.piezo.materials[mid].eps_s[2][2]) / 3.0;
                if (e_tr > 0.0) {
                    eps_sum += e_tr;
                    ++eps_cnt;
                }
            }
        }
        const double mu_ref = (mu_cnt > 0u) ? (mu_sum / static_cast<double>(mu_cnt)) : 1.0e11;
        const double eps_ref = (eps_cnt > 0u) ? (eps_sum / static_cast<double>(eps_cnt)) : 1.0e-10;
        local_alpha_phi = std::sqrt(std::max(mu_ref / std::max(eps_ref, 1.0e-30), 1.0));
    }

    const uint32_t n_tot = n_u + n_p + n_phi;
    SymSparseBuilder k_mat = assemble_base_stiffness_cpu(ws, want_mixed_up, n_tot);

    /* Characteristic diagonal scale for 3-2-1 isostatic pinning on displacement DOFs */
    double diag_scale = 0.0;
    for (uint32_t d = 0; d < n_u; ++d) {
        auto it = k_mat.rows[d].find(d);
        if (it != k_mat.rows[d].end()) diag_scale = std::max(diag_scale, std::fabs(it->second));
    }
    if (diag_scale <= 0.0) diag_scale = 1.0;

    /* 2. Apply exact 3-2-1 pinning on ws.rbm.pinned_dofs (saved locally because factorize_csr resets state) */
    std::vector<int32_t> local_pinned(n_u, 0);
    for (int32_t pd : ws.rbm.pinned_dofs) {
        if (pd >= 0 && static_cast<uint32_t>(pd) < n_u) {
            local_pinned[pd] = 1;
        }
    }
    for (uint32_t r = 0; r < n_u; ++r) {
        if (local_pinned[r]) {
            k_mat.rows[r].clear();
            k_mat.rows[r][r] = diag_scale;
        } else {
            for (auto it = k_mat.rows[r].begin(); it != k_mat.rows[r].end(); ) {
                if (it->first < n_u && local_pinned[it->first]) it = k_mat.rows[r].erase(it);
                else ++it;
            }
        }
    }

    /* 2c. Track B1: Coupled piezoelectric symmetric indefinite saddle-point blocks:
     *   [ K_uu + K_oc,          alpha_phi * K_{u,phi} ]
     *   [ alpha_phi * K_{u,phi}^T, -alpha_phi^2 * K_{phi,phi} ] */
    if (want_piezo && n_phi > 0u) {
        const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
        const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;
        const double inv_h[3] = {ws.inv_dx, ws.inv_dy, ws.inv_dz};
        auto face_dof_of = [&](uint8_t axis, int32_t f_idx) -> int32_t {
            if (f_idx < 0) return -1;
            if (axis == 0u) return ws.faces_x[static_cast<size_t>(f_idx)].dof_idx;
            if (axis == 1u) return ws.faces_y[static_cast<size_t>(f_idx)].dof_idx;
            return ws.faces_z[static_cast<size_t>(f_idx)].dof_idx;
        };
        auto collect_strain_u = [&](uint64_t c, int comp,
                                    int32_t out_dofs[16], double out_w[16]) -> int {
            int cnt = 0;
            const uint32_t ix = static_cast<uint32_t>(c % nx);
            const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
            const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
            auto push_term = [&](int32_t d, double w) {
                if (d < 0 || local_pinned[static_cast<size_t>(d)] != 0 || w == 0.0) return;
                for (int k = 0; k < cnt; ++k) {
                    if (out_dofs[k] == d) { out_w[k] += w; return; }
                }
                if (cnt < 16) { out_dofs[cnt] = d; out_w[cnt] = w; ++cnt; }
            };
            if (comp == 0) {
                push_term(ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix].dof_idx, -ws.inv_dx);
                push_term(ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ixp].dof_idx, +ws.inv_dx);
            } else if (comp == 1) {
                push_term(ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix].dof_idx, -ws.inv_dy);
                push_term(ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iyp) * nx + ix].dof_idx, +ws.inv_dy);
            } else if (comp == 2) {
                push_term(ws.faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dof_idx, -ws.inv_dz);
                push_term(ws.faces_z[(static_cast<uint64_t>(izp) * ny + iy) * nx + ix].dof_idx, +ws.inv_dz);
            } else {
                const uint8_t fam = static_cast<uint8_t>(comp - 3);
                const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
                const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
                uint64_t eids[4]{};
                if (fam == kEdgeYz) {
                    eids[0] = (static_cast<uint64_t>(iz) * ey_yz + iy) * nx + ix;
                    eids[1] = (static_cast<uint64_t>(iz) * ey_yz + iyp) * nx + ix;
                    eids[2] = (static_cast<uint64_t>(izp) * ey_yz + iy) * nx + ix;
                    eids[3] = (static_cast<uint64_t>(izp) * ey_yz + iyp) * nx + ix;
                } else if (fam == kEdgeXz) {
                    eids[0] = (static_cast<uint64_t>(iz) * ny + iy) * ex_xz + ix;
                    eids[1] = (static_cast<uint64_t>(iz) * ny + iy) * ex_xz + ixp;
                    eids[2] = (static_cast<uint64_t>(izp) * ny + iy) * ex_xz + ix;
                    eids[3] = (static_cast<uint64_t>(izp) * ny + iy) * ex_xz + ixp;
                } else {
                    eids[0] = (static_cast<uint64_t>(iz) * ey_xy + iy) * ex_xy + ix;
                    eids[1] = (static_cast<uint64_t>(iz) * ey_xy + iy) * ex_xy + ixp;
                    eids[2] = (static_cast<uint64_t>(iz) * ey_xy + iyp) * ex_xy + ix;
                    eids[3] = (static_cast<uint64_t>(iz) * ey_xy + iyp) * ex_xy + ixp;
                }
                for (int k = 0; k < 4; ++k) {
                    const auto &e = ws.edges[fam][eids[k]];
                    if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ ||
                        e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree) {
                        continue;
                    }
                    /* Engineering shear gamma_pq = 0.5 * sum_4 eps_e = 0.25 * sum_4 (g1 + g2) */
                    const double scale = 0.25;
                    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP) {
                        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                            push_term(face_dof_of(p, e.f_p_m), -scale * inv_h[q]);
                            push_term(face_dof_of(p, e.f_p_p), +scale * inv_h[q]);
                        }
                    } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                        if (e.f_p_m >= 0) push_term(face_dof_of(p, e.f_p_m), -2.0 * scale * inv_h[q]);
                        else if (e.f_p_p >= 0) push_term(face_dof_of(p, e.f_p_p), +2.0 * scale * inv_h[q]);
                    }
                    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ) {
                        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                            push_term(face_dof_of(q, e.f_q_m), -scale * inv_h[p]);
                            push_term(face_dof_of(q, e.f_q_p), +scale * inv_h[p]);
                        }
                    } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                        if (e.f_q_m >= 0) push_term(face_dof_of(q, e.f_q_m), -2.0 * scale * inv_h[p]);
                        else if (e.f_q_p >= 0) push_term(face_dof_of(q, e.f_q_p), +2.0 * scale * inv_h[p]);
                    }
                }
            }
            return cnt;
        };

        const double vc = ws.vc;
        const double ap = local_alpha_phi;
        const double ap2 = ap * ap;

        for (const auto &cd : ws.piezo.cells) {
            int32_t s_dofs[6][16]{};
            double s_w[6][16]{};
            int s_cnt[6]{};
            for (int I = 0; I < 6; ++I) {
                s_cnt[I] = collect_strain_u(cd.cell_idx, I, s_dofs[I], s_w[I]);
            }
            /* OpenCircuit cell-local stiffening K_oc into u-u block */
            for (int I = 0; I < 6; ++I) {
                if (s_cnt[I] == 0) continue;
                for (int J = 0; J < 6; ++J) {
                    if (s_cnt[J] == 0 || cd.c_oc[I][J] == 0.0) continue;
                    k_mat.add_bilinear(vc * cd.c_oc[I][J], s_dofs[I], s_w[I], s_cnt[I],
                                       s_dofs[J], s_w[J], s_cnt[J]);
                }
            }
            /* Exact u-phi coupling block alpha_phi * K_{u,phi} in upper triangle */
            for (uint8_t a = 0; a < cd.k_count; ++a) {
                const uint8_t sa = cd.k_slots[a];
                const int32_t p_dofs[2] = {cd.slot_d0[sa], cd.slot_d1[sa]};
                const double p_w[2] = {cd.slot_w0[sa], cd.slot_w1[sa]};
                for (int I = 0; I < 6; ++I) {
                    if (s_cnt[I] == 0 || cd.p_tilde[sa][I] == 0.0) continue;
                    const double coeff = ap * vc * cd.p_tilde[sa][I];
                    for (int ku = 0; ku < s_cnt[I]; ++ku) {
                        const uint32_t du = static_cast<uint32_t>(s_dofs[I][ku]);
                        const double wu = s_w[I][ku];
                        for (int kp = 0; kp < 2; ++kp) {
                            const int32_t dp = p_dofs[kp];
                            if (dp < 0 || ws.piezo.is_gauge_pinned[static_cast<size_t>(dp)] != 0u) continue;
                            k_mat.add(du, n_u + static_cast<uint32_t>(dp), coeff * wu * p_w[kp]);
                        }
                    }
                }
            }
        }
        /* Lower-right electrostatic block -alpha_phi^2 * K_{phi,phi} (upper triangle!) */
        for (uint32_t r = 0; r < n_phi; ++r) {
            const int64_t beg = ws.piezo.full_ia[r];
            const int64_t end = ws.piezo.full_ia[r + 1u];
            for (int64_t p = beg; p < end; ++p) {
                const uint32_t col = static_cast<uint32_t>(ws.piezo.full_ja[static_cast<size_t>(p)]);
                if (col < r) continue;
                k_mat.add(n_u + r, n_u + col, -ap2 * ws.piezo.full_vals[static_cast<size_t>(p)]);
            }
        }
    }

    /* 2b. Staggered mixed u-p blocks: upper triangle alpha_p * B^T (u-p) & -alpha_p^2 * C_pp (p-p) */
    if (want_mixed_up && n_p > 0u) {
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

        const double ax_w = local_alpha_p * ws.vc * ws.inv_dx;
        const double ay_w = local_alpha_p * ws.vc * ws.inv_dy;
        const double az_w = local_alpha_p * ws.vc * ws.inv_dz;
        const double ap2_vc = local_alpha_p * local_alpha_p * ws.vc;

        for (uint32_t p = 0; p < n_p; ++p) {
            const uint64_t c = static_cast<uint64_t>(local_p_to_cell[p]);
            const uint16_t mid = ws.material_id_mask[c];
            const auto &mat = ws.materials[mid];
            if (!(mat.lambda_split > 0.0) || !std::isfinite(mat.lambda_split)) {
                err_out = "MklPardisoElasticSolver::init_elastic: non-positive lambda_split in mixed u-p";
                return false;
            }
            const uint32_t ix = static_cast<uint32_t>(c % nx);
            const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
            const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);

            const int32_t fdofs[6] = {
                fx_dof(ix, iy, iz), fx_dof(ixp, iy, iz),
                fy_dof(ix, iy, iz), fy_dof(ix, iyp, iz),
                fz_dof(ix, iy, iz), fz_dof(ix, iy, izp),
            };
            const double bw[6] = { +ax_w, -ax_w, +ay_w, -ay_w, +az_w, -az_w };
            const uint32_t p_col = n_u + p;
            for (int k = 0; k < 6; ++k) {
                const int32_t d = fdofs[k];
                if (d >= 0 && !local_pinned[static_cast<uint32_t>(d)]) {
                    k_mat.add(static_cast<uint32_t>(d), p_col, bw[k]);
                }
            }
            k_mat.rows[p_col][p_col] = -ap2_vc / mat.lambda_split;
        }
    }

    /* 3. Convert to strict 0-based `upper_triangle_csr_with_diagonal` (col >= row, diagonal present!) */
    std::vector<int64_t> ia(static_cast<size_t>(n_tot) + 1u, 0);
    std::vector<int64_t> ja;
    std::vector<double> vals;
    size_t est_nnz = 0;
    for (uint32_t r = 0; r < n_tot; ++r) est_nnz += k_mat.rows[r].size();
    ja.reserve(est_nnz);
    vals.reserve(est_nnz);

    for (uint32_t r = 0; r < n_tot; ++r) {
        ia[r] = static_cast<int64_t>(ja.size());
        bool has_diag = false;
        const bool is_neg_row = (want_mixed_up || want_piezo) && (r >= n_u);
        for (const auto &kv : k_mat.rows[r]) {
            if (kv.first < r) continue;
            if (kv.first == r) {
                has_diag = true;
                double dv = kv.second;
                if (!is_neg_row && dv <= 0.0) dv = 1.0e-12 * diag_scale;
                ja.push_back(static_cast<int64_t>(r));
                vals.push_back(dv);
            } else {
                if (!has_diag) {
                    has_diag = true;
                    ja.push_back(static_cast<int64_t>(r));
                    vals.push_back(is_neg_row ? 0.0 : (1.0e-12 * diag_scale));
                }
                ja.push_back(static_cast<int64_t>(kv.first));
                vals.push_back(kv.second);
            }
        }
        if (!has_diag) {
            ja.push_back(static_cast<int64_t>(r));
            vals.push_back(is_neg_row ? 0.0 : diag_scale);
        }
    }
    ia[n_tot] = static_cast<int64_t>(ja.size());

    /* 4. Factorize SPD mtype=2 (primal) or Symmetric Indefinite mtype=-2 (mixed u-p / piezo saddle) via oneMKL PARDISO! */
    const int64_t target_mtype = (want_mixed_up || want_piezo) ? -2 : 2;
    if (!factorize_csr(static_cast<int64_t>(n_tot), target_mtype, ooc_mode, ia, ja, vals, err_out)) {
        return false;
    }
    mixed_up_ = want_mixed_up;
    piezo_coupled_ = want_piezo;
    n_u_ = static_cast<int64_t>(n_u);
    n_p_ = static_cast<int64_t>(n_p);
    n_phi_ = static_cast<int64_t>(n_phi);
    alpha_p_ = local_alpha_p;
    alpha_phi_ = local_alpha_phi;
    cell_to_p_idx_ = std::move(local_cell_to_p);
    p_idx_to_cell_ = std::move(local_p_to_cell);
    pinned_flags_ = std::move(local_pinned);
    work_rhs_.assign(n_tot, 0.0);
    work_sol_.assign(n_tot, 0.0);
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
    if (ws.v22.has_v22) {
        return cpu_hpc_v22_solve_quasistatic(ws, m_mech, time_s, out_rel_residual, err_out);
    }
    const bool want_mixed_up = ws.use_mixed_up_incompressible && !ws.plane_stress_2d;
    const bool want_piezo = ws.piezo.active && !ws.plane_stress_2d && !want_mixed_up;

    /* Degenerate all-Dirichlet case (0 free displacement DOFs): still recover exact mixed pressure & piezo potential! */
    if (ws.n_dof == 0u) {
        if (want_mixed_up) {
            ws.cell_pressure.assign(ws.n_cells, 0.0);
            const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
            for (uint64_t c = 0; c < ws.n_cells; ++c) {
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) continue;
                const uint32_t ix = static_cast<uint32_t>(c % nx);
                const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
                const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
                const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
                const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
                const double uxm = ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix].dirichlet_value;
                const double uxp = ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ixp].dirichlet_value;
                const double uym = ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix].dirichlet_value;
                const double uyp = ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iyp) * nx + ix].dirichlet_value;
                const double uzm = ws.faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dirichlet_value;
                const double uzp = ws.faces_z[(static_cast<uint64_t>(izp) * ny + iy) * nx + ix].dirichlet_value;
                const double div_u = (uxp - uxm) * ws.inv_dx + (uyp - uym) * ws.inv_dy + (uzp - uzm) * ws.inv_dz;
                ws.cell_pressure[c] = -ws.materials[mid].lambda_split * div_u;
            }
            ws.cell_pressure_valid = true;
            ws.last_residual_norm = 0.0;
        }
        if (want_mixed_up || ws.piezo.active) {
            ws.last_residual_norm = 0.0;
            if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true)) {
                err_out = ws.last_error.empty() ? "MklPardisoElasticSolver::solve_elastic: energy eval failed" : ws.last_error;
                return false;
            }
        }
        return true;
    }

    if (!factorized_ || mixed_up_ != want_mixed_up || piezo_coupled_ != want_piezo) {
        if (!init_elastic(ws, ws.mkl_ooc_mode, err_out)) return false;
        ws.resolved_linear_solver = resolved_linear_solver_name();
    }

    /* 1. Assemble exact quasistatic RHS (holding Phi = 0 for explicit coupled piezo saddle-point!) */
    std::vector<double> rhs;
    if (!cpu_hpc_assemble_quasistatic_rhs_with_piezo_mode(ws, m_mech, time_s, rhs, want_mixed_up, want_piezo)) {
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

    /* 2. Resolve exact active RBM nullspace of K_stat = K_FDM + K_rot(m) + K_shape(m) & check stability */
    const std::vector<std::vector<double>> *active_rbm_ptr = &ws.rbm.basis;
    std::vector<std::vector<double>> active_rbm_rot;
    std::vector<std::vector<double>> stiff_rbm;
    std::vector<double> stiff_eigs;

    if ((ws.include_rotation || ws.has_any_shape_rotation) && m_mech != nullptr && !ws.rbm.basis.empty()) {
        std::vector<double> elastic_action, action;
        size_t first = 0;
        for (const size_t end : ws.rbm.component_ends) {
            const size_t m_dim = end - first;
            std::vector<std::vector<double>> g_mat(m_dim, std::vector<double>(m_dim, 0.0));
            double scale = 0.0;
            for (size_t b = 0; b < m_dim; ++b) {
                const auto &column = ws.rbm.basis[first + b];
                if (!cpu_hpc_apply_stiffness_matvec_ex(ws, column, elastic_action, nullptr, 0.0, want_mixed_up) ||
                    !cpu_hpc_apply_stiffness_matvec_ex(ws, column, action, m_mech, 0.0, want_mixed_up)) {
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

    /* ========================================================================
     * PR 2 (v2.1) Pillar 3: Staggered Mixed u-p Saddle-Point Solve (mtype = -2)
     * with Right-Preconditioned Restarted GMRES(60) Refinement (NEVER SPD PCG!)
     * ======================================================================== */
    if (want_mixed_up) {
        const uint32_t n_u = static_cast<uint32_t>(n_u_);
        const uint32_t n_p = static_cast<uint32_t>(n_p_);
        const uint32_t n_tot = n_u + n_p;
        const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;

        std::vector<double> rhs_full(n_tot, 0.0);
        std::copy(rhs.begin(), rhs.end(), rhs_full.begin());

        /* Assemble pressure RHS: F_p = -alpha_p * B * u_D = +alpha_p * V_c * div_h(u_D) */
        for (uint32_t p = 0; p < n_p; ++p) {
            const uint64_t c = static_cast<uint64_t>(p_idx_to_cell_[p]);
            const uint32_t ix = static_cast<uint32_t>(c % nx);
            const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
            const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
            const auto &fxm = ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix];
            const auto &fxp = ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ixp];
            const auto &fym = ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix];
            const auto &fyp = ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iyp) * nx + ix];
            const auto &fzm = ws.faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix];
            const auto &fzp = ws.faces_z[(static_cast<uint64_t>(izp) * ny + iy) * nx + ix];
            const double uxm = fxm.is_dirichlet ? fxm.dirichlet_value : 0.0;
            const double uxp = fxp.is_dirichlet ? fxp.dirichlet_value : 0.0;
            const double uym = fym.is_dirichlet ? fym.dirichlet_value : 0.0;
            const double uyp = fyp.is_dirichlet ? fyp.dirichlet_value : 0.0;
            const double uzm = fzm.is_dirichlet ? fzm.dirichlet_value : 0.0;
            const double uzp = fzp.is_dirichlet ? fzp.dirichlet_value : 0.0;
            const double div_ud = (uxp - uxm) * ws.inv_dx +
                                  (uyp - uym) * ws.inv_dy +
                                  (uzp - uzm) * ws.inv_dz;
            rhs_full[n_u + p] = alpha_p_ * ws.vc * div_ud;
        }

        const double rhs_full_norm = std::sqrt(std::max(
            deterministic_tree_dot_f64(rhs_full.data(), rhs_full.data(), n_tot), 0.0));
        if (!std::isfinite(rhs_full_norm)) {
            err_out = "MklPardisoElasticSolver: non-finite mixed u-p equilibrium RHS";
            return false;
        }
        if (rhs_full_norm == 0.0) {
            std::vector<double> zero_u(n_u, 0.0);
            cpu_hpc_scatter_dof_to_u(ws, zero_u);
            ws.cell_pressure.assign(ws.n_cells, 0.0);
            ws.cell_pressure_valid = true;
            ws.last_residual_norm = 0.0;
            if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true)) {
                err_out = ws.last_error.empty() ? "MklPardisoElasticSolver::solve_elastic: energy eval failed" : ws.last_error;
                return false;
            }
            return true;
        }

        auto project_u_block = [&](std::vector<double> &v_full) {
            if (active_rbm_ptr->empty()) return;
            for (const auto &q : *active_rbm_ptr) {
                const double dp = deterministic_tree_dot_f64(q.data(), v_full.data(), n_u);
                if (dp == 0.0) continue;
                for (uint32_t d = 0; d < n_u; ++d) v_full[d] -= dp * q[d];
            }
        };

        std::vector<double> tmp_xu(n_u, 0.0), tmp_yu(n_u, 0.0);
        auto apply_saddle_matvec = [&](const std::vector<double> &in_full,
                                       std::vector<double> &out_full) -> bool {
            out_full.assign(n_tot, 0.0);
            std::copy(in_full.begin(), in_full.begin() + n_u, tmp_xu.begin());
            if (!cpu_hpc_apply_stiffness_matvec_ex(ws, tmp_xu, tmp_yu, m_mech, 0.0, /*use_c_red=*/true)) {
                err_out = ws.last_error.empty() ? "MklPardisoElasticSolver: mixed u-p matvec failed" : ws.last_error;
                return false;
            }
            std::copy(tmp_yu.begin(), tmp_yu.end(), out_full.begin());

            const double ax_w = alpha_p_ * ws.vc * ws.inv_dx;
            const double ay_w = alpha_p_ * ws.vc * ws.inv_dy;
            const double az_w = alpha_p_ * ws.vc * ws.inv_dz;
            const double ap2_vc = alpha_p_ * alpha_p_ * ws.vc;

            for (uint32_t p = 0; p < n_p; ++p) {
                const uint64_t c = static_cast<uint64_t>(p_idx_to_cell_[p]);
                const uint16_t mid = ws.material_id_mask[c];
                const double lam = ws.materials[mid].lambda_split;
                const uint32_t ix = static_cast<uint32_t>(c % nx);
                const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
                const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
                const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
                const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
                const int32_t fdofs[6] = {
                    ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix].dof_idx,
                    ws.faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ixp].dof_idx,
                    ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix].dof_idx,
                    ws.faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iyp) * nx + ix].dof_idx,
                    ws.faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dof_idx,
                    ws.faces_z[(static_cast<uint64_t>(izp) * ny + iy) * nx + ix].dof_idx,
                };
                const double bw[6] = { +ax_w, -ax_w, +ay_w, -ay_w, +az_w, -az_w };
                const double xp = in_full[n_u + p];
                double bp = 0.0;
                for (int k = 0; k < 6; ++k) {
                    const int32_t d = fdofs[k];
                    if (d >= 0) {
                        out_full[static_cast<uint32_t>(d)] += bw[k] * xp;
                        bp += bw[k] * in_full[static_cast<uint32_t>(d)];
                    }
                }
                out_full[n_u + p] = bp - (ap2_vc / lam) * xp;
            }
            return true;
        };

        auto apply_mixed_precond = [&](const std::vector<double> &in_full,
                                       std::vector<double> &out_full) -> bool {
            work_rhs_ = in_full;
            for (uint32_t d = 0; d < n_u; ++d) {
                if (pinned_flags_[d]) work_rhs_[d] = 0.0;
            }
            out_full.assign(n_tot, 0.0);
            if (!solve_csr(work_rhs_.data(), out_full.data(), err_out)) return false;
            for (size_t k = 0; k < stiff_rbm.size(); ++k) {
                const double proj = deterministic_tree_dot_f64(stiff_rbm[k].data(), in_full.data(), n_u);
                const double coeff = proj / stiff_eigs[k];
                for (uint32_t d = 0; d < n_u; ++d) out_full[d] += coeff * stiff_rbm[k][d];
            }
            project_u_block(out_full);
            return true;
        };

        /* 4. 1-shot PARDISO mtype=-2 direct solve (exact in 1 shot for isotropic/cubic/orthotropic!) */
        std::vector<double> x_full(n_tot, 0.0);
        if (!apply_mixed_precond(rhs_full, x_full)) return false;

        std::vector<double> ax_full(n_tot, 0.0);
        if (!apply_saddle_matvec(x_full, ax_full)) return false;
        std::vector<double> r_full(n_tot, 0.0);
        for (uint32_t i = 0; i < n_tot; ++i) r_full[i] = rhs_full[i] - ax_full[i];
        double res_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r_full.data(), r_full.data(), n_tot), 0.0));
        double rel_res = res_norm / rhs_full_norm;

        /* 5. Right-Preconditioned Restarted FGMRES(60) for rotated DeltaC_anis / K_rot / K_shape */
        const double requested_rtol = ws.elastic_rtol;
        const double target_rtol = std::min(requested_rtol, 1.0e-13);
        if (rel_res > target_rtol) {
            constexpr uint32_t kRestart = 60u;
            const uint32_t max_it = std::min<uint32_t>(std::max<uint32_t>(ws.elastic_max_iter, 256u), 1024u);
            uint32_t total_it = 0u;
            std::vector<std::vector<double>> V(kRestart + 1u);
            std::vector<std::vector<double>> Z(kRestart);
            std::vector<double> H((kRestart + 1u) * kRestart, 0.0);
            std::vector<double> cs(kRestart, 0.0), sn(kRestart, 0.0), g(kRestart + 1u, 0.0);
            std::vector<double> w(n_tot, 0.0);

            while (rel_res > target_rtol && total_it < max_it) {
                project_u_block(r_full);
                const double beta = std::sqrt(std::max(
                    deterministic_tree_dot_f64(r_full.data(), r_full.data(), n_tot), 0.0));
                if (!(beta > 0.0) || !std::isfinite(beta)) break;
                V[0].resize(n_tot);
                const double inv_beta = 1.0 / beta;
                for (uint32_t i = 0; i < n_tot; ++i) V[0][i] = r_full[i] * inv_beta;
                std::fill(H.begin(), H.end(), 0.0);
                std::fill(g.begin(), g.end(), 0.0);
                g[0] = beta;

                uint32_t j_done = 0u;
                for (uint32_t j = 0u; j < kRestart && total_it < max_it; ++j) {
                    ++total_it;
                    if (!apply_mixed_precond(V[j], Z[j])) return false;
                    if (!apply_saddle_matvec(Z[j], w)) return false;
                    project_u_block(w);

                    /* 2-pass Modified Gram-Schmidt for numerical orthogonality at high contrast */
                    for (int pass = 0; pass < 2; ++pass) {
                        for (uint32_t i = 0; i <= j; ++i) {
                            const double hij = deterministic_tree_dot_f64(V[i].data(), w.data(), n_tot);
                            H[i * kRestart + j] += hij;
                            for (uint32_t idx = 0; idx < n_tot; ++idx) w[idx] -= hij * V[i][idx];
                        }
                    }
                    const double h_next = std::sqrt(std::max(
                        deterministic_tree_dot_f64(w.data(), w.data(), n_tot), 0.0));
                    H[(j + 1u) * kRestart + j] = h_next;
                    V[j + 1u].resize(n_tot);
                    if (h_next > 1.0e-300) {
                        const double inv_h = 1.0 / h_next;
                        for (uint32_t idx = 0; idx < n_tot; ++idx) V[j + 1u][idx] = w[idx] * inv_h;
                    } else {
                        std::fill(V[j + 1u].begin(), V[j + 1u].end(), 0.0);
                    }

                    /* Apply previous Givens rotations to column j */
                    for (uint32_t i = 0; i < j; ++i) {
                        const double t0 = H[i * kRestart + j];
                        const double t1 = H[(i + 1u) * kRestart + j];
                        H[i * kRestart + j] = cs[i] * t0 + sn[i] * t1;
                        H[(i + 1u) * kRestart + j] = -sn[i] * t0 + cs[i] * t1;
                    }
                    const double a_jj = H[j * kRestart + j];
                    const double b_jj = H[(j + 1u) * kRestart + j];
                    const double r_rot = std::hypot(a_jj, b_jj);
                    if (r_rot > 1.0e-300) {
                        cs[j] = a_jj / r_rot;
                        sn[j] = b_jj / r_rot;
                    } else {
                        cs[j] = 1.0;
                        sn[j] = 0.0;
                    }
                    H[j * kRestart + j] = cs[j] * a_jj + sn[j] * b_jj;
                    H[(j + 1u) * kRestart + j] = 0.0;
                    const double gj = g[j];
                    g[j] = cs[j] * gj;
                    g[j + 1u] = -sn[j] * gj;

                    j_done = j + 1u;
                    if (std::fabs(g[j + 1u]) / rhs_full_norm <= target_rtol || h_next <= 1.0e-300) {
                        break;
                    }
                }

                /* Back-substitute upper triangular H(0..j_done-1, 0..j_done-1) * y = g */
                std::vector<double> y_g(j_done, 0.0);
                for (int i = static_cast<int>(j_done) - 1; i >= 0; --i) {
                    double s = g[static_cast<size_t>(i)];
                    for (uint32_t k = static_cast<uint32_t>(i) + 1u; k < j_done; ++k) {
                        s -= H[static_cast<size_t>(i) * kRestart + k] * y_g[k];
                    }
                    const double diag = H[static_cast<size_t>(i) * kRestart + static_cast<size_t>(i)];
                    y_g[static_cast<size_t>(i)] = (std::fabs(diag) > 1.0e-300) ? (s / diag) : 0.0;
                }
                for (uint32_t j = 0; j < j_done; ++j) {
                    const double yj = y_g[j];
                    for (uint32_t idx = 0; idx < n_tot; ++idx) x_full[idx] += yj * Z[j][idx];
                }
                project_u_block(x_full);

                /* True unpreconditioned residual certification */
                if (!apply_saddle_matvec(x_full, ax_full)) return false;
                for (uint32_t i = 0; i < n_tot; ++i) r_full[i] = rhs_full[i] - ax_full[i];
                res_norm = std::sqrt(std::max(
                    deterministic_tree_dot_f64(r_full.data(), r_full.data(), n_tot), 0.0));
                rel_res = res_norm / rhs_full_norm;
                if (j_done == 0u) break;
            }
        }

        if (!std::isfinite(rel_res) || rel_res > requested_rtol) {
            std::ostringstream oss;
            oss << "MklPardisoElasticSolver: mixed u-p saddle-point solve failed to converge: rel_res="
                << rel_res << " > elastic_rtol=" << requested_rtol;
            err_out = oss.str();
            return false;
        }

        /* Unscale pressure p_c = alpha_p * x_p[p] and scatter displacement */
        ws.cell_pressure.assign(ws.n_cells, 0.0);
        for (uint32_t p = 0; p < n_p; ++p) {
            ws.cell_pressure[static_cast<size_t>(p_idx_to_cell_[p])] = alpha_p_ * x_full[n_u + p];
        }
        ws.cell_pressure_valid = true;

        std::vector<double> x_u(x_full.begin(), x_full.begin() + n_u);
        cpu_hpc_scatter_dof_to_u(ws, x_u);
        ws.last_residual_norm = rel_res;
        out_rel_residual = rel_res;
        ws.forces_valid = false;
        if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true)) {
            err_out = ws.last_error.empty() ? "MklPardisoElasticSolver::solve_elastic: energy eval failed" : ws.last_error;
            return false;
        }
        return true;
    }

    /* ========================================================================
     * Track B1: Coupled Piezoelectric Symmetric Indefinite Saddle-Point Solve
     * (oneMKL PARDISO mtype = -2 + Right-Preconditioned Restarted FGMRES(60))
     * ======================================================================== */
    if (want_piezo) {
        const uint32_t n_u = static_cast<uint32_t>(n_u_);
        const uint32_t n_phi = static_cast<uint32_t>(n_phi_);
        const uint32_t n_tot = n_u + n_phi;

        std::vector<double> rhs_full(n_tot, 0.0);
        std::copy(rhs.begin(), rhs.end(), rhs_full.begin());

        /* Assemble electrostatic saddle RHS: -alpha_phi * (K_{phi,u} eps(u_D) + q_ext - r_Dir(t)) */
        std::vector<double> rhs_phi_raw(n_phi, 0.0);
        cpu_hpc_piezo_eval_given_phi(
            ws, ws.cell_eps_voigt.data(), nullptr, time_s, false, nullptr, rhs_phi_raw.data());
        for (uint32_t d = 0; d < n_phi; ++d) {
            rhs_full[n_u + d] = (ws.piezo.is_gauge_pinned[d] != 0u) ? 0.0 : (-alpha_phi_ * rhs_phi_raw[d]);
        }

        const double rhs_full_norm = std::sqrt(std::max(
            deterministic_tree_dot_f64(rhs_full.data(), rhs_full.data(), n_tot), 0.0));
        if (!std::isfinite(rhs_full_norm)) {
            err_out = "MklPardisoElasticSolver: non-finite coupled piezoelectric RHS";
            return false;
        }
        if (rhs_full_norm == 0.0) {
            std::vector<double> zero_u(n_u, 0.0);
            cpu_hpc_scatter_dof_to_u(ws, zero_u);
            ws.last_residual_norm = 0.0;
            if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true)) {
                err_out = ws.last_error.empty() ? "MklPardisoElasticSolver::solve_elastic: energy eval failed" : ws.last_error;
                return false;
            }
            return true;
        }

        auto project_u_block = [&](std::vector<double> &v_full) {
            if (active_rbm_ptr->empty()) return;
            for (const auto &q : *active_rbm_ptr) {
                const double dp = deterministic_tree_dot_f64(q.data(), v_full.data(), n_u);
                if (dp == 0.0) continue;
                for (uint32_t d = 0; d < n_u; ++d) v_full[d] -= dp * q[d];
            }
        };

        std::vector<double> tmp_xu(n_u, 0.0), tmp_yu(n_u, 0.0);
        std::vector<double> tmp_phi(n_phi, 0.0), tmp_gres(n_phi, 0.0);
        std::vector<double> tmp_sig_prev(6u * ws.n_cells, 0.0);
        std::vector<double> tmp_sig_cur(6u * ws.n_cells, 0.0);

        auto apply_piezo_saddle_matvec = [&](const std::vector<double> &in_full,
                                             std::vector<double> &out_full) -> bool {
            out_full.assign(n_tot, 0.0);
            std::copy(in_full.begin(), in_full.begin() + n_u, tmp_xu.begin());
            for (uint32_t d = 0; d < n_phi; ++d) {
                tmp_phi[d] = alpha_phi_ * in_full[n_u + d];
            }
            /* Initial piezo stress from Phi alone (eps = 0) */
            cpu_hpc_piezo_eval_given_phi(ws, nullptr, tmp_phi.data(), 0.0, true, tmp_sig_cur.data(), nullptr);
            if (!cpu_hpc_apply_stiffness_matvec_with_extra_stress(
                    ws, tmp_xu, tmp_sig_cur.data(), tmp_yu, m_mech, 0.0, false, /*skip_internal_piezo=*/true)) {
                err_out = ws.last_error.empty() ? "MklPardisoElasticSolver: piezo saddle matvec failed" : ws.last_error;
                return false;
            }
            /* Re-evaluate exact piezo stress including cell-local OpenCircuit C_oc * eps and exact Gauss row */
            for (int iter = 0; iter < 64; ++iter) {
                tmp_sig_prev.swap(tmp_sig_cur);
                cpu_hpc_piezo_eval_given_phi(
                    ws, ws.cell_eps_voigt.data(), tmp_phi.data(), 0.0, true,
                    tmp_sig_cur.data(), tmp_gres.data());
                double max_ds = 0.0, max_s = 0.0;
                for (size_t i = 0; i < tmp_sig_cur.size(); ++i) {
                    max_ds = std::max(max_ds, std::fabs(tmp_sig_cur[i] - tmp_sig_prev[i]));
                    max_s = std::max(max_s, std::fabs(tmp_sig_cur[i]));
                }
                if (max_ds <= 1.0e-15 * (max_s + 1.0e-18)) break;
                if (!cpu_hpc_apply_stiffness_matvec_with_extra_stress(
                        ws, tmp_xu, tmp_sig_cur.data(), tmp_yu, m_mech, 0.0, false, /*skip_internal_piezo=*/true)) {
                    err_out = ws.last_error.empty() ? "MklPardisoElasticSolver: piezo saddle matvec failed" : ws.last_error;
                    return false;
                }
            }
            std::copy(tmp_yu.begin(), tmp_yu.end(), out_full.begin());
            for (uint32_t d = 0; d < n_phi; ++d) {
                out_full[n_u + d] = (ws.piezo.is_gauge_pinned[d] != 0u)
                    ? (-alpha_phi_ * alpha_phi_ * in_full[n_u + d])
                    : (alpha_phi_ * tmp_gres[d]);
            }
            return true;
        };

        auto apply_piezo_precond = [&](const std::vector<double> &in_full,
                                       std::vector<double> &out_full) -> bool {
            work_rhs_ = in_full;
            for (uint32_t d = 0; d < n_u; ++d) {
                if (pinned_flags_[d]) work_rhs_[d] = 0.0;
            }
            out_full.assign(n_tot, 0.0);
            if (!solve_csr(work_rhs_.data(), out_full.data(), err_out)) return false;
            for (size_t k = 0; k < stiff_rbm.size(); ++k) {
                const double proj = deterministic_tree_dot_f64(stiff_rbm[k].data(), in_full.data(), n_u);
                const double coeff = proj / stiff_eigs[k];
                for (uint32_t d = 0; d < n_u; ++d) out_full[d] += coeff * stiff_rbm[k][d];
            }
            project_u_block(out_full);
            return true;
        };

        /* 1-shot PARDISO mtype=-2 direct solve (exact in 1 shot for G12.1 & non-ghost piezo problems!) */
        std::vector<double> x_full(n_tot, 0.0);
        if (!apply_piezo_precond(rhs_full, x_full)) return false;

        std::vector<double> ax_full(n_tot, 0.0);
        if (!apply_piezo_saddle_matvec(x_full, ax_full)) return false;
        std::vector<double> r_full(n_tot, 0.0);
        for (uint32_t i = 0; i < n_tot; ++i) r_full[i] = rhs_full[i] - ax_full[i];
        double res_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r_full.data(), r_full.data(), n_tot), 0.0));
        double rel_res = res_norm / rhs_full_norm;

        const double requested_rtol = ws.elastic_rtol;
        const double target_rtol = std::min(requested_rtol, 1.0e-13);
        if (rel_res > target_rtol) {
            constexpr uint32_t kRestart = 60u;
            const uint32_t max_it = std::min<uint32_t>(std::max<uint32_t>(ws.elastic_max_iter, 256u), 1024u);
            uint32_t total_it = 0u;
            std::vector<std::vector<double>> V(kRestart + 1u);
            std::vector<std::vector<double>> Z(kRestart);
            std::vector<double> H((kRestart + 1u) * kRestart, 0.0);
            std::vector<double> cs(kRestart, 0.0), sn(kRestart, 0.0), g(kRestart + 1u, 0.0);
            std::vector<double> w(n_tot, 0.0);

            while (rel_res > target_rtol && total_it < max_it) {
                project_u_block(r_full);
                const double beta = std::sqrt(std::max(
                    deterministic_tree_dot_f64(r_full.data(), r_full.data(), n_tot), 0.0));
                if (!(beta > 0.0) || !std::isfinite(beta)) break;
                V[0].resize(n_tot);
                const double inv_beta = 1.0 / beta;
                for (uint32_t i = 0; i < n_tot; ++i) V[0][i] = r_full[i] * inv_beta;
                std::fill(H.begin(), H.end(), 0.0);
                std::fill(g.begin(), g.end(), 0.0);
                g[0] = beta;

                uint32_t j_done = 0u;
                for (uint32_t j = 0u; j < kRestart && total_it < max_it; ++j) {
                    ++total_it;
                    if (!apply_piezo_precond(V[j], Z[j])) return false;
                    if (!apply_piezo_saddle_matvec(Z[j], w)) return false;
                    project_u_block(w);

                    for (int pass = 0; pass < 2; ++pass) {
                        for (uint32_t i = 0; i <= j; ++i) {
                            const double hij = deterministic_tree_dot_f64(V[i].data(), w.data(), n_tot);
                            H[i * kRestart + j] += hij;
                            for (uint32_t idx = 0; idx < n_tot; ++idx) w[idx] -= hij * V[i][idx];
                        }
                    }
                    const double h_next = std::sqrt(std::max(
                        deterministic_tree_dot_f64(w.data(), w.data(), n_tot), 0.0));
                    H[(j + 1u) * kRestart + j] = h_next;
                    V[j + 1u].resize(n_tot);
                    if (h_next > 1.0e-300) {
                        const double inv_h = 1.0 / h_next;
                        for (uint32_t idx = 0; idx < n_tot; ++idx) V[j + 1u][idx] = w[idx] * inv_h;
                    } else {
                        std::fill(V[j + 1u].begin(), V[j + 1u].end(), 0.0);
                    }

                    for (uint32_t i = 0; i < j; ++i) {
                        const double t0 = H[i * kRestart + j];
                        const double t1 = H[(i + 1u) * kRestart + j];
                        H[i * kRestart + j] = cs[i] * t0 + sn[i] * t1;
                        H[(i + 1u) * kRestart + j] = -sn[i] * t0 + cs[i] * t1;
                    }
                    const double a_jj = H[j * kRestart + j];
                    const double b_jj = H[(j + 1u) * kRestart + j];
                    const double r_rot = std::hypot(a_jj, b_jj);
                    if (r_rot > 1.0e-300) {
                        cs[j] = a_jj / r_rot;
                        sn[j] = b_jj / r_rot;
                    } else {
                        cs[j] = 1.0;
                        sn[j] = 0.0;
                    }
                    H[j * kRestart + j] = cs[j] * a_jj + sn[j] * b_jj;
                    H[(j + 1u) * kRestart + j] = 0.0;
                    const double gj = g[j];
                    g[j] = cs[j] * gj;
                    g[j + 1u] = -sn[j] * gj;

                    j_done = j + 1u;
                    if (std::fabs(g[j + 1u]) / rhs_full_norm <= target_rtol || h_next <= 1.0e-300) {
                        break;
                    }
                }

                std::vector<double> y_g(j_done, 0.0);
                for (int i = static_cast<int>(j_done) - 1; i >= 0; --i) {
                    double s = g[static_cast<size_t>(i)];
                    for (uint32_t k = static_cast<uint32_t>(i) + 1u; k < j_done; ++k) {
                        s -= H[static_cast<size_t>(i) * kRestart + k] * y_g[k];
                    }
                    const double diag = H[static_cast<size_t>(i) * kRestart + static_cast<size_t>(i)];
                    y_g[static_cast<size_t>(i)] = (std::fabs(diag) > 1.0e-300) ? (s / diag) : 0.0;
                }
                for (uint32_t j = 0; j < j_done; ++j) {
                    const double yj = y_g[j];
                    for (uint32_t idx = 0; idx < n_tot; ++idx) x_full[idx] += yj * Z[j][idx];
                }
                project_u_block(x_full);

                if (!apply_piezo_saddle_matvec(x_full, ax_full)) return false;
                for (uint32_t i = 0; i < n_tot; ++i) r_full[i] = rhs_full[i] - ax_full[i];
                res_norm = std::sqrt(std::max(
                    deterministic_tree_dot_f64(r_full.data(), r_full.data(), n_tot), 0.0));
                rel_res = res_norm / rhs_full_norm;
                if (j_done == 0u) break;
            }
        }

        if (!std::isfinite(rel_res) || rel_res > requested_rtol) {
            std::ostringstream oss;
            oss << "MklPardisoElasticSolver: coupled piezo saddle-point solve failed to converge: rel_res="
                << rel_res << " > elastic_rtol=" << requested_rtol;
            err_out = oss.str();
            return false;
        }

        std::vector<double> x_u(x_full.begin(), x_full.begin() + n_u);
        cpu_hpc_scatter_dof_to_u(ws, x_u);
        ws.last_residual_norm = rel_res;
        out_rel_residual = rel_res;
        ws.forces_valid = false;
        if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true)) {
            err_out = ws.last_error.empty() ? "MklPardisoElasticSolver::solve_elastic: energy eval failed" : ws.last_error;
            return false;
        }
        return true;
    }

    ws.cell_pressure_valid = false;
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
