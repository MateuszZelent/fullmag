/*
 * workspace.cu — ElastodynamicsDeviceWorkspace setup, topology builder,
 * guard-band allocations, multilayer Push/Pull maps, H_mel & energy kernels,
 * observable reconstruction, rollback snapshots, and checkpoint serialization.
 *
 * All device allocations go strictly through `context_gpu_workspace_cuda_malloc`
 * BEFORE closing `gpu_workspace_setup_complete = true`, guaranteeing
 * `step_device_allocation_count == 0` during stepping.
 * All host<->device transfers go strictly through
 * `fullmag_fdm_receipt_cuda_memcpy[_async]`.
 */

#include "../../../core/plane_stress_viscosity.hpp"
#include "elastodynamics_gpu.hpp"
#include "../../../core/viscous_stress.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <queue>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace elastodynamics {

namespace {

inline uint32_t align_up_u32(uint32_t value, uint32_t align) {
    return ((value + align - 1u) / align) * align;
}

template <typename T>
bool ws_alloc(Context &ctx, T *&ptr, uint64_t count, const char *label) {
    ptr = nullptr;
    if (count == 0) return true;
    void *raw = nullptr;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &raw, bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    const cudaError_t zerr = cudaMemset(raw, 0, bytes);
    if (zerr != cudaSuccess) {
        context_gpu_workspace_cuda_free(ctx, raw);
        set_cuda_error(ctx, label, zerr);
        return false;
    }
    ptr = static_cast<T *>(raw);
    return true;
}

template <typename T>
void ws_free(Context &ctx, T *&ptr) {
    if (ptr != nullptr) {
        (void)context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
    }
}

template <typename T>
bool ws_h2d(Context &ctx, T *dst, const T *src, uint64_t count, const char *label) {
    if (count == 0) return true;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx, dst, src, bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

template <typename T>
bool ws_d2h(Context &ctx, T *dst, const T *src, uint64_t count, const char *label) {
    if (count == 0) return true;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx, dst, src, bytes, cudaMemcpyDeviceToHost);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

template <typename T>
bool ws_d2d_async(
    Context &ctx, T *dst, const T *src, uint64_t count, cudaStream_t stream, const char *label)
{
    if (count == 0 || dst == nullptr || src == nullptr) return true;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, dst, src, bytes, cudaMemcpyDeviceToDevice, stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

bool alloc_padded_fp64(Context &ctx, const ElastodynamicsDeviceWorkspace &ws,
                       PaddedFaceFieldFp64 &f, const char *label)
{
    return ws_alloc(ctx, f.x, ws.padded_fx_count, label) &&
           ws_alloc(ctx, f.y, ws.padded_fy_count, label) &&
           ws_alloc(ctx, f.z, ws.padded_fz_count, label);
}

void free_padded_fp64(Context &ctx, PaddedFaceFieldFp64 &f) {
    ws_free(ctx, f.x);
    ws_free(ctx, f.y);
    ws_free(ctx, f.z);
}

bool alloc_padded_fp32(Context &ctx, const ElastodynamicsDeviceWorkspace &ws,
                       PaddedFaceFieldFp32 &f, const char *label)
{
    return ws_alloc(ctx, f.x, ws.padded_fx_count, label) &&
           ws_alloc(ctx, f.y, ws.padded_fy_count, label) &&
           ws_alloc(ctx, f.z, ws.padded_fz_count, label);
}

void free_padded_fp32(Context &ctx, PaddedFaceFieldFp32 &f) {
    ws_free(ctx, f.x);
    ws_free(ctx, f.y);
    ws_free(ctx, f.z);
}

bool copy_padded_fp64_async(
    Context &ctx, const ElastodynamicsDeviceWorkspace &ws,
    PaddedFaceFieldFp64 &dst, const PaddedFaceFieldFp64 &src,
    cudaStream_t stream, const char *label)
{
    return ws_d2d_async(ctx, dst.x, src.x, ws.padded_fx_count, stream, label) &&
           ws_d2d_async(ctx, dst.y, src.y, ws.padded_fy_count, stream, label) &&
           ws_d2d_async(ctx, dst.z, src.z, ws.padded_fz_count, stream, label);
}

bool copy_padded_fp32_async(
    Context &ctx, const ElastodynamicsDeviceWorkspace &ws,
    PaddedFaceFieldFp32 &dst, const PaddedFaceFieldFp32 &src,
    cudaStream_t stream, const char *label)
{
    return ws_d2d_async(ctx, dst.x, src.x, ws.padded_fx_count, stream, label) &&
           ws_d2d_async(ctx, dst.y, src.y, ws.padded_fy_count, stream, label) &&
           ws_d2d_async(ctx, dst.z, src.z, ws.padded_fz_count, stream, label);
}

/* Build 6x6 Bond stress transformation matrix M_sigma from 3x3 SO(3) rotation R */
void compute_bond_m_sigma(const double r[3][3], double m[6][6]) {
    const double r00 = r[0][0], r01 = r[0][1], r02 = r[0][2];
    const double r10 = r[1][0], r11 = r[1][1], r12 = r[1][2];
    const double r20 = r[2][0], r21 = r[2][1], r22 = r[2][2];

    m[0][0] = r00*r00; m[0][1] = r01*r01; m[0][2] = r02*r02;
    m[0][3] = 2.0*r01*r02; m[0][4] = 2.0*r00*r02; m[0][5] = 2.0*r00*r01;

    m[1][0] = r10*r10; m[1][1] = r11*r11; m[1][2] = r12*r12;
    m[1][3] = 2.0*r11*r12; m[1][4] = 2.0*r10*r12; m[1][5] = 2.0*r10*r11;

    m[2][0] = r20*r20; m[2][1] = r21*r21; m[2][2] = r22*r22;
    m[2][3] = 2.0*r21*r22; m[2][4] = 2.0*r20*r22; m[2][5] = 2.0*r20*r21;

    m[3][0] = r10*r20; m[3][1] = r11*r21; m[3][2] = r12*r22;
    m[3][3] = r11*r22 + r12*r21; m[3][4] = r10*r22 + r12*r20; m[3][5] = r10*r21 + r11*r20;

    m[4][0] = r00*r20; m[4][1] = r01*r21; m[4][2] = r02*r22;
    m[4][3] = r01*r22 + r02*r21; m[4][4] = r00*r22 + r02*r20; m[4][5] = r00*r21 + r01*r20;

    m[5][0] = r00*r10; m[5][1] = r01*r11; m[5][2] = r02*r12;
    m[5][3] = r01*r12 + r02*r11; m[5][4] = r00*r12 + r02*r10; m[5][5] = r00*r11 + r01*r10;
}

void unpack_upper21(const double u21[21], double mat[6][6]) {
    int k = 0;
    for (int i = 0; i < 6; ++i) {
        for (int j = i; j < 6; ++j) {
            mat[i][j] = u21[k];
            mat[j][i] = u21[k];
            ++k;
        }
    }
}

void build_plane_stress_condensation(DeviceElasticMaterial &mat) {
    /* In-plane Voigt indices: {0 (xx), 1 (yy), 5 (xy)};
     * Out-of-plane Voigt indices: {2 (zz), 3 (yz), 4 (xz)}. */
    static constexpr int in_idx[3] = {0, 1, 5};
    static constexpr int oo_idx[3] = {2, 3, 4};

    double c_oo[3][3]{}, c_io[3][3]{}, c_in[3][3]{};
    double eta_oo[3][3]{}, eta_io[3][3]{}, eta_in[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            c_oo[i][j] = mat.c_voigt[oo_idx[i]][oo_idx[j]];
            c_io[i][j] = mat.c_voigt[in_idx[i]][oo_idx[j]];
            c_in[i][j] = mat.c_voigt[in_idx[i]][in_idx[j]];
            eta_oo[i][j] = mat.eta_voigt[oo_idx[i]][oo_idx[j]];
            eta_io[i][j] = mat.eta_voigt[in_idx[i]][oo_idx[j]];
            eta_in[i][j] = mat.eta_voigt[in_idx[i]][in_idx[j]];
            mat.ps2d_c_io[i][j] = c_io[i][j];
        }
    }
    /* Compute c_oo_inv via 3 solves */
    for (int col = 0; col < 3; ++col) {
        double rhs[3] = {0.0, 0.0, 0.0};
        rhs[col] = 1.0;
        double x[3] = {0.0, 0.0, 0.0};
        solve_3x3_device(c_oo, rhs, x);
        for (int r = 0; r < 3; ++r) mat.ps2d_c_oo_inv[r][col] = x[r];
    }
    /* C_in_eff = C_in - C_io * C_oo^-1 * C_oi; S = C_oo^-1 * C_oi */
    double S[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double s = 0.0;
            for (int k = 0; k < 3; ++k) s += mat.ps2d_c_oo_inv[i][k] * c_io[j][k];
            S[i][j] = s;
        }
    }
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double sub = 0.0;
            for (int k = 0; k < 3; ++k) sub += c_io[i][k] * S[k][j];
            mat.ps2d_c_in_eff[i][j] = c_in[i][j] - sub;
        }
    }
    /* Symmetric viscoelastic condensation: eta_eff = eta_in - eta_io*S - S^T*eta_oi + S^T*eta_oo*S */
    double eta_S[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double s = 0.0;
            for (int k = 0; k < 3; ++k) s += eta_oo[i][k] * S[k][j];
            eta_S[i][j] = s;
        }
    }
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double t1 = 0.0, t2 = 0.0, t3 = 0.0;
            for (int k = 0; k < 3; ++k) {
                t1 += eta_io[i][k] * S[k][j];
                t2 += S[k][i] * eta_io[j][k];
                t3 += S[k][i] * eta_S[k][j];
            }
            mat.ps2d_eta_in_eff[i][j] = eta_in[i][j] - t1 - t2 + t3;
        }
    }
}

/* Exact Section 3.1 volumetric-deviatoric split (matches staggered_grid.rs::compute_volumetric_deviatoric_split). */
bool invert_6x6_host(const double a_in[6][6], double inv_out[6][6]) {
    double a[6][12]{};
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            a[i][j] = a_in[i][j];
            a[i][6 + j] = (i == j) ? 1.0 : 0.0;
        }
    }
    for (int col = 0; col < 6; ++col) {
        int piv = col;
        double best = std::abs(a[col][col]);
        for (int r = col + 1; r < 6; ++r) {
            const double v = std::abs(a[r][col]);
            if (v > best) { best = v; piv = r; }
        }
        if (!(best > 1.0e-30) || !std::isfinite(best)) return false;
        if (piv != col) {
            for (int k = 0; k < 12; ++k) std::swap(a[col][k], a[piv][k]);
        }
        const double inv_p = 1.0 / a[col][col];
        for (int k = col; k < 12; ++k) a[col][k] *= inv_p;
        for (int r = 0; r < 6; ++r) {
            if (r == col) continue;
            const double f = a[r][col];
            if (f == 0.0) continue;
            for (int k = col; k < 12; ++k) a[r][k] -= f * a[col][k];
        }
    }
    for (int i = 0; i < 6; ++i)
        for (int j = 0; j < 6; ++j)
            inv_out[i][j] = a[i][6 + j];
    return true;
}

double min_eigenvalue_sym_6x6_host(const double m_in[6][6]) {
    double a[6][6];
    for (int i = 0; i < 6; ++i)
        for (int j = 0; j < 6; ++j)
            a[i][j] = 0.5 * (m_in[i][j] + m_in[j][i]);
    for (int sweep = 0; sweep < 32; ++sweep) {
        double max_off = 0.0;
        for (int p = 0; p < 6; ++p) {
            for (int q = p + 1; q < 6; ++q) {
                const double apq = a[p][q];
                const double abs_apq = std::abs(apq);
                if (abs_apq > max_off) max_off = abs_apq;
                if (abs_apq <= 1.0e-30) continue;
                const double tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                const double t = (tau >= 0.0)
                    ? (1.0 / (tau + std::sqrt(1.0 + tau * tau)))
                    : (-1.0 / (-tau + std::sqrt(1.0 + tau * tau)));
                const double c = 1.0 / std::sqrt(1.0 + t * t);
                const double s = t * c;
                const double app = a[p][p] - t * apq;
                const double aqq = a[q][q] + t * apq;
                a[p][p] = app;
                a[q][q] = aqq;
                a[p][q] = a[q][p] = 0.0;
                for (int r = 0; r < 6; ++r) {
                    if (r == p || r == q) continue;
                    const double arp = a[r][p];
                    const double arq = a[r][q];
                    a[r][p] = a[p][r] = c * arp - s * arq;
                    a[r][q] = a[q][r] = s * arp + c * arq;
                }
            }
        }
        if (max_off <= 1.0e-15 * std::max(1.0, std::abs(a[0][0]))) break;
    }
    double min_ev = a[0][0];
    for (int i = 1; i < 6; ++i) min_ev = std::min(min_ev, a[i][i]);
    return min_ev;
}

void compute_volumetric_deviatoric_split_host(DeviceElasticMaterial &mat) {
    const auto &c = mat.c_voigt;
    const double mu_eff = std::max(
        ((c[0][0] + c[1][1] + c[2][2]) - (c[0][1] + c[0][2] + c[1][2])) / 15.0 +
        (c[3][3] + c[4][4] + c[5][5]) / 5.0,
        1.0e-30);
    double s_inv[6][6]{};
    double kappa_reuss = 0.0;
    if (invert_6x6_host(c, s_inv)) {
        double sum_s = 0.0;
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) sum_s += s_inv[i][j];
        if (sum_s > 1.0e-30 && std::isfinite(sum_s)) {
            kappa_reuss = 1.0 / sum_s;
        }
    }
    if (!(kappa_reuss > 0.0)) {
        kappa_reuss = std::max(
            (c[0][0] + c[1][1] + c[2][2] + 2.0 * (c[0][1] + c[0][2] + c[1][2])) / 9.0,
            1.0e-30);
    }
    const double lam_try = kappa_reuss - (2.0 / 3.0) * mu_eff;
    double lam_split = std::max(0.5 * kappa_reuss, 1.0e-30);
    if (lam_try > 0.0) {
        double c_try[6][6];
        for (int i = 0; i < 6; ++i) {
            for (int j = 0; j < 6; ++j) {
                c_try[i][j] = c[i][j] - ((i < 3 && j < 3) ? lam_try : 0.0);
            }
        }
        if (min_eigenvalue_sym_6x6_host(c_try) >= 0.05 * mu_eff) {
            lam_split = lam_try;
        }
    }
    mat.mu_eff = mu_eff;
    mat.lambda_split = lam_split;
    mat.gamma_al = std::min(20.0 * mu_eff, lam_split);
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            const double tr_ij = (i < 3 && j < 3) ? 1.0 : 0.0;
            mat.c_red[i][j] = c[i][j] - lam_split * tr_ij;
            mat.c_al[i][j] = mat.c_red[i][j] + mat.gamma_al * tr_ij;
        }
    }
}

/* ── Host Virieux Topology Builder (1-to-1 with Task 7 StaggeredVirieuxGrid::build) ── */
struct BcSpec {
    uint32_t kind;
    uint32_t owner_mat;
    uint8_t faces[6];
    double vec[3];
    double z_p;
    double z_s;
};

void build_virieux_topology_host(
    ElastodynamicsDeviceWorkspace &ws,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const ElastodynamicsExtendedBinding *ext)
{
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t fx_nx = ws.fx_nx, fy_ny = ws.fy_ny, fz_nz = ws.fz_nz;
    const uint64_t n_cells = ws.n_cells;
    const double dx = ws.dx, dy = ws.dy, dz = ws.dz, vc = ws.vc;

    auto cell_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ny + iy) * nx + ix);
    };
    auto fx_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ny + iy) * fx_nx + ix);
    };
    auto fy_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * fy_ny + iy) * nx + ix);
    };
    auto fz_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ny + iy) * nx + ix);
    };

    /* Parse mechanical boundary conditions */
    std::vector<BcSpec> bcs;
    bcs.reserve(desc.boundary_condition_count);
    for (uint32_t i = 0; i < desc.boundary_condition_count; ++i) {
        const auto &b = desc.boundary_conditions[i];
        BcSpec spec{};
        spec.kind = (ext && ext->bc_kind_override) ? ext->bc_kind_override[i] : static_cast<uint32_t>(b.kind);
        spec.owner_mat = (ext && ext->bc_owner_material_id) ? ext->bc_owner_material_id[i] : 0u;
        if (ext && ext->bc_faces_mask) {
            for (int f = 0; f < 6; ++f) spec.faces[f] = ext->bc_faces_mask[i * 6u + f];
        } else if (b.face_id < 6u) {
            spec.faces[b.face_id] = 1u;
        }
        if (ext && ext->bc_vec_values) {
            spec.vec[0] = ext->bc_vec_values[i * 3u + 0u];
            spec.vec[1] = ext->bc_vec_values[i * 3u + 1u];
            spec.vec[2] = ext->bc_vec_values[i * 3u + 2u];
        } else {
            spec.vec[0] = b.prescribed_value[0];
            spec.vec[1] = b.prescribed_value[1];
            spec.vec[2] = b.prescribed_value[2];
        }
        if (ext && ext->bc_impedance_vals) {
            spec.z_p = ext->bc_impedance_vals[i * 2u + 0u];
            spec.z_s = ext->bc_impedance_vals[i * 2u + 1u];
        } else {
            spec.z_p = b.prescribed_value[0];
            spec.z_s = b.prescribed_value[1];
        }
        bcs.push_back(spec);
    }

    /* Helper: query boundary conditions on exterior face (axis in 0..2, sign in {-1, +1})
     * belonging to active cell c with material_id mat_id */
    auto eval_boundary_face_bc = [&](
        uint32_t axis, int8_t outward_sign, uint16_t mat_id,
        bool &is_dir_norm, double &u_dir_norm, double &t_norm_pa, double &z_norm_pa_s_m,
        bool &is_dir_tang, double u_dir_tang[3], double t_tang_pa[3], double &z_tang_pa_s_m)
    {
        is_dir_norm = false; u_dir_norm = 0.0; t_norm_pa = 0.0; z_norm_pa_s_m = 0.0;
        is_dir_tang = false;
        u_dir_tang[0] = u_dir_tang[1] = u_dir_tang[2] = 0.0;
        t_tang_pa[0] = t_tang_pa[1] = t_tang_pa[2] = 0.0;
        z_tang_pa_s_m = 0.0;

        const uint32_t face_code = axis * 2u + (outward_sign > 0 ? 1u : 0u);
        for (const auto &bc : bcs) {
            if (!bc.faces[face_code]) continue;
            if (bc.owner_mat != 0u && bc.owner_mat != static_cast<uint32_t>(mat_id)) continue;
            switch (bc.kind) {
                case FULLMAG_FDM_MECH_BC_CLAMPED:
                    is_dir_norm = true; u_dir_norm = 0.0;
                    is_dir_tang = true;
                    u_dir_tang[0] = u_dir_tang[1] = u_dir_tang[2] = 0.0;
                    break;
                case FULLMAG_FDM_MECH_BC_PRESCRIBED_DISP:
                    is_dir_norm = true; u_dir_norm = bc.vec[axis];
                    is_dir_tang = true;
                    u_dir_tang[0] = bc.vec[0];
                    u_dir_tang[1] = bc.vec[1];
                    u_dir_tang[2] = bc.vec[2];
                    break;
                case FULLMAG_FDM_MECH_BC_ROLLER_SYMMETRY:
                    is_dir_norm = true; u_dir_norm = 0.0;
                    break;
                case FULLMAG_FDM_MECH_BC_PRESCRIBED_TRACTION:
                    t_norm_pa += bc.vec[axis];
                    t_tang_pa[0] += bc.vec[0];
                    t_tang_pa[1] += bc.vec[1];
                    t_tang_pa[2] += bc.vec[2];
                    break;
                case FULLMAG_FDM_MECH_BC_LYSMER_KUHLEMEYER: {
                    double zp = bc.z_p;
                    double zs = bc.z_s;
                    if (zp <= 0.0 || zs <= 0.0) {
                        const auto &mat = ws.h_materials[mat_id];
                        const double c_nn = mat.c_voigt[axis][axis];
                        const uint32_t sh_a = (axis == 0) ? 5u : ((axis == 1) ? 5u : 4u);
                        const double c_ss = mat.c_voigt[sh_a][sh_a];
                        if (zp <= 0.0) zp = std::sqrt(std::max(mat.rho * c_nn, 0.0));
                        if (zs <= 0.0) zs = std::sqrt(std::max(mat.rho * c_ss, 0.0));
                    }
                    z_norm_pa_s_m += zp;
                    z_tang_pa_s_m += zs;
                    break;
                }
                default:
                    break;
            }
        }
    };

    /* Connected components via 6-neighbor BFS on active mechanical cells */
    std::vector<int32_t> cell_comp(n_cells, -1);
    int32_t n_comp = 0;
    std::queue<uint64_t> q;
    for (uint64_t start = 0; start < n_cells; ++start) {
        if (ws.h_material_id_mask[start] == 0u || cell_comp[start] >= 0) continue;
        const int32_t cid = n_comp++;
        cell_comp[start] = cid;
        q.push(start);
        while (!q.empty()) {
            const uint64_t cur = q.front(); q.pop();
            const uint32_t cx = static_cast<uint32_t>(cur % nx);
            const uint32_t cy = static_cast<uint32_t>((cur / nx) % ny);
            const uint32_t cz = static_cast<uint32_t>(cur / (static_cast<uint64_t>(nx) * ny));
            auto try_nbr = [&](uint32_t nx_, uint32_t ny_, uint32_t nz_) {
                const uint64_t nb = (static_cast<uint64_t>(nz_) * ny + ny_) * nx + nx_;
                if (ws.h_material_id_mask[nb] != 0u && cell_comp[nb] < 0) {
                    cell_comp[nb] = cid;
                    q.push(nb);
                }
            };
            if (cx > 0) try_nbr(cx - 1, cy, cz); else if (ws.periodic[0]) try_nbr(nx - 1, cy, cz);
            if (cx + 1 < nx) try_nbr(cx + 1, cy, cz); else if (ws.periodic[0]) try_nbr(0, cy, cz);
            if (cy > 0) try_nbr(cx, cy - 1, cz); else if (ws.periodic[1]) try_nbr(cx, ny - 1, cz);
            if (cy + 1 < ny) try_nbr(cx, cy + 1, cz); else if (ws.periodic[1]) try_nbr(cx, 0, cz);
            if (cz > 0) try_nbr(cx, cy, cz - 1); else if (ws.periodic[2]) try_nbr(cx, cy, nz - 1);
            if (cz + 1 < nz) try_nbr(cx, cy, cz + 1); else if (ws.periodic[2]) try_nbr(cx, cy, 0);
        }
    }

    /* Helper to build faces along axis in {0, 1, 2} */
    auto build_faces = [&](uint32_t axis, std::vector<DeviceFaceInfo> &faces_out,
                           const double *abl_arr, const double *static_force_arr)
    {
        const uint32_t fnx = (axis == 0u) ? fx_nx : nx;
        const uint32_t fny = (axis == 1u) ? fy_ny : ny;
        const uint32_t fnz = (axis == 2u) ? fz_nz : nz;
        const double area = vc / ((axis == 0u) ? dx : ((axis == 1u) ? dy : dz));
        faces_out.assign(static_cast<size_t>(fnx) * fny * fnz, DeviceFaceInfo{});

        for (uint32_t iz = 0; iz < fnz; ++iz) {
            for (uint32_t iy = 0; iy < fny; ++iy) {
                for (uint32_t ix = 0; ix < fnx; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * fny + iy) * fnx + ix;
                    int32_t cm = -1, cp = -1;
                    if (axis == 0u) {
                        if (ix > 0) cm = cell_idx(ix - 1, iy, iz);
                        else if (ws.periodic[0]) cm = cell_idx(nx - 1, iy, iz);
                        if (ix < nx) cp = cell_idx(ix, iy, iz);
                        else if (ws.periodic[0]) cp = cell_idx(0, iy, iz);
                    } else if (axis == 1u) {
                        if (iy > 0) cm = cell_idx(ix, iy - 1, iz);
                        else if (ws.periodic[1]) cm = cell_idx(ix, ny - 1, iz);
                        if (iy < ny) cp = cell_idx(ix, iy, iz);
                        else if (ws.periodic[1]) cp = cell_idx(ix, 0, iz);
                    } else {
                        if (iz > 0) cm = cell_idx(ix, iy, iz - 1);
                        else if (ws.periodic[2]) cm = cell_idx(ix, iy, nz - 1);
                        if (iz < nz) cp = cell_idx(ix, iy, iz);
                        else if (ws.periodic[2]) cp = cell_idx(ix, iy, 0);
                    }
                    const uint16_t mat_m = (cm >= 0) ? ws.h_material_id_mask[cm] : 0u;
                    const uint16_t mat_p = (cp >= 0) ? ws.h_material_id_mask[cp] : 0u;
                    if (mat_m == 0u) cm = -1;
                    if (mat_p == 0u) cp = -1;

                    DeviceFaceInfo info{};
                    info.c_minus = cm;
                    info.c_plus = cp;
                    info.dof_idx = -1;
                    info.comp_id = -1;
                    if (cm < 0 && cp < 0) {
                        info.active = 0u;
                        faces_out[f] = info;
                        continue;
                    }
                    info.active = 1u;
                    info.comp_id = (cm >= 0) ? cell_comp[cm] : cell_comp[cp];
                    if (cm >= 0 && cp >= 0) {
                        info.outward_sign = 0;
                        info.control_volume = vc;
                        const auto &mm = ws.h_materials[mat_m];
                        const auto &mp = ws.h_materials[mat_p];
                        info.mass = 0.5 * (mm.rho + mp.rho) * vc;
                        const double rho_sum = mm.rho + mp.rho;
                        const double damping_m = mm.rho * mm.alpha_m;
                        const double damping_p = mp.rho * mp.alpha_m;
                        info.rayleigh_damping = (damping_m + damping_p) / rho_sum;
                        info.thermal_mass_damping = ((mm.thermal_bath ? damping_m : 0.0) +
                                                     (mp.thermal_bath ? damping_p : 0.0)) / rho_sum;
                    } else {
                        const uint16_t mat_a = (cm >= 0) ? mat_m : mat_p;
                        info.outward_sign = (cm >= 0) ? int8_t{+1} : int8_t{-1};
                        info.control_volume = 0.5 * vc;
                        const auto &ma = ws.h_materials[mat_a];
                        info.mass = 0.5 * ma.rho * vc;
                        info.rayleigh_damping = ma.alpha_m;
                        info.thermal_mass_damping = ma.thermal_bath ? ma.alpha_m : 0.0;

                        bool is_dir_n = false, is_dir_t = false;
                        double u_dir_n = 0.0, t_n = 0.0, z_n = 0.0, z_t = 0.0;
                        double u_dir_t[3]{}, t_t[3]{};
                        eval_boundary_face_bc(
                            axis, info.outward_sign, mat_a,
                            is_dir_n, u_dir_n, t_n, z_n,
                            is_dir_t, u_dir_t, t_t, z_t);
                        info.is_dirichlet = is_dir_n ? 1u : 0u;
                        info.dirichlet_value = u_dir_n;
                        info.static_force_n += area * t_n;
                        info.impedance_normal += area * z_n;
                    }
                    if (ws.plane_stress_2d && axis == 2u) {
                        info.is_dirichlet = 1u;
                        info.dirichlet_value = 0.0;
                    }
                    if (abl_arr != nullptr) info.abl_damping = abl_arr[f];
                    if (static_force_arr != nullptr) info.static_force_n += static_force_arr[f];
                    if (info.active && !info.is_dirichlet && info.static_force_n != 0.0) {
                        ws.has_static_face_forces = true;
                    }
                    faces_out[f] = info;
                }
            }
        }
    };

    build_faces(0u, ws.h_faces_x,
                ext ? ext->abl_face_x : nullptr,
                ext ? ext->static_face_force_x : nullptr);
    build_faces(1u, ws.h_faces_y,
                ext ? ext->abl_face_y : nullptr,
                ext ? ext->static_face_force_y : nullptr);
    build_faces(2u, ws.h_faces_z,
                ext ? ext->abl_face_z : nullptr,
                ext ? ext->static_face_force_z : nullptr);

    /* Build 3 staggered edge families (Yz=0, Xz=1, Xy=2) matching Task 7 exactly */
    ws.h_ghost_edges.clear();
    for (uint8_t fam = 0u; fam < 3u; ++fam) {
        const uint32_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint32_t q = (fam == kEdgeXy) ? 1u : 2u;
        const uint32_t shear_v = (fam == kEdgeYz) ? 3u : ((fam == kEdgeXz) ? 4u : 5u);
        const uint32_t ex = (fam == kEdgeYz) ? nx : fx_nx;
        const uint32_t ey = (fam == kEdgeXz) ? ny : fy_ny;
        const uint32_t ez = (fam == kEdgeXy) ? nz : fz_nz;
        ws.edge_dims[fam][0] = ex;
        ws.edge_dims[fam][1] = ey;
        ws.edge_dims[fam][2] = ez;
        ws.n_edges[fam] = static_cast<uint64_t>(ex) * ey * ez;
        ws.h_edges[fam].assign(ws.n_edges[fam], DeviceEdgeInfo{});

        auto edge_flat = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            return static_cast<int32_t>((static_cast<uint64_t>(iz) * ey + iy) * ex + ix);
        };
        auto wrap_cell_idx = [&](int32_t cx, int32_t cy, int32_t cz) -> int32_t {
            if (cx < 0) { if (ws.periodic[0]) cx += static_cast<int32_t>(nx); else return -1; }
            if (cx >= static_cast<int32_t>(nx)) { if (ws.periodic[0]) cx -= static_cast<int32_t>(nx); else return -1; }
            if (cy < 0) { if (ws.periodic[1]) cy += static_cast<int32_t>(ny); else return -1; }
            if (cy >= static_cast<int32_t>(ny)) { if (ws.periodic[1]) cy -= static_cast<int32_t>(ny); else return -1; }
            if (cz < 0) { if (ws.periodic[2]) cz += static_cast<int32_t>(nz); else return -1; }
            if (cz >= static_cast<int32_t>(nz)) { if (ws.periodic[2]) cz -= static_cast<int32_t>(nz); else return -1; }
            const int32_t c = cell_idx(static_cast<uint32_t>(cx), static_cast<uint32_t>(cy), static_cast<uint32_t>(cz));
            return (ws.h_material_id_mask[c] != 0u) ? c : -1;
        };

        auto face_active = [&](uint32_t axis, int32_t f) -> bool {
            if (f < 0) return false;
            if (axis == 0u) return ws.h_faces_x[f].active != 0u;
            if (axis == 1u) return ws.h_faces_y[f].active != 0u;
            return ws.h_faces_z[f].active != 0u;
        };
        auto face_lookup = [&](uint32_t axis, int32_t x_, int32_t y_, int32_t z_) -> int32_t {
            const uint32_t fnx = (axis == 0u) ? fx_nx : nx;
            const uint32_t fny = (axis == 1u) ? fy_ny : ny;
            const uint32_t fnz = (axis == 2u) ? fz_nz : nz;
            if (x_ < 0) { if (ws.periodic[0]) x_ += static_cast<int32_t>(fnx); else return -1; }
            if (x_ >= static_cast<int32_t>(fnx)) { if (ws.periodic[0]) x_ -= static_cast<int32_t>(fnx); else return -1; }
            if (y_ < 0) { if (ws.periodic[1]) y_ += static_cast<int32_t>(fny); else return -1; }
            if (y_ >= static_cast<int32_t>(fny)) { if (ws.periodic[1]) y_ -= static_cast<int32_t>(fny); else return -1; }
            if (z_ < 0) { if (ws.periodic[2]) z_ += static_cast<int32_t>(fnz); else return -1; }
            if (z_ >= static_cast<int32_t>(fnz)) { if (ws.periodic[2]) z_ -= static_cast<int32_t>(fnz); else return -1; }
            int32_t f = -1;
            if (axis == 0u) f = fx_idx(x_, y_, z_);
            else if (axis == 1u) f = fy_idx(x_, y_, z_);
            else f = fz_idx(x_, y_, z_);
            return face_active(axis, f) ? f : -1;
        };

        const double area_q = vc / ((q == 0u) ? dx : ((q == 1u) ? dy : dz));
        const double area_p = vc / ((p == 0u) ? dx : ((p == 1u) ? dy : dz));

        for (uint32_t iz = 0; iz < ez; ++iz) {
            for (uint32_t iy = 0; iy < ey; ++iy) {
                for (uint32_t ix = 0; ix < ex; ++ix) {
                    const int32_t ei = edge_flat(ix, iy, iz);
                    DeviceEdgeInfo e{};
                    e.family = fam;
                    e.kind = kEdgeAir;
                    e.f_p_m = e.f_p_p = e.f_q_m = e.f_q_p = -1;
                    e.ghost_idx = -1;
                    e.opp_edge_idx = -1;
                    for (int k = 0; k < 4; ++k) { e.cells[k] = -1; e.opp_corner_cells[k] = -1; }

                    /* 4 incident cells around edge (ix, iy, iz) in (p, q) plane */
                    int32_t cand[4];
                    if (fam == kEdgeYz) {
                        cand[0] = wrap_cell_idx(ix, static_cast<int32_t>(iy) - 1, static_cast<int32_t>(iz) - 1);
                        cand[1] = wrap_cell_idx(ix, static_cast<int32_t>(iy),     static_cast<int32_t>(iz) - 1);
                        cand[2] = wrap_cell_idx(ix, static_cast<int32_t>(iy) - 1, static_cast<int32_t>(iz));
                        cand[3] = wrap_cell_idx(ix, static_cast<int32_t>(iy),     static_cast<int32_t>(iz));
                    } else if (fam == kEdgeXz) {
                        cand[0] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, iy, static_cast<int32_t>(iz) - 1);
                        cand[1] = wrap_cell_idx(static_cast<int32_t>(ix),     iy, static_cast<int32_t>(iz) - 1);
                        cand[2] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, iy, static_cast<int32_t>(iz));
                        cand[3] = wrap_cell_idx(static_cast<int32_t>(ix),     iy, static_cast<int32_t>(iz));
                    } else {
                        cand[0] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, static_cast<int32_t>(iy) - 1, iz);
                        cand[1] = wrap_cell_idx(static_cast<int32_t>(ix),     static_cast<int32_t>(iy) - 1, iz);
                        cand[2] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, static_cast<int32_t>(iy),     iz);
                        cand[3] = wrap_cell_idx(static_cast<int32_t>(ix),     static_cast<int32_t>(iy),     iz);
                    }
                    uint8_t n_mech = 0u;
                    for (int k = 0; k < 4; ++k) {
                        if (cand[k] >= 0) e.cells[n_mech++] = cand[k];
                    }
                    e.n_mech = n_mech;
                    if (n_mech == 0u) {
                        ws.h_edges[fam][ei] = e;
                        continue;
                    }
                    if (ws.plane_stress_2d && (fam == kEdgeYz || fam == kEdgeXz)) {
                        e.kind = kEdgeAir;
                        ws.h_edges[fam][ei] = e;
                        continue;
                    }

                    /* Harmonic c_eff and eta_eff across active incident cells */
                    double inv_c_sum = 0.0;
                    double eta_sum = 0.0;
                    double inv_eta_sum = 0.0;
                    bool all_visc = true;
                    for (uint8_t k = 0; k < n_mech; ++k) {
                        const auto &m = ws.h_materials[ws.h_material_id_mask[e.cells[k]]];
                        const double cs = (ws.plane_stress_2d && fam == kEdgeXy)
                                          ? m.ps2d_c_in_eff[2][2]
                                          : m.c_voigt[shear_v][shear_v];
                        const double es = (ws.plane_stress_2d && fam == kEdgeXy)
                                          ? m.ps2d_eta_in_eff[2][2]
                                          : m.eta_voigt[shear_v][shear_v];
                        inv_c_sum += 1.0 / std::max(cs, 1.0e-30);
                        eta_sum += es;
                        if (es > 0.0) inv_eta_sum += 1.0 / es;
                        else all_visc = false;
                    }
                    e.c_eff = static_cast<double>(n_mech) / inv_c_sum;
                    e.eta_eff = (all_visc && inv_eta_sum > 0.0)
                                ? (static_cast<double>(n_mech) / inv_eta_sum)
                                : (eta_sum / static_cast<double>(n_mech));
                    e.volume = 0.25 * static_cast<double>(n_mech) * vc;

                    /* Adjacent tangential velocity/displacement faces */
                    if (fam == kEdgeYz) {
                        e.f_p_m = face_lookup(1u, ix, iy, static_cast<int32_t>(iz) - 1);
                        e.f_p_p = face_lookup(1u, ix, iy, static_cast<int32_t>(iz));
                        e.f_q_m = face_lookup(2u, ix, static_cast<int32_t>(iy) - 1, iz);
                        e.f_q_p = face_lookup(2u, ix, static_cast<int32_t>(iy),     iz);
                    } else if (fam == kEdgeXz) {
                        e.f_p_m = face_lookup(0u, ix, iy, static_cast<int32_t>(iz) - 1);
                        e.f_p_p = face_lookup(0u, ix, iy, static_cast<int32_t>(iz));
                        e.f_q_m = face_lookup(2u, static_cast<int32_t>(ix) - 1, iy, iz);
                        e.f_q_p = face_lookup(2u, static_cast<int32_t>(ix),     iy, iz);
                    } else {
                        e.f_p_m = face_lookup(0u, ix, static_cast<int32_t>(iy) - 1, iz);
                        e.f_p_p = face_lookup(0u, ix, static_cast<int32_t>(iy),     iz);
                        e.f_q_m = face_lookup(1u, static_cast<int32_t>(ix) - 1, iy, iz);
                        e.f_q_p = face_lookup(1u, static_cast<int32_t>(ix),     iy, iz);
                    }

                    const bool has_g1 = (e.f_p_m >= 0 && e.f_p_p >= 0);
                    const bool has_g2 = (e.f_q_m >= 0 && e.f_q_p >= 0);

                    /* Determine boundary BCs on missing q-side (controls g1) & missing p-side (controls g2) */
                    bool q_is_dir = false;
                    if (!has_g1) {
                        e.sign_q = (e.f_p_m >= 0) ? int8_t{+1} : int8_t{-1};
                        int n_bc = 0;
                        double u_dp = 0.0, t_pq = 0.0, imp_p = 0.0;
                        for (uint8_t k = 0; k < n_mech; ++k) {
                            const uint16_t mid = ws.h_material_id_mask[e.cells[k]];
                            bool dn = false, dt = false;
                            double udn = 0.0, tn = 0.0, zn = 0.0, zt = 0.0;
                            double udt[3]{}, tt[3]{};
                            eval_boundary_face_bc(q, e.sign_q, mid, dn, udn, tn, zn, dt, udt, tt, zt);
                            if (dt) q_is_dir = true;
                            u_dp += udt[p];
                            t_pq += tt[p];
                            imp_p += 0.5 * area_q * zt;
                            ++n_bc;
                        }
                        if (n_bc > 0) {
                            e.u_dirichlet_p = u_dp / n_bc;
                            e.static_t_p_on_q = t_pq / n_bc;
                            e.impedance_p = imp_p / n_bc;
                        }
                    }
                    bool p_is_dir = false;
                    if (!has_g2) {
                        e.sign_p = (e.f_q_m >= 0) ? int8_t{+1} : int8_t{-1};
                        int n_bc = 0;
                        double u_dq = 0.0, t_qp = 0.0, imp_q = 0.0;
                        for (uint8_t k = 0; k < n_mech; ++k) {
                            const uint16_t mid = ws.h_material_id_mask[e.cells[k]];
                            bool dn = false, dt = false;
                            double udn = 0.0, tn = 0.0, zn = 0.0, zt = 0.0;
                            double udt[3]{}, tt[3]{};
                            eval_boundary_face_bc(p, e.sign_p, mid, dn, udn, tn, zn, dt, udt, tt, zt);
                            if (dt) p_is_dir = true;
                            u_dq += udt[q];
                            t_qp += tt[q];
                            imp_q += 0.5 * area_p * zt;
                            ++n_bc;
                        }
                        if (n_bc > 0) {
                            e.u_dirichlet_q = u_dq / n_bc;
                            e.static_t_q_on_p = t_qp / n_bc;
                            e.impedance_q = imp_q / n_bc;
                        }
                    }

                    if (has_g1 && has_g2) {
                        e.kind = kEdgeInterior;
                    } else if (!has_g1 && has_g2) {
                        e.kind = q_is_dir ? kEdgeDirichletQ : kEdgeGhostQ;
                    } else if (has_g1 && !has_g2) {
                        e.kind = p_is_dir ? kEdgeDirichletP : kEdgeGhostP;
                    } else {
                        if (q_is_dir && p_is_dir) e.kind = kEdgeCornerBothDirichlet;
                        else if (!q_is_dir && !p_is_dir) e.kind = kEdgeCornerBothFree;
                        else if (q_is_dir && !p_is_dir) e.kind = kEdgeGhostP;
                        else e.kind = kEdgeGhostQ;
                    }

                    if (e.kind == kEdgeGhostQ || e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree) {
                        e.ghost_idx = static_cast<int32_t>(ws.h_ghost_edges.size());
                        DeviceGhostEdgeRef gref{};
                        gref.family = fam;
                        gref.edge_idx = ei;
                        gref.primary_cell = e.cells[0];
                        gref.primary_mat = static_cast<int32_t>(ws.h_material_id_mask[e.cells[0]]);
                        gref.static_t_p_on_q = e.static_t_p_on_q;
                        gref.static_t_q_on_p = e.static_t_q_on_p;
                        if (gref.static_t_p_on_q != 0.0 || gref.static_t_q_on_p != 0.0) {
                            ws.has_static_tangential_loads = true;
                        }
                        ws.h_ghost_edges.push_back(gref);
                    }

                    if (e.kind == kEdgeCornerBothFree && n_mech == 1u) {
                        const uint64_t c0 = static_cast<uint64_t>(e.cells[0]);
                        const uint32_t cx = static_cast<uint32_t>(c0 % nx);
                        const uint32_t cy = static_cast<uint32_t>((c0 / nx) % ny);
                        const uint32_t cz = static_cast<uint32_t>(c0 / (static_cast<uint64_t>(nx) * ny));
                        uint32_t ox = cx, oy = cy, oz = cz;
                        if (fam == kEdgeYz) {
                            oy = (iy == cy) ? ((cy + 1u) % fy_ny) : cy;
                            oz = (iz == cz) ? ((cz + 1u) % fz_nz) : cz;
                        } else if (fam == kEdgeXz) {
                            ox = (ix == cx) ? ((cx + 1u) % fx_nx) : cx;
                            oz = (iz == cz) ? ((cz + 1u) % fz_nz) : cz;
                        } else {
                            ox = (ix == cx) ? ((cx + 1u) % fx_nx) : cx;
                            oy = (iy == cy) ? ((cy + 1u) % fy_ny) : cy;
                        }
                        e.opp_edge_idx = edge_flat(ox, oy, oz);
                    }

                    ws.h_edges[fam][ei] = e;
                }
            }
        }

        /* Inverse adjoint links (`opp_corner_cells`) for Theorem 1.1 corner rotation transpose */
        for (uint64_t ei = 0; ei < ws.n_edges[fam]; ++ei) {
            const auto &e = ws.h_edges[fam][ei];
            if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                auto &target = ws.h_edges[fam][e.opp_edge_idx];
                if (target.opp_corner_count < 4u) {
                    target.opp_corner_cells[target.opp_corner_count++] = e.cells[0];
                }
            }
        }

        /* Wire Lysmer-Kuhlemeyer shear impedances onto adjacent tangential faces */
        for (uint64_t ei = 0; ei < ws.n_edges[fam]; ++ei) {
            const auto &e = ws.h_edges[fam][ei];
            if (e.impedance_p > 0.0 && (e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree)) {
                const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                if (fp_in >= 0) {
                    if (p == 0u) ws.h_faces_x[fp_in].impedance_normal += e.impedance_p;
                    else if (p == 1u) ws.h_faces_y[fp_in].impedance_normal += e.impedance_p;
                    else ws.h_faces_z[fp_in].impedance_normal += e.impedance_p;
                }
            }
            if (e.impedance_q > 0.0 && (e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree)) {
                const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                if (fq_in >= 0) {
                    if (q == 0u) ws.h_faces_x[fq_in].impedance_normal += e.impedance_q;
                    else if (q == 1u) ws.h_faces_y[fq_in].impedance_normal += e.impedance_q;
                    else ws.h_faces_z[fq_in].impedance_normal += e.impedance_q;
                }
            }
        }
    }
    ws.n_ghost = static_cast<uint32_t>(ws.h_ghost_edges.size());

    /* Assign contiguous DOF indices for all active non-Dirichlet faces */
    ws.h_dof_axis.clear();
    ws.h_dof_face_idx.clear();
    auto assign_dofs = [&](uint8_t axis, std::vector<DeviceFaceInfo> &faces) {
        for (size_t f = 0; f < faces.size(); ++f) {
            if (faces[f].active && !faces[f].is_dirichlet) {
                faces[f].dof_idx = static_cast<int32_t>(ws.h_dof_axis.size());
                ws.h_dof_axis.push_back(axis);
                ws.h_dof_face_idx.push_back(static_cast<int32_t>(f));
            }
        }
    };
    assign_dofs(0u, ws.h_faces_x);
    assign_dofs(1u, ws.h_faces_y);
    assign_dofs(2u, ws.h_faces_z);
    ws.n_dof = static_cast<uint32_t>(ws.h_dof_axis.size());
}

/* ── Device Kernels for Push/Pull, H_mel, Energies, and Observables ── */

template <typename Scalar>
__global__ void push_single_grid_m_to_mech_kernel(
    const Scalar *__restrict__ mx,
    const Scalar *__restrict__ my,
    const Scalar *__restrict__ mz,
    const uint8_t *__restrict__ active_mask,
    int has_active_mask,
    uint32_t mag_nx, uint32_t mag_ny, uint32_t mag_nz,
    uint32_t ox, uint32_t oy, uint32_t oz,
    uint32_t mech_nx, uint32_t mech_ny, uint32_t mech_nz,
    double *__restrict__ m_mech_out)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(mech_nx) * mech_ny * mech_nz;
    if (c >= n_cells) return;

    const uint32_t ix = static_cast<uint32_t>(c % mech_nx);
    const uint32_t iy = static_cast<uint32_t>((c / mech_nx) % mech_ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(mech_nx) * mech_ny));
    double vx = 0.0, vy = 0.0, vz = 0.0;
    if (ix >= ox && iy >= oy && iz >= oz) {
        const uint32_t lx = ix - ox, ly = iy - oy, lz = iz - oz;
        if (lx < mag_nx && ly < mag_ny && lz < mag_nz) {
            const uint64_t mi = (static_cast<uint64_t>(lz) * mag_ny + ly) * mag_nx + lx;
            if (!has_active_mask || active_mask[mi] != 0u) {
                vx = static_cast<double>(mx[mi]);
                vy = static_cast<double>(my[mi]);
                vz = static_cast<double>(mz[mi]);
            }
        }
    }
    m_mech_out[3u * c + 0u] = vx;
    m_mech_out[3u * c + 1u] = vy;
    m_mech_out[3u * c + 2u] = vz;
}



/* Lightweight cell Voigt strain kernel used before piezo Gauss solve in observable pass */
__global__ void compute_cell_eps_for_piezo_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ edge_eps_yz,
    const double *__restrict__ edge_eps_xz,
    const double *__restrict__ edge_eps_xy,
    bool plane_stress_2d,
    double *__restrict__ cell_eps_voigt)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(dims.nx) * dims.ny * dims.nz;
    if (c >= n_cells) return;
    if (mat_mask[c] == 0u) {
        for (int k = 0; k < 6; ++k) cell_eps_voigt[6u * c + k] = 0.0;
        return;
    }
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    const double exx = (ux[dims.idx_fx_xyz(ixp, iy, iz)] - ux[dims.idx_fx_xyz(ix, iy, iz)]) * dims.inv_dx;
    const double eyy = (uy[dims.idx_fy_xyz(ix, iyp, iz)] - uy[dims.idx_fy_xyz(ix, iy, iz)]) * dims.inv_dy;
    const double ezz = plane_stress_2d
        ? 0.0
        : ((uz[dims.idx_fz_xyz(ix, iy, izp)] - uz[dims.idx_fz_xyz(ix, iy, iz)]) * dims.inv_dz);

    const uint32_t ey_yz = dims.fy_ny;
    const uint32_t ex_xz = dims.fx_nx;
    const uint32_t ex_xy = dims.fx_nx, ey_xy = dims.fy_ny;
    auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t {
        return (static_cast<uint64_t>(z_) * ey_yz + y_) * dims.nx + ix;
    };
    auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t {
        return (static_cast<uint64_t>(z_) * dims.ny + iy) * ex_xz + x_;
    };
    auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t {
        return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_;
    };
    double eps_yz_avg = 0.0, eps_xz_avg = 0.0, eps_xy_avg = 0.0;
    if (!plane_stress_2d) {
        eps_yz_avg = 0.25 * (edge_eps_yz[e_yz(iy, iz)] + edge_eps_yz[e_yz(iyp, iz)] +
                             edge_eps_yz[e_yz(iy, izp)] + edge_eps_yz[e_yz(iyp, izp)]);
        eps_xz_avg = 0.25 * (edge_eps_xz[e_xz(ix, iz)] + edge_eps_xz[e_xz(ixp, iz)] +
                             edge_eps_xz[e_xz(ix, izp)] + edge_eps_xz[e_xz(ixp, izp)]);
    }
    eps_xy_avg = 0.25 * (edge_eps_xy[e_xy(ix, iy)] + edge_eps_xy[e_xy(ixp, iy)] +
                         edge_eps_xy[e_xy(ix, iyp)] + edge_eps_xy[e_xy(ixp, iyp)]);
    cell_eps_voigt[6u * c + 0u] = exx;
    cell_eps_voigt[6u * c + 1u] = eyy;
    cell_eps_voigt[6u * c + 2u] = ezz;
    cell_eps_voigt[6u * c + 3u] = 2.0 * eps_yz_avg;
    cell_eps_voigt[6u * c + 4u] = 2.0 * eps_xz_avg;
    cell_eps_voigt[6u * c + 5u] = 2.0 * eps_xy_avg;
}

/* Compute exact cell-centered strains, stresses, H_mel_mech, and energy densities */
__global__ void compute_cell_h_mel_and_energies_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ vx,
    const double *__restrict__ vy,
    const double *__restrict__ vz,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ edge_eps_yz,
    const double *__restrict__ edge_eps_xz,
    const double *__restrict__ edge_eps_xy,
    const double *__restrict__ edge_omega_yz,
    const double *__restrict__ edge_omega_xz,
    const double *__restrict__ edge_omega_xy,
    const DeviceEdgeInfo *__restrict__ edges_yz,
    const DeviceEdgeInfo *__restrict__ edges_xz,
    const DeviceEdgeInfo *__restrict__ edges_xy,
    const double *__restrict__ m_mech, MagneticQuadrature quadrature,
    const double *rate, const double *rate_yz, const double *rate_xz, const double *rate_xy,
    const double *__restrict__ cell_drive_stress,
    const double *__restrict__ static_cell_stress,
    bool plane_stress_2d,
    const double *__restrict__ cell_pressure,
    double *__restrict__ cell_eps_voigt,
    double *__restrict__ cell_sigma_voigt,
    double *__restrict__ cell_sigma_rot,
    double *__restrict__ cell_h_mel_mech,
    double *__restrict__ cell_eden_el,
    double *__restrict__ cell_eden_mel,
    double *__restrict__ cell_eden_kin,
    double *__restrict__ energy_reduce,
    const double *__restrict__ cell_sigma_piezo = nullptr)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(dims.nx) * dims.ny * dims.nz;
    if (c >= n_cells) return;

    const uint16_t mid = mat_mask[c];
    if (mid == 0u) {
        for (int k = 0; k < 6; ++k) {
            cell_eps_voigt[6u * c + k] = 0.0;
            cell_sigma_voigt[6u * c + k] = 0.0;
        }
        cell_sigma_rot[3u * c + 0u] = 0.0;
        cell_sigma_rot[3u * c + 1u] = 0.0;
        cell_sigma_rot[3u * c + 2u] = 0.0;
        for (uint64_t k = quadrature.begin(c); k < quadrature.end(c); ++k)
            for (int j = 0; j < 3; ++j) cell_h_mel_mech[3*k+j] = 0.0;
        cell_eden_el[c] = 0.0;
        cell_eden_mel[c] = 0.0;
        cell_eden_kin[c] = 0.0;
        return;
    }

    const auto &mat = materials[mid];
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    const double uxm = ux[dims.idx_fx_xyz(ix,  iy,  iz)];
    const double uxp = ux[dims.idx_fx_xyz(ixp, iy,  iz)];
    const double uym = uy[dims.idx_fy_xyz(ix,  iy,  iz)];
    const double uyp = uy[dims.idx_fy_xyz(ix,  iyp, iz)];
    const double uzm = uz[dims.idx_fz_xyz(ix,  iy,  iz)];
    const double uzp = uz[dims.idx_fz_xyz(ix,  iy,  izp)];

    const double exx = (uxp - uxm) * dims.inv_dx;
    const double eyy = (uyp - uym) * dims.inv_dy;
    const double ezz = plane_stress_2d ? 0.0 : ((uzp - uzm) * dims.inv_dz);

    /* Average 4 surrounding edges for each shear family (Yz, Xz, Xy) */
    const uint32_t ey_yz = dims.fy_ny, ez_yz = dims.fz_nz;
    const uint32_t ex_xz = dims.fx_nx, ez_xz = dims.fz_nz;
    const uint32_t ex_xy = dims.fx_nx, ey_xy = dims.fy_ny;

    auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t {
        return (static_cast<uint64_t>(z_) * ey_yz + y_) * dims.nx + ix;
    };
    auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t {
        return (static_cast<uint64_t>(z_) * dims.ny + iy) * ex_xz + x_;
    };
    auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t {
        return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_;
    };

    double eps_yz_avg = 0.0, eps_xz_avg = 0.0, eps_xy_avg = 0.0;
    double om_yz_avg = 0.0, om_xz_avg = 0.0, om_xy_avg = 0.0;
    double e_el_edge_share = 0.0;
    double viscous_edge_shear[3]{};

    if (!plane_stress_2d) {
        const uint64_t yz_ids[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
        for (int k = 0; k < 4; ++k) {
            const double ep = edge_eps_yz[yz_ids[k]];
            eps_yz_avg += 0.25 * ep;
            om_yz_avg  += 0.25 * edge_omega_yz[yz_ids[k]];
            e_el_edge_share += 0.5 * edges_yz[yz_ids[k]].c_eff * (2.0 * ep) * (2.0 * ep) * 0.25;
            if (mat.has_kv) viscous_edge_shear[0] += 0.5 * edges_yz[yz_ids[k]].eta_eff * rate_yz[yz_ids[k]];
        }
        const uint64_t xz_ids[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
        for (int k = 0; k < 4; ++k) {
            const double ep = edge_eps_xz[xz_ids[k]];
            eps_xz_avg += 0.25 * ep;
            om_xz_avg  += 0.25 * edge_omega_xz[xz_ids[k]];
            e_el_edge_share += 0.5 * edges_xz[xz_ids[k]].c_eff * (2.0 * ep) * (2.0 * ep) * 0.25;
            if (mat.has_kv) viscous_edge_shear[1] += 0.5 * edges_xz[xz_ids[k]].eta_eff * rate_xz[xz_ids[k]];
        }
    }
    const uint64_t xy_ids[4] = {e_xy(ix, iy), e_xy(ixp, iy), e_xy(ix, iyp), e_xy(ixp, iyp)};
    for (int k = 0; k < 4; ++k) {
        const double ep = edge_eps_xy[xy_ids[k]];
        eps_xy_avg += 0.25 * ep;
        om_xy_avg  += 0.25 * edge_omega_xy[xy_ids[k]];
        e_el_edge_share += 0.5 * edges_xy[xy_ids[k]].c_eff * (2.0 * ep) * (2.0 * ep) * 0.25;
        if (mat.has_kv) viscous_edge_shear[2] += 0.5 * edges_xy[xy_ids[k]].eta_eff * rate_xy[xy_ids[k]];
    }

    double e_v[6] = {exx, eyy, ezz, 2.0 * eps_yz_avg, 2.0 * eps_xz_avg, 2.0 * eps_xy_avg};

    /* PlaneStress2D exact out-of-plane recovery for full 6-component strain/stress */
    if (plane_stress_2d) {
        double sig_mel_tmp[6]{};
        magnetic_cell_stress(mat, quadrature, c, m_mech, sig_mel_tmp);
        const double e_in[3] = {e_v[0], e_v[1], e_v[5]};
        static constexpr int oo_idx[3] = {2, 3, 4};
        double rhs[3]{};
        for (int i = 0; i < 3; ++i) {
            double s = -sig_mel_tmp[oo_idx[i]];
            if (cell_drive_stress) s -= cell_drive_stress[6*c + oo_idx[i]];
            if (static_cell_stress) s -= static_cell_stress[6u * c + oo_idx[i]];
            if (cell_sigma_piezo) s -= cell_sigma_piezo[6u * c + oo_idx[i]];
            for (int j = 0; j < 3; ++j) s -= mat.ps2d_c_io[j][i] * e_in[j];
            rhs[i] = s;
        }
        for (int i = 0; i < 3; ++i) {
            double val = 0.0;
            for (int j = 0; j < 3; ++j) val += mat.ps2d_c_oo_inv[i][j] * rhs[j];
            e_v[oo_idx[i]] = val;
        }
    }

    for (int k = 0; k < 6; ++k) cell_eps_voigt[6u * c + k] = e_v[k];

    const double omega[3] = {om_yz_avg, om_xz_avg, om_xy_avg};
    const auto magnetic = evaluate_magnetic_cell(mat, quadrature, c, m_mech, e_v, omega, cell_h_mel_mech);
    double sig_mel[6];
    for (int j = 0; j < 6; ++j) sig_mel[j] = magnetic.stress[j];
    double sig_rot_total[3] = {
        magnetic.rotation_stress[0],
        magnetic.rotation_stress[1],
        magnetic.rotation_stress[2],
    };
    double eden_mel = magnetic.energy;
    if (mat.include_shape_rotation) {
        double e_shape = 0.0, sig_shape_sym[6]{}, sig_shape_rot[3]{};
        eval_shape_rotation_cell_device(
            mat, quadrature, c, m_mech, e_v, omega, false,
            e_shape, sig_shape_sym, sig_shape_rot, cell_h_mel_mech);
        eden_mel += e_shape;
        for (int j = 0; j < 6; ++j) sig_mel[j] += sig_shape_sym[j];
        for (int j = 0; j < 3; ++j) sig_rot_total[j] += sig_shape_rot[j];
    }
    for (int j = 0; j < 3; ++j) cell_sigma_rot[3*c + j] = sig_rot_total[j];

    /* Full symmetric Cauchy stress sigma = C_h * e + sigma_mel + static_stress
     * (or oscillation-free C_red * e - p_c * m_tr + ... when mixed u-p pressure is active). */
    const double th = theta_cell[c];
    const bool use_p = (!plane_stress_2d && cell_pressure != nullptr);
    const double p_c = use_p ? cell_pressure[c] : 0.0;
    for (int i = 0; i < 6; ++i) {
        double s = sig_mel[i] + (static_cell_stress ? static_cell_stress[6u*c+i] : 0.0)
                                  + (cell_drive_stress ? cell_drive_stress[6u*c+i] : 0.0)
                                  + (cell_sigma_piezo ? cell_sigma_piezo[6u*c+i] : 0.0);
        if (use_p && i < 3) s -= p_c;
        for (int j = 0; j < 6; ++j) {
            const bool is_ortho = (i < 3 && j < 3) || (i >= 3 && i == j);
            const double cij = is_ortho
                ? ((use_p && i < 3 && j < 3) ? mat.c_red[i][j] : mat.c_voigt[i][j])
                : (th * mat.delta_c_anis[i][j]);
            s += cij * e_v[j];
        }
        cell_sigma_voigt[6u * c + i] = s + snapshot_viscous_stress(mat, plane_stress_2d, i, th,
            mat.has_kv ? rate + 6u*c : nullptr, viscous_edge_shear);
    }

    /* Exact discrete elastic energy density matching discrete stiffness K_h:
     *   0.5 * e_norm^T C_nn e_norm + edge_shear_energy + 0.5 * theta_c * e^T DeltaC_anis e
     *   (or 0.5 * e_norm^T C_red_nn e_norm + 0.5 * p_c^2 / lambda_split + ... in mixed u-p). */
    double e_el_norm = 0.0;
    if (plane_stress_2d) {
        const double ea[3] = {e_v[0], e_v[1], e_v[5]};
        const auto &ce = mat.ps2d_c_in_eff;
        const double planar = ea[0]*(ce[0][0]*ea[0] + ce[0][1]*ea[1])
                            + ea[1]*(ce[1][0]*ea[0] + ce[1][1]*ea[1])
                            + 2.0*th*ea[2]*(ce[2][0]*ea[0] + ce[2][1]*ea[1]);
        double pb[3];
        for (int j = 0; j < 3; ++j) {
            pb[j] = sig_mel[j+2];
            if (static_cell_stress) pb[j] += static_cell_stress[6*c+j+2];
            if (cell_drive_stress) pb[j] += cell_drive_stress[6*c+j+2];
            if (cell_sigma_piezo) pb[j] += cell_sigma_piezo[6u*c+j+2];
        }
        double recovered = 0.0;
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) recovered += pb[i]*mat.ps2d_c_oo_inv[i][j]*pb[j];
        e_el_norm = 0.5*(planar + recovered) + e_el_edge_share;
    } else if (use_p) {
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                e_el_norm += 0.5 * e_v[i] * mat.c_red[i][j] * e_v[j];
        if (mat.lambda_split > 0.0) {
            e_el_norm += 0.5 * (p_c * p_c) / mat.lambda_split;
        }
        double e_anis = 0.0;
        if (mat.has_aniso_coupling) {
            for (int i = 0; i < 6; ++i)
                for (int j = 0; j < 6; ++j)
                    e_anis += 0.5 * th * e_v[i] * mat.delta_c_anis[i][j] * e_v[j];
        }
        e_el_norm += e_el_edge_share + e_anis;
    } else {
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j)
                e_el_norm += 0.5 * e_v[i] * mat.c_voigt[i][j] * e_v[j];
        double e_anis = 0.0;
        if (mat.has_aniso_coupling) {
            for (int i = 0; i < 6; ++i)
                for (int j = 0; j < 6; ++j)
                    e_anis += 0.5 * th * e_v[i] * mat.delta_c_anis[i][j] * e_v[j];
        }
        e_el_norm += e_el_edge_share + e_anis;
    }

    /* Kinetic energy density averaged from cell's 6 faces (matching exact lumped face masses) */
    const double vxm = vx[dims.idx_fx_xyz(ix,  iy,  iz)];
    const double vxp = vx[dims.idx_fx_xyz(ixp, iy,  iz)];
    const double vym = vy[dims.idx_fy_xyz(ix,  iy,  iz)];
    const double vyp = vy[dims.idx_fy_xyz(ix,  iyp, iz)];
    const double vzm = plane_stress_2d ? 0.0 : vz[dims.idx_fz_xyz(ix, iy, iz)];
    const double vzp = plane_stress_2d ? 0.0 : vz[dims.idx_fz_xyz(ix, iy, izp)];
    const double eden_kin = 0.25 * mat.rho * (vxm*vxm + vxp*vxp + vym*vym + vyp*vyp + vzm*vzm + vzp*vzp);

    cell_eden_el[c] = e_el_norm;
    cell_eden_mel[c] = eden_mel;
    cell_eden_kin[c] = eden_kin;
    (void)energy_reduce;
}

/* Strictly deterministic ordered energy & observable max reduction
 * (zero atomicAdd ULP drift -> bitwise P0.1!) */
__global__ void reduce_mech_energies_deterministic_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ cell_eps_voigt,
    bool plane_stress_2d,
    const double *__restrict__ cell_eden_el,
    const double *__restrict__ cell_eden_kin,
    const double *__restrict__ cell_eden_mel,
    uint64_t n_cells,
    double vc,
    double *__restrict__ energy_reduce,
    const double *__restrict__ piezo_reduce)
{
    __shared__ double s_el[256];
    __shared__ double s_kin[256];
    __shared__ double s_mel[256];
    __shared__ double s_max_u[256];
    __shared__ double s_max_e[256];
    const uint32_t tid = threadIdx.x;
    double l_el = 0.0, l_kin = 0.0, l_mel = 0.0;
    double l_max_u = 0.0, l_max_e = 0.0;
    for (uint64_t c = tid; c < n_cells; c += 256u) {
        l_el  += cell_eden_el[c];
        l_kin += cell_eden_kin[c];
        l_mel += cell_eden_mel[c];
        if (mat_mask[c] != 0u) {
            const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
            const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
            const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
            const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
            const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);
            const double uxc = 0.5 * (ux[dims.idx_fx_xyz(ix, iy, iz)] + ux[dims.idx_fx_xyz(ixp, iy, iz)]);
            const double uyc = 0.5 * (uy[dims.idx_fy_xyz(ix, iy, iz)] + uy[dims.idx_fy_xyz(ix, iyp, iz)]);
            const double uzc = plane_stress_2d ? 0.0
                : 0.5 * (uz[dims.idx_fz_xyz(ix, iy, iz)] + uz[dims.idx_fz_xyz(ix, iy, izp)]);
            const double umag = sqrt(uxc * uxc + uyc * uyc + uzc * uzc);
            if (umag > l_max_u) l_max_u = umag;
            const double e0 = fabs(cell_eps_voigt[6u * c + 0u]);
            const double e1 = fabs(cell_eps_voigt[6u * c + 1u]);
            const double e2 = fabs(cell_eps_voigt[6u * c + 2u]);
            const double e3 = 0.5 * fabs(cell_eps_voigt[6u * c + 3u]);
            const double e4 = 0.5 * fabs(cell_eps_voigt[6u * c + 4u]);
            const double e5 = 0.5 * fabs(cell_eps_voigt[6u * c + 5u]);
            double em = fmax(fmax(e0, e1), e2);
            em = fmax(em, fmax(fmax(e3, e4), e5));
            if (em > l_max_e) l_max_e = em;
        }
    }
    s_el[tid] = l_el;
    s_kin[tid] = l_kin;
    s_mel[tid] = l_mel;
    s_max_u[tid] = l_max_u;
    s_max_e[tid] = l_max_e;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (tid < s) {
            s_el[tid]  += s_el[tid + s];
            s_kin[tid] += s_kin[tid + s];
            s_mel[tid] += s_mel[tid + s];
            s_max_u[tid] = fmax(s_max_u[tid], s_max_u[tid + s]);
            s_max_e[tid] = fmax(s_max_e[tid], s_max_e[tid + s]);
        }
        __syncthreads();
    }
    if (tid == 0u) {
        energy_reduce[0] = s_el[0] * vc;
        energy_reduce[1] = s_kin[0] * vc;
        energy_reduce[2] = s_mel[0] * vc;
        energy_reduce[3] = s_max_u[0];
        energy_reduce[4] = s_max_e[0];
        if (piezo_reduce != nullptr) {
            // Same Gauss solution and sign convention as elasto_get_piezo_scalars.
            energy_reduce[7] = energy_reduce[0] + piezo_reduce[1] - piezo_reduce[0];
        }
    }
}

__device__ inline void store_load_sum(double value, double *out)
{
    const unsigned tid = threadIdx.x;
    __shared__ double block[256];
    block[tid] = value;
    __syncthreads();
    for (unsigned stride = 128; stride; stride >>= 1) {
        if (tid < stride) block[tid] += block[tid + stride];
        __syncthreads();
    }
    if (tid == 0) out[blockIdx.x] = block[0];
}

struct StaticLoadCoordinates {
    const uint32_t *face_to_split[3];
    const uint32_t *edge_to_slip[3];
    const DeviceSchoenbergEdgeSlip *slips;
    const double *u_plus;
    const double *ghost;
    const DeviceDriveFaceEntry *drive_faces;
    uint32_t drive_face_count;
    const double *drive_factors;
    const double *drive_stress;
    const double *drive_traction;
    const DevicePiezoCellData *electric_cells;
    const DevicePiezoMaterial *electric_materials;
    const double *phi;
    const double *floating_charges;
    uint32_t electric_cell_count;
    uint32_t electrode_count;
    bool v22;
    bool plane_stress;
};

// Use the same free face coordinates and ghost-edge areas as the force
// operator. Stress entries are already -T and the strain uses engineering
// shears. The acoustic drive is held at the solve time. Impedance and
// damping are not conservative loads.
__global__ void reduce_quasistatic_load_potential(
    PaddedGridDims dims, PaddedFaceFieldFp64 u,
    uint64_t n_cells, const uint16_t *mat_mask, const double *static_stress, const double *strain,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    uint64_t n_fx, uint64_t n_fy, uint64_t n_fz,
    const DeviceEdgeInfo *yz, const DeviceEdgeInfo *xz, const DeviceEdgeInfo *xy,
    const DeviceGhostEdgeRef *ghost, uint32_t n_ghost, StaticLoadCoordinates coords, double *out)
{
    const unsigned tid = threadIdx.x;
    const uint64_t first = blockIdx.x * blockDim.x + tid;
    const uint64_t stride = blockDim.x * gridDim.x;
    double value = 0.0;
    if (static_stress || coords.drive_stress) {
        double density_sum = 0.0;
        for (uint64_t c = first; c < n_cells; c += stride) {
            if (mat_mask[c] == 0u) continue;
            for (unsigned j = 0; j < 6; ++j) {
                const uint64_t i = 6u * c + j;
                const double applied = (static_stress ? static_stress[i] : 0.0)
                    + (coords.drive_stress ? coords.drive_stress[i] : 0.0);
                density_sum += applied * strain[i];
            }
        }
        value = dims.vc * density_sum;
    }
    // In the electric enthalpy convention, a prescribed free charge
    // enters the stationary functional with the sign of the Gauss RHS.
    for (uint64_t i = first; i < coords.electric_cell_count; i += stride) {
        const auto &cell = coords.electric_cells[i];
        const double rho = coords.electric_materials[cell.mat_id].free_charge_density;
        value += dims.vc * rho * coords.phi[cell.phi_dof];
    }
    for (uint64_t i = first; i < coords.electrode_count; i += stride) {
        value += coords.floating_charges[i] * coords.phi[coords.electric_cell_count + i];
    }
    auto subtract_work = [&](unsigned axis, int32_t i, double force, bool allow_split) {
        if (force == 0.0 || i < 0 || (coords.plane_stress && axis == 2)) return;
        const auto &face = (axis == 0 ? fx : (axis == 1 ? fy : fz))[i];
        if (!face.active || face.is_dirichlet) return;
        double displacement = dims.read_u(axis, i, u.x, u.y, u.z);
        const auto *map = coords.face_to_split[axis];
        if (allow_split && map && map[i] != UINT32_MAX) {
            displacement = 0.5 * (displacement + coords.u_plus[map[i]]);
        }
        value -= force * displacement;
    };
    for (uint64_t i = first; i < n_fx; i += stride) subtract_work(0, i, fx[i].static_force_n, true);
    for (uint64_t i = first; i < n_fy; i += stride) subtract_work(1, i, fy[i].static_force_n, true);
    for (uint64_t i = first; i < n_fz; i += stride) subtract_work(2, i, fz[i].static_force_n, true);
    // The drive kernel adds sparse boundary forces only to the base faces.
    for (uint64_t i = first; i < coords.drive_face_count; i += stride) {
        const auto &entry = coords.drive_faces[i];
        const auto *factor = coords.drive_factors + 2u * entry.drive_idx;
        subtract_work(entry.axis, entry.face_idx,
                      factor[0] * entry.re_force_n + factor[1] * entry.im_force_n, false);
    }
    for (uint64_t i = first; i < n_ghost; i += stride) {
        const auto &g = ghost[i];
        const auto &e = (g.family == kEdgeYz ? yz : (g.family == kEdgeXy ? xy : xz))[g.edge_idx];
        const unsigned p = (g.family == kEdgeYz) ? 1u : 0u;
        const unsigned q = (g.family == kEdgeXy) ? 1u : 2u;
        const double tp = e.static_t_p_on_q + (coords.drive_traction ? coords.drive_traction[2 * i] : 0.0);
        const double tq = e.static_t_q_on_p + (coords.drive_traction ? coords.drive_traction[2 * i + 1] : 0.0);
        if (tp == 0.0 && tq == 0.0) continue;
        const auto *map = coords.edge_to_slip[g.family];
        const uint32_t slip = map ? map[g.edge_idx] : UINT32_MAX;
        const bool split_p = slip == UINT32_MAX || coords.slips[slip].normal_is_q == 0u;
        const bool split_q = slip == UINT32_MAX || coords.slips[slip].normal_is_q != 0u;
        // Linear single-wall closures store tensor shear. Reconstruct the
        // actual wall gradient, including the derivative along the wall.
        // V22 and two-free-wall corners already store a common wall gradient.
        double wall_gradient = coords.ghost[i];
        if (!coords.v22 && e.kind != kEdgeCornerBothFree) {
            double g1 = 0.0, g2 = 0.0;
            edge_known_gammas_device(e, dims, u.x, u.y, u.z, false, g1, g2);
            wall_gradient = 2.0 * wall_gradient - (e.kind == kEdgeGhostQ ? g2 : g1);
        }
        const double ghost_work = e.volume * wall_gradient;
        if (e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree) {
            const double area = 2.0 * e.volume * (q == 1 ? dims.inv_dy : dims.inv_dz);
            subtract_work(p, e.f_p_m >= 0 ? e.f_p_m : e.f_p_p, area * tp, split_p);
            value -= ghost_work * e.sign_q * tp;
        }
        if (e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree) {
            const double area = 2.0 * e.volume * (p == 0 ? dims.inv_dx : dims.inv_dy);
            subtract_work(q, e.f_q_m >= 0 ? e.f_q_m : e.f_q_p, area * tq, split_q);
            value -= ghost_work * e.sign_p * tq;
        }
    }
    store_load_sum(value, out);
}

__global__ void finish_quasistatic_load_potential(const double *partial, unsigned count, double *out)
{
    double value = 0.0;
    for (unsigned i = threadIdx.x; i < count; i += blockDim.x) value += partial[i];
    store_load_sum(value, out);
}

/* Pull H_mel from mech grid -> single magnetic grid */
template <typename Scalar>
__global__ void pull_single_grid_h_mel_kernel(
    const double *__restrict__ cell_h_mel_mech,
    const uint8_t *__restrict__ active_mask,
    int has_active_mask,
    uint32_t mag_nx, uint32_t mag_ny, uint32_t mag_nz,
    uint32_t ox, uint32_t oy, uint32_t oz,
    uint32_t mech_nx, uint32_t mech_ny, uint32_t mech_nz,
    Scalar *__restrict__ hx_out,
    Scalar *__restrict__ hy_out,
    Scalar *__restrict__ hz_out)
{
    const uint64_t mi = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_mag = static_cast<uint64_t>(mag_nx) * mag_ny * mag_nz;
    if (mi >= n_mag) return;
    if (has_active_mask && active_mask[mi] == 0u) {
        hx_out[mi] = static_cast<Scalar>(0);
        hy_out[mi] = static_cast<Scalar>(0);
        hz_out[mi] = static_cast<Scalar>(0);
        return;
    }
    const uint32_t lx = static_cast<uint32_t>(mi % mag_nx);
    const uint32_t ly = static_cast<uint32_t>((mi / mag_nx) % mag_ny);
    const uint32_t lz = static_cast<uint32_t>(mi / (static_cast<uint64_t>(mag_nx) * mag_ny));
    const uint32_t gx = lx + ox, gy = ly + oy, gz = lz + oz;
    if (gx < mech_nx && gy < mech_ny && gz < mech_nz) {
        const uint64_t c = (static_cast<uint64_t>(gz) * mech_ny + gy) * mech_nx + gx;
        hx_out[mi] = static_cast<Scalar>(cell_h_mel_mech[3u * c + 0u]);
        hy_out[mi] = static_cast<Scalar>(cell_h_mel_mech[3u * c + 1u]);
        hz_out[mi] = static_cast<Scalar>(cell_h_mel_mech[3u * c + 2u]);
    } else {
        hx_out[mi] = static_cast<Scalar>(0);
        hy_out[mi] = static_cast<Scalar>(0);
        hz_out[mi] = static_cast<Scalar>(0);
    }
}

/* Pull H_mel from mech grid -> multilayer layer L via exact volume-weighted PullMap */
template <typename Scalar>
__global__ void pull_multilayer_h_mel_kernel(
    const double *__restrict__ cell_h_mel_mech,
    const uint32_t *__restrict__ offsets,
    const DeviceOverlapEntry *__restrict__ entries,
    uint64_t layer_cells,
    Scalar *__restrict__ hx_out,
    Scalar *__restrict__ hy_out,
    Scalar *__restrict__ hz_out)
{
    const uint64_t mi = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (mi >= layer_cells) return;
    const uint32_t begin = offsets[mi];
    const uint32_t end = offsets[mi + 1u];
    double hx = 0.0, hy = 0.0, hz = 0.0;
    for (uint32_t k = begin; k < end; ++k) {
        const auto &e = entries[k];
        const uint64_t c = e.src_idx;
        hx += e.weight * cell_h_mel_mech[3u * c + 0u];
        hy += e.weight * cell_h_mel_mech[3u * c + 1u];
        hz += e.weight * cell_h_mel_mech[3u * c + 2u];
    }
    hx_out[mi] = static_cast<Scalar>(hx);
    hy_out[mi] = static_cast<Scalar>(hy);
    hz_out[mi] = static_cast<Scalar>(hz);
}

/* Reconstruct cell-centered displacement / velocity / rotation / tensor strain */
__global__ void reconstruct_cell_mech_field_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ vx,
    const double *__restrict__ vy,
    const double *__restrict__ vz,
    const double *__restrict__ cell_eps_voigt,
    const double *__restrict__ cell_sigma_voigt,
    const double *__restrict__ cell_eden_el,
    const double *__restrict__ cell_eden_mel,
    const double *__restrict__ cell_eden_kin,
    const double *__restrict__ edge_omega_yz,
    const double *__restrict__ edge_omega_xz,
    const double *__restrict__ edge_omega_xy,
    const double *__restrict__ edge_sigma_rot_yz,
    const double *__restrict__ edge_sigma_rot_xz,
    const double *__restrict__ edge_sigma_rot_xy,
    bool plane_stress_2d,
    uint32_t field_id,
    double *__restrict__ out_buf)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(dims.nx) * dims.ny * dims.nz;
    if (c >= n_cells) return;

    const uint16_t mid = mat_mask[c];
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    if (field_id == kMechFieldU) {
        if (mid == 0u) {
            out_buf[3u * c + 0u] = out_buf[3u * c + 1u] = out_buf[3u * c + 2u] = 0.0;
            return;
        }
        out_buf[3u * c + 0u] = 0.5 * (ux[dims.idx_fx_xyz(ix, iy, iz)] + ux[dims.idx_fx_xyz(ixp, iy, iz)]);
        out_buf[3u * c + 1u] = 0.5 * (uy[dims.idx_fy_xyz(ix, iy, iz)] + uy[dims.idx_fy_xyz(ix, iyp, iz)]);
        out_buf[3u * c + 2u] = plane_stress_2d ? 0.0
            : 0.5 * (uz[dims.idx_fz_xyz(ix, iy, iz)] + uz[dims.idx_fz_xyz(ix, iy, izp)]);
    } else if (field_id == kMechFieldUDot) {
        if (mid == 0u) {
            out_buf[3u * c + 0u] = out_buf[3u * c + 1u] = out_buf[3u * c + 2u] = 0.0;
            return;
        }
        out_buf[3u * c + 0u] = 0.5 * (vx[dims.idx_fx_xyz(ix, iy, iz)] + vx[dims.idx_fx_xyz(ixp, iy, iz)]);
        out_buf[3u * c + 1u] = 0.5 * (vy[dims.idx_fy_xyz(ix, iy, iz)] + vy[dims.idx_fy_xyz(ix, iyp, iz)]);
        out_buf[3u * c + 2u] = plane_stress_2d ? 0.0
            : 0.5 * (vz[dims.idx_fz_xyz(ix, iy, iz)] + vz[dims.idx_fz_xyz(ix, iy, izp)]);
    } else if (field_id == kMechFieldEps) {
        /* Canonical public tensor shear convention: [xx, yy, zz, eps_yz, eps_xz, eps_xy] = [e0, e1, e2, 0.5*e3, 0.5*e4, 0.5*e5] */
        out_buf[6u * c + 0u] = cell_eps_voigt[6u * c + 0u];
        out_buf[6u * c + 1u] = cell_eps_voigt[6u * c + 1u];
        out_buf[6u * c + 2u] = cell_eps_voigt[6u * c + 2u];
        out_buf[6u * c + 3u] = 0.5 * cell_eps_voigt[6u * c + 3u];
        out_buf[6u * c + 4u] = 0.5 * cell_eps_voigt[6u * c + 4u];
        out_buf[6u * c + 5u] = 0.5 * cell_eps_voigt[6u * c + 5u];
    } else if (field_id == kMechFieldSigma) {
        for (int k = 0; k < 6; ++k) out_buf[6u * c + k] = cell_sigma_voigt[6u * c + k];
    } else if (field_id == kMechFieldEdenEl) {
        out_buf[c] = cell_eden_el[c];
    } else if (field_id == kMechFieldEdenMel) {
        out_buf[c] = cell_eden_mel[c];
    } else if (field_id == kMechFieldEdenKinEl) {
        out_buf[c] = cell_eden_kin[c];
    } else if (field_id == kMechFieldOmegaRot || field_id == kMechFieldSigmaRot) {
        if (mid == 0u) {
            out_buf[3u * c + 0u] = out_buf[3u * c + 1u] = out_buf[3u * c + 2u] = 0.0;
            return;
        }
        const double *s0 = (field_id == kMechFieldOmegaRot) ? edge_omega_yz : edge_sigma_rot_yz;
        const double *s1 = (field_id == kMechFieldOmegaRot) ? edge_omega_xz : edge_sigma_rot_xz;
        const double *s2 = (field_id == kMechFieldOmegaRot) ? edge_omega_xy : edge_sigma_rot_xy;
        const uint32_t ey_yz = dims.fy_ny, ex_xz = dims.fx_nx, ex_xy = dims.fx_nx, ey_xy = dims.fy_ny;
        auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * dims.nx + ix; };
        auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * dims.ny + iy) * ex_xz + x_; };
        auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };
        out_buf[3u * c + 0u] = plane_stress_2d ? 0.0 : 0.25 * (s0[e_yz(iy, iz)] + s0[e_yz(iyp, iz)] + s0[e_yz(iy, izp)] + s0[e_yz(iyp, izp)]);
        out_buf[3u * c + 1u] = plane_stress_2d ? 0.0 : 0.25 * (s1[e_xz(ix, iz)] + s1[e_xz(ixp, iz)] + s1[e_xz(ix, izp)] + s1[e_xz(ixp, izp)]);
        out_buf[3u * c + 2u] = 0.25 * (s2[e_xy(ix, iy)] + s2[e_xy(ixp, iy)] + s2[e_xy(ix, iyp)] + s2[e_xy(ixp, iyp)]);
    }
}

__global__ void compute_edge_kinematics_for_observables_kernel(
    const PaddedGridDims dims,
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ ghost_eps,
    double *__restrict__ out_eps,
    double *__restrict__ out_omega)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir) {
        out_eps[ei] = 0.0;
        out_omega[ei] = 0.0;
        return;
    }
    double g1 = 0.0, g2 = 0.0;
    edge_known_gammas_device(e, dims, ux, uy, uz, false, g1, g2);
    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ ||
        e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
        out_eps[ei] = 0.5 * (g1 + g2);
        out_omega[ei] = 0.5 * (g1 - g2);
    } else if (e.kind == kEdgeGhostQ) {
        const double eps = ghost_eps[e.ghost_idx];
        out_eps[ei] = eps;
        out_omega[ei] = eps - g2;
    } else if (e.kind == kEdgeGhostP) {
        const double eps = ghost_eps[e.ghost_idx];
        out_eps[ei] = eps;
        out_omega[ei] = g1 - eps;
    } else if (e.kind == kEdgeCornerBothFree) {
        out_eps[ei] = ghost_eps[e.ghost_idx];
        out_omega[ei] = 0.0;
    }
}

__global__ void copy_corner_rotations_kernel(
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    double *__restrict__ out_omega)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
        out_omega[ei] = out_omega[e.opp_edge_idx];
    }
}

} // namespace

/* ============================================================================
 * Public Internal API: Bind / Free / Push / Pull / Energies / Observables
 * ============================================================================ */

bool elasto_bind_workspace(
    Context &ctx,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const ElastodynamicsExtendedBinding *ext)
{
    if (desc.abi_version != FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 ||
        desc.struct_size != sizeof(fullmag_fdm_elastodynamics_desc_v1)) {
        ctx.last_error = "elastodynamics_v1 ABI version or struct_size mismatch";
        return false;
    }
    if (desc.layout == FULLMAG_FDM_MECH_LAYOUT_LEBEDEV_4GRID) {
        ctx.last_error = "fdm_gpu_lebedev4_unsupported: Lebedev4Grid mechanical layout is not supported on fdm_gpu_cuda";
        return false;
    }
    if (desc.mech_grid.nx == 0 || desc.mech_grid.ny == 0 || desc.mech_grid.nz == 0 ||
        desc.mech_grid.dx <= 0.0 || desc.mech_grid.dy <= 0.0 || desc.mech_grid.dz <= 0.0 ||
        desc.material_count == 0 || desc.materials == nullptr ||
        (desc.material_id == nullptr && (ext == nullptr || ext->material_id_u16 == nullptr))) {
        ctx.last_error = "elastodynamics_v1 descriptor has invalid grid or materials";
        return false;
    }
    if (ctx.step_count != 0 || ctx.gpu_workspace_observed_step_count != 0) {
        ctx.last_error = "elastodynamics_v1 must be bound during setup before step 1";
        return false;
    }

    const auto *quadrature = ext ? ext->magnetic_quadrature : nullptr;
    const bool layered = ctx.has_multilayer_plan_v2;
    const uint64_t nc = desc.cell_count;
    if (quadrature && !layered) {
        for (uint64_t c = 0; c <= nc; ++c) {
            if (quadrature->cell_offsets[c] != c) {
                ctx.last_error = "single-grid magnetic quadrature requires one sample per cell";
                return false;
            }
        }
    }
    if (layered && (!ext || !ext->push_offsets || ext->push_offsets[0] != 0 ||
            ext->push_offsets[nc] != ext->push_entry_count ||
            (ext->push_entry_count && (!ext->push_layer_idx || !ext->push_mag_cell || !ext->push_weights)) ||
            ext->pull_layer_count != ctx.multilayer_layers.size() || !ext->pull_offsets ||
            !ext->pull_weights || !ext->pull_mech_cell || !ext->pull_layer_cell_counts ||
            (quadrature && quadrature->sample_count != ext->push_entry_count))) {
        ctx.last_error = "multilayer magnetoelastic coupling requires matching push/pull overlap tables";
        return false;
    }
    std::vector<fullmag_fdm_magnetic_sample_v1> legacy_samples;
    if (layered) {
        if (!quadrature) legacy_samples.resize(ext->push_entry_count);
        for (uint64_t c = 0; c < nc; ++c) {
            if (ext->push_offsets[c] > ext->push_offsets[c+1] ||
                (quadrature && quadrature->cell_offsets[c] != ext->push_offsets[c])) {
                ctx.last_error = "inconsistent magnetic overlap row";
                return false;
            }
            for (uint32_t k = ext->push_offsets[c]; k < ext->push_offsets[c+1]; ++k) {
                const auto l = ext->push_layer_idx[k];
                if (l >= ctx.multilayer_layers.size() || ext->push_mag_cell[k] >= ctx.multilayer_layers[l].cell_count ||
                    !(ext->push_weights[k] > 0.0) || !std::isfinite(ext->push_weights[k]) ||
                    (quadrature && quadrature->samples[k].cell_weight != ext->push_weights[k])) {
                    ctx.last_error = "invalid magnetic overlap sample";
                    return false;
                }
                if (!quadrature) {
                    const auto &layer = ctx.multilayer_layers[l];
                    auto &s = legacy_samples[k];
                    s.cell_weight = ext->push_weights[k];
                    s.ms = layer.material.saturation_magnetisation;
                    s.ku1 = layer.Ku1;
                    s.kc1 = layer.Kc1;
                    for (int j = 0; j < 3; ++j) {
                        s.u_axis[j] = layer.anisU[j];
                        s.c1[j] = layer.cubic_axis1[j];
                        s.c2[j] = layer.cubic_axis2[j];
                        s.c3[j] = layer.cubic_axis1[(j+1)%3] * layer.cubic_axis2[(j+2)%3]
                                - layer.cubic_axis1[(j+2)%3] * layer.cubic_axis2[(j+1)%3];
                    }
                }
            }
        }
    }

    /* Reopen setup allocation phase while pre-allocating elastodynamics workspace
     * (guaranteed step_count == 0, so step_device_allocation_count stays 0!). */
    ctx.gpu_workspace_setup_complete = false;

    elasto_free_workspace(ctx);
    auto *ws = new ElastodynamicsDeviceWorkspace();
    ctx.elasto_ws = ws;

    ws->mode = static_cast<uint32_t>(desc.mode);
    /* In frozen ABI v1, mode encodes Verlet / IMEX-z / ImplicitHHT directly! */
    ws->scheme = (desc.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI)
                 ? FULLMAG_FDM_MECH_SCHEME_IMEX_Z
                 : ((desc.mode == FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT)
                    ? FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT
                    : FULLMAG_FDM_MECH_SCHEME_VERLET);
    ws->solver_requested = (ext && ext->solver_override != 0u)
                           ? ext->solver_override
                           : static_cast<uint32_t>(desc.linear_solver);
    ws->precision = static_cast<uint32_t>(ctx.precision);
    ws->plane_stress_2d = ext ? ext->plane_stress_2d
                              : (desc.layout == FULLMAG_FDM_MECH_LAYOUT_PLANE_STRESS_2D || desc.mech_grid.nz == 1u);
    ws->include_rotation = (ext && ext->include_rotation) || (desc.include_rotational_mel != 0u);
    ws->thermal_bath_active = (ext && ext->thermal_bath) || (desc.thermal_temperature_k > 0.0);
    ws->temperature_k = (ext && ext->temperature_k > 0.0) ? ext->temperature_k : desc.thermal_temperature_k;
    ws->thermal_seed = (ext && ext->thermal_seed != 0)
                       ? ext->thermal_seed
                       : ((desc.thermal_rng_seed != 0) ? desc.thermal_rng_seed : ctx.thermal_seed);
    ws->dt_mech_s = (ext && ext->dt_mech_s > 0.0) ? ext->dt_mech_s : 0.0;
    ws->elastic_rtol = (desc.linear_tol > 0.0) ? desc.linear_tol : 1.0e-11;
    ws->elastic_max_iter = (desc.linear_max_iter > 0u) ? desc.linear_max_iter : 2000u;
    ws->adaptive_u_atol_m = (desc.adaptive_u_atol_m > 0.0) ? desc.adaptive_u_atol_m : 0.0;
    ws->adaptive_u_rtol = (desc.adaptive_u_rtol > 0.0) ? desc.adaptive_u_rtol : 0.0;

    ws->nx = desc.mech_grid.nx;
    ws->ny = desc.mech_grid.ny;
    ws->nz = desc.mech_grid.nz;
    if (ext && ext->has_periodic_override) {
        ws->periodic[0] = ext->periodic_override[0] ? 1u : 0u;
        ws->periodic[1] = ext->periodic_override[1] ? 1u : 0u;
        ws->periodic[2] = ext->periodic_override[2] ? 1u : 0u;
    } else {
        ws->periodic[0] = ctx.periodic_x ? 1u : 0u;
        ws->periodic[1] = ctx.periodic_y ? 1u : 0u;
        ws->periodic[2] = ctx.periodic_z ? 1u : 0u;
    }
    ws->fx_nx = ws->periodic[0] ? ws->nx : (ws->nx + 1u);
    ws->fy_ny = ws->periodic[1] ? ws->ny : (ws->ny + 1u);
    ws->fz_nz = ws->periodic[2] ? ws->nz : (ws->nz + 1u);
    ws->n_cells = static_cast<uint64_t>(ws->nx) * ws->ny * ws->nz;
    ws->magnetic_sample_count = layered ? ext->push_entry_count : ws->n_cells;
    ws->n_fx = static_cast<uint64_t>(ws->fx_nx) * ws->ny * ws->nz;
    ws->n_fy = static_cast<uint64_t>(ws->nx) * ws->fy_ny * ws->nz;
    ws->n_fz = static_cast<uint64_t>(ws->nx) * ws->ny * ws->fz_nz;
    ws->dx = desc.mech_grid.dx;
    ws->dy = desc.mech_grid.dy;
    ws->dz = desc.mech_grid.dz;
    ws->inv_dx = 1.0 / ws->dx;
    ws->inv_dy = 1.0 / ws->dy;
    ws->inv_dz = 1.0 / ws->dz;
    ws->vc = ws->dx * ws->dy * ws->dz;
    for (int a = 0; a < 3; ++a) {
        ws->origin[a] = ext ? ext->mech_origin_m[a] : 0.0;
        ws->mag_subgrid_offset[a] = ext ? ext->mag_subgrid_offset[a] : desc.mag_subgrid_offset[a];
    }

    /* 128-byte aligned guard-band padded layout (03 §4.1):
     *   pad_x = E_128 (16 for FP64, 32 for FP32), pitch_y = ny + 3, nz_alloc = nz + 3 */
    const uint32_t e128 = (ctx.precision == FULLMAG_FDM_PRECISION_SINGLE)
                          ? kGuardAlignFp32 : kGuardAlignFp64;
    ws->pad_x = e128;
    ws->pitch_x_fx = align_up_u32(e128 + ws->fx_nx + 2u, e128);
    ws->pitch_x_cell = align_up_u32(e128 + ws->nx + 2u, e128);
    ws->pitch_y_cell = ws->ny + 3u;
    ws->pitch_y_fy = ws->fy_ny + 3u;
    ws->nz_alloc_cell = ws->nz + 3u;
    ws->nz_alloc_fz = ws->fz_nz + 3u;
    ws->padded_fx_count = static_cast<uint64_t>(ws->nz_alloc_cell) * ws->pitch_y_cell * ws->pitch_x_fx;
    ws->padded_fy_count = static_cast<uint64_t>(ws->nz_alloc_cell) * ws->pitch_y_fy * ws->pitch_x_cell;
    ws->padded_fz_count = static_cast<uint64_t>(ws->nz_alloc_fz) * ws->pitch_y_cell * ws->pitch_x_cell;

    /* Copy material mask and detect Omega_air */
    ws->h_material_id_mask.resize(static_cast<size_t>(ws->n_cells), 0u);
    if (ext && ext->material_id_u16 != nullptr) {
        std::memcpy(ws->h_material_id_mask.data(), ext->material_id_u16,
                    static_cast<size_t>(ws->n_cells) * sizeof(uint16_t));
    } else {
        for (uint64_t c = 0; c < ws->n_cells; ++c) {
            const uint8_t m_id = desc.material_id[c];
            const bool active_c = (desc.domain_mask == nullptr) || (desc.domain_mask[c] != 0u);
            ws->h_material_id_mask[c] = active_c ? static_cast<uint16_t>(m_id) : 0u;
        }
    }
    ws->has_omega_air = false;
    for (uint64_t c = 0; c < ws->n_cells; ++c) {
        if (ws->h_material_id_mask[c] == 0u) { ws->has_omega_air = true; break; }
    }

    /* Build 1-based material LUT */
    ws->material_count = desc.material_count;
    ws->h_materials.assign(desc.material_count + 1u, DeviceElasticMaterial{});
    for (uint32_t i = 0; i < desc.material_count; ++i) {
        const auto &src = desc.materials[i];
        const uint32_t mid = i + 1u;
        DeviceElasticMaterial mat{};
        mat.material_id = mid;
        mat.rho = src.density_kg_m3;
        mat.alpha_m = src.rayleigh_gamma_inv_s;
        mat.beta_k = (ext && ext->mat_beta_k) ? ext->mat_beta_k[i] : 0.0;
        mat.b1 = src.b_mel_sym_pa[0];
        mat.b2 = src.b_mel_sym_pa[1];
        mat.ms = (ext && ext->mat_ms) ? ext->mat_ms[i] : ctx.Ms;
        mat.is_magnetic = (ext && ext->mat_is_ferromagnet) ? ext->mat_is_ferromagnet[i]
                          : ((mat.ms > 0.0 && (mat.b1 != 0.0 || mat.b2 != 0.0)) ? 1u : 0u);
        mat.mel_law_kind = (ext && ext->mat_mel_law_kind) ? ext->mat_mel_law_kind[i]
                           : ((mat.is_magnetic && (mat.b1 != 0.0 || mat.b2 != 0.0)) ? kMelCubic : kMelNone);
        mat.b3 = (ext && ext->mat_b3) ? ext->mat_b3[i] : src.b_mel_sym_pa[2];
        mat.b4 = (ext && ext->mat_b4) ? ext->mat_b4[i] : src.b_mel_sym_pa[3];
        mat.iso_b_pa = (ext && ext->mat_iso_b) ? ext->mat_iso_b[i] : src.b_mel_sym_pa[0];
        mat.include_rotation = (ext && ext->mat_include_rotation) ? ext->mat_include_rotation[i]
                               : (ws->include_rotation ? 1u : 0u);
        mat.theta_c_plan = (ext && ext->mat_theta_c) ? ext->mat_theta_c[i] : 1.0;
        mat.alpha_z = (ext && ext->mat_alpha_z) ? std::max(ext->mat_alpha_z[i], 1.0) : 1.0;
        mat.alpha_kv_z = (ext && ext->mat_alpha_kv_z) ? std::max(ext->mat_alpha_kv_z[i], 2.0) : 2.0;
        mat.delta_kc1_ms = (ext && ext->mat_delta_kc1_ms) ? ext->mat_delta_kc1_ms[i] : 0.0;
        mat.anisotropy_reference_stress_free =
            (ext && ext->mat_aniso_ref_stress_free) ? ext->mat_aniso_ref_stress_free[i] : 0u;
        mat.thermal_bath = (ext && ext->mat_thermal_bath) ? ext->mat_thermal_bath[i]
                           : (ws->thermal_bath_active ? 1u : 0u);
        if (ext && ext->mat_has_uniaxial) mat.has_uniaxial = ext->mat_has_uniaxial[i];
        if (ext && ext->mat_has_cubic) mat.has_cubic = ext->mat_has_cubic[i];
        if (ext && ext->mat_ku1) mat.ku1 = ext->mat_ku1[i];
        if (ext && ext->mat_ku2) mat.ku2 = ext->mat_ku2[i];
        if (ext && ext->mat_u_axis) {
            mat.u_axis[0] = ext->mat_u_axis[3u * i + 0u];
            mat.u_axis[1] = ext->mat_u_axis[3u * i + 1u];
            mat.u_axis[2] = ext->mat_u_axis[3u * i + 2u];
        }
        if (ext && ext->mat_kc1) mat.kc1 = ext->mat_kc1[i];
        if (ext && ext->mat_kc2) mat.kc2 = ext->mat_kc2[i];
        if (ext && ext->mat_kc3) mat.kc3 = ext->mat_kc3[i];
        if (ext && ext->mat_c1) {
            for (int a = 0; a < 3; ++a) mat.c1[a] = ext->mat_c1[3u * i + a];
        } else { mat.c1[0] = 1.0; }
        if (ext && ext->mat_c2) {
            for (int a = 0; a < 3; ++a) mat.c2[a] = ext->mat_c2[3u * i + a];
        } else { mat.c2[1] = 1.0; }
        if (ext && ext->mat_c3) {
            for (int a = 0; a < 3; ++a) mat.c3[a] = ext->mat_c3[3u * i + a];
        } else { mat.c3[2] = 1.0; }

        if (ext && ext->mat_crystal_rot) {
            for (int r = 0; r < 3; ++r)
                for (int c = 0; c < 3; ++c)
                    mat.crystal_rot[r][c] = ext->mat_crystal_rot[9u * i + 3u * r + c];
        } else {
            double norm_sq = 0.0;
            for (int k = 0; k < 9; ++k) norm_sq += src.crystal_rot_row_major[k] * src.crystal_rot_row_major[k];
            if (norm_sq > 0.5) {
                for (int r = 0; r < 3; ++r)
                    for (int c = 0; c < 3; ++c)
                        mat.crystal_rot[r][c] = src.crystal_rot_row_major[3 * r + c];
            } else {
                mat.crystal_rot[0][0] = mat.crystal_rot[1][1] = mat.crystal_rot[2][2] = 1.0;
            }
        }
        compute_bond_m_sigma(mat.crystal_rot, mat.bond_m_sigma);

        unpack_upper21(src.c_voigt_upper_pa, mat.c_voigt);
        unpack_upper21(src.eta_voigt_upper_pas, mat.eta_voigt);

        double max_c = 0.0, max_c_anis = 0.0, max_eta = 0.0, max_eta_anis = 0.0;
        for (int r = 0; r < 6; ++r) {
            for (int c = 0; c < 6; ++c) {
                max_c = std::max(max_c, std::abs(mat.c_voigt[r][c]));
                max_eta = std::max(max_eta, std::abs(mat.eta_voigt[r][c]));
                const bool is_ortho = (r < 3 && c < 3) || (r >= 3 && r == c);
                if (!is_ortho) {
                    mat.delta_c_anis[r][c] = mat.c_voigt[r][c];
                    mat.delta_eta_anis[r][c] = mat.eta_voigt[r][c];
                    max_c_anis = std::max(max_c_anis, std::abs(mat.c_voigt[r][c]));
                    max_eta_anis = std::max(max_eta_anis, std::abs(mat.eta_voigt[r][c]));
                }
            }
        }
        mat.has_aniso_coupling = (max_c > 0.0 && max_c_anis > 1.0e-14 * max_c) ? 1u : 0u;
        mat.has_kv = (max_eta > 0.0) ? 1u : 0u;
        mat.has_aniso_kv = (max_eta > 0.0 && max_eta_anis > 1.0e-14 * max_eta) ? 1u : 0u;
        if (mat.has_kv) ws->has_any_kv = true;
        if (mat.has_aniso_coupling) ws->has_any_aniso_coupling = true;
        if (mat.include_rotation) ws->include_rotation = true;
        if (mat.thermal_bath) ws->thermal_bath_active = true;

        /* Upper bound on wave speed */
        double c_diag_max = 0.0;
        for (int r = 0; r < 6; ++r) c_diag_max = std::max(c_diag_max, mat.c_voigt[r][r]);
        mat.v_max = std::sqrt(std::max(c_diag_max, 0.0) / std::max(mat.rho, 1.0e-30));

        /* v2.1 defaults (updated via elasto_set_v21_physics_c when v2.1 physics are enabled) */
        mat.shape_normal[0] = 0.0;
        mat.shape_normal[1] = 0.0;
        mat.shape_normal[2] = 1.0;
        mat.gamma0_m_a_s = ctx.gamma;
        mat.alpha_llg = ctx.alpha;
        mat.include_barnett = 0u;
        mat.include_shape_rotation = 0u;
        compute_volumetric_deviatoric_split_host(mat);

        if (ws->plane_stress_2d) build_plane_stress_condensation(mat);
        ws->h_materials[mid] = mat;
    }

    if (ws->plane_stress_2d && (desc.mode == FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC ||
            desc.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI || desc.mode == FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT) &&
        !mel::validate_plane_stress_viscosity(ws->h_materials, ws->h_material_id_mask, quadrature,
            ext ? ext->mat_is_ferromagnet : nullptr, ext ? ext->drive_cell_entries : nullptr,
            ext ? ext->drive_cell_count : 0u, ext ? ext->drive_meta : nullptr, ext ? ext->drive_meta_count : 0u, ctx.last_error)) {
        elasto_free_workspace(ctx);
        return false;
    }

    /* Fallback CFL dt_mech_s when caller binds via C ABI without ext->dt_mech_s */
    if (!(ws->dt_mech_s > 0.0)) {
        const double safety = (desc.cfl_safety > 0.0 && desc.cfl_safety <= 1.0) ? desc.cfl_safety : 0.8;
        const bool z_implicit = ws->plane_stress_2d || (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMEX_Z);
        const double inv_h2 = ws->inv_dx * ws->inv_dx + ws->inv_dy * ws->inv_dy
                            + (z_implicit ? 0.0 : (ws->inv_dz * ws->inv_dz));
        const double inv_h = std::sqrt(std::max(inv_h2, 1.0e-30));
        double dt_cfl = std::numeric_limits<double>::infinity();
        for (uint32_t mid = 1u; mid <= ws->material_count; ++mid) {
            const auto &mat = ws->h_materials[mid];
            if (mat.rho <= 0.0) continue;
            if (mat.v_max > 0.0) {
                dt_cfl = std::min(dt_cfl, 1.0 / (mat.v_max * inv_h));
            }
            if (mat.has_kv && ws->scheme == FULLMAG_FDM_MECH_SCHEME_VERLET) {
                double eta_frob2 = 0.0;
                for (int r = 0; r < 6; ++r) {
                    for (int c = 0; c < 6; ++c) {
                        eta_frob2 += mat.eta_voigt[r][c] * mat.eta_voigt[r][c];
                    }
                }
                const double nu_max = std::sqrt(eta_frob2) / mat.rho;
                if (nu_max > 0.0) {
                    const double dt_kv = 0.25 / (nu_max * inv_h2);
                    dt_cfl = std::min(dt_cfl, dt_kv);
                }
            }
        }
        ws->dt_mech_s = (std::isfinite(dt_cfl) && dt_cfl > 0.0) ? (safety * dt_cfl) : 1.0e-13;
    }

    /* Localized theta_c (exact 1.0 in interior, planner overrides on multi-material interfaces) */
    ws->h_theta_cell.assign(ws->n_cells, 1.0);
    if (ext && ext->theta_cell_override != nullptr) {
        std::memcpy(ws->h_theta_cell.data(), ext->theta_cell_override,
                    static_cast<size_t>(ws->n_cells) * sizeof(double));
    }

    /* Build staggered face & edge topology */
    build_virieux_topology_host(*ws, desc, ext);

    /* Allocate and upload device topology & workspace arrays */
    bool ok =
        ws_alloc(ctx, ws->d_materials, ws->h_materials.size(), "elasto.materials") &&
        ws_h2d(ctx, ws->d_materials, ws->h_materials.data(), ws->h_materials.size(), "elasto.materials.h2d") &&
        ws_alloc(ctx, ws->d_material_id_mask, ws->n_cells, "elasto.mat_mask") &&
        ws_h2d(ctx, ws->d_material_id_mask, ws->h_material_id_mask.data(), ws->n_cells, "elasto.mat_mask.h2d") &&
        ws_alloc(ctx, ws->d_theta_cell, ws->n_cells, "elasto.theta_cell") &&
        ws_h2d(ctx, ws->d_theta_cell, ws->h_theta_cell.data(), ws->n_cells, "elasto.theta_cell.h2d") &&
        ws_alloc(ctx, ws->d_cell_vector_scratch, 3u * ws->n_cells, "elasto.cell_vector_scratch") &&
        ws_alloc(ctx, ws->d_faces_x, ws->n_fx, "elasto.faces_x") &&
        ws_h2d(ctx, ws->d_faces_x, ws->h_faces_x.data(), ws->n_fx, "elasto.faces_x.h2d") &&
        ws_alloc(ctx, ws->d_faces_y, ws->n_fy, "elasto.faces_y") &&
        ws_h2d(ctx, ws->d_faces_y, ws->h_faces_y.data(), ws->n_fy, "elasto.faces_y.h2d") &&
        ws_alloc(ctx, ws->d_faces_z, ws->n_fz, "elasto.faces_z") &&
        ws_h2d(ctx, ws->d_faces_z, ws->h_faces_z.data(), ws->n_fz, "elasto.faces_z.h2d") &&
        ws_alloc(ctx, ws->d_dof_axis, ws->n_dof, "elasto.dof_axis") &&
        ws_h2d(ctx, ws->d_dof_axis, ws->h_dof_axis.data(), ws->n_dof, "elasto.dof_axis.h2d") &&
        ws_alloc(ctx, ws->d_dof_face_idx, ws->n_dof, "elasto.dof_face_idx") &&
        ws_h2d(ctx, ws->d_dof_face_idx, ws->h_dof_face_idx.data(), ws->n_dof, "elasto.dof_face_idx.h2d");

    for (int fam = 0; ok && fam < 3; ++fam) {
        ok = ws_alloc(ctx, ws->d_edges[fam], ws->n_edges[fam], "elasto.edges") &&
             ws_h2d(ctx, ws->d_edges[fam], ws->h_edges[fam].data(), ws->n_edges[fam], "elasto.edges.h2d") &&
             ws_alloc(ctx, ws->d_edge_eps[fam], ws->n_edges[fam], "elasto.edge_eps") &&
             ws_alloc(ctx, ws->d_edge_eps_rate[fam], ws->n_edges[fam], "elasto.edge_eps_rate") &&
             ws_alloc(ctx, ws->d_edge_omega[fam], ws->n_edges[fam], "elasto.edge_omega") &&
             ws_alloc(ctx, ws->d_edge_sigma_sym[fam], ws->n_edges[fam], "elasto.edge_sigma_sym") &&
             ws_alloc(ctx, ws->d_edge_sigma_rot[fam], ws->n_edges[fam], "elasto.edge_sigma_rot");
    }

    if (ok && ws->n_ghost > 0u) {
        ok = ws_alloc(ctx, ws->d_ghost_edges, ws->n_ghost, "elasto.ghost_edges") &&
             ws_h2d(ctx, ws->d_ghost_edges, ws->h_ghost_edges.data(), ws->n_ghost, "elasto.ghost_edges.h2d") &&
             ws_alloc(ctx, ws->d_bdy_ghost_gamma_buf, ws->n_ghost, "elasto.bdy_ghost_gamma_buf") &&
             ws_alloc(ctx, ws->d_bdy_ghost_gamma_scratch, ws->n_ghost, "elasto.bdy_ghost_gamma_scratch") &&
             ws_alloc(ctx, ws->d_bdy_eps_hist_buf, 2u * ws->n_ghost, "elasto.bdy_eps_hist_buf") &&
             ws_alloc(ctx, ws->d_bdy_ghost_gamma_pre, ws->n_ghost, "elasto.bdy_ghost_gamma_pre") &&
             ws_alloc(ctx, ws->d_bdy_eps_hist_pre, 2u * ws->n_ghost, "elasto.bdy_eps_hist_pre") &&
             ws_alloc(ctx, ws->d_bdy_ghost_gamma_pred, ws->n_ghost, "elasto.bdy_ghost_gamma_pred") &&
             ws_alloc(ctx, ws->d_bdy_eps_hist_pred, 2u * ws->n_ghost, "elasto.bdy_eps_hist_pred") &&
             ws_alloc(ctx, ws->d_bdy_dyn_traction, 2u * ws->n_ghost, "elasto.bdy_dyn_traction") &&
             ws_alloc(ctx, ws->d_ghost_edot_buf, ws->n_ghost, "elasto.ghost_edot_buf") &&
             ws_alloc(ctx, ws->d_ghost_rhs, ws->n_ghost, "elasto.ghost_rhs") &&
             ws_alloc(ctx, ws->d_ghost_diag, ws->n_ghost, "elasto.ghost_diag") &&
             ws_alloc(ctx, ws->d_ghost_r, ws->n_ghost, "elasto.ghost_r") &&
             ws_alloc(ctx, ws->d_ghost_z, ws->n_ghost, "elasto.ghost_z") &&
             ws_alloc(ctx, ws->d_ghost_p, ws->n_ghost, "elasto.ghost_p") &&
             ws_alloc(ctx, ws->d_ghost_ap, ws->n_ghost, "elasto.ghost_ap") &&
             ws_alloc(ctx, ws->d_ghost_scalars, 8u, "elasto.ghost_scalars");
    }

    if (ok && ext && ext->static_cell_stress_voigt != nullptr) {
        ok = ws_alloc(ctx, ws->d_static_cell_stress_voigt, 6u * ws->n_cells, "elasto.static_cell_stress") &&
             ws_h2d(ctx, ws->d_static_cell_stress_voigt, ext->static_cell_stress_voigt,
                    6u * ws->n_cells, "elasto.static_cell_stress.h2d");
    }

    /* Primary + ping-pong + rollback + predictor + dedicated matvec scratch padded buffers */
    ok = ok &&
         alloc_padded_fp64(ctx, *ws, ws->u, "elasto.u") &&
         alloc_padded_fp64(ctx, *ws, ws->v, "elasto.v") &&
         alloc_padded_fp64(ctx, *ws, ws->u_next, "elasto.u_next") &&
         alloc_padded_fp64(ctx, *ws, ws->v_next, "elasto.v_next") &&
         alloc_padded_fp64(ctx, *ws, ws->u_pre_step, "elasto.u_pre") &&
         alloc_padded_fp64(ctx, *ws, ws->v_pre_step, "elasto.v_pre") &&
         alloc_padded_fp64(ctx, *ws, ws->u_pred, "elasto.u_pred") &&
         alloc_padded_fp64(ctx, *ws, ws->v_pred, "elasto.v_pred") &&
         alloc_padded_fp64(ctx, *ws, ws->u_matvec_scratch, "elasto.u_matvec_scratch") &&
         alloc_padded_fp64(ctx, *ws, ws->u_zero_scratch, "elasto.u_zero_scratch") &&
         ws_alloc(ctx, ws->d_fx, ws->n_fx, "elasto.fx") &&
         ws_alloc(ctx, ws->d_fy, ws->n_fy, "elasto.fy") &&
         ws_alloc(ctx, ws->d_fz, ws->n_fz, "elasto.fz") &&
         ws_alloc(ctx, ws->d_fx_pre, ws->n_fx, "elasto.fx_pre") &&
         ws_alloc(ctx, ws->d_fy_pre, ws->n_fy, "elasto.fy_pre") &&
         ws_alloc(ctx, ws->d_fz_pre, ws->n_fz, "elasto.fz_pre") &&
         ws_alloc(ctx, ws->d_fx_pred, ws->n_fx, "elasto.fx_pred") &&
         ws_alloc(ctx, ws->d_fy_pred, ws->n_fy, "elasto.fy_pred") &&
         ws_alloc(ctx, ws->d_fz_pred, ws->n_fz, "elasto.fz_pred") &&
         ws_alloc(ctx, ws->d_cell_eps_voigt, 6u * ws->n_cells, "elasto.cell_eps_voigt") &&
         ws_alloc(ctx, ws->d_cell_edot_voigt, 6u * ws->n_cells, "elasto.cell_edot_voigt") &&
         ws_alloc(ctx, ws->d_cell_omega, 3u * ws->n_cells, "elasto.cell_omega") &&
         ws_alloc(ctx, ws->d_cell_anis_shear, 3u * ws->n_cells, "elasto.cell_anis_shear") &&
         ws_alloc(ctx, ws->d_cell_mel_rot, 3u * ws->n_cells, "elasto.cell_mel_rot") &&
         ws_alloc(ctx, ws->d_cell_drive_stress, 6u * ws->n_cells, "elasto.cell_drive_stress") &&
         ws_alloc(ctx, ws->d_cell_sigma_norm, 3u * ws->n_cells, "elasto.cell_sigma_norm") &&
         ws_alloc(ctx, ws->d_cell_sigma_voigt, 6u * ws->n_cells, "elasto.cell_sigma_voigt") &&
         ws_alloc(ctx, ws->d_cell_m_mech, 3u * ws->magnetic_sample_count, "elasto.cell_m_mech") &&
         ws_alloc(ctx, ws->d_cell_m_stage_a, 3u * ws->magnetic_sample_count, "elasto.cell_m_a") &&
         ws_alloc(ctx, ws->d_cell_m_stage_b, 3u * ws->magnetic_sample_count, "elasto.cell_m_b") &&
         ws_alloc(ctx, ws->d_subcycle_m_a, 3u * ws->magnetic_sample_count, "elasto.subcycle_m_a") &&
         ws_alloc(ctx, ws->d_subcycle_m_b, 3u * ws->magnetic_sample_count, "elasto.subcycle_m_b") &&
        ws_alloc(ctx, ws->d_hermite_m0, 3u * ws->magnetic_sample_count, "elasto.hermite_m0") &&
        ws_alloc(ctx, ws->d_hermite_h_dm0, 3u * ws->magnetic_sample_count, "elasto.hermite_h_dm0") &&
        ws_alloc(ctx, ws->d_hermite_m1, 3u * ws->magnetic_sample_count, "elasto.hermite_m1") &&
        ws_alloc(ctx, ws->d_hermite_h_dm1, 3u * ws->magnetic_sample_count, "elasto.hermite_h_dm1") &&
         ws_alloc(ctx, ws->d_cell_h_mel_mech, 3u * ws->magnetic_sample_count, "elasto.cell_h_mel_mech") &&
         ws_alloc(ctx, ws->d_cell_eden_el, ws->n_cells, "elasto.cell_eden_el") &&
         ws_alloc(ctx, ws->d_cell_eden_mel, ws->n_cells, "elasto.cell_eden_mel") &&
         ws_alloc(ctx, ws->d_cell_eden_kin, ws->n_cells, "elasto.cell_eden_kin") &&
         ws_alloc(ctx, ws->d_energy_reduce, 8u, "elasto.energy_reduce");

    /* FP32 incremental perturbation buffers when precision == SINGLE */
    if (ok && ctx.precision == FULLMAG_FDM_PRECISION_SINGLE) {
        ok = alloc_padded_fp64(ctx, *ws, ws->u_ref_fp64, "elasto.u_ref_fp64") &&
             alloc_padded_fp32(ctx, *ws, ws->du_fp32, "elasto.du_fp32") &&
             alloc_padded_fp32(ctx, *ws, ws->v_fp32, "elasto.v_fp32") &&
             alloc_padded_fp32(ctx, *ws, ws->du_next_fp32, "elasto.du_next_fp32") &&
             alloc_padded_fp32(ctx, *ws, ws->v_next_fp32, "elasto.v_next_fp32") &&
             alloc_padded_fp32(ctx, *ws, ws->du_pre_fp32, "elasto.du_pre_fp32") &&
             alloc_padded_fp32(ctx, *ws, ws->v_pre_fp32, "elasto.v_pre_fp32") &&
             alloc_padded_fp32(ctx, *ws, ws->du_pred_fp32, "elasto.du_pred_fp32") &&
             alloc_padded_fp32(ctx, *ws, ws->v_pred_fp32, "elasto.v_pred_fp32");
    }

    /* H_mel magnetic-grid buffers (single-grid OR multilayer) */
    const size_t mag_elem_bytes =
        (ctx.precision == FULLMAG_FDM_PRECISION_SINGLE) ? sizeof(float) : sizeof(double);
    if (ok && !ctx.has_multilayer_plan_v2) {
        auto alloc_raw = [&](void *&p, uint64_t count, const char *lbl) -> bool {
            if (count == 0) return true;
            cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &p, count * mag_elem_bytes);
            if (err != cudaSuccess) { set_cuda_error(ctx, lbl, err); return false; }
            err = cudaMemset(p, 0, count * mag_elem_bytes);
            if (err != cudaSuccess) { set_cuda_error(ctx, lbl, err); return false; }
            return true;
        };
        ok = alloc_raw(ws->d_mag_h_mel_x, ctx.cell_count, "elasto.mag_h_mel_x") &&
             alloc_raw(ws->d_mag_h_mel_y, ctx.cell_count, "elasto.mag_h_mel_y") &&
             alloc_raw(ws->d_mag_h_mel_z, ctx.cell_count, "elasto.mag_h_mel_z");
    } else if (ok && ctx.has_multilayer_plan_v2) {
        const size_t nl = ctx.multilayer_layers.size();
        ws->d_layer_h_mel_x.assign(nl, nullptr);
        ws->d_layer_h_mel_y.assign(nl, nullptr);
        ws->d_layer_h_mel_z.assign(nl, nullptr);
        ws->layer_cell_counts.resize(nl);
        for (size_t l = 0; ok && l < nl; ++l) {
            const uint64_t lc = ctx.multilayer_layers[l].cell_count;
            ws->layer_cell_counts[l] = lc;
            const size_t bytes = lc * mag_elem_bytes;
            for (void **slot : {&ws->d_layer_h_mel_x[l], &ws->d_layer_h_mel_y[l], &ws->d_layer_h_mel_z[l]}) {
                cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, slot, bytes);
                if (err != cudaSuccess) { set_cuda_error(ctx, "elasto.layer_h_mel", err); ok = false; break; }
                err = cudaMemset(*slot, 0, bytes);
                if (err != cudaSuccess) { set_cuda_error(ctx, "elasto.layer_h_mel.zero", err); ok = false; break; }
            }
        }
    }

    if (ok && (quadrature || layered)) {
        const auto *offsets = quadrature ? quadrature->cell_offsets : ext->push_offsets;
        const auto *samples = quadrature ? quadrature->samples : legacy_samples.data();
        ok = ws_alloc(ctx, ws->d_magnetic_offsets, nc + 1, "elasto.magnetic_offsets") &&
             ws_h2d(ctx, ws->d_magnetic_offsets, offsets, nc + 1, "elasto.magnetic_offsets.h2d") &&
             ws_alloc(ctx, ws->d_magnetic_samples, ws->magnetic_sample_count, "elasto.magnetic_samples") &&
             ws_h2d(ctx, ws->d_magnetic_samples, samples, ws->magnetic_sample_count, "elasto.magnetic_samples.h2d");
    }
    if (ok && layered) {
        std::vector<DeviceOverlapEntry> push(ext->push_entry_count);
        for (uint32_t k = 0; k < ext->push_entry_count; ++k)
            push[k] = {ext->push_layer_idx[k], ext->push_mag_cell[k], ext->push_weights[k]};
        ws->push_map.active = true;
        ws->push_map.entry_count = push.size();
        ok = ws_alloc(ctx, ws->push_map.entries, push.size(), "elasto.push_entries") &&
             ws_h2d(ctx, ws->push_map.entries, push.data(), push.size(), "elasto.push_entries.h2d");
        ws->pull_map.active = true;
        ws->pull_map.layer_offsets.resize(ext->pull_layer_count, nullptr);
        ws->pull_map.layer_entries.resize(ext->pull_layer_count, nullptr);
        ws->pull_map.layer_cell_counts.resize(ext->pull_layer_count);
        ws->pull_map.layer_entry_counts.resize(ext->pull_layer_count);
        std::vector<uint8_t> in_transpose(push.size(), 0);
        for (uint32_t l = 0; ok && l < ext->pull_layer_count; ++l) {
            const uint64_t lc = ext->pull_layer_cell_counts[l];
            if (lc != ctx.multilayer_layers[l].cell_count || !ext->pull_offsets[l] ||
                    ext->pull_offsets[l][0] != 0) { ok = false; break; }
            const uint32_t count = ext->pull_offsets[l][lc];
            if (count && (!ext->pull_mech_cell[l] || !ext->pull_weights[l])) { ok = false; break; }
            std::vector<DeviceOverlapEntry> pull(count);
            for (uint64_t i = 0; ok && i < lc; ++i) {
                if (ext->pull_offsets[l][i] > ext->pull_offsets[l][i+1] ||
                    ext->pull_offsets[l][i+1] > count) { ok = false; break; }
                for (uint32_t p = ext->pull_offsets[l][i]; p < ext->pull_offsets[l][i+1]; ++p) {
                    const uint32_t c = ext->pull_mech_cell[l][p];
                    const double weight = ext->pull_weights[l][p];
                    if (c >= nc || !(weight > 0) || !std::isfinite(weight)) { ok = false; break; }
                    uint32_t k = ext->push_offsets[c];
                    while (k < ext->push_offsets[c+1] && (push[k].layer_idx != l || push[k].src_idx != i)) ++k;
                    if (k == ext->push_offsets[c+1] || in_transpose[k]) { ok = false; break; }
                    in_transpose[k] = 1;
                    pull[p] = {l, k, weight};
                }
            }
            if (!ok) { ctx.last_error = "magnetic overlap transpose disagrees with push table"; break; }
            ws->pull_map.layer_cell_counts[l] = lc;
            ws->pull_map.layer_entry_counts[l] = count;
            ok = ws_alloc(ctx, ws->pull_map.layer_offsets[l], lc + 1, "elasto.pull_offsets") &&
                 ws_h2d(ctx, ws->pull_map.layer_offsets[l], ext->pull_offsets[l], lc + 1, "elasto.pull_offsets.h2d") &&
                 ws_alloc(ctx, ws->pull_map.layer_entries[l], count, "elasto.pull_entries") &&
                 ws_h2d(ctx, ws->pull_map.layer_entries[l], pull.data(), count, "elasto.pull_entries.h2d");
        }
        if (ok && std::find(in_transpose.begin(), in_transpose.end(), 0) != in_transpose.end()) {
            ctx.last_error = "missing entry in magnetic overlap transpose";
            ok = false;
        }
    }

    /* Initialize absorbers, drives, FDT, RBM nullspace, and mode-specific solvers (ALL during setup!) */
    if (ok) ok = elasto_absorbers_drives_init(ctx, desc, ext);
    if (ok && (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC ||
               ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT)) {
        ok = elasto_rbm_build(ctx);
    }

    if (ok && ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
        const bool pbc_xy_no_void =
            (ws->periodic[0] != 0u && ws->periodic[1] != 0u && !ws->has_omega_air && !ws->plane_stress_2d);
        const bool automatic = ws->solver_requested == FULLMAG_FDM_MECH_SOLVER_AUTO;
        const bool spectral = ws->solver_requested == FULLMAG_FDM_MECH_SOLVER_SPECTRAL_Z_THOMAS_PCG ||
            ((automatic || ws->solver_requested == FULLMAG_FDM_MECH_SOLVER_ITERATIVE) && pbc_xy_no_void);
        const bool try_direct = ws->solver_requested == FULLMAG_FDM_MECH_SOLVER_DIRECT ||
            (automatic && !spectral && ws->n_dof <= 300000u);
        if (spectral) {
            ws->solver_resolved = FULLMAG_FDM_MECH_SOLVER_SPECTRAL_Z_THOMAS_PCG;
            ok = elasto_spectral_pcg_init(ctx);
        } else {
            bool resource_limited = false;
            if (try_direct) {
                ws->solver_resolved = FULLMAG_FDM_MECH_SOLVER_DIRECT;
                ok = elasto_cudss_init(ctx, resource_limited);
            }
            if (!try_direct || (!ok && automatic && resource_limited)) {
                ctx.last_error.clear();
                ws->solver_resolved = FULLMAG_FDM_MECH_SOLVER_GEOMETRIC_MG;
                ok = elasto_gmg_init(ctx);
            }
        }
    } else if (ok && (ws->mode == FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC ||
                      ws->mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI ||
                      ws->mode == FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT)) {
        if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMEX_Z) {
            ok = elasto_imex_z_init(ctx);
        } else if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT) {
            ok = elasto_hht_init(ctx);
        }
        if (ok && (ctx.has_multilayer_plan_v2 || ctx.cell_count > 0u)) {
            ok = context_ensure_coupled_elasto_rollback_graph(ctx);
        }
    }

    /* Initialize t=0 boundary ghost shear strains & H_mel during setup (non-quasistatic)
     * so Step 0 observables and initial H_eff match Task 7 CPU oracle exactly! */
    if (ok && ws->mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
        const bool has_m = ctx.has_multilayer_plan_v2
            ? !ctx.multilayer_layers.empty()
            : (ctx.cell_count > 0u && ctx.m.x != nullptr);
        ok = elasto_compute_h_mel_and_energies(ctx, ctx.current_time, has_m, nullptr);
        if (ok) cudaDeviceSynchronize();
    }

    if (!ok) {
        elasto_free_workspace(ctx);
        return false;
    }

    /* Update Context flags & seal setup workspace + operator residency! */
    ctx.has_elastodynamics_v1 = true;
    ctx.elasto_mode = ws->mode;
    ctx.elasto_scheme = ws->scheme;
    ctx.elasto_solver_resolved = ws->solver_resolved;
    context_mark_gpu_workspace_setup_complete(ctx);
    fullmag_fdm_commit_operator_residency(ctx);
    return true;
}

bool elasto_set_v21_physics_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 &desc)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) {
        ctx.last_error = "elastodynamics_v21: elastodynamics workspace is not bound";
        return false;
    }
    if (desc.abi_version != FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1 ||
        desc.struct_size != sizeof(fullmag_fdm_elastodynamics_v21_physics_desc_v1)) {
        ctx.last_error = "elastodynamics_v21: ABI version or struct_size mismatch";
        return false;
    }
    if (desc.material_count != ws->material_count) {
        ctx.last_error = "elastodynamics_v21: material_count mismatch with bound elastodynamics workspace";
        return false;
    }
    if (desc.use_mixed_up_incompressible > 1u) {
        ctx.last_error = "elastodynamics_v21: use_mixed_up_incompressible must be 0 or 1";
        return false;
    }
    if (ctx.step_count != 0 || ctx.gpu_workspace_observed_step_count != 0) {
        ctx.last_error = "elastodynamics_v21: must be configured during setup before step 1";
        return false;
    }

    const bool prev_mixed_up = ws->use_mixed_up_incompressible;
    const bool new_mixed_up = (desc.use_mixed_up_incompressible != 0u) && !ws->plane_stress_2d;

    bool any_barnett = false;
    bool any_shape = false;
    std::vector<DeviceElasticMaterial> updated_mats = ws->h_materials;
    for (uint32_t i = 0; i < desc.material_count; ++i) {
        const uint32_t mid = i + 1u;
        auto &mat = updated_mats[mid];
        const uint8_t inc_b =
            (desc.mat_include_barnett_gyromagnetic != nullptr && desc.mat_include_barnett_gyromagnetic[i] != 0u)
                ? 1u : 0u;
        const uint8_t inc_s =
            (desc.mat_include_shape_rotation != nullptr && desc.mat_include_shape_rotation[i] != 0u)
                ? 1u : 0u;

        double nx = 0.0, ny = 0.0, nz = 1.0;
        if (desc.mat_shape_normal_xyz != nullptr) {
            nx = desc.mat_shape_normal_xyz[3u * i + 0u];
            ny = desc.mat_shape_normal_xyz[3u * i + 1u];
            nz = desc.mat_shape_normal_xyz[3u * i + 2u];
            if (!std::isfinite(nx) || !std::isfinite(ny) || !std::isfinite(nz)) {
                ctx.last_error = "elastodynamics_v21: non-finite shape_normal_xyz";
                return false;
            }
            const double norm = std::sqrt(nx * nx + ny * ny + nz * nz);
            if (norm > 1.0e-12) {
                nx /= norm;
                ny /= norm;
                nz /= norm;
            } else if (inc_s != 0u) {
                ctx.last_error = "elastodynamics_v21: shape_normal_xyz must be non-zero when include_shape_rotation=1";
                return false;
            } else {
                nx = 0.0; ny = 0.0; nz = 1.0;
            }
        }

        double gamma0 = (desc.mat_gamma0_m_a_s != nullptr) ? desc.mat_gamma0_m_a_s[i] : ctx.gamma;
        double alpha_llg = (desc.mat_alpha_llg != nullptr) ? desc.mat_alpha_llg[i] : ctx.alpha;
        if (!std::isfinite(gamma0) || gamma0 < 0.0 || !std::isfinite(alpha_llg) || alpha_llg < 0.0) {
            ctx.last_error = "elastodynamics_v21: gamma0_m_a_s and alpha_llg must be finite and non-negative";
            return false;
        }
        if (inc_b != 0u && mat.ms > 0.0 && !(gamma0 > 0.0)) {
            ctx.last_error = "elastodynamics_v21: positive gamma0_m_a_s required when include_barnett_gyromagnetic=1";
            return false;
        }

        if ((inc_b != 0u || inc_s != 0u) && mat.ms > 0.0) {
            mat.is_magnetic |= 1u;
        }
        mat.include_barnett = inc_b;
        mat.include_shape_rotation = inc_s;
        mat.shape_normal[0] = nx;
        mat.shape_normal[1] = ny;
        mat.shape_normal[2] = nz;
        mat.gamma0_m_a_s = gamma0;
        mat.alpha_llg = alpha_llg;
        compute_volumetric_deviatoric_split_host(mat);

        if (inc_b != 0u) any_barnett = true;
        if (inc_s != 0u) any_shape = true;
    }

    if (any_barnett && ctx.precision == FULLMAG_FDM_PRECISION_SINGLE) {
        ctx.last_error =
            "fdm_gpu_barnett_fp32_unsupported: Barnett gyromagnetic coupling requires FP64 precision on fdm_gpu_cuda";
        return false;
    }

    /* Temporarily reopen setup allocation gate so all v2.1 buffers count strictly as setup allocations
     * (step_device_allocation_count == 0). */
    const bool prev_setup_complete = ctx.gpu_workspace_setup_complete;
    ctx.gpu_workspace_setup_complete = false;
    auto reseal = [&]() {
        if (prev_setup_complete) {
            context_mark_gpu_workspace_setup_complete(ctx);
        }
    };

    ws->h_materials = std::move(updated_mats);
    ws->use_mixed_up_incompressible = new_mixed_up;
    ws->has_any_barnett = any_barnett;
    ws->has_any_shape_rotation = any_shape;
    ws->cell_pressure_valid = false;
    ws->cell_pressure_valid_pre = false;
    ws->cell_pressure_valid_pred = false;
    ws->has_dm_dt = false;
    ws->has_dm_dt_end = false;

    bool ok = ws_h2d(ctx, ws->d_materials, ws->h_materials.data(), ws->h_materials.size(), "elasto.v21.materials.h2d");
    auto ensure_buf = [&](double *&ptr, uint64_t count, const char *label) -> bool {
        if (ptr != nullptr || count == 0u) return true;
        return ws_alloc(ctx, ptr, count, label);
    };
    if (ok) {
        ok = ensure_buf(ws->d_cell_omega_lat, 3u * ws->n_cells, "elasto.v21.omega_lat") &&
             ensure_buf(ws->d_cell_sigma_edh, 3u * ws->n_cells, "elasto.v21.sigma_edh") &&
             ensure_buf(ws->d_cell_pressure, ws->n_cells, "elasto.v21.pressure") &&
             ensure_buf(ws->d_cell_pressure_pre, ws->n_cells, "elasto.v21.pressure_pre") &&
             ensure_buf(ws->d_cell_pressure_pred, ws->n_cells, "elasto.v21.pressure_pred") &&
             ensure_buf(ws->d_cell_dm_dt, 3u * ws->magnetic_sample_count, "elasto.v21.dm_dt") &&
             ensure_buf(ws->d_cell_dm_dt_end, 3u * ws->magnetic_sample_count, "elasto.v21.dm_dt_end") &&
             ensure_buf(ws->d_edge_omega_dot[0], ws->n_edges[0], "elasto.v21.edge_omega_dot_yz") &&
             ensure_buf(ws->d_edge_omega_dot[1], ws->n_edges[1], "elasto.v21.edge_omega_dot_xz") &&
             ensure_buf(ws->d_edge_omega_dot[2], ws->n_edges[2], "elasto.v21.edge_omega_dot_xy");
    }
    if (ok && any_barnett && ctx.has_multilayer_plan_v2 && ws->magnetic_sample_count > 0u &&
        ws->d_magnetic_offsets != nullptr) {
        if (ws->d_barnett_sample_mech_cell == nullptr) {
            ok = ws_alloc(ctx, ws->d_barnett_sample_mech_cell, ws->magnetic_sample_count,
                          "elasto.v21.barnett_sample_mech_cell");
        }
        if (ok) {
            std::vector<uint32_t> h_offsets(ws->n_cells + 1u, 0u);
            ok = ws_d2h(ctx, h_offsets.data(), ws->d_magnetic_offsets, ws->n_cells + 1u,
                        "elasto.v21.barnett_offsets.d2h");
            if (ok) {
                std::vector<uint32_t> h_sample_cell(ws->magnetic_sample_count, 0u);
                for (uint64_t c = 0; c < ws->n_cells; ++c) {
                    const uint32_t b = h_offsets[c];
                    const uint32_t e = h_offsets[c + 1u];
                    for (uint32_t k = b; k < e && k < ws->magnetic_sample_count; ++k) {
                        h_sample_cell[k] = static_cast<uint32_t>(c);
                    }
                }
                ok = ws_h2d(ctx, ws->d_barnett_sample_mech_cell, h_sample_cell.data(),
                            ws->magnetic_sample_count, "elasto.v21.barnett_sample_mech_cell.h2d");
            }
        }
    }

    /* Rebuild RBM curvature workspace if shape-rotation activates rotational curvature on free components. */
    if (ok && ws->has_any_shape_rotation && ws->rbm.has_any && ws->rbm.d_gram == nullptr) {
        elasto_rbm_free(ctx);
        ok = elasto_rbm_build(ctx);
    }

    /* Switch / re-initialize quasistatic direct cuDSS (mixed u-p CUDSS_MTYPE_SYMMETRIC) or HHT AL buffers. */
    if (ok && ws->use_mixed_up_incompressible != prev_mixed_up) {
        if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (ws->use_mixed_up_incompressible) {
                elasto_cudss_free(ctx);
                elasto_gmg_free(ctx);
                elasto_spectral_pcg_free(ctx);
                bool resource_limited = false;
                ws->solver_resolved = FULLMAG_FDM_MECH_SOLVER_DIRECT;
                ctx.elasto_solver_resolved = ws->solver_resolved;
                ok = elasto_cudss_init(ctx, resource_limited);
                if (!ok && ctx.last_error.empty()) {
                    ctx.last_error = "elastodynamics_v21: mixed u-p cuDSS initialization failed";
                }
            } else if (ws->cudss.initialized) {
                elasto_cudss_free(ctx);
                bool resource_limited = false;
                ok = elasto_cudss_init(ctx, resource_limited);
            }
        } else if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT && ws->hht.initialized) {
            elasto_hht_free(ctx);
            ok = elasto_hht_init(ctx);
        }
    }

    /* Refresh t=0 H_mel / energies if shape rotation or Barnett changed initial magnetic coupling. */
    if (ok && ws->mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC && (ws->has_any_shape_rotation || ws->has_any_barnett)) {
        const bool has_m = ctx.has_multilayer_plan_v2
            ? !ctx.multilayer_layers.empty()
            : (ctx.cell_count > 0u && ctx.m.x != nullptr);
        ok = elasto_compute_h_mel_and_energies(ctx, ctx.current_time, has_m, nullptr);
        if (ok) cudaDeviceSynchronize();
    }

    reseal();
    return ok;
}

void elasto_free_workspace(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;

    if (ws->coupled_verlet_step_exec) {
        cudaGraphExecDestroy(ws->coupled_verlet_step_exec);
        ws->coupled_verlet_step_exec = nullptr;
    }
    if (ws->coupled_verlet_step_graph) {
        cudaGraphDestroy(ws->coupled_verlet_step_graph);
        ws->coupled_verlet_step_graph = nullptr;
    }

    elasto_free_piezo(ctx);
    elasto_cudss_free(ctx);
    elasto_gmg_free(ctx);
    elasto_spectral_pcg_free(ctx);
    elasto_imex_z_free(ctx);
    elasto_hht_free(ctx);
    elasto_rbm_free(ctx);
    elasto_absorbers_drives_free(ctx);
    elasto_v22_free(ctx);

    ws_free(ctx, ws->push_map.entries);
    ws_free(ctx, ws->d_magnetic_offsets);
    ws_free(ctx, ws->d_magnetic_samples);
    for (auto *&p : ws->pull_map.layer_offsets) ws_free(ctx, p);
    for (auto *&p : ws->pull_map.layer_entries) ws_free(ctx, p);

    if (ws->d_mag_h_mel_x) { context_gpu_workspace_cuda_free(ctx, ws->d_mag_h_mel_x); ws->d_mag_h_mel_x = nullptr; }
    if (ws->d_mag_h_mel_y) { context_gpu_workspace_cuda_free(ctx, ws->d_mag_h_mel_y); ws->d_mag_h_mel_y = nullptr; }
    if (ws->d_mag_h_mel_z) { context_gpu_workspace_cuda_free(ctx, ws->d_mag_h_mel_z); ws->d_mag_h_mel_z = nullptr; }
    for (auto *&p : ws->d_layer_h_mel_x) if (p) { context_gpu_workspace_cuda_free(ctx, p); p = nullptr; }
    for (auto *&p : ws->d_layer_h_mel_y) if (p) { context_gpu_workspace_cuda_free(ctx, p); p = nullptr; }
    for (auto *&p : ws->d_layer_h_mel_z) if (p) { context_gpu_workspace_cuda_free(ctx, p); p = nullptr; }

    free_padded_fp64(ctx, ws->u);
    free_padded_fp64(ctx, ws->v);
    free_padded_fp64(ctx, ws->u_next);
    free_padded_fp64(ctx, ws->v_next);
    free_padded_fp64(ctx, ws->u_pre_step);
    free_padded_fp64(ctx, ws->v_pre_step);
    free_padded_fp64(ctx, ws->u_pred);
    free_padded_fp64(ctx, ws->v_pred);
    free_padded_fp64(ctx, ws->u_matvec_scratch);
    free_padded_fp64(ctx, ws->u_zero_scratch);
    free_padded_fp64(ctx, ws->u_ref_fp64);
    free_padded_fp32(ctx, ws->du_fp32);
    free_padded_fp32(ctx, ws->v_fp32);
    free_padded_fp32(ctx, ws->du_next_fp32);
    free_padded_fp32(ctx, ws->v_next_fp32);
    free_padded_fp32(ctx, ws->du_pre_fp32);
    free_padded_fp32(ctx, ws->v_pre_fp32);
    free_padded_fp32(ctx, ws->du_pred_fp32);
    free_padded_fp32(ctx, ws->v_pred_fp32);

    ws_free(ctx, ws->d_fx); ws_free(ctx, ws->d_fy); ws_free(ctx, ws->d_fz);
    ws_free(ctx, ws->d_fx_pre); ws_free(ctx, ws->d_fy_pre); ws_free(ctx, ws->d_fz_pre);
    ws_free(ctx, ws->d_fx_pred); ws_free(ctx, ws->d_fy_pred); ws_free(ctx, ws->d_fz_pred);

    ws_free(ctx, ws->d_bdy_ghost_gamma_buf);
    ws_free(ctx, ws->d_bdy_ghost_gamma_scratch);
    ws_free(ctx, ws->d_bdy_eps_hist_buf);
    ws_free(ctx, ws->d_bdy_ghost_gamma_pre);
    ws_free(ctx, ws->d_bdy_eps_hist_pre);
    ws_free(ctx, ws->d_bdy_ghost_gamma_pred);
    ws_free(ctx, ws->d_bdy_eps_hist_pred);
    ws_free(ctx, ws->d_bdy_dyn_traction);
    ws_free(ctx, ws->d_ghost_edot_buf);
    ws_free(ctx, ws->d_ghost_rhs);
    ws_free(ctx, ws->d_ghost_diag);
    ws_free(ctx, ws->d_ghost_r);
    ws_free(ctx, ws->d_ghost_z);
    ws_free(ctx, ws->d_ghost_p);
    ws_free(ctx, ws->d_ghost_ap);
    ws_free(ctx, ws->d_ghost_scalars);

    ws_free(ctx, ws->d_cell_eps_voigt);
    ws_free(ctx, ws->d_cell_edot_voigt);
    ws_free(ctx, ws->d_cell_omega);
    ws_free(ctx, ws->d_cell_anis_shear);
    ws_free(ctx, ws->d_cell_mel_rot);
    ws_free(ctx, ws->d_cell_drive_stress);
    ws_free(ctx, ws->d_cell_sigma_norm);
    ws_free(ctx, ws->d_cell_sigma_voigt);
    ws_free(ctx, ws->d_cell_m_mech);
    ws_free(ctx, ws->d_cell_m_stage_a);
    ws_free(ctx, ws->d_cell_m_stage_b);
    ws_free(ctx, ws->d_subcycle_m_a);
    ws_free(ctx, ws->d_subcycle_m_b);
    ws_free(ctx, ws->d_hermite_m0);
    ws_free(ctx, ws->d_hermite_h_dm0);
    ws_free(ctx, ws->d_hermite_m1);
    ws_free(ctx, ws->d_hermite_h_dm1);
    ws_free(ctx, ws->d_cell_h_mel_mech);
    ws_free(ctx, ws->d_cell_eden_el);
    ws_free(ctx, ws->d_cell_eden_mel);
    ws_free(ctx, ws->d_cell_eden_kin);
    ws_free(ctx, ws->d_energy_reduce);
    ws_free(ctx, ws->d_cell_omega_lat);
    ws_free(ctx, ws->d_cell_sigma_edh);
    ws_free(ctx, ws->d_cell_pressure);
    ws_free(ctx, ws->d_cell_pressure_pre);
    ws_free(ctx, ws->d_cell_pressure_pred);
    ws_free(ctx, ws->d_cell_dm_dt);
    ws_free(ctx, ws->d_cell_dm_dt_end);
    ws_free(ctx, ws->d_barnett_sample_mech_cell);

    for (int fam = 0; fam < 3; ++fam) {
        ws_free(ctx, ws->d_edges[fam]);
        ws_free(ctx, ws->d_edge_eps[fam]);
        ws_free(ctx, ws->d_edge_eps_rate[fam]);
        ws_free(ctx, ws->d_edge_omega[fam]);
        ws_free(ctx, ws->d_edge_omega_dot[fam]);
        ws_free(ctx, ws->d_edge_sigma_sym[fam]);
        ws_free(ctx, ws->d_edge_sigma_rot[fam]);
    }
    ws_free(ctx, ws->d_ghost_edges);
    ws_free(ctx, ws->d_static_cell_stress_voigt);
    ws_free(ctx, ws->d_dof_axis);
    ws_free(ctx, ws->d_dof_face_idx);
    ws_free(ctx, ws->d_faces_x);
    ws_free(ctx, ws->d_faces_y);
    ws_free(ctx, ws->d_faces_z);
    ws_free(ctx, ws->d_cell_vector_scratch);
    ws_free(ctx, ws->d_theta_cell);
    ws_free(ctx, ws->d_material_id_mask);
    ws_free(ctx, ws->d_materials);

    delete ws;
    ctx.elasto_ws = nullptr;
    ctx.has_elastodynamics_v1 = false;
}

bool elasto_push_magnetization_to_mech(
    Context &ctx,
    const DeviceVectorField &m_single,
    double *d_m_mech_out,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    if (ctx.cell_count == 0u || m_single.x == nullptr || m_single.y == nullptr || m_single.z == nullptr) {
        const cudaError_t err = cudaMemsetAsync(d_m_mech_out, 0, 3u * ws->n_cells * sizeof(double), stream);
        if (err != cudaSuccess) { set_cuda_error(ctx, "push_single_grid_m_to_mech_zero", err); return false; }
        return true;
    }
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        push_single_grid_m_to_mech_kernel<double><<<blocks, threads, 0, stream>>>(
            static_cast<const double *>(m_single.x),
            static_cast<const double *>(m_single.y),
            static_cast<const double *>(m_single.z),
            ctx.active_mask, ctx.has_active_mask ? 1 : 0,
            ctx.nx, ctx.ny, ctx.nz,
            ws->mag_subgrid_offset[0], ws->mag_subgrid_offset[1], ws->mag_subgrid_offset[2],
            ws->nx, ws->ny, ws->nz, d_m_mech_out);
    } else {
        push_single_grid_m_to_mech_kernel<float><<<blocks, threads, 0, stream>>>(
            static_cast<const float *>(m_single.x),
            static_cast<const float *>(m_single.y),
            static_cast<const float *>(m_single.z),
            ctx.active_mask, ctx.has_active_mask ? 1 : 0,
            ctx.nx, ctx.ny, ctx.nz,
            ws->mag_subgrid_offset[0], ws->mag_subgrid_offset[1], ws->mag_subgrid_offset[2],
            ws->nx, ws->ny, ws->nz, d_m_mech_out);
    }
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "push_single_grid_m_to_mech", err); return false; }
    return true;
}

/* Kernel accumulating one layer's contribution into m_mech_out (avoids pointer-array allocation!) */
template <typename Scalar>
__global__ void gather_layer_magnetic_samples(
    const DeviceOverlapEntry *entries, uint64_t count, uint32_t layer, const Scalar *mx,
    const Scalar *my, const Scalar *mz, double *out)
{
    const uint64_t k = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (k >= count || entries[k].layer_idx != layer) return;
    const uint32_t i = entries[k].src_idx;
    out[3*k] = mx[i];
    out[3*k+1] = my[i];
    out[3*k+2] = mz[i];
}

bool elasto_push_multilayer_field_to_mech(
    Context &ctx,
    DeviceVectorField DeviceMultilayerLayer::*field,
    double *out,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (!ws || !ws->push_map.active || !ws->push_map.entry_count || out == nullptr) return true;
    const uint64_t count = ws->push_map.entry_count;
    const uint32_t blocks = static_cast<uint32_t>((count + 255) / 256);
    for (uint32_t l = 0; l < ctx.multilayer_layers.size(); ++l) {
        const auto &vec = ctx.multilayer_layers[l].*field;
        if (vec.x == nullptr || vec.y == nullptr || vec.z == nullptr) continue;
        if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE)
            gather_layer_magnetic_samples<<<blocks, 256, 0, stream>>>(ws->push_map.entries, count, l,
                static_cast<const double *>(vec.x), static_cast<const double *>(vec.y), static_cast<const double *>(vec.z), out);
        else
            gather_layer_magnetic_samples<<<blocks, 256, 0, stream>>>(ws->push_map.entries, count, l,
                static_cast<const float *>(vec.x), static_cast<const float *>(vec.y), static_cast<const float *>(vec.z), out);
    }
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "gather_layer_magnetic_samples", err); return false; }
    return true;
}

bool elasto_push_multilayer_m_to_mech(Context &ctx, double *out, cudaStream_t stream)
{
    return elasto_push_multilayer_field_to_mech(ctx, &DeviceMultilayerLayer::m, out, stream);
}

bool elasto_compute_h_mel_and_energies(
    Context &ctx,
    double time_s,
    bool write_mag_h_mel,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    if (ws->v22.has_v22) {
        if (!elasto_v22_eval_h_mel_and_energies_gpu(ctx, time_s, write_mag_h_mel, stream)) return false;
        const uint32_t threads = 256u;
        if (write_mag_h_mel && (ctx.has_multilayer_plan_v2 || (ctx.cell_count > 0u && ws->d_mag_h_mel_x != nullptr))) {
            if (!ctx.has_multilayer_plan_v2) {
                const uint32_t mblocks = static_cast<uint32_t>((ctx.cell_count + threads - 1u) / threads);
                pull_single_grid_h_mel_kernel<double><<<mblocks, threads, 0, stream>>>(
                    ws->d_cell_h_mel_mech, ctx.active_mask, ctx.has_active_mask ? 1 : 0,
                    ctx.nx, ctx.ny, ctx.nz,
                    ws->mag_subgrid_offset[0], ws->mag_subgrid_offset[1], ws->mag_subgrid_offset[2],
                    ws->nx, ws->ny, ws->nz,
                    static_cast<double *>(ws->d_mag_h_mel_x),
                    static_cast<double *>(ws->d_mag_h_mel_y),
                    static_cast<double *>(ws->d_mag_h_mel_z));
            } else if (ws->pull_map.active) {
                for (size_t l = 0; l < ws->pull_map.layer_offsets.size(); ++l) {
                    const uint64_t lc = ws->pull_map.layer_cell_counts[l];
                    const uint32_t lblocks = static_cast<uint32_t>((lc + threads - 1u) / threads);
                    pull_multilayer_h_mel_kernel<double><<<lblocks, threads, 0, stream>>>(
                        ws->d_cell_h_mel_mech,
                        ws->pull_map.layer_offsets[l], ws->pull_map.layer_entries[l], lc,
                        static_cast<double *>(ws->d_layer_h_mel_x[l]),
                        static_cast<double *>(ws->d_layer_h_mel_y[l]),
                        static_cast<double *>(ws->d_layer_h_mel_z[l]));
                }
            }
        }
        const cudaError_t err = cudaGetLastError();
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "elasto_compute_h_mel_and_energies.v22", err);
            return false;
        }
        return true;
    }
    if (ws->drives.has_cell_stresses &&
        (!elasto_eval_drives_at_time(ctx, time_s, stream) ||
         !elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream))) return false;

    if (ctx.has_multilayer_plan_v2) {
        if (!elasto_push_multilayer_m_to_mech(ctx, ws->d_cell_m_mech, stream)) return false;
    } else {
        if (!elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream)) return false;
    }

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;

    /* Solve exact static boundary ghost shear closure matching Task 7 CPU mod.rs:1933
     * whenever non-viscous or at t=0 (bdf2_valid_steps == 0) so H_mel & E_el/E_mel are exact! */
    const double *sigma_edh_ptr = nullptr;
    const bool solve_static_ghost = ws->n_ghost > 0u && (!ws->has_any_kv || ws->bdf2_valid_steps == 0u);
    if (solve_static_ghost) {
        if (ws->has_any_barnett &&
            ws->mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC &&
            ws->mode != FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN &&
            ws->d_cell_omega_lat != nullptr && ws->d_cell_sigma_edh != nullptr) {
            if (!elasto_compute_cell_omega_lat_fp64(
                    ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream) ||
                !elasto_compute_cell_sigma_edh_fp64(
                    ctx, ws->d_cell_m_mech, ws->has_dm_dt ? ws->d_cell_dm_dt : nullptr,
                    ws->d_cell_omega_lat, ws->d_cell_sigma_edh, stream)) {
                return false;
            }
            sigma_edh_ptr = ws->d_cell_sigma_edh;
        }
        const bool saved_kv = ws->has_any_kv;
        ws->has_any_kv = false;
        const bool ok_ghost = elasto_solve_boundary_ghost_shear_fp64(
            ctx, ws->d_cell_m_mech, time_s, 0.0, false, stream, kStiffFull, sigma_edh_ptr, nullptr, nullptr);
        ws->has_any_kv = saved_kv;
        if (!ok_ghost) return false;
    }

    auto refresh_edge_kin = [&]() {
        for (int fam = 0; fam < 3; ++fam) {
            if (ws->n_edges[fam] == 0u) continue;
            const uint32_t eblocks = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
            compute_edge_kinematics_for_observables_kernel<<<eblocks, threads, 0, stream>>>(
                dims, ws->d_edges[fam], ws->n_edges[fam],
                ws->u.x, ws->u.y, ws->u.z, ws->d_bdy_ghost_gamma_buf,
                ws->d_edge_eps[fam], ws->d_edge_omega[fam]);
            copy_corner_rotations_kernel<<<eblocks, threads, 0, stream>>>(
                ws->d_edges[fam], ws->n_edges[fam], ws->d_edge_omega[fam]);
        }
    };
    refresh_edge_kin();

    const uint32_t cblocks = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    /* Coupled piezoelectric Gauss solve (and coupled ghost-piezo closure when shear e_ij != 0) */
    if (ws->piezo.active) {
        compute_cell_eps_for_piezo_kernel<<<cblocks, threads, 0, stream>>>(
            dims, ws->d_material_id_mask, ws->u.x, ws->u.y, ws->u.z,
            ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2],
            ws->plane_stress_2d, ws->d_cell_eps_voigt);
        if (!elasto_piezo_solve_for_strain_fp64(ctx, ws->d_cell_eps_voigt, time_s, false, stream)) {
            return false;
        }
        if (solve_static_ghost && ws->piezo.has_any_shear_coupling) {
            const int max_it = ctx.adaptive_graph_capture_active ? 10 : 64;
            for (int it = 0; it < max_it; ++it) {
                cudaError_t ce = cudaMemcpyAsync(
                    ws->piezo.d_ghost_prev, ws->d_bdy_ghost_gamma_buf,
                    static_cast<size_t>(ws->n_ghost) * sizeof(double),
                    cudaMemcpyDeviceToDevice, stream);
                if (ce != cudaSuccess) {
                    set_cuda_error(ctx, "obs.piezo_ghost_prev", ce);
                    return false;
                }
                const bool saved_kv = ws->has_any_kv;
                ws->has_any_kv = false;
                const bool ok_g = elasto_solve_boundary_ghost_shear_fp64(
                    ctx, ws->d_cell_m_mech, time_s, 0.0, false, stream,
                    kStiffFull, sigma_edh_ptr, nullptr, ws->piezo.d_cell_sigma_piezo);
                ws->has_any_kv = saved_kv;
                if (!ok_g) return false;

                refresh_edge_kin();
                compute_cell_eps_for_piezo_kernel<<<cblocks, threads, 0, stream>>>(
                    dims, ws->d_material_id_mask, ws->u.x, ws->u.y, ws->u.z,
                    ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2],
                    ws->plane_stress_2d, ws->d_cell_eps_voigt);
                if (!elasto_piezo_solve_for_strain_fp64(ctx, ws->d_cell_eps_voigt, time_s, false, stream)) {
                    return false;
                }
                if (!ctx.adaptive_graph_capture_active) {
                    double max_diff = 0.0, max_g = 0.0;
                    if (!elasto_piezo_check_ghost_diff_fp64(
                            ctx, ws->d_bdy_ghost_gamma_buf, ws->piezo.d_ghost_prev,
                            ws->n_ghost, max_diff, max_g, stream)) {
                        return false;
                    }
                    if (max_diff <= 1.0e-14 * (max_g + 1.0e-15)) break;
                }
            }
        }
    }

    if (!elasto_snapshot_strain_rates(ctx, stream)) return false;
    cudaMemsetAsync(ws->d_energy_reduce, 0, 8u * sizeof(double), stream);
    const double *cell_p_ptr =
        (ws->use_mixed_up_incompressible && ws->cell_pressure_valid &&
         !ws->plane_stress_2d && ws->d_cell_pressure != nullptr)
            ? ws->d_cell_pressure
            : nullptr;
    compute_cell_h_mel_and_energies_kernel<<<cblocks, threads, 0, stream>>>(
        dims, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->u.x, ws->u.y, ws->u.z, ws->v.x, ws->v.y, ws->v.z,
        ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2],
        ws->d_edge_omega[0], ws->d_edge_omega[1], ws->d_edge_omega[2],
        ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
        ws->d_cell_m_mech, ws->magnetic_quadrature(),
        ws->d_cell_edot_voigt, ws->d_edge_eps_rate[0], ws->d_edge_eps_rate[1], ws->d_edge_eps_rate[2],
        ws->drives.has_cell_stresses ? ws->d_cell_drive_stress : nullptr,
        ws->d_static_cell_stress_voigt, ws->plane_stress_2d, cell_p_ptr,
        ws->d_cell_eps_voigt, ws->d_cell_sigma_voigt, ws->d_cell_mel_rot,
        ws->d_cell_h_mel_mech,
        ws->d_cell_eden_el, ws->d_cell_eden_mel, ws->d_cell_eden_kin,
        ws->d_energy_reduce,
        ws->piezo.active ? ws->piezo.d_cell_sigma_piezo : nullptr);
    reduce_mech_energies_deterministic_kernel<<<1u, 256u, 0, stream>>>(
        dims, ws->d_material_id_mask, ws->u.x, ws->u.y, ws->u.z,
        ws->d_cell_eps_voigt, ws->plane_stress_2d,
        ws->d_cell_eden_el, ws->d_cell_eden_kin, ws->d_cell_eden_mel,
        ws->n_cells, dims.vc, ws->d_energy_reduce,
        (ws->piezo.active && ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC)
            ? ws->piezo.d_piezo_reduce : nullptr);

    if (write_mag_h_mel && (ctx.has_multilayer_plan_v2 || (ctx.cell_count > 0u && ws->d_mag_h_mel_x != nullptr))) {
        if (!ctx.has_multilayer_plan_v2) {
            const uint32_t mblocks = static_cast<uint32_t>((ctx.cell_count + threads - 1u) / threads);
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                pull_single_grid_h_mel_kernel<double><<<mblocks, threads, 0, stream>>>(
                    ws->d_cell_h_mel_mech, ctx.active_mask, ctx.has_active_mask ? 1 : 0,
                    ctx.nx, ctx.ny, ctx.nz,
                    ws->mag_subgrid_offset[0], ws->mag_subgrid_offset[1], ws->mag_subgrid_offset[2],
                    ws->nx, ws->ny, ws->nz,
                    static_cast<double *>(ws->d_mag_h_mel_x),
                    static_cast<double *>(ws->d_mag_h_mel_y),
                    static_cast<double *>(ws->d_mag_h_mel_z));
            } else {
                pull_single_grid_h_mel_kernel<float><<<mblocks, threads, 0, stream>>>(
                    ws->d_cell_h_mel_mech, ctx.active_mask, ctx.has_active_mask ? 1 : 0,
                    ctx.nx, ctx.ny, ctx.nz,
                    ws->mag_subgrid_offset[0], ws->mag_subgrid_offset[1], ws->mag_subgrid_offset[2],
                    ws->nx, ws->ny, ws->nz,
                    static_cast<float *>(ws->d_mag_h_mel_x),
                    static_cast<float *>(ws->d_mag_h_mel_y),
                    static_cast<float *>(ws->d_mag_h_mel_z));
            }
        } else if (ws->pull_map.active) {
            for (size_t l = 0; l < ws->pull_map.layer_offsets.size(); ++l) {
                const uint64_t lc = ws->pull_map.layer_cell_counts[l];
                const uint32_t lblocks = static_cast<uint32_t>((lc + threads - 1u) / threads);
                if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                    pull_multilayer_h_mel_kernel<double><<<lblocks, threads, 0, stream>>>(
                        ws->d_cell_h_mel_mech,
                        ws->pull_map.layer_offsets[l], ws->pull_map.layer_entries[l], lc,
                        static_cast<double *>(ws->d_layer_h_mel_x[l]),
                        static_cast<double *>(ws->d_layer_h_mel_y[l]),
                        static_cast<double *>(ws->d_layer_h_mel_z[l]));
                } else {
                    pull_multilayer_h_mel_kernel<float><<<lblocks, threads, 0, stream>>>(
                        ws->d_cell_h_mel_mech,
                        ws->pull_map.layer_offsets[l], ws->pull_map.layer_entries[l], lc,
                        static_cast<float *>(ws->d_layer_h_mel_x[l]),
                        static_cast<float *>(ws->d_layer_h_mel_y[l]),
                        static_cast<float *>(ws->d_layer_h_mel_z[l]));
                }
            }
        }
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "elasto_compute_h_mel_and_energies", err);
        return false;
    }
    return true;
}

bool elasto_last_load_potential(const Context &ctx, double &potential_j)
{
    const auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
        potential_j = 0.0;
        return true;
    }
    if (!ws->has_load_potential_sample) return false;
    potential_j = ws->last_load_potential_j;
    return true;
}

bool elasto_get_scalars(
    Context &ctx,
    double &e_el,
    double &e_kin_el,
    double &e_mel,
    double &residual_norm,
    double &max_disp_m,
    double &max_strain)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) {
        e_el = e_kin_el = e_mel = residual_norm = max_disp_m = max_strain = 0.0;
        return true;
    }
    ws->has_load_potential_sample = false;
    /* Synchronize both compute & orchestration streams so cudaStreamNonBlocking work
     * (multilayer_effective_field / multilayer_bb / single_layer_bb) never races with scalar readback! */
    cudaStream_t cs = context_compute_stream(ctx);
    cudaStream_t os = context_orchestration_stream(ctx);
    if (cs != nullptr) cudaStreamSynchronize(cs);
    if (os != nullptr && os != cs) cudaStreamSynchronize(os);
    cudaStream_t stream = (cs != nullptr) ? cs : os;

    if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        if (!elasto_sync_fp64_from_fp32(ctx, stream)) return false;
    }
    if (!elasto_compute_h_mel_and_energies(ctx, ctx.current_time, false, stream)) return false;
    const bool loaded = ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC &&
        (ws->d_static_cell_stress_voigt || ws->has_static_face_forces || ws->has_static_tangential_loads ||
         ws->drives.has_any || (ws->piezo.active && ws->piezo.has_prescribed_charge));
    if (loaded) {
        const bool faces = ws->has_static_face_forces;
        StaticLoadCoordinates coords{};
        const auto &v = ws->v22;
        const auto &drive = ws->drives;
        coords.drive_stress = drive.has_cell_stresses ? ws->d_cell_drive_stress : nullptr;
        coords.drive_traction = drive.has_ghost_tractions ? ws->d_bdy_dyn_traction : nullptr;
        if (drive.has_face_forces) {
            // A face-only drive on a grid with no ghosts may skip the strain path.
            if (!v.has_v22 && !ws->n_ghost && !drive.has_cell_stresses &&
                !elasto_eval_drives_at_time(ctx, ctx.current_time, stream)) return false;
            coords.drive_faces = drive.d_face_entries;
            coords.drive_face_count = drive.face_entry_count;
            coords.drive_factors = drive.d_drive_factors;
        }
        if (ws->piezo.active && ws->piezo.has_prescribed_charge) {
            const auto &pz = ws->piezo;
            coords.electric_cells = pz.d_cells;
            coords.electric_materials = pz.d_materials;
            coords.phi = pz.d_phi_dofs;
            coords.floating_charges = pz.d_floating_charges;
            coords.electric_cell_count = pz.n_pcell;
            coords.electrode_count = pz.n_float;
        }
        coords.v22 = v.has_v22;
        coords.plane_stress = ws->plane_stress_2d;
        coords.ghost = v.has_v22 ? v.d_gl_ghost_g : ws->d_bdy_ghost_gamma_buf;
        if (v.has_schoenberg) {
            for (int axis = 0; axis < 3; ++axis) {
                coords.face_to_split[axis] = v.d_face_to_split[axis];
                coords.edge_to_slip[axis] = v.d_edge_to_slip[axis];
            }
            coords.slips = v.d_slip_edges;
            coords.u_plus = v.d_u_split_plus;
        }
        // Reuse the idle reconstruction scratch (3 * n_cells). One partial per
        // 1024 cells, in a fixed order independent of the block schedule.
        const unsigned blocks = static_cast<unsigned>(std::min<uint64_t>(1024, (ws->n_cells + 1023) / 1024));
        double *result = ws->d_energy_reduce + 6;
        double *partial = blocks == 1 ? result : ws->d_cell_vector_scratch;
        reduce_quasistatic_load_potential<<<blocks, 256, 0, stream>>>(
            make_padded_dims(*ws), ws->u, ws->n_cells, ws->d_material_id_mask,
            ws->d_static_cell_stress_voigt, ws->d_cell_eps_voigt, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            faces ? ws->n_fx : 0, faces ? ws->n_fy : 0, faces ? ws->n_fz : 0,
            ws->d_edges[0], ws->d_edges[1], ws->d_edges[2], ws->d_ghost_edges,
            (ws->has_static_tangential_loads || drive.has_ghost_tractions) ? ws->n_ghost : 0,
            coords, partial);
        auto launch = cudaGetLastError();
        if (launch == cudaSuccess && blocks > 1) {
            finish_quasistatic_load_potential<<<1, 256, 0, stream>>>(partial, blocks, result);
            launch = cudaGetLastError();
        }
        if (launch != cudaSuccess) {
            set_cuda_error(ctx, "reduce_quasistatic_load_potential", launch);
            return false;
        }
    }
    double host_red[8]{};
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, host_red, ws->d_energy_reduce, sizeof(host_red), cudaMemcpyDeviceToHost, stream);
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "elasto_get_scalars.d2h", err);
        return false;
    }
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(host_red));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    if (ws->piezo.active && ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
        ws->piezo.last_h_piezo_j = host_red[7];
    }
    ws->last_load_potential_j = loaded ? host_red[6] : 0.0;
    ws->has_load_potential_sample = true;
    ws->last_e_el = host_red[0];
    ws->last_e_kin_el = host_red[1];
    ws->last_e_mel = host_red[2];
    ws->last_max_disp_m = host_red[3];
    ws->last_max_strain = host_red[4];
    e_el = ws->last_e_el;
    e_kin_el = ws->last_e_kin_el;
    e_mel = ws->last_e_mel;
    residual_norm = ws->last_residual_norm;
    max_disp_m = ws->last_max_disp_m;
    max_strain = ws->last_max_strain;
    return true;
}

bool elasto_reconstruct_and_copy_field_f64(
    Context &ctx,
    uint32_t field_id,
    double *host_out,
    uint64_t host_len)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || host_out == nullptr) {
        ctx.last_error = "elastodynamics workspace not bound";
        return false;
    }
    /* Synchronize both compute & orchestration streams before non-mutating snapshot readback */
    cudaStream_t cs = context_compute_stream(ctx);
    cudaStream_t os = context_orchestration_stream(ctx);
    if (cs != nullptr) cudaStreamSynchronize(cs);
    if (os != nullptr && os != cs) cudaStreamSynchronize(os);
    cudaStream_t stream = (cs != nullptr) ? cs : os;

    if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        if (!elasto_sync_fp64_from_fp32(ctx, stream)) return false;
    }
    /* U and V are already solver state. Avoid recomputing all cell stresses,
       magnetoelastic fields and energies for these kinematic-only snapshots. */
    const bool is_kinematic_readback = field_id == kMechFieldU || field_id == kMechFieldUDot;
    if (!is_kinematic_readback) {
        /* Non-mutating recomputation of cell observables (strict P0.1 save-list invariance!) */
        if (!elasto_compute_h_mel_and_energies(ctx, ctx.current_time, field_id == kMechFieldHMel, stream)) {
            return false;
        }
    }
    cudaStreamSynchronize(stream);

    if (field_id == kMechFieldHMel) {
        /* Copy H_mel on magnetic grid (single-grid or concatenated multilayer) */
        if (!ctx.has_multilayer_plan_v2) {
            if (host_len != 3u * ctx.cell_count) {
                ctx.last_error = "H_mel output buffer size mismatch";
                return false;
            }
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                std::vector<double> hx(ctx.cell_count), hy(ctx.cell_count), hz(ctx.cell_count);
                if (!ws_d2h(ctx, hx.data(), static_cast<const double *>(ws->d_mag_h_mel_x), ctx.cell_count, "h_mel.x") ||
                    !ws_d2h(ctx, hy.data(), static_cast<const double *>(ws->d_mag_h_mel_y), ctx.cell_count, "h_mel.y") ||
                    !ws_d2h(ctx, hz.data(), static_cast<const double *>(ws->d_mag_h_mel_z), ctx.cell_count, "h_mel.z")) {
                    return false;
                }
                for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                    host_out[3u * i + 0u] = hx[i];
                    host_out[3u * i + 1u] = hy[i];
                    host_out[3u * i + 2u] = hz[i];
                }
            } else {
                std::vector<float> hx(ctx.cell_count), hy(ctx.cell_count), hz(ctx.cell_count);
                if (!ws_d2h(ctx, hx.data(), static_cast<const float *>(ws->d_mag_h_mel_x), ctx.cell_count, "h_mel.x") ||
                    !ws_d2h(ctx, hy.data(), static_cast<const float *>(ws->d_mag_h_mel_y), ctx.cell_count, "h_mel.y") ||
                    !ws_d2h(ctx, hz.data(), static_cast<const float *>(ws->d_mag_h_mel_z), ctx.cell_count, "h_mel.z")) {
                    return false;
                }
                for (uint64_t i = 0; i < ctx.cell_count; ++i) {
                    host_out[3u * i + 0u] = hx[i];
                    host_out[3u * i + 1u] = hy[i];
                    host_out[3u * i + 2u] = hz[i];
                }
            }
            return true;
        }
        uint64_t total_cells = 0;
        for (uint64_t lc : ws->layer_cell_counts) total_cells += lc;
        if (host_len != 3u * total_cells) {
            ctx.last_error = "multilayer H_mel output buffer size mismatch";
            return false;
        }
        uint64_t off = 0;
        for (size_t l = 0; l < ws->layer_cell_counts.size(); ++l) {
            const uint64_t lc = ws->layer_cell_counts[l];
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                std::vector<double> hx(lc), hy(lc), hz(lc);
                if (!ws_d2h(ctx, hx.data(), static_cast<const double *>(ws->d_layer_h_mel_x[l]), lc, "ml.h_mel.x") ||
                    !ws_d2h(ctx, hy.data(), static_cast<const double *>(ws->d_layer_h_mel_y[l]), lc, "ml.h_mel.y") ||
                    !ws_d2h(ctx, hz.data(), static_cast<const double *>(ws->d_layer_h_mel_z[l]), lc, "ml.h_mel.z")) {
                    return false;
                }
                for (uint64_t i = 0; i < lc; ++i) {
                    host_out[3u * (off + i) + 0u] = hx[i];
                    host_out[3u * (off + i) + 1u] = hy[i];
                    host_out[3u * (off + i) + 2u] = hz[i];
                }
            } else {
                std::vector<float> hx(lc), hy(lc), hz(lc);
                if (!ws_d2h(ctx, hx.data(), static_cast<const float *>(ws->d_layer_h_mel_x[l]), lc, "ml.h_mel.x") ||
                    !ws_d2h(ctx, hy.data(), static_cast<const float *>(ws->d_layer_h_mel_y[l]), lc, "ml.h_mel.y") ||
                    !ws_d2h(ctx, hz.data(), static_cast<const float *>(ws->d_layer_h_mel_z[l]), lc, "ml.h_mel.z")) {
                    return false;
                }
                for (uint64_t i = 0; i < lc; ++i) {
                    host_out[3u * (off + i) + 0u] = static_cast<double>(hx[i]);
                    host_out[3u * (off + i) + 1u] = static_cast<double>(hy[i]);
                    host_out[3u * (off + i) + 2u] = static_cast<double>(hz[i]);
                }
            }
            off += lc;
        }
        return true;
    }

    uint32_t comps = 1u;
    if (field_id == kMechFieldU || field_id == kMechFieldUDot ||
        field_id == kMechFieldOmegaRot || field_id == kMechFieldSigmaRot ||
        field_id == kMechFieldOmegaLatDot || field_id == kMechFieldSigmaEdh ||
        field_id == kMechFieldEField || field_id == kMechFieldDField) comps = 3u;
    else if (field_id == kMechFieldEps || field_id == kMechFieldSigma ||
             field_id == kMechFieldGlStrain || field_id == kMechFieldPk2Stress) comps = 6u;
    else if (field_id == kMechFieldPk1Stress) comps = 9u;
    if (host_len != static_cast<uint64_t>(comps) * ws->n_cells) {
        ctx.last_error = "mechanical snapshot output buffer size mismatch";
        return false;
    }
    if (field_id == kMechFieldGlStrain || field_id == kMechFieldPk2Stress || field_id == kMechFieldPk1Stress ||
        (ws->v22.has_v22 && (field_id == kMechFieldU || field_id == kMechFieldUDot || field_id == kMechFieldOmegaRot))) {
        return elasto_v22_reconstruct_and_copy_field_f64(ctx, field_id, host_out, host_len, stream);
    }

    if (field_id == kMechFieldPhiE) {
        if (!ws->piezo.active || ws->piezo.d_cell_phi_e == nullptr) {
            std::fill(host_out, host_out + host_len, 0.0);
            return true;
        }
        return ws_d2h(ctx, host_out, ws->piezo.d_cell_phi_e, host_len, "elasto.copy.phi_e");
    }
    if (field_id == kMechFieldEField) {
        if (!ws->piezo.active || ws->piezo.d_cell_e_field == nullptr) {
            std::fill(host_out, host_out + host_len, 0.0);
            return true;
        }
        return ws_d2h(ctx, host_out, ws->piezo.d_cell_e_field, host_len, "elasto.copy.e_field");
    }
    if (field_id == kMechFieldDField) {
        if (!ws->piezo.active || ws->piezo.d_cell_d_field == nullptr) {
            std::fill(host_out, host_out + host_len, 0.0);
            return true;
        }
        return ws_d2h(ctx, host_out, ws->piezo.d_cell_d_field, host_len, "elasto.copy.d_field");
    }

    if (field_id == kMechFieldOmegaLatDot) {
        double *omega_dst = (ws->d_cell_omega_lat != nullptr) ? ws->d_cell_omega_lat : ws->d_cell_vector_scratch;
        if (!elasto_compute_cell_omega_lat_fp64(
                ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, omega_dst, stream)) {
            return false;
        }
        cudaStreamSynchronize(stream);
        return ws_d2h(ctx, host_out, omega_dst, host_len, "elasto.copy.omega_lat");
    }
    if (field_id == kMechFieldSigmaEdh) {
        if (!ws->has_any_barnett ||
            ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC ||
            ws->mode == FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN ||
            ws->d_cell_sigma_edh == nullptr || ws->d_cell_omega_lat == nullptr) {
            std::fill(host_out, host_out + host_len, 0.0);
            return true;
        }
        if (!elasto_compute_cell_omega_lat_fp64(
                ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream) ||
            !elasto_compute_cell_sigma_edh_fp64(
                ctx, ws->d_cell_m_mech, ws->has_dm_dt ? ws->d_cell_dm_dt : nullptr,
                ws->d_cell_omega_lat, ws->d_cell_sigma_edh, stream)) {
            return false;
        }
        cudaStreamSynchronize(stream);
        return ws_d2h(ctx, host_out, ws->d_cell_sigma_edh, host_len, "elasto.copy.sigma_edh");
    }
    if (field_id == kMechFieldPressure) {
        if (ws->use_mixed_up_incompressible && ws->cell_pressure_valid && ws->d_cell_pressure != nullptr) {
            return ws_d2h(ctx, host_out, ws->d_cell_pressure, host_len, "elasto.copy.pressure");
        }
        std::vector<double> sig_host(6u * ws->n_cells, 0.0);
        if (!ws_d2h(ctx, sig_host.data(), ws->d_cell_sigma_voigt, sig_host.size(), "elasto.copy.pressure.sigma")) {
            return false;
        }
        for (uint64_t c = 0; c < ws->n_cells; ++c) {
            const uint16_t mid = (c < ws->h_material_id_mask.size()) ? ws->h_material_id_mask[c] : 0u;
            host_out[c] = (mid != 0u)
                ? (-(sig_host[6u * c + 0u] + sig_host[6u * c + 1u] + sig_host[6u * c + 2u]) / 3.0)
                : 0.0;
        }
        return true;
    }

    /* Snapshot reconstruction uses a mechanical-cell vector. The magnetic sample
     * count can be smaller than n_cells when a stack contains passive solids. */
    if (field_id == kMechFieldSigma) {
        return ws_d2h(ctx, host_out, ws->d_cell_sigma_voigt, host_len, "elasto.copy.sigma");
    }
    if (field_id == kMechFieldSigmaRot) {
        return ws_d2h(ctx, host_out, ws->d_cell_mel_rot, host_len, "elasto.copy.sigma_rot");
    }
    if (field_id == kMechFieldEps) {
        if (!ws_d2h(ctx, host_out, ws->d_cell_eps_voigt, host_len, "elasto.copy.eps")) return false;
        for (uint64_t c = 0; c < ws->n_cells; ++c) {
            host_out[6u * c + 3u] *= 0.5;
            host_out[6u * c + 4u] *= 0.5;
            host_out[6u * c + 5u] *= 0.5;
        }
        return true;
    }
    if (field_id == kMechFieldEdenEl) {
        return ws_d2h(ctx, host_out, ws->d_cell_eden_el, host_len, "elasto.copy.eden_el");
    }
    if (field_id == kMechFieldEdenMel) {
        return ws_d2h(ctx, host_out, ws->d_cell_eden_mel, host_len, "elasto.copy.eden_mel");
    }
    if (field_id == kMechFieldEdenKinEl) {
        return ws_d2h(ctx, host_out, ws->d_cell_eden_kin, host_len, "elasto.copy.eden_kin");
    }

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    const uint32_t cblocks = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    reconstruct_cell_mech_field_kernel<<<cblocks, threads, 0, stream>>>(
        dims, ws->d_material_id_mask,
        ws->u.x, ws->u.y, ws->u.z, ws->v.x, ws->v.y, ws->v.z,
        ws->d_cell_eps_voigt, ws->d_cell_sigma_voigt,
        ws->d_cell_eden_el, ws->d_cell_eden_mel, ws->d_cell_eden_kin,
        ws->d_edge_omega[0], ws->d_edge_omega[1], ws->d_edge_omega[2],
        ws->d_edge_sigma_rot[0], ws->d_edge_sigma_rot[1], ws->d_edge_sigma_rot[2],
        ws->plane_stress_2d, field_id, ws->d_cell_vector_scratch);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "reconstruct_cell_mech_field", err);
        return false;
    }
    cudaStreamSynchronize(stream);
    return ws_d2h(ctx, host_out, ws->d_cell_vector_scratch, host_len, "elasto.copy.reconstructed");
}

/* ── Transactional Rollback & Predictor Snapshot Helpers (ZERO allocations!) ── */

static bool copy_pml_state_async(
    Context &ctx, ElastodynamicsDeviceWorkspace &ws, int dir, cudaStream_t stream)
{
    /* dir: 0 = primary -> pre, 1 = pre -> primary, 2 = primary -> pred, 3 = pred -> primary */
    if (!ws.pml.enabled) return true;
    auto sel = [&](double *p, double *pre, double *pred, double *&dst, double *&src) {
        if (dir == 0) { dst = pre; src = p; }
        else if (dir == 1) { dst = p; src = pre; }
        else if (dir == 2) { dst = pred; src = p; }
        else { dst = p; src = pred; }
    };
    double *dst = nullptr, *src = nullptr;
    sel(ws.pml.psi_cell_eps, ws.pml.psi_cell_eps_pre, ws.pml.psi_cell_eps_pred, dst, src);
    if (!ws_d2d_async(ctx, dst, src, 3u * ws.n_cells, stream, "pml.cell")) return false;
    for (int f = 0; f < 3; ++f) {
        sel(ws.pml.psi_edge_gamma[f], ws.pml.psi_edge_gamma_pre[f], ws.pml.psi_edge_gamma_pred[f], dst, src);
        if (!ws_d2d_async(ctx, dst, src, 2u * ws.n_edges[f], stream, "pml.edge")) return false;
    }
    sel(ws.pml.psi_face_x, ws.pml.psi_face_x_pre, ws.pml.psi_face_x_pred, dst, src);
    if (!ws_d2d_async(ctx, dst, src, 3u * ws.n_fx, stream, "pml.fx")) return false;
    sel(ws.pml.psi_face_y, ws.pml.psi_face_y_pre, ws.pml.psi_face_y_pred, dst, src);
    if (!ws_d2d_async(ctx, dst, src, 3u * ws.n_fy, stream, "pml.fy")) return false;
    sel(ws.pml.psi_face_z, ws.pml.psi_face_z_pre, ws.pml.psi_face_z_pred, dst, src);
    return ws_d2d_async(ctx, dst, src, 3u * ws.n_fz, stream, "pml.fz");
}

bool elasto_snapshot_state_to_pre_step(Context &ctx, cudaStream_t stream) {
    ctx.elasto_pre_step_valid = false;
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    bool ok = copy_padded_fp64_async(ctx, *ws, ws->u_pre_step, ws->u, stream, "snap.u_pre") &&
              copy_padded_fp64_async(ctx, *ws, ws->v_pre_step, ws->v, stream, "snap.v_pre") &&
              ws_d2d_async(ctx, ws->d_fx_pre, ws->d_fx, ws->n_fx, stream, "snap.fx_pre") &&
              ws_d2d_async(ctx, ws->d_fy_pre, ws->d_fy, ws->n_fy, stream, "snap.fy_pre") &&
              ws_d2d_async(ctx, ws->d_fz_pre, ws->d_fz, ws->n_fz, stream, "snap.fz_pre") &&
              ws_d2d_async(ctx, ws->d_bdy_ghost_gamma_pre, ws->d_bdy_ghost_gamma_buf, ws->n_ghost, stream, "snap.g_pre") &&
              ws_d2d_async(ctx, ws->d_bdy_eps_hist_pre, ws->d_bdy_eps_hist_buf, 2u * ws->n_ghost, stream, "snap.h_pre") &&
              copy_pml_state_async(ctx, *ws, 0, stream);
    if (ok && ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        ok = copy_padded_fp32_async(ctx, *ws, ws->du_pre_fp32, ws->du_fp32, stream, "snap.du32_pre") &&
             copy_padded_fp32_async(ctx, *ws, ws->v_pre_fp32, ws->v_fp32, stream, "snap.v32_pre");
    }
    if (ok && ws->imex_z.initialized) {
        ok = ws_d2d_async(ctx, ws->imex_z.d_u_prev_pre_x, ws->imex_z.d_u_prev_x, ws->n_fx, stream, "snap.imex.x") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_pre_y, ws->imex_z.d_u_prev_y, ws->n_fy, stream, "snap.imex.y") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_pre_z, ws->imex_z.d_u_prev_z, ws->n_fz, stream, "snap.imex.z");
        ws->imex_z.has_u_prev_pre = ws->imex_z.has_u_prev;
        ws->imex_z.cached_dt_pre = ws->imex_z.cached_dt;
    }
    if (ok && ws->hht.initialized) {
        ok = ws_d2d_async(ctx, ws->hht.d_ax_pre, ws->hht.d_ax, ws->n_fx, stream, "snap.hht.ax") &&
             ws_d2d_async(ctx, ws->hht.d_ay_pre, ws->hht.d_ay, ws->n_fy, stream, "snap.hht.ay") &&
             ws_d2d_async(ctx, ws->hht.d_az_pre, ws->hht.d_az, ws->n_fz, stream, "snap.hht.az");
        ws->hht.accel_init_pre = ws->hht.accel_initialized;
    }
    if (ok && ws->d_cell_pressure != nullptr && ws->d_cell_pressure_pre != nullptr) {
        ok = ws_d2d_async(ctx, ws->d_cell_pressure_pre, ws->d_cell_pressure, ws->n_cells, stream, "snap.p_pre");
        ws->cell_pressure_valid_pre = ws->cell_pressure_valid;
    }
    if (ok && ws->v22.has_v22) {
        ok = elasto_v22_snapshot_copy_async(ctx, 0, stream);
    }
    if (ok && ws->piezo.active && ws->piezo.n_dof > 0u &&
        ws->piezo.d_phi_dofs != nullptr && ws->piezo.d_phi_dofs_pre != nullptr) {
        ok = ws_d2d_async(ctx, ws->piezo.d_phi_dofs_pre, ws->piezo.d_phi_dofs, ws->piezo.n_dof, stream, "snap.phi_pre");
    }
    ws->bdf2_valid_steps_pre = ws->bdf2_valid_steps;
    ws->bdf2_last_dt_pre = ws->bdf2_last_dt;
    ws->forces_valid_pre = ws->forces_valid;
    ws->subcycle_step_id_pre = ws->subcycle_step_id;
    ctx.elasto_pre_step_valid = ok && ctx.gpu_transport_pre_step_m_valid &&
                                !ctx.has_multilayer_plan_v2;
    return ok;
}

bool elasto_restore_state_from_pre_step(Context &ctx, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    bool uv_ok = false;
    if (ws->coupled_graph_valid && ws->coupled_verlet_step_exec != nullptr) {
        uv_ok = context_launch_coupled_elasto_rollback_graph(ctx, stream);
    } else {
        uv_ok = copy_padded_fp64_async(ctx, *ws, ws->u, ws->u_pre_step, stream, "rest.u_pre") &&
                copy_padded_fp64_async(ctx, *ws, ws->v, ws->v_pre_step, stream, "rest.v_pre");
    }
    bool ok = uv_ok &&
              ws_d2d_async(ctx, ws->d_fx, ws->d_fx_pre, ws->n_fx, stream, "rest.fx_pre") &&
              ws_d2d_async(ctx, ws->d_fy, ws->d_fy_pre, ws->n_fy, stream, "rest.fy_pre") &&
              ws_d2d_async(ctx, ws->d_fz, ws->d_fz_pre, ws->n_fz, stream, "rest.fz_pre") &&
              ws_d2d_async(ctx, ws->d_bdy_ghost_gamma_buf, ws->d_bdy_ghost_gamma_pre, ws->n_ghost, stream, "rest.g_pre") &&
              ws_d2d_async(ctx, ws->d_bdy_eps_hist_buf, ws->d_bdy_eps_hist_pre, 2u * ws->n_ghost, stream, "rest.h_pre") &&
              copy_pml_state_async(ctx, *ws, 1, stream);
    if (ok && ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        ok = copy_padded_fp32_async(ctx, *ws, ws->du_fp32, ws->du_pre_fp32, stream, "rest.du32_pre") &&
             copy_padded_fp32_async(ctx, *ws, ws->v_fp32, ws->v_pre_fp32, stream, "rest.v32_pre");
    }
    if (ok && ws->imex_z.initialized) {
        ok = ws_d2d_async(ctx, ws->imex_z.d_u_prev_x, ws->imex_z.d_u_prev_pre_x, ws->n_fx, stream, "rest.imex.x") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_y, ws->imex_z.d_u_prev_pre_y, ws->n_fy, stream, "rest.imex.y") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_z, ws->imex_z.d_u_prev_pre_z, ws->n_fz, stream, "rest.imex.z");
        ws->imex_z.has_u_prev = ws->imex_z.has_u_prev_pre;
        ws->imex_z.cached_dt = ws->imex_z.cached_dt_pre;
    }
    if (ok && ws->hht.initialized) {
        ok = ws_d2d_async(ctx, ws->hht.d_ax, ws->hht.d_ax_pre, ws->n_fx, stream, "rest.hht.ax") &&
             ws_d2d_async(ctx, ws->hht.d_ay, ws->hht.d_ay_pre, ws->n_fy, stream, "rest.hht.ay") &&
             ws_d2d_async(ctx, ws->hht.d_az, ws->hht.d_az_pre, ws->n_fz, stream, "rest.hht.az");
        ws->hht.accel_initialized = ws->hht.accel_init_pre;
    }
    if (ok && ws->d_cell_pressure != nullptr && ws->d_cell_pressure_pre != nullptr) {
        ok = ws_d2d_async(ctx, ws->d_cell_pressure, ws->d_cell_pressure_pre, ws->n_cells, stream, "rest.p_pre");
        ws->cell_pressure_valid = ws->cell_pressure_valid_pre;
    }
    if (ok && ws->v22.has_v22) {
        ok = elasto_v22_snapshot_copy_async(ctx, 1, stream);
    }
    if (ok && ws->piezo.active && ws->piezo.n_dof > 0u &&
        ws->piezo.d_phi_dofs != nullptr && ws->piezo.d_phi_dofs_pre != nullptr) {
        ok = ws_d2d_async(ctx, ws->piezo.d_phi_dofs, ws->piezo.d_phi_dofs_pre, ws->piezo.n_dof, stream, "rest.phi_pre");
    }
    ws->bdf2_valid_steps = ws->bdf2_valid_steps_pre;
    ws->bdf2_last_dt = ws->bdf2_last_dt_pre;
    ws->forces_valid = ws->forces_valid_pre;
    ws->subcycle_step_id = ws->subcycle_step_id_pre;
    return ok;
}

bool elasto_snapshot_state_to_pred(Context &ctx, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    bool ok = copy_padded_fp64_async(ctx, *ws, ws->u_pred, ws->u, stream, "snap.u_pred") &&
              copy_padded_fp64_async(ctx, *ws, ws->v_pred, ws->v, stream, "snap.v_pred") &&
              ws_d2d_async(ctx, ws->d_fx_pred, ws->d_fx, ws->n_fx, stream, "snap.fx_pred") &&
              ws_d2d_async(ctx, ws->d_fy_pred, ws->d_fy, ws->n_fy, stream, "snap.fy_pred") &&
              ws_d2d_async(ctx, ws->d_fz_pred, ws->d_fz, ws->n_fz, stream, "snap.fz_pred") &&
              ws_d2d_async(ctx, ws->d_bdy_ghost_gamma_pred, ws->d_bdy_ghost_gamma_buf, ws->n_ghost, stream, "snap.g_pred") &&
              ws_d2d_async(ctx, ws->d_bdy_eps_hist_pred, ws->d_bdy_eps_hist_buf, 2u * ws->n_ghost, stream, "snap.h_pred") &&
              copy_pml_state_async(ctx, *ws, 2, stream);
    if (ok && ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        ok = copy_padded_fp32_async(ctx, *ws, ws->du_pred_fp32, ws->du_fp32, stream, "snap.du32_pred") &&
             copy_padded_fp32_async(ctx, *ws, ws->v_pred_fp32, ws->v_fp32, stream, "snap.v32_pred");
    }
    if (ok && ws->imex_z.initialized) {
        ok = ws_d2d_async(ctx, ws->imex_z.d_u_prev_pred_x, ws->imex_z.d_u_prev_x, ws->n_fx, stream, "snap.imex.pred.x") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_pred_y, ws->imex_z.d_u_prev_y, ws->n_fy, stream, "snap.imex.pred.y") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_pred_z, ws->imex_z.d_u_prev_z, ws->n_fz, stream, "snap.imex.pred.z");
        ws->imex_z.has_u_prev_pred = ws->imex_z.has_u_prev;
        ws->imex_z.cached_dt_pred = ws->imex_z.cached_dt;
    }
    if (ok && ws->hht.initialized) {
        ok = ws_d2d_async(ctx, ws->hht.d_ax_pred, ws->hht.d_ax, ws->n_fx, stream, "snap.hht.pred.ax") &&
             ws_d2d_async(ctx, ws->hht.d_ay_pred, ws->hht.d_ay, ws->n_fy, stream, "snap.hht.pred.ay") &&
             ws_d2d_async(ctx, ws->hht.d_az_pred, ws->hht.d_az, ws->n_fz, stream, "snap.hht.pred.az");
        ws->hht.accel_init_pred = ws->hht.accel_initialized;
    }
    if (ok && ws->d_cell_pressure != nullptr && ws->d_cell_pressure_pred != nullptr) {
        ok = ws_d2d_async(ctx, ws->d_cell_pressure_pred, ws->d_cell_pressure, ws->n_cells, stream, "snap.p_pred");
        ws->cell_pressure_valid_pred = ws->cell_pressure_valid;
    }
    if (ok && ws->v22.has_v22) {
        ok = elasto_v22_snapshot_copy_async(ctx, 2, stream);
    }
    if (ok && ws->piezo.active && ws->piezo.n_dof > 0u &&
        ws->piezo.d_phi_dofs != nullptr && ws->piezo.d_phi_dofs_pred != nullptr) {
        ok = ws_d2d_async(ctx, ws->piezo.d_phi_dofs_pred, ws->piezo.d_phi_dofs, ws->piezo.n_dof, stream, "snap.phi_pred");
    }
    ws->bdf2_valid_steps_pred = ws->bdf2_valid_steps;
    ws->bdf2_last_dt_pred = ws->bdf2_last_dt;
    ws->forces_valid_pred = ws->forces_valid;
    ws->subcycle_step_id_pred = ws->subcycle_step_id;
    return ok;
}

bool elasto_restore_state_from_pred(Context &ctx, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    bool ok = copy_padded_fp64_async(ctx, *ws, ws->u, ws->u_pred, stream, "rest.u_pred") &&
              copy_padded_fp64_async(ctx, *ws, ws->v, ws->v_pred, stream, "rest.v_pred") &&
              ws_d2d_async(ctx, ws->d_fx, ws->d_fx_pred, ws->n_fx, stream, "rest.fx_pred") &&
              ws_d2d_async(ctx, ws->d_fy, ws->d_fy_pred, ws->n_fy, stream, "rest.fy_pred") &&
              ws_d2d_async(ctx, ws->d_fz, ws->d_fz_pred, ws->n_fz, stream, "rest.fz_pred") &&
              ws_d2d_async(ctx, ws->d_bdy_ghost_gamma_buf, ws->d_bdy_ghost_gamma_pred, ws->n_ghost, stream, "rest.g_pred") &&
              ws_d2d_async(ctx, ws->d_bdy_eps_hist_buf, ws->d_bdy_eps_hist_pred, 2u * ws->n_ghost, stream, "rest.h_pred") &&
              copy_pml_state_async(ctx, *ws, 3, stream);
    if (ok && ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        ok = copy_padded_fp32_async(ctx, *ws, ws->du_fp32, ws->du_pred_fp32, stream, "rest.du32_pred") &&
             copy_padded_fp32_async(ctx, *ws, ws->v_fp32, ws->v_pred_fp32, stream, "rest.v32_pred");
    }
    if (ok && ws->imex_z.initialized) {
        ok = ws_d2d_async(ctx, ws->imex_z.d_u_prev_x, ws->imex_z.d_u_prev_pred_x, ws->n_fx, stream, "rest.imex.pred.x") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_y, ws->imex_z.d_u_prev_pred_y, ws->n_fy, stream, "rest.imex.pred.y") &&
             ws_d2d_async(ctx, ws->imex_z.d_u_prev_z, ws->imex_z.d_u_prev_pred_z, ws->n_fz, stream, "rest.imex.pred.z");
        ws->imex_z.has_u_prev = ws->imex_z.has_u_prev_pred;
        ws->imex_z.cached_dt = ws->imex_z.cached_dt_pred;
    }
    if (ok && ws->hht.initialized) {
        ok = ws_d2d_async(ctx, ws->hht.d_ax, ws->hht.d_ax_pred, ws->n_fx, stream, "rest.hht.pred.ax") &&
             ws_d2d_async(ctx, ws->hht.d_ay, ws->hht.d_ay_pred, ws->n_fy, stream, "rest.hht.pred.ay") &&
             ws_d2d_async(ctx, ws->hht.d_az, ws->hht.d_az_pred, ws->n_fz, stream, "rest.hht.pred.az");
        ws->hht.accel_initialized = ws->hht.accel_init_pred;
    }
    if (ok && ws->d_cell_pressure != nullptr && ws->d_cell_pressure_pred != nullptr) {
        ok = ws_d2d_async(ctx, ws->d_cell_pressure, ws->d_cell_pressure_pred, ws->n_cells, stream, "rest.p_pred");
        ws->cell_pressure_valid = ws->cell_pressure_valid_pred;
    }
    if (ok && ws->v22.has_v22) {
        ok = elasto_v22_snapshot_copy_async(ctx, 3, stream);
    }
    if (ok && ws->piezo.active && ws->piezo.n_dof > 0u &&
        ws->piezo.d_phi_dofs != nullptr && ws->piezo.d_phi_dofs_pred != nullptr) {
        ok = ws_d2d_async(ctx, ws->piezo.d_phi_dofs, ws->piezo.d_phi_dofs_pred, ws->piezo.n_dof, stream, "rest.phi_pred");
    }
    ws->bdf2_valid_steps = ws->bdf2_valid_steps_pred;
    ws->bdf2_last_dt = ws->bdf2_last_dt_pred;
    ws->forces_valid = ws->forces_valid_pred;
    ws->subcycle_step_id = ws->subcycle_step_id_pred;
    return ok;
}

/* ── Mechanical State Checkpoint Serialization (used by llg_checkpoint.cpp & C ABI) ── */

struct MechCheckpointBlockHeader {
    uint64_t magic;
    uint64_t padded_fx;
    uint64_t padded_fy;
    uint64_t padded_fz;
    uint64_t n_ghost;
    uint64_t pml_doubles;
    uint32_t bdf2_valid_steps;
    uint32_t subcycle_step_id;
    uint32_t flags; /* bit0=forces_valid, bit1=imex_has_u_prev, bit2=hht_accel_init */
    uint32_t reserved;
    double bdf2_last_dt;
    double imex_cached_dt;
};

static uint64_t pml_total_doubles(const ElastodynamicsDeviceWorkspace &ws) {
    if (!ws.pml.enabled) return 0u;
    return 3u * ws.n_cells +
           2u * (ws.n_edges[0] + ws.n_edges[1] + ws.n_edges[2]) +
           3u * (ws.n_fx + ws.n_fy + ws.n_fz);
}

uint64_t elasto_checkpoint_payload_bytes(const Context &ctx) {
    const auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return 0u;
    const uint64_t uv_doubles = 2u * (ws->padded_fx_count + ws->padded_fy_count + ws->padded_fz_count);
    const uint64_t force_doubles = ws->n_fx + ws->n_fy + ws->n_fz;
    const uint64_t ghost_doubles = 3u * ws->n_ghost; /* ghost_eps + 2*bdf2_hist */
    const uint64_t pml_d = pml_total_doubles(*ws);
    const uint64_t imex_d = ws->imex_z.initialized ? (ws->n_fx + ws->n_fy + ws->n_fz) : 0u;
    const uint64_t hht_d = ws->hht.initialized ? (ws->n_fx + ws->n_fy + ws->n_fz) : 0u;
    return sizeof(MechCheckpointBlockHeader) +
           (uv_doubles + force_doubles + ghost_doubles + pml_d + imex_d + hht_d) * sizeof(double);
}

bool elasto_checkpoint_validate_raw(const Context &ctx, const std::byte *src, uint64_t bytes) {
    const auto *ws = ctx.elasto_ws;
    if (ws == nullptr) {
        return bytes == 0u;
    }
    if (src == nullptr) return false;
    const uint64_t needed = elasto_checkpoint_payload_bytes(ctx);
    if (bytes != needed || bytes < sizeof(MechCheckpointBlockHeader)) return false;

    MechCheckpointBlockHeader hdr{};
    std::memcpy(&hdr, src, sizeof(hdr));
    if (hdr.magic != UINT64_C(0x464d4d4543484350) ||
        hdr.padded_fx != ws->padded_fx_count ||
        hdr.padded_fy != ws->padded_fy_count ||
        hdr.padded_fz != ws->padded_fz_count ||
        hdr.n_ghost != ws->n_ghost ||
        hdr.pml_doubles != pml_total_doubles(*ws) ||
        !std::isfinite(hdr.bdf2_last_dt) ||
        !std::isfinite(hdr.imex_cached_dt)) {
        return false;
    }
    return true;
}

bool elasto_checkpoint_export_raw(Context &ctx, std::byte *dst, uint64_t capacity) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    const uint64_t needed = elasto_checkpoint_payload_bytes(ctx);
    if (capacity < needed) return false;

    /* Ensure FP64 shadow reflects live FP32 incremental state before export! */
    if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        if (!elasto_sync_fp64_from_fp32(ctx, nullptr)) return false;
    }

    MechCheckpointBlockHeader hdr{};
    hdr.magic = UINT64_C(0x464d4d4543484350); /* "FMMECHCP" */
    hdr.padded_fx = ws->padded_fx_count;
    hdr.padded_fy = ws->padded_fy_count;
    hdr.padded_fz = ws->padded_fz_count;
    hdr.n_ghost = ws->n_ghost;
    hdr.pml_doubles = pml_total_doubles(*ws);
    hdr.bdf2_valid_steps = ws->bdf2_valid_steps;
    hdr.subcycle_step_id = ws->subcycle_step_id;
    hdr.flags = (ws->forces_valid ? 1u : 0u) |
                (ws->imex_z.has_u_prev ? 2u : 0u) |
                (ws->hht.accel_initialized ? 4u : 0u);
    hdr.bdf2_last_dt = ws->bdf2_last_dt;
    hdr.imex_cached_dt = ws->imex_z.cached_dt;
    std::memcpy(dst, &hdr, sizeof(hdr));
    uint64_t off = sizeof(hdr);

    auto write_dev = [&](const double *d_ptr, uint64_t cnt) -> bool {
        if (cnt == 0u) return true;
        const size_t bytes = static_cast<size_t>(cnt) * sizeof(double);
        if (fullmag_fdm_receipt_cuda_memcpy(ctx, dst + off, d_ptr, bytes, cudaMemcpyDeviceToHost) != cudaSuccess) {
            return false;
        }
        off += bytes;
        return true;
    };

    if (!write_dev(ws->u.x, ws->padded_fx_count) ||
        !write_dev(ws->u.y, ws->padded_fy_count) ||
        !write_dev(ws->u.z, ws->padded_fz_count) ||
        !write_dev(ws->v.x, ws->padded_fx_count) ||
        !write_dev(ws->v.y, ws->padded_fy_count) ||
        !write_dev(ws->v.z, ws->padded_fz_count) ||
        !write_dev(ws->d_fx, ws->n_fx) ||
        !write_dev(ws->d_fy, ws->n_fy) ||
        !write_dev(ws->d_fz, ws->n_fz) ||
        !write_dev(ws->d_bdy_ghost_gamma_buf, ws->n_ghost) ||
        !write_dev(ws->d_bdy_eps_hist_buf, 2u * ws->n_ghost)) {
        return false;
    }
    if (ws->pml.enabled) {
        if (!write_dev(ws->pml.psi_cell_eps, 3u * ws->n_cells) ||
            !write_dev(ws->pml.psi_edge_gamma[0], 2u * ws->n_edges[0]) ||
            !write_dev(ws->pml.psi_edge_gamma[1], 2u * ws->n_edges[1]) ||
            !write_dev(ws->pml.psi_edge_gamma[2], 2u * ws->n_edges[2]) ||
            !write_dev(ws->pml.psi_face_x, 3u * ws->n_fx) ||
            !write_dev(ws->pml.psi_face_y, 3u * ws->n_fy) ||
            !write_dev(ws->pml.psi_face_z, 3u * ws->n_fz)) {
            return false;
        }
    }
    if (ws->imex_z.initialized) {
        if (!write_dev(ws->imex_z.d_u_prev_x, ws->n_fx) ||
            !write_dev(ws->imex_z.d_u_prev_y, ws->n_fy) ||
            !write_dev(ws->imex_z.d_u_prev_z, ws->n_fz)) {
            return false;
        }
    }
    if (ws->hht.initialized) {
        if (!write_dev(ws->hht.d_ax, ws->n_fx) ||
            !write_dev(ws->hht.d_ay, ws->n_fy) ||
            !write_dev(ws->hht.d_az, ws->n_fz)) {
            return false;
        }
    }
    return off == needed;
}

bool elasto_checkpoint_import_raw(Context &ctx, const std::byte *src, uint64_t bytes) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return (bytes == 0u);
    if (!elasto_checkpoint_validate_raw(ctx, src, bytes)) {
        return false;
    }

    const uint64_t needed = elasto_checkpoint_payload_bytes(ctx);
    MechCheckpointBlockHeader hdr{};
    std::memcpy(&hdr, src, sizeof(hdr));

    /* Snapshot live state before device writes so any copy failure rolls back cleanly */
    if (!elasto_snapshot_state_to_pre_step(ctx, nullptr)) {
        return false;
    }

    uint64_t off = sizeof(hdr);
    auto read_dev = [&](double *d_ptr, uint64_t cnt) -> bool {
        if (cnt == 0u) return true;
        const size_t sz = static_cast<size_t>(cnt) * sizeof(double);
        if (fullmag_fdm_receipt_cuda_memcpy(ctx, d_ptr, src + off, sz, cudaMemcpyHostToDevice) != cudaSuccess) {
            return false;
        }
        off += sz;
        return true;
    };

    bool ok =
        read_dev(ws->u.x, ws->padded_fx_count) &&
        read_dev(ws->u.y, ws->padded_fy_count) &&
        read_dev(ws->u.z, ws->padded_fz_count) &&
        read_dev(ws->v.x, ws->padded_fx_count) &&
        read_dev(ws->v.y, ws->padded_fy_count) &&
        read_dev(ws->v.z, ws->padded_fz_count) &&
        read_dev(ws->d_fx, ws->n_fx) &&
        read_dev(ws->d_fy, ws->n_fy) &&
        read_dev(ws->d_fz, ws->n_fz) &&
        read_dev(ws->d_bdy_ghost_gamma_buf, ws->n_ghost) &&
        read_dev(ws->d_bdy_eps_hist_buf, 2u * ws->n_ghost);
    if (ok && ws->pml.enabled) {
        ok = read_dev(ws->pml.psi_cell_eps, 3u * ws->n_cells) &&
             read_dev(ws->pml.psi_edge_gamma[0], 2u * ws->n_edges[0]) &&
             read_dev(ws->pml.psi_edge_gamma[1], 2u * ws->n_edges[1]) &&
             read_dev(ws->pml.psi_edge_gamma[2], 2u * ws->n_edges[2]) &&
             read_dev(ws->pml.psi_face_x, 3u * ws->n_fx) &&
             read_dev(ws->pml.psi_face_y, 3u * ws->n_fy) &&
             read_dev(ws->pml.psi_face_z, 3u * ws->n_fz);
    }
    if (ok && ws->imex_z.initialized) {
        ok = read_dev(ws->imex_z.d_u_prev_x, ws->n_fx) &&
             read_dev(ws->imex_z.d_u_prev_y, ws->n_fy) &&
             read_dev(ws->imex_z.d_u_prev_z, ws->n_fz);
    }
    if (ok && ws->hht.initialized) {
        ok = read_dev(ws->hht.d_ax, ws->n_fx) &&
             read_dev(ws->hht.d_ay, ws->n_fy) &&
             read_dev(ws->hht.d_az, ws->n_fz);
    }
    if (!ok || off != needed) {
        (void)elasto_restore_state_from_pre_step(ctx, nullptr);
        return false;
    }
    ws->bdf2_valid_steps = hdr.bdf2_valid_steps;
    ws->bdf2_last_dt = hdr.bdf2_last_dt;
    ws->subcycle_step_id = hdr.subcycle_step_id;
    ws->forces_valid = (hdr.flags & 1u) != 0u;
    ws->imex_z.has_u_prev = (hdr.flags & 2u) != 0u;
    ws->imex_z.cached_dt = hdr.imex_cached_dt;
    ws->hht.accel_initialized = (hdr.flags & 4u) != 0u;
    if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        if (!elasto_sync_fp32_from_fp64(ctx, nullptr)) {
            (void)elasto_restore_state_from_pre_step(ctx, nullptr);
            return false;
        }
    }
    return true;
}

/* ── C-API Bridge Helpers (invoked from backends/fdm/api/c_api.cpp) ── */

bool elasto_bind_workspace_ext_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext_c)
{
    if (ext_c == nullptr) {
        return elasto_bind_workspace(ctx, desc, nullptr);
    }
    ElastodynamicsExtendedBinding ext{};
    ext.magnetic_quadrature = mel::magnetic_extension(ext_c);
    for (int a = 0; a < 3; ++a) {
        ext.mech_origin_m[a] = ext_c->mech_origin_m[a];
        ext.mag_subgrid_offset[a] = ext_c->mag_subgrid_offset[a];
        ext.periodic_override[a] = ext_c->periodic_override[a];
    }
    ext.dt_mech_s = ext_c->dt_mech_s;
    ext.solver_override = ext_c->solver_override;
    ext.has_periodic_override = (ext_c->has_periodic_override != 0u);
    ext.plane_stress_2d = (ext_c->plane_stress_2d != 0u);
    ext.include_rotation = (ext_c->include_rotation != 0u);
    ext.thermal_bath = (ext_c->thermal_bath != 0u);
    ext.temperature_k = ext_c->temperature_k;
    ext.thermal_seed = ext_c->thermal_seed;
    ext.material_id_u16 = ext_c->material_id_u16;
    ext.theta_cell_override = ext_c->theta_cell_override;
    ext.mat_ms = ext_c->mat_ms;
    ext.mat_beta_k = ext_c->mat_beta_k;
    ext.mat_alpha_z = ext_c->mat_alpha_z;
    ext.mat_alpha_kv_z = ext_c->mat_alpha_kv_z;
    ext.mat_delta_kc1_ms = ext_c->mat_delta_kc1_ms;
    ext.mat_theta_c = ext_c->mat_theta_c;
    ext.mat_crystal_rot = ext_c->mat_crystal_rot;
    ext.mat_mel_law_kind = ext_c->mat_mel_law_kind;
    ext.mat_b3 = ext_c->mat_b3;
    ext.mat_b4 = ext_c->mat_b4;
    ext.mat_iso_b = ext_c->mat_iso_b;
    ext.mat_include_rotation = ext_c->mat_include_rotation;
    ext.mat_is_ferromagnet = ext_c->mat_is_ferromagnet;
    ext.mat_aniso_ref_stress_free = ext_c->mat_aniso_ref_stress_free;
    ext.mat_thermal_bath = ext_c->mat_thermal_bath;
    ext.mat_ku1 = ext_c->mat_ku1;
    ext.mat_ku2 = ext_c->mat_ku2;
    ext.mat_u_axis = ext_c->mat_u_axis;
    ext.mat_kc1 = ext_c->mat_kc1;
    ext.mat_kc2 = ext_c->mat_kc2;
    ext.mat_kc3 = ext_c->mat_kc3;
    ext.mat_c1 = ext_c->mat_c1;
    ext.mat_c2 = ext_c->mat_c2;
    ext.mat_c3 = ext_c->mat_c3;
    ext.mat_has_uniaxial = ext_c->mat_has_uniaxial;
    ext.mat_has_cubic = ext_c->mat_has_cubic;
    ext.bc_kind_override = ext_c->bc_kind_override;
    ext.bc_pml_width_m = ext_c->bc_pml_width_m;
    ext.bc_vec_values = ext_c->bc_vec_values;
    ext.bc_impedance_vals = ext_c->bc_impedance_vals;
    ext.bc_faces_mask = ext_c->bc_faces_mask;
    ext.bc_owner_material_id = ext_c->bc_owner_material_id;
    ext.abl_face_x = ext_c->abl_face_x;
    ext.abl_face_y = ext_c->abl_face_y;
    ext.abl_face_z = ext_c->abl_face_z;
    ext.static_cell_stress_voigt = ext_c->static_cell_stress_voigt;
    ext.static_face_force_x = ext_c->static_face_force_x;
    ext.static_face_force_y = ext_c->static_face_force_y;
    ext.static_face_force_z = ext_c->static_face_force_z;
    ext.push_entry_count = ext_c->push_entry_count;
    ext.push_offsets = ext_c->push_offsets;
    ext.push_layer_idx = ext_c->push_layer_idx;
    ext.push_mag_cell = ext_c->push_mag_cell;
    ext.push_weights = ext_c->push_weights;
    ext.pull_layer_count = ext_c->pull_layer_count;
    ext.pull_offsets = ext_c->pull_offsets;
    ext.pull_mech_cell = ext_c->pull_mech_cell;
    ext.pull_weights = ext_c->pull_weights;
    ext.pull_layer_cell_counts = ext_c->pull_layer_cell_counts;
    ext.drive_meta_count = ext_c->drive_meta_count;
    ext.drive_table_count = ext_c->drive_table_count;
    ext.drive_table_t = ext_c->drive_table_t;
    ext.drive_table_v = ext_c->drive_table_v;
    ext.drive_face_count = ext_c->drive_face_count;
    ext.drive_ghost_count = ext_c->drive_ghost_count;
    ext.drive_cell_count = ext_c->drive_cell_count;
    static_assert(sizeof(DeviceAcousticDriveMeta) == sizeof(fullmag_fdm_drive_meta_v1), "drive meta layout");
    static_assert(sizeof(DeviceDriveFaceEntry) == sizeof(fullmag_fdm_drive_face_entry_v1), "drive face layout");
    static_assert(sizeof(DeviceDriveGhostEntry) == sizeof(fullmag_fdm_drive_ghost_entry_v1), "drive ghost layout");
    static_assert(sizeof(DeviceDriveCellStressEntry) == sizeof(fullmag_fdm_drive_cell_entry_v1), "drive cell layout");
    ext.drive_meta = reinterpret_cast<const DeviceAcousticDriveMeta *>(ext_c->drive_meta);
    ext.drive_face_entries = reinterpret_cast<const DeviceDriveFaceEntry *>(ext_c->drive_face_entries);
    ext.drive_ghost_entries = reinterpret_cast<const DeviceDriveGhostEntry *>(ext_c->drive_ghost_entries);
    ext.drive_cell_entries = reinterpret_cast<const DeviceDriveCellStressEntry *>(ext_c->drive_cell_entries);
    return elasto_bind_workspace(ctx, desc, &ext);
}

int elasto_get_mech_checkpoint_v1_struct(
    Context &ctx,
    fullmag_fdm_mech_checkpoint_v1 *out_ckpt)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) {
        ctx.last_error = "fullmag_fdm_get_mech_checkpoint_v1: elastodynamics workspace not bound";
        return FULLMAG_FDM_ERR_INVALID;
    }
    const uint64_t pitched_total = ws->padded_fx_count + ws->padded_fy_count + ws->padded_fz_count;
    const uint64_t raw_bytes = elasto_checkpoint_payload_bytes(ctx);
    if (out_ckpt->u_xyz_host == nullptr && out_ckpt->v_xyz_host == nullptr && out_ckpt->pml_psi_host == nullptr) {
        out_ckpt->pitched_element_count = pitched_total;
        out_ckpt->pml_psi_bytes = raw_bytes;
        return FULLMAG_FDM_OK;
    }
    if (out_ckpt->u_xyz_host != nullptr && out_ckpt->v_xyz_host != nullptr) {
        if (out_ckpt->pitched_element_count < pitched_total) {
            ctx.last_error = "fullmag_fdm_get_mech_checkpoint_v1: pitched_element_count too small";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
            if (!elasto_sync_fp64_from_fp32(ctx, nullptr)) return FULLMAG_FDM_ERR_CUDA;
        }
        double *u_dst = static_cast<double *>(out_ckpt->u_xyz_host);
        double *v_dst = static_cast<double *>(out_ckpt->v_xyz_host);
        if (!ws_d2h(ctx, u_dst, ws->u.x, ws->padded_fx_count, "ckpt.u.x") ||
            !ws_d2h(ctx, u_dst + ws->padded_fx_count, ws->u.y, ws->padded_fy_count, "ckpt.u.y") ||
            !ws_d2h(ctx, u_dst + ws->padded_fx_count + ws->padded_fy_count, ws->u.z, ws->padded_fz_count, "ckpt.u.z") ||
            !ws_d2h(ctx, v_dst, ws->v.x, ws->padded_fx_count, "ckpt.v.x") ||
            !ws_d2h(ctx, v_dst + ws->padded_fx_count, ws->v.y, ws->padded_fy_count, "ckpt.v.y") ||
            !ws_d2h(ctx, v_dst + ws->padded_fx_count + ws->padded_fy_count, ws->v.z, ws->padded_fz_count, "ckpt.v.z")) {
            return FULLMAG_FDM_ERR_CUDA;
        }
    }
    if (out_ckpt->pml_psi_host != nullptr) {
        if (out_ckpt->pml_psi_bytes < raw_bytes) {
            ctx.last_error = "fullmag_fdm_get_mech_checkpoint_v1: pml_psi_bytes too small";
            return FULLMAG_FDM_ERR_INVALID;
        }
        if (!elasto_checkpoint_export_raw(
                ctx, reinterpret_cast<std::byte *>(out_ckpt->pml_psi_host), out_ckpt->pml_psi_bytes)) {
            return FULLMAG_FDM_ERR_CUDA;
        }
    }
    return FULLMAG_FDM_OK;
}

int elasto_set_mech_checkpoint_v1_struct(
    Context &ctx,
    const fullmag_fdm_mech_checkpoint_v1 *ckpt)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) {
        ctx.last_error = "fullmag_fdm_set_mech_checkpoint_v1: elastodynamics workspace not bound";
        return FULLMAG_FDM_ERR_INVALID;
    }
    if (ckpt->pml_psi_host != nullptr && ckpt->pml_psi_bytes > 0u) {
        if (!elasto_checkpoint_import_raw(
                ctx, reinterpret_cast<const std::byte *>(ckpt->pml_psi_host), ckpt->pml_psi_bytes)) {
            return FULLMAG_FDM_ERR_ABI;
        }
        return FULLMAG_FDM_OK;
    }
    const uint64_t pitched_total = ws->padded_fx_count + ws->padded_fy_count + ws->padded_fz_count;
    if (ckpt->u_xyz_host != nullptr && ckpt->v_xyz_host != nullptr &&
        ckpt->pitched_element_count == pitched_total) {
        const double *u_src = static_cast<const double *>(ckpt->u_xyz_host);
        const double *v_src = static_cast<const double *>(ckpt->v_xyz_host);
        if (!ws_h2d(ctx, ws->u.x, u_src, ws->padded_fx_count, "ckpt.set.u.x") ||
            !ws_h2d(ctx, ws->u.y, u_src + ws->padded_fx_count, ws->padded_fy_count, "ckpt.set.u.y") ||
            !ws_h2d(ctx, ws->u.z, u_src + ws->padded_fx_count + ws->padded_fy_count, ws->padded_fz_count, "ckpt.set.u.z") ||
            !ws_h2d(ctx, ws->v.x, v_src, ws->padded_fx_count, "ckpt.set.v.x") ||
            !ws_h2d(ctx, ws->v.y, v_src + ws->padded_fx_count, ws->padded_fy_count, "ckpt.set.v.y") ||
            !ws_h2d(ctx, ws->v.z, v_src + ws->padded_fx_count + ws->padded_fy_count, ws->padded_fz_count, "ckpt.set.v.z")) {
            return FULLMAG_FDM_ERR_CUDA;
        }
        ws->forces_valid = false;
        if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
            if (!elasto_sync_fp32_from_fp64(ctx, nullptr)) return FULLMAG_FDM_ERR_CUDA;
        }
        return FULLMAG_FDM_OK;
    }
    ctx.last_error = "fullmag_fdm_set_mech_checkpoint_v1: invalid payload pointers or element count";
    return FULLMAG_FDM_ERR_INVALID;
}

/* ── Kernel-Level GPU Mechanics Verification Probes (`fullmag_fdm_gpu_mechanics_probe_v1`) ── */

namespace {

static void fill_cubic_upper21(double c11, double c12, double c44, double out21[21]) {
    double c[6][6]{};
    c[0][0] = c[1][1] = c[2][2] = c11;
    c[0][1] = c[1][0] = c[0][2] = c[2][0] = c[1][2] = c[2][1] = c12;
    c[3][3] = c[4][4] = c[5][5] = c44;
    int idx = 0;
    for (int i = 0; i < 6; ++i) {
        for (int j = i; j < 6; ++j) out21[idx++] = c[i][j];
    }
}

static fullmag_fdm_plan_desc_v2 make_minimal_probe_plan(
    uint32_t nx, uint32_t ny, uint32_t nz,
    double dx, double dy, double dz,
    double ms, double aex, double alpha,
    double dt_s, fullmag_fdm_integrator integrator, int adaptive)
{
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid.nx = nx;
    plan.base.grid.ny = ny;
    plan.base.grid.nz = nz;
    plan.base.grid.dx = dx;
    plan.base.grid.dy = dy;
    plan.base.grid.dz = dz;
    plan.base.material.saturation_magnetisation = ms;
    plan.base.material.exchange_stiffness = aex;
    plan.base.material.damping = alpha;
    plan.base.material.gyromagnetic_ratio = 2.211e5;
    plan.base.integrator = integrator;
    plan.base.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.base.enable_demag = 0;
    plan.base.enable_exchange = 1;
    plan.base.has_external_field = 1;
    plan.base.external_field_am[0] = 6.0e4;
    plan.base.external_field_am[1] = 1.5e4;
    plan.base.external_field_am[2] = 0.0;
    plan.base.stats_mode = FULLMAG_FDM_STATS_FULL;
    plan.base.stats_stride = 1u;
    plan.time_policy.adaptive_enabled = adaptive;
    plan.time_policy.adaptive_tolerance_mode = FULLMAG_FDM_ADAPTIVE_ADVANCED;
    plan.time_policy.adaptive_atol = 1.0e-7;
    plan.time_policy.adaptive_rtol = 1.0e-7;
    plan.time_policy.adaptive_dt_min = 1.0e-16;
    plan.time_policy.adaptive_dt_max = dt_s * 2.0;
    plan.time_policy.adaptive_safety = 0.9;
    plan.time_policy.adaptive_growth_limit = 2.0;
    plan.time_policy.adaptive_shrink_limit = 0.2;
    return plan;
}

static bool probe_imex_z_bilayer_5000(std::string &out_json, std::string &err_out) {
    /* Thin bilayer: nx=4, ny=4, nz=8, dx=dy=25 nm, dz=0.25 nm (aspect ratio 100!)
     * ALL four headline metrics (5000-step lossless, 5000-step full aniso KV,
     * resolved PC2 O(dt^2), and stiff KV O(dt)) are measured strictly on REAL GPU
     * production kernels (`elasto_imex_z_substep_fp64`) — ZERO CPU toy substitutes! */
    const uint32_t nx = 4u, ny = 4u, nz = 8u;
    const double dx = 25.0e-9, dy = 25.0e-9, dz = 0.25e-9;
    const uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;
    const double c_p_max = std::sqrt(269.0e9 / 5170.0); /* YIG: 7213.4 m/s */
    const double dt_imex_z = 1.0 / (c_p_max * std::sqrt(1.0 / (dx * dx) + 1.0 / (dy * dy)));
    const double dt_90 = 0.90 * dt_imex_z;

    auto run_bilayer_gpu = [&](bool with_aniso_kv, double eta0, bool with_top_traction,
                               double dt_step, int n_steps,
                               std::vector<double> &u_final_out, double &e_init_out,
                               double &e_max_out, double &e_end_out,
                               uint64_t &step_allocs_out) -> bool {
        fullmag_fdm_plan_desc_v2 plan = make_minimal_probe_plan(
            nx, ny, nz, dx, dy, dz, 140.0e3, 3.7e-12, 0.01, dt_step, FULLMAG_FDM_INTEGRATOR_RK4, 0);
        std::vector<double> m0(3u * n_cells, 0.0);
        for (uint64_t c = 0; c < n_cells; ++c) {
            m0[3u * c + 0u] = 1.0;
        }
        plan.base.initial_magnetization_xyz = m0.data();
        plan.base.initial_magnetization_len = m0.size();
        fullmag_fdm_backend *handle = fullmag_fdm_backend_create_time_policy_v2(&plan);
        if (handle == nullptr) {
            err_out = "imex_z probe: failed to create FDM GPU backend";
            return false;
        }
        auto *ctx = reinterpret_cast<Context *>(handle);

        /* Build 2-material thin bilayer: bottom 4 cells YIG, top 4 cells GGG */
        fullmag_fdm_elastic_material_v1 mats[2]{};
        mats[0].density_kg_m3 = 5170.0;
        fill_cubic_upper21(269.0e9, 107.7e9, 76.4e9, mats[0].c_voigt_upper_pa);
        mats[1].density_kg_m3 = 7080.0;
        fill_cubic_upper21(285.0e9, 114.0e9, 90.0e9, mats[1].c_voigt_upper_pa);

        double alpha_kv_z_arr[2] = {2.0, 2.0};
        if (with_aniso_kv) {
            /* Exact Audit 06 §1.2 full anisotropic Kelvin-Voigt: diag = eta0, off = 0.9 * eta0
             * (includes shear-normal [2][3],[2][4] AND shear-shear [3][4] coupling!) */
            double eta_mat[6][6]{};
            for (int i = 0; i < 6; ++i) eta_mat[i][i] = eta0;
            eta_mat[2][3] = eta_mat[3][2] = 0.9 * eta0;
            eta_mat[2][4] = eta_mat[4][2] = 0.9 * eta0;
            eta_mat[3][4] = eta_mat[4][3] = 0.9 * eta0;
            int idx = 0;
            for (int i = 0; i < 6; ++i) {
                for (int j = i; j < 6; ++j) {
                    mats[0].eta_voigt_upper_pas[idx] = eta_mat[i][j];
                    mats[1].eta_voigt_upper_pas[idx] = eta_mat[i][j];
                    ++idx;
                }
            }
            /* alpha_KV_z = max(2.0, 2.0 * lambda_max([[1,0.9,0.9],[0.9,1,0.9],[0.9,0.9,1]])) = 5.6 */
            alpha_kv_z_arr[0] = 5.6;
            alpha_kv_z_arr[1] = 5.6;
        }

        std::vector<uint8_t> domain_mask(n_cells, 1u);
        std::vector<uint8_t> mat_id(n_cells, 1u);
        for (uint32_t iz = 0; iz < nz; ++iz) {
            for (uint32_t iy = 0; iy < ny; ++iy) {
                for (uint32_t ix = 0; ix < nx; ++ix) {
                    const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                    mat_id[c] = (iz < 4u) ? 1u : 2u;
                }
            }
        }
        fullmag_fdm_mech_bc_desc_v1 bcs[2]{};
        bcs[0].face_id = 4u; /* z- */
        bcs[0].kind = FULLMAG_FDM_MECH_BC_CLAMPED;
        uint32_t bc_count = 1u;
        if (with_top_traction) {
            bcs[1].face_id = 5u; /* z+ */
            bcs[1].kind = FULLMAG_FDM_MECH_BC_TRACTION_DRIVE;
            bcs[1].prescribed_value[0] = 1.0e6;
            bcs[1].prescribed_value[1] = 0.7e6;
            bcs[1].prescribed_value[2] = 0.5e6;
            bc_count = 2u;
        }

        fullmag_fdm_elastodynamics_desc_v1 edesc{};
        edesc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        edesc.struct_size = sizeof(edesc);
        edesc.mode = FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI;
        edesc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
        edesc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
        edesc.mech_grid = plan.base.grid;
        edesc.cfl_safety = 0.9;
        edesc.material_count = 2u;
        edesc.materials = mats;
        edesc.domain_mask = domain_mask.data();
        edesc.material_id = mat_id.data();
        edesc.cell_count = n_cells;
        edesc.boundary_conditions = bcs;
        edesc.boundary_condition_count = bc_count;

        fullmag_fdm_elastodynamics_ext_desc_v1 ext{};
        ext.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        ext.struct_size = sizeof(ext);
        ext.dt_mech_s = dt_step;
        ext.periodic_override[0] = 1u;
        ext.periodic_override[1] = 1u;
        ext.periodic_override[2] = 0u;
        ext.has_periodic_override = 1u;
        ext.mat_alpha_kv_z = alpha_kv_z_arr;

        if (fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, &edesc, &ext) != FULLMAG_FDM_OK) {
            err_out = "imex_z probe: bind failed: " + ctx->last_error;
            fullmag_fdm_backend_destroy(handle);
            return false;
        }

        auto *ws = ctx->elasto_ws;
        if (!with_top_traction) {
            /* Seed vertical standing-wave IC directly in padded u buffers on host -> H2D */
            const double lz = static_cast<double>(nz) * dz;
            std::vector<double> ux(ws->padded_fx_count, 0.0);
            std::vector<double> uy(ws->padded_fy_count, 0.0);
            std::vector<double> uz(ws->padded_fz_count, 0.0);
            for (uint32_t iz = 0; iz < nz; ++iz) {
                const double zc = (static_cast<double>(iz) + 0.5) * dz;
                const double amp_x = 1.0e-12 * std::sin(0.5 * kPi * zc / lz);
                const double amp_y = 0.4e-12 * std::sin(0.5 * kPi * zc / lz);
                for (uint32_t iy = 0; iy < ny; ++iy) {
                    for (uint32_t ix = 0; ix < ws->fx_nx; ++ix) {
                        const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * ws->fx_nx + ix;
                        if (ws->h_faces_x[f].active && !ws->h_faces_x[f].is_dirichlet) {
                            ux[ws->idx_fx(ix, iy, iz)] = amp_x;
                        }
                    }
                    for (uint32_t ix = 0; ix < nx; ++ix) {
                        const uint64_t f = (static_cast<uint64_t>(iz) * ws->fy_ny + iy) * nx + ix;
                        if (ws->h_faces_y[f].active && !ws->h_faces_y[f].is_dirichlet) {
                            uy[ws->idx_fy(ix, iy, iz)] = amp_y;
                        }
                    }
                }
            }
            for (uint32_t iz = 0; iz < ws->fz_nz; ++iz) {
                const double zf = static_cast<double>(iz) * dz;
                const double amp_z = 0.6e-12 * std::sin(0.5 * kPi * zf / lz);
                for (uint32_t iy = 0; iy < ny; ++iy) {
                    for (uint32_t ix = 0; ix < nx; ++ix) {
                        const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                        if (ws->h_faces_z[f].active && !ws->h_faces_z[f].is_dirichlet) {
                            uz[ws->idx_fz(ix, iy, iz)] = amp_z;
                        }
                    }
                }
            }
            if (!ws_h2d(*ctx, ws->u.x, ux.data(), ws->padded_fx_count, "probe.ux") ||
                !ws_h2d(*ctx, ws->u.y, uy.data(), ws->padded_fy_count, "probe.uy") ||
                !ws_h2d(*ctx, ws->u.z, uz.data(), ws->padded_fz_count, "probe.uz")) {
                err_out = "imex_z probe: failed to upload IC";
                fullmag_fdm_backend_destroy(handle);
                return false;
            }
        }

        double e_el = 0.0, e_kin = 0.0, e_mel = 0.0, res = 0.0, max_u = 0.0, max_e = 0.0;
        if (!elasto_get_scalars(*ctx, e_el, e_kin, e_mel, res, max_u, max_e)) {
            err_out = "imex_z probe: initial energy eval failed: " + ctx->last_error;
            fullmag_fdm_backend_destroy(handle);
            return false;
        }
        e_init_out = e_el + e_kin;
        e_max_out = e_init_out;

        for (int step = 0; step < n_steps; ++step) {
            if (!elasto_imex_z_substep_fp64(
                    *ctx, ws->d_cell_m_mech, ws->d_cell_m_mech,
                    static_cast<double>(step) * dt_step, dt_step, nullptr)) {
                err_out = "imex_z probe: substep failed: " + ctx->last_error;
                fullmag_fdm_backend_destroy(handle);
                return false;
            }
            if ((step + 1) % 250 == 0 || step + 1 == n_steps) {
                if (!elasto_get_scalars(*ctx, e_el, e_kin, e_mel, res, max_u, max_e)) {
                    err_out = "imex_z probe: scalar read failed";
                    fullmag_fdm_backend_destroy(handle);
                    return false;
                }
                const double etot = e_el + e_kin;
                if (!std::isfinite(etot)) {
                    e_max_out = std::numeric_limits<double>::infinity();
                    e_end_out = std::numeric_limits<double>::infinity();
                    break;
                }
                if (etot > e_max_out) e_max_out = etot;
                e_end_out = etot;
            }
        }
        u_final_out.assign(3u * n_cells, 0.0);
        elasto_reconstruct_and_copy_field_f64(*ctx, kMechFieldU, u_final_out.data(), u_final_out.size());
        fullmag_fdm_gpu_workspace_telemetry_v1 ws_tel{};
        ws_tel.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
        ws_tel.struct_size = sizeof(ws_tel);
        fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &ws_tel);
        step_allocs_out = ws_tel.step_device_allocation_count;
        fullmag_fdm_backend_destroy(handle);
        return true;
    };

    /* 1. 5000 steps lossless on thin bilayer (dx=dy=25nm, dz=0.25nm, dt=0.90*dt_imex_z) — REAL GPU */
    std::vector<double> u_lossless;
    double e0_ll = 0.0, emax_ll = 0.0, eend_ll = 0.0;
    uint64_t allocs_ll = 0;
    if (!run_bilayer_gpu(false, 0.0, false, dt_90, 5000, u_lossless, e0_ll, emax_ll, eend_ll, allocs_ll)) return false;

    /* 2. 5000 steps full anisotropic Kelvin-Voigt (off=0.9*diag incl. [3][4], alpha_KV_z=5.6) — REAL GPU */
    std::vector<double> u_kv;
    double e0_kv = 0.0, emax_kv = 0.0, eend_kv = 0.0;
    uint64_t allocs_kv = 0;
    if (!run_bilayer_gpu(true, 0.01, false, dt_90, 5000, u_kv, e0_kv, emax_kv, eend_kv, allocs_kv)) return false;

    /* Empirical per-step amplitude amplification measured strictly on REAL GPU 5000-step trajectories */
    const double ll_max_ratio = (e0_ll > 0.0) ? (emax_ll / e0_ll) : std::numeric_limits<double>::infinity();
    const double kv_max_ratio = (e0_kv > 0.0) ? (emax_kv / e0_kv) : std::numeric_limits<double>::infinity();
    const double lossless_max_xi =
        std::isfinite(ll_max_ratio) ? std::pow(std::sqrt(std::max(ll_max_ratio, 0.0)), 1.0 / 5000.0)
                                    : std::numeric_limits<double>::infinity();
    const double kv_aniso_max_xi =
        std::isfinite(kv_max_ratio) ? std::pow(std::sqrt(std::max(kv_max_ratio, 0.0)), 1.0 / 5000.0)
                                    : std::numeric_limits<double>::infinity();

    const bool lossless_stable =
        std::isfinite(emax_ll) && std::isfinite(eend_ll) && (e0_ll > 0.0) && (emax_ll <= 2.5 * e0_ll);
    const bool kv_aniso_stable =
        std::isfinite(emax_kv) && std::isfinite(eend_kv) && (e0_kv > 0.0) &&
        (emax_kv <= e0_kv * (1.0 + 1.0e-9)) && (eend_kv < e0_kv);

    auto l2_diff = [](const std::vector<double> &a, const std::vector<double> &b) -> double {
        double s = 0.0;
        for (size_t i = 0; i < a.size(); ++i) {
            const double d = a[i] - b[i];
            s += d * d;
        }
        return std::sqrt(s);
    };
    auto l2_norm = [](const std::vector<double> &a) -> double {
        double s = 0.0;
        for (double v : a) s += v * v;
        return std::sqrt(s);
    };

    /* 3. Resolved viscous PC2 O(dt^2) convergence on REAL GPU bilayer:
     *    eta0 = 1e-4 Pa*s, off = 0.9*diag, T = 8e-14 s (dt = 1e-14, 5e-15, ref = 6.25e-16) */
    std::vector<double> u_res_c, u_res_f, u_res_ref;
    double d1 = 0.0, d2 = 0.0, d3 = 0.0;
    uint64_t a1 = 0, a2 = 0, a3 = 0;
    if (!run_bilayer_gpu(true, 1.0e-4, false, 1.0e-14, 8, u_res_c, d1, d2, d3, a1) ||
        !run_bilayer_gpu(true, 1.0e-4, false, 5.0e-15, 16, u_res_f, d1, d2, d3, a2) ||
        !run_bilayer_gpu(true, 1.0e-4, false, 6.25e-16, 128, u_res_ref, d1, d2, d3, a3)) {
        return false;
    }
    const double e_res_c = l2_diff(u_res_c, u_res_ref);
    const double e_res_f = l2_diff(u_res_f, u_res_ref);
    const double pc2_resolved_order_ratio = e_res_c / std::max(e_res_f, 1.0e-300);

    /* 4. Stiff viscous Kelvin-Voigt regime on REAL GPU bilayer (ZERO CPU toys!):
     *    eta0 = 0.5 Pa*s, off = 0.9*diag, alpha_KV_z = 5.6, z+ traction (1e6, 0.7e6, 0.5e6) Pa:
     *    - Nyquist viscous stiffness: dt_c * alpha_KV_z * (eta0/rho) * (4/dz^2) ~= 6940 >> 1!
     *    - Smooth Kelvin-Voigt creep manifold: tau_creep = eta0 / c44 ~= 6.5e-12 s >> dt_c!
     *    T = 1.6e-12 s: dt_c = 2.0e-13 s (8 steps), dt_f = 1.0e-13 s (16 steps), ref = 5.0e-15 s (320 steps) */
    std::vector<double> u_st_c, u_st_f, u_st_ref;
    double e0_st = 0.0, emax_st = 0.0, eend_st = 0.0;
    uint64_t a4 = 0, a5 = 0, a6 = 0;
    if (!run_bilayer_gpu(true, 0.5, true, 2.0e-13, 8, u_st_c, e0_st, emax_st, eend_st, a4) ||
        !run_bilayer_gpu(true, 0.5, true, 1.0e-13, 16, u_st_f, d1, d2, d3, a5) ||
        !run_bilayer_gpu(true, 0.5, true, 5.0e-15, 320, u_st_ref, d1, d2, d3, a6)) {
        return false;
    }
    const double u_st_norm = l2_norm(u_st_ref);
    const double e_st_c = l2_diff(u_st_c, u_st_ref);
    const double e_st_f = l2_diff(u_st_f, u_st_ref);
    const double kv_stiff_order_ratio = e_st_c / std::max(e_st_f, 1.0e-300);
    const double stiff_damping_number = 2.0e-13 * 5.6 * (0.5 / 5170.0) * (4.0 / (dz * dz));
    const bool kv_stiff_stable =
        std::isfinite(emax_st) && std::isfinite(eend_st) &&
        std::isfinite(u_st_norm) && (u_st_norm > 1.0e-18) &&
        std::isfinite(e_st_c) && std::isfinite(e_st_f) && (e_st_f < e_st_c);
    const uint64_t total_step_allocs = allocs_ll + allocs_kv + a1 + a2 + a3 + a4 + a5 + a6;

    char buf[1280];
    std::snprintf(
        buf, sizeof(buf),
        "{\"case\":\"imex_z_bilayer_5000\",\"gpu_measured\":true,\"steps\":5000,"
        "\"lossless_stable\":%s,\"lossless_max_xi\":%.15g,"
        "\"lossless_max_energy_ratio\":%.15g,\"lossless_energy_ratio\":%.15g,"
        "\"kv_aniso_stable\":%s,\"kv_aniso_max_xi\":%.15g,"
        "\"kv_aniso_max_energy_ratio\":%.15g,\"kv_aniso_energy_ratio\":%.15g,"
        "\"pc2_resolved_order_ratio\":%.15g,"
        "\"kv_stiff_stable\":%s,\"kv_stiff_order_ratio\":%.15g,"
        "\"stiff_damping_number\":%.15g,\"stiff_u_norm\":%.15g,"
        "\"step_device_allocation_count\":%llu}",
        lossless_stable ? "true" : "false", lossless_max_xi,
        ll_max_ratio, (e0_ll > 0.0) ? (eend_ll / e0_ll) : 0.0,
        kv_aniso_stable ? "true" : "false", kv_aniso_max_xi,
        kv_max_ratio, (e0_kv > 0.0) ? (eend_kv / e0_kv) : 0.0,
        pc2_resolved_order_ratio,
        kv_stiff_stable ? "true" : "false", kv_stiff_order_ratio,
        stiff_damping_number, u_st_norm,
        static_cast<unsigned long long>(total_step_allocs));
    out_json = buf;
    return true;
}

static bool probe_checkpoint_roundtrip(std::string &out_json, std::string &err_out) {
    const uint32_t nx = 4u, ny = 4u, nz = 4u;
    const double dx = 10.0e-9, dy = 10.0e-9, dz = 10.0e-9;
    const uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;

    auto create_coupled_ctx = [&](fullmag_fdm_backend *&handle_out) -> bool {
        fullmag_fdm_plan_desc_v2 plan = make_minimal_probe_plan(
            nx, ny, nz, dx, dy, dz, 8.0e5, 1.3e-11, 0.05, 3.0e-13,
            FULLMAG_FDM_INTEGRATOR_DP45, 1);
        std::vector<double> m0(3u * n_cells, 0.0);
        const double inv_n = 1.0 / std::sqrt(0.8 * 0.8 + 0.5 * 0.5 + 0.3 * 0.3);
        for (uint64_t c = 0; c < n_cells; ++c) {
            m0[3u * c + 0u] = 0.8 * inv_n;
            m0[3u * c + 1u] = 0.5 * inv_n;
            m0[3u * c + 2u] = 0.3 * inv_n;
        }
        plan.base.initial_magnetization_xyz = m0.data();
        plan.base.initial_magnetization_len = m0.size();
        handle_out = fullmag_fdm_backend_create_time_policy_v2(&plan);
        if (handle_out == nullptr) {
            err_out = "checkpoint probe: backend_create_time_policy_v2 failed";
            return false;
        }
        fullmag_fdm_elastic_material_v1 mat{};
        mat.density_kg_m3 = 8000.0;
        fill_cubic_upper21(240.0e9, 100.0e9, 70.0e9, mat.c_voigt_upper_pa);
        mat.b_mel_sym_pa[0] = 1.2e7;
        mat.b_mel_sym_pa[1] = 0.8e7;
        std::vector<uint8_t> dmask(n_cells, 1u);
        std::vector<uint8_t> mid(n_cells, 1u);
        fullmag_fdm_mech_bc_desc_v1 bc{};
        bc.face_id = 4u; /* z- */
        bc.kind = FULLMAG_FDM_MECH_BC_CLAMPED;
        fullmag_fdm_elastodynamics_desc_v1 edesc{};
        edesc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        edesc.struct_size = sizeof(edesc);
        edesc.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
        edesc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
        edesc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
        edesc.mech_grid = plan.base.grid;
        edesc.cfl_safety = 0.8;
        edesc.adaptive_u_atol_m = 1.0e-14;
        edesc.adaptive_u_rtol = 1.0e-6;
        edesc.material_count = 1u;
        edesc.materials = &mat;
        edesc.domain_mask = dmask.data();
        edesc.material_id = mid.data();
        edesc.cell_count = n_cells;
        edesc.boundary_conditions = &bc;
        edesc.boundary_condition_count = 1u;
        double mat_ms = 8.0e5;
        uint8_t mat_fm = 1u;
        fullmag_fdm_elastodynamics_ext_desc_v1 ext{};
        ext.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        ext.struct_size = sizeof(ext);
        ext.mat_ms = &mat_ms;
        ext.mat_is_ferromagnet = &mat_fm;
        if (fullmag_fdm_context_bind_elastodynamics_ext_v1(handle_out, &edesc, &ext) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe: bind_elastodynamics failed";
            fullmag_fdm_backend_destroy(handle_out);
            handle_out = nullptr;
            return false;
        }
        /* Register execution identity v3 so v4 checkpoint export/import is authorized */
        fullmag_fdm_execution_receipt_v1 rcpt{};
        rcpt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V1;
        rcpt.struct_size = sizeof(rcpt);
        fullmag_fdm_backend_execution_receipt_v1(handle_out, &rcpt);
        fullmag_fdm_checkpoint_execution_identity_v3 id{};
        id.abi_version = FULLMAG_FDM_CHECKPOINT_EXECUTION_IDENTITY_ABI_V3;
        id.struct_size = sizeof(id);
        id.requested_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
        id.resolved_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
        id.executed_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
        id.requested_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
        id.resolved_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
        id.executed_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
        id.requested_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
        id.resolved_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
        id.executed_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
        id.requested_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
        id.resolved_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
        id.executed_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
        id.requested_precision = FULLMAG_FDM_PRECISION_DOUBLE;
        id.resolved_precision = FULLMAG_FDM_PRECISION_DOUBLE;
        id.executed_precision = FULLMAG_FDM_PRECISION_DOUBLE;
        id.requested_integrator = FULLMAG_FDM_INTEGRATOR_DP45;
        id.resolved_integrator = FULLMAG_FDM_INTEGRATOR_DP45;
        id.executed_integrator = FULLMAG_FDM_INTEGRATOR_DP45;
        id.device_ordinal = rcpt.device_ordinal;
        if (fullmag_fdm_backend_set_checkpoint_execution_identity_v3(handle_out, &id) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe: set_checkpoint_execution_identity_v3 failed";
            fullmag_fdm_backend_destroy(handle_out);
            handle_out = nullptr;
            return false;
        }
        return true;
    };

    /* Reference run: 16 continuous adaptive DP45+Hermite+FSAL steps */
    fullmag_fdm_backend *h_ref = nullptr;
    if (!create_coupled_ctx(h_ref)) return false;
    double dt_ref = 3.0e-13;
    for (int s = 0; s < 16; ++s) {
        fullmag_fdm_step_stats st{};
        if (fullmag_fdm_backend_step(h_ref, dt_ref, &st) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe: ref step_dp45 failed";
            fullmag_fdm_backend_destroy(h_ref);
            return false;
        }
        if (st.suggested_next_dt > 0.0) dt_ref = st.suggested_next_dt;
    }

    /* Split run: 8 steps -> export v4 checkpoint -> fresh ctx -> import v4 -> 8 more steps */
    fullmag_fdm_backend *h_a = nullptr;
    if (!create_coupled_ctx(h_a)) { fullmag_fdm_backend_destroy(h_ref); return false; }
    double dt_split = 3.0e-13;
    for (int s = 0; s < 8; ++s) {
        fullmag_fdm_step_stats st{};
        if (fullmag_fdm_backend_step(h_a, dt_split, &st) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe: part1 step_dp45 failed";
            fullmag_fdm_backend_destroy(h_a); fullmag_fdm_backend_destroy(h_ref);
            return false;
        }
        if (st.suggested_next_dt > 0.0) dt_split = st.suggested_next_dt;
    }
    uint64_t ckpt_bytes = 0;
    if (fullmag_fdm_backend_llg_checkpoint_query_size_v4(h_a, &ckpt_bytes) != FULLMAG_FDM_OK || ckpt_bytes == 0) {
        err_out = "checkpoint probe: query_size_v4 failed";
        fullmag_fdm_backend_destroy(h_a); fullmag_fdm_backend_destroy(h_ref);
        return false;
    }
    std::vector<std::byte> blob(static_cast<size_t>(ckpt_bytes));
    fullmag_fdm_llg_checkpoint_info_v4 info{};
    if (fullmag_fdm_backend_llg_checkpoint_export_v4(h_a, blob.data(), ckpt_bytes, &info) != FULLMAG_FDM_OK) {
        err_out = "checkpoint probe: export_v4 failed";
        fullmag_fdm_backend_destroy(h_a); fullmag_fdm_backend_destroy(h_ref);
        return false;
    }
    fullmag_fdm_backend_destroy(h_a);

    fullmag_fdm_backend *h_b = nullptr;
    if (!create_coupled_ctx(h_b)) { fullmag_fdm_backend_destroy(h_ref); return false; }
    if (fullmag_fdm_backend_llg_checkpoint_import_v4(h_b, blob.data(), ckpt_bytes, &info) != FULLMAG_FDM_OK) {
        auto *ctx_b = reinterpret_cast<Context *>(h_b);
        err_out = "checkpoint probe: import_v4 failed: " + ctx_b->last_error;
        fullmag_fdm_backend_destroy(h_b); fullmag_fdm_backend_destroy(h_ref);
        return false;
    }
    for (int s = 0; s < 8; ++s) {
        fullmag_fdm_step_stats st{};
        if (fullmag_fdm_backend_step(h_b, dt_split, &st) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe: part2 step_dp45 failed";
            fullmag_fdm_backend_destroy(h_b); fullmag_fdm_backend_destroy(h_ref);
            return false;
        }
        if (st.suggested_next_dt > 0.0) dt_split = st.suggested_next_dt;
    }

    /* Inspect residency & FSAL BEFORE observation D2H copies! */
    fullmag_fdm_execution_receipt_v1 rcpt_ref{}, rcpt_b{};
    rcpt_ref.abi_version = rcpt_b.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V1;
    rcpt_ref.struct_size = rcpt_b.struct_size = sizeof(rcpt_ref);
    fullmag_fdm_backend_execution_receipt_v1(h_ref, &rcpt_ref);
    fullmag_fdm_backend_execution_receipt_v1(h_b, &rcpt_b);

    fullmag_fdm_gpu_workspace_telemetry_v1 ws_ref{}, ws_b{};
    ws_ref.abi_version = ws_b.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    ws_ref.struct_size = ws_b.struct_size = sizeof(ws_ref);
    fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h_ref, &ws_ref);
    fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h_b, &ws_b);

    fullmag_fdm_fsal_telemetry_v2 fsal_ref{}, fsal_b{};
    fsal_ref.abi_version = fsal_b.abi_version = FULLMAG_FDM_FSAL_TELEMETRY_ABI_V2;
    fsal_ref.struct_size = fsal_b.struct_size = sizeof(fsal_ref);
    fullmag_fdm_backend_get_fsal_telemetry_v2(h_ref, &fsal_ref);
    fullmag_fdm_backend_get_fsal_telemetry_v2(h_b, &fsal_b);

    std::vector<double> m_ref(3u * n_cells), m_b(3u * n_cells);
    std::vector<double> u_ref(3u * n_cells), u_b(3u * n_cells);
    std::vector<double> v_ref(3u * n_cells), v_b(3u * n_cells);
    fullmag_fdm_backend_copy_field_f64(h_ref, FULLMAG_FDM_OBSERVABLE_M, m_ref.data(), m_ref.size());
    fullmag_fdm_backend_copy_field_f64(h_b, FULLMAG_FDM_OBSERVABLE_M, m_b.data(), m_b.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(h_ref, FULLMAG_FDM_MECH_FIELD_U, u_ref.data(), u_ref.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(h_b, FULLMAG_FDM_MECH_FIELD_U, u_b.data(), u_b.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(h_ref, FULLMAG_FDM_MECH_FIELD_U_DOT, v_ref.data(), v_ref.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(h_b, FULLMAG_FDM_MECH_FIELD_U_DOT, v_b.data(), v_b.size());

    double sc_el = 0.0, sc_kin = 0.0, sc_mel = 0.0, sc_res = 0.0, sc_max_u = 0.0, sc_max_e = 0.0;
    fullmag_fdm_backend_get_mech_scalars_v1(h_b, &sc_el, &sc_kin, &sc_mel, &sc_res, &sc_max_u, &sc_max_e);

    /* Transactional rollback check: corrupt blob must fail closed WITHOUT mutating h_b state! */
    std::vector<std::byte> bad_blob = blob;
    if (!bad_blob.empty()) {
        bad_blob[bad_blob.size() - 1u] ^= std::byte{0xFF};
    }
    const int bad_rc = fullmag_fdm_backend_llg_checkpoint_import_v4(h_b, bad_blob.data(), bad_blob.size(), &info);
    std::vector<double> u_after_bad(3u * n_cells);
    fullmag_fdm_backend_copy_mech_field_f64_v1(h_b, FULLMAG_FDM_MECH_FIELD_U, u_after_bad.data(), u_after_bad.size());

    auto max_diff = [](const std::vector<double> &a, const std::vector<double> &b) -> double {
        double md = 0.0;
        for (size_t i = 0; i < a.size(); ++i) md = std::max(md, std::fabs(a[i] - b[i]));
        return md;
    };
    const double dm = max_diff(m_ref, m_b);
    const double du = max_diff(u_ref, u_b);
    const double dv = max_diff(v_ref, v_b);
    const double du_bad = max_diff(u_b, u_after_bad);
    const int corrupt_rejected = (bad_rc != FULLMAG_FDM_OK && du_bad == 0.0) ? 1 : 0;
    const int fsal_reused = (fsal_ref.rhs_evaluations_saved >= 1u && fsal_b.rhs_evaluations_saved >= 1u) ? 1 : 0;
    const uint64_t step_allocs = ws_ref.step_device_allocation_count + ws_b.step_device_allocation_count;
    const uint64_t hot_d2h = rcpt_ref.hot_loop_full_vector_d2h_bytes + rcpt_b.hot_loop_full_vector_d2h_bytes;

    fullmag_fdm_backend_destroy(h_b);
    fullmag_fdm_backend_destroy(h_ref);

    /* Part B: IMEX-z 2-step PC2 checkpoint save/resume bit-exact continuity check!
     * Verifies hdr.imex_cached_dt & u_prev are restored so step 6 stays on 2-step PC2
     * instead of degrading to 1st-order startup. */
    const double imex_dt = 5.0e-13;
    const double imex_dt_sub = 2.5e-13;
    auto create_imex_ctx = [&](fullmag_fdm_backend *&handle_out) -> bool {
        fullmag_fdm_plan_desc_v2 plan = make_minimal_probe_plan(
            nx, ny, nz, dx, dy, dz, 8.0e5, 1.3e-11, 0.05, imex_dt,
            FULLMAG_FDM_INTEGRATOR_RK4, 0);
        std::vector<double> m0(3u * n_cells, 0.0);
        const double inv_n = 1.0 / std::sqrt(0.75 * 0.75 + 0.55 * 0.55 + 0.35 * 0.35);
        for (uint64_t c = 0; c < n_cells; ++c) {
            m0[3u * c + 0u] = 0.75 * inv_n;
            m0[3u * c + 1u] = 0.55 * inv_n;
            m0[3u * c + 2u] = 0.35 * inv_n;
        }
        plan.base.initial_magnetization_xyz = m0.data();
        plan.base.initial_magnetization_len = m0.size();
        handle_out = fullmag_fdm_backend_create_time_policy_v2(&plan);
        if (handle_out == nullptr) {
            err_out = "checkpoint probe(imex): backend_create_time_policy_v2 failed";
            return false;
        }
        fullmag_fdm_elastic_material_v1 mat{};
        mat.density_kg_m3 = 8000.0;
        fill_cubic_upper21(240.0e9, 100.0e9, 70.0e9, mat.c_voigt_upper_pa);
        fill_cubic_upper21(4.0e-3, 1.5e-3, 1.2e-3, mat.eta_voigt_upper_pas);
        mat.b_mel_sym_pa[0] = 1.2e7;
        mat.b_mel_sym_pa[1] = 0.8e7;
        std::vector<uint8_t> dmask(n_cells, 1u);
        std::vector<uint8_t> mid(n_cells, 1u);
        fullmag_fdm_mech_bc_desc_v1 bc{};
        bc.face_id = 4u; /* z- clamped, z+ free */
        bc.kind = FULLMAG_FDM_MECH_BC_CLAMPED;
        fullmag_fdm_elastodynamics_desc_v1 edesc{};
        edesc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        edesc.struct_size = sizeof(edesc);
        edesc.mode = FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI;
        edesc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
        edesc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
        edesc.mech_grid = plan.base.grid;
        edesc.cfl_safety = 0.8;
        edesc.material_count = 1u;
        edesc.materials = &mat;
        edesc.domain_mask = dmask.data();
        edesc.material_id = mid.data();
        edesc.cell_count = n_cells;
        edesc.boundary_conditions = &bc;
        edesc.boundary_condition_count = 1u;
        double mat_ms = 8.0e5;
        double mat_alpha_kv_z = 2.0;
        uint8_t mat_fm = 1u;
        fullmag_fdm_elastodynamics_ext_desc_v1 ext{};
        ext.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        ext.struct_size = sizeof(ext);
        ext.dt_mech_s = imex_dt_sub;
        ext.mat_ms = &mat_ms;
        ext.mat_alpha_kv_z = &mat_alpha_kv_z;
        ext.mat_is_ferromagnet = &mat_fm;
        if (fullmag_fdm_context_bind_elastodynamics_ext_v1(handle_out, &edesc, &ext) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe(imex): bind_elastodynamics failed";
            fullmag_fdm_backend_destroy(handle_out);
            handle_out = nullptr;
            return false;
        }
        fullmag_fdm_execution_receipt_v1 rcpt{};
        rcpt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V1;
        rcpt.struct_size = sizeof(rcpt);
        fullmag_fdm_backend_execution_receipt_v1(handle_out, &rcpt);
        fullmag_fdm_checkpoint_execution_identity_v3 id{};
        id.abi_version = FULLMAG_FDM_CHECKPOINT_EXECUTION_IDENTITY_ABI_V3;
        id.struct_size = sizeof(id);
        id.requested_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
        id.resolved_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
        id.executed_backend = FULLMAG_FDM_CHECKPOINT_BACKEND_FDM;
        id.requested_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
        id.resolved_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
        id.executed_policy = FULLMAG_FDM_CHECKPOINT_POLICY_STRICT;
        id.requested_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
        id.resolved_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
        id.executed_realization = FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM;
        id.requested_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
        id.resolved_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
        id.executed_device = FULLMAG_FDM_CHECKPOINT_DEVICE_GPU;
        id.requested_precision = FULLMAG_FDM_PRECISION_DOUBLE;
        id.resolved_precision = FULLMAG_FDM_PRECISION_DOUBLE;
        id.executed_precision = FULLMAG_FDM_PRECISION_DOUBLE;
        id.requested_integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        id.resolved_integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        id.executed_integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        id.device_ordinal = rcpt.device_ordinal;
        if (fullmag_fdm_backend_set_checkpoint_execution_identity_v3(handle_out, &id) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe(imex): set_checkpoint_execution_identity_v3 failed";
            fullmag_fdm_backend_destroy(handle_out);
            handle_out = nullptr;
            return false;
        }
        return true;
    };

    fullmag_fdm_backend *imex_ref = nullptr;
    if (!create_imex_ctx(imex_ref)) return false;
    for (int s = 0; s < 10; ++s) {
        fullmag_fdm_step_stats st{};
        if (fullmag_fdm_backend_step(imex_ref, imex_dt, &st) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe(imex): ref step failed";
            fullmag_fdm_backend_destroy(imex_ref);
            return false;
        }
    }

    fullmag_fdm_backend *imex_a = nullptr;
    if (!create_imex_ctx(imex_a)) { fullmag_fdm_backend_destroy(imex_ref); return false; }
    for (int s = 0; s < 5; ++s) {
        fullmag_fdm_step_stats st{};
        if (fullmag_fdm_backend_step(imex_a, imex_dt, &st) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe(imex): part1 step failed";
            fullmag_fdm_backend_destroy(imex_a); fullmag_fdm_backend_destroy(imex_ref);
            return false;
        }
    }
    uint64_t imex_ckpt_bytes = 0;
    if (fullmag_fdm_backend_llg_checkpoint_query_size_v4(imex_a, &imex_ckpt_bytes) != FULLMAG_FDM_OK || imex_ckpt_bytes == 0) {
        err_out = "checkpoint probe(imex): query_size_v4 failed";
        fullmag_fdm_backend_destroy(imex_a); fullmag_fdm_backend_destroy(imex_ref);
        return false;
    }
    std::vector<std::byte> imex_blob(static_cast<size_t>(imex_ckpt_bytes));
    fullmag_fdm_llg_checkpoint_info_v4 imex_info{};
    if (fullmag_fdm_backend_llg_checkpoint_export_v4(imex_a, imex_blob.data(), imex_ckpt_bytes, &imex_info) != FULLMAG_FDM_OK) {
        err_out = "checkpoint probe(imex): export_v4 failed";
        fullmag_fdm_backend_destroy(imex_a); fullmag_fdm_backend_destroy(imex_ref);
        return false;
    }
    fullmag_fdm_backend_destroy(imex_a);

    fullmag_fdm_backend *imex_b = nullptr;
    if (!create_imex_ctx(imex_b)) { fullmag_fdm_backend_destroy(imex_ref); return false; }
    if (fullmag_fdm_backend_llg_checkpoint_import_v4(imex_b, imex_blob.data(), imex_ckpt_bytes, &imex_info) != FULLMAG_FDM_OK) {
        auto *ctx_ib = reinterpret_cast<Context *>(imex_b);
        err_out = "checkpoint probe(imex): import_v4 failed: " + ctx_ib->last_error;
        fullmag_fdm_backend_destroy(imex_b); fullmag_fdm_backend_destroy(imex_ref);
        return false;
    }
    auto *ctx_ib = reinterpret_cast<Context *>(imex_b);
    const int imex_cached_dt_restored =
        (ctx_ib->elasto_ws != nullptr &&
         ctx_ib->elasto_ws->imex_z.has_u_prev &&
         std::fabs(ctx_ib->elasto_ws->imex_z.cached_dt - imex_dt_sub) <= 1.0e-12 * imex_dt_sub) ? 1 : 0;

    for (int s = 0; s < 5; ++s) {
        fullmag_fdm_step_stats st{};
        if (fullmag_fdm_backend_step(imex_b, imex_dt, &st) != FULLMAG_FDM_OK) {
            err_out = "checkpoint probe(imex): part2 step failed";
            fullmag_fdm_backend_destroy(imex_b); fullmag_fdm_backend_destroy(imex_ref);
            return false;
        }
    }
    fullmag_fdm_gpu_workspace_telemetry_v1 imex_ws_ref{}, imex_ws_b{};
    imex_ws_ref.abi_version = imex_ws_b.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    imex_ws_ref.struct_size = imex_ws_b.struct_size = sizeof(imex_ws_ref);
    fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(imex_ref, &imex_ws_ref);
    fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(imex_b, &imex_ws_b);

    std::vector<double> im_ref(3u * n_cells), im_b(3u * n_cells);
    std::vector<double> iu_ref(3u * n_cells), iu_b(3u * n_cells);
    std::vector<double> iv_ref(3u * n_cells), iv_b(3u * n_cells);
    fullmag_fdm_backend_copy_field_f64(imex_ref, FULLMAG_FDM_OBSERVABLE_M, im_ref.data(), im_ref.size());
    fullmag_fdm_backend_copy_field_f64(imex_b, FULLMAG_FDM_OBSERVABLE_M, im_b.data(), im_b.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(imex_ref, FULLMAG_FDM_MECH_FIELD_U, iu_ref.data(), iu_ref.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(imex_b, FULLMAG_FDM_MECH_FIELD_U, iu_b.data(), iu_b.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(imex_ref, FULLMAG_FDM_MECH_FIELD_U_DOT, iv_ref.data(), iv_ref.size());
    fullmag_fdm_backend_copy_mech_field_f64_v1(imex_b, FULLMAG_FDM_MECH_FIELD_U_DOT, iv_b.data(), iv_b.size());
    const double imex_dm = max_diff(im_ref, im_b);
    const double imex_du = max_diff(iu_ref, iu_b);
    const double imex_dv = max_diff(iv_ref, iv_b);
    const uint64_t imex_allocs = imex_ws_ref.step_device_allocation_count + imex_ws_b.step_device_allocation_count;
    fullmag_fdm_backend_destroy(imex_b);
    fullmag_fdm_backend_destroy(imex_ref);

    char buf[1536];
    std::snprintf(
        buf, sizeof(buf),
        "{\"case\":\"checkpoint_roundtrip\","
        "\"checkpoint_bytes\":%llu,"
        "\"fsal_reused\":%d,"
        "\"fsal_saved_ref\":%llu,\"fsal_saved_resumed\":%llu,"
        "\"step_device_allocation_count\":%llu,"
        "\"hot_loop_full_vector_d2h_bytes\":%llu,"
        "\"max_m_diff\":%.15g,\"max_u_diff\":%.15g,\"max_v_diff\":%.15g,"
        "\"max_disp_m\":%.15g,\"max_strain\":%.15g,"
        "\"corrupt_import_transactional\":%d,"
        "\"imex_cached_dt_restored\":%d,"
        "\"imex_max_m_diff\":%.15g,\"imex_max_u_diff\":%.15g,\"imex_max_v_diff\":%.15g,"
        "\"imex_step_allocs\":%llu}",
        static_cast<unsigned long long>(ckpt_bytes),
        fsal_reused,
        static_cast<unsigned long long>(fsal_ref.rhs_evaluations_saved),
        static_cast<unsigned long long>(fsal_b.rhs_evaluations_saved),
        static_cast<unsigned long long>(step_allocs),
        static_cast<unsigned long long>(hot_d2h),
        dm, du, dv, sc_max_u, sc_max_e, corrupt_rejected,
        imex_cached_dt_restored, imex_dm, imex_du, imex_dv,
        static_cast<unsigned long long>(imex_allocs));
    out_json = buf;
    return true;
}

} // namespace

bool elasto_run_gpu_mechanics_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out)
{
    if (case_name == nullptr) {
        err_out = "case_name must not be null";
        return false;
    }
    const std::string c(case_name);
    if (c == "imex_z_bilayer_5000") {
        return probe_imex_z_bilayer_5000(out_json, err_out);
    }
    if (c == "checkpoint_roundtrip") {
        return probe_checkpoint_roundtrip(out_json, err_out);
    }
    if (c == "v22_so3_rotation" || c == "v22_uniaxial_telemetry") {
        return elasto_v22_run_gpu_probe(case_name, out_json, err_out);
    }
    err_out = "unknown GPU mechanics probe case: " + c;
    return false;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
