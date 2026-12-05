/*
 * FEM CPU quasi-electrostatic piezoelectric operators implementation (Track B1 / Gate G12).
 */

#include "cpu/mfem/mechanics/piezo_operators.hpp"

#include "cpu/mfem/mechanics/elastic_operators.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <limits>
#include <map>
#include <queue>
#include <set>
#include <unordered_set>

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
#include <mpi.h>
#endif

namespace fullmag::fem {
namespace {

constexpr double kPi = 3.14159265358979323846;

bool is_symmetric_3x3_spd(const Mat3 &a) noexcept {
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            if (!std::isfinite(a[i][j])) {
                return false;
            }
        }
    }
    const double d1 = a[0][0];
    if (!(d1 > 0.0)) {
        return false;
    }
    const double d2 = a[0][0] * a[1][1] - a[0][1] * a[1][0];
    if (!(d2 > 0.0)) {
        return false;
    }
    const double det =
        a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) -
        a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) +
        a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    return std::isfinite(det) && (det > 0.0);
}

#if FULLMAG_HAS_MFEM_STACK

void build_standard_voigt_b_matrix(
    const mfem::DenseMatrix &dshape_phys,
    mfem::DenseMatrix &b_mat)
{
    const int nd = dshape_phys.Height();
    b_mat.SetSize(6, 3 * nd);
    b_mat = 0.0;
    for (int a = 0; a < nd; ++a) {
        const double gx = dshape_phys(a, 0);
        const double gy = dshape_phys(a, 1);
        const double gz = dshape_phys(a, 2);
        const int c0 = 3 * a;
        b_mat(0, c0 + 0) = gx;
        b_mat(1, c0 + 1) = gy;
        b_mat(2, c0 + 2) = gz;
        b_mat(3, c0 + 1) = gz;
        b_mat(3, c0 + 2) = gy;
        b_mat(4, c0 + 0) = gz;
        b_mat(4, c0 + 2) = gx;
        b_mat(5, c0 + 0) = gy;
        b_mat(5, c0 + 1) = gx;
    }
}

void apply_bbar_correction_to_b(
    const mfem::DenseMatrix &dshape_phys,
    const std::vector<double> &b_div_bar,
    mfem::DenseMatrix &b_mat)
{
    if (b_div_bar.empty()) {
        return;
    }
    const int nd = dshape_phys.Height();
    for (int a = 0; a < nd; ++a) {
        for (int c = 0; c < 3; ++c) {
            const int col = 3 * a + c;
            const double delta_div =
                (b_div_bar[static_cast<size_t>(col)] - dshape_phys(a, c)) / 3.0;
            b_mat(0, col) += delta_div;
            b_mat(1, col) += delta_div;
            b_mat(2, col) += delta_div;
        }
    }
}

void get_element_interleaved_u_vdofs(
    const mfem::FiniteElementSpace &u_fespace,
    int elem,
    mfem::Array<int> &vdofs)
{
    mfem::Array<int> sdofs;
    u_fespace.GetElementDofs(elem, sdofs);
    const int nd = sdofs.Size();
    vdofs.SetSize(3 * nd);
    for (int a = 0; a < nd; ++a) {
        const int raw = sdofs[a];
        const int s = (raw >= 0) ? raw : (-1 - raw);
        const bool neg = (raw < 0);
        for (int c = 0; c < 3; ++c) {
            const int vd = u_fespace.DofToVDof(s, c);
            vdofs[3 * a + c] = neg ? (-1 - vd) : vd;
        }
    }
}

bool dense_cholesky_factor(
    int n,
    const std::vector<double> &a_row_major,
    std::vector<double> &out_lower,
    std::string &error)
{
    error.clear();
    out_lower.assign(static_cast<size_t>(n) * static_cast<size_t>(n), 0.0);
    for (int i = 0; i < n; ++i) {
        for (int j = 0; j <= i; ++j) {
            double sum = a_row_major[static_cast<size_t>(i) * n + j];
            for (int k = 0; k < j; ++k) {
                sum -= out_lower[static_cast<size_t>(i) * n + k] *
                       out_lower[static_cast<size_t>(j) * n + k];
            }
            if (i == j) {
                if (!std::isfinite(sum) || !(sum > 0.0)) {
                    error = "FemPiezoOperators dense Cholesky failed: K_phi_phi is not SPD at row " +
                            std::to_string(i);
                    return false;
                }
                out_lower[static_cast<size_t>(i) * n + j] = std::sqrt(sum);
            } else {
                out_lower[static_cast<size_t>(i) * n + j] =
                    sum / out_lower[static_cast<size_t>(j) * n + j];
            }
        }
    }
    return true;
}

void dense_cholesky_solve(
    int n,
    const std::vector<double> &lower,
    const double *rhs,
    double *sol)
{
    std::vector<double> y(static_cast<size_t>(n), 0.0);
    for (int i = 0; i < n; ++i) {
        double sum = rhs[i];
        for (int k = 0; k < i; ++k) {
            sum -= lower[static_cast<size_t>(i) * n + k] * y[static_cast<size_t>(k)];
        }
        y[static_cast<size_t>(i)] = sum / lower[static_cast<size_t>(i) * n + i];
    }
    for (int i = n - 1; i >= 0; --i) {
        double sum = y[static_cast<size_t>(i)];
        for (int k = i + 1; k < n; ++k) {
            sum -= lower[static_cast<size_t>(k) * n + i] * sol[k];
        }
        sol[i] = sum / lower[static_cast<size_t>(i) * n + i];
    }
}

struct PiezoBoundaryFacetRecord {
    bool is_submesh_exterior = false;
    int submesh_bdr_elem = -1;
    int submesh_face = -1;
    int piezo_elem = -1;
    uint32_t region_marker = 0u;
    int bdr_attr = 0;
    Vec3 centroid{0.0, 0.0, 0.0};
    Vec3 outward_normal{0.0, 0.0, 1.0};
    std::array<bool, 6> piezo_global_face_mask{{false, false, false, false, false, false}};
    std::array<bool, 6> mech_global_face_mask{{false, false, false, false, false, false}};
    std::array<bool, 6> region_face_mask{{false, false, false, false, false, false}};
    std::vector<int> raw_phi_dofs;
    std::vector<Vec3> dof_coords;
};

Vec3 compute_element_centroid(const mfem::Mesh &mesh, int elem_idx) {
    mfem::Array<int> verts;
    mesh.GetElementVertices(elem_idx, verts);
    Vec3 c{0.0, 0.0, 0.0};
    if (verts.Size() <= 0) {
        return c;
    }
    for (int i = 0; i < verts.Size(); ++i) {
        const double *v = mesh.GetVertex(verts[i]);
        c[0] += v[0];
        c[1] += v[1];
        c[2] += v[2];
    }
    const double inv = 1.0 / static_cast<double>(verts.Size());
    c[0] *= inv;
    c[1] *= inv;
    c[2] *= inv;
    return c;
}

std::array<bool, 6> compute_face_box_mask(
    const std::vector<Vec3> &pts,
    const Vec3 &bmin,
    const Vec3 &bmax)
{
    std::array<bool, 6> mask{{false, false, false, false, false, false}};
    if (pts.empty()) {
        return mask;
    }
    const double span = std::max({bmax[0] - bmin[0], bmax[1] - bmin[1], bmax[2] - bmin[2], 1.0e-12});
    const double tol = 1.0e-6 * span;
    for (int axis = 0; axis < 3; ++axis) {
        bool all_min = true;
        bool all_max = true;
        for (const Vec3 &p : pts) {
            if (std::abs(p[static_cast<size_t>(axis)] - bmin[static_cast<size_t>(axis)]) > tol) {
                all_min = false;
            }
            if (std::abs(p[static_cast<size_t>(axis)] - bmax[static_cast<size_t>(axis)]) > tol) {
                all_max = false;
            }
        }
        mask[static_cast<size_t>(2 * axis + 0)] = all_min;
        mask[static_cast<size_t>(2 * axis + 1)] = all_max;
    }
    return mask;
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace

bool PiezoElectricBcRuntimeSpec::evaluate_voltage_at_time(
    double t_s,
    double &out_v,
    std::string &error) const
{
    error.clear();
    out_v = 0.0;
    if (!std::isfinite(t_s)) {
        error = "PiezoElectricBcRuntimeSpec::evaluate_voltage_at_time received non-finite time";
        return false;
    }
    if (kind == FULLMAG_FEM_ELECTRIC_BC_GROUNDED ||
        kind == FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT ||
        kind == FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE) {
        out_v = 0.0;
        return true;
    }
    double env = 1.0;
    if (envelope.is_active()) {
        if (!envelope.evaluate(t_s, env, error)) {
            return false;
        }
    }
    if (kind == FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL) {
        if (frequency_hz != 0.0 || phase_rad != 0.0) {
            out_v = voltage_v * env * std::cos(2.0 * kPi * frequency_hz * t_s + phase_rad);
        } else {
            out_v = voltage_v * env;
        }
        return true;
    }
    if (kind == FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE) {
        const double carrier = std::cos(2.0 * kPi * frequency_hz * t_s + phase_rad);
        out_v = voltage_v * env * carrier;
        return true;
    }
    error = "PiezoElectricBcRuntimeSpec::evaluate_voltage_at_time: unknown BC kind=" +
            std::to_string(kind);
    return false;
}

std::complex<double> PiezoElectricBcRuntimeSpec::evaluate_harmonic_phasor() const noexcept {
    if (kind == FULLMAG_FEM_ELECTRIC_BC_GROUNDED ||
        kind == FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT ||
        kind == FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE) {
        return {0.0, 0.0};
    }
    if (voltage_phasor.real() != 0.0 || voltage_phasor.imag() != 0.0) {
        return voltage_phasor;
    }
    if (voltage_v != 0.0) {
        return std::complex<double>(
            voltage_v * std::cos(phase_rad),
            voltage_v * std::sin(phase_rad));
    }
    return {0.0, 0.0};
}

bool evaluate_idt_finger_polarity(
    const PiezoElectricBcRuntimeSpec &bc,
    const Vec3 &x_phys,
    const Vec3 &n_out,
    double &out_weight) noexcept
{
    out_weight = 0.0;
    if (bc.kind != FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE ||
        bc.finger_pairs == 0u || !(bc.pitch_m > 0.0)) {
        return false;
    }
    // Project propagation direction onto boundary plane if needed; fall back to direction_unit.
    const double dn =
        bc.direction_unit[0] * n_out[0] +
        bc.direction_unit[1] * n_out[1] +
        bc.direction_unit[2] * n_out[2];
    Vec3 d_vec{
        bc.direction_unit[0] - dn * n_out[0],
        bc.direction_unit[1] - dn * n_out[1],
        bc.direction_unit[2] - dn * n_out[2],
    };
    double d_norm = std::sqrt(d_vec[0] * d_vec[0] + d_vec[1] * d_vec[1] + d_vec[2] * d_vec[2]);
    if (!(d_norm > 1.0e-12)) {
        d_vec = bc.direction_unit;
        d_norm = std::sqrt(d_vec[0] * d_vec[0] + d_vec[1] * d_vec[1] + d_vec[2] * d_vec[2]);
        if (!(d_norm > 1.0e-12)) {
            return false;
        }
    }
    d_vec[0] /= d_norm;
    d_vec[1] /= d_norm;
    d_vec[2] /= d_norm;

    Vec3 t_vec{
        n_out[1] * d_vec[2] - n_out[2] * d_vec[1],
        n_out[2] * d_vec[0] - n_out[0] * d_vec[2],
        n_out[0] * d_vec[1] - n_out[1] * d_vec[0],
    };
    const double t_norm = std::sqrt(t_vec[0] * t_vec[0] + t_vec[1] * t_vec[1] + t_vec[2] * t_vec[2]);
    if (t_norm > 1.0e-12) {
        t_vec[0] /= t_norm;
        t_vec[1] /= t_norm;
        t_vec[2] /= t_norm;
    } else {
        t_vec = {0.0, 0.0, 0.0};
    }

    const double rx = x_phys[0] - bc.center_m[0];
    const double ry = x_phys[1] - bc.center_m[1];
    const double rz = x_phys[2] - bc.center_m[2];
    const double s_long = rx * d_vec[0] + ry * d_vec[1] + rz * d_vec[2];
    const double s_trans = rx * t_vec[0] + ry * t_vec[1] + rz * t_vec[2];

    if (bc.aperture_m > 0.0 && t_norm > 1.0e-12) {
        const double half_ap = 0.5 * bc.aperture_m;
        const double ap_tol = 1.0e-9 * std::max(bc.aperture_m, bc.pitch_m);
        if (std::abs(s_trans) > half_ap + ap_tol) {
            return false;
        }
    }

    const int n_fingers = static_cast<int>(2u * bc.finger_pairs);
    const double half_pitch = 0.5 * bc.pitch_m;
    const double half_finger_w = 0.5 * bc.metallization_ratio * half_pitch;
    const double shifted = s_long / half_pitch + 0.5 * static_cast<double>(n_fingers - 1);
    const int k = static_cast<int>(std::llround(shifted));
    if (k < 0 || k >= n_fingers) {
        return false;
    }
    const double dist_c = std::abs(shifted - static_cast<double>(k)) * half_pitch;
    const double f_tol = 1.0e-9 * half_pitch;
    if (dist_c > half_finger_w + f_tol) {
        return false;
    }
    if (bc.bipolar) {
        out_weight = ((k & 1) == 0) ? 0.5 : -0.5;
    } else {
        out_weight = ((k & 1) == 0) ? 1.0 : 0.0;
    }
    return true;
}

bool parse_piezo_ext_abi(
    const fullmag_fem_mechanics_piezo_ext_v1 &abi,
    uint32_t &out_potential_order,
    uint32_t &out_gauss_solver_policy,
    double &out_gauss_rel_tol,
    double &out_gauss_abs_tol,
    std::vector<PiezoRegionMaterial> &out_regions,
    std::vector<PiezoElectricBcRuntimeSpec> &out_bcs,
    std::string &error)
{
    error.clear();
    out_regions.clear();
    out_bcs.clear();

    if (abi.abi_version != FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION ||
        abi.struct_size != sizeof(fullmag_fem_mechanics_piezo_ext_v1)) {
        error = "fullmag_fem_mechanics_piezo_ext_v1 ABI version/size mismatch";
        return false;
    }
    if (abi.potential_order != 1u && abi.potential_order != 2u) {
        error = "piezoelectric potential_order must be 1 or 2, got " +
                std::to_string(abi.potential_order);
        return false;
    }
    if (abi.gauss_solver_policy > FULLMAG_FEM_PIEZO_GAUSS_SOLVER_PCG) {
        error = "unrecognized piezoelectric gauss_solver_policy=" +
                std::to_string(abi.gauss_solver_policy);
        return false;
    }
    if (!std::isfinite(abi.gauss_rel_tol) || abi.gauss_rel_tol < 0.0 ||
        !std::isfinite(abi.gauss_abs_tol) || abi.gauss_abs_tol < 0.0) {
        error = "piezoelectric Gauss tolerances must be finite and non-negative";
        return false;
    }
    if (abi.region_piezo_count > 0u && abi.region_piezo == nullptr) {
        error = "region_piezo pointer is null while region_piezo_count > 0";
        return false;
    }
    if (abi.electric_bc_count > 0u && abi.electric_bcs == nullptr) {
        error = "electric_bcs pointer is null while electric_bc_count > 0";
        return false;
    }
    if (abi.env_table_len > 0u && (abi.env_times_s == nullptr || abi.env_values == nullptr)) {
        error = "piezoelectric envelope table pointers are null while env_table_len > 0";
        return false;
    }

    out_potential_order = abi.potential_order;
    out_gauss_solver_policy = abi.gauss_solver_policy;
    out_gauss_rel_tol = (abi.gauss_rel_tol > 0.0) ? abi.gauss_rel_tol : 1.0e-12;
    out_gauss_abs_tol = (abi.gauss_abs_tol > 0.0) ? abi.gauss_abs_tol : 1.0e-15;

    out_regions.reserve(static_cast<size_t>(abi.region_piezo_count));
    for (uint64_t i = 0; i < abi.region_piezo_count; ++i) {
        const auto &src = abi.region_piezo[i];
        PiezoRegionMaterial mat{};
        mat.cell_marker = src.cell_marker;
        mat.piezo_active = (src.piezo_active != 0u);
        if (mat.piezo_active) {
            if (mat.cell_marker == 0u) {
                error = "piezoelectric region_piezo entry has invalid cell_marker=0";
                return false;
            }
            for (int k = 0; k < 3; ++k) {
                for (int m = 0; m < 6; ++m) {
                    const double val = src.e_voigt_lab_c_m2[k * 6 + m];
                    if (!std::isfinite(val)) {
                        error = "non-finite piezoelectric coupling tensor e_voigt_lab on marker " +
                                std::to_string(mat.cell_marker);
                        return false;
                    }
                    mat.e_voigt_lab[static_cast<size_t>(k)][static_cast<size_t>(m)] = val;
                }
            }
            const double *eu = src.epsilon_s_lab_upper;
            for (int idx = 0; idx < 6; ++idx) {
                if (!std::isfinite(eu[idx])) {
                    error = "non-finite clamped permittivity epsilon^S on marker " +
                            std::to_string(mat.cell_marker);
                    return false;
                }
            }
            mat.eps_s_lab = {{
                {{eu[0], eu[1], eu[2]}},
                {{eu[1], eu[3], eu[4]}},
                {{eu[2], eu[4], eu[5]}},
            }};
            if (!is_symmetric_3x3_spd(mat.eps_s_lab)) {
                error = "piezoelectric clamped permittivity epsilon^S is not strictly SPD on marker " +
                        std::to_string(mat.cell_marker);
                return false;
            }
            if (!std::isfinite(src.free_charge_density_c_m3)) {
                error = "non-finite free_charge_density_c_m3 on marker " +
                        std::to_string(mat.cell_marker);
                return false;
            }
            mat.free_charge_density_c_m3 = src.free_charge_density_c_m3;
        }
        out_regions.push_back(std::move(mat));
    }

    out_bcs.reserve(static_cast<size_t>(abi.electric_bc_count));
    for (uint64_t i = 0; i < abi.electric_bc_count; ++i) {
        const auto &src = abi.electric_bcs[i];
        if (src.kind > FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE) {
            error = "unrecognized electric BC kind=" + std::to_string(src.kind);
            return false;
        }
        if (!std::isfinite(src.voltage_v) ||
            !std::isfinite(src.voltage_phasor_re_im[0]) ||
            !std::isfinite(src.voltage_phasor_re_im[1]) ||
            !std::isfinite(src.total_charge_c) ||
            !std::isfinite(src.pitch_m) ||
            !std::isfinite(src.metallization_ratio) ||
            !std::isfinite(src.aperture_m) ||
            !std::isfinite(src.frequency_hz) ||
            !std::isfinite(src.phase_rad)) {
            error = "non-finite scalar field in electric BC index " + std::to_string(i);
            return false;
        }
        for (int c = 0; c < 3; ++c) {
            if (!std::isfinite(src.center_m[c]) || !std::isfinite(src.direction_unit[c])) {
                error = "non-finite vector field in electric BC index " + std::to_string(i);
                return false;
            }
        }

        PiezoElectricBcRuntimeSpec bc{};
        bc.facet_marker = src.facet_marker;
        bc.kind = src.kind;
        bc.face_mask = src.face_mask;
        bc.region_marker = src.region_marker;
        bc.electrode_index = src.electrode_index;
        bc.finger_pairs = src.finger_pairs;
        bc.bipolar = (src.bipolar != 0u);
        bc.voltage_v = src.voltage_v;
        bc.voltage_phasor = {src.voltage_phasor_re_im[0], src.voltage_phasor_re_im[1]};
        bc.total_charge_c = src.total_charge_c;
        bc.center_m = {src.center_m[0], src.center_m[1], src.center_m[2]};
        bc.direction_unit = {src.direction_unit[0], src.direction_unit[1], src.direction_unit[2]};
        bc.pitch_m = src.pitch_m;
        bc.metallization_ratio = src.metallization_ratio;
        bc.aperture_m = src.aperture_m;
        bc.frequency_hz = src.frequency_hz;
        bc.phase_rad = src.phase_rad;

        if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE) {
            if (bc.finger_pairs == 0u || !(bc.pitch_m > 0.0) ||
                !(bc.metallization_ratio > 0.0 && bc.metallization_ratio < 1.0)) {
                error = "IDT voltage drive requires finger_pairs >= 1, pitch_m > 0, and "
                        "0 < metallization_ratio < 1";
                return false;
            }
            const double dn = std::sqrt(
                bc.direction_unit[0] * bc.direction_unit[0] +
                bc.direction_unit[1] * bc.direction_unit[1] +
                bc.direction_unit[2] * bc.direction_unit[2]);
            if (!(dn > 1.0e-12)) {
                error = "IDT voltage drive direction_unit must be non-zero";
                return false;
            }
            bc.direction_unit[0] /= dn;
            bc.direction_unit[1] /= dn;
            bc.direction_unit[2] /= dn;
        }

        if (src.env_kind != 0u) {
            fullmag_fem_drive_envelope_desc_v1 env_abi{};
            env_abi.env_kind = src.env_kind;
            env_abi.interp_mode = static_cast<uint32_t>(src.env_interp_extrap & 0xffffu);
            env_abi.extrap_mode = static_cast<uint32_t>((src.env_interp_extrap >> 16u) & 0xffffu);
            for (int p = 0; p < 4; ++p) {
                env_abi.params[p] = src.env_params[p];
            }
            if (src.env_kind == 4u || src.env_kind == 6u) {
                const uint64_t end =
                    static_cast<uint64_t>(src.env_table_offset) +
                    static_cast<uint64_t>(src.env_table_count);
                if (src.env_table_count == 0u || end > abi.env_table_len ||
                    abi.env_times_s == nullptr || abi.env_values == nullptr) {
                    error = "electric BC tabulated envelope table slice out of bounds";
                    return false;
                }
                env_abi.times_s = abi.env_times_s + src.env_table_offset;
                env_abi.values = abi.env_values + src.env_table_offset;
                env_abi.point_count = src.env_table_count;
            }
            if (!DriveEnvelopeRuntimeSpec::from_abi(env_abi, bc.envelope, error)) {
                return false;
            }
        }
        out_bcs.push_back(std::move(bc));
    }

    return true;
}

#if FULLMAG_HAS_MFEM_STACK

const PiezoRegionMaterial *FemPiezoOperators::material_for_element(int elem_idx) const noexcept {
    if (!mesh_space_ || !mesh_space_->submesh || elem_idx < 0 ||
        elem_idx >= mesh_space_->submesh->GetNE()) {
        return nullptr;
    }
    const uint32_t marker = static_cast<uint32_t>(mesh_space_->submesh->GetAttribute(elem_idx));
    auto it = materials_by_marker_.find(marker);
    if (it == materials_by_marker_.end() || !it->second.piezo_active) {
        return nullptr;
    }
    return &it->second;
}

bool FemPiezoOperators::initialize(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &elastic_ops,
    const fullmag_fem_mechanics_piezo_ext_v1 &piezo_abi,
    std::string &error)
{
    error.clear();
    active_ = false;
    mesh_space_ = &mesh_space;
    elastic_ops_ = &elastic_ops;
    materials_by_marker_.clear();
    electric_bcs_.clear();
    raw_to_cond_.clear();
    ess_mask_.clear();
    ess_bc_owner_.clear();
    ess_spatial_weight_.clear();
    gauge_pinned_dofs_.clear();
    floating_master_dofs_.clear();
    k_u_phi_.reset();
    k_phi_u_.reset();
    k_phi_phi_.reset();
    k_phi_phi_elim_.reset();
    mkl_gauss_solver_.reset();
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
    mumps_gauss_solver_.reset();
#endif
    dense_chol_lower_.clear();
    gauss_direct_kind_ = GaussDirectKind::None;
    n_raw_dofs_ = 0;
    n_cond_dofs_ = 0;
    n_floating_dofs_ = 0;
    has_time_varying_dirichlet_ = false;

    if (!mesh_space.submesh || elastic_ops.n_vdofs() <= 0) {
        error = "FemPiezoOperators::initialize requires initialized MechanicalSubMeshSpace and FemElasticOperators";
        return false;
    }

    std::vector<PiezoRegionMaterial> regions;
    if (!parse_piezo_ext_abi(
            piezo_abi, potential_order_, gauss_solver_policy_,
            gauss_rel_tol_, gauss_abs_tol_, regions, electric_bcs_, error)) {
        return false;
    }

    bool any_piezo_region = false;
    for (const auto &reg : regions) {
        materials_by_marker_[reg.cell_marker] = reg;
        if (reg.piezo_active) {
            any_piezo_region = true;
        }
    }
    if (!any_piezo_region) {
        return true;
    }

    mfem::Mesh &sub = *mesh_space.submesh;
    const mfem::FiniteElementSpace &u_fespace = elastic_ops.u_fespace();
    const int n_u_dofs = u_fespace.GetVSize();

    phi_fec_ = std::make_unique<mfem::H1_FECollection>(static_cast<int>(potential_order_), 3);
    phi_fespace_ = std::make_unique<mfem::FiniteElementSpace>(&sub, phi_fec_.get(), 1);
    linear_fec_ = std::make_unique<mfem::H1_FECollection>(1, 3);
    n_raw_dofs_ = phi_fespace_->GetNDofs();

    // 1. Identify piezo-active elements, active raw scalar DOFs, and piezo global bounding box.
    std::vector<uint8_t> raw_active(static_cast<size_t>(n_raw_dofs_), 0u);
    Vec3 piezo_bmin{
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity()};
    Vec3 piezo_bmax{
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity()};
    int n_piezo_elems = 0;
    mfem::Array<int> phi_edofs;
    mfem::Array<int> elem_verts;
    for (int e = 0; e < sub.GetNE(); ++e) {
        if (material_for_element(e) == nullptr) {
            continue;
        }
        ++n_piezo_elems;
        phi_fespace_->GetElementDofs(e, phi_edofs);
        for (int a = 0; a < phi_edofs.Size(); ++a) {
            const int r = (phi_edofs[a] >= 0) ? phi_edofs[a] : (-1 - phi_edofs[a]);
            if (r >= 0 && r < n_raw_dofs_) {
                raw_active[static_cast<size_t>(r)] = 1u;
            }
        }
        sub.GetElementVertices(e, elem_verts);
        for (int a = 0; a < elem_verts.Size(); ++a) {
            const double *v = sub.GetVertex(elem_verts[a]);
            for (int c = 0; c < 3; ++c) {
                piezo_bmin[static_cast<size_t>(c)] = std::min(piezo_bmin[static_cast<size_t>(c)], v[c]);
                piezo_bmax[static_cast<size_t>(c)] = std::max(piezo_bmax[static_cast<size_t>(c)], v[c]);
            }
        }
    }
    if (n_piezo_elems == 0) {
        error = "FemPiezoOperators::initialize: piezo_active region markers matched zero mechanical elements";
        return false;
    }

    // 2. Collect ALL piezo boundary facets (both submesh exterior facets on piezo elements
    //    AND internal piezo-to-nonpiezo interface faces of submesh!).
    std::vector<PiezoBoundaryFacetRecord> piezo_facets;
    mfem::Vector x_phys(3);

    // 2a. Exterior submesh boundary facets owned by piezo elements.
    for (const auto &bf : mesh_space.boundary_facets) {
        if (bf.submesh_bdr_elem < 0 || bf.submesh_elem < 0) {
            continue;
        }
        if (material_for_element(bf.submesh_elem) == nullptr) {
            continue;
        }
        PiezoBoundaryFacetRecord rec{};
        rec.is_submesh_exterior = true;
        rec.submesh_bdr_elem = bf.submesh_bdr_elem;
        rec.piezo_elem = bf.submesh_elem;
        rec.region_marker = bf.region_marker;
        rec.bdr_attr = bf.reconstructed_bdr_attr;
        rec.centroid = bf.centroid;
        rec.outward_normal = bf.outward_normal;
        rec.mech_global_face_mask = bf.global_face_mask;
        rec.region_face_mask = bf.region_face_mask;

        mfem::Array<int> bdofs;
        phi_fespace_->GetBdrElementDofs(bf.submesh_bdr_elem, bdofs);
        const mfem::FiniteElement *bfe = phi_fespace_->GetBE(bf.submesh_bdr_elem);
        mfem::ElementTransformation *btr = sub.GetBdrElementTransformation(bf.submesh_bdr_elem);
        const mfem::IntegrationRule &nodes = bfe->GetNodes();
        rec.raw_phi_dofs.reserve(static_cast<size_t>(bdofs.Size()));
        rec.dof_coords.reserve(static_cast<size_t>(bdofs.Size()));
        for (int a = 0; a < bdofs.Size(); ++a) {
            const int r = (bdofs[a] >= 0) ? bdofs[a] : (-1 - bdofs[a]);
            btr->Transform(nodes.IntPoint(a), x_phys);
            rec.raw_phi_dofs.push_back(r);
            rec.dof_coords.push_back({x_phys(0), x_phys(1), x_phys(2)});
        }
        rec.piezo_global_face_mask = compute_face_box_mask(rec.dof_coords, piezo_bmin, piezo_bmax);
        piezo_facets.push_back(std::move(rec));
    }

    // 2b. Internal piezo-to-nonpiezo interface faces inside submesh.
    // Build parent-facet attribute lookup for optional facet_marker matching on interior interfaces.
    std::unordered_map<MechanicalFaceKey, int, MechanicalFaceKeyHash> parent_face_attr_map;
    if (mesh_space.owned_parent_mesh != nullptr) {
        const mfem::Mesh &pm = *mesh_space.owned_parent_mesh;
        mfem::Array<int> bverts;
        for (int be = 0; be < pm.GetNBE(); ++be) {
            pm.GetBdrElementVertices(be, bverts);
            if (bverts.Size() >= 3 && bverts.Size() <= 4) {
                uint32_t pv[4] = {};
                for (int a = 0; a < bverts.Size(); ++a) {
                    pv[a] = static_cast<uint32_t>(bverts[a]);
                }
                parent_face_attr_map[make_mechanical_face_key(pv, static_cast<uint8_t>(bverts.Size()))] =
                    pm.GetBdrAttribute(be);
            }
        }
    }

    const int n_faces = sub.GetNumFaces();
    mfem::Array<int> fverts;
    for (int f = 0; f < n_faces; ++f) {
        int e1 = -1;
        int e2 = -1;
        sub.GetFaceElements(f, &e1, &e2);
        if (e1 < 0 || e2 < 0) {
            continue; // Exterior boundary already handled in 2a.
        }
        const bool p1 = (material_for_element(e1) != nullptr);
        const bool p2 = (material_for_element(e2) != nullptr);
        if (p1 == p2) {
            continue;
        }
        const int e_piezo = p1 ? e1 : e2;
        const int e_other = p1 ? e2 : e1;
        sub.GetFaceVertices(f, fverts);
        if (fverts.Size() < 3) {
            continue;
        }
        std::vector<Vec3> fcoords(static_cast<size_t>(fverts.Size()));
        Vec3 fcent{0.0, 0.0, 0.0};
        for (int a = 0; a < fverts.Size(); ++a) {
            const double *v = sub.GetVertex(fverts[a]);
            fcoords[static_cast<size_t>(a)] = {v[0], v[1], v[2]};
            fcent[0] += v[0];
            fcent[1] += v[1];
            fcent[2] += v[2];
        }
        const double inv_fv = 1.0 / static_cast<double>(fverts.Size());
        fcent[0] *= inv_fv;
        fcent[1] *= inv_fv;
        fcent[2] *= inv_fv;

        // Compute outward normal from e_piezo toward e_other.
        const Vec3 e1v{
            fcoords[1][0] - fcoords[0][0],
            fcoords[1][1] - fcoords[0][1],
            fcoords[1][2] - fcoords[0][2]};
        const Vec3 e2v{
            fcoords[2][0] - fcoords[0][0],
            fcoords[2][1] - fcoords[0][1],
            fcoords[2][2] - fcoords[0][2]};
        Vec3 n_out{
            e1v[1] * e2v[2] - e1v[2] * e2v[1],
            e1v[2] * e2v[0] - e1v[0] * e2v[2],
            e1v[0] * e2v[1] - e1v[1] * e2v[0]};
        const double n_len = std::sqrt(n_out[0] * n_out[0] + n_out[1] * n_out[1] + n_out[2] * n_out[2]);
        if (!(n_len > 0.0)) {
            continue;
        }
        n_out[0] /= n_len;
        n_out[1] /= n_len;
        n_out[2] /= n_len;
        const Vec3 c_piezo = compute_element_centroid(sub, e_piezo);
        const Vec3 c_other = compute_element_centroid(sub, e_other);
        const double orient =
            (c_other[0] - c_piezo[0]) * n_out[0] +
            (c_other[1] - c_piezo[1]) * n_out[1] +
            (c_other[2] - c_piezo[2]) * n_out[2];
        if (orient < 0.0) {
            n_out[0] = -n_out[0];
            n_out[1] = -n_out[1];
            n_out[2] = -n_out[2];
        }

        // Exact face scalar DOFs via convex plane test on e_piezo's H1(P_p) nodal coordinates!
        double h_face = 0.0;
        for (size_t a = 0; a < fcoords.size(); ++a) {
            const double dx = fcoords[a][0] - fcent[0];
            const double dy = fcoords[a][1] - fcent[1];
            const double dz = fcoords[a][2] - fcent[2];
            h_face = std::max(h_face, std::sqrt(dx * dx + dy * dy + dz * dz));
        }
        const double plane_tol = std::max(1.0e-7 * h_face, 1.0e-15);

        PiezoBoundaryFacetRecord rec{};
        rec.is_submesh_exterior = false;
        rec.submesh_face = f;
        rec.piezo_elem = e_piezo;
        rec.region_marker = static_cast<uint32_t>(sub.GetAttribute(e_piezo));
        rec.centroid = fcent;
        rec.outward_normal = n_out;
        rec.piezo_global_face_mask = compute_face_box_mask(fcoords, piezo_bmin, piezo_bmax);
        rec.mech_global_face_mask = compute_face_box_mask(fcoords, mesh_space.mech_bbox_min, mesh_space.mech_bbox_max);
        auto it_rmin = mesh_space.region_bbox_min.find(rec.region_marker);
        auto it_rmax = mesh_space.region_bbox_max.find(rec.region_marker);
        if (it_rmin != mesh_space.region_bbox_min.end() && it_rmax != mesh_space.region_bbox_max.end()) {
            rec.region_face_mask = compute_face_box_mask(fcoords, it_rmin->second, it_rmax->second);
        } else {
            rec.region_face_mask = rec.piezo_global_face_mask;
        }
        if (fverts.Size() <= 4) {
            uint32_t pv[4] = {};
            for (int a = 0; a < fverts.Size(); ++a) {
                pv[a] = mesh_space.mech_vertex_to_parent[static_cast<size_t>(fverts[a])];
            }
            auto it_attr = parent_face_attr_map.find(
                make_mechanical_face_key(pv, static_cast<uint8_t>(fverts.Size())));
            if (it_attr != parent_face_attr_map.end()) {
                rec.bdr_attr = it_attr->second;
            }
        }

        phi_fespace_->GetElementDofs(e_piezo, phi_edofs);
        const mfem::FiniteElement *fe_p = phi_fespace_->GetFE(e_piezo);
        mfem::ElementTransformation *tr_p = sub.GetElementTransformation(e_piezo);
        const mfem::IntegrationRule &enodes = fe_p->GetNodes();
        for (int a = 0; a < phi_edofs.Size(); ++a) {
            tr_p->Transform(enodes.IntPoint(a), x_phys);
            const double dist = std::abs(
                (x_phys(0) - fcent[0]) * n_out[0] +
                (x_phys(1) - fcent[1]) * n_out[1] +
                (x_phys(2) - fcent[2]) * n_out[2]);
            if (dist <= plane_tol) {
                const int r = (phi_edofs[a] >= 0) ? phi_edofs[a] : (-1 - phi_edofs[a]);
                rec.raw_phi_dofs.push_back(r);
                rec.dof_coords.push_back({x_phys(0), x_phys(1), x_phys(2)});
            }
        }
        piezo_facets.push_back(std::move(rec));
    }

    auto match_facets_for_bc = [&](const PiezoElectricBcRuntimeSpec &bc) -> std::vector<size_t> {
        std::vector<size_t> matched;
        for (size_t fi = 0; fi < piezo_facets.size(); ++fi) {
            const auto &rec = piezo_facets[fi];
            if (bc.region_marker != 0u && rec.region_marker != bc.region_marker) {
                continue;
            }
            if (bc.facet_marker != 0u) {
                if (rec.bdr_attr == static_cast<int>(bc.facet_marker)) {
                    matched.push_back(fi);
                }
                continue;
            }
            if (bc.face_mask == 0u) {
                continue;
            }
            if ((bc.face_mask & (1u << 6u)) != 0u) {
                if (rec.is_submesh_exterior || bc.region_marker != 0u) {
                    matched.push_back(fi);
                }
                continue;
            }
            const auto &fmask = (bc.region_marker != 0u) ? rec.region_face_mask : rec.piezo_global_face_mask;
            bool hit = false;
            for (int bit = 0; bit < 6; ++bit) {
                if ((bc.face_mask & (1u << static_cast<uint32_t>(bit))) != 0u &&
                    fmask[static_cast<size_t>(bit)]) {
                    hit = true;
                    break;
                }
            }
            if (hit) {
                matched.push_back(fi);
            }
        }
        return matched;
    };

    // 3. Resolve Dirichlet BCs & Floating Electrodes onto raw active DOFs.
    std::vector<uint8_t> raw_is_dirichlet(static_cast<size_t>(n_raw_dofs_), 0u);
    std::vector<int> raw_bc_owner(static_cast<size_t>(n_raw_dofs_), -1);
    std::vector<double> raw_bc_weight(static_cast<size_t>(n_raw_dofs_), 0.0);

    // First pass: Dirichlet-type BCs (Grounded, DirichletPotential, IdtVoltageDrive).
    for (size_t bi = 0; bi < electric_bcs_.size(); ++bi) {
        const auto &bc = electric_bcs_[bi];
        if (bc.kind != FULLMAG_FEM_ELECTRIC_BC_GROUNDED &&
            bc.kind != FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL &&
            bc.kind != FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE) {
            continue;
        }
        const std::vector<size_t> matched = match_facets_for_bc(bc);
        if (matched.empty()) {
            error = "FemPiezoOperators::initialize: electric BC index " + std::to_string(bi) +
                    " (kind=" + std::to_string(bc.kind) +
                    ", facet_marker=" + std::to_string(bc.facet_marker) +
                    ", face_mask=" + std::to_string(bc.face_mask) +
                    ", region_marker=" + std::to_string(bc.region_marker) +
                    ") matched zero piezoelectric boundary facets";
            return false;
        }
        int matched_dofs = 0;
        for (size_t fi : matched) {
            const auto &rec = piezo_facets[fi];
            for (size_t k = 0; k < rec.raw_phi_dofs.size(); ++k) {
                const int r = rec.raw_phi_dofs[k];
                if (r < 0 || r >= n_raw_dofs_ || raw_active[static_cast<size_t>(r)] == 0u) {
                    continue;
                }
                if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_GROUNDED) {
                    raw_is_dirichlet[static_cast<size_t>(r)] = 1u;
                    raw_bc_owner[static_cast<size_t>(r)] = static_cast<int>(bi);
                    raw_bc_weight[static_cast<size_t>(r)] = 0.0;
                    ++matched_dofs;
                } else if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL) {
                    raw_is_dirichlet[static_cast<size_t>(r)] = 1u;
                    raw_bc_owner[static_cast<size_t>(r)] = static_cast<int>(bi);
                    raw_bc_weight[static_cast<size_t>(r)] = 1.0;
                    ++matched_dofs;
                } else if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE) {
                    double w_finger = 0.0;
                    if (evaluate_idt_finger_polarity(bc, rec.dof_coords[k], rec.outward_normal, w_finger)) {
                        raw_is_dirichlet[static_cast<size_t>(r)] = 1u;
                        raw_bc_owner[static_cast<size_t>(r)] = static_cast<int>(bi);
                        raw_bc_weight[static_cast<size_t>(r)] = w_finger;
                        ++matched_dofs;
                    }
                }
            }
        }
        if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE && matched_dofs == 0) {
            error = "FemPiezoOperators::initialize: IDT voltage drive index " + std::to_string(bi) +
                    " matched zero metallized finger DOFs on the piezoelectric surface "
                    "(check mesh resolution vs finger width, center_m, direction_unit, pitch_m)";
            return false;
        }
        if (bc.kind == FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE ||
            (bc.kind == FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL &&
             (bc.envelope.is_active() || bc.frequency_hz != 0.0))) {
            has_time_varying_dirichlet_ = true;
        }
    }

    // Second pass: Floating electrodes (condense all non-Dirichlet raw DOFs per electrode_index).
    std::vector<int> raw_floating_elec_id(static_cast<size_t>(n_raw_dofs_), -1);
    std::map<uint32_t, double> floating_charge_by_id;
    std::map<uint32_t, std::vector<int>> floating_dofs_by_id;
    for (size_t bi = 0; bi < electric_bcs_.size(); ++bi) {
        const auto &bc = electric_bcs_[bi];
        if (bc.kind != FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE) {
            continue;
        }
        const uint32_t elec_id =
            (bc.electrode_index != UINT32_MAX) ? bc.electrode_index : static_cast<uint32_t>(bi);
        const std::vector<size_t> matched = match_facets_for_bc(bc);
        if (matched.empty()) {
            error = "FemPiezoOperators::initialize: FloatingElectrode (electrode_index=" +
                    std::to_string(elec_id) + ") matched zero piezoelectric boundary facets";
            return false;
        }
        floating_charge_by_id[elec_id] += bc.total_charge_c;
        for (size_t fi : matched) {
            const auto &rec = piezo_facets[fi];
            for (int r : rec.raw_phi_dofs) {
                if (r < 0 || r >= n_raw_dofs_ || raw_active[static_cast<size_t>(r)] == 0u) {
                    continue;
                }
                if (raw_is_dirichlet[static_cast<size_t>(r)] != 0u) {
                    continue; // Explicit Dirichlet potential takes precedence on shared edges.
                }
                const int prev = raw_floating_elec_id[static_cast<size_t>(r)];
                if (prev >= 0 && prev != static_cast<int>(elec_id)) {
                    error = "FemPiezoOperators::initialize: two distinct FloatingElectrode BCs (" +
                            std::to_string(prev) + " and " + std::to_string(elec_id) +
                            ") share a boundary DOF; distinct floating electrodes must be disjoint";
                    return false;
                }
                if (prev < 0) {
                    raw_floating_elec_id[static_cast<size_t>(r)] = static_cast<int>(elec_id);
                    floating_dofs_by_id[elec_id].push_back(r);
                }
            }
        }
    }

    // Build raw_to_cond_ condensation map!
    raw_to_cond_.assign(static_cast<size_t>(n_raw_dofs_), -1);
    std::map<uint32_t, int> elec_id_to_master_cond;
    int next_cond = 0;

    // First allocate one condensed master DOF per non-empty floating electrode.
    for (const auto &kv : floating_dofs_by_id) {
        if (kv.second.empty()) {
            continue;
        }
        const int master = next_cond++;
        elec_id_to_master_cond[kv.first] = master;
        floating_master_dofs_.push_back(master);
        for (int r : kv.second) {
            raw_to_cond_[static_cast<size_t>(r)] = master;
        }
    }
    n_floating_dofs_ = static_cast<int>(floating_master_dofs_.size());

    // Then allocate 1-to-1 condensed DOFs for all remaining active raw DOFs.
    for (int r = 0; r < n_raw_dofs_; ++r) {
        if (raw_active[static_cast<size_t>(r)] != 0u && raw_to_cond_[static_cast<size_t>(r)] < 0) {
            raw_to_cond_[static_cast<size_t>(r)] = next_cond++;
        }
    }
    n_cond_dofs_ = next_cond;
    if (n_cond_dofs_ <= 0) {
        error = "FemPiezoOperators::initialize: zero condensed piezoelectric DOFs";
        return false;
    }

    ess_mask_.assign(static_cast<size_t>(n_cond_dofs_), 0u);
    ess_bc_owner_.assign(static_cast<size_t>(n_cond_dofs_), -1);
    ess_spatial_weight_.assign(static_cast<size_t>(n_cond_dofs_), 0.0);
    for (int r = 0; r < n_raw_dofs_; ++r) {
        const int c = raw_to_cond_[static_cast<size_t>(r)];
        if (c >= 0 && raw_is_dirichlet[static_cast<size_t>(r)] != 0u) {
            ess_mask_[static_cast<size_t>(c)] = 1u;
            ess_bc_owner_[static_cast<size_t>(c)] = raw_bc_owner[static_cast<size_t>(r)];
            ess_spatial_weight_[static_cast<size_t>(c)] = raw_bc_weight[static_cast<size_t>(r)];
        }
    }

    // 4. Assemble exact condensed bilinear blocks K_u_phi, K_phi_phi, and q_free_cond, q_elec_cond!
    k_u_phi_ = std::make_unique<mfem::SparseMatrix>(n_u_dofs, n_cond_dofs_);
    k_phi_phi_ = std::make_unique<mfem::SparseMatrix>(n_cond_dofs_, n_cond_dofs_);
    q_free_cond_.SetSize(n_cond_dofs_);
    q_free_cond_ = 0.0;
    q_elec_cond_.SetSize(n_cond_dofs_);
    q_elec_cond_ = 0.0;

    for (const auto &kv : elec_id_to_master_cond) {
        q_elec_cond_(kv.second) += floating_charge_by_id[kv.first];
    }

    // Also build adjacency of condensed DOFs for piezo connected-component decomposition.
    std::vector<std::vector<int>> cond_adj(static_cast<size_t>(n_cond_dofs_));

    mfem::Array<int> u_vdofs;
    mfem::DenseMatrix u_dshape_ref;
    mfem::DenseMatrix u_dshape_phys;
    mfem::DenseMatrix b_mat;
    mfem::Vector phi_shape;
    mfem::DenseMatrix phi_dshape_ref;
    mfem::DenseMatrix phi_dshape_phys;

    for (int e = 0; e < sub.GetNE(); ++e) {
        const PiezoRegionMaterial *pmat = material_for_element(e);
        if (pmat == nullptr) {
            continue;
        }
        const mfem::FiniteElement &fe_u = *u_fespace.GetFE(e);
        const mfem::FiniteElement &fe_phi = *phi_fespace_->GetFE(e);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_u_vdofs(u_fespace, e, u_vdofs);
        phi_fespace_->GetElementDofs(e, phi_edofs);

        const int nd_u = fe_u.GetDof();
        const int n_el_u = 3 * nd_u;
        const int nd_phi = fe_phi.GetDof();
        u_dshape_ref.SetSize(nd_u, 3);
        u_dshape_phys.SetSize(nd_u, 3);
        phi_shape.SetSize(nd_phi);
        phi_dshape_ref.SetSize(nd_phi, 3);
        phi_dshape_phys.SetSize(nd_phi, 3);

        const std::vector<double> b_div_bar = elastic_ops.bbar_mean_gradient(e);
        const int q_order = std::max(2 * std::max(fe_u.GetOrder(), fe_phi.GetOrder()), 2);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe_phi.GetGeomType(), q_order);

        mfem::DenseMatrix ke_uphi(n_el_u, nd_phi);
        mfem::DenseMatrix ke_phiphi(nd_phi, nd_phi);
        std::vector<double> qe_free(static_cast<size_t>(nd_phi), 0.0);
        ke_uphi = 0.0;
        ke_phiphi = 0.0;

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            const double w = ip.weight * tr.Weight();
            if (!(w > 0.0)) {
                continue;
            }
            const mfem::DenseMatrix &inv_j = tr.InverseJacobian();

            fe_u.CalcDShape(ip, u_dshape_ref);
            mfem::Mult(u_dshape_ref, inv_j, u_dshape_phys);
            build_standard_voigt_b_matrix(u_dshape_phys, b_mat);
            apply_bbar_correction_to_b(u_dshape_phys, b_div_bar, b_mat);

            fe_phi.CalcShape(ip, phi_shape);
            fe_phi.CalcDShape(ip, phi_dshape_ref);
            mfem::Mult(phi_dshape_ref, inv_j, phi_dshape_phys);

            // (K_u_phi)_{I, a} += w * sum_{M=0..5} B_{M, I} * (sum_{k=0..2} e_{kM} * d_k psi_a)
            for (int a = 0; a < nd_phi; ++a) {
                const double gx = phi_dshape_phys(a, 0);
                const double gy = phi_dshape_phys(a, 1);
                const double gz = phi_dshape_phys(a, 2);
                double et_grad[6];
                for (int m = 0; m < 6; ++m) {
                    et_grad[m] =
                        pmat->e_voigt_lab[0][static_cast<size_t>(m)] * gx +
                        pmat->e_voigt_lab[1][static_cast<size_t>(m)] * gy +
                        pmat->e_voigt_lab[2][static_cast<size_t>(m)] * gz;
                }
                for (int i = 0; i < n_el_u; ++i) {
                    double dot = 0.0;
                    for (int m = 0; m < 6; ++m) {
                        dot += b_mat(m, i) * et_grad[m];
                    }
                    ke_uphi(i, a) += w * dot;
                }

                // (K_phi_phi)_{a, b} += w * (grad psi_a)^T * eps^S * (grad psi_b)
                const double egx =
                    pmat->eps_s_lab[0][0] * gx + pmat->eps_s_lab[0][1] * gy + pmat->eps_s_lab[0][2] * gz;
                const double egy =
                    pmat->eps_s_lab[1][0] * gx + pmat->eps_s_lab[1][1] * gy + pmat->eps_s_lab[1][2] * gz;
                const double egz =
                    pmat->eps_s_lab[2][0] * gx + pmat->eps_s_lab[2][1] * gy + pmat->eps_s_lab[2][2] * gz;
                for (int b = a; b < nd_phi; ++b) {
                    const double val =
                        w * (egx * phi_dshape_phys(b, 0) +
                             egy * phi_dshape_phys(b, 1) +
                             egz * phi_dshape_phys(b, 2));
                    ke_phiphi(a, b) += val;
                    if (b != a) {
                        ke_phiphi(b, a) += val;
                    }
                }

                if (pmat->free_charge_density_c_m3 != 0.0) {
                    qe_free[static_cast<size_t>(a)] += w * pmat->free_charge_density_c_m3 * phi_shape(a);
                }
            }
        }

        // Scatter directly into condensed space via raw_to_cond_!
        std::vector<int> cond_dofs(static_cast<size_t>(nd_phi), -1);
        std::vector<double> cond_signs(static_cast<size_t>(nd_phi), 1.0);
        for (int a = 0; a < nd_phi; ++a) {
            const int r = (phi_edofs[a] >= 0) ? phi_edofs[a] : (-1 - phi_edofs[a]);
            cond_dofs[static_cast<size_t>(a)] = raw_to_cond_[static_cast<size_t>(r)];
            cond_signs[static_cast<size_t>(a)] = (phi_edofs[a] >= 0) ? 1.0 : -1.0;
        }
        for (int a = 0; a < nd_phi; ++a) {
            const int ca = cond_dofs[static_cast<size_t>(a)];
            const double sa = cond_signs[static_cast<size_t>(a)];
            if (ca < 0) continue;
            q_free_cond_(ca) += sa * qe_free[static_cast<size_t>(a)];
            for (int i = 0; i < n_el_u; ++i) {
                const double val = ke_uphi(i, a);
                if (val == 0.0) continue;
                const int gu = (u_vdofs[i] >= 0) ? u_vdofs[i] : (-1 - u_vdofs[i]);
                const double su = (u_vdofs[i] >= 0) ? 1.0 : -1.0;
                k_u_phi_->Add(gu, ca, su * sa * val);
            }
            for (int b = 0; b < nd_phi; ++b) {
                const int cb = cond_dofs[static_cast<size_t>(b)];
                if (cb < 0) continue;
                const double val = ke_phiphi(a, b);
                if (val != 0.0) {
                    k_phi_phi_->Add(ca, cb, sa * cond_signs[static_cast<size_t>(b)] * val);
                }
                if (ca != cb) {
                    cond_adj[static_cast<size_t>(ca)].push_back(cb);
                }
            }
        }
    }

    k_u_phi_->Finalize(0);
    k_phi_phi_->Finalize(0);
    k_phi_u_.reset(mfem::Transpose(*k_u_phi_));

    q_gauss_rhs_.SetSize(n_cond_dofs_);
    q_phi_static_.SetSize(n_cond_dofs_);
    for (int c = 0; c < n_cond_dofs_; ++c) {
        q_gauss_rhs_(c) = q_free_cond_(c) + q_elec_cond_(c);
        q_phi_static_(c) = -q_gauss_rhs_(c);
    }

    // 5. Decompose piezo connected components, verify charge neutrality on unpinned components,
    //    and apply 1 gauge pin per unpinned neutral component!
    std::vector<uint8_t> is_floating_master(static_cast<size_t>(n_cond_dofs_), 0u);
    for (int m : floating_master_dofs_) {
        is_floating_master[static_cast<size_t>(m)] = 1u;
    }

    std::vector<int> comp_id(static_cast<size_t>(n_cond_dofs_), -1);
    int n_comps = 0;
    for (int c0 = 0; c0 < n_cond_dofs_; ++c0) {
        if (comp_id[static_cast<size_t>(c0)] >= 0) {
            continue;
        }
        const int cid = n_comps++;
        std::vector<int> members;
        std::queue<int> q;
        comp_id[static_cast<size_t>(c0)] = cid;
        q.push(c0);
        while (!q.empty()) {
            const int u = q.front();
            q.pop();
            members.push_back(u);
            for (int v : cond_adj[static_cast<size_t>(u)]) {
                if (comp_id[static_cast<size_t>(v)] < 0) {
                    comp_id[static_cast<size_t>(v)] = cid;
                    q.push(v);
                }
            }
        }

        bool has_dirichlet = false;
        double q_net = 0.0;
        double q_scale = 0.0;
        int gauge_candidate = -1;
        for (int c : members) {
            if (ess_mask_[static_cast<size_t>(c)] != 0u) {
                has_dirichlet = true;
            }
            q_net += q_gauss_rhs_(c);
            q_scale += std::abs(q_free_cond_(c)) + std::abs(q_elec_cond_(c));
            if (gauge_candidate < 0 && is_floating_master[static_cast<size_t>(c)] == 0u) {
                gauge_candidate = c;
            }
        }
        if (!has_dirichlet) {
            const double tol = std::max(1.0e-12 * q_scale, 1.0e-24);
            if (std::abs(q_net) > tol) {
                error = "piezo_charge_neutrality_violation: unpinned piezoelectric connected component " +
                        std::to_string(cid) + " has non-zero net free+electrode charge Q_net=" +
                        std::to_string(q_net) + " C (tol=" + std::to_string(tol) +
                        " C); ground an electrode or enforce charge neutrality";
                return false;
            }
            if (gauge_candidate < 0) {
                gauge_candidate = members.front();
            }
            ess_mask_[static_cast<size_t>(gauge_candidate)] = 1u;
            ess_bc_owner_[static_cast<size_t>(gauge_candidate)] = -1;
            ess_spatial_weight_[static_cast<size_t>(gauge_candidate)] = 0.0;
            gauge_pinned_dofs_.push_back(gauge_candidate);
        }
    }

    // 6. Build SPD eliminated matrix K_phi_phi_elim_ and pre-factorize ONCE!
    k_phi_phi_elim_ = std::make_unique<mfem::SparseMatrix>(*k_phi_phi_);
    double max_diag = 0.0;
    for (int i = 0; i < n_cond_dofs_; ++i) {
        max_diag = std::max(max_diag, std::abs((*k_phi_phi_elim_)(i, i)));
    }
    const double ess_diag = (max_diag > 0.0) ? max_diag : 1.0;

    mfem::Array<int> ess_dofs_arr;
    for (int i = 0; i < n_cond_dofs_; ++i) {
        if (ess_mask_[static_cast<size_t>(i)] != 0u) {
            ess_dofs_arr.Append(i);
        }
    }
    for (int k = 0; k < ess_dofs_arr.Size(); ++k) {
        k_phi_phi_elim_->EliminateRowCol(ess_dofs_arr[k], mfem::Operator::DIAG_ONE);
    }
    // Scale essential diagonals to ess_diag for uniform conditioning.
    for (int k = 0; k < ess_dofs_arr.Size(); ++k) {
        const int d = ess_dofs_arr[k];
        (*k_phi_phi_elim_)(d, d) = ess_diag;
    }

    if (gauss_solver_policy_ == FULLMAG_FEM_PIEZO_GAUSS_SOLVER_PCG) {
        gauss_direct_kind_ = GaussDirectKind::Pcg;
    } else {
        int mpi_world_size = 1;
#if defined(MFEM_USE_MPI)
        if (std::getenv("FULLMAG_MPI_BATCH") != nullptr && std::getenv("FULLMAG_MPI_BATCH")[0] == '1') {
            ensure_mpi_initialized();
            MPI_Comm_size(MPI_COMM_WORLD, &mpi_world_size);
        }
#endif
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
        if (mpi_world_size == 1) {
            MklCsrMatrixData csr;
            if (!upper_triangle_csr_with_diagonal(*k_phi_phi_, &ess_mask_, ess_diag, csr, error)) {
                return false;
            }
            mkl_gauss_solver_ = std::make_unique<CpuMklPardisoSolver>();
            if (!mkl_gauss_solver_->factorize_csr(
                    csr.n, 2, parse_fem_mkl_ooc_mode_env(), csr.ia, csr.ja, csr.values, error)) {
                return false;
            }
            gauss_direct_kind_ = GaussDirectKind::MklPardiso;
        }
#endif
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
        if (gauss_direct_kind_ == GaussDirectKind::None) {
            ensure_mpi_initialized();
            MumpsElasticConfig mcfg{};
            mcfg.symmetry = MumpsSymmetryKind::Spd;
            mcfg.use_blr = false;
            mcfg.rel_tol = gauss_rel_tol_;
            mumps_gauss_solver_ = std::make_unique<MpiMumpsElasticSolver>();
            if (!mumps_gauss_solver_->factorize_sparse_matrix(
                    MPI_COMM_WORLD, *k_phi_phi_elim_, mcfg, error)) {
                return false;
            }
            gauss_direct_kind_ = GaussDirectKind::Mumps;
        }
#endif
        if (gauss_direct_kind_ == GaussDirectKind::None) {
            if (n_cond_dofs_ <= 4096) {
                std::vector<double> dense(
                    static_cast<size_t>(n_cond_dofs_) * static_cast<size_t>(n_cond_dofs_), 0.0);
                const int *I = k_phi_phi_elim_->GetI();
                const int *J = k_phi_phi_elim_->GetJ();
                const double *A = k_phi_phi_elim_->GetData();
                for (int r = 0; r < n_cond_dofs_; ++r) {
                    for (int k = I[r]; k < I[r + 1]; ++k) {
                        dense[static_cast<size_t>(r) * n_cond_dofs_ + J[k]] = A[k];
                    }
                }
                if (!dense_cholesky_factor(n_cond_dofs_, dense, dense_chol_lower_, error)) {
                    return false;
                }
                gauss_direct_kind_ = GaussDirectKind::DenseCholesky;
            } else {
                gauss_direct_kind_ = GaussDirectKind::Pcg;
            }
        }
    }

    active_ = true;
    return true;
}

bool FemPiezoOperators::evaluate_dirichlet_potential(
    double t_s,
    mfem::Vector &out_phi_dir,
    std::string &error) const
{
    error.clear();
    out_phi_dir.SetSize(n_cond_dofs_);
    out_phi_dir = 0.0;
    if (!active_) {
        return true;
    }
    std::vector<double> bc_voltages(electric_bcs_.size(), 0.0);
    for (size_t bi = 0; bi < electric_bcs_.size(); ++bi) {
        if (!electric_bcs_[bi].evaluate_voltage_at_time(t_s, bc_voltages[bi], error)) {
            return false;
        }
    }
    for (int c = 0; c < n_cond_dofs_; ++c) {
        if (ess_mask_[static_cast<size_t>(c)] == 0u) {
            continue;
        }
        const int owner = ess_bc_owner_[static_cast<size_t>(c)];
        if (owner >= 0 && static_cast<size_t>(owner) < bc_voltages.size()) {
            out_phi_dir(c) = ess_spatial_weight_[static_cast<size_t>(c)] *
                             bc_voltages[static_cast<size_t>(owner)];
        } else {
            out_phi_dir(c) = 0.0;
        }
    }
    return true;
}

bool FemPiezoOperators::solve_k_phi_phi_elim(
    const mfem::Vector &rhs,
    mfem::Vector &sol,
    std::string &error) const
{
    error.clear();
    sol.SetSize(n_cond_dofs_);
    sol = 0.0;
    if (rhs.Norml2() == 0.0) {
        return true;
    }

    if (gauss_direct_kind_ == GaussDirectKind::MklPardiso) {
        if (!mkl_gauss_solver_) {
            error = "FemPiezoOperators: MKL Gauss solver not initialized";
            return false;
        }
        return mkl_gauss_solver_->solve_csr(rhs.GetData(), sol.GetData(), error);
    }
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
    if (gauss_direct_kind_ == GaussDirectKind::Mumps) {
        if (!mumps_gauss_solver_) {
            error = "FemPiezoOperators: MUMPS Gauss solver not initialized";
            return false;
        }
        MumpsSolveDiagnostics diag{};
        return mumps_gauss_solver_->solve_replicated_vector(
            *k_phi_phi_elim_, rhs, sol, diag, error);
    }
#endif
    if (gauss_direct_kind_ == GaussDirectKind::DenseCholesky) {
        dense_cholesky_solve(n_cond_dofs_, dense_chol_lower_, rhs.GetData(), sol.GetData());
        return true;
    }
    if (gauss_direct_kind_ == GaussDirectKind::Pcg) {
        mfem::GSSmoother prec(*k_phi_phi_elim_);
        mfem::CGSolver cg;
        cg.SetOperator(*k_phi_phi_elim_);
        cg.SetPreconditioner(prec);
        cg.SetRelTol(gauss_rel_tol_);
        cg.SetAbsTol(gauss_abs_tol_);
        cg.SetMaxIter(std::max(2000, 4 * n_cond_dofs_));
        cg.SetPrintLevel(0);
        cg.Mult(rhs, sol);
        if (!cg.GetConverged()) {
            error = "FemPiezoOperators: PCG Gauss solve failed to converge (rel_tol=" +
                    std::to_string(gauss_rel_tol_) + ", final_norm=" +
                    std::to_string(cg.GetFinalNorm()) + ")";
            return false;
        }
        return true;
    }
    error = "FemPiezoOperators: no Gauss linear solver available";
    return false;
}

bool FemPiezoOperators::solve_gauss_given_u(
    const mfem::Vector &u_mech,
    double t_s,
    mfem::Vector &out_phi_cond,
    double &out_gauss_residual_norm,
    std::string &error) const
{
    error.clear();
    out_gauss_residual_norm = 0.0;
    if (!active_) {
        out_phi_cond.SetSize(0);
        return true;
    }
    if (u_mech.Size() != k_u_phi_->Height()) {
        error = "FemPiezoOperators::solve_gauss_given_u: displacement vector size mismatch";
        return false;
    }

    mfem::Vector phi_dir(n_cond_dofs_);
    if (!evaluate_dirichlet_potential(t_s, phi_dir, error)) {
        return false;
    }

    // rhs_free = (K_u_phi^T * u + q_gauss_rhs - K_phi_phi * phi_dir) on free/floating DOFs, 0 on essential.
    mfem::Vector rhs(n_cond_dofs_);
    k_phi_u_->Mult(u_mech, rhs);
    rhs += q_gauss_rhs_;
    mfem::Vector k_phi_dir(n_cond_dofs_);
    k_phi_phi_->Mult(phi_dir, k_phi_dir);
    rhs -= k_phi_dir;

    for (int c = 0; c < n_cond_dofs_; ++c) {
        if (ess_mask_[static_cast<size_t>(c)] != 0u) {
            rhs(c) = 0.0;
        }
    }

    mfem::Vector phi_free(n_cond_dofs_);
    if (!solve_k_phi_phi_elim(rhs, phi_free, error)) {
        return false;
    }

    out_phi_cond.SetSize(n_cond_dofs_);
    for (int c = 0; c < n_cond_dofs_; ++c) {
        out_phi_cond(c) = (ess_mask_[static_cast<size_t>(c)] != 0u) ? phi_dir(c) : phi_free(c);
    }

    // Certify unpreconditioned free+floating Gauss residual norm.
    mfem::Vector kpu_u(n_cond_dofs_);
    mfem::Vector kpp_phi(n_cond_dofs_);
    k_phi_u_->Mult(u_mech, kpu_u);
    k_phi_phi_->Mult(out_phi_cond, kpp_phi);
    double r_sq = 0.0;
    double u_sq = 0.0;
    double p_sq = 0.0;
    double q_sq = 0.0;
    for (int c = 0; c < n_cond_dofs_; ++c) {
        if (ess_mask_[static_cast<size_t>(c)] != 0u) {
            continue;
        }
        const double r = kpu_u(c) + q_gauss_rhs_(c) - kpp_phi(c);
        r_sq += r * r;
        u_sq += kpu_u(c) * kpu_u(c);
        p_sq += kpp_phi(c) * kpp_phi(c);
        q_sq += q_gauss_rhs_(c) * q_gauss_rhs_(c);
    }
    const double denom = std::sqrt(u_sq) + std::sqrt(p_sq) + std::sqrt(q_sq);
    out_gauss_residual_norm = (denom > 1.0e-30) ? (std::sqrt(r_sq) / denom) : std::sqrt(r_sq);
    return true;
}

bool FemPiezoOperators::apply_schur_stiffness(
    const mfem::Vector &x_u,
    mfem::Vector &y_u_accum,
    std::string &error) const
{
    error.clear();
    if (!active_) {
        return true;
    }
    mfem::Vector rhs_phi(n_cond_dofs_);
    k_phi_u_->Mult(x_u, rhs_phi);
    for (int c = 0; c < n_cond_dofs_; ++c) {
        if (ess_mask_[static_cast<size_t>(c)] != 0u) {
            rhs_phi(c) = 0.0;
        }
    }
    mfem::Vector phi_sol(n_cond_dofs_);
    if (!solve_k_phi_phi_elim(rhs_phi, phi_sol, error)) {
        return false;
    }
    for (int c = 0; c < n_cond_dofs_; ++c) {
        if (ess_mask_[static_cast<size_t>(c)] != 0u) {
            phi_sol(c) = 0.0;
        }
    }
    mfem::Vector kup_phi(x_u.Size());
    k_u_phi_->Mult(phi_sol, kup_phi);
    y_u_accum += kup_phi;
    return true;
}

PiezoTelemetrySnapshot FemPiezoOperators::evaluate_telemetry(
    const mfem::Vector &u_mech,
    const mfem::Vector &phi_cond,
    double e_el_j) const
{
    PiezoTelemetrySnapshot snap{};
    snap.piezo_active = active_;
    snap.potential_order = potential_order_;
    snap.potential_dofs = static_cast<uint64_t>(n_cond_dofs_);
    snap.floating_electrode_dofs = static_cast<uint64_t>(n_floating_dofs_);
    if (!active_ || phi_cond.Size() != n_cond_dofs_ || u_mech.Size() != k_u_phi_->Height()) {
        return snap;
    }

    mfem::Vector kpp_phi(n_cond_dofs_);
    mfem::Vector kpu_u(n_cond_dofs_);
    k_phi_phi_->Mult(phi_cond, kpp_phi);
    k_phi_u_->Mult(u_mech, kpu_u);

    const double e_elec = 0.5 * (phi_cond * kpp_phi);
    const double u_kuphi_phi = phi_cond * kpu_u;
    const double h_piezo = e_el_j + u_kuphi_phi - e_elec;

    double r_sq = 0.0;
    double u_sq = 0.0;
    double p_sq = 0.0;
    double q_sq = 0.0;
    double max_abs_phi = 0.0;
    for (int c = 0; c < n_cond_dofs_; ++c) {
        max_abs_phi = std::max(max_abs_phi, std::abs(phi_cond(c)));
        if (ess_mask_[static_cast<size_t>(c)] != 0u) {
            continue;
        }
        const double r = kpu_u(c) + q_gauss_rhs_(c) - kpp_phi(c);
        r_sq += r * r;
        u_sq += kpu_u(c) * kpu_u(c);
        p_sq += kpp_phi(c) * kpp_phi(c);
        q_sq += q_gauss_rhs_(c) * q_gauss_rhs_(c);
    }
    const double denom = std::sqrt(u_sq) + std::sqrt(p_sq) + std::sqrt(q_sq);

    snap.e_elec_j = e_elec;
    snap.h_piezo_j = h_piezo;
    snap.gauss_residual_norm = (denom > 1.0e-30) ? (std::sqrt(r_sq) / denom) : std::sqrt(r_sq);
    snap.max_abs_phi_e_v = max_abs_phi;
    return snap;
}

void FemPiezoOperators::expand_condensed_to_raw(
    const mfem::Vector &phi_cond,
    std::vector<double> &out_phi_raw) const
{
    out_phi_raw.assign(static_cast<size_t>(n_raw_dofs_), 0.0);
    if (!active_ || phi_cond.Size() != n_cond_dofs_) {
        return;
    }
    for (int r = 0; r < n_raw_dofs_; ++r) {
        const int c = raw_to_cond_[static_cast<size_t>(r)];
        if (c >= 0 && c < n_cond_dofs_) {
            out_phi_raw[static_cast<size_t>(r)] = phi_cond(c);
        }
    }
}

bool FemPiezoOperators::evaluate_element_piezo_stress_at_ip(
    int elem_idx,
    const mfem::IntegrationPoint &ip,
    mfem::ElementTransformation &tr,
    const std::vector<double> &phi_raw,
    Vec6 &out_sigma_piezo) const
{
    out_sigma_piezo = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    if (!active_ || static_cast<int>(phi_raw.size()) != n_raw_dofs_) {
        return false;
    }
    const PiezoRegionMaterial *pmat = material_for_element(elem_idx);
    if (pmat == nullptr) {
        return false;
    }
    const mfem::FiniteElement &fe_phi = *phi_fespace_->GetFE(elem_idx);
    mfem::Array<int> phi_edofs;
    phi_fespace_->GetElementDofs(elem_idx, phi_edofs);
    const int nd_phi = fe_phi.GetDof();
    mfem::DenseMatrix dshape_ref(nd_phi, 3);
    mfem::DenseMatrix dshape_phys(nd_phi, 3);
    fe_phi.CalcDShape(ip, dshape_ref);
    mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);

    double grad_phi[3] = {0.0, 0.0, 0.0};
    for (int a = 0; a < nd_phi; ++a) {
        const int r = (phi_edofs[a] >= 0) ? phi_edofs[a] : (-1 - phi_edofs[a]);
        const double s = (phi_edofs[a] >= 0) ? 1.0 : -1.0;
        const double val = s * phi_raw[static_cast<size_t>(r)];
        grad_phi[0] += val * dshape_phys(a, 0);
        grad_phi[1] += val * dshape_phys(a, 1);
        grad_phi[2] += val * dshape_phys(a, 2);
    }
    // Piezoelectric stress contribution: -e^T E = +e^T grad(phi_e)
    for (int m = 0; m < 6; ++m) {
        out_sigma_piezo[static_cast<size_t>(m)] =
            pmat->e_voigt_lab[0][static_cast<size_t>(m)] * grad_phi[0] +
            pmat->e_voigt_lab[1][static_cast<size_t>(m)] * grad_phi[1] +
            pmat->e_voigt_lab[2][static_cast<size_t>(m)] * grad_phi[2];
    }
    return true;
}

bool FemPiezoOperators::reconstruct_piezo_fields(
    const mfem::Vector &u_mech,
    const mfem::Vector &phi_cond,
    std::vector<double> &out_phi_e,
    std::vector<double> &out_e_field_3,
    std::vector<double> &out_d_field_3,
    std::string &error) const
{
    error.clear();
    if (!mesh_space_ || !mesh_space_->submesh || !elastic_ops_ || elastic_ops_->n_vdofs() <= 0) {
        error = "FemPiezoOperators::reconstruct_piezo_fields called before initialize()";
        return false;
    }
    const uint32_t n_mech = mesh_space_->n_mech_vertices;
    out_phi_e.assign(static_cast<size_t>(n_mech), 0.0);
    out_e_field_3.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_d_field_3.assign(3u * static_cast<size_t>(n_mech), 0.0);
    if (!active_ || phi_cond.Size() != n_cond_dofs_) {
        return true;
    }

    std::vector<double> phi_raw;
    expand_condensed_to_raw(phi_cond, phi_raw);

    // MFEM H1 vertex DOFs occupy [0, n_mech_vertices) identically for both P1 and P2.
    for (uint32_t mv = 0; mv < n_mech && static_cast<int>(mv) < n_raw_dofs_; ++mv) {
        out_phi_e[mv] = phi_raw[mv];
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElementSpace &u_fespace = elastic_ops_->u_fespace();
    std::vector<double> piezo_weights(static_cast<size_t>(n_mech), 0.0);

    mfem::Array<int> u_vdofs;
    mfem::Array<int> phi_edofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix u_dshape_ref, u_dshape_phys, b_mat;
    mfem::DenseMatrix phi_dshape_ref, phi_dshape_phys;

    for (int e = 0; e < sub.GetNE(); ++e) {
        const PiezoRegionMaterial *pmat = material_for_element(e);
        if (pmat == nullptr) {
            continue;
        }
        const mfem::FiniteElement &fe_u = *u_fespace.GetFE(e);
        const mfem::FiniteElement &fe_phi = *phi_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe_phi.GetGeomType();
        const mfem::FiniteElement *fe_lin = linear_fec_->FiniteElementForGeometry(geom);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_u_vdofs(u_fespace, e, u_vdofs);
        phi_fespace_->GetElementDofs(e, phi_edofs);
        sub.GetElementVertices(e, elem_verts);

        const int nd_u = fe_u.GetDof();
        const int n_el_u = 3 * nd_u;
        const int nd_phi = fe_phi.GetDof();
        const int nv = elem_verts.Size();
        m_shape.SetSize(nv);
        u_dshape_ref.SetSize(nd_u, 3);
        u_dshape_phys.SetSize(nd_u, 3);
        phi_dshape_ref.SetSize(nd_phi, 3);
        phi_dshape_phys.SetSize(nd_phi, 3);

        std::vector<double> u_loc(static_cast<size_t>(n_el_u), 0.0);
        for (int i = 0; i < n_el_u; ++i) {
            const int gu = (u_vdofs[i] >= 0) ? u_vdofs[i] : (-1 - u_vdofs[i]);
            const double su = (u_vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = su * u_mech(gu);
        }
        std::vector<double> phi_loc(static_cast<size_t>(nd_phi), 0.0);
        for (int a = 0; a < nd_phi; ++a) {
            const int r = (phi_edofs[a] >= 0) ? phi_edofs[a] : (-1 - phi_edofs[a]);
            const double s = (phi_edofs[a] >= 0) ? 1.0 : -1.0;
            phi_loc[static_cast<size_t>(a)] = s * phi_raw[static_cast<size_t>(r)];
        }

        const std::vector<double> b_div_bar = elastic_ops_->bbar_mean_gradient(e);
        const int q_order = std::max(2 * std::max(fe_u.GetOrder(), fe_phi.GetOrder()), 2);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            const double w = ip.weight * tr.Weight();
            if (!(w > 0.0)) {
                continue;
            }
            const mfem::DenseMatrix &inv_j = tr.InverseJacobian();
            fe_lin->CalcShape(ip, m_shape);
            fe_u.CalcDShape(ip, u_dshape_ref);
            mfem::Mult(u_dshape_ref, inv_j, u_dshape_phys);
            build_standard_voigt_b_matrix(u_dshape_phys, b_mat);
            apply_bbar_correction_to_b(u_dshape_phys, b_div_bar, b_mat);

            fe_phi.CalcDShape(ip, phi_dshape_ref);
            mfem::Mult(phi_dshape_ref, inv_j, phi_dshape_phys);

            double eps_v[6] = {};
            for (int r = 0; r < 6; ++r) {
                double s = 0.0;
                for (int i = 0; i < n_el_u; ++i) {
                    s += b_mat(r, i) * u_loc[static_cast<size_t>(i)];
                }
                eps_v[r] = s;
            }
            double e_vec[3] = {0.0, 0.0, 0.0};
            for (int a = 0; a < nd_phi; ++a) {
                e_vec[0] -= phi_loc[static_cast<size_t>(a)] * phi_dshape_phys(a, 0);
                e_vec[1] -= phi_loc[static_cast<size_t>(a)] * phi_dshape_phys(a, 1);
                e_vec[2] -= phi_loc[static_cast<size_t>(a)] * phi_dshape_phys(a, 2);
            }
            double d_vec[3] = {0.0, 0.0, 0.0};
            for (int k = 0; k < 3; ++k) {
                double val =
                    pmat->eps_s_lab[k][0] * e_vec[0] +
                    pmat->eps_s_lab[k][1] * e_vec[1] +
                    pmat->eps_s_lab[k][2] * e_vec[2];
                for (int m = 0; m < 6; ++m) {
                    val += pmat->e_voigt_lab[static_cast<size_t>(k)][static_cast<size_t>(m)] * eps_v[m];
                }
                d_vec[k] = val;
            }

            for (int a = 0; a < nv; ++a) {
                const uint32_t mv = static_cast<uint32_t>(elem_verts[a]);
                const double wa = w * m_shape(a);
                piezo_weights[mv] += wa;
                for (int c = 0; c < 3; ++c) {
                    out_e_field_3[3u * mv + static_cast<size_t>(c)] += wa * e_vec[c];
                    out_d_field_3[3u * mv + static_cast<size_t>(c)] += wa * d_vec[c];
                }
            }
        }
    }

    for (uint32_t mv = 0; mv < n_mech; ++mv) {
        if (piezo_weights[mv] > 0.0) {
            const double inv = 1.0 / piezo_weights[mv];
            for (int c = 0; c < 3; ++c) {
                out_e_field_3[3u * mv + static_cast<size_t>(c)] *= inv;
                out_d_field_3[3u * mv + static_cast<size_t>(c)] *= inv;
            }
        }
    }
    return true;
}

double FemPiezoOperators::compute_congruent_phi_scale(const mfem::SparseMatrix &k_uu) const noexcept {
    if (!active_ || !k_phi_phi_ || n_cond_dofs_ <= 0) {
        return 1.0;
    }
    double max_kuu = 0.0;
    for (int i = 0; i < k_uu.Height(); ++i) {
        max_kuu = std::max(max_kuu, std::abs(k_uu(i, i)));
    }
    double max_kpp = 0.0;
    for (int i = 0; i < k_phi_phi_->Height(); ++i) {
        max_kpp = std::max(max_kpp, std::abs((*k_phi_phi_)(i, i)));
    }
    if (max_kuu > 0.0 && max_kpp > 0.0) {
        return std::sqrt(max_kuu / max_kpp);
    }
    return 1.0;
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
