/*
 * mpi_halo_exchange.cpp — True Distributed 2D Column OpenMPI Decomposition
 * (Px x Py x 1) with Halo Width g in {1, 2}, Simultaneous 8-Neighbor Non-Blocking
 * Exchange (W, E, S, N walls + SW, SE, NW, NE corner pillars), 100% Communication/
 * Computation Overlap on Interior `[x0 + 2g, x1 - 2g) x [y0 + 2g, y1 - 2g)`,
 * Collar-Only Post-Wait Assembly (Zero Interior Recomputation), Distributed
 * 8-Neighbor-Slab Ghost Closure (Zero Full-Grid Clones / Zero Full-Grid Allreduce),
 * Exact Periodic-X/Y Wrapping, Full Physics Support, and Deterministic Rank-Ordered
 * Global Reductions (`03` §5.3).
 */

#include "elastodynamics_cpu.hpp"
#include <climits>

#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
#include <mpi.h>
#include "fullmag_mpi_consensus.hpp"
#endif

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
#include <omp.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <string>
#include <unordered_map>
#include <vector>

namespace fullmag {
namespace fdm {
namespace cpu {

namespace {

#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
bool g_mpi_initialized_by_fullmag = false;

bool env_indicates_mpi_launch() {
    return (std::getenv("OMPI_COMM_WORLD_SIZE") != nullptr) ||
           (std::getenv("PMI_SIZE") != nullptr) ||
           (std::getenv("PMIX_RANK") != nullptr) ||
           (std::getenv("FULLMAG_MPI_BATCH") != nullptr);
}

bool ensure_mpi_initialized_if_needed(bool force_init) {
    int inited = 0, finalized = 0;
    if (MPI_Initialized(&inited) != MPI_SUCCESS) return false;
    if (inited) {
        if (MPI_Finalized(&finalized) != MPI_SUCCESS || finalized) return false;
        int main_thread = 0;
        if (MPI_Is_thread_main(&main_thread) != MPI_SUCCESS || !main_thread) return false;
        int provided = MPI_THREAD_SINGLE;
        return MPI_Query_thread(&provided) == MPI_SUCCESS && provided >= MPI_THREAD_FUNNELED;
    }
    if (!force_init && !env_indicates_mpi_launch()) return false;
    int provided = MPI_THREAD_SINGLE;
    if (MPI_Init_thread(nullptr, nullptr, MPI_THREAD_FUNNELED, &provided) != MPI_SUCCESS) return false;
    g_mpi_initialized_by_fullmag = true;
    std::atexit([]() {
        int fin = 0;
        MPI_Finalized(&fin);
        if (!fin && g_mpi_initialized_by_fullmag) {
            MPI_Finalize();
        }
    });
    return provided >= MPI_THREAD_FUNNELED;
}
#endif

/* 8-neighbor direction table: W, E, S, N, SW, SE, NW, NE */
constexpr int kNbrDx[8] = {-1, +1,  0,  0, -1, +1, -1, +1};
constexpr int kNbrDy[8] = { 0,  0, -1, +1, -1, -1, +1, +1};
constexpr int kNbrOpp[8] = {1,  0,  3,  2,  7,  6,  5,  4};

struct SubdomainBox {
    uint32_t x0 = 0, x1 = 0; /* Owned global cell X range [x0, x1) */
    uint32_t y0 = 0, y1 = 0; /* Owned global cell Y range [y0, y1) */
    uint32_t fx_x1 = 0;      /* Owned fx face X upper bound (nx+1 on rightmost non-periodic rank) */
    uint32_t fy_y1 = 0;      /* Owned fy face Y upper bound (ny+1 on topmost non-periodic rank) */
    /* Strictly halo-independent interior `[x0 + 2g, x1 - 2g) x [y0 + 2g, y1 - 2g)` (`03` §5.3) */
    uint32_t int_x0 = 0, int_x1 = 0;
    uint32_t int_y0 = 0, int_y1 = 0;
    uint32_t int_fx_x1 = 0;
    uint32_t int_fy_y1 = 0;
    bool has_w = false, has_e = false, has_s = false, has_n = false;
};

SubdomainBox compute_subdomain_box(
    uint32_t nx, uint32_t ny,
    const int dims[3], const int coords[3],
    const uint8_t periodic[3], int g)
{
    SubdomainBox b{};
    const uint32_t px = static_cast<uint32_t>(std::max(dims[0], 1));
    const uint32_t py = static_cast<uint32_t>(std::max(dims[1], 1));
    const uint32_t cx = static_cast<uint32_t>(coords[0]);
    const uint32_t cy = static_cast<uint32_t>(coords[1]);

    b.x0 = static_cast<uint32_t>((static_cast<uint64_t>(nx) * cx) / px);
    b.x1 = static_cast<uint32_t>((static_cast<uint64_t>(nx) * (cx + 1u)) / px);
    b.y0 = static_cast<uint32_t>((static_cast<uint64_t>(ny) * cy) / py);
    b.y1 = static_cast<uint32_t>((static_cast<uint64_t>(ny) * (cy + 1u)) / py);
    b.fx_x1 = (cx + 1u == px && !periodic[0]) ? (nx + 1u) : b.x1;
    b.fy_y1 = (cy + 1u == py && !periodic[1]) ? (ny + 1u) : b.y1;

    const uint32_t gu = static_cast<uint32_t>(std::max(g, 0));
    const uint32_t margin = 2u * gu; /* `[x0 + 2g, x1 - 2g) x [y0 + 2g, y1 - 2g)` per 03 §5.3! */
    b.has_w = (px > 1u) && (cx > 0u || periodic[0]);
    b.has_e = (px > 1u) && (cx + 1u < px || periodic[0]);
    b.has_s = (py > 1u) && (cy > 0u || periodic[1]);
    b.has_n = (py > 1u) && (cy + 1u < py || periodic[1]);

    b.int_x0 = b.has_w ? std::min(b.x0 + margin, b.x1) : b.x0;
    b.int_x1 = b.has_e ? ((b.x1 > b.x0 + margin) ? (b.x1 - margin) : b.int_x0) : b.x1;
    b.int_y0 = b.has_s ? std::min(b.y0 + margin, b.y1) : b.y0;
    b.int_y1 = b.has_n ? ((b.y1 > b.y0 + margin) ? (b.y1 - margin) : b.int_y0) : b.y1;
    if (b.int_x1 < b.int_x0) b.int_x1 = b.int_x0;
    if (b.int_y1 < b.int_y0) b.int_y1 = b.int_y0;
    b.int_fx_x1 = b.has_e ? b.int_x1 : b.fx_x1;
    b.int_fy_y1 = b.has_n ? b.int_y1 : b.fy_y1;
    return b;
}

/* Exact cell/face slice rectangle sent to neighbor `d` (dx, dy) from box `src_box` */
void compute_halo_rect(
    const SubdomainBox &src_box, int d, uint32_t g,
    uint32_t &rx0, uint32_t &rx1, uint32_t &ry0, uint32_t &ry1,
    uint32_t &fx1_out, uint32_t &fy1_out)
{
    const int dx = kNbrDx[d];
    const int dy = kNbrDy[d];
    if (dx < 0) {
        rx0 = src_box.x0;
        rx1 = std::min(src_box.x0 + g, src_box.x1);
        fx1_out = (rx1 == src_box.x1) ? src_box.fx_x1 : rx1;
    } else if (dx > 0) {
        rx1 = src_box.x1;
        rx0 = (src_box.x1 > src_box.x0 + g) ? (src_box.x1 - g) : src_box.x0;
        fx1_out = src_box.fx_x1;
    } else {
        rx0 = src_box.x0;
        rx1 = src_box.x1;
        fx1_out = src_box.fx_x1;
    }

    if (dy < 0) {
        ry0 = src_box.y0;
        ry1 = std::min(src_box.y0 + g, src_box.y1);
        fy1_out = (ry1 == src_box.y1) ? src_box.fy_y1 : ry1;
    } else if (dy > 0) {
        ry1 = src_box.y1;
        ry0 = (src_box.y1 > src_box.y0 + g) ? (src_box.y1 - g) : src_box.y0;
        fy1_out = src_box.fy_y1;
    } else {
        ry0 = src_box.y0;
        ry1 = src_box.y1;
        fy1_out = src_box.fy_y1;
    }
}

#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
void pack_face_halo_rect(
    const CpuHpcWorkspace &ws,
    uint32_t rx0, uint32_t rx1, uint32_t ry0, uint32_t ry1,
    uint32_t fx1, uint32_t fy1,
    std::vector<double> &buf)
{
    const size_t n_ux = static_cast<size_t>(fx1 - rx0) * (ry1 - ry0) * ws.nz;
    const size_t n_uy = static_cast<size_t>(rx1 - rx0) * (fy1 - ry0) * ws.nz;
    const size_t n_uz = static_cast<size_t>(rx1 - rx0) * (ry1 - ry0) * ws.fz_nz;
    buf.resize(2u * (n_ux + n_uy + n_uz));
    size_t pos = 0;

    for (uint32_t iz = 0; iz < ws.nz; ++iz)
        for (uint32_t iy = ry0; iy < ry1; ++iy)
            for (uint32_t ix = rx0; ix < fx1; ++ix) {
                const uint64_t p = ws.dims.idx_fx_xyz(ix, iy, iz);
                buf[pos++] = ws.u.x[p];
                buf[pos++] = ws.v.x[p];
            }
    for (uint32_t iz = 0; iz < ws.nz; ++iz)
        for (uint32_t iy = ry0; iy < fy1; ++iy)
            for (uint32_t ix = rx0; ix < rx1; ++ix) {
                const uint64_t p = ws.dims.idx_fy_xyz(ix, iy, iz);
                buf[pos++] = ws.u.y[p];
                buf[pos++] = ws.v.y[p];
            }
    for (uint32_t iz = 0; iz < ws.fz_nz; ++iz)
        for (uint32_t iy = ry0; iy < ry1; ++iy)
            for (uint32_t ix = rx0; ix < rx1; ++ix) {
                const uint64_t p = ws.dims.idx_fz_xyz(ix, iy, iz);
                buf[pos++] = ws.u.z[p];
                buf[pos++] = ws.v.z[p];
            }
}

void unpack_face_halo_rect(
    CpuHpcWorkspace &ws,
    uint32_t rx0, uint32_t rx1, uint32_t ry0, uint32_t ry1,
    uint32_t fx1, uint32_t fy1,
    const std::vector<double> &buf)
{
    size_t pos = 0;
    for (uint32_t iz = 0; iz < ws.nz; ++iz)
        for (uint32_t iy = ry0; iy < ry1; ++iy)
            for (uint32_t ix = rx0; ix < fx1; ++ix) {
                const uint64_t p = ws.dims.idx_fx_xyz(ix, iy, iz);
                ws.u.x[p] = buf[pos++];
                ws.v.x[p] = buf[pos++];
            }
    for (uint32_t iz = 0; iz < ws.nz; ++iz)
        for (uint32_t iy = ry0; iy < fy1; ++iy)
            for (uint32_t ix = rx0; ix < rx1; ++ix) {
                const uint64_t p = ws.dims.idx_fy_xyz(ix, iy, iz);
                ws.u.y[p] = buf[pos++];
                ws.v.y[p] = buf[pos++];
            }
    for (uint32_t iz = 0; iz < ws.fz_nz; ++iz)
        for (uint32_t iy = ry0; iy < ry1; ++iy)
            for (uint32_t ix = rx0; ix < rx1; ++ix) {
                const uint64_t p = ws.dims.idx_fz_xyz(ix, iy, iz);
                ws.u.z[p] = buf[pos++];
                ws.v.z[p] = buf[pos++];
            }
}

/* Deterministic Philox/SplitMix thermal impulse matching cpu_hpc_workspace.cpp 1-to-1 */
inline double mpi_thermal_impulse(
    bool active, double temp_k, uint64_t seed,
    uint32_t step_id, uint32_t half_id, uint64_t global_face_id,
    double rayleigh_gamma, double mass, double dt_sub)
{
    if (!active || temp_k <= 0.0 || rayleigh_gamma <= 0.0 || mass <= 0.0 || dt_sub <= 0.0) return 0.0;
    auto splitmix64 = [](uint64_t x) -> uint64_t {
        x += 0x9e3779b97f4a7c15ULL;
        x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ULL;
        x = (x ^ (x >> 27)) * 0x94d049bb133111ebULL;
        return x ^ (x >> 31);
    };
    const uint64_t key = seed ^ (static_cast<uint64_t>(step_id) << 33) ^
                         (static_cast<uint64_t>(half_id) << 1) ^ (global_face_id * 0x9e3779b97f4a7c15ULL);
    const uint64_t r1 = splitmix64(key);
    const uint64_t r2 = splitmix64(key ^ 0xd1b54a32d192ed03ULL);
    constexpr double inv53 = 1.0 / 9007199254740992.0;
    const double u1 = std::max((static_cast<double>(r1 >> 11) + 0.5) * inv53, 1.0e-16);
    const double u2 = (static_cast<double>(r2 >> 11) + 0.5) * inv53;
    const double z = std::sqrt(-2.0 * std::log(u1)) * std::cos(2.0 * kPi * u2);
    const double sigma_v = std::sqrt((kBoltzmann * temp_k * rayleigh_gamma * dt_sub) / mass);
    return sigma_v * z;
}

inline void lk_tangential_tractions_mpi(
    const CpuEdgeInfo &e,
    const CpuPaddedDims &dims,
    const double *vx, const double *vy, const double *vz,
    double &tp_out, double &tq_out)
{
    tp_out = 0.0;
    tq_out = 0.0;
    if (vx == nullptr || vy == nullptr || vz == nullptr || e.volume <= 0.0) return;
    const uint8_t p = (e.family == kEdgeYz) ? 1u : 0u;
    const uint8_t q = (e.family == kEdgeXy) ? 1u : 2u;
    const double inv_dp = (p == 0u) ? dims.inv_dx : ((p == 1u) ? dims.inv_dy : dims.inv_dz);
    const double inv_dq = (q == 0u) ? dims.inv_dx : ((q == 1u) ? dims.inv_dy : dims.inv_dz);
    if (e.impedance_p > 0.0) {
        const int32_t fp = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
        if (fp >= 0) {
            const double area_q = 2.0 * e.volume * inv_dq;
            if (area_q > 0.0) tp_out = -(e.impedance_p / area_q) * dims.read_u(p, fp, vx, vy, vz);
        }
    }
    if (e.impedance_q > 0.0) {
        const int32_t fq = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
        if (fq >= 0) {
            const double area_p = 2.0 * e.volume * inv_dp;
            if (area_p > 0.0) tq_out = -(e.impedance_q / area_p) * dims.read_u(q, fq, vx, vy, vz);
        }
    }
}

inline bool can_use_bdf2_mpi(const CpuHpcWorkspace &ws, double dt_step) {
    if (ws.bdf2_valid_steps < 1u || ws.bdf2_last_dt <= 0.0 || dt_step <= 0.0) return false;
    return std::fabs(dt_step - ws.bdf2_last_dt) <= 1.0e-12 * std::max(dt_step, ws.bdf2_last_dt);
}

/* Helper: evaluate edge strain & rotation at a single edge using padded (ux, uy, uz) & ghost_eps */
inline void eval_edge_kin_at(
    const CpuHpcWorkspace &ws,
    uint8_t fam, uint64_t ei,
    const double *ux, const double *uy, const double *uz,
    const double *ghost_eps,
    bool hom_dir,
    double &eps_out, double *omg_out)
{
    const auto &e = ws.edges[fam][ei];
    eps_out = 0.0;
    if (omg_out) *omg_out = 0.0;
    if (e.kind == kEdgeAir) return;

    double g1 = 0.0, g2 = 0.0;
    edge_known_gammas_cpu(e, ws.dims, ux, uy, uz, hom_dir, g1, g2);
    if (e.kind == kEdgeGhostQ) {
        const double ep = (e.ghost_idx >= 0 && ghost_eps != nullptr) ? ghost_eps[e.ghost_idx] : 0.0;
        eps_out = ep;
        if (omg_out) *omg_out = ep - g2;
    } else if (e.kind == kEdgeGhostP) {
        const double ep = (e.ghost_idx >= 0 && ghost_eps != nullptr) ? ghost_eps[e.ghost_idx] : 0.0;
        eps_out = ep;
        if (omg_out) *omg_out = g1 - ep;
    } else if (e.kind == kEdgeCornerBothFree) {
        const double ep = (e.ghost_idx >= 0 && ghost_eps != nullptr) ? ghost_eps[e.ghost_idx] : 0.0;
        eps_out = ep;
        if (omg_out) {
            if (e.opp_edge_idx >= 0) {
                double dummy_e = 0.0;
                eval_edge_kin_at(ws, fam, static_cast<uint64_t>(e.opp_edge_idx), ux, uy, uz, ghost_eps, hom_dir, dummy_e, omg_out);
            } else {
                *omg_out = 0.0;
            }
        }
    } else {
        eps_out = 0.5 * (g1 + g2);
        if (omg_out) *omg_out = 0.5 * (g1 - g2);
    }
}

/* Helper: evaluate full cell strains, strain-rates, rotations, and stresses at a single cell `c` */
inline void eval_cell_stress_at(
    const CpuHpcWorkspace &ws,
    uint64_t c,
    const double *ux, const double *uy, const double *uz,
    const double *vx, const double *vy, const double *vz,
    const double *ghost_eps,
    const double *ghost_edot,
    const double *m_mech,
    bool use_visc,
    bool linear_hom,
    bool include_static_loads,
    bool has_cell_drive,
    bool need_rot,
    double out_sigma_norm[3],
    double out_anis_shear[3],
    double out_mel_rot[3],
    const double *dm_dt = nullptr,
    bool eval_barnett = false)
{
    out_sigma_norm[0] = out_sigma_norm[1] = out_sigma_norm[2] = 0.0;
    out_anis_shear[0] = out_anis_shear[1] = out_anis_shear[2] = 0.0;
    out_mel_rot[0] = out_mel_rot[1] = out_mel_rot[2] = 0.0;
    const uint16_t mid = ws.material_id_mask[c];
    if (mid == 0u) return;

    const auto &mat = ws.materials[mid];
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t ix = static_cast<uint32_t>(c % nx);
    const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
    const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
    const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
    const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
    const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;

    auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix; };
    auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_; };
    auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };

    const double exx = (ux[ws.dims.idx_fx_xyz(ixp, iy, iz)] - ux[ws.dims.idx_fx_xyz(ix, iy, iz)]) * ws.inv_dx;
    const double eyy = (uy[ws.dims.idx_fy_xyz(ix, iyp, iz)] - uy[ws.dims.idx_fy_xyz(ix, iy, iz)]) * ws.inv_dy;
    const double ezz = ws.plane_stress_2d ? 0.0
        : (uz[ws.dims.idx_fz_xyz(ix, iy, izp)] - uz[ws.dims.idx_fz_xyz(ix, iy, iz)]) * ws.inv_dz;

    double g_xy = 0.0, g_yz = 0.0, g_xz = 0.0;
    double om_xy = 0.0, om_yz = 0.0, om_xz = 0.0;
    const uint64_t xy_ids[4] = {e_xy(ix, iy), e_xy(ixp, iy), e_xy(ix, iyp), e_xy(ixp, iyp)};
    for (int k = 0; k < 4; ++k) {
        double ep = 0.0, om = 0.0;
        eval_edge_kin_at(ws, kEdgeXy, xy_ids[k], ux, uy, uz, ghost_eps, linear_hom, ep, need_rot ? &om : nullptr);
        g_xy += 0.5 * ep;
        om_xy += 0.25 * om;
    }
    if (!ws.plane_stress_2d) {
        const uint64_t yz_ids[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
        const uint64_t xz_ids[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
        for (int k = 0; k < 4; ++k) {
            double ep = 0.0, om = 0.0;
            eval_edge_kin_at(ws, kEdgeYz, yz_ids[k], ux, uy, uz, ghost_eps, linear_hom, ep, need_rot ? &om : nullptr);
            g_yz += 0.5 * ep;
            om_yz += 0.25 * om;
            eval_edge_kin_at(ws, kEdgeXz, xz_ids[k], ux, uy, uz, ghost_eps, linear_hom, ep, need_rot ? &om : nullptr);
            g_xz += 0.5 * ep;
            om_xz += 0.25 * om;
        }
    }
    const double e[6] = {exx, eyy, ezz, g_yz, g_xz, g_xy};

    double ed[6]{};
    const bool eval_visc = use_visc && mat.has_kv && (vx != nullptr);
    if (eval_visc) {
        ed[0] = (vx[ws.dims.idx_fx_xyz(ixp, iy, iz)] - vx[ws.dims.idx_fx_xyz(ix, iy, iz)]) * ws.inv_dx;
        ed[1] = (vy[ws.dims.idx_fy_xyz(ix, iyp, iz)] - vy[ws.dims.idx_fy_xyz(ix, iy, iz)]) * ws.inv_dy;
        ed[2] = ws.plane_stress_2d ? 0.0
            : (vz[ws.dims.idx_fz_xyz(ix, iy, izp)] - vz[ws.dims.idx_fz_xyz(ix, iy, iz)]) * ws.inv_dz;
        for (int k = 0; k < 4; ++k) {
            double ep = 0.0;
            eval_edge_kin_at(ws, kEdgeXy, xy_ids[k], vx, vy, vz, ghost_edot, true, ep, nullptr);
            ed[5] += 0.5 * ep;
        }
        if (!ws.plane_stress_2d) {
            const uint64_t yz_ids[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
            const uint64_t xz_ids[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
            for (int k = 0; k < 4; ++k) {
                double ep = 0.0;
                eval_edge_kin_at(ws, kEdgeYz, yz_ids[k], vx, vy, vz, ghost_edot, true, ep, nullptr);
                ed[3] += 0.5 * ep;
                eval_edge_kin_at(ws, kEdgeXz, xz_ids[k], vx, vy, vz, ghost_edot, true, ep, nullptr);
                ed[4] += 0.5 * ep;
            }
        }
    }

    double p_src[6]{};
    if (!linear_hom) {
        if (m_mech != nullptr) {
            magnetic_cell_stress(mat, ws.magnetic_quadrature(), c, m_mech, p_src);
        }
        if (has_cell_drive && !ws.cell_drive_stress.empty()) {
            for (int k = 0; k < 6; ++k) p_src[k] += ws.cell_drive_stress[6u * c + k];
        }
        if (include_static_loads && !ws.static_cell_stress_voigt.empty()) {
            for (int k = 0; k < 6; ++k) p_src[k] += ws.static_cell_stress_voigt[6u * c + k];
        }
    }

    double sr_shape[3]{};
    if (mat.include_shape_rotation && m_mech != nullptr) {
        const double om_loc[3] = {om_yz, om_xz, om_xy};
        double e_sh_dummy = 0.0, ss_shape[6]{};
        eval_shape_rotation_cell_cpu(
            mat, ws.magnetic_quadrature(), c, m_mech, e, om_loc, linear_hom,
            e_sh_dummy, ss_shape, sr_shape);
        for (int k = 0; k < 6; ++k) p_src[k] += ss_shape[k];
        for (int k = 0; k < 3; ++k) out_mel_rot[k] += sr_shape[k];
    }

    if (need_rot && mat.include_rotation && m_mech != nullptr) {
        const double om[3] = {om_yz, om_xz, om_xy};
        double sr[3]{};
        magnetic_cell_rotation(mat, ws.magnetic_quadrature(), c, m_mech, om, sr);
        if (linear_hom) {
            const double om0[3] = {0.0, 0.0, 0.0};
            double sr0[3]{};
            magnetic_cell_rotation(mat, ws.magnetic_quadrature(), c, m_mech, om0, sr0);
            for (int k = 0; k < 3; ++k) out_mel_rot[k] += sr[k] - sr0[k];
        } else {
            for (int k = 0; k < 3; ++k) out_mel_rot[k] += sr[k];
        }
    }

    if (eval_barnett && !linear_hom && mat.include_barnett && m_mech != nullptr && vx != nullptr) {
        double dot_om_xy = 0.0, dot_om_yz = 0.0, dot_om_xz = 0.0;
        for (int k = 0; k < 4; ++k) {
            double ep = 0.0, om = 0.0;
            eval_edge_kin_at(ws, kEdgeXy, xy_ids[k], vx, vy, vz, nullptr, true, ep, &om);
            dot_om_xy += 0.25 * om;
        }
        if (!ws.plane_stress_2d) {
            const uint64_t yz_ids[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
            const uint64_t xz_ids[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
            for (int k = 0; k < 4; ++k) {
                double ep = 0.0, om = 0.0;
                eval_edge_kin_at(ws, kEdgeYz, yz_ids[k], vx, vy, vz, nullptr, true, ep, &om);
                dot_om_yz += 0.25 * om;
                eval_edge_kin_at(ws, kEdgeXz, xz_ids[k], vx, vy, vz, nullptr, true, ep, &om);
                dot_om_xz += 0.25 * om;
            }
        }
        const double om_lat[3] = {-dot_om_yz, +dot_om_xz, -dot_om_xy};
        double sig_edh[3]{};
        eval_barnett_edh_cell_cpu(mat, ws.magnetic_quadrature(), c, m_mech, dm_dt, om_lat, sig_edh);
        for (int k = 0; k < 3; ++k) out_mel_rot[k] += sig_edh[k];
    }

    const double th = ws.theta_cell[c];
    if (ws.plane_stress_2d) {
        const double ea[3] = {e[0], e[1], e[5]};
        const double eda[3] = {ed[0], ed[1], ed[5]};
        double sa[3] = {p_src[0], p_src[1], p_src[5]};
        double inv_soo[3]{};
        if (!linear_hom) {
            const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
        }
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                if (i == 2 && j == 2) continue; /* C_66 on edges */
                const double w = (i == 2 || j == 2) ? th : 1.0;
                sa[i] += w * mat.ps2d_c_in_eff[i][j] * ea[j];
            }
            if (!linear_hom) {
                double corr = 0.0;
                for (int j = 0; j < 3; ++j) corr += mat.ps2d_c_io[i][j] * inv_soo[j];
                sa[i] -= corr;
            }
            if (eval_visc) {
                for (int j = 0; j < 3; ++j) {
                    if (i == 2 && j == 2) continue;
                    const double w = (i == 2 || j == 2) ? th : 1.0;
                    sa[i] += w * mat.ps2d_eta_in_eff[i][j] * eda[j];
                }
            }
        }
        out_sigma_norm[0] = sa[0];
        out_sigma_norm[1] = sa[1];
        out_sigma_norm[2] = 0.0;
        out_anis_shear[0] = 0.0;
        out_anis_shear[1] = 0.0;
        out_anis_shear[2] = sa[2];
    } else {
        for (int a = 0; a < 3; ++a) {
            double sn = p_src[a];
            for (int j = 0; j < 3; ++j) sn += mat.c_voigt[a][j] * e[j];
            if (mat.has_aniso_coupling) {
                for (int j = 3; j < 6; ++j) sn += th * mat.delta_c_anis[a][j] * e[j];
            }
            if (eval_visc) {
                for (int j = 0; j < 3; ++j) sn += mat.eta_voigt[a][j] * ed[j];
                if (mat.has_aniso_kv) {
                    for (int j = 3; j < 6; ++j) sn += th * mat.delta_eta_anis[a][j] * ed[j];
                }
            }
            out_sigma_norm[a] = sn;

            double sh = p_src[a + 3];
            if (mat.has_aniso_coupling) {
                double sum = 0.0;
                for (int j = 0; j < 6; ++j) sum += mat.delta_c_anis[a + 3][j] * e[j];
                sh += th * sum;
            }
            if (eval_visc && mat.has_aniso_kv) {
                double sum = 0.0;
                for (int j = 0; j < 6; ++j) sum += mat.delta_eta_anis[a + 3][j] * ed[j];
                sh += th * sum;
            }
            out_anis_shear[a] = sh;
        }
    }
}

/* Evaluate exact Virieux nodal forces strictly on a target box with optional interior-skip
 * (for collar-only post-MPI_Waitall pass!) and exact periodic-X/Y wrapped local indexing! */
struct SkipRegion {
    bool active = false;
    uint32_t x0 = 0, x1 = 0, y0 = 0, y1 = 0;
    uint32_t fx_x1 = 0, fy_y1 = 0;
    uint32_t z0 = 0, z1 = 0;
    uint32_t fz_z1 = 0;
};

void eval_subdomain_region_forces(
    const CpuHpcWorkspace &ws,
    const double *m_mech,
    uint32_t cx_lo, uint32_t cx_hi,
    uint32_t cy_lo, uint32_t cy_hi,
    uint32_t cz_lo, uint32_t cz_hi,
    uint32_t fx_lo, uint32_t fx_hi, uint32_t fxy_lo, uint32_t fxy_hi,
    uint32_t fy_lo, uint32_t fy_hi, uint32_t fyx_lo, uint32_t fyx_hi,
    uint32_t fzx_lo, uint32_t fzx_hi, uint32_t fzy_lo, uint32_t fzy_hi, uint32_t fzz_lo, uint32_t fzz_hi,
    const std::vector<double> &ghost_eps,
    const std::vector<double> *ghost_edot,
    bool use_visc,
    const SkipRegion &skip,
    std::vector<double> &loc_sigma_norm,
    std::vector<double> &loc_anis_shear,
    std::vector<double> &loc_mel_rot,
    std::vector<double> &fx_out,
    std::vector<double> &fy_out,
    std::vector<double> &fz_out,
    const double *dm_dt = nullptr)
{
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const int32_t pad = 1; /* Exact 1-cell neighborhood around target faces */

    int32_t sx0 = static_cast<int32_t>(cx_lo) - pad;
    int32_t sx1 = static_cast<int32_t>(cx_hi) + pad;
    if (!ws.periodic[0]) {
        sx0 = std::max<int32_t>(sx0, 0);
        sx1 = std::min<int32_t>(sx1, static_cast<int32_t>(nx));
    } else if (sx1 - sx0 >= static_cast<int32_t>(nx)) {
        sx0 = 0;
        sx1 = static_cast<int32_t>(nx);
    }

    int32_t sy0 = static_cast<int32_t>(cy_lo) - pad;
    int32_t sy1 = static_cast<int32_t>(cy_hi) + pad;
    if (!ws.periodic[1]) {
        sy0 = std::max<int32_t>(sy0, 0);
        sy1 = std::min<int32_t>(sy1, static_cast<int32_t>(ny));
    } else if (sy1 - sy0 >= static_cast<int32_t>(ny)) {
        sy0 = 0;
        sy1 = static_cast<int32_t>(ny);
    }

    const uint32_t loc_nx = static_cast<uint32_t>(std::max<int32_t>(sx1 - sx0, 0));
    const uint32_t loc_ny = static_cast<uint32_t>(std::max<int32_t>(sy1 - sy0, 0));
    if (loc_nx == 0u || loc_ny == 0u) return;

    const bool eval_barnett = ws.has_any_barnett &&
                              (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) &&
                              (m_mech != nullptr);
    const bool need_rot = (ws.include_rotation || ws.has_any_shape_rotation || eval_barnett) &&
                          (m_mech != nullptr);
    const bool has_cell_drv = !ws.drives.cell_entries.empty();
    const bool has_ghost_drv = !ws.drives.ghost_entries.empty();
    const double *g_edot_ptr = (use_visc && ghost_edot != nullptr && !ghost_edot->empty())
                               ? ghost_edot->data() : nullptr;

    /* Reuse caller-owned persistent buffers (ZERO per-step heap allocations!) */
    const size_t need_sz = static_cast<size_t>(loc_nx) * loc_ny * nz * 3u;
    if (loc_sigma_norm.size() < need_sz) loc_sigma_norm.resize(need_sz, 0.0);
    if (loc_anis_shear.size() < need_sz) loc_anis_shear.resize(need_sz, 0.0);
    if (need_rot && loc_mel_rot.size() < need_sz) loc_mel_rot.resize(need_sz, 0.0);

    auto wrap_global_x = [&](int32_t x_signed) -> uint32_t {
        int32_t r = x_signed % static_cast<int32_t>(nx);
        if (r < 0) r += static_cast<int32_t>(nx);
        return static_cast<uint32_t>(r);
    };
    auto wrap_global_y = [&](int32_t y_signed) -> uint32_t {
        int32_t r = y_signed % static_cast<int32_t>(ny);
        if (r < 0) r += static_cast<int32_t>(ny);
        return static_cast<uint32_t>(r);
    };
    auto loc_cell_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> size_t {
        int32_t ox = static_cast<int32_t>(ix) - sx0;
        if (ws.periodic[0]) {
            if (ox < 0) ox += static_cast<int32_t>(nx);
            else if (ox >= static_cast<int32_t>(loc_nx)) ox -= static_cast<int32_t>(nx);
        }
        int32_t oy = static_cast<int32_t>(iy) - sy0;
        if (ws.periodic[1]) {
            if (oy < 0) oy += static_cast<int32_t>(ny);
            else if (oy >= static_cast<int32_t>(loc_ny)) oy -= static_cast<int32_t>(ny);
        }
        return (static_cast<size_t>(iz) * loc_ny + static_cast<size_t>(oy)) * loc_nx + static_cast<size_t>(ox);
    };

    /* Compute local cell stresses ONLY for cells needed by non-skipped faces! */
    const uint32_t z_cell_lo = (cz_lo > 0u) ? (cz_lo - 1u) : 0u;
    const uint32_t z_cell_hi = std::min(cz_hi + 1u, nz);
    const bool z_full = (ws.periodic[2] != 0u) || (z_cell_lo == 0u && z_cell_hi == nz);
    const uint32_t eval_z0 = z_full ? 0u : z_cell_lo;
    const uint32_t eval_z1 = z_full ? nz : z_cell_hi;

    /* Deep-interior cell skip optimization when evaluating collar only! */
    const bool can_skip_deep_cells =
        skip.active && !need_rot &&
        (skip.x1 > skip.x0 + 2u) && (skip.y1 > skip.y0 + 2u) &&
        (skip.z0 == 0u && skip.z1 == nz);

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for collapse(2) schedule(static)
#endif
    for (uint32_t iz = eval_z0; iz < eval_z1; ++iz) {
        for (uint32_t ly = 0; ly < loc_ny; ++ly) {
            const uint32_t iy = wrap_global_y(sy0 + static_cast<int32_t>(ly));
            for (uint32_t lx = 0; lx < loc_nx; ++lx) {
                const uint32_t ix = wrap_global_x(sx0 + static_cast<int32_t>(lx));
                if (can_skip_deep_cells &&
                    ix >= skip.x0 + 1u && ix + 1u < skip.x1 &&
                    iy >= skip.y0 + 1u && iy + 1u < skip.y1) {
                    continue;
                }
                const size_t lc = (static_cast<size_t>(iz) * loc_ny + ly) * loc_nx + lx;
                const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                if (ws.material_id_mask[c] == 0u) {
                    loc_sigma_norm[3u * lc + 0u] = 0.0;
                    loc_sigma_norm[3u * lc + 1u] = 0.0;
                    loc_sigma_norm[3u * lc + 2u] = 0.0;
                    loc_anis_shear[3u * lc + 0u] = 0.0;
                    loc_anis_shear[3u * lc + 1u] = 0.0;
                    loc_anis_shear[3u * lc + 2u] = 0.0;
                    if (need_rot) {
                        loc_mel_rot[3u * lc + 0u] = 0.0;
                        loc_mel_rot[3u * lc + 1u] = 0.0;
                        loc_mel_rot[3u * lc + 2u] = 0.0;
                    }
                    continue;
                }
                double sn[3]{}, sh[3]{}, sr[3]{};
                eval_cell_stress_at(
                    ws, c,
                    ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                    (use_visc || eval_barnett) ? ws.v.x.data() : nullptr,
                    (use_visc || eval_barnett) ? ws.v.y.data() : nullptr,
                    (use_visc || eval_barnett) ? ws.v.z.data() : nullptr,
                    ghost_eps.empty() ? nullptr : ghost_eps.data(),
                    g_edot_ptr, m_mech, use_visc, false, true, has_cell_drv, need_rot,
                    sn, sh, sr, dm_dt, eval_barnett);
                loc_sigma_norm[3u * lc + 0u] = sn[0];
                loc_sigma_norm[3u * lc + 1u] = sn[1];
                loc_sigma_norm[3u * lc + 2u] = sn[2];
                loc_anis_shear[3u * lc + 0u] = sh[0];
                loc_anis_shear[3u * lc + 1u] = sh[1];
                loc_anis_shear[3u * lc + 2u] = sh[2];
                if (need_rot) {
                    loc_mel_rot[3u * lc + 0u] = sr[0];
                    loc_mel_rot[3u * lc + 1u] = sr[1];
                    loc_mel_rot[3u * lc + 2u] = sr[2];
                }
            }
        }
    }

    auto read_loc_norm = [&](int32_t c, int ax) -> double {
        if (c < 0) return 0.0;
        const uint32_t ix = static_cast<uint32_t>(static_cast<uint64_t>(c) % nx);
        const uint32_t iy = static_cast<uint32_t>((static_cast<uint64_t>(c) / nx) % ny);
        const uint32_t iz = static_cast<uint32_t>(static_cast<uint64_t>(c) / (static_cast<uint64_t>(nx) * ny));
        return loc_sigma_norm[3u * loc_cell_idx(ix, iy, iz) + ax];
    };
    auto eval_edge_stresses_at = [&](uint8_t fam, int32_t ei, double &s_sym_out, double &s_rot_out) {
        s_sym_out = 0.0;
        s_rot_out = 0.0;
        const auto &e = ws.edges[fam][ei];
        if (e.kind == kEdgeAir || e.n_mech == 0u) return;
        double sum_sym = 0.0, sum_rot = 0.0;
        for (uint8_t k = 0; k < e.n_mech; ++k) {
            const int32_t c = e.cells[k];
            if (c < 0) continue;
            const uint32_t ix = static_cast<uint32_t>(static_cast<uint64_t>(c) % nx);
            const uint32_t iy = static_cast<uint32_t>((static_cast<uint64_t>(c) / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(static_cast<uint64_t>(c) / (static_cast<uint64_t>(nx) * ny));
            const size_t lc = loc_cell_idx(ix, iy, iz);
            sum_sym += loc_anis_shear[3u * lc + fam];
            if (need_rot) sum_rot += loc_mel_rot[3u * lc + fam];
        }
        if (need_rot) {
            for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
                const int32_t cc = e.opp_corner_cells[k];
                if (cc < 0) continue;
                const uint32_t ix = static_cast<uint32_t>(static_cast<uint64_t>(cc) % nx);
                const uint32_t iy = static_cast<uint32_t>((static_cast<uint64_t>(cc) / nx) % ny);
                const uint32_t iz = static_cast<uint32_t>(static_cast<uint64_t>(cc) / (static_cast<uint64_t>(nx) * ny));
                sum_rot += loc_mel_rot[3u * loc_cell_idx(ix, iy, iz) + fam];
            }
        }
        double ep = 0.0;
        eval_edge_kin_at(ws, fam, static_cast<uint64_t>(ei), ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                         ghost_eps.empty() ? nullptr : ghost_eps.data(), false, ep, nullptr);
        const double inv_n = 1.0 / static_cast<double>(e.n_mech);
        s_sym_out = inv_n * sum_sym + 2.0 * e.c_eff * ep;
        if (use_visc && e.eta_eff > 0.0) {
            double edp = 0.0;
            eval_edge_kin_at(ws, fam, static_cast<uint64_t>(ei), ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
                             g_edot_ptr, true, edp, nullptr);
            s_sym_out += 2.0 * e.eta_eff * edp;
        }
        s_rot_out = (need_rot && e.kind != kEdgeCornerBothFree) ? (inv_n * sum_rot) : 0.0;
    };

    const double area_x = ws.vc * ws.inv_dx;
    const double area_y = ws.vc * ws.inv_dy;
    const double area_z = ws.vc * ws.inv_dz;

    auto assemble_links = [&](uint8_t ax, uint64_t f) -> double {
        double acc = 0.0;
        for (uint32_t k = ws.face_edge_off[ax][f]; k < ws.face_edge_off[ax][f + 1u]; ++k) {
            const auto &lnk = ws.face_edge_links[ax][k];
            if (!lnk.is_traction) {
                double s_sym = 0.0, s_rot = 0.0;
                eval_edge_stresses_at(lnk.family, lnk.edge_idx, s_sym, s_rot);
                const double s_tot = lnk.is_q_axis ? (s_sym - s_rot) : (s_sym + s_rot);
                acc += lnk.coeff * s_tot;
            } else {
                const auto &ed = ws.edges[lnk.family][lnk.edge_idx];
                const double st = lnk.is_q_axis ? ed.static_t_q_on_p : ed.static_t_p_on_q;
                const double dt_v = (has_ghost_drv && ed.ghost_idx >= 0)
                    ? ws.dyn_ghost_traction[2u * ed.ghost_idx + (lnk.is_q_axis ? 1u : 0u)]
                    : 0.0;
                const double t_tot = st + dt_v;
                if (t_tot != 0.0) acc += lnk.coeff * t_tot;
            }
        }
        return acc;
    };

    /* Assemble forces on target fx faces (skipping already-computed interior faces!) */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for collapse(2) schedule(static)
#endif
    for (uint32_t iz = cz_lo; iz < cz_hi; ++iz) {
        for (uint32_t iy = fxy_lo; iy < fxy_hi; ++iy) {
            for (uint32_t ix = fx_lo; ix < fx_hi; ++ix) {
                if (skip.active &&
                    iz >= skip.z0 && iz < skip.z1 &&
                    iy >= skip.y0 && iy < skip.y1 &&
                    ix >= skip.x0 && ix < skip.fx_x1) {
                    continue;
                }
                const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix;
                const auto &info = ws.faces_x[f];
                if (!info.active || info.is_dirichlet) { fx_out[f] = 0.0; continue; }
                fx_out[f] = info.static_force_n
                          + area_x * (read_loc_norm(info.c_plus, 0) - read_loc_norm(info.c_minus, 0))
                          + assemble_links(0u, f);
            }
        }
    }

    /* Assemble forces on target fy faces */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for collapse(2) schedule(static)
#endif
    for (uint32_t iz = cz_lo; iz < cz_hi; ++iz) {
        for (uint32_t iy = fy_lo; iy < fy_hi; ++iy) {
            for (uint32_t ix = fyx_lo; ix < fyx_hi; ++ix) {
                if (skip.active &&
                    iz >= skip.z0 && iz < skip.z1 &&
                    iy >= skip.y0 && iy < skip.fy_y1 &&
                    ix >= skip.x0 && ix < skip.x1) {
                    continue;
                }
                const uint64_t f = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix;
                const auto &info = ws.faces_y[f];
                if (!info.active || info.is_dirichlet) { fy_out[f] = 0.0; continue; }
                fy_out[f] = info.static_force_n
                          + area_y * (read_loc_norm(info.c_plus, 1) - read_loc_norm(info.c_minus, 1))
                          + assemble_links(1u, f);
            }
        }
    }

    /* Assemble forces on target fz faces */
    if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for collapse(2) schedule(static)
#endif
        for (uint32_t iz = fzz_lo; iz < fzz_hi; ++iz) {
            for (uint32_t iy = fzy_lo; iy < fzy_hi; ++iy) {
                for (uint32_t ix = fzx_lo; ix < fzx_hi; ++ix) {
                    if (skip.active &&
                        iz >= skip.z0 && iz < skip.fz_z1 &&
                        iy >= skip.y0 && iy < skip.y1 &&
                        ix >= skip.x0 && ix < skip.x1) {
                        continue;
                    }
                    const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                    const auto &info = ws.faces_z[f];
                    if (!info.active || info.is_dirichlet) { fz_out[f] = 0.0; continue; }
                    fz_out[f] = info.static_force_n
                              + area_z * (read_loc_norm(info.c_plus, 2) - read_loc_norm(info.c_minus, 2))
                              + assemble_links(2u, f);
                }
            }
        }
    }

    /* Apply dynamic face acoustic drives strictly to newly assembled non-skipped faces */
    if (ws.drives.has_any && !ws.drives.face_entries.empty()) {
        for (const auto &ent : ws.drives.face_entries) {
            if (ent.drive_idx >= ws.drives.meta.size()) continue;
            const double re_f = ws.drives.drive_factors[2u * ent.drive_idx + 0u];
            const double im_f = ws.drives.drive_factors[2u * ent.drive_idx + 1u];
            const double val = re_f * ent.re_force_n + im_f * ent.im_force_n;
            if (val == 0.0) continue;
            if (ent.axis == 0u && ent.face_idx < ws.n_fx) {
                const uint32_t u = ent.face_idx;
                const uint32_t ix = u % ws.fx_nx;
                const uint32_t iy = (u / ws.fx_nx) % ny;
                const uint32_t iz = u / (ws.fx_nx * ny);
                if (ix >= fx_lo && ix < fx_hi && iy >= fxy_lo && iy < fxy_hi && iz >= cz_lo && iz < cz_hi) {
                    if (!(skip.active && iz >= skip.z0 && iz < skip.z1 && iy >= skip.y0 && iy < skip.y1 && ix >= skip.x0 && ix < skip.fx_x1)) {
                        if (ws.faces_x[u].active && !ws.faces_x[u].is_dirichlet) fx_out[u] += val;
                    }
                }
            } else if (ent.axis == 1u && ent.face_idx < ws.n_fy) {
                const uint32_t u = ent.face_idx;
                const uint32_t ix = u % nx;
                const uint32_t iy = (u / nx) % ws.fy_ny;
                const uint32_t iz = u / (nx * ws.fy_ny);
                if (ix >= fyx_lo && ix < fyx_hi && iy >= fy_lo && iy < fy_hi && iz >= cz_lo && iz < cz_hi) {
                    if (!(skip.active && iz >= skip.z0 && iz < skip.z1 && iy >= skip.y0 && iy < skip.fy_y1 && ix >= skip.x0 && ix < skip.x1)) {
                        if (ws.faces_y[u].active && !ws.faces_y[u].is_dirichlet) fy_out[u] += val;
                    }
                }
            } else if (ent.axis == 2u && !ws.plane_stress_2d && ent.face_idx < ws.n_fz) {
                const uint32_t u = ent.face_idx;
                const uint32_t ix = u % nx;
                const uint32_t iy = (u / nx) % ny;
                const uint32_t iz = u / (nx * ny);
                if (ix >= fzx_lo && ix < fzx_hi && iy >= fzy_lo && iy < fzy_hi && iz >= fzz_lo && iz < fzz_hi) {
                    if (!(skip.active && iz >= skip.z0 && iz < skip.fz_z1 && iy >= skip.y0 && iy < skip.y1 && ix >= skip.x0 && ix < skip.x1)) {
                        if (ws.faces_z[u].active && !ws.faces_z[u].is_dirichlet) fz_out[u] += val;
                    }
                }
            }
        }
    }
}

#endif // FULLMAG_FDM_HAS_MPI

/* Clone workspace state strictly for the 1-rank vs N-rank parity verification harness */
CpuHpcWorkspace clone_workspace_for_parity_oracle(const CpuHpcWorkspace &src) {
    CpuHpcWorkspace dst;
    dst.mode = src.mode;
    dst.layout = src.layout;
    dst.solver_requested = src.solver_requested;
    dst.plane_stress_2d = src.plane_stress_2d;
    dst.include_rotation = src.include_rotation;
    dst.has_any_kv = src.has_any_kv;
    dst.has_any_aniso_coupling = src.has_any_aniso_coupling;
    dst.has_omega_air = src.has_omega_air;
    dst.thermal_bath_active = src.thermal_bath_active;
    dst.use_mixed_up_incompressible = src.use_mixed_up_incompressible;
    dst.has_any_barnett = src.has_any_barnett;
    dst.has_any_shape_rotation = src.has_any_shape_rotation;
    dst.cell_pressure_valid = src.cell_pressure_valid;
    dst.has_dm_dt_aos = src.has_dm_dt_aos;
    dst.temperature_k = src.temperature_k;
    dst.thermal_seed = src.thermal_seed;
    dst.dt_mech_s = src.dt_mech_s;
    dst.cfl_safety = src.cfl_safety;
    dst.elastic_rtol = src.elastic_rtol;
    dst.adaptive_u_atol_m = src.adaptive_u_atol_m;
    dst.adaptive_u_rtol = src.adaptive_u_rtol;
    dst.elastic_max_iter = src.elastic_max_iter;
    dst.subcycle_step_id = src.subcycle_step_id;

    dst.nx = src.nx; dst.ny = src.ny; dst.nz = src.nz;
    dst.fx_nx = src.fx_nx; dst.fy_ny = src.fy_ny; dst.fz_nz = src.fz_nz;
    dst.n_cells = src.n_cells;
    dst.n_fx = src.n_fx; dst.n_fy = src.n_fy; dst.n_fz = src.n_fz;
    for (int f = 0; f < 3; ++f) {
        dst.n_edges[f] = src.n_edges[f];
        for (int a = 0; a < 3; ++a) dst.edge_dims[f][a] = src.edge_dims[f][a];
        dst.edges[f] = src.edges[f];
        dst.face_edge_off[f] = src.face_edge_off[f];
        dst.face_edge_links[f] = src.face_edge_links[f];
        dst.edge_eps[f] = src.edge_eps[f];
        dst.edge_edot[f] = src.edge_edot[f];
        dst.edge_omega[f] = src.edge_omega[f];
        dst.edge_sigma_sym[f] = src.edge_sigma_sym[f];
        dst.edge_sigma_rot[f] = src.edge_sigma_rot[f];
        dst.ghost_e_eps[f] = src.ghost_e_eps[f];
        dst.ghost_e_omg[f] = src.ghost_e_omg[f];
        dst.ghost_e_edot[f] = src.ghost_e_edot[f];
        dst.visc_ee[f] = src.visc_ee[f];
        dst.visc_esym[f] = src.visc_esym[f];
        dst.visc_erot[f] = src.visc_erot[f];
    }
    dst.n_ghost = src.n_ghost;
    dst.n_dof = src.n_dof;
    dst.dx = src.dx; dst.dy = src.dy; dst.dz = src.dz;
    dst.inv_dx = src.inv_dx; dst.inv_dy = src.inv_dy; dst.inv_dz = src.inv_dz;
    dst.vc = src.vc;
    for (int a = 0; a < 3; ++a) {
        dst.origin[a] = src.origin[a];
        dst.periodic[a] = src.periodic[a];
        dst.mag_subgrid_offset[a] = src.mag_subgrid_offset[a];
    }
    dst.dims = src.dims;
    dst.materials = src.materials;
    dst.material_id_mask = src.material_id_mask;
    dst.theta_cell = src.theta_cell;
    dst.static_cell_stress_voigt = src.static_cell_stress_voigt;
    dst.faces_x = src.faces_x;
    dst.faces_y = src.faces_y;
    dst.faces_z = src.faces_z;
    dst.ghost_edges = src.ghost_edges;
    dst.dof_axis = src.dof_axis;
    dst.dof_face_idx = src.dof_face_idx;

    dst.u = src.u;
    dst.v = src.v;
    dst.u_next = src.u_next;
    dst.v_next = src.v_next;
    dst.fx = src.fx;
    dst.fy = src.fy;
    dst.fz = src.fz;
    dst.forces_valid = src.forces_valid;
    dst.ghost_eps = src.ghost_eps;
    dst.bdf2_hist = src.bdf2_hist;
    dst.bdf2_valid_steps = src.bdf2_valid_steps;
    dst.bdf2_last_dt = src.bdf2_last_dt;

    dst.cell_eps_voigt = src.cell_eps_voigt;
    dst.cell_edot_voigt = src.cell_edot_voigt;
    dst.cell_omega = src.cell_omega;
    dst.cell_anis_shear = src.cell_anis_shear;
    dst.cell_mel_rot = src.cell_mel_rot;
    dst.cell_drive_stress = src.cell_drive_stress;
    dst.cell_sigma_norm = src.cell_sigma_norm;
    dst.cell_sigma_voigt = src.cell_sigma_voigt;
    dst.magnetic_sample_count = src.magnetic_sample_count;
    dst.magnetic_offsets = src.magnetic_offsets;
    dst.magnetic_samples = src.magnetic_samples;
    dst.scratch_mpi_magnetic_field = src.scratch_mpi_magnetic_field;
    dst.cell_h_mel_mech = src.cell_h_mel_mech;
    dst.cell_eden_el = src.cell_eden_el;
    dst.cell_eden_mel = src.cell_eden_mel;
    dst.cell_eden_kin = src.cell_eden_kin;
    dst.dyn_ghost_traction = src.dyn_ghost_traction;
    dst.m_mech_work = src.m_mech_work;
    dst.m_mech_stage_a = src.m_mech_stage_a;
    dst.m_mech_stage_b = src.m_mech_stage_b;
    dst.cell_omega_lat = src.cell_omega_lat;
    dst.cell_sigma_edh = src.cell_sigma_edh;
    dst.cell_pressure = src.cell_pressure;
    dst.dm_dt_aos = src.dm_dt_aos;
    dst.dm_dt_stage_a = src.dm_dt_stage_a;
    dst.dm_dt_stage_b = src.dm_dt_stage_b;
    for (int f = 0; f < 3; ++f) dst.scratch_edge_v_omega[f] = src.scratch_edge_v_omega[f];
    dst.scratch_zero_x = src.scratch_zero_x;
    dst.scratch_zero_y = src.scratch_zero_y;
    dst.scratch_zero_z = src.scratch_zero_z;
    dst.scratch_work_x = src.scratch_work_x;
    dst.scratch_work_y = src.scratch_work_y;
    dst.scratch_work_z = src.scratch_work_z;
    dst.scratch_exx = src.scratch_exx;
    dst.scratch_eyy = src.scratch_eyy;
    dst.scratch_ezz = src.scratch_ezz;
    dst.scratch_cell_max_u = src.scratch_cell_max_u;
    dst.scratch_cell_max_e = src.scratch_cell_max_e;
    dst.scratch_local_ghost = src.scratch_local_ghost;
    dst.ghost_g_edot = src.ghost_g_edot;
    dst.ghost_c_eps = src.ghost_c_eps;
    dst.ghost_c_edot = src.ghost_c_edot;
    dst.ghost_c_omg = src.ghost_c_omg;
    dst.ghost_c_anis = src.ghost_c_anis;
    dst.ghost_c_rot = src.ghost_c_rot;
    dst.ghost_rhs = src.ghost_rhs;
    dst.ghost_diag = src.ghost_diag;
    dst.ghost_ap = src.ghost_ap;
    dst.ghost_r = src.ghost_r;
    dst.ghost_z = src.ghost_z;
    dst.ghost_p = src.ghost_p;
    dst.visc_g = src.visc_g;
    dst.visc_ce = src.visc_ce;
    dst.visc_csn = src.visc_csn;
    dst.visc_cas = src.visc_cas;
    dst.matvec_fx = src.matvec_fx;
    dst.matvec_fy = src.matvec_fy;
    dst.matvec_fz = src.matvec_fz;
    dst.matvec_g_lin = src.matvec_g_lin;
    dst.pml = src.pml;
    dst.drives = src.drives;
    dst.rbm = src.rbm;
    return dst;
}

} // namespace

MpiCartesianColumnHalo::MpiCartesianColumnHalo() = default;

MpiCartesianColumnHalo::~MpiCartesianColumnHalo() {
    release();
}

void MpiCartesianColumnHalo::query_world(int &out_size, int &out_rank) {
    out_size = 1;
    out_rank = 0;
#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
    ensure_mpi_initialized_if_needed(false);
    int inited = 0, finalized = 0;
    MPI_Initialized(&inited);
    MPI_Finalized(&finalized);
    if (inited && !finalized) {
        MPI_Comm_size(MPI_COMM_WORLD, &out_size);
        MPI_Comm_rank(MPI_COMM_WORLD, &out_rank);
    }
#endif
}

void MpiCartesianColumnHalo::release() {
#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
    if (comm_cart_opaque_ != nullptr) {
        int finalized = 0;
        MPI_Finalized(&finalized);
        MPI_Comm *comm_ptr = static_cast<MPI_Comm *>(comm_cart_opaque_);
        if (!finalized && *comm_ptr != MPI_COMM_NULL) {
            MPI_Comm_free(comm_ptr);
        }
        delete comm_ptr;
        comm_cart_opaque_ = nullptr;
    }
#endif
    active_ = false;
    world_size_ = 1;
    cart_rank_ = 0;
    dims_[0] = dims_[1] = dims_[2] = 1;
    coords_[0] = coords_[1] = coords_[2] = 0;
    for (int i = 0; i < 8; ++i) {
        neighbors_[i] = -1;
        send_ghost_indices_[i].clear();
        recv_ghost_indices_[i].clear();
        uv_send_bufs_[i].clear();
        uv_recv_bufs_[i].clear();
        ghost_send_bufs_[i].clear();
        ghost_recv_bufs_[i].clear();
    }
    owned_ghost_indices_.clear();
    ghost_is_owned_.clear();
    ghost_touch_cells_.clear();
    owned_ghost_cell_local_idx_.clear();
    owned_ghost_opp_local_idx_.clear();
    rank_box_bounds_.clear();
    loc_sigma_norm_.clear();
    loc_anis_shear_.clear();
    loc_mel_rot_.clear();
    g_edot_scratch_.clear();
    g_edot_tmp_scratch_.clear();
    g_work_scratch_.clear();
    p_full_scratch_.clear();
    tc_anis_.clear();
    tc_rot_.clear();
    rhs_own_.clear();
    diag_own_.clear();
    ap_own_.clear();
    r_own_.clear();
    z_own_.clear();
    p_own_.clear();
    allgather_vals_.clear();
    allgather_send_pack_.clear();
    allgather_recv_all_.clear();
    allgather_recv_counts_.clear();
    allgather_displs_.clear();
    ghost_maps_built_ = false;
    has_any_lk_ghost_ = false;
    clean_x0_ = clean_x1_ = clean_y0_ = clean_y1_ = 0;
    clean_fx_x1_ = clean_fy_y1_ = 0;
    clean_z0_ = clean_z1_ = clean_fz_z1_ = 0;
    last_interior_cells_ = 0;
}

bool MpiCartesianColumnHalo::init(
    uint32_t nx, uint32_t ny, uint32_t nz,
    const uint8_t periodic[3],
    int halo_width,
    std::string &err_out)
{
    release();
    nx_global_ = nx;
    ny_global_ = ny;
    nz_ = nz;
    halo_width_ = (halo_width >= 2) ? 2 : 1;
    for (int a = 0; a < 3; ++a) periodic_[a] = periodic[a] ? 1u : 0u;

#if !defined(FULLMAG_FDM_HAS_MPI) || !FULLMAG_FDM_HAS_MPI
    (void)err_out;
    x0_ = 0; y0_ = 0; nx_loc_ = nx; ny_loc_ = ny;
    active_ = false;
    return true;
#else
    if (!ensure_mpi_initialized_if_needed(true)) {
        err_out = "MpiCartesianColumnHalo::init requires the MPI initialization thread and FUNNELED support";
        return false;
    }
    if (MPI_Comm_size(MPI_COMM_WORLD, &world_size_) != MPI_SUCCESS ||
        MPI_Comm_rank(MPI_COMM_WORLD, &cart_rank_) != MPI_SUCCESS) {
        MPI_Abort(MPI_COMM_WORLD, MPI_ERR_COMM);
        return false;
    }
    // All participants must agree before the collective Cartesian creation.
    // In particular, a too-small remainder partition must reject the entire
    // group rather than freeing the communicator on one rank alone.
    const uint32_t params[7] = {nx, ny, nz, periodic_[0], periodic_[1], periodic_[2],
                                static_cast<uint32_t>(halo_width_)};
    uint32_t lo[7]{}, hi[7]{};
    if (MPI_Allreduce(params, lo, 7, MPI_UINT32_T, MPI_MIN, MPI_COMM_WORLD) != MPI_SUCCESS ||
        MPI_Allreduce(params, hi, 7, MPI_UINT32_T, MPI_MAX, MPI_COMM_WORLD) != MPI_SUCCESS) {
        MPI_Abort(MPI_COMM_WORLD, MPI_ERR_OTHER);
        return false;
    }
    bool valid = nx > 0 && ny > 0 && nz > 0 && nx < UINT32_MAX && ny < UINT32_MAX;
    for (int i = 0; i < 7; ++i) valid = valid && lo[i] == hi[i];
    if (!fullmag::mpi::all_ok(MPI_COMM_WORLD, valid)) {
        err_out = "MpiCartesianColumnHalo::init requires identical valid grid parameters on every rank";
        return false;
    }

    /* 2D Column Decomposition (Px x Py x 1) — full Z column resident in every rank! */
    dims_[0] = 0;
    dims_[1] = 0;
    dims_[2] = 1;
    MPI_Dims_create(world_size_, 2, dims_);
    int periods[3] = {periodic_[0] ? 1 : 0, periodic_[1] ? 1 : 0, 0};

    auto *comm_ptr = new MPI_Comm(MPI_COMM_NULL);
    const int rc = MPI_Cart_create(MPI_COMM_WORLD, 3, dims_, periods, 1 /* reorder */, comm_ptr);
    if (rc != MPI_SUCCESS || *comm_ptr == MPI_COMM_NULL) {
        delete comm_ptr;
        err_out = "MpiCartesianColumnHalo::init: MPI_Cart_create failed";
        return false;
    }
    comm_cart_opaque_ = comm_ptr;
    MPI_Comm_rank(*comm_ptr, &cart_rank_);
    MPI_Cart_coords(*comm_ptr, cart_rank_, 3, coords_);

    const SubdomainBox my_box = compute_subdomain_box(nx, ny, dims_, coords_, periodic_, halo_width_);
    x0_ = my_box.x0;
    y0_ = my_box.y0;
    nx_loc_ = my_box.x1 - my_box.x0;
    ny_loc_ = my_box.y1 - my_box.y0;

    const bool local_width_ok = nx_loc_ >= static_cast<uint32_t>(halo_width_) &&
                                ny_loc_ >= static_cast<uint32_t>(halo_width_);
    if (!fullmag::mpi::all_ok(*comm_ptr, local_width_ok)) {
        err_out = "MpiCartesianColumnHalo::init: at least one subdomain is smaller than required halo width g=" +
                  std::to_string(halo_width_);
        release();
        return false;
    }

    /* Resolve all 8 cardinal + diagonal neighbors (W, E, S, N, SW, SE, NW, NE) */
    for (int d = 0; d < 8; ++d) {
        int nc[3] = {coords_[0] + kNbrDx[d], coords_[1] + kNbrDy[d], 0};
        bool out_of_bounds = false;
        for (int a = 0; a < 2; ++a) {
            if (nc[a] < 0 || nc[a] >= dims_[a]) {
                if (periods[a]) nc[a] = (nc[a] + dims_[a]) % dims_[a];
                else out_of_bounds = true;
            }
        }
        if (out_of_bounds) {
            neighbors_[d] = MPI_PROC_NULL;
        } else {
            MPI_Cart_rank(*comm_ptr, nc, &neighbors_[d]);
        }
    }

    /* Precompute Cartesian rank box bounds and persistent zero-alloc hot-loop scratch buffers */
    rank_box_bounds_.assign(static_cast<size_t>(world_size_) * 4u, 0u);
    for (int r = 0; r < world_size_; ++r) {
        int rc_r[3]{0, 0, 0};
        MPI_Cart_coords(*comm_ptr, r, 3, rc_r);
        const SubdomainBox rb = compute_subdomain_box(nx, ny, dims_, rc_r, periodic_, halo_width_);
        rank_box_bounds_[static_cast<size_t>(r) * 4u + 0u] = rb.x0;
        rank_box_bounds_[static_cast<size_t>(r) * 4u + 1u] = rb.x1;
        rank_box_bounds_[static_cast<size_t>(r) * 4u + 2u] = rb.y0;
        rank_box_bounds_[static_cast<size_t>(r) * 4u + 3u] = rb.y1;
    }
    allgather_vals_.assign(static_cast<size_t>(world_size_), 0.0);
    allgather_recv_counts_.assign(static_cast<size_t>(world_size_), 0);
    allgather_displs_.assign(static_cast<size_t>(world_size_), 0);
    allgather_send_pack_.assign(static_cast<size_t>(nx_loc_) * ny_loc_ * nz_ * 6u, 0.0);
    allgather_recv_all_.assign(static_cast<size_t>(nx) * ny * nz_ * 6u, 0.0);

    const size_t max_loc_cells = static_cast<size_t>(nx_loc_ + 2u) * (ny_loc_ + 2u) * nz_;
    loc_sigma_norm_.assign(max_loc_cells * 3u, 0.0);
    loc_anis_shear_.assign(max_loc_cells * 3u, 0.0);
    loc_mel_rot_.assign(max_loc_cells * 3u, 0.0);

    const uint32_t fz_nz_max = periodic_[2] ? nz_ : (nz_ + 1u);
    const uint32_t g_u = static_cast<uint32_t>(halo_width_);
    for (int d = 0; d < 8; ++d) {
        if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
        uint32_t sx0, sx1, sy0, sy1, sfx1, sfy1;
        compute_halo_rect(my_box, d, g_u, sx0, sx1, sy0, sy1, sfx1, sfy1);
        const size_t sn_ux = static_cast<size_t>(sfx1 - sx0) * (sy1 - sy0) * nz_;
        const size_t sn_uy = static_cast<size_t>(sx1 - sx0) * (sfy1 - sy0) * nz_;
        const size_t sn_uz = static_cast<size_t>(sx1 - sx0) * (sy1 - sy0) * fz_nz_max;
        uv_send_bufs_[d].assign(2u * (sn_ux + sn_uy + sn_uz), 0.0);

        int nbr_coords[3] = {
            (coords_[0] + kNbrDx[d] + dims_[0]) % dims_[0],
            (coords_[1] + kNbrDy[d] + dims_[1]) % dims_[1],
            0
        };
        const SubdomainBox nbr_box = compute_subdomain_box(nx, ny, dims_, nbr_coords, periodic_, halo_width_);
        uint32_t rx0, rx1, ry0, ry1, rfx1, rfy1;
        compute_halo_rect(nbr_box, kNbrOpp[d], g_u, rx0, rx1, ry0, ry1, rfx1, rfy1);
        const size_t rn_ux = static_cast<size_t>(rfx1 - rx0) * (ry1 - ry0) * nz_;
        const size_t rn_uy = static_cast<size_t>(rx1 - rx0) * (rfy1 - ry0) * nz_;
        const size_t rn_uz = static_cast<size_t>(rx1 - rx0) * (ry1 - ry0) * fz_nz_max;
        uv_recv_bufs_[d].assign(2u * (rn_ux + rn_uy + rn_uz), 0.0);
    }

    active_ = true;
    return true;
#endif
}

void MpiCartesianColumnHalo::build_ghost_exchange_maps(const CpuHpcWorkspace &ws) {
    owned_ghost_indices_.clear();
    ghost_is_owned_.assign(ws.n_ghost, 0u);
    ghost_touch_cells_.clear();
    owned_ghost_cell_local_idx_.clear();
    owned_ghost_opp_local_idx_.clear();
    has_any_lk_ghost_ = false;
    for (int d = 0; d < 8; ++d) {
        send_ghost_indices_[d].clear();
        recv_ghost_indices_[d].clear();
        ghost_send_bufs_[d].clear();
        ghost_recv_bufs_[d].clear();
    }
    ghost_maps_built_ = true;

    const SubdomainBox my_box = compute_subdomain_box(
        nx_global_, ny_global_, dims_, coords_, periodic_, halo_width_);
    clean_x0_ = my_box.int_x0;
    clean_x1_ = my_box.int_x1;
    clean_y0_ = my_box.int_y0;
    clean_y1_ = my_box.int_y1;
    clean_fx_x1_ = my_box.int_fx_x1;
    clean_fy_y1_ = my_box.int_fy_y1;
    clean_z0_ = 0u;
    clean_z1_ = ws.nz;
    clean_fz_z1_ = ws.fz_nz;

    if (!active_ || ws.n_ghost == 0u) return;

    const uint32_t g = static_cast<uint32_t>(halo_width_);
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;

    /* Precompute send/recv cell bounding rectangles for all 8 neighbors */
    uint32_t s_rx0[8]{}, s_rx1[8]{}, s_ry0[8]{}, s_ry1[8]{};
    uint32_t r_rx0[8]{}, r_rx1[8]{}, r_ry0[8]{}, r_ry1[8]{};
    bool active_dir[8]{};
    for (int d = 0; d < 8; ++d) {
#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
        if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
#else
        continue;
#endif
        active_dir[d] = true;
        uint32_t dummy_fx = 0, dummy_fy = 0;
        compute_halo_rect(my_box, d, g, s_rx0[d], s_rx1[d], s_ry0[d], s_ry1[d], dummy_fx, dummy_fy);

        int nbr_coords[3] = {
            (coords_[0] + kNbrDx[d] + dims_[0]) % dims_[0],
            (coords_[1] + kNbrDy[d] + dims_[1]) % dims_[1],
            0
        };
        const SubdomainBox nbr_box = compute_subdomain_box(
            nx_global_, ny_global_, dims_, nbr_coords, periodic_, halo_width_);
        compute_halo_rect(nbr_box, kNbrOpp[d], g, r_rx0[d], r_rx1[d], r_ry0[d], r_ry1[d], dummy_fx, dummy_fy);
    }

    /* Partition ghost edges strictly by owner rank of `primary_cell`, detect LK shear impedance,
     * and populate O(perimeter) 8-neighbor send/recv index lists in deterministic gi order! */
    bool ghost_on_x_minus = false, ghost_on_x_plus = false;
    bool ghost_on_y_minus = false, ghost_on_y_plus = false;
    for (uint32_t gi = 0; gi < ws.n_ghost; ++gi) {
        const auto &gref = ws.ghost_edges[gi];
        const auto &e = ws.edges[gref.family][gref.edge_idx];
        if (e.impedance_p > 0.0 || e.impedance_q > 0.0) has_any_lk_ghost_ = true;
        for (uint8_t k = 0; k < e.n_mech; ++k) {
            const int32_t c = e.cells[k];
            if (c < 0) continue;
            const uint32_t cx = static_cast<uint32_t>(static_cast<uint64_t>(c) % nx);
            const uint32_t cy = static_cast<uint32_t>((static_cast<uint64_t>(c) / nx) % ny);
            if (cx == 0u) ghost_on_x_minus = true;
            if (cx + 1u == nx) ghost_on_x_plus = true;
            if (cy == 0u) ghost_on_y_minus = true;
            if (cy + 1u == ny) ghost_on_y_plus = true;
        }
        const int32_t pc = gref.primary_cell;
        if (pc < 0) continue;
        const uint32_t ix = static_cast<uint32_t>(static_cast<uint64_t>(pc) % nx);
        const uint32_t iy = static_cast<uint32_t>((static_cast<uint64_t>(pc) / nx) % ny);
        if (ix >= my_box.x0 && ix < my_box.x1 && iy >= my_box.y0 && iy < my_box.y1) {
            owned_ghost_indices_.push_back(gi);
            ghost_is_owned_[gi] = 1u;
            for (int d = 0; d < 8; ++d) {
                if (!active_dir[d]) continue;
                if (ix >= s_rx0[d] && ix < s_rx1[d] && iy >= s_ry0[d] && iy < s_ry1[d]) {
                    send_ghost_indices_[d].push_back(gi);
                }
            }
        } else {
            for (int d = 0; d < 8; ++d) {
                if (!active_dir[d]) continue;
                if (ix >= r_rx0[d] && ix < r_rx1[d] && iy >= r_ry0[d] && iy < r_ry1[d]) {
                    recv_ghost_indices_[d].push_back(gi);
                }
            }
        }
    }

    /* Pre-allocate 8-neighbor ghost slab buffers & owned-ghost PCG vectors (ZERO hot-loop allocs!) */
    for (int d = 0; d < 8; ++d) {
        ghost_send_bufs_[d].assign(send_ghost_indices_[d].size(), 0.0);
        ghost_recv_bufs_[d].assign(recv_ghost_indices_[d].size(), 0.0);
    }
    g_edot_scratch_.assign(ws.n_ghost, 0.0);
    g_edot_tmp_scratch_.assign(ws.n_ghost, 0.0);
    g_work_scratch_.assign(ws.n_ghost, 0.0);
    p_full_scratch_.assign(ws.n_ghost, 0.0);

    const size_t n_own = owned_ghost_indices_.size();
    owned_ghost_cell_local_idx_.assign(4u * n_own, -1);
    owned_ghost_opp_local_idx_.assign(4u * n_own, -1);
    std::unordered_map<int32_t, int32_t> cell_to_local;
    cell_to_local.reserve(n_own * 2u + 16u);
    auto reg_cell = [&](int32_t c) -> int32_t {
        if (c < 0) return -1;
        auto it = cell_to_local.find(c);
        if (it != cell_to_local.end()) return it->second;
        const int32_t ti = static_cast<int32_t>(ghost_touch_cells_.size());
        cell_to_local.emplace(c, ti);
        ghost_touch_cells_.push_back(c);
        return ti;
    };
    for (size_t oi = 0; oi < n_own; ++oi) {
        const uint32_t gi = owned_ghost_indices_[oi];
        const auto &gref = ws.ghost_edges[gi];
        const auto &e = ws.edges[gref.family][gref.edge_idx];
        for (uint8_t k = 0; k < e.n_mech && k < 4u; ++k) {
            owned_ghost_cell_local_idx_[4u * oi + k] = reg_cell(e.cells[k]);
        }
        for (uint8_t k = 0; k < e.opp_corner_count && k < 4u; ++k) {
            owned_ghost_opp_local_idx_[4u * oi + k] = reg_cell(e.opp_corner_cells[k]);
        }
    }
    const size_t n_tc = ghost_touch_cells_.size();
    tc_anis_.assign(3u * n_tc, 0.0);
    tc_rot_.assign(3u * n_tc, 0.0);
    rhs_own_.assign(n_own, 0.0);
    diag_own_.assign(n_own, 1.0);
    ap_own_.assign(n_own, 0.0);
    r_own_.assign(n_own, 0.0);
    z_own_.assign(n_own, 0.0);
    p_own_.assign(n_own, 0.0);

    /* Precompute exact ghost-free clean overlap box inside `[int_x0, int_x1) x [int_y0, int_y1)`:
     * 1) Trim 2 cells off any non-periodic free outer wall so open outer-wall ghosts do not
     *    pollute the entire Z-column of an otherwise clean interior.
     * 2) Scan ALL ghost edges (including interior air cavities!) against the expanded 1-cell border
     *    `[cx0 - 1, cx1] x [cy0 - 1, cy1]` (wrapping on periodic X/Y) AND mark `iz, iz +/- 1`
     *    (wrapping on periodic Z) so overlapped interior NEVER touches any ghost edge! */
    uint32_t cx0 = my_box.int_x0, cx1 = my_box.int_x1;
    uint32_t cy0 = my_box.int_y0, cy1 = my_box.int_y1;
    if (!my_box.has_w && cx0 == 0u && !ws.periodic[0] && ghost_on_x_minus) {
        cx0 = std::min<uint32_t>(2u, cx1);
    }
    if (!my_box.has_e && cx1 == nx && !ws.periodic[0] && ghost_on_x_plus) {
        cx1 = (cx1 > cx0 + 2u) ? (cx1 - 2u) : cx0;
    }
    if (!my_box.has_s && cy0 == 0u && !ws.periodic[1] && ghost_on_y_minus) {
        cy0 = std::min<uint32_t>(2u, cy1);
    }
    if (!my_box.has_n && cy1 == ny && !ws.periodic[1] && ghost_on_y_plus) {
        cy1 = (cy1 > cy0 + 2u) ? (cy1 - 2u) : cy0;
    }

    clean_x0_ = cx0;
    clean_x1_ = cx1;
    clean_y0_ = cy0;
    clean_y1_ = cy1;
    clean_fx_x1_ = (cx1 < my_box.x1 || my_box.has_e) ? cx1 : my_box.fx_x1;
    clean_fy_y1_ = (cy1 < my_box.y1 || my_box.has_n) ? cy1 : my_box.fy_y1;

    if (cx1 > cx0 && cy1 > cy0 && nz > 0u) {
        auto in_expanded_axis = [](uint32_t coord, uint32_t lo, uint32_t hi, uint32_t n_glob, bool per) -> bool {
            if (hi <= lo) return false;
            if (coord >= lo && coord < hi) return true;
            if (lo > 0u) {
                if (coord == lo - 1u) return true;
            } else if (per && coord == n_glob - 1u) {
                return true;
            }
            if (hi < n_glob) {
                if (coord == hi) return true;
            } else if (per && coord == 0u) {
                return true;
            }
            return false;
        };
        std::vector<uint8_t> z_touched(nz, 0u);
        auto mark_cell = [&](int32_t c) {
            if (c < 0) return;
            const uint32_t ix = static_cast<uint32_t>(static_cast<uint64_t>(c) % nx);
            const uint32_t iy = static_cast<uint32_t>((static_cast<uint64_t>(c) / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(static_cast<uint64_t>(c) / (static_cast<uint64_t>(nx) * ny));
            if (in_expanded_axis(ix, cx0, cx1, nx, ws.periodic[0] != 0u) &&
                in_expanded_axis(iy, cy0, cy1, ny, ws.periodic[1] != 0u)) {
                z_touched[iz] = 1u;
                if (iz > 0u) z_touched[iz - 1u] = 1u;
                else if (ws.periodic[2] != 0u) z_touched[nz - 1u] = 1u;
                if (iz + 1u < nz) z_touched[iz + 1u] = 1u;
                else if (ws.periodic[2] != 0u) z_touched[0u] = 1u;
            }
        };
        for (uint32_t gi = 0; gi < ws.n_ghost; ++gi) {
            const auto &gref = ws.ghost_edges[gi];
            const auto &e = ws.edges[gref.family][gref.edge_idx];
            for (uint8_t k = 0; k < e.n_mech; ++k) mark_cell(e.cells[k]);
            for (uint8_t k = 0; k < e.opp_corner_count; ++k) mark_cell(e.opp_corner_cells[k]);
        }
        uint32_t best_lo = 0u, best_hi = 0u, cur = 0u;
        while (cur < nz) {
            while (cur < nz && z_touched[cur]) ++cur;
            uint32_t s = cur;
            while (cur < nz && !z_touched[cur]) ++cur;
            if (cur - s > best_hi - best_lo) { best_lo = s; best_hi = cur; }
        }
        clean_z0_ = best_lo;
        clean_z1_ = best_hi;
        clean_fz_z1_ = (best_hi == nz) ? ws.fz_nz : best_hi;
    } else {
        clean_z0_ = 0u;
        clean_z1_ = 0u;
        clean_fz_z1_ = 0u;
    }
}

bool MpiCartesianColumnHalo::deterministic_allreduce_sum(double local_val, double &global_val) const {
    global_val = local_val;
#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
    if (!active_ || world_size_ <= 1 || comm_cart_opaque_ == nullptr) return true;
    MPI_Comm comm = *static_cast<MPI_Comm *>(comm_cart_opaque_);
    if (allgather_vals_.size() < static_cast<size_t>(world_size_)) {
        allgather_vals_.assign(static_cast<size_t>(world_size_), 0.0);
    }
    MPI_Allgather(&local_val, 1, MPI_DOUBLE, allgather_vals_.data(), 1, MPI_DOUBLE, comm);
    KahanSum ks;
    for (int r = 0; r < world_size_; ++r) ks.add(allgather_vals_[r]);
    global_val = ks.value();
#endif
    return true;
}

bool MpiCartesianColumnHalo::allreduce_max(double local_val, double &global_val) const {
    global_val = local_val;
#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
    if (!active_ || world_size_ <= 1 || comm_cart_opaque_ == nullptr) return true;
    MPI_Comm comm = *static_cast<MPI_Comm *>(comm_cart_opaque_);
    MPI_Allreduce(&local_val, &global_val, 1, MPI_DOUBLE, MPI_MAX, comm);
#endif
    return true;
}

bool MpiCartesianColumnHalo::allgather_owned_cells_f64(
    const CpuHpcWorkspace &ws, uint32_t comps, const double *local_owned_grid,
    double *global_out, const uint32_t *offsets) const
{
    const auto index = [&](uint64_t c) -> uint64_t {
        return (offsets ? static_cast<uint64_t>(offsets[c]) : c) * comps;
    };
    const uint64_t size = index(ws.n_cells);
    if (!size) return true;
    if (!local_owned_grid || !global_out) return false;
#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
    if (active_ && world_size_ > 1 && comm_cart_opaque_) {
        if (size > INT_MAX) return false;
        const auto rows = [&](uint32_t x0, uint32_t x1, uint32_t y0, uint32_t y1, auto visit) {
            for (uint32_t z = 0; z < ws.nz; ++z) {
                for (uint32_t y = y0; y < y1; ++y) {
                    const uint64_t row = (static_cast<uint64_t>(z) * ws.ny + y) * ws.nx;
                    visit(index(row + x0), index(row + x1));
                }
            }
        };
        int total = 0;
        for (int r = 0; r < world_size_; ++r) {
            const auto *b = rank_box_bounds_.data() + 4*r;
            int count = 0;
            rows(b[0], b[1], b[2], b[3], [&](uint64_t a, uint64_t e) { count += int(e-a); });
            allgather_displs_[r] = total;
            allgather_recv_counts_[r] = count;
            total += count;
        }
        const int send_len = allgather_recv_counts_[cart_rank_];
        allgather_send_pack_.resize(send_len);
        allgather_recv_all_.resize(total);
        size_t pos = 0;
        rows(x0_, x0_+nx_loc_, y0_, y0_+ny_loc_, [&](uint64_t a, uint64_t e) {
            if (e > a) std::copy(local_owned_grid+a, local_owned_grid+e, allgather_send_pack_.data()+pos);
            pos += e-a;
        });
        MPI_Comm comm = *static_cast<MPI_Comm *>(comm_cart_opaque_);
        if (MPI_Allgatherv(allgather_send_pack_.data(), send_len, MPI_DOUBLE,
                allgather_recv_all_.data(), allgather_recv_counts_.data(), allgather_displs_.data(),
                MPI_DOUBLE, comm) != MPI_SUCCESS) return false;
        for (int r = 0; r < world_size_; ++r) {
            const auto *b = rank_box_bounds_.data() + 4*r;
            size_t pos_r = allgather_displs_[r];
            rows(b[0], b[1], b[2], b[3], [&](uint64_t a, uint64_t e) {
                std::copy_n(allgather_recv_all_.data()+pos_r, e-a, global_out+a);
                pos_r += e-a;
            });
        }
        return true;
    }
#endif
    if (global_out != local_owned_grid) std::copy_n(local_owned_grid, size, global_out);
    return true;
}

bool MpiCartesianColumnHalo::owns_face(const CpuHpcWorkspace &ws, uint8_t axis, int32_t face_idx) const {
    if (!active_ || world_size_ <= 1) return true;
    if (face_idx < 0) return false;
    const SubdomainBox b = compute_subdomain_box(
        nx_global_, ny_global_, dims_, coords_, periodic_, halo_width_);
    const uint64_t f = static_cast<uint64_t>(face_idx);
    if (axis == 0u) {
        const uint32_t ix = static_cast<uint32_t>(f % ws.fx_nx);
        const uint32_t iy = static_cast<uint32_t>((f / ws.fx_nx) % ws.ny);
        return (ix >= b.x0 && ix < b.fx_x1 && iy >= b.y0 && iy < b.y1);
    }
    if (axis == 1u) {
        const uint32_t ix = static_cast<uint32_t>(f % ws.nx);
        const uint32_t iy = static_cast<uint32_t>((f / ws.nx) % ws.fy_ny);
        return (ix >= b.x0 && ix < b.x1 && iy >= b.y0 && iy < b.fy_y1);
    }
    const uint32_t ix = static_cast<uint32_t>(f % ws.nx);
    const uint32_t iy = static_cast<uint32_t>((f / ws.nx) % ws.ny);
    return (ix >= b.x0 && ix < b.x1 && iy >= b.y0 && iy < b.y1);
}

bool MpiCartesianColumnHalo::sync_uv_halo(CpuHpcWorkspace &ws) const {
    if (!active_ || world_size_ <= 1) return true;
#if !defined(FULLMAG_FDM_HAS_MPI) || !FULLMAG_FDM_HAS_MPI
    (void)ws;
    return true;
#else
    if (comm_cart_opaque_ == nullptr) return false;
    MPI_Comm comm = *static_cast<MPI_Comm *>(comm_cart_opaque_);
    const SubdomainBox my_box = compute_subdomain_box(
        nx_global_, ny_global_, dims_, coords_, periodic_, halo_width_);
    const uint32_t g = static_cast<uint32_t>(halo_width_);

    uint32_t r_rx0[8]{}, r_rx1[8]{}, r_ry0[8]{}, r_ry1[8]{}, r_fx1[8]{}, r_fy1[8]{};
    MPI_Request reqs[16];
    for (int i = 0; i < 16; ++i) reqs[i] = MPI_REQUEST_NULL;

    for (int d = 0; d < 8; ++d) {
        if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
        uint32_t sx0, sx1, sy0, sy1, sfx1, sfy1;
        compute_halo_rect(my_box, d, g, sx0, sx1, sy0, sy1, sfx1, sfy1);
        pack_face_halo_rect(ws, sx0, sx1, sy0, sy1, sfx1, sfy1, uv_send_bufs_[d]);

        int nbr_coords[3] = {
            (coords_[0] + kNbrDx[d] + dims_[0]) % dims_[0],
            (coords_[1] + kNbrDy[d] + dims_[1]) % dims_[1],
            0
        };
        const SubdomainBox nbr_box = compute_subdomain_box(
            nx_global_, ny_global_, dims_, nbr_coords, periodic_, halo_width_);
        compute_halo_rect(nbr_box, kNbrOpp[d], g,
                          r_rx0[d], r_rx1[d], r_ry0[d], r_ry1[d], r_fx1[d], r_fy1[d]);
        const size_t n_ux = static_cast<size_t>(r_fx1[d] - r_rx0[d]) * (r_ry1[d] - r_ry0[d]) * ws.nz;
        const size_t n_uy = static_cast<size_t>(r_rx1[d] - r_rx0[d]) * (r_fy1[d] - r_ry0[d]) * ws.nz;
        const size_t n_uz = static_cast<size_t>(r_rx1[d] - r_rx0[d]) * (r_ry1[d] - r_ry0[d]) * ws.fz_nz;
        const size_t recv_len = 2u * (n_ux + n_uy + n_uz);
        if (uv_recv_bufs_[d].size() < recv_len) uv_recv_bufs_[d].resize(recv_len, 0.0);

        MPI_Irecv(uv_recv_bufs_[d].data(), static_cast<int>(recv_len), MPI_DOUBLE,
                  neighbors_[d], 300 + kNbrOpp[d], comm, &reqs[2 * d + 0]);
        MPI_Isend(uv_send_bufs_[d].data(), static_cast<int>(uv_send_bufs_[d].size()), MPI_DOUBLE,
                  neighbors_[d], 300 + d, comm, &reqs[2 * d + 1]);
    }
    MPI_Waitall(16, reqs, MPI_STATUSES_IGNORE);
    for (int d = 0; d < 8; ++d) {
        if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
        unpack_face_halo_rect(
            ws, r_rx0[d], r_rx1[d], r_ry0[d], r_ry1[d], r_fx1[d], r_fy1[d], uv_recv_bufs_[d]);
    }
    return true;
#endif
}

bool MpiCartesianColumnHalo::solve_ghost_closure_static_mpi(
    CpuHpcWorkspace &ws,
    const double *m_mech_global,
    double time_s,
    std::vector<double> &out_ghost,
    std::string &err_out) const
{
    out_ghost.assign(ws.n_ghost, 0.0);
    if (ws.n_ghost == 0u) return true;
#if !defined(FULLMAG_FDM_HAS_MPI) || !FULLMAG_FDM_HAS_MPI
    (void)m_mech_global; (void)time_s;
    err_out = "MpiCartesianColumnHalo: built without OpenMPI support";
    return false;
#else
    if (!active_ || comm_cart_opaque_ == nullptr || !ghost_maps_built_) {
        err_out = "MpiCartesianColumnHalo: ghost exchange maps not initialized";
        return false;
    }
    if (ws.drives.has_any) cpu_hpc_eval_drives_at_time(ws, time_s);
    MPI_Comm comm = *static_cast<MPI_Comm *>(comm_cart_opaque_);

    const bool has_cell_drv = !ws.drives.cell_entries.empty();
    const bool has_ghost_drv = !ws.drives.ghost_entries.empty();
    const double *cell_drv_ptr = has_cell_drv ? ws.cell_drive_stress.data() : nullptr;
    const double *static_stress = ws.static_cell_stress_voigt.empty() ? nullptr : ws.static_cell_stress_voigt.data();
    const bool need_rot = (ws.include_rotation || ws.has_any_shape_rotation) && (m_mech_global != nullptr);
    const bool is_coupled_ghost = ws.has_any_aniso_coupling || need_rot;

    auto exchange_ghost_slabs = [&](std::vector<double> &g_vec) {
        MPI_Request reqs[16];
        for (int i = 0; i < 16; ++i) reqs[i] = MPI_REQUEST_NULL;
        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
            if (!recv_ghost_indices_[d].empty()) {
                MPI_Irecv(ghost_recv_bufs_[d].data(), static_cast<int>(recv_ghost_indices_[d].size()), MPI_DOUBLE,
                          neighbors_[d], 400 + kNbrOpp[d], comm, &reqs[2 * d + 0]);
            }
            if (!send_ghost_indices_[d].empty()) {
                for (size_t k = 0; k < send_ghost_indices_[d].size(); ++k) {
                    ghost_send_bufs_[d][k] = g_vec[send_ghost_indices_[d][k]];
                }
                MPI_Isend(ghost_send_bufs_[d].data(), static_cast<int>(send_ghost_indices_[d].size()), MPI_DOUBLE,
                          neighbors_[d], 400 + d, comm, &reqs[2 * d + 1]);
            }
        }
        MPI_Waitall(16, reqs, MPI_STATUSES_IGNORE);
        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
            for (size_t k = 0; k < recv_ghost_indices_[d].size(); ++k) {
                g_vec[recv_ghost_indices_[d][k]] = ghost_recv_bufs_[d][k];
            }
        }
    };

    if (!is_coupled_ghost) {
        for (uint32_t gi : owned_ghost_indices_) {
            const auto &gref = ws.ghost_edges[gi];
            const auto &e = ws.edges[gref.family][gref.edge_idx];
            const uint32_t shear_v = (gref.family == kEdgeYz) ? 3u : ((gref.family == kEdgeXz) ? 4u : 5u);
            double sig_mel_in = 0.0;
            for (uint8_t k = 0; k < e.n_mech; ++k) {
                const int32_t c = e.cells[k];
                if (c < 0) continue;
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) continue;
                const auto &mat = ws.materials[mid];
                double p_src[6]{};
                if (m_mech_global != nullptr) {
                    magnetic_cell_stress(mat, ws.magnetic_quadrature(), c, m_mech_global, p_src);
                }
                if (cell_drv_ptr != nullptr) {
                    for (int j = 0; j < 6; ++j) p_src[j] += cell_drv_ptr[6u * c + j];
                }
                if (static_stress != nullptr) {
                    for (int j = 0; j < 6; ++j) p_src[j] += static_stress[6u * c + j];
                }
                if (ws.plane_stress_2d && gref.family == kEdgeXy) {
                    const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
                    double inv_soo[3]{};
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
                    double corr = 0.0;
                    for (int j = 0; j < 3; ++j) corr += mat.ps2d_c_io[2][j] * inv_soo[j];
                    sig_mel_in += (p_src[5] - corr);
                } else {
                    sig_mel_in += p_src[shear_v];
                }
            }
            const double inv_n = (e.n_mech > 0u) ? (1.0 / static_cast<double>(e.n_mech)) : 1.0;
            sig_mel_in *= inv_n;

            const double dtp = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 0u] : 0.0;
            const double dtq = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 1u] : 0.0;
            const double tp = gref.static_t_p_on_q + dtp;
            const double tq = gref.static_t_q_on_p + dtq;

            double t_target = 0.0;
            if (e.kind == kEdgeGhostQ) t_target = static_cast<double>(e.sign_q) * tp;
            else if (e.kind == kEdgeGhostP) t_target = static_cast<double>(e.sign_p) * tq;
            else t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);

            const double r_np1 = t_target - sig_mel_in;
            out_ghost[gi] = (e.c_eff > 0.0) ? (r_np1 / (2.0 * e.c_eff)) : 0.0;
        }
        exchange_ghost_slabs(out_ghost);
        return true;
    }

    /* Coupled static (dt = 0) ghost closure via distributed 8-neighbor-slab Variant A -> B PCG
     * using precomputed ghost_touch_cells_ & persistent buffers (ZERO heap / unordered_map allocs!) */
    const size_t n_own = owned_ghost_indices_.size();
    const size_t n_tc = ghost_touch_cells_.size();
    auto &tc_anis = tc_anis_;
    auto &tc_rot = tc_rot_;
    auto &g_work = g_work_scratch_;
    std::fill(g_work.begin(), g_work.end(), 0.0);

    auto eval_owned_grad = [&](std::vector<double> &gamma_full,
                               const double *ux_in, const double *uy_in, const double *uz_in,
                               bool include_rhs,
                               std::vector<double> &grad_owned) {
        exchange_ghost_slabs(gamma_full);
        const bool hom_dir = !include_rhs;
        for (size_t ti = 0; ti < n_tc; ++ti) {
            const int32_t c = ghost_touch_cells_[ti];
            const uint16_t mid = ws.material_id_mask[c];
            if (mid == 0u) {
                tc_anis[3u * ti] = tc_anis[3u * ti + 1u] = tc_anis[3u * ti + 2u] = 0.0;
                if (need_rot) tc_rot[3u * ti] = tc_rot[3u * ti + 1u] = tc_rot[3u * ti + 2u] = 0.0;
                continue;
            }
            const auto &mat = ws.materials[mid];
            const uint32_t ix = static_cast<uint32_t>(static_cast<uint64_t>(c) % ws.nx);
            const uint32_t iy = static_cast<uint32_t>((static_cast<uint64_t>(c) / ws.nx) % ws.ny);
            const uint32_t iz = static_cast<uint32_t>(static_cast<uint64_t>(c) / (static_cast<uint64_t>(ws.nx) * ws.ny));
            const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % ws.nx) : (ix + 1u);
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ws.ny) : (iy + 1u);
            const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % ws.nz) : (iz + 1u);

            const double exx = (ux_in[ws.dims.idx_fx_xyz(ixp, iy, iz)] - ux_in[ws.dims.idx_fx_xyz(ix, iy, iz)]) * ws.inv_dx;
            const double eyy = (uy_in[ws.dims.idx_fy_xyz(ix, iyp, iz)] - uy_in[ws.dims.idx_fy_xyz(ix, iy, iz)]) * ws.inv_dy;
            const double ezz = ws.plane_stress_2d ? 0.0 :
                ((uz_in[ws.dims.idx_fz_xyz(ix, iy, izp)] - uz_in[ws.dims.idx_fz_xyz(ix, iy, iz)]) * ws.inv_dz);

            auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ws.fy_ny + y_) * ws.nx + ix; };
            auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ws.ny + iy) * ws.fx_nx + x_; };
            auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ws.fy_ny + y_) * ws.fx_nx + x_; };

            double g_yz = 0.0, g_xz = 0.0, g_xy = 0.0;
            double om_yz = 0.0, om_xz = 0.0, om_xy = 0.0;
            const uint64_t xy_ids[4] = {e_xy(ix, iy), e_xy(ixp, iy), e_xy(ix, iyp), e_xy(ixp, iyp)};
            for (int k = 0; k < 4; ++k) {
                double ep = 0.0, om = 0.0;
                eval_edge_kin_at(ws, kEdgeXy, xy_ids[k], ux_in, uy_in, uz_in,
                                 gamma_full.data(), hom_dir, ep, need_rot ? &om : nullptr);
                g_xy += 0.5 * ep;
                om_xy += 0.25 * om;
            }
            if (!ws.plane_stress_2d) {
                const uint64_t yz_ids[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
                const uint64_t xz_ids[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
                for (int k = 0; k < 4; ++k) {
                    double ep = 0.0, om = 0.0;
                    eval_edge_kin_at(ws, kEdgeYz, yz_ids[k], ux_in, uy_in, uz_in,
                                     gamma_full.data(), hom_dir, ep, need_rot ? &om : nullptr);
                    g_yz += 0.5 * ep;
                    om_yz += 0.25 * om;
                    eval_edge_kin_at(ws, kEdgeXz, xz_ids[k], ux_in, uy_in, uz_in,
                                     gamma_full.data(), hom_dir, ep, need_rot ? &om : nullptr);
                    g_xz += 0.5 * ep;
                    om_xz += 0.25 * om;
                }
            }
            const double ev[6] = {exx, eyy, ezz, g_yz, g_xz, g_xy};
            const double th = ws.theta_cell[c];
            double p_src[6]{};
            if (include_rhs) {
                if (m_mech_global != nullptr) {
                    magnetic_cell_stress(mat, ws.magnetic_quadrature(), c, m_mech_global, p_src);
                }
                if (cell_drv_ptr != nullptr) {
                    for (int j = 0; j < 6; ++j) p_src[j] += cell_drv_ptr[6u * c + j];
                }
                if (static_stress != nullptr) {
                    for (int j = 0; j < 6; ++j) p_src[j] += static_stress[6u * c + j];
                }
            }

            if (need_rot) {
                double sr_out[3] = {0.0, 0.0, 0.0};
                if (mat.include_shape_rotation && m_mech_global != nullptr) {
                    const double om[3] = {om_yz, om_xz, om_xy};
                    double e_sh_dummy = 0.0, ss_sh[6]{}, sr_sh[3]{};
                    eval_shape_rotation_cell_cpu(
                        mat, ws.magnetic_quadrature(), c, m_mech_global, ev, om, !include_rhs,
                        e_sh_dummy, ss_sh, sr_sh);
                    for (int k = 0; k < 6; ++k) p_src[k] += ss_sh[k];
                    for (int k = 0; k < 3; ++k) sr_out[k] += sr_sh[k];
                }
                if (mat.include_rotation) {
                    const double om[3] = {om_yz, om_xz, om_xy};
                    double sr[3]{};
                    magnetic_cell_rotation(mat, ws.magnetic_quadrature(), c, m_mech_global, om, sr);
                    if (!include_rhs) {
                        const double om0[3] = {0.0, 0.0, 0.0};
                        double sr0[3]{};
                        magnetic_cell_rotation(mat, ws.magnetic_quadrature(), c, m_mech_global, om0, sr0);
                        for (int k = 0; k < 3; ++k) sr_out[k] += sr[k] - sr0[k];
                    } else {
                        for (int k = 0; k < 3; ++k) sr_out[k] += sr[k];
                    }
                }
                tc_rot[3u * ti + 0u] = sr_out[0];
                tc_rot[3u * ti + 1u] = sr_out[1];
                tc_rot[3u * ti + 2u] = sr_out[2];
            }

            if (ws.plane_stress_2d) {
                const double ea[3] = {ev[0], ev[1], ev[5]};
                double sa2 = p_src[5];
                if (include_rhs) {
                    const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
                    double inv_soo[3]{};
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
                    for (int j = 0; j < 3; ++j) sa2 -= mat.ps2d_c_io[2][j] * inv_soo[j];
                }
                sa2 += th * (mat.ps2d_c_in_eff[2][0] * ea[0] + mat.ps2d_c_in_eff[2][1] * ea[1]);
                tc_anis[3u * ti + 0u] = 0.0;
                tc_anis[3u * ti + 1u] = 0.0;
                tc_anis[3u * ti + 2u] = sa2;
            } else {
                for (int a = 0; a < 3; ++a) {
                    const int row = a + 3;
                    double sh = p_src[row];
                    if (mat.has_aniso_coupling) {
                        double sum = 0.0;
                        for (int j = 0; j < 6; ++j) sum += mat.delta_c_anis[row][j] * ev[j];
                        sh += th * sum;
                    }
                    tc_anis[3u * ti + a] = sh;
                }
            }
        }

        std::fill(grad_owned.begin(), grad_owned.end(), 0.0);
        for (size_t oi = 0; oi < n_own; ++oi) {
            const uint32_t gi = owned_ghost_indices_[oi];
            const auto &gref = ws.ghost_edges[gi];
            const auto &e = ws.edges[gref.family][gref.edge_idx];
            if (e.kind == kEdgeAir || e.n_mech == 0u) continue;
            const double inv_n = 1.0 / static_cast<double>(e.n_mech);
            double sum_sym = 0.0, sum_rot = 0.0;
            for (uint8_t k = 0; k < e.n_mech && k < 4u; ++k) {
                const int32_t ti = owned_ghost_cell_local_idx_[4u * oi + k];
                if (ti < 0) continue;
                sum_sym += tc_anis[3u * static_cast<size_t>(ti) + gref.family];
                if (need_rot) sum_rot += tc_rot[3u * static_cast<size_t>(ti) + gref.family];
            }
            if (need_rot) {
                for (uint8_t k = 0; k < e.opp_corner_count && k < 4u; ++k) {
                    const int32_t ti = owned_ghost_opp_local_idx_[4u * oi + k];
                    if (ti < 0) continue;
                    sum_rot += tc_rot[3u * static_cast<size_t>(ti) + gref.family];
                }
            }
            const double s_sym = inv_n * sum_sym + 2.0 * e.c_eff * gamma_full[gi];
            const double s_rot = (need_rot && e.kind != kEdgeCornerBothFree) ? (inv_n * sum_rot) : 0.0;

            double t_target = 0.0;
            if (include_rhs) {
                const double dtp = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 0u] : 0.0;
                const double dtq = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 1u] : 0.0;
                const double tp = gref.static_t_p_on_q + dtp;
                const double tq = gref.static_t_q_on_p + dtq;
                if (e.kind == kEdgeGhostQ) t_target = static_cast<double>(e.sign_q) * tp;
                else if (e.kind == kEdgeGhostP) t_target = static_cast<double>(e.sign_p) * tq;
                else t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);
            }
            double lhs_stress = s_sym;
            if (e.kind == kEdgeGhostQ) lhs_stress = s_sym + s_rot;
            else if (e.kind == kEdgeGhostP) lhs_stress = s_sym - s_rot;
            grad_owned[oi] = 2.0 * e.volume * (lhs_stress - t_target);
        }
    };

    auto dist_dot = [&](const std::vector<double> &a, const std::vector<double> &b) -> double {
        const double loc = deterministic_tree_dot_f64(a.data(), b.data(), static_cast<uint64_t>(a.size()));
        double glob = 0.0;
        deterministic_allreduce_sum(loc, glob);
        return glob;
    };

    auto &rhs_own = rhs_own_;
    auto &diag_own = diag_own_;
    auto &ap_own = ap_own_;
    eval_owned_grad(g_work, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(), true, rhs_own);
    for (size_t oi = 0; oi < n_own; ++oi) {
        const uint32_t gi = owned_ghost_indices_[oi];
        const auto &gref = ws.ghost_edges[gi];
        const auto &e = ws.edges[gref.family][gref.edge_idx];
        double d = 4.0 * e.volume * e.c_eff;
        if (d <= 0.0) d = 1.0;
        diag_own[oi] = d;
        rhs_own[oi] = -rhs_own[oi];
        g_work[gi] = rhs_own[oi] / d;
    }

    const double rhs_norm = std::sqrt(std::max(dist_dot(rhs_own, rhs_own), 0.0));
    constexpr double kGhostRtol = 1.0e-14;
    const double tol = kGhostRtol * rhs_norm;
    if (rhs_norm == 0.0) return true;

    const double *zx = ws.scratch_zero_x.data();
    const double *zy = ws.scratch_zero_y.data();
    const double *zz = ws.scratch_zero_z.data();

    bool converged = false;
    for (int it = 0; it < 12; ++it) {
        eval_owned_grad(g_work, zx, zy, zz, false, ap_own);
        double loc_r2 = 0.0;
        for (size_t oi = 0; oi < n_own; ++oi) {
            const double ri = rhs_own[oi] - ap_own[oi];
            g_work[owned_ghost_indices_[oi]] += 0.85 * ri / diag_own[oi];
            loc_r2 += ri * ri;
        }
        double glob_r2 = 0.0;
        deterministic_allreduce_sum(loc_r2, glob_r2);
        if (std::sqrt(std::max(glob_r2, 0.0)) <= tol) { converged = true; break; }
    }

    eval_owned_grad(g_work, zx, zy, zz, false, ap_own);
    auto &r_own = r_own_;
    auto &z_own = z_own_;
    auto &p_own = p_own_;
    auto &p_full = p_full_scratch_;
    std::fill(p_full.begin(), p_full.end(), 0.0);
    for (size_t oi = 0; oi < n_own; ++oi) {
        r_own[oi] = rhs_own[oi] - ap_own[oi];
        z_own[oi] = r_own[oi] / diag_own[oi];
        p_own[oi] = z_own[oi];
        p_full[owned_ghost_indices_[oi]] = p_own[oi];
    }
    double r_norm = std::sqrt(std::max(dist_dot(r_own, r_own), 0.0));
    if (r_norm <= tol) converged = true;

    if (!converged) {
        double rz = dist_dot(r_own, z_own);
        const uint32_t max_b = std::min<uint32_t>(std::max<uint32_t>(ws.n_ghost + 32u, 64u), 512u);
        for (uint32_t it = 0; it < max_b; ++it) {
            eval_owned_grad(p_full, zx, zy, zz, false, ap_own);
            const double pap = dist_dot(p_own, ap_own);
            if (!std::isfinite(pap) || pap <= 1.0e-300) break;
            const double alpha = rz / pap;
            for (size_t oi = 0; oi < n_own; ++oi) {
                g_work[owned_ghost_indices_[oi]] += alpha * p_own[oi];
                r_own[oi] -= alpha * ap_own[oi];
                z_own[oi] = r_own[oi] / diag_own[oi];
            }
            r_norm = std::sqrt(std::max(dist_dot(r_own, r_own), 0.0));
            if (r_norm <= tol) { converged = true; break; }
            const double rz_new = dist_dot(r_own, z_own);
            const double beta = (std::fabs(rz) > 1.0e-300) ? (rz_new / rz) : 0.0;
            for (size_t oi = 0; oi < n_own; ++oi) {
                p_own[oi] = z_own[oi] + beta * p_own[oi];
                p_full[owned_ghost_indices_[oi]] = p_own[oi];
            }
            rz = rz_new;
        }
    }
    if (!converged) {
        err_out = "MpiCartesianColumnHalo: static distributed Variant B ghost PCG failed to converge";
        ws.last_error = err_out;
        return false;
    }
    for (uint32_t gi : owned_ghost_indices_) out_ghost[gi] = g_work[gi];
    exchange_ghost_slabs(out_ghost);
    return true;
#endif
}

bool MpiCartesianColumnHalo::distributed_verlet_substep(
    CpuHpcWorkspace &ws,
    const double *m_start_global,
    const double *m_end_global,
    double t_start,
    double dt_sub,
    uint64_t &out_interior_cells,
    std::string &err_out,
    const double *dm_dt_start_global,
    const double *dm_dt_end_global)
{
    out_interior_cells = 0;
#if !defined(FULLMAG_FDM_HAS_MPI) || !FULLMAG_FDM_HAS_MPI
    (void)ws; (void)m_start_global; (void)m_end_global; (void)t_start; (void)dt_sub;
    (void)dm_dt_start_global; (void)dm_dt_end_global;
    err_out = "MpiCartesianColumnHalo: built without OpenMPI support";
    return false;
#else
    if (!active_ || comm_cart_opaque_ == nullptr) {
        err_out = "MpiCartesianColumnHalo: communicator not initialized";
        return false;
    }
    if (ws.pml.enabled) {
        err_out = "UnsupportedCapability(\"fdm_cpu_native_hpc_mpi_pml_unsupported\"): ADE-CFS-PML is not supported in distributed multi-rank MPI Verlet mode";
        return false;
    }
    if (!ghost_maps_built_) {
        build_ghost_exchange_maps(ws);
    }

    MPI_Comm comm = *static_cast<MPI_Comm *>(comm_cart_opaque_);
    const SubdomainBox my_box = compute_subdomain_box(
        nx_global_, ny_global_, dims_, coords_, periodic_, halo_width_);
    const uint32_t g = static_cast<uint32_t>(halo_width_);
    const bool has_interior = (my_box.int_x1 > my_box.int_x0) && (my_box.int_y1 > my_box.int_y0);

    /* Helper 1: 8-neighbor non-blocking (u, v) halo slab exchange overlapped 100% with interior_fn!
     * Reuses pre-allocated uv_send_bufs_ / uv_recv_bufs_ (ZERO per-substep heap allocations!) */
    auto exchange_uv_with_overlap = [&](auto &&interior_fn) {
        uint32_t r_rx0[8]{}, r_rx1[8]{}, r_ry0[8]{}, r_ry1[8]{}, r_fx1[8]{}, r_fy1[8]{};
        MPI_Request reqs[16];
        for (int i = 0; i < 16; ++i) reqs[i] = MPI_REQUEST_NULL;

        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;

            uint32_t sx0, sx1, sy0, sy1, sfx1, sfy1;
            compute_halo_rect(my_box, d, g, sx0, sx1, sy0, sy1, sfx1, sfy1);
            pack_face_halo_rect(ws, sx0, sx1, sy0, sy1, sfx1, sfy1, uv_send_bufs_[d]);

            int nbr_coords[3] = {
                (coords_[0] + kNbrDx[d] + dims_[0]) % dims_[0],
                (coords_[1] + kNbrDy[d] + dims_[1]) % dims_[1],
                0
            };
            const SubdomainBox nbr_box = compute_subdomain_box(
                nx_global_, ny_global_, dims_, nbr_coords, periodic_, halo_width_);
            compute_halo_rect(nbr_box, kNbrOpp[d], g,
                              r_rx0[d], r_rx1[d], r_ry0[d], r_ry1[d], r_fx1[d], r_fy1[d]);
            const size_t n_ux = static_cast<size_t>(r_fx1[d] - r_rx0[d]) * (r_ry1[d] - r_ry0[d]) * ws.nz;
            const size_t n_uy = static_cast<size_t>(r_rx1[d] - r_rx0[d]) * (r_fy1[d] - r_ry0[d]) * ws.nz;
            const size_t n_uz = static_cast<size_t>(r_rx1[d] - r_rx0[d]) * (r_ry1[d] - r_ry0[d]) * ws.fz_nz;
            const size_t recv_len = 2u * (n_ux + n_uy + n_uz);
            if (uv_recv_bufs_[d].size() < recv_len) uv_recv_bufs_[d].resize(recv_len, 0.0);

            /* Simultaneous 8-neighbor non-blocking MPI_Irecv + MPI_Isend (16 requests) */
            MPI_Irecv(uv_recv_bufs_[d].data(), static_cast<int>(recv_len), MPI_DOUBLE,
                      neighbors_[d], 100 + kNbrOpp[d], comm, &reqs[2 * d + 0]);
            MPI_Isend(uv_send_bufs_[d].data(), static_cast<int>(uv_send_bufs_[d].size()), MPI_DOUBLE,
                      neighbors_[d], 100 + d, comm, &reqs[2 * d + 1]);
        }

        /* 100% OVERLAP: execute strictly halo-independent interior `[x0+2g, x1-2g) x [y0+2g, y1-2g)`! */
        interior_fn();

        MPI_Waitall(16, reqs, MPI_STATUSES_IGNORE);
        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
            unpack_face_halo_rect(
                ws, r_rx0[d], r_rx1[d], r_ry0[d], r_ry1[d], r_fx1[d], r_fy1[d], uv_recv_bufs_[d]);
        }
    };

    /* Helper 2: 8-neighbor O(perimeter) non-blocking ghost-slab exchange (ZERO allocs, ZERO full-grid Allreduce!) */
    auto exchange_ghost_slabs = [&](std::vector<double> &g_vec) {
        if (ws.n_ghost == 0u) return;
        MPI_Request reqs[16];
        for (int i = 0; i < 16; ++i) reqs[i] = MPI_REQUEST_NULL;
        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
            if (!recv_ghost_indices_[d].empty()) {
                MPI_Irecv(ghost_recv_bufs_[d].data(), static_cast<int>(recv_ghost_indices_[d].size()), MPI_DOUBLE,
                          neighbors_[d], 200 + kNbrOpp[d], comm, &reqs[2 * d + 0]);
            }
            if (!send_ghost_indices_[d].empty()) {
                for (size_t k = 0; k < send_ghost_indices_[d].size(); ++k) {
                    ghost_send_bufs_[d][k] = g_vec[send_ghost_indices_[d][k]];
                }
                MPI_Isend(ghost_send_bufs_[d].data(), static_cast<int>(send_ghost_indices_[d].size()), MPI_DOUBLE,
                          neighbors_[d], 200 + d, comm, &reqs[2 * d + 1]);
            }
        }
        MPI_Waitall(16, reqs, MPI_STATUSES_IGNORE);
        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL || neighbors_[d] == cart_rank_) continue;
            for (size_t k = 0; k < recv_ghost_indices_[d].size(); ++k) {
                g_vec[recv_ghost_indices_[d][k]] = ghost_recv_bufs_[d][k];
            }
        }
    };

    /* Determine whether surface ghost closure is coupled OR reads face velocities (LK shear impedance) */
    bool has_any_aniso_kv = false;
    for (size_t i = 1; i < ws.materials.size(); ++i) {
        if (ws.materials[i].has_aniso_kv) { has_any_aniso_kv = true; break; }
    }
    const bool has_barnett_ghost =
        ws.has_any_barnett && (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) &&
        (m_end_global != nullptr || m_start_global != nullptr);
    const bool has_rot_ghost =
        (ws.include_rotation || ws.has_any_shape_rotation || has_barnett_ghost) &&
        (m_end_global != nullptr || m_start_global != nullptr);
    const bool is_coupled_ghost =
        (ws.n_ghost > 0u) &&
        (ws.has_any_aniso_coupling || (ws.has_any_kv && has_any_aniso_kv) || has_rot_ghost);
    const bool need_uv_before_ghost = is_coupled_ghost || has_any_lk_ghost_;

    /* Helper 3: True distributed ghost closure strictly on owned + 8-neighbor halo slabs!
     * ZERO full-grid Allreduce, ZERO workspace clone, ZERO heap/unordered_map allocations! */
    auto solve_ghost_distributed = [&](const double *m_cur, const double *dm_dt_cur,
                                       double eval_time, bool use_visc_bdf,
                                       bool commit_bdf2_hist, bool &has_g_edot_out) -> bool {
        has_g_edot_out = false;
        if (ws.n_ghost == 0u) return true;
        if (ws.drives.has_any) cpu_hpc_eval_drives_at_time(ws, eval_time);

        const bool use_bdf = use_visc_bdf && ws.has_any_kv && dt_sub > 0.0;
        const bool bdf2 = use_bdf && can_use_bdf2_mpi(ws, dt_sub);
        const double alpha_dt = use_bdf ? ((bdf2 ? 1.5 : 1.0) / dt_sub) : 0.0;
        const bool has_cell_drv = !ws.drives.cell_entries.empty();
        const bool has_ghost_drv = !ws.drives.ghost_entries.empty();
        const bool eval_barnett = ws.has_any_barnett &&
                                  (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) &&
                                  (m_cur != nullptr);
        const bool need_rot = (ws.include_rotation || ws.has_any_shape_rotation || eval_barnett) &&
                              (m_cur != nullptr);
        const double *dm_dt_eff = (dm_dt_cur != nullptr)
            ? dm_dt_cur
            : ((ws.has_dm_dt_aos && !ws.dm_dt_aos.empty()) ? ws.dm_dt_aos.data() : nullptr);

        if (ws.ghost_eps.size() != ws.n_ghost) ws.ghost_eps.assign(ws.n_ghost, 0.0);

        if (!is_coupled_ghost) {
            /* Fast exact uncoupled closed-form closure strictly on owned ghost edges! */
            const double *static_stress = ws.static_cell_stress_voigt.empty() ? nullptr : ws.static_cell_stress_voigt.data();
            const double *cell_drv = has_cell_drv ? ws.cell_drive_stress.data() : nullptr;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t oi = 0; oi < owned_ghost_indices_.size(); ++oi) {
                const uint32_t gi = owned_ghost_indices_[oi];
                const auto &gref = ws.ghost_edges[gi];
                const auto &e = ws.edges[gref.family][gref.edge_idx];
                const uint32_t shear_v = (gref.family == kEdgeYz) ? 3u : ((gref.family == kEdgeXz) ? 4u : 5u);
                double sig_mel_in = 0.0;
                for (uint8_t k = 0; k < e.n_mech; ++k) {
                    const int32_t c = e.cells[k];
                    if (c < 0) continue;
                    const uint16_t mid = ws.material_id_mask[c];
                    if (mid == 0u) continue;
                    const auto &mat = ws.materials[mid];
                    double p_src[6]{};
                    if (m_cur != nullptr) {
                        magnetic_cell_stress(mat, ws.magnetic_quadrature(), c, m_cur, p_src);
                    }
                    if (cell_drv) for (int j = 0; j < 6; ++j) p_src[j] += cell_drv[6u * c + j];
                    if (static_stress) for (int j = 0; j < 6; ++j) p_src[j] += static_stress[6u * c + j];
                    if (ws.plane_stress_2d && gref.family == kEdgeXy) {
                        const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
                        double inv_soo[3]{};
                        for (int i = 0; i < 3; ++i)
                            for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
                        double corr = 0.0;
                        for (int j = 0; j < 3; ++j) corr += mat.ps2d_c_io[2][j] * inv_soo[j];
                        sig_mel_in += (p_src[5] - corr);
                    } else {
                        sig_mel_in += p_src[shear_v];
                    }
                }
                const double inv_n = (e.n_mech > 0u) ? (1.0 / static_cast<double>(e.n_mech)) : 1.0;
                sig_mel_in *= inv_n;

                double tp_lk = 0.0, tq_lk = 0.0;
                lk_tangential_tractions_mpi(e, ws.dims, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(), tp_lk, tq_lk);
                const double dtp = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 0u] : 0.0;
                const double dtq = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 1u] : 0.0;
                const double tp = gref.static_t_p_on_q + dtp + tp_lk;
                const double tq = gref.static_t_q_on_p + dtq + tq_lk;
                double t_target = 0.0;
                if (e.kind == kEdgeGhostQ) t_target = static_cast<double>(e.sign_q) * tp;
                else if (e.kind == kEdgeGhostP) t_target = static_cast<double>(e.sign_p) * tq;
                else t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);

                const double r_np1 = t_target - sig_mel_in;
                if (use_bdf && e.eta_eff > 0.0) {
                    ws.ghost_eps[gi] = bdf_step_scalar_cpu(
                        e.c_eff, e.eta_eff, r_np1,
                        ws.bdf2_hist[2u * gi + 0u], ws.bdf2_hist[2u * gi + 1u], dt_sub, bdf2);
                } else {
                    ws.ghost_eps[gi] = (e.c_eff > 0.0) ? (r_np1 / (2.0 * e.c_eff)) : 0.0;
                }
            }
            exchange_ghost_slabs(ws.ghost_eps);
        } else {
            /* Coupled surface K_gg * gamma = r_g via distributed 8-neighbor-slab Variant A -> B PCG
             * using precomputed ghost_touch_cells_ & persistent scratch (ZERO hot-loop heap allocs!) */
            const size_t n_own = owned_ghost_indices_.size();
            const size_t n_tc = ghost_touch_cells_.size();
            auto &tc_anis = tc_anis_;
            auto &tc_rot = tc_rot_;
            auto &g_work = g_work_scratch_;
            auto &g_edot_tmp = g_edot_tmp_scratch_;

            auto eval_owned_grad = [&](std::vector<double> &gamma_full,
                                       const double *ux_in, const double *uy_in, const double *uz_in,
                                       const double *vx_in, const double *vy_in, const double *vz_in,
                                       bool include_rhs,
                                       std::vector<double> &grad_owned) {
                exchange_ghost_slabs(gamma_full);
                if (use_bdf) {
                    for (uint32_t gi : owned_ghost_indices_) {
                        if (!include_rhs) {
                            g_edot_tmp[gi] = alpha_dt * gamma_full[gi];
                        } else {
                            const double en = ws.bdf2_hist[2u * gi + 0u];
                            const double enm1 = ws.bdf2_hist[2u * gi + 1u];
                            g_edot_tmp[gi] = bdf2
                                ? ((3.0 * gamma_full[gi] - 4.0 * en + enm1) / (2.0 * dt_sub))
                                : ((gamma_full[gi] - en) / dt_sub);
                        }
                    }
                    exchange_ghost_slabs(g_edot_tmp);
                }

                const double *edot_ptr = use_bdf ? g_edot_tmp.data() : nullptr;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
                #pragma omp parallel for schedule(static)
#endif
                for (size_t ti = 0; ti < n_tc; ++ti) {
                    const uint64_t c = static_cast<uint64_t>(ghost_touch_cells_[ti]);
                    double sn[3]{}, sh[3]{}, sr[3]{};
                    eval_cell_stress_at(
                        ws, c, ux_in, uy_in, uz_in,
                        (use_bdf || (include_rhs && eval_barnett)) ? vx_in : nullptr,
                        (use_bdf || (include_rhs && eval_barnett)) ? vy_in : nullptr,
                        (use_bdf || (include_rhs && eval_barnett)) ? vz_in : nullptr,
                        gamma_full.data(), edot_ptr, m_cur,
                        use_bdf, !include_rhs, include_rhs, include_rhs && has_cell_drv, need_rot,
                        sn, sh, sr, dm_dt_eff, include_rhs && eval_barnett);
                    tc_anis[3u * ti + 0u] = sh[0];
                    tc_anis[3u * ti + 1u] = sh[1];
                    tc_anis[3u * ti + 2u] = sh[2];
                    if (need_rot) {
                        tc_rot[3u * ti + 0u] = sr[0];
                        tc_rot[3u * ti + 1u] = sr[1];
                        tc_rot[3u * ti + 2u] = sr[2];
                    }
                }

                std::fill(grad_owned.begin(), grad_owned.end(), 0.0);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
                #pragma omp parallel for schedule(static)
#endif
                for (size_t oi = 0; oi < n_own; ++oi) {
                    const uint32_t gi = owned_ghost_indices_[oi];
                    const auto &gref = ws.ghost_edges[gi];
                    const auto &e = ws.edges[gref.family][gref.edge_idx];
                    if (e.kind == kEdgeAir || e.n_mech == 0u) continue;
                    const double inv_n = 1.0 / static_cast<double>(e.n_mech);
                    double sum_sym = 0.0, sum_rot = 0.0;
                    for (uint8_t k = 0; k < e.n_mech && k < 4u; ++k) {
                        const int32_t ti = owned_ghost_cell_local_idx_[4u * oi + k];
                        if (ti < 0) continue;
                        sum_sym += tc_anis[3u * static_cast<size_t>(ti) + gref.family];
                        if (need_rot) sum_rot += tc_rot[3u * static_cast<size_t>(ti) + gref.family];
                    }
                    if (need_rot) {
                        for (uint8_t k = 0; k < e.opp_corner_count && k < 4u; ++k) {
                            const int32_t ti = owned_ghost_opp_local_idx_[4u * oi + k];
                            if (ti < 0) continue;
                            sum_rot += tc_rot[3u * static_cast<size_t>(ti) + gref.family];
                        }
                    }
                    double s_sym = inv_n * sum_sym + 2.0 * e.c_eff * gamma_full[gi];
                    if (use_bdf && e.eta_eff > 0.0) s_sym += 2.0 * e.eta_eff * g_edot_tmp[gi];
                    const double s_rot = (need_rot && e.kind != kEdgeCornerBothFree) ? (inv_n * sum_rot) : 0.0;

                    double t_target = 0.0;
                    if (include_rhs) {
                        double tp_lk = 0.0, tq_lk = 0.0;
                        lk_tangential_tractions_mpi(e, ws.dims, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(), tp_lk, tq_lk);
                        const double dtp = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 0u] : 0.0;
                        const double dtq = has_ghost_drv ? ws.dyn_ghost_traction[2u * gi + 1u] : 0.0;
                        const double tp = gref.static_t_p_on_q + dtp + tp_lk;
                        const double tq = gref.static_t_q_on_p + dtq + tq_lk;
                        if (e.kind == kEdgeGhostQ) t_target = static_cast<double>(e.sign_q) * tp;
                        else if (e.kind == kEdgeGhostP) t_target = static_cast<double>(e.sign_p) * tq;
                        else t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);
                    }
                    double lhs_stress = s_sym;
                    if (e.kind == kEdgeGhostQ) lhs_stress = s_sym + s_rot;
                    else if (e.kind == kEdgeGhostP) lhs_stress = s_sym - s_rot;
                    grad_owned[oi] = 2.0 * e.volume * (lhs_stress - t_target);
                }
            };

            auto dist_dot = [&](const std::vector<double> &a, const std::vector<double> &b) -> double {
                const double loc = deterministic_tree_dot_f64(a.data(), b.data(), static_cast<uint64_t>(a.size()));
                double glob = 0.0;
                deterministic_allreduce_sum(loc, glob);
                return glob;
            };

            auto &rhs_own = rhs_own_;
            auto &diag_own = diag_own_;
            auto &ap_own = ap_own_;
            std::fill(g_work.begin(), g_work.end(), 0.0);
            eval_owned_grad(g_work, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                            ws.v.x.data(), ws.v.y.data(), ws.v.z.data(), true, rhs_own);

            for (size_t oi = 0; oi < n_own; ++oi) {
                const uint32_t gi = owned_ghost_indices_[oi];
                const auto &gref = ws.ghost_edges[gi];
                const auto &e = ws.edges[gref.family][gref.edge_idx];
                double d = 4.0 * e.volume * (e.c_eff + alpha_dt * e.eta_eff);
                if (d <= 0.0) d = 1.0;
                diag_own[oi] = d;
                rhs_own[oi] = -rhs_own[oi];
                g_work[gi] = rhs_own[oi] / d;
            }

            const double rhs_norm = std::sqrt(std::max(dist_dot(rhs_own, rhs_own), 0.0));
            constexpr double kGhostRtol = 1.0e-14;
            const double tol = kGhostRtol * rhs_norm;

            if (rhs_norm == 0.0) {
                std::fill(ws.ghost_eps.begin(), ws.ghost_eps.end(), 0.0);
            } else {
                const double *zx = ws.scratch_zero_x.data();
                const double *zy = ws.scratch_zero_y.data();
                const double *zz = ws.scratch_zero_z.data();

                /* Distributed Variant A: 12 damped Jacobi sweeps using 8-neighbor ghost slabs */
                bool converged = false;
                for (int it = 0; it < 12; ++it) {
                    eval_owned_grad(g_work, zx, zy, zz, zx, zy, zz, false, ap_own);
                    double loc_r2 = 0.0;
                    for (size_t oi = 0; oi < n_own; ++oi) {
                        const double ri = rhs_own[oi] - ap_own[oi];
                        g_work[owned_ghost_indices_[oi]] += 0.85 * ri / diag_own[oi];
                        loc_r2 += ri * ri;
                    }
                    double glob_r2 = 0.0;
                    deterministic_allreduce_sum(loc_r2, glob_r2);
                    if (std::sqrt(std::max(glob_r2, 0.0)) <= tol) { converged = true; break; }
                }

                /* True a-posteriori residual check -> Distributed Variant B SPD Jacobi-PCG */
                eval_owned_grad(g_work, zx, zy, zz, zx, zy, zz, false, ap_own);
                auto &r_own = r_own_;
                auto &z_own = z_own_;
                auto &p_own = p_own_;
                auto &p_full = p_full_scratch_;
                std::fill(p_full.begin(), p_full.end(), 0.0);
                for (size_t oi = 0; oi < n_own; ++oi) {
                    r_own[oi] = rhs_own[oi] - ap_own[oi];
                    z_own[oi] = r_own[oi] / diag_own[oi];
                    p_own[oi] = z_own[oi];
                    p_full[owned_ghost_indices_[oi]] = p_own[oi];
                }
                double r_norm = std::sqrt(std::max(dist_dot(r_own, r_own), 0.0));
                if (r_norm <= tol) converged = true;

                if (!converged) {
                    double rz = dist_dot(r_own, z_own);
                    const uint32_t max_b = std::min<uint32_t>(std::max<uint32_t>(ws.n_ghost + 32u, 64u), 512u);
                    for (uint32_t it = 0; it < max_b; ++it) {
                        eval_owned_grad(p_full, zx, zy, zz, zx, zy, zz, false, ap_own);
                        const double pap = dist_dot(p_own, ap_own);
                        if (!std::isfinite(pap) || pap <= 1.0e-300) break;
                        const double alpha = rz / pap;
                        for (size_t oi = 0; oi < n_own; ++oi) {
                            g_work[owned_ghost_indices_[oi]] += alpha * p_own[oi];
                            r_own[oi] -= alpha * ap_own[oi];
                            z_own[oi] = r_own[oi] / diag_own[oi];
                        }
                        r_norm = std::sqrt(std::max(dist_dot(r_own, r_own), 0.0));
                        if (r_norm <= tol) { converged = true; break; }
                        const double rz_new = dist_dot(r_own, z_own);
                        const double beta = (std::fabs(rz) > 1.0e-300) ? (rz_new / rz) : 0.0;
                        for (size_t oi = 0; oi < n_own; ++oi) {
                            p_own[oi] = z_own[oi] + beta * p_own[oi];
                            p_full[owned_ghost_indices_[oi]] = p_own[oi];
                        }
                        rz = rz_new;
                    }
                }
                if (!converged) {
                    err_out = "MpiCartesianColumnHalo: distributed Variant B ghost PCG failed to converge (rel_res=" +
                              std::to_string(r_norm / std::max(rhs_norm, 1.0e-300)) + ")";
                    ws.last_error = err_out;
                    return false;
                }
                for (uint32_t gi : owned_ghost_indices_) ws.ghost_eps[gi] = g_work[gi];
                exchange_ghost_slabs(ws.ghost_eps);
            }
        }

        /* Compute ghost strain-rate for KV viscosity & commit BDF2 history strictly on owned ghosts */
        if (use_bdf) {
            std::fill(g_edot_scratch_.begin(), g_edot_scratch_.end(), 0.0);
            for (uint32_t gi : owned_ghost_indices_) {
                const double en = ws.bdf2_hist[2u * gi + 0u];
                const double enm1 = ws.bdf2_hist[2u * gi + 1u];
                g_edot_scratch_[gi] = bdf2
                    ? ((3.0 * ws.ghost_eps[gi] - 4.0 * en + enm1) / (2.0 * dt_sub))
                    : ((ws.ghost_eps[gi] - en) / dt_sub);
            }
            exchange_ghost_slabs(g_edot_scratch_);
            has_g_edot_out = true;
            if (commit_bdf2_hist) {
                for (uint32_t gi : owned_ghost_indices_) {
                    ws.bdf2_hist[2u * gi + 1u] = ws.bdf2_hist[2u * gi + 0u];
                    ws.bdf2_hist[2u * gi + 0u] = ws.ghost_eps[gi];
                }
                ws.bdf2_valid_steps += 1u;
                ws.bdf2_last_dt = dt_sub;
            }
        }
        return true;
    };

    /* Helper 4: Full distributed force evaluation with 100% overlap & collar-only post-wait! */
    auto eval_forces_overlapped = [&](const double *m_cur, const double *dm_dt_cur, double eval_time,
                                      bool use_visc_bdf, bool commit_bdf2_hist,
                                      uint64_t &out_int_cells) -> bool {
        if (ws.drives.has_any) cpu_hpc_eval_drives_at_time(ws, eval_time);
        const double *dm_dt_eff = (dm_dt_cur != nullptr)
            ? dm_dt_cur
            : ((ws.has_dm_dt_aos && !ws.dm_dt_aos.empty()) ? ws.dm_dt_aos.data() : nullptr);
        bool has_g_edot = false;
        SkipRegion skip{};

        if (!need_uv_before_ghost) {
            /* Uncoupled & zero LK tangential impedance (depends ONLY on local m_cur, drives, BDF2 history):
             * 1) Pre-evaluate owned uncoupled ghost edges & exchange O(perimeter) ghost slabs
             * 2) Launch 16 non-blocking MPI_Irecv/MPI_Isend overlapped with FULL interior [x0+2g, x1-2g) x [y0+2g, y1-2g)
             * 3) After MPI_Waitall: evaluate ONLY the collar (owned \ interior)! */
            if (ws.n_ghost > 0u) {
                if (!solve_ghost_distributed(m_cur, dm_dt_eff, eval_time, use_visc_bdf, commit_bdf2_hist, has_g_edot)) return false;
            }
            const std::vector<double> *g_edot_ptr = has_g_edot ? &g_edot_scratch_ : nullptr;
            out_int_cells = has_interior
                ? (static_cast<uint64_t>(my_box.int_x1 - my_box.int_x0) *
                   static_cast<uint64_t>(my_box.int_y1 - my_box.int_y0) * ws.nz)
                : 0u;
            exchange_uv_with_overlap([&]() {
                if (has_interior) {
                    SkipRegion no_skip{};
                    eval_subdomain_region_forces(
                        ws, m_cur,
                        my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1, 0u, ws.nz,
                        my_box.int_x0, my_box.int_fx_x1, my_box.int_y0, my_box.int_y1,
                        my_box.int_y0, my_box.int_fy_y1, my_box.int_x0, my_box.int_x1,
                        my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1, 0u, ws.fz_nz,
                        ws.ghost_eps, g_edot_ptr, use_visc_bdf && ws.has_any_kv,
                        no_skip, loc_sigma_norm_, loc_anis_shear_, loc_mel_rot_, ws.fx, ws.fy, ws.fz,
                        dm_dt_eff);
                }
            });
            if (has_interior) {
                skip.active = true;
                skip.x0 = my_box.int_x0; skip.x1 = my_box.int_x1;
                skip.y0 = my_box.int_y0; skip.y1 = my_box.int_y1;
                skip.fx_x1 = my_box.int_fx_x1; skip.fy_y1 = my_box.int_fy_y1;
                skip.z0 = 0u; skip.z1 = ws.nz; skip.fz_z1 = ws.fz_nz;
            }
            /* Collar-only pass: evaluates STRICTLY owned \ interior (ZERO interior recomputation!) */
            eval_subdomain_region_forces(
                ws, m_cur,
                my_box.x0, my_box.x1, my_box.y0, my_box.y1, 0u, ws.nz,
                my_box.x0, my_box.fx_x1, my_box.y0, my_box.y1,
                my_box.y0, my_box.fy_y1, my_box.x0, my_box.x1,
                my_box.x0, my_box.x1, my_box.y0, my_box.y1, 0u, ws.fz_nz,
                ws.ghost_eps, g_edot_ptr, use_visc_bdf && ws.has_any_kv,
                skip, loc_sigma_norm_, loc_anis_shear_, loc_mel_rot_, ws.fx, ws.fy, ws.fz,
                dm_dt_eff);
        } else {
            /* Coupled anisotropic / rotational surface OR LK tangential impedance (depends on fresh u, v):
             * 1) Launch 16 non-blocking MPI_Irecv/MPI_Isend for (u, v) overlapped strictly with the
             *    precomputed ghost-free interior box `[clean_x0_, clean_x1_) x [clean_y0_, clean_y1_) x [clean_z0_, clean_z1_)`
             *    (guaranteed zero ghost-edge / air-cavity touches in its 1-cell border!)
             * 2) Report `out_int_cells` TRUTHFULLY (0 when `have_clean_int == false`!)
             * 3) After MPI_Waitall: run distributed 8-neighbor-slab ghost closure with fresh (u, v^{n+1/2})!
             * 4) Evaluate strictly the remaining owned faces (owned \ clean_interior), NEVER recomputing! */
            const bool have_clean_int =
                (clean_x1_ > clean_x0_) && (clean_y1_ > clean_y0_) && (clean_z1_ > clean_z0_);
            out_int_cells = have_clean_int
                ? (static_cast<uint64_t>(clean_x1_ - clean_x0_) *
                   static_cast<uint64_t>(clean_y1_ - clean_y0_) *
                   static_cast<uint64_t>(clean_z1_ - clean_z0_))
                : 0u;
            exchange_uv_with_overlap([&]() {
                if (have_clean_int) {
                    SkipRegion no_skip{};
                    eval_subdomain_region_forces(
                        ws, m_cur,
                        clean_x0_, clean_x1_, clean_y0_, clean_y1_, clean_z0_, clean_z1_,
                        clean_x0_, clean_fx_x1_, clean_y0_, clean_y1_,
                        clean_y0_, clean_fy_y1_, clean_x0_, clean_x1_,
                        clean_x0_, clean_x1_, clean_y0_, clean_y1_, clean_z0_, clean_fz_z1_,
                        ws.ghost_eps, nullptr, use_visc_bdf && ws.has_any_kv,
                        no_skip, loc_sigma_norm_, loc_anis_shear_, loc_mel_rot_, ws.fx, ws.fy, ws.fz,
                        dm_dt_eff);
                }
            });
            if (!solve_ghost_distributed(m_cur, dm_dt_eff, eval_time, use_visc_bdf, commit_bdf2_hist, has_g_edot)) return false;
            const std::vector<double> *g_edot_ptr = has_g_edot ? &g_edot_scratch_ : nullptr;
            if (have_clean_int) {
                skip.active = true;
                skip.x0 = clean_x0_; skip.x1 = clean_x1_;
                skip.y0 = clean_y0_; skip.y1 = clean_y1_;
                skip.fx_x1 = clean_fx_x1_; skip.fy_y1 = clean_fy_y1_;
                skip.z0 = clean_z0_; skip.z1 = clean_z1_; skip.fz_z1 = clean_fz_z1_;
            }
            eval_subdomain_region_forces(
                ws, m_cur,
                my_box.x0, my_box.x1, my_box.y0, my_box.y1, 0u, ws.nz,
                my_box.x0, my_box.fx_x1, my_box.y0, my_box.y1,
                my_box.y0, my_box.fy_y1, my_box.x0, my_box.x1,
                my_box.x0, my_box.x1, my_box.y0, my_box.y1, 0u, ws.fz_nz,
                ws.ghost_eps, g_edot_ptr, use_visc_bdf && ws.has_any_kv,
                skip, loc_sigma_norm_, loc_anis_shear_, loc_mel_rot_, ws.fx, ws.fy, ws.fz,
                dm_dt_eff);
        }
        return true;
    };

    /* Compute initial forces if not valid (e.g. step 0 or after snapshot_restore) */
    if (!ws.forces_valid) {
        uint64_t dummy_int = 0;
        if (!eval_forces_overlapped(m_start_global, dm_dt_start_global, t_start, ws.has_any_kv, false, dummy_int)) {
            return false;
        }
        ws.forces_valid = true;
    }

    const double half_dt = 0.5 * dt_sub;
    const uint64_t off_y = ws.n_fx;
    const uint64_t off_z = ws.n_fx + ws.n_fy;

    /* 1. Owned-only Half-Kick 1 + Drift (updating strictly owned faces of this rank!) */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t iz = 0; iz < ws.nz; ++iz) {
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ix;
                const uint64_t p = ws.dims.idx_fx_xyz(ix, iy, iz);
                const auto &info = ws.faces_x[f];
                if (!info.active) { ws.u.x[p] = 0.0; ws.v.x[p] = 0.0; }
                else if (info.is_dirichlet) { ws.u.x[p] = info.dirichlet_value; ws.v.x[p] = 0.0; }
                else {
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    const double th = mpi_thermal_impulse(ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed,
                                                          ws.subcycle_step_id, 1u, f, info.thermal_mass_damping, info.mass, dt_sub);
                    const double vh = ((1.0 - c_half) * ws.v.x[p] + (half_dt / info.mass) * ws.fx[f] + th) / (1.0 + c_half);
                    ws.v.x[p] = vh;
                    ws.u.x[p] += dt_sub * vh;
                }
            }
        }
        for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.nx + ix;
                const uint64_t p = ws.dims.idx_fy_xyz(ix, iy, iz);
                const auto &info = ws.faces_y[f];
                if (!info.active) { ws.u.y[p] = 0.0; ws.v.y[p] = 0.0; }
                else if (info.is_dirichlet) { ws.u.y[p] = info.dirichlet_value; ws.v.y[p] = 0.0; }
                else {
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    const double th = mpi_thermal_impulse(ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed,
                                                          ws.subcycle_step_id, 1u, off_y + f, info.thermal_mass_damping, info.mass, dt_sub);
                    const double vh = ((1.0 - c_half) * ws.v.y[p] + (half_dt / info.mass) * ws.fy[f] + th) / (1.0 + c_half);
                    ws.v.y[p] = vh;
                    ws.u.y[p] += dt_sub * vh;
                }
            }
        }
    }
    if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint32_t iz = 0; iz < ws.fz_nz; ++iz) {
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix;
                    const uint64_t p = ws.dims.idx_fz_xyz(ix, iy, iz);
                    const auto &info = ws.faces_z[f];
                    if (!info.active) { ws.u.z[p] = 0.0; ws.v.z[p] = 0.0; }
                    else if (info.is_dirichlet) { ws.u.z[p] = info.dirichlet_value; ws.v.z[p] = 0.0; }
                    else {
                        const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                        const double c_half = 0.25 * gamma * dt_sub;
                        const double th = mpi_thermal_impulse(ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed,
                                                              ws.subcycle_step_id, 1u, off_z + f, info.thermal_mass_damping, info.mass, dt_sub);
                        const double vh = ((1.0 - c_half) * ws.v.z[p] + (half_dt / info.mass) * ws.fz[f] + th) / (1.0 + c_half);
                        ws.v.z[p] = vh;
                        ws.u.z[p] += dt_sub * vh;
                    }
                }
            }
        }
    }

    /* 2. Force evaluation at (u^{n+1}, v^{n+1/2}, m_end, t_start + dt_sub) with 100% overlap & collar-only pass! */
    if (!eval_forces_overlapped(m_end_global, dm_dt_end_global, t_start + dt_sub, ws.has_any_kv, true, out_interior_cells)) {
        return false;
    }
    last_interior_cells_ = out_interior_cells;
    ws.forces_valid = true;

    /* 3. Owned-only Half-Kick 2 */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t iz = 0; iz < ws.nz; ++iz) {
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ix;
                const auto &info = ws.faces_x[f];
                if (info.active && !info.is_dirichlet) {
                    const uint64_t p = ws.dims.idx_fx_xyz(ix, iy, iz);
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    const double th = mpi_thermal_impulse(ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed,
                                                          ws.subcycle_step_id, 2u, f, info.thermal_mass_damping, info.mass, dt_sub);
                    ws.v.x[p] = ((1.0 - c_half) * ws.v.x[p] + (half_dt / info.mass) * ws.fx[f] + th) / (1.0 + c_half);
                }
            }
        }
        for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.nx + ix;
                const auto &info = ws.faces_y[f];
                if (info.active && !info.is_dirichlet) {
                    const uint64_t p = ws.dims.idx_fy_xyz(ix, iy, iz);
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    const double th = mpi_thermal_impulse(ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed,
                                                          ws.subcycle_step_id, 2u, off_y + f, info.thermal_mass_damping, info.mass, dt_sub);
                    ws.v.y[p] = ((1.0 - c_half) * ws.v.y[p] + (half_dt / info.mass) * ws.fy[f] + th) / (1.0 + c_half);
                }
            }
        }
    }
    if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint32_t iz = 0; iz < ws.fz_nz; ++iz) {
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix;
                    const auto &info = ws.faces_z[f];
                    if (info.active && !info.is_dirichlet) {
                        const uint64_t p = ws.dims.idx_fz_xyz(ix, iy, iz);
                        const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                        const double c_half = 0.25 * gamma * dt_sub;
                        const double th = mpi_thermal_impulse(ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed,
                                                              ws.subcycle_step_id, 2u, off_z + f, info.thermal_mass_damping, info.mass, dt_sub);
                        ws.v.z[p] = ((1.0 - c_half) * ws.v.z[p] + (half_dt / info.mass) * ws.fz[f] + th) / (1.0 + c_half);
                    }
                }
            }
        }
    }

    /* Final 8-neighbor velocity halo refresh so post-step kinetic energy & field readbacks on owned cells
     * see exact neighbor-face velocities at the rank seam! */
    exchange_uv_with_overlap([]() {});

    ws.subcycle_step_id += 1u;
    return true;
#endif
}

bool MpiCartesianColumnHalo::exchange_and_overlap_verlet_step(
    CpuHpcWorkspace & /*global_ref_ws*/,
    CpuHpcWorkspace &local_ws,
    const double *m_start_global,
    const double *m_end_global,
    double t_start,
    double dt_sub,
    uint64_t &out_interior_cells,
    std::string &err_out)
{
    return distributed_verlet_substep(
        local_ws, m_start_global, m_end_global, t_start, dt_sub, out_interior_cells, err_out);
}

bool MpiCartesianColumnHalo::run_distributed_parity_check(
    const CpuHpcWorkspace &reference_template,
    const std::vector<double> &m_mech,
    int n_steps,
    double dt_sub,
    MpiHaloParityMetrics &out_metrics,
    std::string &err_out)
{
    out_metrics = MpiHaloParityMetrics{};
    MpiCartesianColumnHalo halo;
    if (!halo.init(reference_template.nx, reference_template.ny, reference_template.nz,
                   reference_template.periodic, 2 /* g = 2 */, err_out)) {
        return false;
    }

    out_metrics.mpi_ranks = halo.world_size();
    out_metrics.mpi_grid[0] = halo.dims()[0];
    out_metrics.mpi_grid[1] = halo.dims()[1];
    out_metrics.mpi_grid[2] = halo.dims()[2];
    out_metrics.halo_width = halo.halo_width();
    out_metrics.global_n_dof = reference_template.n_dof;

    double min_theta = 1.0;
    uint64_t glob_active = 0;
    for (uint64_t c = 0; c < reference_template.n_cells; ++c) {
        if (reference_template.material_id_mask[c] != 0u) {
            glob_active++;
            min_theta = std::min(min_theta, reference_template.theta_cell[c]);
        }
    }
    out_metrics.global_active_cells = glob_active;
    out_metrics.min_theta_c_interface = min_theta;

    /* Clone two independent workspaces: 1-rank global oracle vs distributed MPI column halo! */
    CpuHpcWorkspace ws_ref = clone_workspace_for_parity_oracle(reference_template);
    CpuHpcWorkspace ws_mpi = clone_workspace_for_parity_oracle(reference_template);
    ws_ref.mpi_halo.reset(); /* Strictly 1-rank local oracle */
    ws_mpi.mpi_halo.reset();
    halo.build_ghost_exchange_maps(ws_mpi);

    /* Count strictly disjoint owned DOFs and owned active cells per rank */
    const SubdomainBox my_box = compute_subdomain_box(
        reference_template.nx, reference_template.ny,
        halo.dims(), halo.coords(), reference_template.periodic, halo.halo_width());

    uint64_t my_owned_dofs = 0;
    for (uint32_t iz = 0; iz < reference_template.nz; ++iz) {
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
            for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.fx_nx + ix;
                if (reference_template.faces_x[f].dof_idx >= 0) my_owned_dofs++;
            }
        for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy)
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.fy_ny + iy) * reference_template.nx + ix;
                if (reference_template.faces_y[f].dof_idx >= 0) my_owned_dofs++;
            }
    }
    if (!reference_template.plane_stress_2d) {
        for (uint32_t iz = 0; iz < reference_template.fz_nz; ++iz)
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.nx + ix;
                    if (reference_template.faces_z[f].dof_idx >= 0) my_owned_dofs++;
                }
    }

    uint64_t my_owned_cells = 0;
    for (uint32_t iz = 0; iz < reference_template.nz; ++iz)
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.nx + ix;
                if (reference_template.material_id_mask[c] != 0u) my_owned_cells++;
            }

    /* Run `n_steps` of 1-rank Verlet vs distributed (Px x Py x 1) g=2 column-halo Verlet! */
    uint64_t my_interior_cells = 0;
    for (int s = 0; s < n_steps; ++s) {
        const double ts = static_cast<double>(s) * dt_sub;
        if (!cpu_hpc_verlet_substep(ws_ref, m_mech.data(), m_mech.data(), ts, dt_sub)) {
            err_out = ws_ref.last_error.empty() ? "1-rank oracle verlet substep failed" : ws_ref.last_error;
            return false;
        }
        if (!halo.distributed_verlet_substep(ws_mpi, m_mech.data(), m_mech.data(), ts, dt_sub, my_interior_cells, err_out)) {
            return false;
        }
    }

    if (!cpu_hpc_eval_h_mel_and_energies(ws_ref, m_mech.data(), static_cast<double>(n_steps) * dt_sub, nullptr, false)) {
        err_out = "1-rank oracle energy eval failed";
        return false;
    }

#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
    MPI_Comm comm = *static_cast<MPI_Comm *>(halo.comm_cart_opaque_);
    unsigned long long sum_dofs = 0, sum_cells = 0, min_int = 0;
    unsigned long long my_d = my_owned_dofs, my_c = my_owned_cells, my_i = my_interior_cells;
    MPI_Allreduce(&my_d, &sum_dofs, 1, MPI_UNSIGNED_LONG_LONG, MPI_SUM, comm);
    MPI_Allreduce(&my_c, &sum_cells, 1, MPI_UNSIGNED_LONG_LONG, MPI_SUM, comm);
    MPI_Allreduce(&my_i, &min_int, 1, MPI_UNSIGNED_LONG_LONG, MPI_MIN, comm);
    out_metrics.sum_owned_dofs = static_cast<uint64_t>(sum_dofs);
    out_metrics.sum_owned_cells = static_cast<uint64_t>(sum_cells);
    out_metrics.min_interior_cells_per_rank = static_cast<uint64_t>(min_int);

    /* Compare strictly owned DOFs on every rank against 1-rank oracle (NO full-grid Allreduce!) */
    double loc_du2 = 0.0, loc_u2 = 0.0;
    double loc_dv2 = 0.0, loc_v2 = 0.0;
    double loc_df2 = 0.0, loc_f2 = 0.0;
    KahanSum my_fb[3], ref_fb_loc[3];

    for (uint32_t iz = 0; iz < reference_template.nz; ++iz) {
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.fx_nx + ix;
                if (reference_template.faces_x[f].dof_idx < 0) continue;
                const uint64_t p = ws_mpi.dims.idx_fx_xyz(ix, iy, iz);
                const double du = ws_mpi.u.x[p] - ws_ref.u.x[p];
                const double dv = ws_mpi.v.x[p] - ws_ref.v.x[p];
                const double df = ws_mpi.fx[f] - ws_ref.fx[f];
                loc_du2 += du * du; loc_u2 += ws_ref.u.x[p] * ws_ref.u.x[p];
                loc_dv2 += dv * dv; loc_v2 += ws_ref.v.x[p] * ws_ref.v.x[p];
                loc_df2 += df * df; loc_f2 += ws_ref.fx[f] * ws_ref.fx[f];
                my_fb[0].add(ws_mpi.fx[f]);
                ref_fb_loc[0].add(ws_ref.fx[f]);
            }
        }
        for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.fy_ny + iy) * reference_template.nx + ix;
                if (reference_template.faces_y[f].dof_idx < 0) continue;
                const uint64_t p = ws_mpi.dims.idx_fy_xyz(ix, iy, iz);
                const double du = ws_mpi.u.y[p] - ws_ref.u.y[p];
                const double dv = ws_mpi.v.y[p] - ws_ref.v.y[p];
                const double df = ws_mpi.fy[f] - ws_ref.fy[f];
                loc_du2 += du * du; loc_u2 += ws_ref.u.y[p] * ws_ref.u.y[p];
                loc_dv2 += dv * dv; loc_v2 += ws_ref.v.y[p] * ws_ref.v.y[p];
                loc_df2 += df * df; loc_f2 += ws_ref.fy[f] * ws_ref.fy[f];
                my_fb[1].add(ws_mpi.fy[f]);
                ref_fb_loc[1].add(ws_ref.fy[f]);
            }
        }
    }
    if (!reference_template.plane_stress_2d) {
        for (uint32_t iz = 0; iz < reference_template.fz_nz; ++iz) {
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.nx + ix;
                    if (reference_template.faces_z[f].dof_idx < 0) continue;
                    const uint64_t p = ws_mpi.dims.idx_fz_xyz(ix, iy, iz);
                    const double du = ws_mpi.u.z[p] - ws_ref.u.z[p];
                    const double dv = ws_mpi.v.z[p] - ws_ref.v.z[p];
                    const double df = ws_mpi.fz[f] - ws_ref.fz[f];
                    loc_du2 += du * du; loc_u2 += ws_ref.u.z[p] * ws_ref.u.z[p];
                    loc_dv2 += dv * dv; loc_v2 += ws_ref.v.z[p] * ws_ref.v.z[p];
                    loc_df2 += df * df; loc_f2 += ws_ref.fz[f] * ws_ref.fz[f];
                    my_fb[2].add(ws_mpi.fz[f]);
                    ref_fb_loc[2].add(ws_ref.fz[f]);
                }
            }
        }
    }

    double g_du2 = 0.0, g_u2 = 0.0, g_dv2 = 0.0, g_v2 = 0.0, g_df2 = 0.0, g_f2 = 0.0;
    halo.deterministic_allreduce_sum(loc_du2, g_du2);
    halo.deterministic_allreduce_sum(loc_u2, g_u2);
    halo.deterministic_allreduce_sum(loc_dv2, g_dv2);
    halo.deterministic_allreduce_sum(loc_v2, g_v2);
    halo.deterministic_allreduce_sum(loc_df2, g_df2);
    halo.deterministic_allreduce_sum(loc_f2, g_f2);

    out_metrics.rel_u_diff = std::sqrt(std::max(g_du2, 0.0)) / std::max(std::sqrt(std::max(g_u2, 0.0)), 1.0e-30);
    out_metrics.rel_v_diff = std::sqrt(std::max(g_dv2, 0.0)) / std::max(std::sqrt(std::max(g_v2, 0.0)), 1.0e-30);
    out_metrics.rel_residual_diff = std::sqrt(std::max(g_df2, 0.0)) / std::max(std::sqrt(std::max(g_f2, 0.0)), 1.0e-30);

    double mpi_fb[3]{}, ref_fb[3]{};
    for (int a = 0; a < 3; ++a) {
        halo.deterministic_allreduce_sum(my_fb[a].value(), mpi_fb[a]);
        halo.deterministic_allreduce_sum(ref_fb_loc[a].value(), ref_fb[a]);
    }
    const double fb_diff = std::sqrt(
        (mpi_fb[0] - ref_fb[0]) * (mpi_fb[0] - ref_fb[0]) +
        (mpi_fb[1] - ref_fb[1]) * (mpi_fb[1] - ref_fb[1]) +
        (mpi_fb[2] - ref_fb[2]) * (mpi_fb[2] - ref_fb[2]));
    const double fb_ref_norm = std::max(std::sqrt(std::max(g_f2, 0.0)), 1.0e-30);
    out_metrics.rel_force_balance_diff = fb_diff / fb_ref_norm;

    /* Evaluate distributed energies directly on owned cells of ws_mpi via ws_mpi.mpi_halo! */
    ws_mpi.mpi_halo = std::make_unique<MpiCartesianColumnHalo>();
    if (!ws_mpi.mpi_halo->init(ws_mpi.nx, ws_mpi.ny, ws_mpi.nz, ws_mpi.periodic, halo.halo_width(), err_out)) {
        return false;
    }
    if (!cpu_hpc_eval_h_mel_and_energies(ws_mpi, m_mech.data(), static_cast<double>(n_steps) * dt_sub, nullptr, false)) {
        err_out = "distributed energy eval failed";
        return false;
    }
    out_metrics.rel_e_el_diff = std::fabs(ws_mpi.last_e_el - ws_ref.last_e_el) / std::max(std::fabs(ws_ref.last_e_el), 1.0e-30);
    out_metrics.rel_e_kin_diff = std::fabs(ws_mpi.last_e_kin_el - ws_ref.last_e_kin_el) / std::max(std::fabs(ws_ref.last_e_kin_el), 1.0e-30);
    out_metrics.rel_e_mel_diff = std::fabs(ws_mpi.last_e_mel - ws_ref.last_e_mel) / std::max(std::fabs(ws_ref.last_e_mel), 1.0e-30);
    out_metrics.measured_against_serial = true;
    ws_mpi.mpi_halo.reset();
#else
    out_metrics.sum_owned_dofs = my_owned_dofs;
    out_metrics.sum_owned_cells = my_owned_cells;
    out_metrics.min_interior_cells_per_rank = my_interior_cells;
#endif
    return true;
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
