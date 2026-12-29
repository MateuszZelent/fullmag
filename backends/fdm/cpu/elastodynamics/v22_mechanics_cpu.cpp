/*
 * v22_mechanics_cpu.cpp — Track B2 (v2.2) Native CPU HPC Mechanics Extensions:
 *   - Pillar 2: Schoenberg Linear-Slip Acoustic Interfaces
 *     (exact split normal face DOFs u_alpha^- / u_alpha^+, continuous traction,
 *      exact Virieux harmonic series-spring tangential slip DOFs, passive viscous
 *      damping D_if, exact interface energy 0.5 * sum_f A_f [[u]] . K_if [[u]]).
 *   - Pillar 3: Finite-Strain Green-Lagrange Total-Lagrangian Nonlinear Elasticity
 *     (F = I + grad_0 u, E = 0.5*(F^T F - I), full 21-constant SVK and isotropic
 *      compressible Neo-Hookean with fail-closed J <= 0 guard, P = F S, exact
 *      SO(3)-invariant hourglass-free Psi, consistent Newton-Raphson tangent K_T
 *      with incremental load_steps, Total-Lagrangian Verlet & Implicit HHT-alpha,
 *      field readback IDs 14/15/16, telemetry, and verification probes).
 */

#include "elastodynamics_cpu.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <iomanip>
#include <limits>
#include <sstream>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {
namespace cpu {

namespace {

inline void upper6_to_mat3(const double u[6], double m[3][3]) {
    m[0][0] = u[0]; m[0][1] = u[1]; m[0][2] = u[2];
    m[1][0] = u[1]; m[1][1] = u[3]; m[1][2] = u[4];
    m[2][0] = u[2]; m[2][1] = u[4]; m[2][2] = u[5];
}

inline double det3x3(const double m[3][3]) {
    return m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
         - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
         + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
}

inline bool inv_sym_3x3(const double c[3][3], double inv_out[3][3]) {
    const double c00 = c[1][1] * c[2][2] - c[1][2] * c[2][1];
    const double c01 = -(c[1][0] * c[2][2] - c[1][2] * c[2][0]);
    const double c02 = c[1][0] * c[2][1] - c[1][1] * c[2][0];
    const double det = c[0][0] * c00 + c[0][1] * c01 + c[0][2] * c02;
    if (!std::isfinite(det) || det <= 1.0e-300) return false;
    const double inv = 1.0 / det;
    const double c11 = c[0][0] * c[2][2] - c[0][2] * c[2][0];
    const double c12 = -(c[0][0] * c[2][1] - c[0][1] * c[2][0]);
    const double c22 = c[0][0] * c[1][1] - c[0][1] * c[1][0];
    inv_out[0][0] = c00 * inv; inv_out[0][1] = c01 * inv; inv_out[0][2] = c02 * inv;
    inv_out[1][0] = c01 * inv; inv_out[1][1] = c11 * inv; inv_out[1][2] = c12 * inv;
    inv_out[2][0] = c02 * inv; inv_out[2][1] = c12 * inv; inv_out[2][2] = c22 * inv;
    return true;
}

inline void voigt6_to_sym3(const double s[6], double m[3][3]) {
    m[0][0] = s[0]; m[0][1] = s[5]; m[0][2] = s[4];
    m[1][0] = s[5]; m[1][1] = s[1]; m[1][2] = s[3];
    m[2][0] = s[4]; m[2][1] = s[3]; m[2][2] = s[2];
}

inline void mul3x3(const double a[3][3], const double b[3][3], double out[3][3]) {
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
}

constexpr int kVoigtPair[6][2] = {{0, 0}, {1, 1}, {2, 2}, {1, 2}, {0, 2}, {0, 1}};

inline bool eval_hyperelastic_cell_cpu(
    const double f_mat[3][3],
    const double c_lab[6][6],
    uint32_t kinematics,
    uint32_t constitutive,
    double &j_det_out,
    double e_v[6],
    double s_v[6],
    double &psi_out,
    double d_mat[6][6],
    std::string &err_out)
{
    j_det_out = det3x3(f_mat);
    if (!std::isfinite(j_det_out) || j_det_out <= 0.0) {
        std::ostringstream oss;
        oss << "green_lagrange_inverted_element: non-positive deformation Jacobian J="
            << std::setprecision(6) << j_det_out << " <= 0";
        err_out = oss.str();
        return false;
    }

    if (kinematics == FULLMAG_FDM_KINEMATICS_SMALL_STRAIN) {
        e_v[0] = f_mat[0][0] - 1.0;
        e_v[1] = f_mat[1][1] - 1.0;
        e_v[2] = f_mat[2][2] - 1.0;
        e_v[3] = f_mat[1][2] + f_mat[2][1];
        e_v[4] = f_mat[0][2] + f_mat[2][0];
        e_v[5] = f_mat[0][1] + f_mat[1][0];
        psi_out = 0.0;
        for (int i = 0; i < 6; ++i) {
            double sum = 0.0;
            for (int j = 0; j < 6; ++j) {
                sum += c_lab[i][j] * e_v[j];
                d_mat[i][j] = c_lab[i][j];
            }
            s_v[i] = sum;
            psi_out += 0.5 * e_v[i] * sum;
        }
        return true;
    }

    /* C = F^T F */
    double c_rcg[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            c_rcg[i][j] = f_mat[0][i] * f_mat[0][j]
                        + f_mat[1][i] * f_mat[1][j]
                        + f_mat[2][i] * f_mat[2][j];
        }
    }
    e_v[0] = 0.5 * (c_rcg[0][0] - 1.0);
    e_v[1] = 0.5 * (c_rcg[1][1] - 1.0);
    e_v[2] = 0.5 * (c_rcg[2][2] - 1.0);
    e_v[3] = c_rcg[1][2];
    e_v[4] = c_rcg[0][2];
    e_v[5] = c_rcg[0][1];

    if (constitutive == FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN) {
        const double mu = c_lab[3][3];
        const double lam = c_lab[0][1];
        double c_inv[3][3]{};
        if (!inv_sym_3x3(c_rcg, c_inv)) {
            err_out = "green_lagrange_inverted_element: singular right Cauchy-Green tensor C";
            return false;
        }
        const double ln_j = std::log(j_det_out);
        const double tr_c = c_rcg[0][0] + c_rcg[1][1] + c_rcg[2][2];
        psi_out = 0.5 * mu * (tr_c - 3.0 - 2.0 * ln_j) + 0.5 * lam * ln_j * ln_j;
        const double coeff = lam * ln_j - mu;
        s_v[0] = mu + coeff * c_inv[0][0];
        s_v[1] = mu + coeff * c_inv[1][1];
        s_v[2] = mu + coeff * c_inv[2][2];
        s_v[3] = coeff * c_inv[1][2];
        s_v[4] = coeff * c_inv[0][2];
        s_v[5] = coeff * c_inv[0][1];
        const double mu_eff = mu - lam * ln_j;
        for (int ii = 0; ii < 6; ++ii) {
            const int i = kVoigtPair[ii][0];
            const int j = kVoigtPair[ii][1];
            for (int jj = ii; jj < 6; ++jj) {
                const int k = kVoigtPair[jj][0];
                const int l = kVoigtPair[jj][1];
                const double val = lam * c_inv[i][j] * c_inv[k][l]
                                 + mu_eff * (c_inv[i][k] * c_inv[j][l] + c_inv[i][l] * c_inv[j][k]);
                d_mat[ii][jj] = val;
                d_mat[jj][ii] = val;
            }
        }
        return true;
    }

    /* Saint Venant-Kirchhoff (full 21-constant lab Voigt C) */
    psi_out = 0.0;
    for (int i = 0; i < 6; ++i) {
        double sum = 0.0;
        for (int j = 0; j < 6; ++j) {
            sum += c_lab[i][j] * e_v[j];
            d_mat[i][j] = c_lab[i][j];
        }
        s_v[i] = sum;
        psi_out += 0.5 * e_v[i] * sum;
    }
    return true;
}

inline void pack_face_field_cpu(
    const CpuHpcWorkspace &ws,
    const PaddedFaceFieldCpu &src,
    std::vector<double> &ux,
    std::vector<double> &uy,
    std::vector<double> &uz)
{
    ux.resize(ws.n_fx);
    uy.resize(ws.n_fy);
    uz.resize(ws.n_fz);
    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        ux[f] = src.x[ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))];
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        uy[f] = src.y[ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))];
    }
    for (uint64_t f = 0; f < ws.n_fz; ++f) {
        uz[f] = ws.plane_stress_2d ? 0.0 : src.z[ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))];
    }
}

inline void unpack_face_field_cpu(
    const CpuHpcWorkspace &ws,
    const std::vector<double> &ux,
    const std::vector<double> &uy,
    const std::vector<double> &uz,
    PaddedFaceFieldCpu &dst)
{
    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        dst.x[ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))] = ux[f];
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        dst.y[ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))] = uy[f];
    }
    if (!ws.plane_stress_2d) {
        for (uint64_t f = 0; f < ws.n_fz; ++f) {
            dst.z[ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))] = uz[f];
        }
    }
}

inline void cell_normal_faces_cpu(
    const CpuHpcWorkspace &ws,
    uint8_t axis,
    uint32_t ix, uint32_t iy, uint32_t iz,
    uint32_t &f0, uint32_t &f1)
{
    if (axis == 0u) {
        const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % ws.nx) : (ix + 1u);
        f0 = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ix);
        f1 = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ixp);
    } else if (axis == 1u) {
        const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ws.ny) : (iy + 1u);
        f0 = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.nx + ix);
        f1 = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ws.fy_ny + iyp) * ws.nx + ix);
    } else {
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % ws.nz) : (iz + 1u);
        f0 = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix);
        f1 = static_cast<uint32_t>((static_cast<uint64_t>(izp) * ws.ny + iy) * ws.nx + ix);
    }
}

inline void cell_four_edges_cpu(
    const CpuHpcWorkspace &ws,
    uint8_t fam,
    uint32_t ix, uint32_t iy, uint32_t iz,
    uint32_t e4[4])
{
    const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % ws.nx) : (ix + 1u);
    const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ws.ny) : (iy + 1u);
    const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % ws.nz) : (iz + 1u);
    if (fam == 0u) {
        const uint32_t ey = ws.fy_ny;
        e4[0] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ey + iy) * ws.nx + ix);
        e4[1] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ey + iyp) * ws.nx + ix);
        e4[2] = static_cast<uint32_t>((static_cast<uint64_t>(izp) * ey + iy) * ws.nx + ix);
        e4[3] = static_cast<uint32_t>((static_cast<uint64_t>(izp) * ey + iyp) * ws.nx + ix);
    } else if (fam == 1u) {
        const uint32_t ex = ws.fx_nx;
        e4[0] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ex + ix);
        e4[1] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ex + ixp);
        e4[2] = static_cast<uint32_t>((static_cast<uint64_t>(izp) * ws.ny + iy) * ex + ix);
        e4[3] = static_cast<uint32_t>((static_cast<uint64_t>(izp) * ws.ny + iy) * ex + ixp);
    } else {
        const uint32_t ex = ws.fx_nx;
        const uint32_t ey = ws.fy_ny;
        e4[0] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ey + iy) * ex + ix);
        e4[1] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ey + iy) * ex + ixp);
        e4[2] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ey + iyp) * ex + ix);
        e4[3] = static_cast<uint32_t>((static_cast<uint64_t>(iz) * ey + iyp) * ex + ixp);
    }
}

inline void read_cell_normal_pair_cpu(
    const CpuHpcWorkspace &ws,
    uint8_t axis,
    uint32_t ix, uint32_t iy, uint32_t iz,
    const std::vector<double> &u_axis,
    const std::vector<double> &u_split_plus,
    double &u0, double &u1)
{
    uint32_t f0 = 0u, f1 = 0u;
    cell_normal_faces_cpu(ws, axis, ix, iy, iz, f0, f1);
    if (ws.v22.has_schoenberg) {
        const uint32_t sp = ws.v22.face_to_split[axis][f0];
        u0 = (sp != UINT32_MAX) ? u_split_plus[sp] : u_axis[f0];
    } else {
        u0 = u_axis[f0];
    }
    u1 = u_axis[f1];
}

inline void face_position_cpu(const CpuHpcWorkspace &ws, uint8_t axis, uint32_t flat, double p[3]) {
    if (axis == 0u) {
        const uint32_t ix = flat % ws.fx_nx;
        const uint32_t rem = flat / ws.fx_nx;
        const uint32_t iy = rem % ws.ny;
        const uint32_t iz = rem / ws.ny;
        p[0] = ws.origin[0] + static_cast<double>(ix) * ws.dx;
        p[1] = ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy;
        p[2] = ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz;
    } else if (axis == 1u) {
        const uint32_t ix = flat % ws.nx;
        const uint32_t rem = flat / ws.nx;
        const uint32_t iy = rem % ws.fy_ny;
        const uint32_t iz = rem / ws.fy_ny;
        p[0] = ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx;
        p[1] = ws.origin[1] + static_cast<double>(iy) * ws.dy;
        p[2] = ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz;
    } else {
        const uint32_t ix = flat % ws.nx;
        const uint32_t rem = flat / ws.nx;
        const uint32_t iy = rem % ws.ny;
        const uint32_t iz = rem / ws.ny;
        p[0] = ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx;
        p[1] = ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy;
        p[2] = ws.origin[2] + static_cast<double>(iz) * ws.dz;
    }
}

inline void cell_position_cpu(const CpuHpcWorkspace &ws, uint64_t c, double p[3]) {
    const uint32_t ix = static_cast<uint32_t>(c % ws.nx);
    const uint32_t iy = static_cast<uint32_t>((c / ws.nx) % ws.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(ws.nx) * ws.ny));
    p[0] = ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx;
    p[1] = ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy;
    p[2] = ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz;
}

void compute_v22_edge_gradients_cpu(
    const CpuHpcWorkspace &ws,
    const std::vector<double> &ux,
    const std::vector<double> &uy,
    const std::vector<double> &uz,
    const std::vector<double> &u_split_plus,
    const std::vector<double> &edge_slip_w,
    const std::vector<double> &ghost_var,
    double dirichlet_scale,
    bool subtract_slip,
    std::vector<double> out_g1[3],
    std::vector<double> out_g2[3])
{
    const std::vector<double> *u_arr[3] = {&ux, &uy, &uz};
    const double inv_h[3] = {ws.inv_dx, ws.inv_dy, ws.inv_dz};

    auto read_face_avg = [&](uint8_t ax, int32_t f, bool is_split_dir) -> double {
        const auto &arr = *u_arr[ax];
        if (is_split_dir && ws.v22.has_schoenberg) {
            const uint32_t sp = ws.v22.face_to_split[ax][static_cast<size_t>(f)];
            if (sp != UINT32_MAX) {
                return 0.5 * (arr[static_cast<size_t>(f)] + u_split_plus[sp]);
            }
        }
        return arr[static_cast<size_t>(f)];
    };

    for (uint8_t fam = 0u; fam < 3u; ++fam) {
        const size_t ne = ws.edges[fam].size();
        out_g1[fam].assign(ne, 0.0);
        out_g2[fam].assign(ne, 0.0);
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        const double inv_dq = inv_h[q];
        const double inv_dp = inv_h[p];

        for (size_t ei = 0; ei < ne; ++ei) {
            const auto &e = ws.edges[fam][ei];
            if (e.kind == kEdgeAir) continue;
            const double ud_p = dirichlet_scale * e.u_dirichlet_p;
            const double ud_q = dirichlet_scale * e.u_dirichlet_q;
            const uint32_t se_idx = ws.v22.has_schoenberg ? ws.v22.edge_to_slip[fam][ei] : UINT32_MAX;
            const bool split_q = (se_idx != UINT32_MAX) && ws.v22.slip_edges[se_idx].normal_is_q;
            const bool split_p = (se_idx != UINT32_MAX) && !ws.v22.slip_edges[se_idx].normal_is_q;

            double g1 = 0.0;
            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP || e.kind == kEdgeGhostP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    g1 = (read_face_avg(p, e.f_p_p, split_p) - read_face_avg(p, e.f_p_m, split_p)) * inv_dq;
                } else if (e.f_p_m >= 0) {
                    g1 = 2.0 * (ud_p - read_face_avg(p, e.f_p_m, split_p)) * inv_dq;
                } else if (e.f_p_p >= 0) {
                    g1 = 2.0 * (read_face_avg(p, e.f_p_p, split_p) - ud_p) * inv_dq;
                }
            } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_p_m >= 0) {
                    g1 = 2.0 * (ud_p - read_face_avg(p, e.f_p_m, split_p)) * inv_dq;
                } else if (e.f_p_p >= 0) {
                    g1 = 2.0 * (read_face_avg(p, e.f_p_p, split_p) - ud_p) * inv_dq;
                }
            }

            double g2 = 0.0;
            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ || e.kind == kEdgeGhostQ) {
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    g2 = (read_face_avg(q, e.f_q_p, split_q) - read_face_avg(q, e.f_q_m, split_q)) * inv_dp;
                } else if (e.f_q_m >= 0) {
                    g2 = 2.0 * (ud_q - read_face_avg(q, e.f_q_m, split_q)) * inv_dp;
                } else if (e.f_q_p >= 0) {
                    g2 = 2.0 * (read_face_avg(q, e.f_q_p, split_q) - ud_q) * inv_dp;
                }
            } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_q_m >= 0) {
                    g2 = 2.0 * (ud_q - read_face_avg(q, e.f_q_m, split_q)) * inv_dp;
                } else if (e.f_q_p >= 0) {
                    g2 = 2.0 * (read_face_avg(q, e.f_q_p, split_q) - ud_q) * inv_dp;
                }
            }

            if (e.kind == kEdgeGhostQ && e.ghost_idx >= 0) {
                g1 = ghost_var[static_cast<size_t>(e.ghost_idx)];
            } else if (e.kind == kEdgeGhostP && e.ghost_idx >= 0) {
                g2 = ghost_var[static_cast<size_t>(e.ghost_idx)];
            } else if (e.kind == kEdgeCornerBothFree && e.ghost_idx >= 0) {
                const double s = ghost_var[static_cast<size_t>(e.ghost_idx)];
                g1 = s;
                g2 = s;
            }

            if (subtract_slip && se_idx != UINT32_MAX) {
                const auto &se = ws.v22.slip_edges[se_idx];
                const double slip_strain = edge_slip_w[se_idx] / se.h_axis;
                if (se.normal_is_q) g1 -= slip_strain;
                else g2 -= slip_strain;
            }
            out_g1[fam][ei] = g1;
            out_g2[fam][ei] = g2;
        }
        /* Pass 2: CornerBothFree opposite-edge antisymmetric rotation copy */
        for (size_t ei = 0; ei < ne; ++ei) {
            const auto &e = ws.edges[fam][ei];
            if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0 && e.ghost_idx >= 0) {
                const size_t opp = static_cast<size_t>(e.opp_edge_idx);
                const double om = 0.5 * (out_g1[fam][opp] - out_g2[fam][opp]);
                const double s = ghost_var[static_cast<size_t>(e.ghost_idx)];
                out_g1[fam][ei] = s + om;
                out_g2[fam][ei] = s - om;
            }
        }
    }
}

struct V22CellCacheCpu {
    std::vector<double> f_mat;      /* 9 * nc */
    std::vector<double> s_tot_mat;  /* 9 * nc */
    std::vector<double> d_mat;      /* 36 * nc */
    std::vector<double> e_voigt;    /* 6 * nc */
    std::vector<double> s_voigt;    /* 6 * nc */
    std::vector<double> p_mat;      /* 9 * nc */
    std::vector<double> psi_cell;   /* nc */
    std::vector<double> cell_h;     /* 9 * nc */
    std::vector<double> cell_omega; /* 3 * nc */
    std::vector<double> cell_rot;   /* 3 * nc */
    std::vector<double> edge_g1[3];
    std::vector<double> edge_g2[3];
    std::vector<double> edge_g1_dot[3];
    std::vector<double> edge_g2_dot[3];

    void ensure(const CpuHpcWorkspace &ws) {
        const size_t nc = static_cast<size_t>(ws.n_cells);
        if (psi_cell.size() != nc) {
            f_mat.assign(9u * nc, 0.0);
            s_tot_mat.assign(9u * nc, 0.0);
            d_mat.assign(36u * nc, 0.0);
            e_voigt.assign(6u * nc, 0.0);
            s_voigt.assign(6u * nc, 0.0);
            p_mat.assign(9u * nc, 0.0);
            psi_cell.assign(nc, 0.0);
            cell_h.assign(9u * nc, 0.0);
            cell_omega.assign(3u * nc, 0.0);
            cell_rot.assign(3u * nc, 0.0);
        }
        for (int f = 0; f < 3; ++f) {
            const size_t ne = ws.edges[f].size();
            if (edge_g1[f].size() != ne) {
                edge_g1[f].assign(ne, 0.0);
                edge_g2[f].assign(ne, 0.0);
                edge_g1_dot[f].assign(ne, 0.0);
                edge_g2_dot[f].assign(ne, 0.0);
            }
        }
    }
};

struct V22EvalSummaryCpu {
    double e_el_bulk = 0.0;
    double e_if = 0.0;
    double e_mel = 0.0;
    double min_jacobian = 1.0;
    double max_gl_strain = 0.0;
};

struct V22PackedCpu {
    std::vector<double> ux, uy, uz, usp, g, w;

    void init_zeros(const CpuHpcWorkspace &ws) {
        ux.assign(ws.n_fx, 0.0);
        uy.assign(ws.n_fy, 0.0);
        uz.assign(ws.n_fz, 0.0);
        usp.assign(ws.v22.split_faces.size(), 0.0);
        g.assign(ws.n_ghost, 0.0);
        w.assign(ws.v22.slip_edges.size(), 0.0);
    }
    void fill(double val) {
        std::fill(ux.begin(), ux.end(), val);
        std::fill(uy.begin(), uy.end(), val);
        std::fill(uz.begin(), uz.end(), val);
        std::fill(usp.begin(), usp.end(), val);
        std::fill(g.begin(), g.end(), val);
        std::fill(w.begin(), w.end(), val);
    }
    double dot(const V22PackedCpu &o) const {
        KahanSum ks;
        for (size_t i = 0; i < ux.size(); ++i) ks.add(ux[i] * o.ux[i]);
        for (size_t i = 0; i < uy.size(); ++i) ks.add(uy[i] * o.uy[i]);
        for (size_t i = 0; i < uz.size(); ++i) ks.add(uz[i] * o.uz[i]);
        for (size_t i = 0; i < usp.size(); ++i) ks.add(usp[i] * o.usp[i]);
        for (size_t i = 0; i < g.size(); ++i) ks.add(g[i] * o.g[i]);
        for (size_t i = 0; i < w.size(); ++i) ks.add(w[i] * o.w[i]);
        return ks.value();
    }
    double norm() const { return std::sqrt(std::max(0.0, dot(*this))); }
    void axpy(double alpha, const V22PackedCpu &x) {
        for (size_t i = 0; i < ux.size(); ++i) ux[i] += alpha * x.ux[i];
        for (size_t i = 0; i < uy.size(); ++i) uy[i] += alpha * x.uy[i];
        for (size_t i = 0; i < uz.size(); ++i) uz[i] += alpha * x.uz[i];
        for (size_t i = 0; i < usp.size(); ++i) usp[i] += alpha * x.usp[i];
        for (size_t i = 0; i < g.size(); ++i) g[i] += alpha * x.g[i];
        for (size_t i = 0; i < w.size(); ++i) w[i] += alpha * x.w[i];
    }
    void scale(double alpha) {
        for (double &v : ux) v *= alpha;
        for (double &v : uy) v *= alpha;
        for (double &v : uz) v *= alpha;
        for (double &v : usp) v *= alpha;
        for (double &v : g) v *= alpha;
        for (double &v : w) v *= alpha;
    }
};

bool evaluate_v22_forces_and_residuals_cpu(
    const CpuHpcWorkspace &ws,
    const std::vector<double> &ux,
    const std::vector<double> &uy,
    const std::vector<double> &uz,
    const std::vector<double> &u_split_plus,
    const std::vector<double> &edge_slip_w,
    const std::vector<double> &ghost_var,
    const std::vector<double> *vx_ptr,
    const std::vector<double> *vy_ptr,
    const std::vector<double> *vz_ptr,
    const std::vector<double> *v_sp_ptr,
    const std::vector<double> *w_dot_ptr,
    const std::vector<double> *g_dot_ptr,
    const double *m_mech,
    double load_scale,
    bool include_external_loads,
    bool include_interface_dashpot,
    V22CellCacheCpu &cache,
    V22PackedCpu &out_res,
    V22EvalSummaryCpu &out_summary,
    std::string &err_out)
{
    cache.ensure(ws);
    out_res.init_zeros(ws);

    const bool is_ps2d = ws.plane_stress_2d;
    const bool use_virieux_split = !ws.v22.has_green_lagrange;
    const bool has_vel = (vx_ptr != nullptr && vy_ptr != nullptr && vz_ptr != nullptr);
    const bool has_cell_drv = !ws.drives.cell_entries.empty() && !ws.cell_drive_stress.empty();
    const bool has_dyn_tr = !ws.drives.ghost_entries.empty() && !ws.dyn_ghost_traction.empty();
    const double *static_stress = ws.static_cell_stress_voigt.empty() ? nullptr : ws.static_cell_stress_voigt.data();

    compute_v22_edge_gradients_cpu(
        ws, ux, uy, uz, u_split_plus, edge_slip_w, ghost_var,
        load_scale, true, cache.edge_g1, cache.edge_g2);

    if (has_vel && ws.has_any_kv) {
        std::vector<double> zero_sp(ws.v22.split_faces.size(), 0.0);
        std::vector<double> zero_w(ws.v22.slip_edges.size(), 0.0);
        std::vector<double> zero_g(ws.n_ghost, 0.0);
        compute_v22_edge_gradients_cpu(
            ws, *vx_ptr, *vy_ptr, *vz_ptr,
            v_sp_ptr ? *v_sp_ptr : zero_sp,
            w_dot_ptr ? *w_dot_ptr : zero_w,
            g_dot_ptr ? *g_dot_ptr : zero_g,
            0.0, true, cache.edge_g1_dot, cache.edge_g2_dot);
    }

    std::vector<double> edge_g1_force[3];
    std::vector<double> edge_g2_force[3];
    for (int f = 0; f < 3; ++f) {
        edge_g1_force[f].assign(ws.edges[f].size(), 0.0);
        edge_g2_force[f].assign(ws.edges[f].size(), 0.0);
    }

    double e_el_bulk = 0.0;
    double e_mel_total = 0.0;
    double min_j = std::numeric_limits<double>::infinity();
    double max_e = 0.0;

    for (uint32_t iz = 0; iz < ws.nz; ++iz) {
        for (uint32_t iy = 0; iy < ws.ny; ++iy) {
            for (uint32_t ix = 0; ix < ws.nx; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix;
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) {
                    cache.psi_cell[c] = 0.0;
                    for (int k = 0; k < 6; ++k) {
                        cache.e_voigt[6u * c + k] = 0.0;
                        cache.s_voigt[6u * c + k] = 0.0;
                    }
                    for (int k = 0; k < 9; ++k) cache.p_mat[9u * c + k] = 0.0;
                    continue;
                }
                const auto &mat = ws.materials[mid];
                const uint32_t mat_kin = (mid < ws.v22.mat_kinematics.size())
                                         ? ws.v22.mat_kinematics[mid]
                                         : ws.v22.kinematics;
                const uint32_t mat_con = (mid < ws.v22.mat_constitutive.size())
                                         ? ws.v22.mat_constitutive[mid]
                                         : FULLMAG_FDM_CONSTITUTIVE_SVK;

                double ux0 = 0.0, ux1 = 0.0, uy0 = 0.0, uy1 = 0.0, uz0 = 0.0, uz1 = 0.0;
                read_cell_normal_pair_cpu(ws, 0u, ix, iy, iz, ux, u_split_plus, ux0, ux1);
                read_cell_normal_pair_cpu(ws, 1u, ix, iy, iz, uy, u_split_plus, uy0, uy1);
                if (!is_ps2d) read_cell_normal_pair_cpu(ws, 2u, ix, iy, iz, uz, u_split_plus, uz0, uz1);
                const double h00 = (ux1 - ux0) * ws.inv_dx;
                const double h11 = (uy1 - uy0) * ws.inv_dy;
                const double h22 = is_ps2d ? 0.0 : (uz1 - uz0) * ws.inv_dz;

                uint32_t e_yz[4], e_xz[4], e_xy[4];
                cell_four_edges_cpu(ws, 0u, ix, iy, iz, e_yz);
                cell_four_edges_cpu(ws, 1u, ix, iy, iz, e_xz);
                cell_four_edges_cpu(ws, 2u, ix, iy, iz, e_xy);
                auto avg4 = [](const std::vector<double> &a, const uint32_t ids[4]) -> double {
                    return 0.25 * (a[ids[0]] + a[ids[1]] + a[ids[2]] + a[ids[3]]);
                };
                const double h12 = is_ps2d ? 0.0 : avg4(cache.edge_g1[0], e_yz);
                const double h21 = is_ps2d ? 0.0 : avg4(cache.edge_g2[0], e_yz);
                const double h02 = is_ps2d ? 0.0 : avg4(cache.edge_g1[1], e_xz);
                const double h20 = is_ps2d ? 0.0 : avg4(cache.edge_g2[1], e_xz);
                const double h01 = avg4(cache.edge_g1[2], e_xy);
                const double h10 = avg4(cache.edge_g2[2], e_xy);

                const double h_mat[3][3] = {{h00, h01, h02}, {h10, h11, h12}, {h20, h21, h22}};
                const double f_mat[3][3] = {
                    {1.0 + h00, h01, h02},
                    {h10, 1.0 + h11, h12},
                    {h20, h21, 1.0 + h22},
                };
                for (int i = 0; i < 3; ++i) {
                    for (int j = 0; j < 3; ++j) {
                        cache.cell_h[9u * c + 3u * i + j] = h_mat[i][j];
                        cache.f_mat[9u * c + 3u * i + j] = f_mat[i][j];
                    }
                }
                const double omega_c[3] = {0.5 * (h12 - h21), 0.5 * (h02 - h20), 0.5 * (h01 - h10)};
                cache.cell_omega[3u * c + 0u] = omega_c[0];
                cache.cell_omega[3u * c + 1u] = omega_c[1];
                cache.cell_omega[3u * c + 2u] = omega_c[2];

                double j_det = 1.0, e_v[6]{}, s_el_v[6]{}, psi_el = 0.0, d_mat[6][6]{};
                if (!eval_hyperelastic_cell_cpu(
                        f_mat, mat.c_voigt, mat_kin, mat_con,
                        j_det, e_v, s_el_v, psi_el, d_mat, err_out)) {
                    return false;
                }
                min_j = std::min(min_j, j_det);
                const double emax = std::max({
                    std::fabs(e_v[0]), std::fabs(e_v[1]), std::fabs(e_v[2]),
                    std::fabs(0.5 * e_v[3]), std::fabs(0.5 * e_v[4]), std::fabs(0.5 * e_v[5])
                });
                max_e = std::max(max_e, emax);

                double s_visc[6]{};
                if (has_vel && mat.has_kv) {
                    std::vector<double> zero_sp(ws.v22.split_faces.size(), 0.0);
                    const auto &vsp = v_sp_ptr ? *v_sp_ptr : zero_sp;
                    double vx0 = 0.0, vx1 = 0.0, vy0 = 0.0, vy1 = 0.0, vz0 = 0.0, vz1 = 0.0;
                    read_cell_normal_pair_cpu(ws, 0u, ix, iy, iz, *vx_ptr, vsp, vx0, vx1);
                    read_cell_normal_pair_cpu(ws, 1u, ix, iy, iz, *vy_ptr, vsp, vy0, vy1);
                    if (!is_ps2d) read_cell_normal_pair_cpu(ws, 2u, ix, iy, iz, *vz_ptr, vsp, vz0, vz1);
                    const double fd00 = (vx1 - vx0) * ws.inv_dx;
                    const double fd11 = (vy1 - vy0) * ws.inv_dy;
                    const double fd22 = is_ps2d ? 0.0 : (vz1 - vz0) * ws.inv_dz;
                    const double fd12 = is_ps2d ? 0.0 : avg4(cache.edge_g1_dot[0], e_yz);
                    const double fd21 = is_ps2d ? 0.0 : avg4(cache.edge_g2_dot[0], e_yz);
                    const double fd02 = is_ps2d ? 0.0 : avg4(cache.edge_g1_dot[1], e_xz);
                    const double fd20 = is_ps2d ? 0.0 : avg4(cache.edge_g2_dot[1], e_xz);
                    const double fd01 = avg4(cache.edge_g1_dot[2], e_xy);
                    const double fd10 = avg4(cache.edge_g2_dot[2], e_xy);
                    const double fdot[3][3] = {{fd00, fd01, fd02}, {fd10, fd11, fd12}, {fd20, fd21, fd22}};
                    double edot_v[6]{};
                    if (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
                        double ed[3][3]{};
                        for (int i = 0; i < 3; ++i) {
                            for (int j = 0; j < 3; ++j) {
                                double s = 0.0;
                                for (int k = 0; k < 3; ++k) s += fdot[k][i] * f_mat[k][j] + f_mat[k][i] * fdot[k][j];
                                ed[i][j] = 0.5 * s;
                            }
                        }
                        edot_v[0] = ed[0][0]; edot_v[1] = ed[1][1]; edot_v[2] = ed[2][2];
                        edot_v[3] = 2.0 * ed[1][2]; edot_v[4] = 2.0 * ed[0][2]; edot_v[5] = 2.0 * ed[0][1];
                    } else {
                        edot_v[0] = fd00; edot_v[1] = fd11; edot_v[2] = fd22;
                        edot_v[3] = fd12 + fd21; edot_v[4] = fd02 + fd20; edot_v[5] = fd01 + fd10;
                    }
                    for (int i = 0; i < 6; ++i) {
                        double s = 0.0;
                        for (int j = 0; j < 6; ++j) s += mat.eta_voigt[i][j] * edot_v[j];
                        s_visc[i] = s;
                    }
                    if (use_virieux_split) {
                        s_visc[3] -= mat.eta_voigt[3][3] * edot_v[3];
                        s_visc[4] -= mat.eta_voigt[4][4] * edot_v[4];
                        s_visc[5] -= mat.eta_voigt[5][5] * edot_v[5];
                    }
                }

                double s_mel[6]{};
                double s_rot[3]{};
                if (include_external_loads && m_mech != nullptr && mat.is_magnetic) {
                    const auto res_m = evaluate_magnetic_cell(
                        mat, ws.magnetic_quadrature(), c, m_mech, e_v, omega_c, nullptr, nullptr);
                    e_mel_total += ws.vc * res_m.energy;
                    for (int k = 0; k < 6; ++k) s_mel[k] = load_scale * res_m.stress[k];
                    for (int k = 0; k < 3; ++k) s_rot[k] = load_scale * res_m.rotation_stress[k];
                    if (mat.include_shape_rotation) {
                        double e_sh = 0.0, ss_sh[6]{}, sr_sh[3]{};
                        eval_shape_rotation_cell_cpu(
                            mat, ws.magnetic_quadrature(), c, m_mech, e_v, omega_c, false,
                            e_sh, ss_sh, sr_sh);
                        e_mel_total += ws.vc * e_sh;
                        for (int k = 0; k < 6; ++k) s_mel[k] += load_scale * ss_sh[k];
                        for (int k = 0; k < 3; ++k) s_rot[k] += load_scale * sr_sh[k];
                    }
                }
                for (int k = 0; k < 3; ++k) cache.cell_rot[3u * c + k] = s_rot[k];

                double s_tot_v[6]{};
                double psi_cell_contrib = psi_el;
                if (use_virieux_split) {
                    const double th = ws.theta_cell[c];
                    double s_cell_el[6]{};
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) s_cell_el[i] += mat.c_voigt[i][j] * e_v[j];
                    if (mat.has_aniso_coupling) {
                        for (int i = 0; i < 6; ++i)
                            for (int j = 0; j < 6; ++j) s_cell_el[i] += th * mat.delta_c_anis[i][j] * e_v[j];
                    }
                    psi_cell_contrib = 0.0;
                    for (int i = 0; i < 6; ++i) psi_cell_contrib += 0.5 * e_v[i] * s_cell_el[i];
                    for (int i = 0; i < 6; ++i) {
                        const double drv = (include_external_loads && has_cell_drv) ? ws.cell_drive_stress[6u * c + i] : 0.0;
                        const double st = (include_external_loads && static_stress) ? static_stress[6u * c + i] : 0.0;
                        s_tot_v[i] = s_cell_el[i] + s_visc[i] + s_mel[i] + load_scale * (drv + st);
                    }
                } else {
                    for (int i = 0; i < 6; ++i) {
                        const double drv = (include_external_loads && has_cell_drv) ? ws.cell_drive_stress[6u * c + i] : 0.0;
                        const double st = (include_external_loads && static_stress) ? static_stress[6u * c + i] : 0.0;
                        s_tot_v[i] = s_el_v[i] + s_visc[i] + s_mel[i] + load_scale * (drv + st);
                    }
                }

                double s_tot_m[3][3]{}, p_mat[3][3]{};
                voigt6_to_sym3(s_tot_v, s_tot_m);
                if (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
                    mul3x3(f_mat, s_tot_m, p_mat);
                } else {
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) p_mat[i][j] = s_tot_m[i][j];
                }
                p_mat[1][2] += s_rot[0]; p_mat[2][1] -= s_rot[0];
                p_mat[0][2] += s_rot[1]; p_mat[2][0] -= s_rot[1];
                p_mat[0][1] += s_rot[2]; p_mat[1][0] -= s_rot[2];

                double psi_stab_c = 0.0;
                double p_stab_diag[3]{0.0, 0.0, 0.0};
                const uint32_t *e_fams[3] = {e_yz, e_xz, e_xy};
                constexpr uint8_t p_ax_arr[3] = {1u, 0u, 0u};
                constexpr uint8_t q_ax_arr[3] = {2u, 2u, 1u};
                constexpr int v_idx_arr[3] = {3, 4, 5};
                for (int fam_i = 0; fam_i < 3; ++fam_i) {
                    if (is_ps2d && fam_i != 2) continue;
                    const uint8_t p_ax = p_ax_arr[fam_i];
                    const uint8_t q_ax = q_ax_arr[fam_i];
                    if (use_virieux_split) {
                        for (int k = 0; k < 4; ++k) {
                            const uint32_t ek = e_fams[fam_i][k];
                            edge_g1_force[fam_i][ek] += 0.25 * ws.vc * p_mat[p_ax][q_ax];
                            edge_g2_force[fam_i][ek] += 0.25 * ws.vc * p_mat[q_ax][p_ax];
                        }
                    } else {
                        const bool is_gl = (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE);
                        const double f_pp = is_gl ? f_mat[p_ax][p_ax] : 1.0;
                        const double f_qq = is_gl ? f_mat[q_ax][q_ax] : 1.0;
                        const double h_pq = h_mat[p_ax][q_ax];
                        const double h_qp = h_mat[q_ax][p_ax];
                        const double mu_stab = mat.c_voigt[v_idx_arr[fam_i]][v_idx_arr[fam_i]];
                        for (int k = 0; k < 4; ++k) {
                            const uint32_t ek = e_fams[fam_i][k];
                            const double dg1 = cache.edge_g1[fam_i][ek] - h_pq;
                            const double dg2 = cache.edge_g2[fam_i][ek] - h_qp;
                            const double dk = f_pp * dg1 + f_qq * dg2;
                            psi_stab_c += 0.125 * mu_stab * dk * dk;
                            const double sk = 0.25 * ws.vc * mu_stab * dk;
                            edge_g1_force[fam_i][ek] += 0.25 * ws.vc * p_mat[p_ax][q_ax] + sk * f_pp;
                            edge_g2_force[fam_i][ek] += 0.25 * ws.vc * p_mat[q_ax][p_ax] + sk * f_qq;
                            if (is_gl) {
                                p_stab_diag[p_ax] += sk * dg1;
                                p_stab_diag[q_ax] += sk * dg2;
                            }
                        }
                    }
                }

                for (int i = 0; i < 3; ++i) {
                    for (int j = 0; j < 3; ++j) {
                        cache.s_tot_mat[9u * c + 3u * i + j] = s_tot_m[i][j];
                    }
                }
                for (int i = 0; i < 6; ++i) {
                    cache.e_voigt[6u * c + i] = e_v[i];
                    cache.s_voigt[6u * c + i] = s_el_v[i];
                    for (int j = 0; j < 6; ++j) cache.d_mat[36u * c + 6u * i + j] = d_mat[i][j];
                }
                if (use_virieux_split) {
                    double s_el_m[3][3]{};
                    voigt6_to_sym3(s_el_v, s_el_m);
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) cache.p_mat[9u * c + 3u * i + j] = s_el_m[i][j];
                } else {
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) cache.p_mat[9u * c + 3u * i + j] = p_mat[i][j];
                }
                cache.psi_cell[c] = psi_cell_contrib + psi_stab_c;
                e_el_bulk += ws.vc * (psi_cell_contrib + psi_stab_c);

                const double p00_eff = ws.vc * p_mat[0][0] + p_stab_diag[0];
                const double p11_eff = ws.vc * p_mat[1][1] + p_stab_diag[1];
                const double p22_eff = ws.vc * p_mat[2][2] + p_stab_diag[2];

                uint32_t fx0 = 0u, fx1 = 0u, fy0 = 0u, fy1 = 0u, fz0 = 0u, fz1 = 0u;
                cell_normal_faces_cpu(ws, 0u, ix, iy, iz, fx0, fx1);
                const uint32_t sp_x0 = ws.v22.has_schoenberg ? ws.v22.face_to_split[0][fx0] : UINT32_MAX;
                if (sp_x0 != UINT32_MAX) out_res.usp[sp_x0] += p00_eff * ws.inv_dx;
                else out_res.ux[fx0] += p00_eff * ws.inv_dx;
                out_res.ux[fx1] -= p00_eff * ws.inv_dx;

                cell_normal_faces_cpu(ws, 1u, ix, iy, iz, fy0, fy1);
                const uint32_t sp_y0 = ws.v22.has_schoenberg ? ws.v22.face_to_split[1][fy0] : UINT32_MAX;
                if (sp_y0 != UINT32_MAX) out_res.usp[sp_y0] += p11_eff * ws.inv_dy;
                else out_res.uy[fy0] += p11_eff * ws.inv_dy;
                out_res.uy[fy1] -= p11_eff * ws.inv_dy;

                if (!is_ps2d) {
                    cell_normal_faces_cpu(ws, 2u, ix, iy, iz, fz0, fz1);
                    const uint32_t sp_z0 = ws.v22.has_schoenberg ? ws.v22.face_to_split[2][fz0] : UINT32_MAX;
                    if (sp_z0 != UINT32_MAX) out_res.usp[sp_z0] += p22_eff * ws.inv_dz;
                    else out_res.uz[fz0] += p22_eff * ws.inv_dz;
                    out_res.uz[fz1] -= p22_eff * ws.inv_dz;
                }
            }
        }
    }

    if (use_virieux_split) {
        for (int fam_i = 0; fam_i < 3; ++fam_i) {
            if (is_ps2d && fam_i != 2) continue;
            const size_t ne = ws.edges[fam_i].size();
            for (size_t ei = 0; ei < ne; ++ei) {
                const auto &e = ws.edges[fam_i][ei];
                if (e.kind == kEdgeAir) continue;
                const double gamma_e = cache.edge_g1[fam_i][ei] + cache.edge_g2[fam_i][ei];
                const double sden = 0.5 * e.c_eff * gamma_e * gamma_e;
                e_el_bulk += e.volume * sden;
                for (uint8_t k = 0; k < e.n_mech; ++k) {
                    cache.psi_cell[static_cast<size_t>(e.cells[k])] += 0.25 * sden;
                }
                double f_sh = e.volume * e.c_eff * gamma_e;
                if (has_vel && ws.has_any_kv && e.eta_eff > 0.0) {
                    const double gd_e = cache.edge_g1_dot[fam_i][ei] + cache.edge_g2_dot[fam_i][ei];
                    f_sh += e.volume * e.eta_eff * gd_e;
                }
                edge_g1_force[fam_i][ei] += f_sh;
                edge_g2_force[fam_i][ei] += f_sh;
            }
        }
    }

    /* CornerBothFree opposite-edge adjoint */
    for (int fam_i = 0; fam_i < 3; ++fam_i) {
        const size_t ne = ws.edges[fam_i].size();
        for (size_t ei = 0; ei < ne; ++ei) {
            const auto &e = ws.edges[fam_i][ei];
            if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                const double dg = 0.5 * (edge_g1_force[fam_i][ei] - edge_g2_force[fam_i][ei]);
                const size_t opp = static_cast<size_t>(e.opp_edge_idx);
                edge_g1_force[fam_i][opp] += dg;
                edge_g2_force[fam_i][opp] -= dg;
            }
        }
    }

    auto add_face_or_split = [&](uint8_t ax, int32_t f_idx, double val, bool is_split_dir) {
        if (f_idx < 0) return;
        const size_t fi = static_cast<size_t>(f_idx);
        if (is_split_dir && ws.v22.has_schoenberg) {
            const uint32_t sp = ws.v22.face_to_split[ax][fi];
            if (sp != UINT32_MAX) {
                const double half = 0.5 * val;
                if (ax == 0u) out_res.ux[fi] += half;
                else if (ax == 1u) out_res.uy[fi] += half;
                else out_res.uz[fi] += half;
                out_res.usp[sp] += half;
                return;
            }
        }
        if (ax == 0u) out_res.ux[fi] += val;
        else if (ax == 1u) out_res.uy[fi] += val;
        else out_res.uz[fi] += val;
    };

    const double inv_h[3] = {ws.inv_dx, ws.inv_dy, ws.inv_dz};
    for (int fam_i = 0; fam_i < 3; ++fam_i) {
        const uint8_t p = (fam_i == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam_i == kEdgeXy) ? 1u : 2u;
        const double inv_dq = inv_h[q];
        const double inv_dp = inv_h[p];
        const size_t ne = ws.edges[fam_i].size();
        for (size_t ei = 0; ei < ne; ++ei) {
            const auto &e = ws.edges[fam_i][ei];
            if (e.kind == kEdgeAir) continue;
            const double g1f = edge_g1_force[fam_i][ei];
            const double g2f = edge_g2_force[fam_i][ei];
            const uint32_t se_idx = ws.v22.has_schoenberg ? ws.v22.edge_to_slip[fam_i][ei] : UINT32_MAX;
            const bool split_q = (se_idx != UINT32_MAX) && ws.v22.slip_edges[se_idx].normal_is_q;
            const bool split_p = (se_idx != UINT32_MAX) && !ws.v22.slip_edges[se_idx].normal_is_q;

            if (se_idx != UINT32_MAX) {
                const auto &se = ws.v22.slip_edges[se_idx];
                const double gf = se.normal_is_q ? g1f : g2f;
                out_res.w[se_idx] -= gf / se.h_axis;
            }

            double tp_ext = 0.0, tq_ext = 0.0;
            if (include_external_loads) {
                tp_ext = load_scale * e.static_t_p_on_q;
                tq_ext = load_scale * e.static_t_q_on_p;
                if (has_dyn_tr && e.ghost_idx >= 0) {
                    tp_ext += load_scale * ws.dyn_ghost_traction[2u * static_cast<size_t>(e.ghost_idx) + 0u];
                    tq_ext += load_scale * ws.dyn_ghost_traction[2u * static_cast<size_t>(e.ghost_idx) + 1u];
                }
            }

            if (e.kind == kEdgeInterior) {
                const double w1 = g1f * inv_dq;
                add_face_or_split(p, e.f_p_m, w1, split_p);
                add_face_or_split(p, e.f_p_p, -w1, split_p);
                const double w2 = g2f * inv_dp;
                add_face_or_split(q, e.f_q_m, w2, split_q);
                add_face_or_split(q, e.f_q_p, -w2, split_q);
            } else if (e.kind == kEdgeDirichletQ) {
                const double w1 = 2.0 * g1f * inv_dq;
                if (e.f_p_m >= 0) add_face_or_split(p, e.f_p_m, w1, split_p);
                else if (e.f_p_p >= 0) add_face_or_split(p, e.f_p_p, -w1, split_p);
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    const double w2 = g2f * inv_dp;
                    add_face_or_split(q, e.f_q_m, w2, split_q);
                    add_face_or_split(q, e.f_q_p, -w2, split_q);
                }
            } else if (e.kind == kEdgeDirichletP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    const double w1 = g1f * inv_dq;
                    add_face_or_split(p, e.f_p_m, w1, split_p);
                    add_face_or_split(p, e.f_p_p, -w1, split_p);
                }
                const double w2 = 2.0 * g2f * inv_dp;
                if (e.f_q_m >= 0) add_face_or_split(q, e.f_q_m, w2, split_q);
                else if (e.f_q_p >= 0) add_face_or_split(q, e.f_q_p, -w2, split_q);
            } else if (e.kind == kEdgeCornerBothDirichlet) {
                const double w1 = 2.0 * g1f * inv_dq;
                if (e.f_p_m >= 0) add_face_or_split(p, e.f_p_m, w1, split_p);
                else if (e.f_p_p >= 0) add_face_or_split(p, e.f_p_p, -w1, split_p);
                const double w2 = 2.0 * g2f * inv_dp;
                if (e.f_q_m >= 0) add_face_or_split(q, e.f_q_m, w2, split_q);
                else if (e.f_q_p >= 0) add_face_or_split(q, e.f_q_p, -w2, split_q);
            } else if (e.kind == kEdgeGhostQ && e.ghost_idx >= 0) {
                out_res.g[static_cast<size_t>(e.ghost_idx)] = g1f - e.volume * static_cast<double>(e.sign_q) * tp_ext;
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    const double w2 = g2f * inv_dp;
                    add_face_or_split(q, e.f_q_m, w2, split_q);
                    add_face_or_split(q, e.f_q_p, -w2, split_q);
                } else if (e.f_q_m >= 0) {
                    add_face_or_split(q, e.f_q_m, 2.0 * g2f * inv_dp, split_q);
                } else if (e.f_q_p >= 0) {
                    add_face_or_split(q, e.f_q_p, -2.0 * g2f * inv_dp, split_q);
                }
                if (tp_ext != 0.0) {
                    const double area_q = 2.0 * e.volume * inv_dq;
                    const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                    add_face_or_split(p, fp_in, area_q * tp_ext, split_p);
                }
            } else if (e.kind == kEdgeGhostP && e.ghost_idx >= 0) {
                out_res.g[static_cast<size_t>(e.ghost_idx)] = g2f - e.volume * static_cast<double>(e.sign_p) * tq_ext;
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    const double w1 = g1f * inv_dq;
                    add_face_or_split(p, e.f_p_m, w1, split_p);
                    add_face_or_split(p, e.f_p_p, -w1, split_p);
                } else if (e.f_p_m >= 0) {
                    add_face_or_split(p, e.f_p_m, 2.0 * g1f * inv_dq, split_p);
                } else if (e.f_p_p >= 0) {
                    add_face_or_split(p, e.f_p_p, -2.0 * g1f * inv_dq, split_p);
                }
                if (tq_ext != 0.0) {
                    const double area_p = 2.0 * e.volume * inv_dp;
                    const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                    add_face_or_split(q, fq_in, area_p * tq_ext, split_q);
                }
            } else if (e.kind == kEdgeCornerBothFree && e.ghost_idx >= 0) {
                out_res.g[static_cast<size_t>(e.ghost_idx)] =
                    (g1f + g2f) - e.volume * (static_cast<double>(e.sign_q) * tp_ext
                                            + static_cast<double>(e.sign_p) * tq_ext);
                if (tp_ext != 0.0) {
                    const double area_q = 2.0 * e.volume * inv_dq;
                    const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                    add_face_or_split(p, fp_in, area_q * tp_ext, split_p);
                }
                if (tq_ext != 0.0) {
                    const double area_p = 2.0 * e.volume * inv_dp;
                    const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                    add_face_or_split(q, fq_in, area_p * tq_ext, split_q);
                }
            }
        }
    }

    /* Pass 3: Schoenberg interface spring + viscous dashpot forces & interface energy */
    double e_if = 0.0;
    if (ws.v22.has_schoenberg) {
        for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
            const auto &sf = ws.v22.split_faces[sp];
            const double u_m = (sf.axis == 0u) ? ux[sf.face_idx]
                             : ((sf.axis == 1u) ? uy[sf.face_idx] : uz[sf.face_idx]);
            const double wn = u_split_plus[sp] - u_m;
            double t_n = sf.k_nn * wn;
            e_if += 0.5 * sf.area * sf.k_nn * wn * wn;

            const auto &iface = ws.v22.interfaces[sf.iface_idx];
            if (iface.has_offdiag_k) {
                for (int slot = 0; slot < 2; ++slot) {
                    const int cnt = sf.tan_slip_counts[slot];
                    if (cnt == 0) continue;
                    const double k_nt = iface.k_lab[sf.axis][sf.tan_axes[slot]];
                    if (k_nt == 0.0) continue;
                    const double inv_cnt = 1.0 / static_cast<double>(cnt);
                    double w_avg = 0.0;
                    for (int k = 0; k < cnt; ++k) {
                        const uint32_t se = sf.tan_slip_edges[slot][k];
                        w_avg += edge_slip_w[se];
                        out_res.w[se] += sf.area * inv_cnt * k_nt * wn;
                    }
                    w_avg *= inv_cnt;
                    t_n += k_nt * w_avg;
                    e_if += sf.area * k_nt * wn * w_avg;
                }
            }
            if (include_interface_dashpot && has_vel && v_sp_ptr != nullptr && sf.d_nn > 0.0) {
                const double v_m = (sf.axis == 0u) ? (*vx_ptr)[sf.face_idx]
                                 : ((sf.axis == 1u) ? (*vy_ptr)[sf.face_idx] : (*vz_ptr)[sf.face_idx]);
                t_n += sf.d_nn * ((*v_sp_ptr)[sp] - v_m);
            }
            const double fn_if = sf.area * t_n;
            if (sf.axis == 0u) out_res.ux[sf.face_idx] += fn_if;
            else if (sf.axis == 1u) out_res.uy[sf.face_idx] += fn_if;
            else out_res.uz[sf.face_idx] += fn_if;
            out_res.usp[sp] -= fn_if;
        }

        for (size_t se_idx = 0; se_idx < ws.v22.slip_edges.size(); ++se_idx) {
            const auto &se = ws.v22.slip_edges[se_idx];
            const double w = edge_slip_w[se_idx];
            double t_s = se.k_slip * w;
            e_if += 0.5 * se.area_e * se.k_slip * w * w;
            if (include_interface_dashpot && w_dot_ptr != nullptr && se.d_slip > 0.0) {
                t_s += se.d_slip * (*w_dot_ptr)[se_idx];
            }
            out_res.w[se_idx] += se.area_e * t_s;
        }

        if (ws.v22.has_offdiag_interface) {
            for (const auto &sf : ws.v22.split_faces) {
                const auto &iface = ws.v22.interfaces[sf.iface_idx];
                if (!iface.has_offdiag_k) continue;
                const double k_12 = iface.k_lab[sf.tan_axes[0]][sf.tan_axes[1]];
                if (k_12 == 0.0) continue;
                const int c0 = sf.tan_slip_counts[0];
                const int c1 = sf.tan_slip_counts[1];
                if (c0 == 0 || c1 == 0) continue;
                const double inv0 = 1.0 / static_cast<double>(c0);
                const double inv1 = 1.0 / static_cast<double>(c1);
                double w0 = 0.0, w1 = 0.0;
                for (int k = 0; k < c0; ++k) w0 += edge_slip_w[sf.tan_slip_edges[0][k]];
                for (int k = 0; k < c1; ++k) w1 += edge_slip_w[sf.tan_slip_edges[1][k]];
                w0 *= inv0;
                w1 *= inv1;
                e_if += sf.area * k_12 * w0 * w1;
                for (int k = 0; k < c0; ++k) out_res.w[sf.tan_slip_edges[0][k]] += sf.area * inv0 * k_12 * w1;
                for (int k = 0; k < c1; ++k) out_res.w[sf.tan_slip_edges[1][k]] += sf.area * inv1 * k_12 * w0;
            }
        }
    }

    /* Pass 4: Static external face forces & zeroing Dirichlet/air DOFs */
    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        const auto &info = ws.faces_x[f];
        if (info.active && !info.is_dirichlet) {
            if (include_external_loads) out_res.ux[f] += load_scale * info.static_force_n;
        } else {
            out_res.ux[f] = 0.0;
        }
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        const auto &info = ws.faces_y[f];
        if (info.active && !info.is_dirichlet) {
            if (include_external_loads) out_res.uy[f] += load_scale * info.static_force_n;
        } else {
            out_res.uy[f] = 0.0;
        }
    }
    for (uint64_t f = 0; f < ws.n_fz; ++f) {
        const auto &info = ws.faces_z[f];
        if (!is_ps2d && info.active && !info.is_dirichlet) {
            if (include_external_loads) out_res.uz[f] += load_scale * info.static_force_n;
        } else {
            out_res.uz[f] = 0.0;
        }
    }
    if (include_external_loads) {
        for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
            out_res.usp[sp] += load_scale * ws.v22.split_faces[sp].static_force_half;
        }
    }

    if (!std::isfinite(min_j)) min_j = 1.0;
    out_summary.e_el_bulk = e_el_bulk;
    out_summary.e_if = e_if;
    out_summary.e_mel = e_mel_total;
    out_summary.min_jacobian = min_j;
    out_summary.max_gl_strain = max_e;
    return true;
}

void apply_v22_tangent_matvec_cpu(
    const CpuHpcWorkspace &ws,
    const V22CellCacheCpu &cache,
    const V22PackedCpu &p_in,
    double dirichlet_scale,
    V22PackedCpu &k_out)
{
    k_out.init_zeros(ws);
    const bool is_ps2d = ws.plane_stress_2d;
    const bool use_virieux_split = !ws.v22.has_green_lagrange;

    std::vector<double> dg1[3], dg2[3];
    compute_v22_edge_gradients_cpu(
        ws, p_in.ux, p_in.uy, p_in.uz, p_in.usp, p_in.w, p_in.g,
        dirichlet_scale, true, dg1, dg2);

    std::vector<double> edge_dg1_f[3], edge_dg2_f[3];
    for (int f = 0; f < 3; ++f) {
        edge_dg1_f[f].assign(ws.edges[f].size(), 0.0);
        edge_dg2_f[f].assign(ws.edges[f].size(), 0.0);
    }

    for (uint32_t iz = 0; iz < ws.nz; ++iz) {
        for (uint32_t iy = 0; iy < ws.ny; ++iy) {
            for (uint32_t ix = 0; ix < ws.nx; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix;
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) continue;
                const auto &mat = ws.materials[mid];
                const uint32_t mat_kin = (mid < ws.v22.mat_kinematics.size())
                                         ? ws.v22.mat_kinematics[mid]
                                         : ws.v22.kinematics;

                double dx0 = 0.0, dx1 = 0.0, dy0 = 0.0, dy1 = 0.0, dz0 = 0.0, dz1 = 0.0;
                read_cell_normal_pair_cpu(ws, 0u, ix, iy, iz, p_in.ux, p_in.usp, dx0, dx1);
                read_cell_normal_pair_cpu(ws, 1u, ix, iy, iz, p_in.uy, p_in.usp, dy0, dy1);
                if (!is_ps2d) read_cell_normal_pair_cpu(ws, 2u, ix, iy, iz, p_in.uz, p_in.usp, dz0, dz1);
                const double dh00 = (dx1 - dx0) * ws.inv_dx;
                const double dh11 = (dy1 - dy0) * ws.inv_dy;
                const double dh22 = is_ps2d ? 0.0 : (dz1 - dz0) * ws.inv_dz;

                uint32_t e_yz[4], e_xz[4], e_xy[4];
                cell_four_edges_cpu(ws, 0u, ix, iy, iz, e_yz);
                cell_four_edges_cpu(ws, 1u, ix, iy, iz, e_xz);
                cell_four_edges_cpu(ws, 2u, ix, iy, iz, e_xy);
                auto avg4 = [](const std::vector<double> &a, const uint32_t ids[4]) -> double {
                    return 0.25 * (a[ids[0]] + a[ids[1]] + a[ids[2]] + a[ids[3]]);
                };
                const double dh12 = is_ps2d ? 0.0 : avg4(dg1[0], e_yz);
                const double dh21 = is_ps2d ? 0.0 : avg4(dg2[0], e_yz);
                const double dh02 = is_ps2d ? 0.0 : avg4(dg1[1], e_xz);
                const double dh20 = is_ps2d ? 0.0 : avg4(dg2[1], e_xz);
                const double dh01 = avg4(dg1[2], e_xy);
                const double dh10 = avg4(dg2[2], e_xy);
                const double df[3][3] = {{dh00, dh01, dh02}, {dh10, dh11, dh12}, {dh20, dh21, dh22}};

                double f_mat[3][3], s_tot[3][3], h_mat[3][3];
                for (int i = 0; i < 3; ++i) {
                    for (int j = 0; j < 3; ++j) {
                        f_mat[i][j] = cache.f_mat[9u * c + 3u * i + j];
                        s_tot[i][j] = cache.s_tot_mat[9u * c + 3u * i + j];
                        h_mat[i][j] = cache.cell_h[9u * c + 3u * i + j];
                    }
                }
                const double *d_ptr = &cache.d_mat[36u * c];

                double dp_mat[3][3]{};
                if (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
                    double de[3][3]{};
                    for (int i = 0; i < 3; ++i) {
                        for (int j = 0; j < 3; ++j) {
                            double s = 0.0;
                            for (int k = 0; k < 3; ++k) s += df[k][i] * f_mat[k][j] + f_mat[k][i] * df[k][j];
                            de[i][j] = 0.5 * s;
                        }
                    }
                    const double de_v[6] = {
                        de[0][0], de[1][1], de[2][2],
                        2.0 * de[1][2], 2.0 * de[0][2], 2.0 * de[0][1]
                    };
                    double ds_v[6]{};
                    for (int i = 0; i < 6; ++i) {
                        double s = 0.0;
                        for (int j = 0; j < 6; ++j) s += d_ptr[6 * i + j] * de_v[j];
                        ds_v[i] = s;
                    }
                    double ds_m[3][3]{}, kg[3][3]{}, km[3][3]{};
                    voigt6_to_sym3(ds_v, ds_m);
                    mul3x3(df, s_tot, kg);
                    mul3x3(f_mat, ds_m, km);
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) dp_mat[i][j] = kg[i][j] + km[i][j];
                } else {
                    const double de_v[6] = {dh00, dh11, dh22, dh12 + dh21, dh02 + dh20, dh01 + dh10};
                    double ds_v[6]{};
                    if (use_virieux_split) {
                        const double th = ws.theta_cell[c];
                        for (int i = 0; i < 3; ++i)
                            for (int j = 0; j < 3; ++j) ds_v[i] += mat.c_voigt[i][j] * de_v[j];
                        if (mat.has_aniso_coupling) {
                            for (int i = 0; i < 6; ++i)
                                for (int j = 0; j < 6; ++j) ds_v[i] += th * mat.delta_c_anis[i][j] * de_v[j];
                        }
                    } else {
                        for (int i = 0; i < 6; ++i) {
                            double s = 0.0;
                            for (int j = 0; j < 6; ++j) s += d_ptr[6 * i + j] * de_v[j];
                            ds_v[i] = s;
                        }
                    }
                    voigt6_to_sym3(ds_v, dp_mat);
                }

                double dp_stab_diag[3]{0.0, 0.0, 0.0};
                const uint32_t *e_fams[3] = {e_yz, e_xz, e_xy};
                constexpr uint8_t p_ax_arr[3] = {1u, 0u, 0u};
                constexpr uint8_t q_ax_arr[3] = {2u, 2u, 1u};
                constexpr int v_idx_arr[3] = {3, 4, 5};
                for (int fam_i = 0; fam_i < 3; ++fam_i) {
                    if (is_ps2d && fam_i != 2) continue;
                    const uint8_t p_ax = p_ax_arr[fam_i];
                    const uint8_t q_ax = q_ax_arr[fam_i];
                    if (use_virieux_split) {
                        for (int k = 0; k < 4; ++k) {
                            const uint32_t ek = e_fams[fam_i][k];
                            edge_dg1_f[fam_i][ek] += 0.25 * ws.vc * dp_mat[p_ax][q_ax];
                            edge_dg2_f[fam_i][ek] += 0.25 * ws.vc * dp_mat[q_ax][p_ax];
                        }
                    } else {
                        const bool is_gl = (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE);
                        const double f_pp = is_gl ? f_mat[p_ax][p_ax] : 1.0;
                        const double f_qq = is_gl ? f_mat[q_ax][q_ax] : 1.0;
                        const double df_pp = is_gl ? df[p_ax][p_ax] : 0.0;
                        const double df_qq = is_gl ? df[q_ax][q_ax] : 0.0;
                        const double h_pq = h_mat[p_ax][q_ax];
                        const double h_qp = h_mat[q_ax][p_ax];
                        const double dh_pq = df[p_ax][q_ax];
                        const double dh_qp = df[q_ax][p_ax];
                        const double mu_stab = mat.c_voigt[v_idx_arr[fam_i]][v_idx_arr[fam_i]];
                        for (int k = 0; k < 4; ++k) {
                            const uint32_t ek = e_fams[fam_i][k];
                            const double g1_diff = cache.edge_g1[fam_i][ek] - h_pq;
                            const double g2_diff = cache.edge_g2[fam_i][ek] - h_qp;
                            const double dg1_diff = dg1[fam_i][ek] - dh_pq;
                            const double dg2_diff = dg2[fam_i][ek] - dh_qp;
                            const double dk = f_pp * g1_diff + f_qq * g2_diff;
                            const double d_dk = df_pp * g1_diff + f_pp * dg1_diff + df_qq * g2_diff + f_qq * dg2_diff;
                            const double sk = 0.25 * ws.vc * mu_stab * dk;
                            const double dsk = 0.25 * ws.vc * mu_stab * d_dk;
                            edge_dg1_f[fam_i][ek] += 0.25 * ws.vc * dp_mat[p_ax][q_ax] + dsk * f_pp + sk * df_pp;
                            edge_dg2_f[fam_i][ek] += 0.25 * ws.vc * dp_mat[q_ax][p_ax] + dsk * f_qq + sk * df_qq;
                            if (is_gl) {
                                dp_stab_diag[p_ax] += dsk * g1_diff + sk * dg1_diff;
                                dp_stab_diag[q_ax] += dsk * g2_diff + sk * dg2_diff;
                            }
                        }
                    }
                }

                const double dp00 = ws.vc * dp_mat[0][0] + dp_stab_diag[0];
                const double dp11 = ws.vc * dp_mat[1][1] + dp_stab_diag[1];
                const double dp22 = ws.vc * dp_mat[2][2] + dp_stab_diag[2];

                uint32_t fx0 = 0u, fx1 = 0u, fy0 = 0u, fy1 = 0u, fz0 = 0u, fz1 = 0u;
                cell_normal_faces_cpu(ws, 0u, ix, iy, iz, fx0, fx1);
                const uint32_t sp_x0 = ws.v22.has_schoenberg ? ws.v22.face_to_split[0][fx0] : UINT32_MAX;
                if (sp_x0 != UINT32_MAX) k_out.usp[sp_x0] -= dp00 * ws.inv_dx;
                else k_out.ux[fx0] -= dp00 * ws.inv_dx;
                k_out.ux[fx1] += dp00 * ws.inv_dx;

                cell_normal_faces_cpu(ws, 1u, ix, iy, iz, fy0, fy1);
                const uint32_t sp_y0 = ws.v22.has_schoenberg ? ws.v22.face_to_split[1][fy0] : UINT32_MAX;
                if (sp_y0 != UINT32_MAX) k_out.usp[sp_y0] -= dp11 * ws.inv_dy;
                else k_out.uy[fy0] -= dp11 * ws.inv_dy;
                k_out.uy[fy1] += dp11 * ws.inv_dy;

                if (!is_ps2d) {
                    cell_normal_faces_cpu(ws, 2u, ix, iy, iz, fz0, fz1);
                    const uint32_t sp_z0 = ws.v22.has_schoenberg ? ws.v22.face_to_split[2][fz0] : UINT32_MAX;
                    if (sp_z0 != UINT32_MAX) k_out.usp[sp_z0] -= dp22 * ws.inv_dz;
                    else k_out.uz[fz0] -= dp22 * ws.inv_dz;
                    k_out.uz[fz1] += dp22 * ws.inv_dz;
                }
            }
        }
    }

    if (use_virieux_split) {
        for (int fam_i = 0; fam_i < 3; ++fam_i) {
            if (is_ps2d && fam_i != 2) continue;
            const size_t ne = ws.edges[fam_i].size();
            for (size_t ei = 0; ei < ne; ++ei) {
                const auto &e = ws.edges[fam_i][ei];
                if (e.kind == kEdgeAir) continue;
                const double df_sh = e.volume * e.c_eff * (dg1[fam_i][ei] + dg2[fam_i][ei]);
                edge_dg1_f[fam_i][ei] += df_sh;
                edge_dg2_f[fam_i][ei] += df_sh;
            }
        }
    }

    for (int fam_i = 0; fam_i < 3; ++fam_i) {
        const size_t ne = ws.edges[fam_i].size();
        for (size_t ei = 0; ei < ne; ++ei) {
            const auto &e = ws.edges[fam_i][ei];
            if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                const double ddg = 0.5 * (edge_dg1_f[fam_i][ei] - edge_dg2_f[fam_i][ei]);
                const size_t opp = static_cast<size_t>(e.opp_edge_idx);
                edge_dg1_f[fam_i][opp] += ddg;
                edge_dg2_f[fam_i][opp] -= ddg;
            }
        }
    }

    auto add_k_face = [&](uint8_t ax, int32_t f_idx, double val, bool is_split_dir) {
        if (f_idx < 0) return;
        const size_t fi = static_cast<size_t>(f_idx);
        if (is_split_dir && ws.v22.has_schoenberg) {
            const uint32_t sp = ws.v22.face_to_split[ax][fi];
            if (sp != UINT32_MAX) {
                const double half = 0.5 * val;
                if (ax == 0u) k_out.ux[fi] += half;
                else if (ax == 1u) k_out.uy[fi] += half;
                else k_out.uz[fi] += half;
                k_out.usp[sp] += half;
                return;
            }
        }
        if (ax == 0u) k_out.ux[fi] += val;
        else if (ax == 1u) k_out.uy[fi] += val;
        else k_out.uz[fi] += val;
    };

    const double inv_h[3] = {ws.inv_dx, ws.inv_dy, ws.inv_dz};
    for (int fam_i = 0; fam_i < 3; ++fam_i) {
        const uint8_t p = (fam_i == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam_i == kEdgeXy) ? 1u : 2u;
        const double inv_dq = inv_h[q];
        const double inv_dp = inv_h[p];
        const size_t ne = ws.edges[fam_i].size();
        for (size_t ei = 0; ei < ne; ++ei) {
            const auto &e = ws.edges[fam_i][ei];
            if (e.kind == kEdgeAir) continue;
            const double g1f = edge_dg1_f[fam_i][ei];
            const double g2f = edge_dg2_f[fam_i][ei];
            const uint32_t se_idx = ws.v22.has_schoenberg ? ws.v22.edge_to_slip[fam_i][ei] : UINT32_MAX;
            const bool split_q = (se_idx != UINT32_MAX) && ws.v22.slip_edges[se_idx].normal_is_q;
            const bool split_p = (se_idx != UINT32_MAX) && !ws.v22.slip_edges[se_idx].normal_is_q;

            if (se_idx != UINT32_MAX) {
                const auto &se = ws.v22.slip_edges[se_idx];
                const double gf = se.normal_is_q ? g1f : g2f;
                k_out.w[se_idx] -= gf / se.h_axis;
            }

            if (e.kind == kEdgeInterior) {
                const double w1 = g1f * inv_dq;
                add_k_face(p, e.f_p_m, -w1, split_p);
                add_k_face(p, e.f_p_p, w1, split_p);
                const double w2 = g2f * inv_dp;
                add_k_face(q, e.f_q_m, -w2, split_q);
                add_k_face(q, e.f_q_p, w2, split_q);
            } else if (e.kind == kEdgeDirichletQ) {
                const double w1 = 2.0 * g1f * inv_dq;
                if (e.f_p_m >= 0) add_k_face(p, e.f_p_m, -w1, split_p);
                else if (e.f_p_p >= 0) add_k_face(p, e.f_p_p, w1, split_p);
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    const double w2 = g2f * inv_dp;
                    add_k_face(q, e.f_q_m, -w2, split_q);
                    add_k_face(q, e.f_q_p, w2, split_q);
                }
            } else if (e.kind == kEdgeDirichletP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    const double w1 = g1f * inv_dq;
                    add_k_face(p, e.f_p_m, -w1, split_p);
                    add_k_face(p, e.f_p_p, w1, split_p);
                }
                const double w2 = 2.0 * g2f * inv_dp;
                if (e.f_q_m >= 0) add_k_face(q, e.f_q_m, -w2, split_q);
                else if (e.f_q_p >= 0) add_k_face(q, e.f_q_p, w2, split_q);
            } else if (e.kind == kEdgeCornerBothDirichlet) {
                const double w1 = 2.0 * g1f * inv_dq;
                if (e.f_p_m >= 0) add_k_face(p, e.f_p_m, -w1, split_p);
                else if (e.f_p_p >= 0) add_k_face(p, e.f_p_p, w1, split_p);
                const double w2 = 2.0 * g2f * inv_dp;
                if (e.f_q_m >= 0) add_k_face(q, e.f_q_m, -w2, split_q);
                else if (e.f_q_p >= 0) add_k_face(q, e.f_q_p, w2, split_q);
            } else if (e.kind == kEdgeGhostQ && e.ghost_idx >= 0) {
                k_out.g[static_cast<size_t>(e.ghost_idx)] = g1f;
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    const double w2 = g2f * inv_dp;
                    add_k_face(q, e.f_q_m, -w2, split_q);
                    add_k_face(q, e.f_q_p, w2, split_q);
                } else if (e.f_q_m >= 0) {
                    add_k_face(q, e.f_q_m, -2.0 * g2f * inv_dp, split_q);
                } else if (e.f_q_p >= 0) {
                    add_k_face(q, e.f_q_p, 2.0 * g2f * inv_dp, split_q);
                }
            } else if (e.kind == kEdgeGhostP && e.ghost_idx >= 0) {
                k_out.g[static_cast<size_t>(e.ghost_idx)] = g2f;
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    const double w1 = g1f * inv_dq;
                    add_k_face(p, e.f_p_m, -w1, split_p);
                    add_k_face(p, e.f_p_p, w1, split_p);
                } else if (e.f_p_m >= 0) {
                    add_k_face(p, e.f_p_m, -2.0 * g1f * inv_dq, split_p);
                } else if (e.f_p_p >= 0) {
                    add_k_face(p, e.f_p_p, 2.0 * g1f * inv_dq, split_p);
                }
            } else if (e.kind == kEdgeCornerBothFree && e.ghost_idx >= 0) {
                k_out.g[static_cast<size_t>(e.ghost_idx)] = g1f + g2f;
            }
        }
    }

    if (ws.v22.has_schoenberg) {
        for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
            const auto &sf = ws.v22.split_faces[sp];
            const double du_m = (sf.axis == 0u) ? p_in.ux[sf.face_idx]
                              : ((sf.axis == 1u) ? p_in.uy[sf.face_idx] : p_in.uz[sf.face_idx]);
            const double dwn = p_in.usp[sp] - du_m;
            double dt_n = sf.k_nn * dwn;
            const auto &iface = ws.v22.interfaces[sf.iface_idx];
            if (iface.has_offdiag_k) {
                for (int slot = 0; slot < 2; ++slot) {
                    const int cnt = sf.tan_slip_counts[slot];
                    if (cnt == 0) continue;
                    const double k_nt = iface.k_lab[sf.axis][sf.tan_axes[slot]];
                    if (k_nt == 0.0) continue;
                    const double inv_cnt = 1.0 / static_cast<double>(cnt);
                    double dw_avg = 0.0;
                    for (int k = 0; k < cnt; ++k) {
                        const uint32_t se = sf.tan_slip_edges[slot][k];
                        dw_avg += p_in.w[se];
                        k_out.w[se] += sf.area * inv_cnt * k_nt * dwn;
                    }
                    dt_n += k_nt * (dw_avg * inv_cnt);
                }
            }
            const double dfn = sf.area * dt_n;
            if (sf.axis == 0u) k_out.ux[sf.face_idx] -= dfn;
            else if (sf.axis == 1u) k_out.uy[sf.face_idx] -= dfn;
            else k_out.uz[sf.face_idx] -= dfn;
            k_out.usp[sp] += dfn;
        }
        for (size_t se_idx = 0; se_idx < ws.v22.slip_edges.size(); ++se_idx) {
            const auto &se = ws.v22.slip_edges[se_idx];
            k_out.w[se_idx] += se.area_e * se.k_slip * p_in.w[se_idx];
        }
        if (ws.v22.has_offdiag_interface) {
            for (const auto &sf : ws.v22.split_faces) {
                const auto &iface = ws.v22.interfaces[sf.iface_idx];
                if (!iface.has_offdiag_k) continue;
                const double k_12 = iface.k_lab[sf.tan_axes[0]][sf.tan_axes[1]];
                if (k_12 == 0.0) continue;
                const int c0 = sf.tan_slip_counts[0];
                const int c1 = sf.tan_slip_counts[1];
                if (c0 == 0 || c1 == 0) continue;
                const double inv0 = 1.0 / static_cast<double>(c0);
                const double inv1 = 1.0 / static_cast<double>(c1);
                double dw0 = 0.0, dw1 = 0.0;
                for (int k = 0; k < c0; ++k) dw0 += p_in.w[sf.tan_slip_edges[0][k]];
                for (int k = 0; k < c1; ++k) dw1 += p_in.w[sf.tan_slip_edges[1][k]];
                dw0 *= inv0;
                dw1 *= inv1;
                for (int k = 0; k < c0; ++k) k_out.w[sf.tan_slip_edges[0][k]] += sf.area * inv0 * k_12 * dw1;
                for (int k = 0; k < c1; ++k) k_out.w[sf.tan_slip_edges[1][k]] += sf.area * inv1 * k_12 * dw0;
            }
        }
    }

    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        if (!ws.faces_x[f].active || ws.faces_x[f].is_dirichlet) k_out.ux[f] = 0.0;
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        if (!ws.faces_y[f].active || ws.faces_y[f].is_dirichlet) k_out.uy[f] = 0.0;
    }
    for (uint64_t f = 0; f < ws.n_fz; ++f) {
        if (is_ps2d || !ws.faces_z[f].active || ws.faces_z[f].is_dirichlet) k_out.uz[f] = 0.0;
    }
}

void compute_v22_tangent_diag_cpu(const CpuHpcWorkspace &ws, V22PackedCpu &diag) {
    diag.init_zeros(ws);
    const double inv_h2[3] = {ws.inv_dx * ws.inv_dx, ws.inv_dy * ws.inv_dy, ws.inv_dz * ws.inv_dz};

    auto add_normal_diag = [&](uint8_t ax, const std::vector<CpuFaceInfo> &faces, std::vector<double> &d_arr) {
        for (size_t f = 0; f < faces.size(); ++f) {
            const auto &fi = faces[f];
            if (!fi.active || fi.is_dirichlet) continue;
            double d = 0.0;
            if (fi.c_minus >= 0) {
                const uint16_t m = ws.material_id_mask[static_cast<size_t>(fi.c_minus)];
                if (m > 0u) d += ws.vc * ws.materials[m].c_voigt[ax][ax] * inv_h2[ax];
            }
            if (fi.c_plus >= 0) {
                const uint16_t m = ws.material_id_mask[static_cast<size_t>(fi.c_plus)];
                if (m > 0u) d += ws.vc * ws.materials[m].c_voigt[ax][ax] * inv_h2[ax];
            }
            d_arr[f] = std::max(d, 1.0e-30);
        }
    };
    add_normal_diag(0u, ws.faces_x, diag.ux);
    add_normal_diag(1u, ws.faces_y, diag.uy);
    if (!ws.plane_stress_2d) add_normal_diag(2u, ws.faces_z, diag.uz);

    for (int fam_i = 0; fam_i < 3; ++fam_i) {
        if (ws.plane_stress_2d && fam_i != 2) continue;
        const uint8_t p = (fam_i == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam_i == kEdgeXy) ? 1u : 2u;
        for (const auto &e : ws.edges[fam_i]) {
            if (e.kind == kEdgeAir) continue;
            const double kp = e.volume * e.c_eff * inv_h2[q];
            const double kq = e.volume * e.c_eff * inv_h2[p];
            const double mp = (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) ? 4.0 : 1.0;
            const double mq = (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) ? 4.0 : 1.0;
            auto add_d = [&](uint8_t ax, int32_t fi, double v) {
                if (fi < 0) return;
                if (ax == 0u) diag.ux[static_cast<size_t>(fi)] += v;
                else if (ax == 1u) diag.uy[static_cast<size_t>(fi)] += v;
                else diag.uz[static_cast<size_t>(fi)] += v;
            };
            if (e.kind != kEdgeGhostQ && e.kind != kEdgeCornerBothFree) {
                add_d(p, e.f_p_m, mp * kp);
                add_d(p, e.f_p_p, mp * kp);
            }
            if (e.kind != kEdgeGhostP && e.kind != kEdgeCornerBothFree) {
                add_d(q, e.f_q_m, mq * kq);
                add_d(q, e.f_q_p, mq * kq);
            }
        }
    }

    for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
        const auto &sf = ws.v22.split_faces[sp];
        const uint16_t mp = (sf.c_plus >= 0) ? ws.material_id_mask[static_cast<size_t>(sf.c_plus)] : 0u;
        const double cp = (mp > 0u) ? ws.materials[mp].c_voigt[sf.axis][sf.axis] : 1.0;
        const double k_if = sf.area * sf.k_nn;
        diag.usp[sp] = std::max(sf.area * cp / sf.h_axis + k_if, 1.0e-30);
        if (sf.axis == 0u) diag.ux[sf.face_idx] += k_if;
        else if (sf.axis == 1u) diag.uy[sf.face_idx] += k_if;
        else diag.uz[sf.face_idx] += k_if;
    }
    for (uint32_t gi = 0; gi < ws.n_ghost; ++gi) {
        const auto &gr = ws.ghost_edges[gi];
        const auto &e = ws.edges[gr.family][static_cast<size_t>(gr.edge_idx)];
        const double mult = (e.kind == kEdgeCornerBothFree) ? 4.0 : 1.0;
        diag.g[gi] = std::max(mult * e.volume * e.c_eff, 1.0e-30);
    }
    for (size_t se_idx = 0; se_idx < ws.v22.slip_edges.size(); ++se_idx) {
        const auto &se = ws.v22.slip_edges[se_idx];
        diag.w[se_idx] = std::max(se.area_e * (se.k_slip + se.c_harm / se.h_axis), 1.0e-30);
    }
}

void project_rbm_cpu(const std::vector<V22PackedCpu> &modes, V22PackedCpu &v) {
    for (const auto &m : modes) {
        const double d = v.dot(m);
        v.axpy(-d, m);
    }
}

std::vector<V22PackedCpu> build_v22_rbm_modes_cpu(
    const CpuHpcWorkspace &ws,
    const V22CellCacheCpu &cache)
{
    std::vector<V22PackedCpu> modes;
    int32_t max_comp = -1;
    for (const auto &f : ws.faces_x) if (f.active && !f.is_dirichlet) max_comp = std::max(max_comp, f.comp_id);
    for (const auto &f : ws.faces_y) if (f.active && !f.is_dirichlet) max_comp = std::max(max_comp, f.comp_id);
    for (const auto &f : ws.faces_z) if (f.active && !f.is_dirichlet) max_comp = std::max(max_comp, f.comp_id);
    if (max_comp < 0) return modes;

    const double h_min = std::max(std::min({ws.dx, ws.dy, ws.dz}), 1.0e-30);
    double c_max = 1.0;
    for (size_t i = 1; i < ws.materials.size(); ++i) {
        c_max = std::max({c_max, ws.materials[i].c_voigt[0][0], ws.materials[i].c_voigt[1][1], ws.materials[i].c_voigt[2][2]});
    }
    const double k_scale = c_max * ws.vc / (h_min * h_min);

    /* Determine cell component from any incident active face */
    std::vector<int32_t> cell_comp(ws.n_cells, -1);
    for (const auto &f : ws.faces_x) {
        if (f.comp_id < 0) continue;
        if (f.c_minus >= 0) cell_comp[static_cast<size_t>(f.c_minus)] = f.comp_id;
        if (f.c_plus >= 0) cell_comp[static_cast<size_t>(f.c_plus)] = f.comp_id;
    }
    for (const auto &f : ws.faces_y) {
        if (f.comp_id < 0) continue;
        if (f.c_minus >= 0) cell_comp[static_cast<size_t>(f.c_minus)] = f.comp_id;
        if (f.c_plus >= 0) cell_comp[static_cast<size_t>(f.c_plus)] = f.comp_id;
    }
    for (const auto &f : ws.faces_z) {
        if (f.comp_id < 0) continue;
        if (f.c_minus >= 0) cell_comp[static_cast<size_t>(f.c_minus)] = f.comp_id;
        if (f.c_plus >= 0) cell_comp[static_cast<size_t>(f.c_plus)] = f.comp_id;
    }

    V22PackedCpu kv;
    kv.init_zeros(ws);
    for (int32_t comp = 0; comp <= max_comp; ++comp) {
        double center[3]{0.0, 0.0, 0.0};
        double bmin[3]{std::numeric_limits<double>::infinity(),
                       std::numeric_limits<double>::infinity(),
                       std::numeric_limits<double>::infinity()};
        double bmax[3]{-std::numeric_limits<double>::infinity(),
                       -std::numeric_limits<double>::infinity(),
                       -std::numeric_limits<double>::infinity()};
        size_t count = 0;
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            if (cell_comp[c] == comp && ws.material_id_mask[c] > 0u) {
                double p[3];
                cell_position_cpu(ws, c, p);
                for (int a = 0; a < 3; ++a) {
                    center[a] += p[a];
                    bmin[a] = std::min(bmin[a], p[a]);
                    bmax[a] = std::max(bmax[a], p[a]);
                }
                ++count;
            }
        }
        if (count == 0) continue;
        for (int a = 0; a < 3; ++a) center[a] /= static_cast<double>(count);
        const double span = std::max({bmax[0] - bmin[0], bmax[1] - bmin[1], bmax[2] - bmin[2], h_min});

        const std::vector<int> cand = ws.plane_stress_2d ? std::vector<int>{0, 1, 5}
                                                         : std::vector<int>{0, 1, 2, 3, 4, 5};
        std::vector<V22PackedCpu> comp_modes;
        for (int kind : cand) {
            V22PackedCpu v;
            v.init_zeros(ws);
            if (kind == 0) {
                for (uint32_t i = 0; i < ws.n_fx; ++i)
                    if (ws.faces_x[i].active && !ws.faces_x[i].is_dirichlet && ws.faces_x[i].comp_id == comp) v.ux[i] = 1.0;
            } else if (kind == 1) {
                for (uint32_t i = 0; i < ws.n_fy; ++i)
                    if (ws.faces_y[i].active && !ws.faces_y[i].is_dirichlet && ws.faces_y[i].comp_id == comp) v.uy[i] = 1.0;
            } else if (kind == 2) {
                for (uint32_t i = 0; i < ws.n_fz; ++i)
                    if (ws.faces_z[i].active && !ws.faces_z[i].is_dirichlet && ws.faces_z[i].comp_id == comp) v.uz[i] = 1.0;
            } else if (kind == 3) {
                for (uint32_t i = 0; i < ws.n_fy; ++i) {
                    if (ws.faces_y[i].active && !ws.faces_y[i].is_dirichlet && ws.faces_y[i].comp_id == comp) {
                        double p[3]; face_position_cpu(ws, 1u, i, p);
                        v.uy[i] = -(p[2] - center[2]) / span;
                    }
                }
                for (uint32_t i = 0; i < ws.n_fz; ++i) {
                    if (ws.faces_z[i].active && !ws.faces_z[i].is_dirichlet && ws.faces_z[i].comp_id == comp) {
                        double p[3]; face_position_cpu(ws, 2u, i, p);
                        v.uz[i] = (p[1] - center[1]) / span;
                    }
                }
            } else if (kind == 4) {
                for (uint32_t i = 0; i < ws.n_fx; ++i) {
                    if (ws.faces_x[i].active && !ws.faces_x[i].is_dirichlet && ws.faces_x[i].comp_id == comp) {
                        double p[3]; face_position_cpu(ws, 0u, i, p);
                        v.ux[i] = (p[2] - center[2]) / span;
                    }
                }
                for (uint32_t i = 0; i < ws.n_fz; ++i) {
                    if (ws.faces_z[i].active && !ws.faces_z[i].is_dirichlet && ws.faces_z[i].comp_id == comp) {
                        double p[3]; face_position_cpu(ws, 2u, i, p);
                        v.uz[i] = -(p[0] - center[0]) / span;
                    }
                }
            } else if (kind == 5) {
                for (uint32_t i = 0; i < ws.n_fx; ++i) {
                    if (ws.faces_x[i].active && !ws.faces_x[i].is_dirichlet && ws.faces_x[i].comp_id == comp) {
                        double p[3]; face_position_cpu(ws, 0u, i, p);
                        v.ux[i] = -(p[1] - center[1]) / span;
                    }
                }
                for (uint32_t i = 0; i < ws.n_fy; ++i) {
                    if (ws.faces_y[i].active && !ws.faces_y[i].is_dirichlet && ws.faces_y[i].comp_id == comp) {
                        double p[3]; face_position_cpu(ws, 1u, i, p);
                        v.uy[i] = (p[0] - center[0]) / span;
                    }
                }
            }

            for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
                const auto &sf = ws.v22.split_faces[sp];
                v.usp[sp] = (sf.axis == 0u) ? v.ux[sf.face_idx]
                          : ((sf.axis == 1u) ? v.uy[sf.face_idx] : v.uz[sf.face_idx]);
            }
            if (kind >= 3) {
                auto rot_grad = [&](uint8_t a, uint8_t b) -> double {
                    if (kind == 3 && a == 1u && b == 2u) return -1.0 / span;
                    if (kind == 3 && a == 2u && b == 1u) return  1.0 / span;
                    if (kind == 4 && a == 0u && b == 2u) return  1.0 / span;
                    if (kind == 4 && a == 2u && b == 0u) return -1.0 / span;
                    if (kind == 5 && a == 0u && b == 1u) return -1.0 / span;
                    if (kind == 5 && a == 1u && b == 0u) return  1.0 / span;
                    return 0.0;
                };
                for (uint32_t gi = 0; gi < ws.n_ghost; ++gi) {
                    const auto &gr = ws.ghost_edges[gi];
                    const auto &e = ws.edges[gr.family][static_cast<size_t>(gr.edge_idx)];
                    bool in_comp = false;
                    for (uint8_t k = 0; k < e.n_mech; ++k) {
                        if (cell_comp[static_cast<size_t>(e.cells[k])] == comp) in_comp = true;
                    }
                    if (!in_comp) continue;
                    const uint8_t p = (gr.family == kEdgeYz) ? 1u : 0u;
                    const uint8_t q = (gr.family == kEdgeXy) ? 1u : 2u;
                    if (e.kind == kEdgeGhostQ) v.g[gi] = rot_grad(p, q);
                    else if (e.kind == kEdgeGhostP) v.g[gi] = rot_grad(q, p);
                    else if (e.kind == kEdgeCornerBothFree) v.g[gi] = 0.5 * (rot_grad(p, q) + rot_grad(q, p));
                }
            }

            for (const auto &b : comp_modes) {
                const double d = v.dot(b);
                v.axpy(-d, b);
            }
            const double nrm = v.norm();
            if (nrm <= 1.0e-12) continue;
            v.scale(1.0 / nrm);

            apply_v22_tangent_matvec_cpu(ws, cache, v, 0.0, kv);
            const double ray = std::fabs(v.dot(kv));
            const double res_nrm = kv.norm();
            if (ray <= 1.0e-10 * k_scale && res_nrm <= 1.0e-8 * k_scale) {
                comp_modes.push_back(std::move(v));
            }
        }
        for (auto &m : comp_modes) modes.push_back(std::move(m));
    }
    return modes;
}

template <typename FMatvec>
void solve_v22_linear_pcg_cpu(
    const CpuHpcWorkspace &ws,
    FMatvec matvec,
    const V22PackedCpu &diag,
    const std::vector<V22PackedCpu> &rbm,
    const V22PackedCpu &rhs,
    double rtol,
    size_t max_iters,
    V22PackedCpu &sol)
{
    sol.init_zeros(ws);
    V22PackedCpu b = rhs;
    project_rbm_cpu(rbm, b);
    const double b_norm = b.norm();
    if (b_norm <= 1.0e-300) return;

    auto apply_precond = [&](const V22PackedCpu &r, V22PackedCpu &z) {
        for (size_t i = 0; i < r.ux.size(); ++i) z.ux[i] = (diag.ux[i] > 1.0e-30) ? (r.ux[i] / diag.ux[i]) : 0.0;
        for (size_t i = 0; i < r.uy.size(); ++i) z.uy[i] = (diag.uy[i] > 1.0e-30) ? (r.uy[i] / diag.uy[i]) : 0.0;
        for (size_t i = 0; i < r.uz.size(); ++i) z.uz[i] = (diag.uz[i] > 1.0e-30) ? (r.uz[i] / diag.uz[i]) : 0.0;
        for (size_t i = 0; i < r.usp.size(); ++i) z.usp[i] = (diag.usp[i] > 1.0e-30) ? (r.usp[i] / diag.usp[i]) : 0.0;
        for (size_t i = 0; i < r.g.size(); ++i) z.g[i] = (diag.g[i] > 1.0e-30) ? (r.g[i] / diag.g[i]) : 0.0;
        for (size_t i = 0; i < r.w.size(); ++i) z.w[i] = (diag.w[i] > 1.0e-30) ? (r.w[i] / diag.w[i]) : 0.0;
        project_rbm_cpu(rbm, z);
    };

    V22PackedCpu r = b;
    V22PackedCpu z; z.init_zeros(ws);
    apply_precond(r, z);
    V22PackedCpu p = z;
    V22PackedCpu ap; ap.init_zeros(ws);
    double rz = r.dot(z);

    for (size_t it = 0; it < max_iters; ++it) {
        matvec(p, ap);
        project_rbm_cpu(rbm, ap);
        const double pap = p.dot(ap);
        if (!std::isfinite(pap) || std::fabs(pap) <= 1.0e-300) break;
        if (pap <= 0.0) {
            const double pn2 = std::max(p.dot(p), 1.0e-30);
            sol.axpy(1.0e-2 / std::max(std::fabs(pap) / pn2, 1.0), z);
            project_rbm_cpu(rbm, sol);
            break;
        }
        const double alpha = rz / pap;
        sol.axpy(alpha, p);
        r.axpy(-alpha, ap);
        project_rbm_cpu(rbm, r);
        if (r.norm() / b_norm <= rtol) {
            project_rbm_cpu(rbm, sol);
            return;
        }
        apply_precond(r, z);
        const double rz_new = r.dot(z);
        if (!std::isfinite(rz_new) || std::fabs(rz) <= 1.0e-300) break;
        const double beta = rz_new / rz;
        p.scale(beta);
        p.axpy(1.0, z);
        project_rbm_cpu(rbm, p);
        rz = rz_new;
    }
    project_rbm_cpu(rbm, sol);
}

bool has_viscous_memory(const CpuSchoenbergEdgeSlip &edge) {
    return edge.d_slip > 0.0 || edge.eta_harm > 0.0;
}

bool solve_v22_auxiliary_closure_cpu(
    const CpuHpcWorkspace &ws,
    const std::vector<double> &ux,
    const std::vector<double> &uy,
    const std::vector<double> &uz,
    const std::vector<double> &u_split_plus,
    const std::vector<double> *vx_ptr,
    const std::vector<double> *vy_ptr,
    const std::vector<double> *vz_ptr,
    const std::vector<double> *v_sp_ptr,
    const std::vector<double> *w_dot_ptr,
    const std::vector<double> *g_dot_ptr,
    const double *m_mech,
    double load_scale,
    bool include_external_loads,
    bool solve_all_slip,
    std::vector<double> &edge_slip_w,
    std::vector<double> &gl_ghost_g,
    V22CellCacheCpu &cache,
    V22EvalSummaryCpu &eval_out,
    std::string &err_out)
{
    const size_t ng = ws.n_ghost;
    const auto &slips = ws.v22.slip_edges;
    const size_t nw = solve_all_slip ? slips.size() :
        static_cast<size_t>(std::count_if(slips.begin(), slips.end(),
            [](const CpuSchoenbergEdgeSlip &edge) { return !has_viscous_memory(edge); }));
    const bool solve_slip = nw > 0u;
    // Freeze only viscous corrections. Their jumps still enter the full residual.
    const auto project_slip = [&](std::vector<double> &vec) {
        if (!solve_all_slip) {
            for (size_t i = 0; i < slips.size(); ++i) {
                if (has_viscous_memory(slips[i])) vec[i] = 0.0;
            }
        }
    };

    /* Seed uninitialized Green-Lagrange ghost variables from adjacent interior edges
     * so arbitrary finite 3D rotations start inside J > 0! */
    if (ng > 0u && ws.v22.has_green_lagrange) {
        bool all_zero = true;
        for (double v : gl_ghost_g) { if (v != 0.0) { all_zero = false; break; } }
        if (all_zero) {
            std::vector<double> g1_tmp[3], g2_tmp[3];
            compute_v22_edge_gradients_cpu(
                ws, ux, uy, uz, u_split_plus, edge_slip_w, gl_ghost_g,
                load_scale, true, g1_tmp, g2_tmp);
            for (size_t gi = 0; gi < ng; ++gi) {
                const auto &gr = ws.ghost_edges[gi];
                const auto &e = ws.edges[gr.family][static_cast<size_t>(gr.edge_idx)];
                if (e.n_mech == 0u || e.cells[0] < 0) continue;
                const uint64_t c0 = static_cast<uint64_t>(e.cells[0]);
                const uint32_t ix = static_cast<uint32_t>(c0 % ws.nx);
                const uint32_t iy = static_cast<uint32_t>((c0 / ws.nx) % ws.ny);
                const uint32_t iz = static_cast<uint32_t>(c0 / (static_cast<uint64_t>(ws.nx) * ws.ny));
                uint32_t e4[4];
                cell_four_edges_cpu(ws, gr.family, ix, iy, iz, e4);
                if (e.kind == kEdgeGhostQ) {
                    double sum = 0.0; int cnt = 0;
                    for (int k = 0; k < 4; ++k) {
                        const uint8_t kk = ws.edges[gr.family][e4[k]].kind;
                        if (kk != kEdgeGhostQ && kk != kEdgeCornerBothFree && kk != kEdgeAir) {
                            sum += g1_tmp[gr.family][e4[k]];
                            ++cnt;
                        }
                    }
                    gl_ghost_g[gi] = (cnt > 0) ? (sum / static_cast<double>(cnt)) : -g2_tmp[gr.family][static_cast<size_t>(gr.edge_idx)];
                } else if (e.kind == kEdgeGhostP) {
                    double sum = 0.0; int cnt = 0;
                    for (int k = 0; k < 4; ++k) {
                        const uint8_t kk = ws.edges[gr.family][e4[k]].kind;
                        if (kk != kEdgeGhostP && kk != kEdgeCornerBothFree && kk != kEdgeAir) {
                            sum += g2_tmp[gr.family][e4[k]];
                            ++cnt;
                        }
                    }
                    gl_ghost_g[gi] = (cnt > 0) ? (sum / static_cast<double>(cnt)) : -g1_tmp[gr.family][static_cast<size_t>(gr.edge_idx)];
                } else if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                    const size_t opp = static_cast<size_t>(e.opp_edge_idx);
                    gl_ghost_g[gi] = 0.5 * (g1_tmp[gr.family][opp] + g2_tmp[gr.family][opp]);
                }
            }
        }
    }

    V22PackedCpu res;
    if (!evaluate_v22_forces_and_residuals_cpu(
            ws, ux, uy, uz, u_split_plus, edge_slip_w, gl_ghost_g,
            vx_ptr, vy_ptr, vz_ptr, v_sp_ptr, w_dot_ptr, g_dot_ptr,
            m_mech, load_scale, include_external_loads, false,
            cache, res, eval_out, err_out)) {
        return false;
    }
    if (ng == 0u && nw == 0u) return true;

    V22PackedCpu diag;
    compute_v22_tangent_diag_cpu(ws, diag);
    const int max_nl = ws.v22.has_green_lagrange ? 15 : 2;
    V22PackedCpu zero_p; zero_p.init_zeros(ws);
    V22PackedCpu ap; ap.init_zeros(ws);

    for (int nit = 0; nit < max_nl; ++nit) {
        project_slip(res.w);
        double max_aux_err = 0.0;
        for (size_t i = 0; i < ng; ++i) {
            max_aux_err = std::max(max_aux_err, std::fabs(res.g[i]) / std::max(diag.g[i], 1.0e-300));
        }
        if (solve_slip) {
            for (size_t i = 0; i < ws.v22.slip_edges.size(); ++i) {
                const double denom = std::max(diag.w[i] * ws.v22.slip_edges[i].h_axis, 1.0e-300);
                max_aux_err = std::max(max_aux_err, std::fabs(res.w[i]) / denom);
            }
        }
        if (max_aux_err <= 1.0e-13) break;

        std::vector<double> r_g(ng), z_g(ng), p_g(ng), sol_g(ng, 0.0);
        std::vector<double> r_w(ws.v22.slip_edges.size(), 0.0), z_w(ws.v22.slip_edges.size(), 0.0);
        std::vector<double> p_w(ws.v22.slip_edges.size(), 0.0), sol_w(ws.v22.slip_edges.size(), 0.0);
        double b2 = 0.0, rz = 0.0;
        for (size_t i = 0; i < ng; ++i) {
            r_g[i] = -res.g[i];
            b2 += r_g[i] * r_g[i];
            z_g[i] = r_g[i] / diag.g[i];
            p_g[i] = z_g[i];
            rz += r_g[i] * z_g[i];
        }
        if (solve_slip) {
            for (size_t i = 0; i < r_w.size(); ++i) {
                r_w[i] = -res.w[i];
                b2 += r_w[i] * r_w[i];
                z_w[i] = r_w[i] / diag.w[i];
                p_w[i] = z_w[i];
                rz += r_w[i] * z_w[i];
            }
        }
        const double b_norm = std::sqrt(b2);
        if (b_norm <= 1.0e-300) break;

        const size_t pcg_max = (ng + nw) * 2u + 32u;
        for (size_t it = 0; it < pcg_max; ++it) {
            zero_p.g = p_g;
            zero_p.w = p_w;
            apply_v22_tangent_matvec_cpu(ws, cache, zero_p, 0.0, ap);
            project_slip(ap.w);
            double pap = 0.0;
            for (size_t i = 0; i < ng; ++i) pap += p_g[i] * ap.g[i];
            if (solve_slip) for (size_t i = 0; i < r_w.size(); ++i) pap += p_w[i] * ap.w[i];
            if (!std::isfinite(pap) || pap <= 1.0e-300) break;
            const double alpha = rz / pap;
            double rn2 = 0.0;
            for (size_t i = 0; i < ng; ++i) {
                sol_g[i] += alpha * p_g[i];
                r_g[i] -= alpha * ap.g[i];
                rn2 += r_g[i] * r_g[i];
            }
            if (solve_slip) {
                for (size_t i = 0; i < r_w.size(); ++i) {
                    sol_w[i] += alpha * p_w[i];
                    r_w[i] -= alpha * ap.w[i];
                    rn2 += r_w[i] * r_w[i];
                }
            }
            if (std::sqrt(rn2) <= 1.0e-13 * b_norm) break;
            double rz_new = 0.0;
            for (size_t i = 0; i < ng; ++i) { z_g[i] = r_g[i] / diag.g[i]; rz_new += r_g[i] * z_g[i]; }
            if (solve_slip) {
                for (size_t i = 0; i < r_w.size(); ++i) { z_w[i] = r_w[i] / diag.w[i]; rz_new += r_w[i] * z_w[i]; }
            }
            if (!std::isfinite(rz_new) || std::fabs(rz) <= 1.0e-300) break;
            const double beta = rz_new / rz;
            for (size_t i = 0; i < ng; ++i) p_g[i] = z_g[i] + beta * p_g[i];
            if (solve_slip) for (size_t i = 0; i < r_w.size(); ++i) p_w[i] = z_w[i] + beta * p_w[i];
            rz = rz_new;
        }

        const std::vector<double> orig_g = gl_ghost_g;
        const std::vector<double> orig_w = edge_slip_w;
        double step = 1.0;
        bool accepted = false;
        for (int ls = 0; ls < 10; ++ls) {
            for (size_t i = 0; i < ng; ++i) gl_ghost_g[i] = orig_g[i] + step * sol_g[i];
            if (solve_slip) {
                for (size_t i = 0; i < edge_slip_w.size(); ++i) edge_slip_w[i] = orig_w[i] + step * sol_w[i];
            }
            std::string ls_err;
            if (evaluate_v22_forces_and_residuals_cpu(
                    ws, ux, uy, uz, u_split_plus, edge_slip_w, gl_ghost_g,
                    vx_ptr, vy_ptr, vz_ptr, v_sp_ptr, w_dot_ptr, g_dot_ptr,
                    m_mech, load_scale, include_external_loads, false,
                    cache, res, eval_out, ls_err)) {
                accepted = true;
                break;
            }
            step *= 0.5;
        }
        if (!accepted) {
            gl_ghost_g = orig_g;
            edge_slip_w = orig_w;
            err_out = "green_lagrange_inverted_element: ghost boundary closure failed with J <= 0";
            return false;
        }
        double sn2 = 0.0;
        for (double v : sol_g) sn2 += v * v;
        if (solve_slip) for (double v : sol_w) sn2 += v * v;
        if (std::sqrt(sn2) <= 1.0e-14) break;
    }
    return true;
}

void update_viscous_edge_slips_cpu(
    const CpuHpcWorkspace &ws,
    const std::vector<double> &ux,
    const std::vector<double> &uy,
    const std::vector<double> &uz,
    const std::vector<double> &u_split_plus,
    const std::vector<double> &vx,
    const std::vector<double> &vy,
    const std::vector<double> &vz,
    const std::vector<double> &v_split_plus,
    const std::vector<double> &gl_ghost_g,
    double dt,
    std::vector<double> &edge_slip_w,
    std::vector<double> &edge_slip_w_dot)
{
    if (dt <= 0.0 || !ws.v22.has_schoenberg || ws.v22.slip_edges.empty()) return;
    std::vector<double> g1[3], g2[3], g1_dot[3], g2_dot[3];
    std::vector<double> zero_w(ws.v22.slip_edges.size(), 0.0);
    std::vector<double> zero_g(ws.n_ghost, 0.0);
    compute_v22_edge_gradients_cpu(ws, ux, uy, uz, u_split_plus, zero_w, gl_ghost_g, 1.0, false, g1, g2);
    compute_v22_edge_gradients_cpu(ws, vx, vy, vz, v_split_plus, zero_w, zero_g, 0.0, false, g1_dot, g2_dot);

    for (size_t se_idx = 0; se_idx < ws.v22.slip_edges.size(); ++se_idx) {
        const auto &se = ws.v22.slip_edges[se_idx];
        const double gamma_tot = g1[se.family][se.edge_idx] + g2[se.family][se.edge_idx];
        const double gamma_dot = g1_dot[se.family][se.edge_idx] + g2_dot[se.family][se.edge_idx];
        const double k_tot = se.k_slip + se.c_harm / se.h_axis;
        const double d_tot = se.d_slip + se.eta_harm / se.h_axis;
        if (d_tot <= 0.0) continue;
        const double traction = se.c_harm * gamma_tot + se.eta_harm * gamma_dot;
        const double rate = (traction - k_tot * edge_slip_w[se_idx]) / (d_tot + dt * k_tot);
        edge_slip_w[se_idx] += dt * rate;
        edge_slip_w_dot[se_idx] = rate;
    }
}

void apply_schoenberg_normal_dashpot_kick_cpu(
    const CpuHpcWorkspace &ws,
    double dt_kick,
    std::vector<double> &vx,
    std::vector<double> &vy,
    std::vector<double> &vz,
    std::vector<double> &v_split_plus)
{
    if (!ws.v22.has_schoenberg || !ws.v22.has_interface_damping || dt_kick <= 0.0) return;
    for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
        const auto &sf = ws.v22.split_faces[sp];
        if (sf.d_nn <= 0.0 || sf.mass_minus <= 0.0 || sf.mass_plus <= 0.0) continue;
        const double vm = (sf.axis == 0u) ? vx[sf.face_idx]
                        : ((sf.axis == 1u) ? vy[sf.face_idx] : vz[sf.face_idx]);
        const double vp = v_split_plus[sp];
        const double dv = vp - vm;
        const double inv_m_red = (1.0 / sf.mass_minus) + (1.0 / sf.mass_plus);
        const double delta_dv = -dv * std::expm1(-dt_kick * sf.area * sf.d_nn * inv_m_red);
        const double m_tot = sf.mass_minus + sf.mass_plus;
        const double vm_new = vm + (sf.mass_plus / m_tot) * delta_dv;
        const double vp_new = vp - (sf.mass_minus / m_tot) * delta_dv;
        if (sf.axis == 0u) vx[sf.face_idx] = vm_new;
        else if (sf.axis == 1u) vy[sf.face_idx] = vm_new;
        else vz[sf.face_idx] = vm_new;
        v_split_plus[sp] = vp_new;
    }
}

void add_drive_face_forces_scaled_cpu(
    const CpuHpcWorkspace &ws,
    double scale,
    std::vector<double> &fx,
    std::vector<double> &fy,
    std::vector<double> &fz)
{
    if (!ws.drives.has_any || ws.drives.face_entries.empty()) return;
    for (const auto &e : ws.drives.face_entries) {
        const double re_f = ws.drives.drive_factors[2u * e.drive_idx + 0u];
        const double im_f = ws.drives.drive_factors[2u * e.drive_idx + 1u];
        const double val = scale * (re_f * e.re_force_n + im_f * e.im_force_n);
        if (val == 0.0) continue;
        if (e.axis == 0u && ws.faces_x[e.face_idx].active && !ws.faces_x[e.face_idx].is_dirichlet) {
            fx[e.face_idx] += val;
        } else if (e.axis == 1u && ws.faces_y[e.face_idx].active && !ws.faces_y[e.face_idx].is_dirichlet) {
            fy[e.face_idx] += val;
        } else if (e.axis == 2u && !ws.plane_stress_2d && ws.faces_z[e.face_idx].active && !ws.faces_z[e.face_idx].is_dirichlet) {
            fz[e.face_idx] += val;
        }
    }
}

void commit_reconstructed_fields_cpu(
    CpuHpcWorkspace &ws,
    const std::vector<double> &ux,
    const std::vector<double> &uy,
    const std::vector<double> &uz,
    const std::vector<double> &vx,
    const std::vector<double> &vy,
    const std::vector<double> &vz,
    const V22CellCacheCpu &cache,
    const V22EvalSummaryCpu &ev)
{
    const uint64_t nc = ws.n_cells;
    ws.cell_eps_voigt.assign(6u * nc, 0.0);
    ws.cell_sigma_voigt.assign(6u * nc, 0.0);
    ws.cell_omega.assign(3u * nc, 0.0);
    ws.cell_eden_el.assign(nc, 0.0);
    ws.cell_eden_kin.assign(nc, 0.0);
    ws.v22.cell_gl_strain_voigt.assign(6u * nc, 0.0);
    ws.v22.cell_pk2_stress_voigt.assign(6u * nc, 0.0);
    ws.v22.cell_export_f_or_pk1_9.assign(9u * nc, 0.0);

    double max_disp = 0.0;
    double e_kin = 0.0;
    for (uint32_t iz = 0; iz < ws.nz; ++iz) {
        for (uint32_t iy = 0; iy < ws.ny; ++iy) {
            for (uint32_t ix = 0; ix < ws.nx; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix;
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) continue;
                const auto &mat = ws.materials[mid];
                double ux0 = 0.0, ux1 = 0.0, uy0 = 0.0, uy1 = 0.0, uz0 = 0.0, uz1 = 0.0;
                read_cell_normal_pair_cpu(ws, 0u, ix, iy, iz, ux, ws.v22.u_split_plus, ux0, ux1);
                read_cell_normal_pair_cpu(ws, 1u, ix, iy, iz, uy, ws.v22.u_split_plus, uy0, uy1);
                if (!ws.plane_stress_2d) read_cell_normal_pair_cpu(ws, 2u, ix, iy, iz, uz, ws.v22.u_split_plus, uz0, uz1);
                const double uc[3] = {0.5 * (ux0 + ux1), 0.5 * (uy0 + uy1), 0.5 * (uz0 + uz1)};
                max_disp = std::max(max_disp, std::sqrt(uc[0]*uc[0] + uc[1]*uc[1] + uc[2]*uc[2]));

                double vx0 = 0.0, vx1 = 0.0, vy0 = 0.0, vy1 = 0.0, vz0 = 0.0, vz1 = 0.0;
                read_cell_normal_pair_cpu(ws, 0u, ix, iy, iz, vx, ws.v22.v_split_plus, vx0, vx1);
                read_cell_normal_pair_cpu(ws, 1u, ix, iy, iz, vy, ws.v22.v_split_plus, vy0, vy1);
                if (!ws.plane_stress_2d) read_cell_normal_pair_cpu(ws, 2u, ix, iy, iz, vz, ws.v22.v_split_plus, vz0, vz1);
                ws.cell_eden_kin[c] = 0.25 * mat.rho * (vx0*vx0 + vx1*vx1 + vy0*vy0 + vy1*vy1 + vz0*vz0 + vz1*vz1);

                for (int k = 0; k < 6; ++k) {
                    ws.cell_eps_voigt[6u * c + k] = cache.e_voigt[6u * c + k];
                    ws.v22.cell_gl_strain_voigt[6u * c + k] = cache.e_voigt[6u * c + k];
                    ws.cell_sigma_voigt[6u * c + k] = cache.s_voigt[6u * c + k];
                    ws.v22.cell_pk2_stress_voigt[6u * c + k] = cache.s_voigt[6u * c + k];
                }
                const uint32_t mat_kin = (mid < ws.v22.mat_kinematics.size())
                    ? ws.v22.mat_kinematics[mid] : ws.v22.kinematics;
                const double *export_mat = (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE)
                    ? cache.f_mat.data() : cache.p_mat.data();
                for (int k = 0; k < 9; ++k)
                    ws.v22.cell_export_f_or_pk1_9[9u * c + k] = export_mat[9u * c + k];
                for (int k = 0; k < 3; ++k) ws.cell_omega[3u * c + k] = cache.cell_omega[3u * c + k];
                ws.cell_eden_el[c] = cache.psi_cell[c];
            }
        }
    }

    /* Partition interface energy density 50/50 across cells sharing each interface face */
    if (ws.v22.has_schoenberg && ev.e_if != 0.0 && !ws.v22.split_faces.empty()) {
        std::vector<double> per_face(ws.v22.split_faces.size(), 0.0);
        for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
            const auto &sf = ws.v22.split_faces[sp];
            const double u_m = (sf.axis == 0u) ? ux[sf.face_idx]
                             : ((sf.axis == 1u) ? uy[sf.face_idx] : uz[sf.face_idx]);
            const double wn = ws.v22.u_split_plus[sp] - u_m;
            per_face[sp] += 0.5 * sf.area * sf.k_nn * wn * wn;
        }
        for (size_t se_idx = 0; se_idx < ws.v22.slip_edges.size(); ++se_idx) {
            const auto &se = ws.v22.slip_edges[se_idx];
            const double w = ws.v22.edge_slip_w[se_idx];
            const double ee = 0.5 * se.area_e * se.k_slip * w * w;
            if (se.adj_split_count > 0u) {
                const double share = ee / static_cast<double>(se.adj_split_count);
                for (uint8_t k = 0; k < se.adj_split_count; ++k) per_face[se.adj_splits[k]] += share;
            }
        }
        const double inv_2vc = 0.5 / ws.vc;
        for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
            const auto &sf = ws.v22.split_faces[sp];
            const double de = per_face[sp] * inv_2vc;
            if (sf.c_minus >= 0) ws.cell_eden_el[static_cast<size_t>(sf.c_minus)] += de;
            if (sf.c_plus >= 0) ws.cell_eden_el[static_cast<size_t>(sf.c_plus)] += de;
        }
    }

    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        if (ws.faces_x[f].active) e_kin += 0.5 * ws.faces_x[f].mass * vx[f] * vx[f];
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        if (ws.faces_y[f].active) e_kin += 0.5 * ws.faces_y[f].mass * vy[f] * vy[f];
    }
    if (!ws.plane_stress_2d) {
        for (uint64_t f = 0; f < ws.n_fz; ++f) {
            if (ws.faces_z[f].active) e_kin += 0.5 * ws.faces_z[f].mass * vz[f] * vz[f];
        }
    }
    for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
        e_kin += 0.5 * ws.v22.split_faces[sp].mass_plus * ws.v22.v_split_plus[sp] * ws.v22.v_split_plus[sp];
    }

    ws.last_e_el = ev.e_el_bulk + ev.e_if;
    ws.last_e_kin_el = e_kin;
    ws.last_e_mel = ev.e_mel;
    ws.last_max_disp_m = max_disp;
    ws.last_max_strain = ev.max_gl_strain;
    ws.v22.last_interface_energy_j = ev.e_if;
    ws.v22.min_deformation_jacobian = ev.min_jacobian;
    ws.v22.max_green_lagrange_strain = ev.max_gl_strain;
}

} // namespace

/* ============================================================================
 * Public Track B2 (v2.2) CPU HPC API Implementations
 * ============================================================================ */

bool cpu_hpc_set_v22(
    CpuHpcWorkspace &ws,
    const fullmag_fdm_elastodynamics_v22_desc_v1 &desc,
    std::string &err_out)
{
    CpuV22State st{};
    st.kinematics = desc.kinematics;
    st.newton_max_iterations = (desc.newton_max_iterations > 0u) ? desc.newton_max_iterations : 25u;
    st.load_steps = (desc.load_steps > 0u) ? desc.load_steps : 1u;
    st.newton_rtol = (desc.newton_rtol > 0.0 && std::isfinite(desc.newton_rtol)) ? desc.newton_rtol : 1.0e-10;
    st.newton_atol = (desc.newton_atol >= 0.0 && std::isfinite(desc.newton_atol)) ? desc.newton_atol : 1.0e-12;

    const size_t n_mats = ws.materials.size(); /* 1-based; 0 = air */
    st.mat_kinematics.assign(n_mats, desc.kinematics);
    st.mat_constitutive.assign(n_mats, FULLMAG_FDM_CONSTITUTIVE_SVK);
    bool has_gl = (desc.kinematics == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE);
    for (uint32_t m = 0u; m < desc.material_count; ++m) {
        const size_t mid = static_cast<size_t>(m) + 1u;
        if (mid < n_mats) {
            if (desc.mat_kinematics != nullptr) {
                st.mat_kinematics[mid] = desc.mat_kinematics[m];
                if (desc.mat_kinematics[m] == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) has_gl = true;
            }
            if (desc.mat_constitutive_model != nullptr) {
                st.mat_constitutive[mid] = desc.mat_constitutive_model[m];
            }
        }
    }

    st.has_green_lagrange = has_gl;
    st.has_schoenberg = (desc.interface_count > 0u && desc.interfaces != nullptr);
    st.has_v22 = st.has_green_lagrange || st.has_schoenberg;

    for (int a = 0; a < 3; ++a) {
        const size_t nf = (a == 0) ? ws.n_fx : ((a == 1) ? ws.n_fy : ws.n_fz);
        st.face_to_split[a].assign(nf, UINT32_MAX);
        st.edge_to_slip[a].assign(ws.edges[a].size(), UINT32_MAX);
    }

    if (st.has_schoenberg) {
        st.interfaces.reserve(static_cast<size_t>(desc.interface_count));
        for (uint64_t i = 0; i < desc.interface_count; ++i) {
            const auto &in = desc.interfaces[i];
            CpuSchoenbergInterface iface{};
            iface.material_id_a = in.material_id_a;
            iface.material_id_b = in.material_id_b;
            iface.axis = in.axis;
            for (int k = 0; k < 3; ++k) {
                iface.normal_lab[k] = in.normal_lab[k];
                iface.tangent1_lab[k] = in.tangent1_lab[k];
                iface.tangent2_lab[k] = in.tangent2_lab[k];
                iface.k_principal[k] = in.k_principal_pa_per_m[k];
                iface.d_principal[k] = in.d_principal_pa_s_per_m[k];
            }
            upper6_to_mat3(in.k_lab_upper6_pa_per_m, iface.k_lab);
            upper6_to_mat3(in.d_lab_upper6_pa_s_per_m, iface.d_lab);
            const double k_scale = std::max({std::fabs(iface.k_lab[0][0]), std::fabs(iface.k_lab[1][1]), std::fabs(iface.k_lab[2][2]), 1.0});
            iface.has_offdiag_k = std::fabs(iface.k_lab[0][1]) > 1.0e-13 * k_scale
                               || std::fabs(iface.k_lab[0][2]) > 1.0e-13 * k_scale
                               || std::fabs(iface.k_lab[1][2]) > 1.0e-13 * k_scale;
            iface.has_damping = (in.d_principal_pa_s_per_m[0] > 0.0
                              || in.d_principal_pa_s_per_m[1] > 0.0
                              || in.d_principal_pa_s_per_m[2] > 0.0
                              || iface.d_lab[0][0] > 0.0
                              || iface.d_lab[1][1] > 0.0
                              || iface.d_lab[2][2] > 0.0);
            if (iface.has_offdiag_k) st.has_offdiag_interface = true;
            if (iface.has_damping) st.has_interface_damping = true;
            st.interfaces.push_back(iface);
        }

        const double cell_m[3] = {ws.dx, ws.dy, ws.dz};
        std::vector<CpuFaceInfo> *face_vecs[3] = {&ws.faces_x, &ws.faces_y, &ws.faces_z};
        size_t total_matched = 0u;
        for (uint8_t axis = 0u; axis < 3u; ++axis) {
            if (ws.plane_stress_2d && axis == 2u) continue;
            auto &fvec = *face_vecs[axis];
            const double area = ws.vc / cell_m[axis];
            for (uint32_t fi = 0u; fi < static_cast<uint32_t>(fvec.size()); ++fi) {
                auto &f = fvec[fi];
                if (!f.active || f.is_dirichlet || f.c_minus < 0 || f.c_plus < 0) continue;
                const uint16_t m0 = ws.material_id_mask[static_cast<size_t>(f.c_minus)];
                const uint16_t m1 = ws.material_id_mask[static_cast<size_t>(f.c_plus)];
                if (m0 == 0u || m1 == 0u || m0 == m1) continue;
                uint32_t matched_if = UINT32_MAX;
                for (uint32_t ii = 0u; ii < static_cast<uint32_t>(st.interfaces.size()); ++ii) {
                    const auto &ifd = st.interfaces[ii];
                    if (ifd.axis != UINT32_MAX && ifd.axis != axis) continue;
                    if ((m0 == ifd.material_id_a && m1 == ifd.material_id_b) ||
                        (m0 == ifd.material_id_b && m1 == ifd.material_id_a)) {
                        matched_if = ii;
                        break;
                    }
                }
                if (matched_if == UINT32_MAX) continue;
                const auto &ifd = st.interfaces[matched_if];
                const auto &mat_m = ws.materials[m0];
                const auto &mat_p = ws.materials[m1];
                const uint32_t sp = static_cast<uint32_t>(st.split_faces.size());
                st.face_to_split[axis][fi] = sp;

                const double half_cv = 0.5 * ws.vc;
                const double half_force = 0.5 * f.static_force_n;
                const double mass_m = half_cv * mat_m.rho;
                const double mass_p = half_cv * mat_p.rho;
                const double ray_m = mat_m.alpha_m;
                const double ray_p = mat_p.alpha_m;
                const double th_m = mat_m.thermal_bath ? ray_m : 0.0;
                const double th_p = mat_p.thermal_bath ? ray_p : 0.0;
                const double abl_p = f.abl_damping;

                /* Convert existing face slot into minus-side half-face */
                f.mass = mass_m;
                f.control_volume = half_cv;
                f.rayleigh_damping = ray_m;
                f.thermal_mass_damping = th_m;
                f.static_force_n = half_force;

                CpuSchoenbergFaceSplit sf{};
                sf.axis = axis;
                sf.face_idx = fi;
                sf.c_minus = f.c_minus;
                sf.c_plus = f.c_plus;
                sf.iface_idx = matched_if;
                sf.area = area;
                sf.h_axis = cell_m[axis];
                sf.mass_minus = mass_m;
                sf.mass_plus = mass_p;
                sf.cv_half = half_cv;
                sf.rayleigh_minus = ray_m;
                sf.rayleigh_plus = ray_p;
                sf.thermal_minus = th_m;
                sf.thermal_plus = th_p;
                sf.abl_plus = abl_p;
                sf.static_force_half = half_force;
                sf.k_nn = ifd.k_lab[axis][axis];
                sf.d_nn = ifd.d_lab[axis][axis];
                sf.tan_axes[0] = (axis == 0u) ? 1u : 0u;
                sf.tan_axes[1] = (axis == 2u) ? 1u : 2u;
                st.split_faces.push_back(sf);
                ++total_matched;
            }
        }
        if (total_matched == 0u) {
            err_out = "schoenberg_interface_no_contact_faces: no active interior cell faces matched Schoenberg interface";
            return false;
        }

        /* Detect shear edges on Schoenberg interface planes */
        for (uint8_t fam_i = 0u; fam_i < 3u; ++fam_i) {
            const uint8_t p = (fam_i == kEdgeYz) ? 1u : 0u;
            const uint8_t q = (fam_i == kEdgeXy) ? 1u : 2u;
            const size_t ne = ws.edges[fam_i].size();
            for (uint32_t ei = 0u; ei < static_cast<uint32_t>(ne); ++ei) {
                const auto &e = ws.edges[fam_i][ei];
                if (e.kind == kEdgeAir || e.n_mech < 2u) continue;
                const uint32_t sq_m = (e.f_q_m >= 0) ? st.face_to_split[q][static_cast<size_t>(e.f_q_m)] : UINT32_MAX;
                const uint32_t sq_p = (e.f_q_p >= 0) ? st.face_to_split[q][static_cast<size_t>(e.f_q_p)] : UINT32_MAX;
                const uint32_t sp_m = (e.f_p_m >= 0) ? st.face_to_split[p][static_cast<size_t>(e.f_p_m)] : UINT32_MAX;
                const uint32_t sp_p = (e.f_p_p >= 0) ? st.face_to_split[p][static_cast<size_t>(e.f_p_p)] : UINT32_MAX;
                const int q_hits = (sq_m != UINT32_MAX ? 1 : 0) + (sq_p != UINT32_MAX ? 1 : 0);
                const int p_hits = (sp_m != UINT32_MAX ? 1 : 0) + (sp_p != UINT32_MAX ? 1 : 0);
                if (q_hits == 0 && p_hits == 0) continue;

                const bool normal_is_q = (q_hits >= p_hits);
                const uint8_t normal_ax = normal_is_q ? q : p;
                const uint8_t slip_ax = normal_is_q ? p : q;
                const uint32_t ns_m = normal_is_q ? sq_m : sp_m;
                const uint32_t ns_p = normal_is_q ? sq_p : sp_p;
                const uint32_t ref_sp = (ns_m != UINT32_MAX) ? ns_m : ns_p;
                const uint32_t if_idx = st.split_faces[ref_sp].iface_idx;
                const auto &ifd = st.interfaces[if_idx];
                const double h_ax = cell_m[normal_ax];

                CpuSchoenbergEdgeSlip se{};
                se.family = fam_i;
                se.edge_idx = ei;
                se.iface_idx = if_idx;
                se.normal_axis = normal_ax;
                se.slip_axis = slip_ax;
                se.normal_is_q = normal_is_q;
                se.area_e = e.volume / h_ax;
                se.h_axis = h_ax;
                se.c_harm = e.c_eff;
                se.eta_harm = e.eta_eff;
                se.k_slip = ifd.k_lab[slip_ax][slip_ax];
                se.d_slip = ifd.d_lab[slip_ax][slip_ax];
                se.c_eff_series = (se.c_harm > 0.0 && se.k_slip > 0.0)
                                ? ((se.c_harm * h_ax * se.k_slip) / (se.c_harm + h_ax * se.k_slip))
                                : 0.0;
                se.norm_split_m = ns_m;
                se.norm_split_p = ns_p;
                if (ns_m != UINT32_MAX) se.adj_splits[se.adj_split_count++] = ns_m;
                if (ns_p != UINT32_MAX) se.adj_splits[se.adj_split_count++] = ns_p;

                const uint32_t se_idx = static_cast<uint32_t>(st.slip_edges.size());
                st.edge_to_slip[fam_i][ei] = se_idx;
                st.slip_edges.push_back(se);

                for (uint8_t k = 0u; k < se.adj_split_count; ++k) {
                    auto &sf = st.split_faces[se.adj_splits[k]];
                    const int slot = (sf.tan_axes[0] == slip_ax) ? 0 : 1;
                    if (sf.tan_slip_counts[slot] < 2u) {
                        sf.tan_slip_edges[slot][sf.tan_slip_counts[slot]++] = se_idx;
                    }
                }
            }
        }

        /* Refine explicit Verlet CFL dt for split Schoenberg normal springs */
        double dt_min = ws.dt_mech_s;
        for (const auto &sf : st.split_faces) {
            if (sf.mass_minus <= 0.0 || sf.mass_plus <= 0.0 || sf.k_nn <= 0.0) continue;
            const double inv_m_red = (1.0 / sf.mass_minus) + (1.0 / sf.mass_plus);
            const double cm = ws.materials[ws.material_id_mask[static_cast<size_t>(sf.c_minus)]].c_voigt[sf.axis][sf.axis];
            const double cp = ws.materials[ws.material_id_mask[static_cast<size_t>(sf.c_plus)]].c_voigt[sf.axis][sf.axis];
            const double k_bulk = sf.area * std::max(cm, cp) / sf.h_axis;
            const double om = std::sqrt(std::max(sf.area * sf.k_nn * inv_m_red + 2.0 * k_bulk / std::min(sf.mass_minus, sf.mass_plus), 1.0e-30));
            const double dt_if = std::clamp(ws.cfl_safety, 0.05, 0.99) * (2.0 / om);
            dt_min = std::min(dt_min, dt_if);
        }
        ws.dt_mech_s = dt_min;
    }

    st.u_split_plus.assign(st.split_faces.size(), 0.0);
    st.v_split_plus.assign(st.split_faces.size(), 0.0);
    st.f_split_plus.assign(st.split_faces.size(), 0.0);
    st.hht_a_split_plus.assign(st.split_faces.size(), 0.0);
    st.hht_ax.assign(ws.n_fx, 0.0);
    st.hht_ay.assign(ws.n_fy, 0.0);
    st.hht_az.assign(ws.n_fz, 0.0);
    st.hht_initialized = false;
    st.edge_slip_w.assign(st.slip_edges.size(), 0.0);
    st.edge_slip_w_dot.assign(st.slip_edges.size(), 0.0);
    st.gl_ghost_g.assign(ws.n_ghost, 0.0);
    st.gl_ghost_g_dot.assign(ws.n_ghost, 0.0);
    st.cell_gl_strain_voigt.assign(6u * ws.n_cells, 0.0);
    st.cell_pk2_stress_voigt.assign(6u * ws.n_cells, 0.0);
    st.cell_export_f_or_pk1_9.assign(9u * ws.n_cells, 0.0);
    st.min_deformation_jacobian = 1.0;

    ws.v22 = std::move(st);
    ws.forces_valid = false;
    return true;
}

bool cpu_hpc_get_v22_telemetry(
    const CpuHpcWorkspace &ws,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 &out)
{
    out.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
    out.struct_size = static_cast<uint32_t>(sizeof(fullmag_fdm_elastodynamics_v22_telemetry_v1));
    out.green_lagrange_active = ws.v22.has_green_lagrange ? 1u : 0u;
    out.schoenberg_interface_count = static_cast<uint32_t>(ws.v22.interfaces.size());
    out.last_newton_iterations = ws.v22.last_newton_iterations;
    out.total_newton_iterations = ws.v22.total_newton_iterations;
    out.last_newton_rel_residual = ws.v22.last_newton_rel_residual;
    out.interface_energy_j = ws.v22.last_interface_energy_j;
    out.min_deformation_jacobian = ws.v22.min_deformation_jacobian;
    out.max_green_lagrange_strain = ws.v22.max_green_lagrange_strain;
    return true;
}

bool cpu_hpc_v22_solve_quasistatic(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    double &out_rel_residual,
    std::string &err_out)
{
    cpu_hpc_eval_drives_at_time(ws, time_s);
    std::vector<double> ux, uy, uz;
    pack_face_field_cpu(ws, ws.u, ux, uy, uz);

    const bool is_nl = ws.v22.has_green_lagrange;
    const uint32_t load_steps = is_nl ? std::max(1u, ws.v22.load_steps) : 1u;
    const uint32_t max_newton = is_nl ? std::max(1u, ws.v22.newton_max_iterations) : 2u;
    const double newton_rtol = is_nl ? ws.v22.newton_rtol : std::min(ws.elastic_rtol, 1.0e-12);
    const double area_min = ws.plane_stress_2d
        ? (ws.dx * ws.dy)
        : std::min({ws.dx * ws.dy, ws.dy * ws.dz, ws.dz * ws.dx});
    const double newton_atol = (is_nl ? ws.v22.newton_atol : 1.0e-15) * std::min(1.0, area_min);

    V22PackedCpu diag;
    compute_v22_tangent_diag_cpu(ws, diag);
    V22CellCacheCpu cache;
    V22PackedCpu res, delta;
    res.init_zeros(ws);
    delta.init_zeros(ws);
    V22EvalSummaryCpu eval{};

    const size_t n_tot = ws.n_fx + ws.n_fy + ws.n_fz + ws.v22.split_faces.size() + ws.n_ghost + ws.v22.slip_edges.size();
    const size_t pcg_max_iters = n_tot * 6u + 512u;

    std::string init_err;
    const bool init_ok = evaluate_v22_forces_and_residuals_cpu(
        ws, ux, uy, uz, ws.v22.u_split_plus, ws.v22.edge_slip_w, ws.v22.gl_ghost_g,
        nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
        m_mech, 0.0, false, false, cache, res, eval, init_err);
    if (!init_ok || load_steps > 1u || !is_nl) {
        std::fill(ux.begin(), ux.end(), 0.0);
        std::fill(uy.begin(), uy.end(), 0.0);
        std::fill(uz.begin(), uz.end(), 0.0);
        std::fill(ws.v22.u_split_plus.begin(), ws.v22.u_split_plus.end(), 0.0);
        std::fill(ws.v22.edge_slip_w.begin(), ws.v22.edge_slip_w.end(), 0.0);
        std::fill(ws.v22.gl_ghost_g.begin(), ws.v22.gl_ghost_g.end(), 0.0);
    }

    auto apply_dirichlet = [&](std::vector<double> &ax, std::vector<double> &ay, std::vector<double> &az, double scale) {
        for (uint64_t f = 0; f < ws.n_fx; ++f) if (ws.faces_x[f].active && ws.faces_x[f].is_dirichlet) ax[f] = scale * ws.faces_x[f].dirichlet_value;
        for (uint64_t f = 0; f < ws.n_fy; ++f) if (ws.faces_y[f].active && ws.faces_y[f].is_dirichlet) ay[f] = scale * ws.faces_y[f].dirichlet_value;
        if (!ws.plane_stress_2d) {
            for (uint64_t f = 0; f < ws.n_fz; ++f) if (ws.faces_z[f].active && ws.faces_z[f].is_dirichlet) az[f] = scale * ws.faces_z[f].dirichlet_value;
        }
    };

    bool has_nonzero_dir = false;
    for (const auto &f : ws.faces_x) if (f.active && f.is_dirichlet && f.dirichlet_value != 0.0) { has_nonzero_dir = true; break; }
    if (!has_nonzero_dir) for (const auto &f : ws.faces_y) if (f.active && f.is_dirichlet && f.dirichlet_value != 0.0) { has_nonzero_dir = true; break; }
    if (!has_nonzero_dir) for (const auto &f : ws.faces_z) if (f.active && f.is_dirichlet && f.dirichlet_value != 0.0) { has_nonzero_dir = true; break; }
    if (!has_nonzero_dir) {
        for (int fam = 0; fam < 3 && !has_nonzero_dir; ++fam) {
            for (const auto &e : ws.edges[fam]) {
                if (e.u_dirichlet_p != 0.0 || e.u_dirichlet_q != 0.0) { has_nonzero_dir = true; break; }
            }
        }
    }

    double prev_lam = 0.0;
    uint32_t total_newton_call = 0u;
    uint32_t last_step_newton = 0u;
    double last_rel_res = 0.0;
    double last_abs_res = 0.0;

    for (uint32_t step_idx = 1u; step_idx <= load_steps; ++step_idx) {
        const double lam = static_cast<double>(step_idx) / static_cast<double>(load_steps);
        const double dlam = lam - prev_lam;

        if (has_nonzero_dir && dlam != 0.0) {
            if (!evaluate_v22_forces_and_residuals_cpu(
                    ws, ux, uy, uz, ws.v22.u_split_plus, ws.v22.edge_slip_w, ws.v22.gl_ghost_g,
                    nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
                    m_mech, prev_lam, false, false, cache, res, eval, err_out)) {
                return false;
            }
            V22PackedCpu du_dir; du_dir.init_zeros(ws);
            apply_dirichlet(du_dir.ux, du_dir.uy, du_dir.uz, dlam);
            V22PackedCpu rhs_lift; rhs_lift.init_zeros(ws);
            apply_v22_tangent_matvec_cpu(ws, cache, du_dir, dlam, rhs_lift);
            rhs_lift.scale(-1.0);
            const auto rbm = build_v22_rbm_modes_cpu(ws, cache);
            solve_v22_linear_pcg_cpu(
                ws,
                [&](const V22PackedCpu &p, V22PackedCpu &ap) { apply_v22_tangent_matvec_cpu(ws, cache, p, 0.0, ap); },
                diag, rbm, rhs_lift, 1.0e-12, pcg_max_iters, delta);
            apply_dirichlet(ux, uy, uz, lam);
            for (uint64_t f = 0; f < ws.n_fx; ++f) if (ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet) ux[f] += delta.ux[f];
            for (uint64_t f = 0; f < ws.n_fy; ++f) if (ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet) uy[f] += delta.uy[f];
            if (!ws.plane_stress_2d) {
                for (uint64_t f = 0; f < ws.n_fz; ++f) if (ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet) uz[f] += delta.uz[f];
            }
            for (size_t i = 0; i < ws.v22.u_split_plus.size(); ++i) ws.v22.u_split_plus[i] += delta.usp[i];
            for (size_t i = 0; i < ws.v22.gl_ghost_g.size(); ++i) ws.v22.gl_ghost_g[i] += delta.g[i];
            for (size_t i = 0; i < ws.v22.edge_slip_w.size(); ++i) ws.v22.edge_slip_w[i] += delta.w[i];
        } else {
            apply_dirichlet(ux, uy, uz, lam);
        }

        if (!evaluate_v22_forces_and_residuals_cpu(
                ws, ux, uy, uz, ws.v22.u_split_plus, ws.v22.edge_slip_w, ws.v22.gl_ghost_g,
                nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
                m_mech, lam, true, false, cache, res, eval, err_out)) {
            return false;
        }
        for (double &v : res.g) v = -v;
        for (double &v : res.w) v = -v;
        add_drive_face_forces_scaled_cpu(ws, lam, res.ux, res.uy, res.uz);

        auto rbm = build_v22_rbm_modes_cpu(ws, cache);
        project_rbm_cpu(rbm, res);
        const double init_norm = res.norm();

        auto compute_stress_scale = [&]() -> double {
            double s2 = 0.0;
            const double areas[3] = {ws.vc * ws.inv_dx, ws.vc * ws.inv_dy, ws.vc * ws.inv_dz};
            for (uint64_t c = 0; c < ws.n_cells; ++c) {
                if (ws.material_id_mask[c] == 0u) continue;
                for (int i = 0; i < 3; ++i)
                    for (int j = 0; j < 3; ++j) {
                        const double v = areas[j] * cache.p_mat[9u * c + 3u * i + j];
                        s2 += v * v;
                    }
            }
            return std::sqrt(s2);
        };
        const double rhs_scale = std::max({init_norm, compute_stress_scale(), 1.0e-300});
        bool converged = (init_norm <= newton_atol) ||
                         (init_norm / rhs_scale <= newton_rtol && (!is_nl || init_norm <= 1.0e-12 * rhs_scale));
        last_step_newton = 0u;
        last_abs_res = init_norm;
        last_rel_res = init_norm / rhs_scale;

        for (uint32_t nit = 0u; nit < max_newton && !converged; ++nit) {
            const auto rbm_iter = (is_nl && nit > 0u) ? build_v22_rbm_modes_cpu(ws, cache) : rbm;
            const double lin_rtol = std::clamp(newton_rtol * 1.0e-3, 1.0e-14, 1.0e-11);
            solve_v22_linear_pcg_cpu(
                ws,
                [&](const V22PackedCpu &p, V22PackedCpu &ap) { apply_v22_tangent_matvec_cpu(ws, cache, p, 0.0, ap); },
                diag, rbm_iter, res, lin_rtol, pcg_max_iters, delta);

            const auto orig_ux = ux, orig_uy = uy, orig_uz = uz;
            const auto orig_usp = ws.v22.u_split_plus, orig_g = ws.v22.gl_ghost_g, orig_w = ws.v22.edge_slip_w;
            const double prev_rn = res.norm();
            double alpha = 1.0;
            bool accepted = false;

            for (int ls = 0; ls < 16; ++ls) {
                for (uint64_t f = 0; f < ws.n_fx; ++f) ux[f] = (ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet) ? (orig_ux[f] + alpha * delta.ux[f]) : orig_ux[f];
                for (uint64_t f = 0; f < ws.n_fy; ++f) uy[f] = (ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet) ? (orig_uy[f] + alpha * delta.uy[f]) : orig_uy[f];
                for (uint64_t f = 0; f < ws.n_fz; ++f) uz[f] = (!ws.plane_stress_2d && ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet) ? (orig_uz[f] + alpha * delta.uz[f]) : orig_uz[f];
                for (size_t i = 0; i < orig_usp.size(); ++i) ws.v22.u_split_plus[i] = orig_usp[i] + alpha * delta.usp[i];
                for (size_t i = 0; i < orig_g.size(); ++i) ws.v22.gl_ghost_g[i] = orig_g[i] + alpha * delta.g[i];
                for (size_t i = 0; i < orig_w.size(); ++i) ws.v22.edge_slip_w[i] = orig_w[i] + alpha * delta.w[i];

                std::string ls_err;
                V22EvalSummaryCpu ev_try{};
                if (evaluate_v22_forces_and_residuals_cpu(
                        ws, ux, uy, uz, ws.v22.u_split_plus, ws.v22.edge_slip_w, ws.v22.gl_ghost_g,
                        nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
                        m_mech, lam, true, false, cache, res, ev_try, ls_err)) {
                    for (double &v : res.g) v = -v;
                    for (double &v : res.w) v = -v;
                    add_drive_face_forces_scaled_cpu(ws, lam, res.ux, res.uy, res.uz);
                    project_rbm_cpu(rbm_iter, res);
                    const double new_rn = res.norm();
                    if (std::isfinite(new_rn) && (new_rn <= prev_rn * (1.0 - 1.0e-4 * alpha)
                                               || new_rn <= newton_atol
                                               || new_rn / rhs_scale <= newton_rtol
                                               || alpha <= 1.0 / 1024.0)) {
                        eval = ev_try;
                        accepted = true;
                        break;
                    }
                }
                alpha *= 0.5;
            }
            if (!accepted) {
                ux = orig_ux; uy = orig_uy; uz = orig_uz;
                ws.v22.u_split_plus = orig_usp; ws.v22.gl_ghost_g = orig_g; ws.v22.edge_slip_w = orig_w;
                err_out = "green_lagrange_newton_line_search_failed: could not find valid step with J > 0";
                return false;
            }
            ++last_step_newton;
            ++total_newton_call;
            last_abs_res = res.norm();
            const double denom = std::max({rhs_scale, compute_stress_scale(), 1.0e-300});
            last_rel_res = last_abs_res / denom;
            if (last_abs_res <= newton_atol || last_rel_res <= newton_rtol) {
                converged = true;
                break;
            }
        }
        if (!converged) {
            std::ostringstream oss;
            oss << "green_lagrange_newton_nonconvergent: load step " << step_idx << "/" << load_steps
                << " failed in " << max_newton << " iters (rel_res=" << last_rel_res << ")";
            err_out = oss.str();
            return false;
        }
        prev_lam = lam;
    }

    unpack_face_field_cpu(ws, ux, uy, uz, ws.u);
    std::vector<double> zero_vx(ws.n_fx, 0.0), zero_vy(ws.n_fy, 0.0), zero_vz(ws.n_fz, 0.0);
    unpack_face_field_cpu(ws, zero_vx, zero_vy, zero_vz, ws.v);
    std::fill(ws.v22.v_split_plus.begin(), ws.v22.v_split_plus.end(), 0.0);
    std::fill(ws.v22.edge_slip_w_dot.begin(), ws.v22.edge_slip_w_dot.end(), 0.0);
    std::fill(ws.v22.gl_ghost_g_dot.begin(), ws.v22.gl_ghost_g_dot.end(), 0.0);

    commit_reconstructed_fields_cpu(ws, ux, uy, uz, zero_vx, zero_vy, zero_vz, cache, eval);
    ws.v22.last_newton_iterations = last_step_newton;
    ws.v22.total_newton_iterations += total_newton_call;
    ws.v22.last_newton_rel_residual = last_rel_res;
    ws.last_residual_norm = last_rel_res;
    ws.forces_valid = false;
    out_rel_residual = last_rel_res;
    return true;
}

bool cpu_hpc_v22_verlet_substep(
    CpuHpcWorkspace &ws,
    const double *m_start,
    const double *m_end,
    double t_start,
    double dt_sub)
{
    std::vector<double> ux, uy, uz, vx, vy, vz;
    pack_face_field_cpu(ws, ws.u, ux, uy, uz);
    pack_face_field_cpu(ws, ws.v, vx, vy, vz);
    V22CellCacheCpu cache;
    V22PackedCpu f_res;
    V22EvalSummaryCpu ev{};

    bool has_visc_slip = false;
    for (const auto &se : ws.v22.slip_edges) {
        if (has_viscous_memory(se)) { has_visc_slip = true; break; }
    }

    auto eval_dyn = [&](const double *m_ptr, double t_s, double dt_sl) -> bool {
        cpu_hpc_eval_drives_at_time(ws, t_s);
        if (has_visc_slip) {
            update_viscous_edge_slips_cpu(
                ws, ux, uy, uz, ws.v22.u_split_plus, vx, vy, vz, ws.v22.v_split_plus,
                ws.v22.gl_ghost_g, dt_sl, ws.v22.edge_slip_w, ws.v22.edge_slip_w_dot);
        }
        if (!solve_v22_auxiliary_closure_cpu(
                ws, ux, uy, uz, ws.v22.u_split_plus,
                ws.has_any_kv ? &vx : nullptr, ws.has_any_kv ? &vy : nullptr, ws.has_any_kv ? &vz : nullptr,
                ws.has_any_kv ? &ws.v22.v_split_plus : nullptr,
                ws.has_any_kv ? &ws.v22.edge_slip_w_dot : nullptr,
                ws.has_any_kv ? &ws.v22.gl_ghost_g_dot : nullptr,
                m_ptr, 1.0, true, !has_visc_slip,
                ws.v22.edge_slip_w, ws.v22.gl_ghost_g, cache, ev, ws.last_error)) {
            return false;
        }
        if (!evaluate_v22_forces_and_residuals_cpu(
                ws, ux, uy, uz, ws.v22.u_split_plus, ws.v22.edge_slip_w, ws.v22.gl_ghost_g,
                ws.has_any_kv ? &vx : nullptr, ws.has_any_kv ? &vy : nullptr, ws.has_any_kv ? &vz : nullptr,
                ws.has_any_kv ? &ws.v22.v_split_plus : nullptr,
                ws.has_any_kv ? &ws.v22.edge_slip_w_dot : nullptr,
                ws.has_any_kv ? &ws.v22.gl_ghost_g_dot : nullptr,
                m_ptr, 1.0, true, false, cache, f_res, ev, ws.last_error)) {
            return false;
        }
        add_drive_face_forces_scaled_cpu(ws, 1.0, f_res.ux, f_res.uy, f_res.uz);
        ws.fx = f_res.ux;
        ws.fy = f_res.uy;
        ws.fz = f_res.uz;
        ws.v22.f_split_plus = f_res.usp;
        return true;
    };

    // Strang split about the full Verlet update. Re-evaluate velocity-dependent forces.
    const double half_dt = 0.5 * dt_sub;
    apply_schoenberg_normal_dashpot_kick_cpu(ws, half_dt, vx, vy, vz, ws.v22.v_split_plus);
    if (!ws.forces_valid || (ws.has_any_kv && ws.v22.has_schoenberg)) {
        if (!eval_dyn(m_start, t_start, 0.0)) return false;
        ws.forces_valid = true;
    }

    auto kick_axis = [&](const std::vector<CpuFaceInfo> &faces, const std::vector<double> &f_arr, std::vector<double> &v_arr) {
        for (size_t i = 0; i < faces.size(); ++i) {
            const auto &fi = faces[i];
            if (!fi.active || fi.is_dirichlet || fi.mass <= 0.0) { v_arr[i] = 0.0; continue; }
            const double damp = fi.rayleigh_damping + fi.abl_damping + fi.impedance_normal / fi.mass;
            v_arr[i] = (v_arr[i] + half_dt * (f_arr[i] / fi.mass)) / (1.0 + half_dt * damp);
        }
    };

    /* Kick 1 */
    kick_axis(ws.faces_x, ws.fx, vx);
    kick_axis(ws.faces_y, ws.fy, vy);
    if (!ws.plane_stress_2d) kick_axis(ws.faces_z, ws.fz, vz);
    for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
        const auto &sf = ws.v22.split_faces[sp];
        if (sf.mass_plus <= 0.0) continue;
        const double damp = sf.rayleigh_plus + sf.abl_plus;
        ws.v22.v_split_plus[sp] = (ws.v22.v_split_plus[sp] + half_dt * (ws.v22.f_split_plus[sp] / sf.mass_plus)) / (1.0 + half_dt * damp);
    }

    /* Drift */
    for (uint64_t f = 0; f < ws.n_fx; ++f) if (ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet) ux[f] += dt_sub * vx[f];
    for (uint64_t f = 0; f < ws.n_fy; ++f) if (ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet) uy[f] += dt_sub * vy[f];
    if (!ws.plane_stress_2d) {
        for (uint64_t f = 0; f < ws.n_fz; ++f) if (ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet) uz[f] += dt_sub * vz[f];
    }
    for (size_t sp = 0; sp < ws.v22.u_split_plus.size(); ++sp) {
        ws.v22.u_split_plus[sp] += dt_sub * ws.v22.v_split_plus[sp];
    }

    /* Evaluate forces at t + dt_sub (checking J > 0 on every cell!) */
    if (!eval_dyn(m_end, t_start + dt_sub, dt_sub)) return false;

    /* Kick 2 */
    kick_axis(ws.faces_x, ws.fx, vx);
    kick_axis(ws.faces_y, ws.fy, vy);
    if (!ws.plane_stress_2d) kick_axis(ws.faces_z, ws.fz, vz);
    for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
        const auto &sf = ws.v22.split_faces[sp];
        if (sf.mass_plus <= 0.0) continue;
        const double damp = sf.rayleigh_plus + sf.abl_plus;
        ws.v22.v_split_plus[sp] = (ws.v22.v_split_plus[sp] + half_dt * (ws.v22.f_split_plus[sp] / sf.mass_plus)) / (1.0 + half_dt * damp);
    }
    apply_schoenberg_normal_dashpot_kick_cpu(ws, half_dt, vx, vy, vz, ws.v22.v_split_plus);

    unpack_face_field_cpu(ws, ux, uy, uz, ws.u);
    unpack_face_field_cpu(ws, vx, vy, vz, ws.v);
    commit_reconstructed_fields_cpu(ws, ux, uy, uz, vx, vy, vz, cache, ev);
    ws.forces_valid = true;
    ++ws.subcycle_step_id;
    return true;
}

bool cpu_hpc_v22_implicit_hht_substep(
    CpuHpcWorkspace &ws,
    const double *m_start,
    const double *m_end,
    double t_start,
    double dt_sub,
    double alpha_hht)
{
    const double alpha = std::clamp(alpha_hht, -1.0 / 3.0, 0.0);
    const double gamma = 0.5 - alpha;
    const double beta = 0.25 * (1.0 - alpha) * (1.0 - alpha);
    const double c0 = 1.0 / (beta * dt_sub * dt_sub);
    const double c1 = gamma / (beta * dt_sub);
    const double one_p_a = 1.0 + alpha;
    const double inv_dt_slip = (dt_sub > 0.0) ? (1.0 / dt_sub) : 0.0;

    std::vector<double> ux, uy, uz, vx_n, vy_n, vz_n;
    pack_face_field_cpu(ws, ws.u, ux, uy, uz);
    pack_face_field_cpu(ws, ws.v, vx_n, vy_n, vz_n);
    const std::vector<double> vsp_n = ws.v22.v_split_plus;
    const std::vector<double> w_n = ws.v22.edge_slip_w;
    const std::vector<double> w_dot_n = ws.v22.edge_slip_w_dot;
    const std::vector<double> g_dot_n = ws.v22.gl_ghost_g_dot;

    cpu_hpc_eval_drives_at_time(ws, t_start);
    V22CellCacheCpu cache0;
    V22PackedCpu f0;
    V22EvalSummaryCpu ev0{};
    if (!ws.v22.hht_initialized) {
        bool has_d_slip = false;
        for (const auto &se : ws.v22.slip_edges) if (has_viscous_memory(se)) { has_d_slip = true; break; }
        if (!solve_v22_auxiliary_closure_cpu(
                ws, ux, uy, uz, ws.v22.u_split_plus,
                &vx_n, &vy_n, &vz_n, &vsp_n, &w_dot_n, &g_dot_n,
                m_start, 1.0, true, !has_d_slip,
                ws.v22.edge_slip_w, ws.v22.gl_ghost_g, cache0, ev0, ws.last_error)) {
            return false;
        }
    }
    if (!evaluate_v22_forces_and_residuals_cpu(
            ws, ux, uy, uz, ws.v22.u_split_plus, ws.v22.edge_slip_w, ws.v22.gl_ghost_g,
            &vx_n, &vy_n, &vz_n, &vsp_n, &w_dot_n, &g_dot_n,
            m_start, 1.0, true, true, cache0, f0, ev0, ws.last_error)) {
        return false;
    }
    add_drive_face_forces_scaled_cpu(ws, 1.0, f0.ux, f0.uy, f0.uz);

    if (!ws.v22.hht_initialized) {
        ws.v22.hht_ax.assign(ws.n_fx, 0.0);
        ws.v22.hht_ay.assign(ws.n_fy, 0.0);
        ws.v22.hht_az.assign(ws.n_fz, 0.0);
        ws.v22.hht_a_split_plus.assign(ws.v22.split_faces.size(), 0.0);
        for (uint64_t f = 0; f < ws.n_fx; ++f) {
            const auto &fi = ws.faces_x[f];
            if (fi.active && !fi.is_dirichlet && fi.mass > 0.0) {
                const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                ws.v22.hht_ax[f] = (f0.ux[f] - d * vx_n[f]) / fi.mass;
            }
        }
        for (uint64_t f = 0; f < ws.n_fy; ++f) {
            const auto &fi = ws.faces_y[f];
            if (fi.active && !fi.is_dirichlet && fi.mass > 0.0) {
                const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                ws.v22.hht_ay[f] = (f0.uy[f] - d * vy_n[f]) / fi.mass;
            }
        }
        if (!ws.plane_stress_2d) {
            for (uint64_t f = 0; f < ws.n_fz; ++f) {
                const auto &fi = ws.faces_z[f];
                if (fi.active && !fi.is_dirichlet && fi.mass > 0.0) {
                    const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                    ws.v22.hht_az[f] = (f0.uz[f] - d * vz_n[f]) / fi.mass;
                }
            }
        }
        for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
            const auto &sf = ws.v22.split_faces[sp];
            if (sf.mass_plus > 0.0) {
                const double d = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
                ws.v22.hht_a_split_plus[sp] = (f0.usp[sp] - d * vsp_n[sp]) / sf.mass_plus;
            }
        }
        ws.v22.hht_initialized = true;
    }

    std::vector<double> ux_p(ws.n_fx, 0.0), uy_p(ws.n_fy, 0.0), uz_p(ws.n_fz, 0.0);
    std::vector<double> vx_p(ws.n_fx, 0.0), vy_p(ws.n_fy, 0.0), vz_p(ws.n_fz, 0.0);
    std::vector<double> usp_p(ws.v22.split_faces.size(), 0.0), vsp_p(ws.v22.split_faces.size(), 0.0);
    std::vector<double> vx(ws.n_fx, 0.0), vy(ws.n_fy, 0.0), vz(ws.n_fz, 0.0);

    const double dt2_c = dt_sub * dt_sub * (0.5 - beta);
    const double dt_g = dt_sub * (1.0 - gamma);
    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        if (ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet) {
            ux_p[f] = ux[f] + dt_sub * vx_n[f] + dt2_c * ws.v22.hht_ax[f];
            vx_p[f] = vx_n[f] + dt_g * ws.v22.hht_ax[f];
            ux[f] = ux_p[f]; vx[f] = vx_p[f];
        }
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        if (ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet) {
            uy_p[f] = uy[f] + dt_sub * vy_n[f] + dt2_c * ws.v22.hht_ay[f];
            vy_p[f] = vy_n[f] + dt_g * ws.v22.hht_ay[f];
            uy[f] = uy_p[f]; vy[f] = vy_p[f];
        }
    }
    if (!ws.plane_stress_2d) {
        for (uint64_t f = 0; f < ws.n_fz; ++f) {
            if (ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet) {
                uz_p[f] = uz[f] + dt_sub * vz_n[f] + dt2_c * ws.v22.hht_az[f];
                vz_p[f] = vz_n[f] + dt_g * ws.v22.hht_az[f];
                uz[f] = uz_p[f]; vz[f] = vz_p[f];
            }
        }
    }
    for (size_t sp = 0; sp < usp_p.size(); ++sp) {
        usp_p[sp] = ws.v22.u_split_plus[sp] + dt_sub * vsp_n[sp] + dt2_c * ws.v22.hht_a_split_plus[sp];
        vsp_p[sp] = vsp_n[sp] + dt_g * ws.v22.hht_a_split_plus[sp];
        ws.v22.u_split_plus[sp] = usp_p[sp];
        ws.v22.v_split_plus[sp] = vsp_p[sp];
    }

    cpu_hpc_eval_drives_at_time(ws, t_start + dt_sub);
    V22PackedCpu diag;
    compute_v22_tangent_diag_cpu(ws, diag);
    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        const auto &fi = ws.faces_x[f];
        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        diag.ux[f] = c0 * fi.mass + one_p_a * (c1 * d + diag.ux[f]);
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        const auto &fi = ws.faces_y[f];
        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        diag.uy[f] = c0 * fi.mass + one_p_a * (c1 * d + diag.uy[f]);
    }
    for (uint64_t f = 0; f < ws.n_fz; ++f) {
        const auto &fi = ws.faces_z[f];
        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        diag.uz[f] = c0 * fi.mass + one_p_a * (c1 * d + diag.uz[f]);
    }
    for (size_t sp = 0; sp < usp_p.size(); ++sp) {
        const auto &sf = ws.v22.split_faces[sp];
        const double d = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus) + sf.area * sf.d_nn;
        diag.usp[sp] = c0 * sf.mass_plus + one_p_a * (c1 * d + diag.usp[sp]);
    }
    for (double &v : diag.g) v *= one_p_a;
    for (size_t se = 0; se < ws.v22.slip_edges.size(); ++se) {
        diag.w[se] = one_p_a * (diag.w[se] + inv_dt_slip * ws.v22.slip_edges[se].area_e * ws.v22.slip_edges[se].d_slip);
    }

    V22CellCacheCpu cache1;
    V22PackedCpu res, delta;
    res.init_zeros(ws);
    delta.init_zeros(ws);
    V22EvalSummaryCpu last_ev{};
    const uint32_t max_newton = ws.v22.has_green_lagrange ? std::max(1u, ws.v22.newton_max_iterations) : 2u;
    const double rtol = ws.v22.has_green_lagrange ? ws.v22.newton_rtol : 1.0e-11;
    const double area_min = ws.plane_stress_2d
        ? (ws.dx * ws.dy)
        : std::min({ws.dx * ws.dy, ws.dy * ws.dz, ws.dz * ws.dx});
    const double atol_eff = ws.v22.newton_atol * std::min(1.0, area_min);
    const size_t pcg_max = (ws.n_fx + ws.n_fy + ws.n_fz + usp_p.size() + ws.n_ghost + ws.v22.slip_edges.size()) * 4u + 256u;
    const std::vector<V22PackedCpu> empty_rbm;
    double init_norm = 1.0;

    for (uint32_t nit = 0u; nit < max_newton; ++nit) {
        for (uint64_t f = 0; f < ws.n_fx; ++f) if (ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet) vx[f] = vx_p[f] + c1 * (ux[f] - ux_p[f]);
        for (uint64_t f = 0; f < ws.n_fy; ++f) if (ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet) vy[f] = vy_p[f] + c1 * (uy[f] - uy_p[f]);
        if (!ws.plane_stress_2d) {
            for (uint64_t f = 0; f < ws.n_fz; ++f) if (ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet) vz[f] = vz_p[f] + c1 * (uz[f] - uz_p[f]);
        }
        for (size_t sp = 0; sp < usp_p.size(); ++sp) ws.v22.v_split_plus[sp] = vsp_p[sp] + c1 * (ws.v22.u_split_plus[sp] - usp_p[sp]);
        for (size_t se = 0; se < w_n.size(); ++se) ws.v22.edge_slip_w_dot[se] = (ws.v22.edge_slip_w[se] - w_n[se]) * inv_dt_slip;

        V22PackedCpu f1;
        if (!evaluate_v22_forces_and_residuals_cpu(
                ws, ux, uy, uz, ws.v22.u_split_plus, ws.v22.edge_slip_w, ws.v22.gl_ghost_g,
                &vx, &vy, &vz, &ws.v22.v_split_plus, &ws.v22.edge_slip_w_dot, &ws.v22.gl_ghost_g_dot,
                m_end, 1.0, true, true, cache1, f1, last_ev, ws.last_error)) {
            return false;
        }
        add_drive_face_forces_scaled_cpu(ws, 1.0, f1.ux, f1.uy, f1.uz);

        for (uint64_t f = 0; f < ws.n_fx; ++f) {
            const auto &fi = ws.faces_x[f];
            if (fi.active && !fi.is_dirichlet) {
                const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                res.ux[f] = -(fi.mass * c0 * (ux[f] - ux_p[f]) + one_p_a * (d * vx[f] - f1.ux[f]) - alpha * (d * vx_n[f] - f0.ux[f]));
            } else res.ux[f] = 0.0;
        }
        for (uint64_t f = 0; f < ws.n_fy; ++f) {
            const auto &fi = ws.faces_y[f];
            if (fi.active && !fi.is_dirichlet) {
                const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                res.uy[f] = -(fi.mass * c0 * (uy[f] - uy_p[f]) + one_p_a * (d * vy[f] - f1.uy[f]) - alpha * (d * vy_n[f] - f0.uy[f]));
            } else res.uy[f] = 0.0;
        }
        if (!ws.plane_stress_2d) {
            for (uint64_t f = 0; f < ws.n_fz; ++f) {
                const auto &fi = ws.faces_z[f];
                if (fi.active && !fi.is_dirichlet) {
                    const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                    res.uz[f] = -(fi.mass * c0 * (uz[f] - uz_p[f]) + one_p_a * (d * vz[f] - f1.uz[f]) - alpha * (d * vz_n[f] - f0.uz[f]));
                } else res.uz[f] = 0.0;
            }
        }
        for (size_t sp = 0; sp < usp_p.size(); ++sp) {
            const auto &sf = ws.v22.split_faces[sp];
            const double d = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
            res.usp[sp] = -(sf.mass_plus * c0 * (ws.v22.u_split_plus[sp] - usp_p[sp])
                          + one_p_a * (d * ws.v22.v_split_plus[sp] - f1.usp[sp])
                          - alpha * (d * vsp_n[sp] - f0.usp[sp]));
        }
        for (size_t i = 0; i < res.g.size(); ++i) res.g[i] = -one_p_a * f1.g[i];
        for (size_t i = 0; i < res.w.size(); ++i) res.w[i] = -one_p_a * f1.w[i];

        const double rn = res.norm();
        if (nit == 0u) init_norm = std::max(rn, 1.0e-300);
        if (rn <= atol_eff || rn / init_norm <= rtol) break;

        solve_v22_linear_pcg_cpu(
            ws,
            [&](const V22PackedCpu &p, V22PackedCpu &ap) {
                apply_v22_tangent_matvec_cpu(ws, cache1, p, 0.0, ap);
                ap.scale(one_p_a);
                for (uint64_t f = 0; f < ws.n_fx; ++f) {
                    const auto &fi = ws.faces_x[f];
                    if (fi.active && !fi.is_dirichlet) {
                        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                        ap.ux[f] += (c0 * fi.mass + one_p_a * c1 * d) * p.ux[f];
                    }
                }
                for (uint64_t f = 0; f < ws.n_fy; ++f) {
                    const auto &fi = ws.faces_y[f];
                    if (fi.active && !fi.is_dirichlet) {
                        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                        ap.uy[f] += (c0 * fi.mass + one_p_a * c1 * d) * p.uy[f];
                    }
                }
                if (!ws.plane_stress_2d) {
                    for (uint64_t f = 0; f < ws.n_fz; ++f) {
                        const auto &fi = ws.faces_z[f];
                        if (fi.active && !fi.is_dirichlet) {
                            const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
                            ap.uz[f] += (c0 * fi.mass + one_p_a * c1 * d) * p.uz[f];
                        }
                    }
                }
                for (size_t sp = 0; sp < usp_p.size(); ++sp) {
                    const auto &sf = ws.v22.split_faces[sp];
                    const double d = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
                    ap.usp[sp] += (c0 * sf.mass_plus + one_p_a * c1 * d) * p.usp[sp];
                    if (sf.d_nn > 0.0) {
                        const double dm = (sf.axis == 0u) ? p.ux[sf.face_idx]
                                        : ((sf.axis == 1u) ? p.uy[sf.face_idx] : p.uz[sf.face_idx]);
                        const double fd = one_p_a * c1 * sf.area * sf.d_nn * (p.usp[sp] - dm);
                        if (sf.axis == 0u) ap.ux[sf.face_idx] -= fd;
                        else if (sf.axis == 1u) ap.uy[sf.face_idx] -= fd;
                        else ap.uz[sf.face_idx] -= fd;
                        ap.usp[sp] += fd;
                    }
                }
                for (size_t se = 0; se < ws.v22.slip_edges.size(); ++se) {
                    if (ws.v22.slip_edges[se].d_slip > 0.0) {
                        ap.w[se] += one_p_a * inv_dt_slip * ws.v22.slip_edges[se].area_e * ws.v22.slip_edges[se].d_slip * p.w[se];
                    }
                }
            },
            diag, empty_rbm, res, 1.0e-12, pcg_max, delta);

        for (uint64_t f = 0; f < ws.n_fx; ++f) if (ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet) ux[f] += delta.ux[f];
        for (uint64_t f = 0; f < ws.n_fy; ++f) if (ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet) uy[f] += delta.uy[f];
        if (!ws.plane_stress_2d) {
            for (uint64_t f = 0; f < ws.n_fz; ++f) if (ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet) uz[f] += delta.uz[f];
        }
        for (size_t sp = 0; sp < usp_p.size(); ++sp) ws.v22.u_split_plus[sp] += delta.usp[sp];
        for (size_t i = 0; i < delta.g.size(); ++i) ws.v22.gl_ghost_g[i] += delta.g[i];
        for (size_t i = 0; i < delta.w.size(); ++i) ws.v22.edge_slip_w[i] += delta.w[i];
    }

    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        if (ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet) {
            ws.v22.hht_ax[f] = c0 * (ux[f] - ux_p[f]);
            vx[f] = vx_p[f] + gamma * dt_sub * ws.v22.hht_ax[f];
        }
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        if (ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet) {
            ws.v22.hht_ay[f] = c0 * (uy[f] - uy_p[f]);
            vy[f] = vy_p[f] + gamma * dt_sub * ws.v22.hht_ay[f];
        }
    }
    if (!ws.plane_stress_2d) {
        for (uint64_t f = 0; f < ws.n_fz; ++f) {
            if (ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet) {
                ws.v22.hht_az[f] = c0 * (uz[f] - uz_p[f]);
                vz[f] = vz_p[f] + gamma * dt_sub * ws.v22.hht_az[f];
            }
        }
    }
    for (size_t sp = 0; sp < usp_p.size(); ++sp) {
        ws.v22.hht_a_split_plus[sp] = c0 * (ws.v22.u_split_plus[sp] - usp_p[sp]);
        ws.v22.v_split_plus[sp] = vsp_p[sp] + gamma * dt_sub * ws.v22.hht_a_split_plus[sp];
    }
    for (size_t se = 0; se < w_n.size(); ++se) {
        ws.v22.edge_slip_w_dot[se] = (ws.v22.edge_slip_w[se] - w_n[se]) * inv_dt_slip;
    }

    unpack_face_field_cpu(ws, ux, uy, uz, ws.u);
    unpack_face_field_cpu(ws, vx, vy, vz, ws.v);
    commit_reconstructed_fields_cpu(ws, ux, uy, uz, vx, vy, vz, cache1, last_ev);
    ws.forces_valid = false;
    ++ws.subcycle_step_id;
    return true;
}

bool cpu_hpc_v22_eval_h_mel_and_energies(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    double *out_h_mel_soa)
{
    cpu_hpc_eval_drives_at_time(ws, time_s);
    std::vector<double> ux, uy, uz, vx, vy, vz;
    pack_face_field_cpu(ws, ws.u, ux, uy, uz);
    pack_face_field_cpu(ws, ws.v, vx, vy, vz);

    bool has_d_slip = false;
    for (const auto &se : ws.v22.slip_edges) if (has_viscous_memory(se)) { has_d_slip = true; break; }

    V22CellCacheCpu cache;
    V22EvalSummaryCpu ev{};
    if (!solve_v22_auxiliary_closure_cpu(
            ws, ux, uy, uz, ws.v22.u_split_plus,
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
            m_mech, 1.0, true, !has_d_slip,
            ws.v22.edge_slip_w, ws.v22.gl_ghost_g, cache, ev, ws.last_error)) {
        return false;
    }

    const uint64_t nc = ws.n_cells;
    ws.cell_eden_mel.assign(nc, 0.0);
    if (ws.cell_h_mel_mech.size() != 3u * ws.magnetic_sample_count) {
        ws.cell_h_mel_mech.assign(3u * ws.magnetic_sample_count, 0.0);
    } else {
        std::fill(ws.cell_h_mel_mech.begin(), ws.cell_h_mel_mech.end(), 0.0);
    }
    if (!ws.magnetic_offsets.empty()) {
        ws.magnetic_sample_density.assign(ws.magnetic_sample_count, 0.0);
    }

    double e_mel_tot = 0.0;
    if (m_mech != nullptr) {
        const auto q = ws.magnetic_quadrature();
        double *dens_ptr = ws.magnetic_sample_density.empty() ? nullptr : ws.magnetic_sample_density.data();
        for (uint64_t c = 0; c < nc; ++c) {
            const uint16_t mid = ws.material_id_mask[c];
            if (mid == 0u) continue;
            const auto &mat = ws.materials[mid];
            if (!mat.is_magnetic) continue;
            const double *ev_c = &cache.e_voigt[6u * c];
            const double *om_c = &cache.cell_omega[3u * c];
            const auto res_m = evaluate_magnetic_cell(
                mat, q, c, m_mech, ev_c, om_c, ws.cell_h_mel_mech.data(), dens_ptr);
            double ec_mel = res_m.energy;
            if (mat.include_shape_rotation) {
                double e_sh = 0.0, ss_sh[6]{}, sr_sh[3]{};
                eval_shape_rotation_cell_cpu(
                    mat, q, c, m_mech, ev_c, om_c, false,
                    e_sh, ss_sh, sr_sh, ws.cell_h_mel_mech.data(), dens_ptr);
                ec_mel += e_sh;
            }
            ws.cell_eden_mel[c] = ec_mel;
            e_mel_tot += ws.vc * ec_mel;
        }
        if (out_h_mel_soa != nullptr) {
            for (uint64_t k = 0; k < ws.magnetic_sample_count; ++k) {
                out_h_mel_soa[0u * ws.magnetic_sample_count + k] += ws.cell_h_mel_mech[3u * k + 0u];
                out_h_mel_soa[1u * ws.magnetic_sample_count + k] += ws.cell_h_mel_mech[3u * k + 1u];
                out_h_mel_soa[2u * ws.magnetic_sample_count + k] += ws.cell_h_mel_mech[3u * k + 2u];
            }
        }
    }
    ev.e_mel = e_mel_tot;
    commit_reconstructed_fields_cpu(ws, ux, uy, uz, vx, vy, vz, cache, ev);
    return true;
}

bool cpu_hpc_v22_reconstruct_and_copy_field_f64(
    const CpuHpcWorkspace &ws,
    uint32_t field_id,
    double *out_host,
    uint64_t out_len)
{
    if (out_host == nullptr) return false;
    const uint64_t nc = ws.n_cells;
    if (field_id == FULLMAG_FDM_MECH_FIELD_GL_STRAIN) {
        if (out_len != 6u * nc) return false;
        if (ws.v22.cell_gl_strain_voigt.size() == 6u * nc) {
            std::copy(ws.v22.cell_gl_strain_voigt.begin(), ws.v22.cell_gl_strain_voigt.end(), out_host);
        } else {
            std::fill(out_host, out_host + out_len, 0.0);
        }
        return true;
    }
    if (field_id == FULLMAG_FDM_MECH_FIELD_PK2_STRESS) {
        if (out_len != 6u * nc) return false;
        if (ws.v22.cell_pk2_stress_voigt.size() == 6u * nc) {
            std::copy(ws.v22.cell_pk2_stress_voigt.begin(), ws.v22.cell_pk2_stress_voigt.end(), out_host);
        } else {
            std::fill(out_host, out_host + out_len, 0.0);
        }
        return true;
    }
    if (field_id == FULLMAG_FDM_MECH_FIELD_PK1_STRESS) {
        if (out_len != 9u * nc) return false;
        if (ws.v22.cell_export_f_or_pk1_9.size() != 9u * nc || ws.v22.cell_pk2_stress_voigt.size() != 6u * nc) {
            std::fill(out_host, out_host + out_len, 0.0);
            return true;
        }
        for (uint64_t c = 0; c < nc; ++c) {
            const uint16_t mid = ws.material_id_mask[c];
            if (mid == 0u) {
                std::fill(out_host + 9u * c, out_host + 9u * c + 9u, 0.0);
                continue;
            }
            const uint32_t mat_kin = (mid < ws.v22.mat_kinematics.size())
                ? ws.v22.mat_kinematics[mid] : ws.v22.kinematics;
            if (mat_kin != FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
                std::copy_n(ws.v22.cell_export_f_or_pk1_9.data() + 9u * c, 9u, out_host + 9u * c);
                continue;
            }
            double s_mat[3][3];
            voigt6_to_sym3(ws.v22.cell_pk2_stress_voigt.data() + 6u * c, s_mat);
            const double *f = ws.v22.cell_export_f_or_pk1_9.data() + 9u * c;
            for (int i = 0; i < 3; ++i) {
                for (int j = 0; j < 3; ++j) {
                    out_host[9u * c + 3u * i + j] =
                        f[3u * i] * s_mat[0][j] + f[3u * i + 1u] * s_mat[1][j] + f[3u * i + 2u] * s_mat[2][j];
                }
            }
        }
        return true;
    }
    if (field_id == FULLMAG_FDM_MECH_FIELD_OMEGA_ROT) {
        if (out_len != 3u * nc) return false;
        if (ws.cell_omega.size() == 3u * nc) {
            std::copy(ws.cell_omega.begin(), ws.cell_omega.end(), out_host);
        } else {
            std::fill(out_host, out_host + out_len, 0.0);
        }
        return true;
    }
    if (field_id == FULLMAG_FDM_MECH_FIELD_U || field_id == FULLMAG_FDM_MECH_FIELD_U_DOT) {
        if (out_len != 3u * nc) return false;
        const bool is_vel = (field_id == FULLMAG_FDM_MECH_FIELD_U_DOT);
        std::vector<double> ax, ay, az;
        pack_face_field_cpu(ws, is_vel ? ws.v : ws.u, ax, ay, az);
        const auto &asp = is_vel ? ws.v22.v_split_plus : ws.v22.u_split_plus;
        for (uint32_t iz = 0; iz < ws.nz; ++iz) {
            for (uint32_t iy = 0; iy < ws.ny; ++iy) {
                for (uint32_t ix = 0; ix < ws.nx; ++ix) {
                    const uint64_t c = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix;
                    if (ws.material_id_mask[c] == 0u) {
                        out_host[3u * c + 0u] = out_host[3u * c + 1u] = out_host[3u * c + 2u] = 0.0;
                        continue;
                    }
                    double x0 = 0.0, x1 = 0.0, y0 = 0.0, y1 = 0.0, z0 = 0.0, z1 = 0.0;
                    read_cell_normal_pair_cpu(ws, 0u, ix, iy, iz, ax, asp, x0, x1);
                    read_cell_normal_pair_cpu(ws, 1u, ix, iy, iz, ay, asp, y0, y1);
                    if (!ws.plane_stress_2d) read_cell_normal_pair_cpu(ws, 2u, ix, iy, iz, az, asp, z0, z1);
                    out_host[3u * c + 0u] = 0.5 * (x0 + x1);
                    out_host[3u * c + 1u] = 0.5 * (y0 + y1);
                    out_host[3u * c + 2u] = ws.plane_stress_2d ? 0.0 : 0.5 * (z0 + z1);
                }
            }
        }
        return true;
    }
    return false;
}

/* ============================================================================
 * Built-in CPU HPC v2.2 Probes (`v22_so3_rotation`, `v22_uniaxial_telemetry`)
 * ============================================================================ */

namespace {

void rodrigues_cpu(const double axis[3], double theta_rad, double q[3][3]) {
    const double n = std::sqrt(axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]);
    const double kx = axis[0] / n, ky = axis[1] / n, kz = axis[2] / n;
    const double c = std::cos(theta_rad), s = std::sin(theta_rad), omc = 1.0 - c;
    q[0][0] = c + kx * kx * omc;      q[0][1] = kx * ky * omc - kz * s; q[0][2] = kx * kz * omc + ky * s;
    q[1][0] = ky * kx * omc + kz * s; q[1][1] = c + ky * ky * omc;      q[1][2] = ky * kz * omc - kx * s;
    q[2][0] = kz * kx * omc - ky * s; q[2][1] = kz * ky * omc + kx * s; q[2][2] = c + kz * kz * omc;
}

void fill_iso_upper21(double e_young, double nu, double out[21]) {
    const double lam = e_young * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
    const double mu = e_young / (2.0 * (1.0 + nu));
    const double c11 = lam + 2.0 * mu;
    double m[6][6]{};
    m[0][0] = m[1][1] = m[2][2] = c11;
    m[0][1] = m[1][0] = m[0][2] = m[2][0] = m[1][2] = m[2][1] = lam;
    m[3][3] = m[4][4] = m[5][5] = mu;
    int k = 0;
    for (int i = 0; i < 6; ++i)
        for (int j = i; j < 6; ++j) out[k++] = m[i][j];
}

void fill_cubic_upper21(double c11, double c12, double c44, double out[21]) {
    double m[6][6]{};
    m[0][0] = m[1][1] = m[2][2] = c11;
    m[0][1] = m[1][0] = m[0][2] = m[2][0] = m[1][2] = m[2][1] = c12;
    m[3][3] = m[4][4] = m[5][5] = c44;
    int k = 0;
    for (int i = 0; i < 6; ++i)
        for (int j = i; j < 6; ++j) out[k++] = m[i][j];
}

fullmag_fdm_elastic_material_v1 make_probe_mat(double rho, const double upper21[21]) {
    fullmag_fdm_elastic_material_v1 m{};
    m.density_kg_m3 = rho;
    for (int k = 0; k < 21; ++k) m.c_voigt_upper_pa[k] = upper21[k];
    m.crystal_rot_row_major[0] = 1.0;
    m.crystal_rot_row_major[4] = 1.0;
    m.crystal_rot_row_major[8] = 1.0;
    m.symmetry_class = 0u;
    return m;
}

bool eval_so3_probe_one_cpu(
    const double axis[3],
    double theta_deg,
    uint32_t kinematics,
    uint32_t constitutive,
    const double upper21[21],
    double &max_e_out,
    double &max_s_out,
    double &e_el_out,
    double &min_j_out,
    std::string &err_out)
{
    const uint32_t nx = 4u, ny = 4u, nz = 4u;
    const uint64_t nc = static_cast<uint64_t>(nx) * ny * nz;
    const double h = 1.0e-8;
    std::vector<uint8_t> dom_mask(nc, 1u);
    std::vector<uint8_t> mat_id(nc, 1u);
    auto mat = make_probe_mat(5170.0, upper21);

    fullmag_fdm_elastodynamics_desc_v1 desc{};
    desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
    desc.struct_size = static_cast<uint32_t>(sizeof(desc));
    desc.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
    desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
    desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
    desc.mech_grid.nx = nx; desc.mech_grid.ny = ny; desc.mech_grid.nz = nz;
    desc.mech_grid.dx = h; desc.mech_grid.dy = h; desc.mech_grid.dz = h;
    desc.domain_mask = dom_mask.data();
    desc.material_id = mat_id.data();
    desc.cell_count = nc;
    desc.materials = &mat;
    desc.material_count = 1u;
    desc.linear_tol = 1.0e-12;
    desc.linear_max_iter = 2000u;
    desc.cfl_safety = 0.85;

    CpuHpcWorkspace ws;
    if (!cpu_hpc_workspace_init(ws, desc, nullptr, err_out)) return false;
    ws.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;

    if (kinematics == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        fullmag_fdm_elastodynamics_v22_desc_v1 v22{};
        v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
        v22.struct_size = static_cast<uint32_t>(sizeof(v22));
        v22.kinematics = kinematics;
        v22.newton_max_iterations = 25u;
        v22.load_steps = 1u;
        v22.material_count = 1u;
        v22.newton_rtol = 1.0e-11;
        v22.newton_atol = 1.0e-14;
        v22.mat_kinematics = &kinematics;
        v22.mat_constitutive_model = &constitutive;
        if (!cpu_hpc_set_v22(ws, v22, err_out)) return false;
    }

    double q[3][3];
    rodrigues_cpu(axis, theta_deg * (kPi / 180.0), q);
    std::vector<double> ux(ws.n_fx, 0.0), uy(ws.n_fy, 0.0), uz(ws.n_fz, 0.0);
    for (uint32_t i = 0; i < ws.n_fx; ++i) {
        double p[3]; face_position_cpu(ws, 0u, i, p);
        ux[i] = (q[0][0] - 1.0) * p[0] + q[0][1] * p[1] + q[0][2] * p[2];
    }
    for (uint32_t i = 0; i < ws.n_fy; ++i) {
        double p[3]; face_position_cpu(ws, 1u, i, p);
        uy[i] = q[1][0] * p[0] + (q[1][1] - 1.0) * p[1] + q[1][2] * p[2];
    }
    for (uint32_t i = 0; i < ws.n_fz; ++i) {
        double p[3]; face_position_cpu(ws, 2u, i, p);
        uz[i] = q[2][0] * p[0] + q[2][1] * p[1] + (q[2][2] - 1.0) * p[2];
    }
    unpack_face_field_cpu(ws, ux, uy, uz, ws.u);

    if (!cpu_hpc_eval_h_mel_and_energies(ws, nullptr, 0.0, nullptr, true)) {
        err_out = ws.last_error.empty() ? "eval_so3_probe_one_cpu failed" : ws.last_error;
        return false;
    }
    std::vector<double> eps(6u * nc, 0.0), sig(6u * nc, 0.0);
    if (!cpu_hpc_reconstruct_and_copy_field_f64(ws, FULLMAG_FDM_MECH_FIELD_EPS, eps.data(), eps.size()) ||
        !cpu_hpc_reconstruct_and_copy_field_f64(ws, FULLMAG_FDM_MECH_FIELD_SIGMA, sig.data(), sig.size())) {
        err_out = "eval_so3_probe_one_cpu: field copy failed";
        return false;
    }
    max_e_out = 0.0;
    max_s_out = 0.0;
    for (double v : eps) max_e_out = std::max(max_e_out, std::fabs(v));
    for (double v : sig) max_s_out = std::max(max_s_out, std::fabs(v));
    e_el_out = ws.last_e_el;
    min_j_out = (kinematics == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) ? ws.v22.min_deformation_jacobian : 1.0;
    return true;
}

} // namespace

bool cpu_hpc_v22_run_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out)
{
    const std::string cname(case_name);
    std::ostringstream oss;
    oss << std::setprecision(16);

    if (cname == "v22_so3_rotation") {
        double c_cubic[21], c_iso[21];
        fill_cubic_upper21(269.0e9, 107.7e9, 76.4e9, c_cubic);
        fill_iso_upper21(200.0e9, 0.3, c_iso);
        const double z_axis[3] = {0.0, 0.0, 1.0};
        const double ob_axis[3] = {1.0, 2.0, 3.0};
        const double angles[3] = {30.0, 60.0, 90.0};

        double max_gl_e = 0.0, max_pk2_s = 0.0, max_psi = 0.0, min_j_all = 1.0e30;
        double max_ss_s = 0.0, max_ss_e = 0.0;
        std::ostringstream per_ang;
        per_ang << std::setprecision(16);
        for (int i = 0; i < 3; ++i) {
            double ge = 0.0, gs = 0.0, gpsi = 0.0, gj = 1.0;
            double se = 0.0, ss = 0.0, spsi = 0.0, sj = 1.0;
            if (!eval_so3_probe_one_cpu(z_axis, angles[i], FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE,
                                        FULLMAG_FDM_CONSTITUTIVE_SVK, c_cubic, ge, gs, gpsi, gj, err_out)) {
                return false;
            }
            if (!eval_so3_probe_one_cpu(z_axis, angles[i], FULLMAG_FDM_KINEMATICS_SMALL_STRAIN,
                                        FULLMAG_FDM_CONSTITUTIVE_SVK, c_cubic, se, ss, spsi, sj, err_out)) {
                return false;
            }
            max_gl_e = std::max(max_gl_e, ge);
            max_pk2_s = std::max(max_pk2_s, gs);
            max_psi = std::max(max_psi, gpsi);
            min_j_all = std::min(min_j_all, gj);
            max_ss_s = std::max(max_ss_s, ss);
            max_ss_e = std::max(max_ss_e, spsi);
            if (i > 0) per_ang << ",";
            per_ang << "{\"theta_deg\":" << angles[i]
                    << ",\"max_abs_gl_strain\":" << ge
                    << ",\"max_abs_pk2_stress_pa\":" << gs
                    << ",\"strain_energy_j\":" << gpsi
                    << ",\"min_jacobian\":" << gj
                    << ",\"small_strain_max_stress_pa\":" << ss
                    << ",\"small_strain_energy_j\":" << spsi << "}";
        }
        double ob_e = 0.0, ob_s = 0.0, ob_psi = 0.0, ob_j = 1.0;
        double nh_e = 0.0, nh_s = 0.0, nh_psi = 0.0, nh_j = 1.0;
        if (!eval_so3_probe_one_cpu(ob_axis, 60.0, FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE,
                                    FULLMAG_FDM_CONSTITUTIVE_SVK, c_cubic, ob_e, ob_s, ob_psi, ob_j, err_out)) {
            return false;
        }
        if (!eval_so3_probe_one_cpu(ob_axis, 90.0, FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE,
                                    FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN, c_iso, nh_e, nh_s, nh_psi, nh_j, err_out)) {
            return false;
        }
        min_j_all = std::min({min_j_all, ob_j, nh_j});
        const bool ok = (max_gl_e < 1.0e-12) && (max_psi < 1.0e-22) && (ob_e < 1.0e-12)
                     && (nh_e < 1.0e-12) && (max_ss_s > 1.0e9) && (std::fabs(min_j_all - 1.0) < 1.0e-12);
        oss << "{\"max_abs_gl_strain\":" << max_gl_e
            << ",\"max_abs_pk2_stress_pa\":" << max_pk2_s
            << ",\"strain_energy_j\":" << max_psi
            << ",\"small_strain_max_stress_pa\":" << max_ss_s
            << ",\"small_strain_energy_j\":" << max_ss_e
            << ",\"min_jacobian\":" << min_j_all
            << ",\"oblique_max_abs_gl_strain\":" << ob_e
            << ",\"oblique_strain_energy_j\":" << ob_psi
            << ",\"neohookean_max_abs_gl_strain\":" << nh_e
            << ",\"neohookean_strain_energy_j\":" << nh_psi
            << ",\"angles_deg\":[30.0,60.0,90.0],\"per_angle\":[" << per_ang.str() << "]"
            << ",\"ok\":" << (ok ? "true" : "false") << "}";
        out_json = oss.str();
        return true;
    }

    if (cname == "v22_uniaxial_telemetry") {
        const double e_young = 200.0e9;
        const double nu = 0.3;
        double c_iso[21];
        fill_iso_upper21(e_young, nu, c_iso);
        const double h = 1.0e-8;
        const uint32_t nz = 4u;
        const double lz = static_cast<double>(nz) * h;
        const double lam_stretch = 1.2;

        auto run_uni_traction = [&](uint32_t constitutive, double p_zz_target,
                                    double &szz, double &ezz, double &exx,
                                    fullmag_fdm_elastodynamics_v22_telemetry_v1 &tel,
                                    std::string &e_msg) -> bool {
            const uint64_t nc = 2u * 2u * nz;
            std::vector<uint8_t> dom_mask(nc, 1u);
            std::vector<uint8_t> mat_id(nc, 1u);
            auto mat = make_probe_mat(7800.0, c_iso);
            fullmag_fdm_mech_bc_desc_v1 bcs[2]{};
            bcs[0].face_id = 4u;
            bcs[0].kind = FULLMAG_FDM_MECH_BC_ROLLER_SYM;
            bcs[1].face_id = 5u;
            bcs[1].kind = FULLMAG_FDM_MECH_BC_TRACTION_DRIVE;
            bcs[1].prescribed_value[2] = p_zz_target;

            fullmag_fdm_elastodynamics_desc_v1 desc{};
            desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
            desc.struct_size = static_cast<uint32_t>(sizeof(desc));
            desc.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
            desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
            desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
            desc.mech_grid.nx = 2u; desc.mech_grid.ny = 2u; desc.mech_grid.nz = nz;
            desc.mech_grid.dx = h; desc.mech_grid.dy = h; desc.mech_grid.dz = h;
            desc.domain_mask = dom_mask.data();
            desc.material_id = mat_id.data();
            desc.cell_count = nc;
            desc.materials = &mat;
            desc.material_count = 1u;
            desc.boundary_conditions = bcs;
            desc.boundary_condition_count = 2u;
            desc.linear_tol = 1.0e-12;
            desc.linear_max_iter = 2000u;
            desc.cfl_safety = 0.85;

            CpuHpcWorkspace ws;
            if (!cpu_hpc_workspace_init(ws, desc, nullptr, e_msg)) return false;
            ws.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
            const uint32_t kin = FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE;
            fullmag_fdm_elastodynamics_v22_desc_v1 v22{};
            v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
            v22.struct_size = static_cast<uint32_t>(sizeof(v22));
            v22.kinematics = kin;
            v22.newton_max_iterations = 25u;
            v22.load_steps = 2u;
            v22.material_count = 1u;
            v22.newton_rtol = 1.0e-11;
            v22.newton_atol = 1.0e-14;
            v22.mat_kinematics = &kin;
            v22.mat_constitutive_model = &constitutive;
            if (!cpu_hpc_set_v22(ws, v22, e_msg)) return false;

            double rres = 0.0;
            if (!cpu_hpc_v22_solve_quasistatic(ws, nullptr, 0.0, rres, e_msg)) return false;
            cpu_hpc_get_v22_telemetry(ws, tel);
            std::vector<double> eps(6u * nc, 0.0), sig(6u * nc, 0.0);
            cpu_hpc_reconstruct_and_copy_field_f64(ws, FULLMAG_FDM_MECH_FIELD_EPS, eps.data(), eps.size());
            cpu_hpc_reconstruct_and_copy_field_f64(ws, FULLMAG_FDM_MECH_FIELD_SIGMA, sig.data(), sig.size());
            szz = sig[2];
            ezz = eps[2];
            exx = eps[0];
            return true;
        };

        const double ezz_ref = 0.5 * (lam_stretch * lam_stretch - 1.0);
        const double svk_szz_ref = e_young * ezz_ref;
        const double svk_pzz_ref = lam_stretch * svk_szz_ref;
        const double svk_exx_ref = -nu * ezz_ref;
        double svk_szz = 0.0, svk_ezz = 0.0, svk_exx = 0.0;
        fullmag_fdm_elastodynamics_v22_telemetry_v1 svk_tel{};
        if (!run_uni_traction(FULLMAG_FDM_CONSTITUTIVE_SVK, svk_pzz_ref, svk_szz, svk_ezz, svk_exx, svk_tel, err_out)) return false;
        const double svk_rel_err = std::max({
            std::fabs(svk_szz - svk_szz_ref) / svk_szz_ref,
            std::fabs(svk_ezz - ezz_ref) / ezz_ref,
            std::fabs(svk_exx - svk_exx_ref) / std::fabs(svk_exx_ref)
        });

        const double mu = e_young / (2.0 * (1.0 + nu));
        const double lam_l = e_young * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
        double lt2 = 1.0;
        for (int k = 0; k < 40; ++k) {
            const double j = lam_stretch * lt2;
            lt2 -= (mu * (lt2 - 1.0) + lam_l * std::log(j)) / (mu + lam_l / lt2);
        }
        const double nh_szz_ref = mu * (1.0 - 1.0 / (lam_stretch * lam_stretch))
                                + lam_l * std::log(lam_stretch * lt2) / (lam_stretch * lam_stretch);
        const double nh_pzz_ref = lam_stretch * nh_szz_ref;
        const double nh_exx_ref = 0.5 * (lt2 - 1.0);
        double nh_szz = 0.0, nh_ezz = 0.0, nh_exx = 0.0;
        fullmag_fdm_elastodynamics_v22_telemetry_v1 nh_tel{};
        if (!run_uni_traction(FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN, nh_pzz_ref, nh_szz, nh_ezz, nh_exx, nh_tel, err_out)) return false;
        const double nh_rel_err = std::max({
            std::fabs(nh_szz - nh_szz_ref) / nh_szz_ref,
            std::fabs(nh_ezz - ezz_ref) / ezz_ref,
            std::fabs(nh_exx - nh_exx_ref) / std::fabs(nh_exx_ref)
        });

        /* Negative J <= 0 inversion test via prescribed displacement compressing lambda = -0.1 */
        bool inverted_rejected = false;
        {
            const uint64_t nc = 2u * 2u * nz;
            std::vector<uint8_t> dom_mask(nc, 1u), mat_id(nc, 1u);
            auto mat = make_probe_mat(7800.0, c_iso);
            fullmag_fdm_mech_bc_desc_v1 bcs[2]{};
            bcs[0].face_id = 4u; bcs[0].kind = FULLMAG_FDM_MECH_BC_CLAMPED;
            bcs[1].face_id = 5u; bcs[1].kind = FULLMAG_FDM_MECH_BC_CLAMPED;
            const uint32_t bc_kinds[2] = {FULLMAG_FDM_MECH_BC_CLAMPED, kBcKindPrescribedDisp};
            const double bc_vecs[6] = {0.0, 0.0, 0.0, 0.0, 0.0, -1.1 * lz};

            fullmag_fdm_elastodynamics_desc_v1 desc{};
            desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
            desc.struct_size = static_cast<uint32_t>(sizeof(desc));
            desc.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
            desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
            desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
            desc.mech_grid.nx = 2u; desc.mech_grid.ny = 2u; desc.mech_grid.nz = nz;
            desc.mech_grid.dx = h; desc.mech_grid.dy = h; desc.mech_grid.dz = h;
            desc.domain_mask = dom_mask.data();
            desc.material_id = mat_id.data();
            desc.cell_count = nc;
            desc.materials = &mat;
            desc.material_count = 1u;
            desc.boundary_conditions = bcs;
            desc.boundary_condition_count = 2u;
            desc.linear_tol = 1.0e-12;
            desc.linear_max_iter = 2000u;
            desc.cfl_safety = 0.85;

            fullmag_fdm_elastodynamics_ext_desc_v1 ext{};
            ext.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
            ext.struct_size = static_cast<uint32_t>(sizeof(ext));
            ext.bc_kind_override = bc_kinds;
            ext.bc_vec_values = bc_vecs;

            CpuHpcWorkspace inv_ws;
            std::string inv_err;
            if (cpu_hpc_workspace_init(inv_ws, desc, &ext, inv_err)) {
                inv_ws.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
                const uint32_t kin = FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE;
                const uint32_t con = FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN;
                fullmag_fdm_elastodynamics_v22_desc_v1 v22{};
                v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
                v22.struct_size = static_cast<uint32_t>(sizeof(v22));
                v22.kinematics = kin;
                v22.newton_max_iterations = 25u;
                v22.load_steps = 1u;
                v22.material_count = 1u;
                v22.newton_rtol = 1.0e-11;
                v22.newton_atol = 1.0e-14;
                v22.mat_kinematics = &kin;
                v22.mat_constitutive_model = &con;
                if (cpu_hpc_set_v22(inv_ws, v22, inv_err)) {
                    double rres = 0.0;
                    inverted_rejected = !cpu_hpc_v22_solve_quasistatic(inv_ws, nullptr, 0.0, rres, inv_err);
                } else {
                    inverted_rejected = true;
                }
            } else {
                inverted_rejected = true;
            }
        }

        /* Schoenberg axial bilayer test */
        const double k_n = 1.0e16, k_t = 5.0e15, sigma0 = 1.0e8;
        std::vector<uint8_t> sp_dom(16u, 1u), sp_mat_id(16u, 1u);
        for (size_t i = 8; i < 16; ++i) sp_mat_id[i] = 2u;
        fullmag_fdm_elastic_material_v1 sp_mats[2] = {
            make_probe_mat(7800.0, c_iso),
            make_probe_mat(7800.0, c_iso),
        };
        fullmag_fdm_mech_bc_desc_v1 sp_bcs[6]{};
        for (uint32_t f = 0; f < 4; ++f) { sp_bcs[f].face_id = f; sp_bcs[f].kind = FULLMAG_FDM_MECH_BC_PERIODIC; }
        sp_bcs[4].face_id = 4u; sp_bcs[4].kind = FULLMAG_FDM_MECH_BC_CLAMPED;
        sp_bcs[5].face_id = 5u; sp_bcs[5].kind = FULLMAG_FDM_MECH_BC_TRACTION_DRIVE; sp_bcs[5].prescribed_value[2] = sigma0;

        fullmag_fdm_elastodynamics_desc_v1 sp_desc{};
        sp_desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        sp_desc.struct_size = static_cast<uint32_t>(sizeof(sp_desc));
        sp_desc.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
        sp_desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
        sp_desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
        sp_desc.mech_grid.nx = 2u; sp_desc.mech_grid.ny = 2u; sp_desc.mech_grid.nz = 4u;
        sp_desc.mech_grid.dx = h; sp_desc.mech_grid.dy = h; sp_desc.mech_grid.dz = h;
        sp_desc.domain_mask = sp_dom.data();
        sp_desc.material_id = sp_mat_id.data();
        sp_desc.cell_count = 16u;
        sp_desc.materials = sp_mats;
        sp_desc.material_count = 2u;
        sp_desc.boundary_conditions = sp_bcs;
        sp_desc.boundary_condition_count = 6u;
        sp_desc.linear_tol = 1.0e-12;
        sp_desc.linear_max_iter = 2000u;
        sp_desc.cfl_safety = 0.85;

        CpuHpcWorkspace sp_ws;
        if (!cpu_hpc_workspace_init(sp_ws, sp_desc, nullptr, err_out)) return false;
        sp_ws.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
        fullmag_fdm_schoenberg_interface_v1 iface{};
        iface.material_id_a = 1u; iface.material_id_b = 2u; iface.axis = 2u;
        iface.normal_lab[2] = 1.0; iface.tangent1_lab[0] = 1.0; iface.tangent2_lab[1] = 1.0;
        iface.k_principal_pa_per_m[0] = k_n; iface.k_principal_pa_per_m[1] = k_t; iface.k_principal_pa_per_m[2] = k_t;
        iface.k_lab_upper6_pa_per_m[0] = k_t; iface.k_lab_upper6_pa_per_m[3] = k_t; iface.k_lab_upper6_pa_per_m[5] = k_n;
        const uint32_t sp_kin[2] = {FULLMAG_FDM_KINEMATICS_SMALL_STRAIN, FULLMAG_FDM_KINEMATICS_SMALL_STRAIN};
        const uint32_t sp_con[2] = {FULLMAG_FDM_CONSTITUTIVE_SVK, FULLMAG_FDM_CONSTITUTIVE_SVK};
        fullmag_fdm_elastodynamics_v22_desc_v1 sp_v22{};
        sp_v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
        sp_v22.struct_size = static_cast<uint32_t>(sizeof(sp_v22));
        sp_v22.kinematics = FULLMAG_FDM_KINEMATICS_SMALL_STRAIN;
        sp_v22.newton_max_iterations = 25u;
        sp_v22.load_steps = 1u;
        sp_v22.material_count = 2u;
        sp_v22.newton_rtol = 1.0e-12;
        sp_v22.newton_atol = 1.0e-15;
        sp_v22.mat_kinematics = sp_kin;
        sp_v22.mat_constitutive_model = sp_con;
        sp_v22.interfaces = &iface;
        sp_v22.interface_count = 1u;
        if (!cpu_hpc_set_v22(sp_ws, sp_v22, err_out)) return false;

        double sp_rres = 0.0;
        if (!cpu_hpc_v22_solve_quasistatic(sp_ws, nullptr, 0.0, sp_rres, err_out)) return false;
        fullmag_fdm_elastodynamics_v22_telemetry_v1 sp_tel{};
        cpu_hpc_get_v22_telemetry(sp_ws, sp_tel);
        const double area = 4.0 * h * h;
        const double e_if_ref = 0.5 * area * sigma0 * sigma0 / k_n;
        const double jump_ref = sigma0 / k_n;
        const auto &sf0 = sp_ws.v22.split_faces[0];
        const double u_m = sp_ws.u.z[sp_ws.dims.compact_fz_to_padded(static_cast<int32_t>(sf0.face_idx))];
        const double jump_num = sp_ws.v22.u_split_plus[0] - u_m;
        const double jump_err = std::fabs(jump_num - jump_ref) / jump_ref;
        const double eif_err = std::fabs(sp_tel.interface_energy_j - e_if_ref) / e_if_ref;

        const uint32_t last_nit = std::max(svk_tel.last_newton_iterations, nh_tel.last_newton_iterations);
        const double last_rres = std::max(svk_tel.last_newton_rel_residual, nh_tel.last_newton_rel_residual);
        const bool ok = (svk_rel_err < 1.0e-10) && (nh_rel_err < 1.0e-10)
                     && (svk_tel.last_newton_iterations <= 6u) && (nh_tel.last_newton_iterations <= 6u)
                     && inverted_rejected && (jump_err < 1.0e-10) && (eif_err < 1.0e-10);
        oss << "{\"last_newton_iterations\":" << last_nit
            << ",\"last_newton_rel_residual\":" << last_rres
            << ",\"svk_szz_pa\":" << svk_szz
            << ",\"svk_ezz\":" << svk_ezz
            << ",\"svk_rel_err\":" << svk_rel_err
            << ",\"svk_newton_iterations\":" << svk_tel.last_newton_iterations
            << ",\"svk_rel_residual\":" << svk_tel.last_newton_rel_residual
            << ",\"svk_min_jacobian\":" << svk_tel.min_deformation_jacobian
            << ",\"svk_max_gl_strain\":" << svk_tel.max_green_lagrange_strain
            << ",\"neohookean_szz_pa\":" << nh_szz
            << ",\"neohookean_rel_err\":" << nh_rel_err
            << ",\"neohookean_newton_iterations\":" << nh_tel.last_newton_iterations
            << ",\"neohookean_rel_residual\":" << nh_tel.last_newton_rel_residual
            << ",\"neohookean_min_jacobian\":" << nh_tel.min_deformation_jacobian
            << ",\"inverted_rejected\":" << (inverted_rejected ? "true" : "false")
            << ",\"schoenberg_interface_count\":" << sp_tel.schoenberg_interface_count
            << ",\"schoenberg_interface_energy_j\":" << sp_tel.interface_energy_j
            << ",\"schoenberg_jump_rel_err\":" << jump_err
            << ",\"schoenberg_e_if_rel_err\":" << eif_err
            << ",\"ok\":" << (ok ? "true" : "false") << "}";
        out_json = oss.str();
        return true;
    }

    err_out = "unknown v22 probe case: " + cname;
    return false;
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
