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
#include <map>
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

MklPardisoElasticSolver::MklPardisoElasticSolver() {
    std::memset(pt_, 0, sizeof(pt_));
    std::memset(iparm_, 0, sizeof(iparm_));
}

MklPardisoElasticSolver::~MklPardisoElasticSolver() {
    release();
}

bool MklPardisoElasticSolver::configure_ooc_scratch(std::string &err_out) {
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

    const std::string data_prefix = ooc_temp_dir_ + "/pardiso_ooc_data";
    ooc_cfg_path_ = ooc_temp_dir_ + "/pardiso_ooc.cfg";
    {
        std::ofstream cfg(ooc_cfg_path_, std::ios::out | std::ios::trunc);
        if (!cfg.is_open()) {
            err_out = "mkl_pardiso_ooc: failed to write config " + ooc_cfg_path_;
            cleanup_ooc_scratch();
            return false;
        }
        cfg << "MKL_PARDISO_OOC_PATH = " << data_prefix << "\n";
        cfg << "MKL_PARDISO_OOC_MAX_CORE_SIZE = 16\n";
        cfg << "MKL_PARDISO_OOC_MAX_SWAP_SIZE = 0\n";
        cfg << "MKL_PARDISO_OOC_KEEP_FILE = 0\n";
    }
#if defined(__linux__)
    ::setenv("MKL_PARDISO_OOC_CFG_FILE", ooc_cfg_path_.c_str(), 1);
    ::setenv("MKL_PARDISO_OOC_PATH", data_prefix.c_str(), 1);
    ::setenv("MKL_PARDISO_OOC_KEEP_FILE", "0", 1);
#endif
    return true;
}

void MklPardisoElasticSolver::cleanup_ooc_scratch() {
    if (!ooc_temp_dir_.empty()) {
        std::error_code ec;
        std::filesystem::remove_all(ooc_temp_dir_, ec);
        ooc_temp_dir_.clear();
        ooc_cfg_path_.clear();
    }
}

void MklPardisoElasticSolver::release() {
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    if (factorized_ && n_ > 0) {
        long long int maxfct = 1, mnum = 1, mtype = static_cast<long long int>(mtype_);
        long long int phase = -1, n = static_cast<long long int>(n_), nrhs = 1, msglvl = 0, error = 0;
        long long int iparm_mkl[64];
        for (int i = 0; i < 64; ++i) iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
        std::vector<long long int> ia_mkl(ia_.begin(), ia_.end());
        std::vector<long long int> ja_mkl(ja_.begin(), ja_.end());
        double ddum = 0.0;
        long long int idum = 0;
        pardiso_64(pt_, &maxfct, &mnum, &mtype, &phase, &n,
                   values_.empty() ? static_cast<void *>(&ddum) : static_cast<void *>(values_.data()),
                   ia_mkl.data(), ja_mkl.data(), &idum, &nrhs, iparm_mkl, &msglvl,
                   &ddum, &ddum, &error);
    }
#endif
    std::memset(pt_, 0, sizeof(pt_));
    std::memset(iparm_, 0, sizeof(iparm_));
    factorized_ = false;
    n_ = 0;
    ia_.clear();
    ja_.clear();
    values_.clear();
    pinned_flags_.clear();
    work_rhs_.clear();
    work_sol_.clear();
    cleanup_ooc_scratch();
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
    release();
    if (n <= 0) {
        err_out = "MklPardisoElasticSolver::factorize_csr: n <= 0";
        return false;
    }
    if (ia.size() != static_cast<size_t>(n) + 1u) {
        err_out = "MklPardisoElasticSolver::factorize_csr: ia.size() != n + 1";
        return false;
    }
    const bool is_complex = (mtype == 6 || mtype == -4 || mtype == 13);
    const bool is_nonsym = (mtype == 11 || mtype == 13);
    const bool is_spd = (mtype == 2);
    const bool is_sym_indef = (mtype == -2 || mtype == 6 || mtype == -4);
    if (!is_spd && !is_sym_indef && !is_nonsym) {
        err_out = "MklPardisoElasticSolver::factorize_csr: unsupported mtype=" + std::to_string(mtype);
        return false;
    }
    if (ooc_mode != 0 && ooc_mode != 1 && ooc_mode != 2) {
        err_out = "MklPardisoElasticSolver::factorize_csr: invalid ooc_mode=" + std::to_string(ooc_mode);
        return false;
    }

    const size_t expected_vals = ja.size() * (is_complex ? 2u : 1u);
    if (values.size() != expected_vals) {
        err_out = "MklPardisoElasticSolver::factorize_csr: values size mismatch";
        return false;
    }

#if !defined(FULLMAG_WITH_MKL) || !FULLMAG_WITH_MKL
    err_out = "MklPardisoElasticSolver: libfullmag_fdm was built without Intel oneMKL support";
    return false;
#else
    /* Configure OOC scratch directory strictly under /tmp before calling pardiso_64! */
    if (ooc_mode == 1 || ooc_mode == 2) {
        if (!configure_ooc_scratch(err_out)) return false;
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
    values_ = values;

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
    std::vector<long long int> ia_mkl(ia_.begin(), ia_.end());
    std::vector<long long int> ja_mkl(ja_.begin(), ja_.end());

    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, error = 0, idum = 0;
    double ddum = 0.0;

    /* Phase 11: Symbolic analysis & METIS reordering */
    long long int phase = 11;
    pardiso_64(pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
               values_.data(), ia_mkl.data(), ja_mkl.data(), &idum, &nrhs,
               iparm_mkl, &msglvl, &ddum, &ddum, &error);
    if (error != 0) {
        err_out = "MklPardisoElasticSolver: pardiso_64 phase 11 (analysis) failed with error=" +
                  std::to_string(error) + " (mtype=" + std::to_string(mtype_) +
                  ", ooc=" + std::to_string(ooc_mode_) + ")";
        factorized_ = true;
        release();
        return false;
    }

    /* Phase 22: Numerical factorization */
    phase = 22;
    pardiso_64(pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
               values_.data(), ia_mkl.data(), ja_mkl.data(), &idum, &nrhs,
               iparm_mkl, &msglvl, &ddum, &ddum, &error);
    if (error != 0) {
        err_out = "MklPardisoElasticSolver: pardiso_64 phase 22 (factorize) failed with error=" +
                  std::to_string(error) + " (mtype=" + std::to_string(mtype_) +
                  ", ooc=" + std::to_string(ooc_mode_) + ")";
        factorized_ = true;
        release();
        return false;
    }

    for (int i = 0; i < 64; ++i) iparm_[i] = static_cast<int64_t>(iparm_mkl[i]);
    factorized_ = true;
    return true;
#endif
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
    std::vector<double> rhs_copy(rhs, rhs + vec_doubles);
    std::memset(sol, 0, vec_doubles * sizeof(double));

    long long int iparm_mkl[64];
    for (int i = 0; i < 64; ++i) iparm_mkl[i] = static_cast<long long int>(iparm_[i]);
    std::vector<long long int> ia_mkl(ia_.begin(), ia_.end());
    std::vector<long long int> ja_mkl(ja_.begin(), ja_.end());

    long long int maxfct = 1, mnum = 1;
    long long int mtype_mkl = static_cast<long long int>(mtype_);
    long long int phase = 33;
    long long int n_mkl = static_cast<long long int>(n_);
    long long int nrhs = 1, msglvl = 0, error = 0, idum = 0;

    pardiso_64(pt_, &maxfct, &mnum, &mtype_mkl, &phase, &n_mkl,
               values_.data(), ia_mkl.data(), ja_mkl.data(), &idum, &nrhs,
               iparm_mkl, &msglvl, rhs_copy.data(), sol, &error);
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

    /* 1. Assemble exact quasistatic RHS & project orthogonal to RBM nullspace */
    std::vector<double> rhs;
    cpu_hpc_assemble_quasistatic_rhs(ws, m_mech, time_s, rhs);
    cpu_hpc_rbm_project(ws, rhs);

    const double rhs_norm = std::sqrt(std::max(deterministic_tree_dot_f64(rhs.data(), rhs.data(), ws.n_dof), 0.0));
    if (rhs_norm <= 1.0e-300) {
        std::vector<double> zero_u(ws.n_dof, 0.0);
        cpu_hpc_scatter_dof_to_u(ws, zero_u);
        ws.last_residual_norm = 0.0;
        cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true);
        return true;
    }

    auto apply_precond = [&](const std::vector<double> &in_vec, std::vector<double> &out_vec) -> bool {
        work_rhs_ = in_vec;
        for (uint32_t d = 0; d < ws.n_dof; ++d) {
            if (pinned_flags_[d]) work_rhs_[d] = 0.0;
        }
        out_vec.assign(ws.n_dof, 0.0);
        if (!solve_csr(work_rhs_.data(), out_vec.data(), err_out)) return false;
        cpu_hpc_rbm_project(ws, out_vec);
        return true;
    };

    /* 2. Direct MKL PARDISO solve (exact in 1 shot for all orthotropic/isotropic/cubic systems!) */
    std::vector<double> x(ws.n_dof, 0.0);
    if (!apply_precond(rhs, x)) return false;

    /* 3. Verify true residual against exact full operator K_h (incl. rotated DeltaC_anis & ghost closure) */
    std::vector<double> kx(ws.n_dof, 0.0);
    cpu_hpc_apply_stiffness_matvec(ws, x, kx, 0.0);
    cpu_hpc_rbm_project(ws, kx);

    std::vector<double> r(ws.n_dof, 0.0);
    for (uint32_t d = 0; d < ws.n_dof; ++d) r[d] = rhs[d] - kx[d];
    double res_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), ws.n_dof), 0.0));
    double rel_res = res_norm / rhs_norm;

    /* 4. MKL-PARDISO-preconditioned projected PCG refinement when rotated anisotropy / ghost coupling differs from K_base */
    const double target_rtol = std::min(ws.elastic_rtol, 1.0e-13);
    if (rel_res > target_rtol) {
        std::vector<double> z(ws.n_dof, 0.0), p(ws.n_dof, 0.0), ap(ws.n_dof, 0.0);
        if (!apply_precond(r, z)) return false;
        p = z;
        double rz = deterministic_tree_dot_f64(r.data(), z.data(), ws.n_dof);
        const uint32_t max_it = std::min<uint32_t>(std::max<uint32_t>(ws.elastic_max_iter, 64u), 512u);
        for (uint32_t it = 0; it < max_it; ++it) {
            cpu_hpc_apply_stiffness_matvec(ws, p, ap, 0.0);
            cpu_hpc_rbm_project(ws, ap);
            const double pap = deterministic_tree_dot_f64(p.data(), ap.data(), ws.n_dof);
            if (!std::isfinite(pap) || pap <= 1.0e-300) break;
            const double alpha = rz / pap;
            for (uint32_t d = 0; d < ws.n_dof; ++d) {
                x[d] += alpha * p[d];
                r[d] -= alpha * ap[d];
            }
            cpu_hpc_rbm_project(ws, r);
            res_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), ws.n_dof), 0.0));
            rel_res = res_norm / rhs_norm;
            if (rel_res <= target_rtol) break;
            if (!apply_precond(r, z)) return false;
            const double rz_new = deterministic_tree_dot_f64(r.data(), z.data(), ws.n_dof);
            const double beta = (std::fabs(rz) > 1.0e-300) ? (rz_new / rz) : 0.0;
            for (uint32_t d = 0; d < ws.n_dof; ++d) p[d] = z[d] + beta * p[d];
            rz = rz_new;
        }
        cpu_hpc_rbm_project(ws, x);
    }

    cpu_hpc_scatter_dof_to_u(ws, x);
    ws.last_residual_norm = rel_res;
    out_rel_residual = rel_res;
    ws.forces_valid = false;
    cpu_hpc_eval_h_mel_and_energies(ws, m_mech, time_s, nullptr, true);
    return true;
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
