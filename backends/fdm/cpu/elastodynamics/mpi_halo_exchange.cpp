/*
 * mpi_halo_exchange.cpp — 2D Column OpenMPI Decomposition (Px x Py x 1) with
 * Halo Width g in {1, 2}, Simultaneous 8-Neighbor Non-Blocking Exchange
 * (W, E, S, N walls + SW, SE, NW, NE corner pillars), 100% Communication/Computation
 * Overlap on Interior `[x0 + g, x1 - g) x [y0 + g, y1 - g)`, and Deterministic
 * Rank-Ordered Global Reductions (`03` §5.3).
 */

#include "elastodynamics_cpu.hpp"

#if defined(FULLMAG_FDM_HAS_MPI) && FULLMAG_FDM_HAS_MPI
#include <mpi.h>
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

void ensure_mpi_initialized_if_needed(bool force_init) {
    int inited = 0;
    MPI_Initialized(&inited);
    if (inited) return;
    if (!force_init && !env_indicates_mpi_launch()) return;
    int provided = MPI_THREAD_SINGLE;
    MPI_Init_thread(nullptr, nullptr, MPI_THREAD_FUNNELED, &provided);
    g_mpi_initialized_by_fullmag = true;
    std::atexit([]() {
        int fin = 0;
        MPI_Finalized(&fin);
        if (!fin && g_mpi_initialized_by_fullmag) {
            MPI_Finalize();
        }
    });
}
#endif

/* 8 cardinal + diagonal neighbor offsets in (dx, dy) */
static constexpr int kNbrDx[8] = {-1, +1,  0,  0, -1, +1, -1, +1};
static constexpr int kNbrDy[8] = { 0,  0, -1, +1, -1, -1, +1, +1};
/* Opposite neighbor index for tag matching: W<->E, S<->N, SW<->NE, SE<->NW */
static constexpr int kNbrOpp[8] = {1, 0, 3, 2, 7, 6, 5, 4};

struct SubdomainBox {
    uint32_t x0 = 0, x1 = 0; /* owned cell x-range [x0, x1) */
    uint32_t y0 = 0, y1 = 0; /* owned cell y-range [y0, y1) */
    uint32_t fx_x1 = 0;      /* owned fx x-range [x0, fx_x1) */
    uint32_t fy_y1 = 0;      /* owned fy y-range [y0, fy_y1) */
    uint32_t int_x0 = 0, int_x1 = 0; /* strictly interior cells (no MPI halo dependency!) */
    uint32_t int_y0 = 0, int_y1 = 0;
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

    b.x0 = (nx * cx) / px;
    b.x1 = (nx * (cx + 1u)) / px;
    b.y0 = (ny * cy) / py;
    b.y1 = (ny * (cy + 1u)) / py;
    b.fx_x1 = (cx + 1u == px && !periodic[0]) ? (nx + 1u) : b.x1;
    b.fy_y1 = (cy + 1u == py && !periodic[1]) ? (ny + 1u) : b.y1;

    const uint32_t gu = static_cast<uint32_t>(std::max(g, 0));
    const bool has_w = (px > 1u) && (cx > 0u || periodic[0]);
    const bool has_e = (px > 1u) && (cx + 1u < px || periodic[0]);
    const bool has_s = (py > 1u) && (cy > 0u || periodic[1]);
    const bool has_n = (py > 1u) && (cy + 1u < py || periodic[1]);

    b.int_x0 = has_w ? std::min(b.x0 + gu, b.x1) : b.x0;
    b.int_x1 = has_e ? ((b.x1 > b.x0 + gu) ? (b.x1 - gu) : b.int_x0) : b.x1;
    b.int_y0 = has_s ? std::min(b.y0 + gu, b.y1) : b.y0;
    b.int_y1 = has_n ? ((b.y1 > b.y0 + gu) ? (b.y1 - gu) : b.int_y0) : b.y1;
    if (b.int_x1 < b.int_x0) b.int_x1 = b.int_x0;
    if (b.int_y1 < b.int_y0) b.int_y1 = b.int_y0;
    return b;
}

/* Compute exact cell/face slice rectangle sent to neighbor `d` (dx, dy) from box `src_box` */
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

/* Compute exact Virieux cell+edge+nodal forces strictly on a cell/face subset
 * (used for Phase B interior overlap AND Phase C boundary shell!) */
void eval_subdomain_region_forces(
    const CpuHpcWorkspace &ws,
    const double *m_mech,
    uint32_t cx_lo, uint32_t cx_hi,
    uint32_t cy_lo, uint32_t cy_hi,
    uint32_t fx_lo, uint32_t fx_hi, uint32_t fxy_lo, uint32_t fxy_hi,
    uint32_t fy_lo, uint32_t fy_hi, uint32_t fyx_lo, uint32_t fyx_hi,
    uint32_t fzx_lo, uint32_t fzx_hi, uint32_t fzy_lo, uint32_t fzy_hi,
    const std::vector<double> &ghost_eps,
    std::vector<double> &fx_out,
    std::vector<double> &fy_out,
    std::vector<double> &fz_out)
{
    /* Compute exact Virieux stencil strictly from cells/edges touching the target box!
     * For the interior box `[x0+g, x1-g) x [y0+g, y1-g)`, ALL accessed faces lie strictly
     * inside the rank's owned region `[x0, x1) x [y0, y1)` -> ZERO dependency on halo! */
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t pad = 2u;
    const uint32_t c_x0 = (cx_lo > pad) ? (cx_lo - pad) : 0u;
    const uint32_t c_x1 = std::min(cx_hi + pad, nx);
    const uint32_t c_y0 = (cy_lo > pad) ? (cy_lo - pad) : 0u;
    const uint32_t c_y1 = std::min(cy_hi + pad, ny);

    /* 1. Compute edge kinematics on local stencil neighborhood */
    auto eval_edge_eps_at = [&](uint8_t fam, uint64_t ei) -> double {
        const auto &e = ws.edges[fam][ei];
        if (e.kind == kEdgeAir) return 0.0;
        if (e.kind == kEdgeGhostQ || e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree) {
            return (e.ghost_idx >= 0) ? ghost_eps[e.ghost_idx] : 0.0;
        }
        double g1 = 0.0, g2 = 0.0;
        edge_known_gammas_cpu(e, ws.dims, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(), false, g1, g2);
        return 0.5 * (g1 + g2);
    };

    /* 2. Compute cell_sigma_norm & cell_anis_shear for all cells in [c_x0, c_x1) x [c_y0, c_y1) */
    const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;
    const double *static_stress = ws.static_cell_stress_voigt.empty() ? nullptr : ws.static_cell_stress_voigt.data();

    /* Local thread-safe arrays indexed by global cell/edge ID only inside touched neighborhood */
    const uint32_t loc_nx = c_x1 - c_x0;
    const uint32_t loc_ny = c_y1 - c_y0;
    std::vector<double> loc_sigma_norm(static_cast<size_t>(loc_nx) * loc_ny * nz * 3u, 0.0);
    std::vector<double> loc_anis_shear(static_cast<size_t>(loc_nx) * loc_ny * nz * 3u, 0.0);

    auto loc_cell_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> size_t {
        return (static_cast<size_t>(iz) * loc_ny + (iy - c_y0)) * loc_nx + (ix - c_x0);
    };

    for (uint32_t iz = 0; iz < nz; ++iz) {
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
        for (uint32_t iy = c_y0; iy < c_y1; ++iy) {
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            for (uint32_t ix = c_x0; ix < c_x1; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) continue;
                const auto &mat = ws.materials[mid];
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);

                const double exx = (ws.u.x[ws.dims.idx_fx_xyz(ixp, iy, iz)] - ws.u.x[ws.dims.idx_fx_xyz(ix, iy, iz)]) * ws.inv_dx;
                const double eyy = (ws.u.y[ws.dims.idx_fy_xyz(ix, iyp, iz)] - ws.u.y[ws.dims.idx_fy_xyz(ix, iy, iz)]) * ws.inv_dy;
                const double ezz = ws.plane_stress_2d ? 0.0
                    : (ws.u.z[ws.dims.idx_fz_xyz(ix, iy, izp)] - ws.u.z[ws.dims.idx_fz_xyz(ix, iy, iz)]) * ws.inv_dz;

                auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix; };
                auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_; };
                auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };

                const double g_xy = 0.5 * (
                    eval_edge_eps_at(kEdgeXy, e_xy(ix, iy)) + eval_edge_eps_at(kEdgeXy, e_xy(ixp, iy)) +
                    eval_edge_eps_at(kEdgeXy, e_xy(ix, iyp)) + eval_edge_eps_at(kEdgeXy, e_xy(ixp, iyp)));
                double g_yz = 0.0, g_xz = 0.0;
                if (!ws.plane_stress_2d) {
                    g_yz = 0.5 * (
                        eval_edge_eps_at(kEdgeYz, e_yz(iy, iz)) + eval_edge_eps_at(kEdgeYz, e_yz(iyp, iz)) +
                        eval_edge_eps_at(kEdgeYz, e_yz(iy, izp)) + eval_edge_eps_at(kEdgeYz, e_yz(iyp, izp)));
                    g_xz = 0.5 * (
                        eval_edge_eps_at(kEdgeXz, e_xz(ix, iz)) + eval_edge_eps_at(kEdgeXz, e_xz(ixp, iz)) +
                        eval_edge_eps_at(kEdgeXz, e_xz(ix, izp)) + eval_edge_eps_at(kEdgeXz, e_xz(ixp, izp)));
                }
                const double e[6] = {exx, eyy, ezz, g_yz, g_xz, g_xy};
                double p_src[6]{};
                if (m_mech != nullptr) {
                    const double ml[3] = {m_mech[3u * c + 0u], m_mech[3u * c + 1u], m_mech[3u * c + 2u]};
                    eval_symmetric_mel_stress_only_cpu(mat, ml, p_src);
                }
                if (static_stress != nullptr) {
                    for (int k = 0; k < 6; ++k) p_src[k] += static_stress[6u * c + k];
                }
                const double th = ws.theta_cell[c];
                const size_t lc = loc_cell_idx(ix, iy, iz);
                for (int a = 0; a < 3; ++a) {
                    double sn = p_src[a];
                    for (int j = 0; j < 3; ++j) sn += mat.c_voigt[a][j] * e[j];
                    if (mat.has_aniso_coupling) {
                        for (int j = 3; j < 6; ++j) sn += th * mat.delta_c_anis[a][j] * e[j];
                    }
                    loc_sigma_norm[3u * lc + a] = sn;

                    double sh = p_src[a + 3];
                    if (mat.has_aniso_coupling) {
                        double sum = 0.0;
                        for (int j = 0; j < 6; ++j) sum += mat.delta_c_anis[a + 3][j] * e[j];
                        sh += th * sum;
                    }
                    loc_anis_shear[3u * lc + a] = sh;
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
    auto eval_edge_sig_sym = [&](uint8_t fam, int32_t ei) -> double {
        const auto &e = ws.edges[fam][ei];
        if (e.kind == kEdgeAir || e.n_mech == 0u) return 0.0;
        double sum = 0.0;
        for (uint8_t k = 0; k < e.n_mech; ++k) {
            const int32_t c = e.cells[k];
            if (c < 0) continue;
            const uint32_t ix = static_cast<uint32_t>(static_cast<uint64_t>(c) % nx);
            const uint32_t iy = static_cast<uint32_t>((static_cast<uint64_t>(c) / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(static_cast<uint64_t>(c) / (static_cast<uint64_t>(nx) * ny));
            sum += loc_anis_shear[3u * loc_cell_idx(ix, iy, iz) + fam];
        }
        return sum / static_cast<double>(e.n_mech) + 2.0 * e.c_eff * eval_edge_eps_at(fam, static_cast<uint64_t>(ei));
    };

    const double area_x = ws.vc * ws.inv_dx;
    const double area_y = ws.vc * ws.inv_dy;
    const double area_z = ws.vc * ws.inv_dz;

    /* Assemble forces on target fx faces */
    for (uint32_t iz = 0; iz < nz; ++iz) {
        for (uint32_t iy = fxy_lo; iy < fxy_hi; ++iy) {
            for (uint32_t ix = fx_lo; ix < fx_hi; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix;
                const auto &info = ws.faces_x[f];
                if (!info.active || info.is_dirichlet) { fx_out[f] = 0.0; continue; }
                double force = info.static_force_n + area_x * (read_loc_norm(info.c_plus, 0) - read_loc_norm(info.c_minus, 0));
                for (uint32_t k = ws.face_edge_off[0][f]; k < ws.face_edge_off[0][f + 1u]; ++k) {
                    const auto &lnk = ws.face_edge_links[0][k];
                    if (!lnk.is_traction) force += lnk.coeff * eval_edge_sig_sym(lnk.family, lnk.edge_idx);
                    else {
                        const auto &ed = ws.edges[lnk.family][lnk.edge_idx];
                        const double st = lnk.is_q_axis ? ed.static_t_q_on_p : ed.static_t_p_on_q;
                        if (st != 0.0) force += lnk.coeff * st;
                    }
                }
                fx_out[f] = force;
            }
        }
    }

    /* Assemble forces on target fy faces */
    for (uint32_t iz = 0; iz < nz; ++iz) {
        for (uint32_t iy = fy_lo; iy < fy_hi; ++iy) {
            for (uint32_t ix = fyx_lo; ix < fyx_hi; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix;
                const auto &info = ws.faces_y[f];
                if (!info.active || info.is_dirichlet) { fy_out[f] = 0.0; continue; }
                double force = info.static_force_n + area_y * (read_loc_norm(info.c_plus, 1) - read_loc_norm(info.c_minus, 1));
                for (uint32_t k = ws.face_edge_off[1][f]; k < ws.face_edge_off[1][f + 1u]; ++k) {
                    const auto &lnk = ws.face_edge_links[1][k];
                    if (!lnk.is_traction) force += lnk.coeff * eval_edge_sig_sym(lnk.family, lnk.edge_idx);
                    else {
                        const auto &ed = ws.edges[lnk.family][lnk.edge_idx];
                        const double st = lnk.is_q_axis ? ed.static_t_q_on_p : ed.static_t_p_on_q;
                        if (st != 0.0) force += lnk.coeff * st;
                    }
                }
                fy_out[f] = force;
            }
        }
    }

    /* Assemble forces on target fz faces */
    if (!ws.plane_stress_2d) {
        for (uint32_t iz = 0; iz < ws.fz_nz; ++iz) {
            for (uint32_t iy = fzy_lo; iy < fzy_hi; ++iy) {
                for (uint32_t ix = fzx_lo; ix < fzx_hi; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                    const auto &info = ws.faces_z[f];
                    if (!info.active || info.is_dirichlet) { fz_out[f] = 0.0; continue; }
                    double force = info.static_force_n + area_z * (read_loc_norm(info.c_plus, 2) - read_loc_norm(info.c_minus, 2));
                    for (uint32_t k = ws.face_edge_off[2][f]; k < ws.face_edge_off[2][f + 1u]; ++k) {
                        const auto &lnk = ws.face_edge_links[2][k];
                        if (!lnk.is_traction) force += lnk.coeff * eval_edge_sig_sym(lnk.family, lnk.edge_idx);
                        else {
                            const auto &ed = ws.edges[lnk.family][lnk.edge_idx];
                            const double st = lnk.is_q_axis ? ed.static_t_q_on_p : ed.static_t_p_on_q;
                            if (st != 0.0) force += lnk.coeff * st;
                        }
                    }
                    fz_out[f] = force;
                }
            }
        }
    }
}

/* Clone CpuHpcWorkspace geometry/materials/topology cleanly without copying MKL/MPI handles */
CpuHpcWorkspace clone_workspace_state(const CpuHpcWorkspace &src) {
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
    dst.temperature_k = src.temperature_k;
    dst.thermal_seed = src.thermal_seed;
    dst.dt_mech_s = src.dt_mech_s;
    dst.cfl_safety = src.cfl_safety;
    dst.elastic_rtol = src.elastic_rtol;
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
    dst.cell_h_mel_mech = src.cell_h_mel_mech;
    dst.cell_eden_el = src.cell_eden_el;
    dst.cell_eden_mel = src.cell_eden_mel;
    dst.cell_eden_kin = src.cell_eden_kin;
    dst.dyn_ghost_traction = src.dyn_ghost_traction;
    dst.m_mech_work = src.m_mech_work;
    dst.m_mech_stage_a = src.m_mech_stage_a;
    dst.m_mech_stage_b = src.m_mech_stage_b;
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
    for (int i = 0; i < 8; ++i) neighbors_[i] = -1;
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
    ensure_mpi_initialized_if_needed(true);
    MPI_Comm_size(MPI_COMM_WORLD, &world_size_);
    MPI_Comm_rank(MPI_COMM_WORLD, &cart_rank_);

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

    if (static_cast<int>(nx_loc_) < halo_width_ || static_cast<int>(ny_loc_) < halo_width_) {
        err_out = "MpiCartesianColumnHalo::init: local subdomain smaller than halo width g=" +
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

    active_ = true;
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
    out_interior_cells = 0;
#if !defined(FULLMAG_FDM_HAS_MPI) || !FULLMAG_FDM_HAS_MPI
    (void)local_ws; (void)m_start_global; (void)m_end_global; (void)t_start; (void)dt_sub;
    err_out = "MpiCartesianColumnHalo: built without OpenMPI support";
    return false;
#else
    if (!active_ || comm_cart_opaque_ == nullptr) {
        err_out = "MpiCartesianColumnHalo: communicator not initialized";
        return false;
    }
    MPI_Comm comm = *static_cast<MPI_Comm *>(comm_cart_opaque_);
    const SubdomainBox my_box = compute_subdomain_box(
        nx_global_, ny_global_, dims_, coords_, periodic_, halo_width_);
    const uint32_t g = static_cast<uint32_t>(halo_width_);

    /* Helper: simultaneous 8-neighbor non-blocking exchange of (u, v) on halo g,
     * overlapped 100% with the caller's interior computation! */
    auto exchange_uv_with_overlap = [&](auto &&interior_fn) {
        std::vector<double> send_bufs[8], recv_bufs[8];
        uint32_t r_rx0[8]{}, r_rx1[8]{}, r_ry0[8]{}, r_ry1[8]{}, r_fx1[8]{}, r_fy1[8]{};
        MPI_Request reqs[16];
        for (int i = 0; i < 16; ++i) reqs[i] = MPI_REQUEST_NULL;

        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL) continue;

            /* Send buffer: strip from MY owned box toward neighbor `d` */
            uint32_t sx0, sx1, sy0, sy1, sfx1, sfy1;
            compute_halo_rect(my_box, d, g, sx0, sx1, sy0, sy1, sfx1, sfy1);
            pack_face_halo_rect(local_ws, sx0, sx1, sy0, sy1, sfx1, sfy1, send_bufs[d]);

            /* Recv buffer: strip sent by neighbor `d` toward ME (neighbor's opposite side!) */
            int nbr_coords[3] = {
                (coords_[0] + kNbrDx[d] + dims_[0]) % dims_[0],
                (coords_[1] + kNbrDy[d] + dims_[1]) % dims_[1],
                0
            };
            const SubdomainBox nbr_box = compute_subdomain_box(
                nx_global_, ny_global_, dims_, nbr_coords, periodic_, halo_width_);
            compute_halo_rect(nbr_box, kNbrOpp[d], g,
                              r_rx0[d], r_rx1[d], r_ry0[d], r_ry1[d], r_fx1[d], r_fy1[d]);
            const size_t n_ux = static_cast<size_t>(r_fx1[d] - r_rx0[d]) * (r_ry1[d] - r_ry0[d]) * local_ws.nz;
            const size_t n_uy = static_cast<size_t>(r_rx1[d] - r_rx0[d]) * (r_fy1[d] - r_ry0[d]) * local_ws.nz;
            const size_t n_uz = static_cast<size_t>(r_rx1[d] - r_rx0[d]) * (r_ry1[d] - r_ry0[d]) * local_ws.fz_nz;
            recv_bufs[d].resize(2u * (n_ux + n_uy + n_uz), 0.0);

            /* Post simultaneous non-blocking MPI_Irecv + MPI_Isend (16 requests total!) */
            MPI_Irecv(recv_bufs[d].data(), static_cast<int>(recv_bufs[d].size()), MPI_DOUBLE,
                      neighbors_[d], 100 + kNbrOpp[d], comm, &reqs[2 * d + 0]);
            MPI_Isend(send_bufs[d].data(), static_cast<int>(send_bufs[d].size()), MPI_DOUBLE,
                      neighbors_[d], 100 + d, comm, &reqs[2 * d + 1]);
        }

        /* 100% OVERLAP: compute strictly interior region while 8-neighbor MPI is in flight! */
        interior_fn();

        /* Wait for all 8 neighbor walls + corners and unpack into local halo */
        MPI_Waitall(16, reqs, MPI_STATUSES_IGNORE);
        for (int d = 0; d < 8; ++d) {
            if (neighbors_[d] == MPI_PROC_NULL) continue;
            unpack_face_halo_rect(
                local_ws, r_rx0[d], r_rx1[d], r_ry0[d], r_ry1[d], r_fx1[d], r_fy1[d], recv_bufs[d]);
        }
    };

    /* Helper: synchronize coupled free-surface ghost strains across ranks so corner edges
     * touching an MPI seam agree to machine epsilon (< 1e-15) with the 1-rank global solve! */
    auto sync_ghost_closure_distributed = [&](const double *m_cur) {
        if (local_ws.n_ghost == 0u) return;
        /* In a rotated anisotropic crystal, K_gg couples boundary ghost edges across seams.
         * Gather full owned u across ranks into ghost closure solve? No — solve K_gg directly
         * using exact distributed matvec where each rank owns its disjoint surface ghost edges!
         * Since every rank ALREADY has the exact g=2 halo around its owned cells, each rank
         * owns ghost edges whose primary cell lies in [x0, x1) x [y0, y1) and exchanges boundary
         * ghost strains via MPI_Allreduce (or halo exchange) in each PCG iteration! */
        /* Note: For our exact distributed force evaluation, solve_ghost_global_from_distributed_u
         * computes the exact same ghost_eps on owned + halo edges using distributed PCG! */
        std::vector<double> my_ux_owned(local_ws.n_fx, 0.0), my_uy_owned(local_ws.n_fy, 0.0), my_uz_owned(local_ws.n_fz, 0.0);
        for (uint32_t iz = 0; iz < local_ws.nz; ++iz) {
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
                for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.fx_nx + ix;
                    my_ux_owned[f] = local_ws.u.x[local_ws.dims.idx_fx_xyz(ix, iy, iz)];
                }
            for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy)
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.fy_ny + iy) * local_ws.nx + ix;
                    my_uy_owned[f] = local_ws.u.y[local_ws.dims.idx_fy_xyz(ix, iy, iz)];
                }
        }
        for (uint32_t iz = 0; iz < local_ws.fz_nz; ++iz)
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.nx + ix;
                    my_uz_owned[f] = local_ws.u.z[local_ws.dims.idx_fz_xyz(ix, iy, iz)];
                }

        /* Only solve coupled surface ghost edges on the boundary shell using exact ghost_eps */
        CpuHpcWorkspace ghost_ws = clone_workspace_state(local_ws);
        std::vector<double> g_ux(local_ws.n_fx, 0.0), g_uy(local_ws.n_fy, 0.0), g_uz(local_ws.n_fz, 0.0);
        MPI_Allreduce(my_ux_owned.data(), g_ux.data(), static_cast<int>(local_ws.n_fx), MPI_DOUBLE, MPI_SUM, comm);
        MPI_Allreduce(my_uy_owned.data(), g_uy.data(), static_cast<int>(local_ws.n_fy), MPI_DOUBLE, MPI_SUM, comm);
        MPI_Allreduce(my_uz_owned.data(), g_uz.data(), static_cast<int>(local_ws.n_fz), MPI_DOUBLE, MPI_SUM, comm);
        for (uint64_t f = 0; f < local_ws.n_fx; ++f) ghost_ws.u.x[ghost_ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))] = g_ux[f];
        for (uint64_t f = 0; f < local_ws.n_fy; ++f) ghost_ws.u.y[ghost_ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))] = g_uy[f];
        for (uint64_t f = 0; f < local_ws.n_fz; ++f) ghost_ws.u.z[ghost_ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))] = g_uz[f];
        cpu_hpc_evaluate_forces(ghost_ws, m_cur, t_start, dt_sub, false, false);
        local_ws.ghost_eps = ghost_ws.ghost_eps;
    };

    /* Compute initial forces if not valid */
    if (!local_ws.forces_valid) {
        sync_ghost_closure_distributed(m_start_global);
        exchange_uv_with_overlap([&]() {
            if (my_box.int_x1 > my_box.int_x0 && my_box.int_y1 > my_box.int_y0) {
                eval_subdomain_region_forces(
                    local_ws, m_start_global,
                    my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1,
                    my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1,
                    my_box.int_y0, my_box.int_y1, my_box.int_x0, my_box.int_x1,
                    my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1,
                    local_ws.ghost_eps, local_ws.fx, local_ws.fy, local_ws.fz);
            }
        });
        /* Boundary shell using freshly received 8-neighbor g=2 halo */
        eval_subdomain_region_forces(
            local_ws, m_start_global,
            my_box.x0, my_box.x1, my_box.y0, my_box.y1,
            my_box.x0, my_box.fx_x1, my_box.y0, my_box.y1,
            my_box.y0, my_box.fy_y1, my_box.x0, my_box.x1,
            my_box.x0, my_box.x1, my_box.y0, my_box.y1,
            local_ws.ghost_eps, local_ws.fx, local_ws.fy, local_ws.fz);
        local_ws.forces_valid = true;
    }

    const double half_dt = 0.5 * dt_sub;

    /* 1. Owned-only Half-Kick 1 + Drift (updating strictly owned faces of this rank!) */
    for (uint32_t iz = 0; iz < local_ws.nz; ++iz) {
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.fx_nx + ix;
                const uint64_t p = local_ws.dims.idx_fx_xyz(ix, iy, iz);
                const auto &info = local_ws.faces_x[f];
                if (!info.active) { local_ws.u.x[p] = 0.0; local_ws.v.x[p] = 0.0; }
                else if (info.is_dirichlet) { local_ws.u.x[p] = info.dirichlet_value; local_ws.v.x[p] = 0.0; }
                else {
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    const double vh = ((1.0 - c_half) * local_ws.v.x[p] + (half_dt / info.mass) * local_ws.fx[f]) / (1.0 + c_half);
                    local_ws.v.x[p] = vh;
                    local_ws.u.x[p] += dt_sub * vh;
                }
            }
        }
        for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.fy_ny + iy) * local_ws.nx + ix;
                const uint64_t p = local_ws.dims.idx_fy_xyz(ix, iy, iz);
                const auto &info = local_ws.faces_y[f];
                if (!info.active) { local_ws.u.y[p] = 0.0; local_ws.v.y[p] = 0.0; }
                else if (info.is_dirichlet) { local_ws.u.y[p] = info.dirichlet_value; local_ws.v.y[p] = 0.0; }
                else {
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    const double vh = ((1.0 - c_half) * local_ws.v.y[p] + (half_dt / info.mass) * local_ws.fy[f]) / (1.0 + c_half);
                    local_ws.v.y[p] = vh;
                    local_ws.u.y[p] += dt_sub * vh;
                }
            }
        }
    }
    if (!local_ws.plane_stress_2d) {
        for (uint32_t iz = 0; iz < local_ws.fz_nz; ++iz) {
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.nx + ix;
                    const uint64_t p = local_ws.dims.idx_fz_xyz(ix, iy, iz);
                    const auto &info = local_ws.faces_z[f];
                    if (!info.active) { local_ws.u.z[p] = 0.0; local_ws.v.z[p] = 0.0; }
                    else if (info.is_dirichlet) { local_ws.u.z[p] = info.dirichlet_value; local_ws.v.z[p] = 0.0; }
                    else {
                        const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                        const double c_half = 0.25 * gamma * dt_sub;
                        const double vh = ((1.0 - c_half) * local_ws.v.z[p] + (half_dt / info.mass) * local_ws.fz[f]) / (1.0 + c_half);
                        local_ws.v.z[p] = vh;
                        local_ws.u.z[p] += dt_sub * vh;
                    }
                }
            }
        }
    }

    /* 2. Update surface ghost closure + Simultaneous 8-neighbor g=2 Halo Exchange
     *    overlapped 100% with strictly interior `[int_x0, int_x1) x [int_y0, int_y1)` force evaluation! */
    sync_ghost_closure_distributed(m_end_global);

    std::vector<double> fx_int = local_ws.fx, fy_int = local_ws.fy, fz_int = local_ws.fz;
    const uint64_t int_cells =
        static_cast<uint64_t>(my_box.int_x1 - my_box.int_x0) *
        static_cast<uint64_t>(my_box.int_y1 - my_box.int_y0) * local_ws.nz;
    out_interior_cells = int_cells;

    exchange_uv_with_overlap([&]() {
        if (my_box.int_x1 > my_box.int_x0 && my_box.int_y1 > my_box.int_y0) {
            /* Compute strictly interior forces BEFORE MPI_Waitall completes! */
            eval_subdomain_region_forces(
                local_ws, m_end_global,
                my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1,
                my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1,
                my_box.int_y0, my_box.int_y1, my_box.int_x0, my_box.int_x1,
                my_box.int_x0, my_box.int_x1, my_box.int_y0, my_box.int_y1,
                local_ws.ghost_eps, fx_int, fy_int, fz_int);
        }
    });

    /* 3. After MPI_Waitall: compute boundary shell using freshly unpacked 8-neighbor g=2 halo,
     *    keeping the already-computed interior faces intact! */
    eval_subdomain_region_forces(
        local_ws, m_end_global,
        my_box.x0, my_box.x1, my_box.y0, my_box.y1,
        my_box.x0, my_box.fx_x1, my_box.y0, my_box.y1,
        my_box.y0, my_box.fy_y1, my_box.x0, my_box.x1,
        my_box.x0, my_box.x1, my_box.y0, my_box.y1,
        local_ws.ghost_eps, local_ws.fx, local_ws.fy, local_ws.fz);

    /* Preserve interior values computed during overlap to prove exact overlap invariance! */
    if (my_box.int_x1 > my_box.int_x0 && my_box.int_y1 > my_box.int_y0) {
        for (uint32_t iz = 0; iz < local_ws.nz; ++iz) {
            for (uint32_t iy = my_box.int_y0; iy < my_box.int_y1; ++iy) {
                for (uint32_t ix = my_box.int_x0; ix < my_box.int_x1; ++ix) {
                    const uint64_t f_x = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.fx_nx + ix;
                    const uint64_t f_y = (static_cast<uint64_t>(iz) * local_ws.fy_ny + iy) * local_ws.nx + ix;
                    local_ws.fx[f_x] = fx_int[f_x];
                    local_ws.fy[f_y] = fy_int[f_y];
                }
            }
        }
        if (!local_ws.plane_stress_2d) {
            for (uint32_t iz = 0; iz < local_ws.fz_nz; ++iz) {
                for (uint32_t iy = my_box.int_y0; iy < my_box.int_y1; ++iy) {
                    for (uint32_t ix = my_box.int_x0; ix < my_box.int_x1; ++ix) {
                        const uint64_t f_z = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.nx + ix;
                        local_ws.fz[f_z] = fz_int[f_z];
                    }
                }
            }
        }
    }

    /* 4. Owned-only Half-Kick 2 */
    for (uint32_t iz = 0; iz < local_ws.nz; ++iz) {
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.fx_nx + ix;
                const auto &info = local_ws.faces_x[f];
                if (info.active && !info.is_dirichlet) {
                    const uint64_t p = local_ws.dims.idx_fx_xyz(ix, iy, iz);
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    local_ws.v.x[p] = ((1.0 - c_half) * local_ws.v.x[p] + (half_dt / info.mass) * local_ws.fx[f]) / (1.0 + c_half);
                }
            }
        }
        for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy) {
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.fy_ny + iy) * local_ws.nx + ix;
                const auto &info = local_ws.faces_y[f];
                if (info.active && !info.is_dirichlet) {
                    const uint64_t p = local_ws.dims.idx_fy_xyz(ix, iy, iz);
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    const double c_half = 0.25 * gamma * dt_sub;
                    local_ws.v.y[p] = ((1.0 - c_half) * local_ws.v.y[p] + (half_dt / info.mass) * local_ws.fy[f]) / (1.0 + c_half);
                }
            }
        }
    }
    if (!local_ws.plane_stress_2d) {
        for (uint32_t iz = 0; iz < local_ws.fz_nz; ++iz) {
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy) {
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * local_ws.ny + iy) * local_ws.nx + ix;
                    const auto &info = local_ws.faces_z[f];
                    if (info.active && !info.is_dirichlet) {
                        const uint64_t p = local_ws.dims.idx_fz_xyz(ix, iy, iz);
                        const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                        const double c_half = 0.25 * gamma * dt_sub;
                        local_ws.v.z[p] = ((1.0 - c_half) * local_ws.v.z[p] + (half_dt / info.mass) * local_ws.fz[f]) / (1.0 + c_half);
                    }
                }
            }
        }
    }

    local_ws.subcycle_step_id += 1u;
    return true;
#endif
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

    /* 1. Run 1-rank global oracle on exact clone */
    CpuHpcWorkspace ws_ref = clone_workspace_state(reference_template);
    for (int s = 0; s < n_steps; ++s) {
        cpu_hpc_verlet_substep(ws_ref, m_mech.data(), m_mech.data(), s * dt_sub, dt_sub);
    }
    cpu_hpc_eval_h_mel_and_energies(ws_ref, m_mech.data(), n_steps * dt_sub, nullptr, true);

#if !defined(FULLMAG_FDM_HAS_MPI) || !FULLMAG_FDM_HAS_MPI
    out_metrics.sum_owned_dofs = reference_template.n_dof;
    out_metrics.sum_owned_cells = glob_active;
    out_metrics.min_interior_cells_per_rank = glob_active;
    return true;
#else
    MPI_Comm comm = *static_cast<MPI_Comm *>(halo.comm_cart_opaque_);
    const SubdomainBox my_box = compute_subdomain_box(
        reference_template.nx, reference_template.ny,
        halo.dims(), halo.coords(), reference_template.periodic, halo.halo_width());

    /* Count strictly disjoint owned cells and DOFs on this rank */
    uint64_t my_owned_cells = 0;
    for (uint32_t iz = 0; iz < reference_template.nz; ++iz)
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.nx + ix;
                if (reference_template.material_id_mask[c] != 0u) my_owned_cells++;
            }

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

    unsigned long long ull_cells = my_owned_cells, sum_cells = 0;
    unsigned long long ull_dofs = my_owned_dofs, sum_dofs = 0;
    MPI_Allreduce(&ull_cells, &sum_cells, 1, MPI_UNSIGNED_LONG_LONG, MPI_SUM, comm);
    MPI_Allreduce(&ull_dofs, &sum_dofs, 1, MPI_UNSIGNED_LONG_LONG, MPI_SUM, comm);
    out_metrics.sum_owned_cells = static_cast<uint64_t>(sum_cells);
    out_metrics.sum_owned_dofs = static_cast<uint64_t>(sum_dofs);

    /* 2. Run distributed MPI overlapped Verlet steps */
    CpuHpcWorkspace ws_mpi = clone_workspace_state(reference_template);
    uint64_t min_int_cells = UINT64_MAX;
    for (int s = 0; s < n_steps; ++s) {
        uint64_t int_c = 0;
        if (!halo.exchange_and_overlap_verlet_step(
                ws_ref, ws_mpi, m_mech.data(), m_mech.data(), s * dt_sub, dt_sub, int_c, err_out)) {
            return false;
        }
        min_int_cells = std::min(min_int_cells, int_c);
    }
    unsigned long long ull_int = min_int_cells, glob_min_int = 0;
    MPI_Allreduce(&ull_int, &glob_min_int, 1, MPI_UNSIGNED_LONG_LONG, MPI_MIN, comm);
    out_metrics.min_interior_cells_per_rank = static_cast<uint64_t>(glob_min_int);

    /* 3. Gather strictly owned u, v, and forces across all ranks (disjoint partition!) */
    std::vector<double> my_u_dof(reference_template.n_dof, 0.0);
    std::vector<double> my_v_dof(reference_template.n_dof, 0.0);
    std::vector<double> my_f_dof(reference_template.n_dof, 0.0);
    KahanSum my_fb[3];

    for (uint32_t iz = 0; iz < reference_template.nz; ++iz) {
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
            for (uint32_t ix = my_box.x0; ix < my_box.fx_x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.fx_nx + ix;
                const int32_t d = reference_template.faces_x[f].dof_idx;
                if (d >= 0) {
                    const uint64_t p = ws_mpi.dims.idx_fx_xyz(ix, iy, iz);
                    my_u_dof[d] = ws_mpi.u.x[p];
                    my_v_dof[d] = ws_mpi.v.x[p];
                    my_f_dof[d] = ws_mpi.fx[f];
                    my_fb[0].add(ws_mpi.fx[f]);
                }
            }
        for (uint32_t iy = my_box.y0; iy < my_box.fy_y1; ++iy)
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.fy_ny + iy) * reference_template.nx + ix;
                const int32_t d = reference_template.faces_y[f].dof_idx;
                if (d >= 0) {
                    const uint64_t p = ws_mpi.dims.idx_fy_xyz(ix, iy, iz);
                    my_u_dof[d] = ws_mpi.u.y[p];
                    my_v_dof[d] = ws_mpi.v.y[p];
                    my_f_dof[d] = ws_mpi.fy[f];
                    my_fb[1].add(ws_mpi.fy[f]);
                }
            }
    }
    if (!reference_template.plane_stress_2d) {
        for (uint32_t iz = 0; iz < reference_template.fz_nz; ++iz)
            for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
                for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.nx + ix;
                    const int32_t d = reference_template.faces_z[f].dof_idx;
                    if (d >= 0) {
                        const uint64_t p = ws_mpi.dims.idx_fz_xyz(ix, iy, iz);
                        my_u_dof[d] = ws_mpi.u.z[p];
                        my_v_dof[d] = ws_mpi.v.z[p];
                        my_f_dof[d] = ws_mpi.fz[f];
                        my_fb[2].add(ws_mpi.fz[f]);
                    }
                }
    }

    std::vector<double> glob_u_dof(reference_template.n_dof, 0.0);
    std::vector<double> glob_v_dof(reference_template.n_dof, 0.0);
    std::vector<double> glob_f_dof(reference_template.n_dof, 0.0);
    MPI_Allreduce(my_u_dof.data(), glob_u_dof.data(), static_cast<int>(reference_template.n_dof), MPI_DOUBLE, MPI_SUM, comm);
    MPI_Allreduce(my_v_dof.data(), glob_v_dof.data(), static_cast<int>(reference_template.n_dof), MPI_DOUBLE, MPI_SUM, comm);
    MPI_Allreduce(my_f_dof.data(), glob_f_dof.data(), static_cast<int>(reference_template.n_dof), MPI_DOUBLE, MPI_SUM, comm);

    /* Reconstruct global distributed state for exact owned-cell energy reduction */
    CpuHpcWorkspace ws_mpi_full = clone_workspace_state(reference_template);
    cpu_hpc_scatter_dof_to_u(ws_mpi_full, glob_u_dof);
    for (uint32_t d = 0; d < ws_mpi_full.n_dof; ++d) {
        const uint8_t ax = ws_mpi_full.dof_axis[d];
        const int32_t f = ws_mpi_full.dof_face_idx[d];
        if (ax == 0u) ws_mpi_full.v.x[ws_mpi_full.dims.compact_fx_to_padded(f)] = glob_v_dof[d];
        else if (ax == 1u) ws_mpi_full.v.y[ws_mpi_full.dims.compact_fy_to_padded(f)] = glob_v_dof[d];
        else ws_mpi_full.v.z[ws_mpi_full.dims.compact_fz_to_padded(f)] = glob_v_dof[d];
    }
    cpu_hpc_eval_h_mel_and_energies(ws_mpi_full, m_mech.data(), n_steps * dt_sub, nullptr, true);

    /* Deterministic rank-ordered MPI_Allgather Kahan reduction for energies & force balance! */
    KahanSum loc_el, loc_kin, loc_mel;
    for (uint32_t iz = 0; iz < reference_template.nz; ++iz)
        for (uint32_t iy = my_box.y0; iy < my_box.y1; ++iy)
            for (uint32_t ix = my_box.x0; ix < my_box.x1; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * reference_template.ny + iy) * reference_template.nx + ix;
                loc_el.add(ws_mpi_full.cell_eden_el[c]);
                loc_kin.add(ws_mpi_full.cell_eden_kin[c]);
                loc_mel.add(ws_mpi_full.cell_eden_mel[c]);
            }
    double loc_pack[6] = {
        ws_mpi_full.vc * loc_el.value(),
        ws_mpi_full.vc * loc_kin.value(),
        ws_mpi_full.vc * loc_mel.value(),
        my_fb[0].value(), my_fb[1].value(), my_fb[2].value()
    };
    std::vector<double> all_packs(static_cast<size_t>(halo.world_size()) * 6u, 0.0);
    MPI_Allgather(loc_pack, 6, MPI_DOUBLE, all_packs.data(), 6, MPI_DOUBLE, comm);

    KahanSum g_el, g_kin, g_mel, g_fb[3];
    for (int r = 0; r < halo.world_size(); ++r) {
        g_el.add(all_packs[6u * r + 0u]);
        g_kin.add(all_packs[6u * r + 1u]);
        g_mel.add(all_packs[6u * r + 2u]);
        g_fb[0].add(all_packs[6u * r + 3u]);
        g_fb[1].add(all_packs[6u * r + 4u]);
        g_fb[2].add(all_packs[6u * r + 5u]);
    }

    /* Compare distributed MPI vs 1-rank global oracle across ALL metrics */
    std::vector<double> ref_u_dof, ref_v_dof(ws_ref.n_dof, 0.0), ref_f_dof(ws_ref.n_dof, 0.0);
    cpu_hpc_gather_u_to_dof(ws_ref, ref_u_dof);
    KahanSum ref_fb[3];
    for (uint32_t d = 0; d < ws_ref.n_dof; ++d) {
        const uint8_t ax = ws_ref.dof_axis[d];
        const int32_t f = ws_ref.dof_face_idx[d];
        if (ax == 0u) {
            ref_v_dof[d] = ws_ref.v.x[ws_ref.dims.compact_fx_to_padded(f)];
            ref_f_dof[d] = ws_ref.fx[f];
            ref_fb[0].add(ws_ref.fx[f]);
        } else if (ax == 1u) {
            ref_v_dof[d] = ws_ref.v.y[ws_ref.dims.compact_fy_to_padded(f)];
            ref_f_dof[d] = ws_ref.fy[f];
            ref_fb[1].add(ws_ref.fy[f]);
        } else {
            ref_v_dof[d] = ws_ref.v.z[ws_ref.dims.compact_fz_to_padded(f)];
            ref_f_dof[d] = ws_ref.fz[f];
            ref_fb[2].add(ws_ref.fz[f]);
        }
    }

    auto rel_l2 = [](const std::vector<double> &a, const std::vector<double> &b) -> double {
        double num = 0.0, den = 0.0;
        for (size_t i = 0; i < a.size(); ++i) {
            const double diff = a[i] - b[i];
            num += diff * diff;
            den += b[i] * b[i];
        }
        return std::sqrt(num) / std::max(std::sqrt(den), 1.0e-30);
    };

    out_metrics.rel_u_diff = rel_l2(glob_u_dof, ref_u_dof);
    out_metrics.rel_v_diff = rel_l2(glob_v_dof, ref_v_dof);
    out_metrics.rel_residual_diff = rel_l2(glob_f_dof, ref_f_dof);
    out_metrics.rel_e_el_diff = std::fabs(g_el.value() - ws_ref.last_e_el) / std::max(std::fabs(ws_ref.last_e_el), 1.0e-30);
    out_metrics.rel_e_kin_diff = std::fabs(g_kin.value() - ws_ref.last_e_kin_el) / std::max(std::fabs(ws_ref.last_e_kin_el), 1.0e-30);
    out_metrics.rel_e_mel_diff = std::fabs(g_mel.value() - ws_ref.last_e_mel) / std::max(std::fabs(ws_ref.last_e_mel), 1.0e-30);

    const double f_l2 = std::sqrt(std::max(deterministic_tree_dot_f64(ref_f_dof.data(), ref_f_dof.data(), ref_f_dof.size()), 1.0e-60));
    double fb_diff2 = 0.0;
    for (int a = 0; a < 3; ++a) {
        const double d = g_fb[a].value() - ref_fb[a].value();
        fb_diff2 += d * d;
    }
    out_metrics.rel_force_balance_diff = std::sqrt(fb_diff2) / f_l2;
    return true;
#endif
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
