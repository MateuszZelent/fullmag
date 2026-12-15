#pragma once

/*
 * FEM elastic material, Bond congruence rotation, traceless v2 magnetoelastic
 * constitutive laws (cubic, isotropic, hexagonal), and Melcher O(omega^2)
 * rotational coupling.
 *
 * Voigt ordering across all Fullmag layers: [0]=xx, [1]=yy, [2]=zz, [3]=yz, [4]=xz, [5]=xy
 * with engineering shear gamma_ij = 2 * eps_ij for i != j in internal strain vectors.
 */

#include "fullmag_fem.h"

#include <array>
#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace fullmag::fem {

using Mat3 = std::array<std::array<double, 3>, 3>;
using Vec3 = std::array<double, 3>;
using Vec6 = std::array<double, 6>;
using Mat6 = std::array<std::array<double, 6>, 6>;

enum class MagnetostrictionKind : uint32_t {
    None = 0u,
    Cubic = 1u,
    Isotropic = 2u,
    Hexagonal = 3u,
};

struct ElasticRegionMaterial {
    uint32_t element_marker = 1u;
    bool is_ferromagnet = false;
    bool include_lattice_rotation = false;
    double density_kg_m3 = 0.0;
    double eta_m_per_s = 0.0;
    double rayleigh_beta_s = 0.0;

    // Lab-frame symmetric 6x6 elasticity C_V^lab [Pa] and Kelvin-Voigt viscosity eta_V^lab [Pa s].
    Mat6 c_lab{};
    Mat6 eta_lab{};
    bool has_kelvin_voigt = false;

    // Crystal-to-lab rotation R in SO(3) (columns = crystal axes in lab frame) and Bond M_sigma(R).
    Mat3 crystal_rotation{};
    Mat6 bond_m_sigma{};

    // Effective isotropic elastic properties (for B-bar, LK impedance, CFL, Poisson guards).
    double lambda_eff_pa = 0.0;
    double mu_eff_pa = 0.0;
    double nu_eff = 0.3;
    double c_l_m_s = 0.0;
    double c_t_m_s = 0.0;

    // Traceless v2 magnetoelastic coupling constants [J/m^3 = Pa].
    MagnetostrictionKind mel_kind = MagnetostrictionKind::None;
    double b1_j_m3 = 0.0;
    double b2_j_m3 = 0.0;
    double b3_j_m3 = 0.0;
    double b4_j_m3 = 0.0;

    // Magnetic & magnetocrystalline anisotropy parameters for Melcher rotational coupling.
    double ms_a_m = 0.0;
    double ku1_j_m3 = 0.0;
    double ku2_j_m3 = 0.0;
    Vec3 easy_axis_lab{0.0, 0.0, 1.0};
    double kc1_j_m3 = 0.0;
    double kc2_j_m3 = 0.0;
    double kc3_j_m3 = 0.0;
    // Magnetic cubic axes in lab coordinates (columns). Imported elastic-only descriptors
    // without an independent magnetic frame use the material crystal frame.
    std::optional<Mat3> magnetic_cubic_axes;
    void set_magnetic_cubic_frame(double kc2, double kc3, const Vec3 &a, const Vec3 &b) noexcept {
        kc2_j_m3 = kc2;
        kc3_j_m3 = kc3;
        Mat3 axes{};
        for (int i = 0; i < 3; ++i) {
            const int j = (i + 1) % 3, k = (i + 2) % 3;
            axes[i] = {a[i], b[i], a[j] * b[k] - a[k] * b[j]};
        }
        magnetic_cubic_axes = axes;
    }
    const Mat3 &cubic_axes_lab() const noexcept {
        return magnetic_cubic_axes ? *magnetic_cubic_axes : crystal_rotation;
    }
    bool has_cubic_anisotropy() const noexcept {
        return kc1_j_m3 != 0.0 || kc2_j_m3 != 0.0 || kc3_j_m3 != 0.0;
    }

    // v2.1 magnetoelastic physics extensions (all default false => bit-exact v2.0 behavior).
    bool include_barnett_gyromagnetic = false;
    double gamma0_m_a_s = 0.0; // Gilbert gyromagnetic ratio gamma_0 = mu_0 * |gamma_e| [m/(A s)]
    double alpha_llg = 0.0;    // Region Gilbert damping alpha (overridden per-node when spatially varying)

    bool include_shape_rotation = false;
    Vec3 shape_normal_lab{0.0, 0.0, 1.0}; // Unit reference outward normal n_0 in lab coordinates

    // v2.1 Taylor-Hood exact volumetric-deviatoric split: C_lab = C_red_lab + lambda_split * m_tr m_tr^T
    // with C_red_lab strictly SPD (computed for every imported elastic region).
    double lambda_split_pa = 0.0;
    Mat6 c_red_lab{};
    bool has_volumetric_split = false;

    // v2.2 finite-strain kinematics & constitutive model (default SmallStrain + SVK => bit-exact v2.1).
    uint32_t kinematics = FULLMAG_FEM_KINEMATICS_SMALL_STRAIN;
    uint32_t constitutive_model = FULLMAG_FEM_CONSTITUTIVE_SVK;
    bool is_green_lagrange() const noexcept {
        return kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE;
    }

    // Optional per-object sponge ABL damping profile(s) (added to eta_m in ABL layer).
    struct SpongeAblProfile {
        double eta_max_per_s = 0.0;
        double thickness_m = 0.0;
        double ramp_width_m = 0.0;
        double exponent = 2.0; // legacy power profile for direct/older internal callers
        uint32_t profile_kind = UINT32_MAX; // UINT32_MAX selects the legacy power profile
        uint32_t face_mask = 0u; // bit 0..5 = x-, x+, y-, y+, z-, z+
        bool use_global_bbox = false;
    };
    bool has_sponge_abl = false;
    double abl_eta_max_per_s = 0.0;
    double abl_thickness_m = 0.0;
    double abl_exponent = 2.0;
    uint32_t abl_face_mask = 0u; // bit 0..5 = x-, x+, y-, y+, z-, z+
    std::vector<SpongeAblProfile> sponge_abls;
};

struct MelcherRotationalPointEval {
    double energy_density_j_m3 = 0.0;
    // Antisymmetric rotational stress sigma_rot_ij = -sigma_rot_ji [Pa].
    Mat3 sigma_rot{};
    // First-order + second-order derivative -d(e_rot)/dm [J/m^3] (divide by mu0*Ms for H_mel_rot [A/m]).
    Vec3 neg_de_rot_dm{0.0, 0.0, 0.0};
    // Second-order rotational stiffness K_rot_theta (3x3 symmetric) in axial vector theta = 0.5 * curl(u):
    // e_rot^(2) = 0.5 * theta^T * K_rot_theta * theta.
    Mat3 k_rot_theta{};
};

struct ShapeRotationPointEval {
    double energy_density_j_m3 = 0.0;
    // Asymmetric 3x3 Nanson shape-rotation stress sigma_shape_ij = -n0_i * p_shape_j [Pa].
    Mat3 sigma_shape{};
    // First-order (s = 0) asymmetric stress sigma_shape^(1)_ij = -n0_i * p_shape^(1)_j [Pa] for RHS.
    Mat3 sigma_shape_first{};
    // Symmetric Voigt part [xx, yy, zz, yz, xz, xy] and antisymmetric 3x3 part of sigma_shape.
    Vec6 sigma_shape_sym_voigt{};
    Mat3 sigma_shape_rot{};
    // Exact derivative -d(e_shape^def)/dm [J/m^3] (divide by mu0*Ms for H_mel^shape [A/m]).
    Vec3 neg_de_shape_dm{0.0, 0.0, 0.0};
    // Symmetric 3x3 tangent stiffness K_ss^shape(m) = mu0*Ms^2 * (m_perp m_perp^T - m_n^2 P_perp) [J/m^3].
    Mat3 k_ss_shape{};
};

struct BarnettEdhPointEval {
    // Reciprocal Einstein-de Haas torque vector tau_EdH = (alpha*mu0*Ms/gamma0) * [m x (dm/dt - Omega x m)] [N/m^2 = Pa]
    Vec3 tau_edh_total{0.0, 0.0, 0.0};
    // Spin-only part tau_EdH^spin = (alpha*mu0*Ms/gamma0) * (m x dm/dt) [Pa]
    Vec3 tau_edh_spin{0.0, 0.0, 0.0};
    // Antisymmetric 3x3 stress sigma_EdH_ij = +0.5 * eps_ijk * tau_EdH_k [Pa]
    Mat3 sigma_edh{};
    // Voigt-like antisymmetric triple [yz, xz, xy] = [sigma_12, sigma_02, sigma_01] [Pa]
    Vec3 sigma_edh_3{0.0, 0.0, 0.0};
};

/// Compute exact isotropic + anisotropic volumetric-deviatoric split
/// C_lab = C_red_lab + lambda_split * m_tr m_tr^T with C_red_lab strictly SPD (v2.1 Pillar 3).
bool compute_volumetric_deviatoric_split(
    const Mat6 &c_lab,
    double mu_eff_pa,
    double &out_lambda_split_pa,
    Mat6 &out_c_red_lab);

/// Evaluate exact Nanson surface-tilt shape-rotation energy, field derivative, asymmetric stress,
/// and 3x3 tangent stiffness K_ss^shape(m) consistently truncated to O(||s||^2) (v2.1 Pillar 2).
/// disp_grad_lab[i][j] = du_i / dx_j.
ShapeRotationPointEval evaluate_shape_rotation_coupling(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    const Mat3 &disp_grad_lab);

/// Inertial lab-frame exact direct Barnett gyromagnetic LLG torque (v2.1 Pillar 1):
///   tau_Barnett(m, Omega, alpha) = (1/(1+alpha^2)) * [alpha * m x (m x Omega) - alpha^2 * (m x Omega)] [1/s].
/// Vanishes identically at alpha == 0 and satisfies m . tau_Barnett == 0.
Vec3 evaluate_barnett_direct_torque(
    const Vec3 &m_lab,
    const Vec3 &omega_lat_rad_s,
    double alpha_llg) noexcept;

/// Evaluate reciprocal Einstein-de Haas antisymmetric dissipative stress (v2.1 Pillar 1):
///   sigma_EdH_ij = +(alpha*mu0*Ms / (2*gamma0)) * eps_ijk * [m x (dm/dt - Omega x m)]_k.
/// Pass alpha_override >= 0 to use a spatially varying nodal alpha; otherwise mat.alpha_llg is used.
BarnettEdhPointEval evaluate_barnett_edh_stress(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    const Vec3 &dm_dt_lab,
    const Vec3 &omega_lat_rad_s,
    double alpha_override = -1.0) noexcept;

/// Build the 6x6 stress Bond rotation matrix M_sigma(R) for R in SO(3)
/// (docs/physics/0700-shared-magnetoelastic-semantics.md §2.2).
Mat6 compute_bond_m_sigma(const Mat3 &r_cryst_to_lab);

/// Rotate a symmetric 6x6 Voigt tensor C_lab = M_sigma * C_cryst * M_sigma^T.
Mat6 rotate_voigt_tensor_to_lab(const Mat6 &t_cryst, const Mat6 &m_sigma);

/// Construct an isotropic 6x6 Voigt stiffness matrix from (E, nu).
Mat6 make_isotropic_voigt(double young_modulus_pa, double poisson_ratio);

/// Construct a cubic 6x6 Voigt stiffness matrix in crystal axes from (C11, C12, C44).
Mat6 make_cubic_voigt(double c11_pa, double c12_pa, double c44_pa);

/// Compute effective Voigt-averaged isotropic (lambda_eff, mu_eff, nu_eff, c_L, c_T) from C_lab and rho.
void compute_effective_isotropic_params(
    const Mat6 &c_lab,
    double density_kg_m3,
    double &lambda_eff_pa,
    double &mu_eff_pa,
    double &nu_eff,
    double &c_l_m_s,
    double &c_t_m_s);

/// Import and validate an ElasticRegionMaterial from the frozen C ABI v1 descriptor.
bool import_elastic_region_material(
    const fullmag_fem_elastic_region_desc_v1 &desc,
    bool is_ferromagnet,
    double default_ms_a_m,
    double default_ku1_j_m3,
    double default_ku2_j_m3,
    const Vec3 &default_easy_axis_lab,
    double default_kc1_j_m3,
    ElasticRegionMaterial &out,
    std::string &error);

/// Laboratory gradient and Hessian of the material anisotropy energy density [J/m^3].
void evaluate_anisotropy_derivatives(const ElasticRegionMaterial &mat, const Vec3 &m_lab,
                                     Vec3 &grad_lab, Mat3 &hess_lab) noexcept;

/// Evaluate traceless v2 symmetric magnetoelastic stress sigma_mel_V^lab [Pa]
/// for a unit (or FE-interpolated) magnetization vector m_lab.
/// Exact derivative: sigma_mel_V = d(e_mel^sym) / d(eps_V).
Vec6 evaluate_symmetric_mel_stress_lab(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab);

/// Evaluate traceless v2 symmetric magnetoelastic energy density e_mel^sym(m, eps_V) [J/m^3]
/// and exact discrete-variational derivative -d(e_mel^sym)/dm [J/m^3].
void evaluate_symmetric_mel_energy_and_neg_dm(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    const Vec6 &eps_voigt_lab,
    double &out_energy_j_m3,
    Vec3 &out_neg_de_dm);

/// Evaluate exact magnetostrictive stress-free eigenstrain eps_mag_V^lab = -C_lab^{-1} sigma_mel_V^lab.
bool compute_stress_free_eigenstrain_lab(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    Vec6 &out_eps_mag_voigt_lab);

/// Invert a symmetric 6x6 matrix (returns false if singular or non-finite).
bool invert_symmetric_6x6(const Mat6 &a, Mat6 &inv_a);

/// Compute lower-triangular PSD Cholesky/eigen square root L such that L * L^T = eta_lab (for FDT KV noise).
bool compute_psd_sqrt_6x6(const Mat6 &eta_lab, Mat6 &out_l);

/// Evaluate full Melcher O(omega^2) rotational energy, antisymmetric stress sigma_rot,
/// exact -d(e_rot)/dm, and 3x3 rotational stiffness K_rot_theta(m) for axial rotation vector
/// theta = 0.5 * curl(u) = (omega_32, omega_13, omega_21), where omega_ij = 0.5*(du_i/dx_j - du_j/dx_i).
MelcherRotationalPointEval evaluate_melcher_rotational_coupling(
    const ElasticRegionMaterial &mat,
    const Vec3 &m_lab,
    const Vec3 &theta_lab);

/// Helper: convert antisymmetric 3x3 rotation tensor omega_ij to axial vector theta_k = -0.5 eps_ijk omega_ij.
inline Vec3 omega_tensor_to_axial_theta(const Mat3 &omega) noexcept {
    // omega_ij = -eps_ijk theta_k => omega_23 = -theta_1, omega_31 = -theta_2, omega_12 = -theta_3
    // So theta_0 = omega_32 = -omega_23, theta_1 = omega_13, theta_2 = omega_21 = -omega_12.
    return {omega[2][1], omega[0][2], omega[1][0]};
}

/// Helper: convert axial vector theta to antisymmetric 3x3 tensor omega_ij = -eps_ijk theta_k.
inline Mat3 axial_theta_to_omega_tensor(const Vec3 &theta) noexcept {
    return {{
        {0.0, -theta[2], theta[1]},
        {theta[2], 0.0, -theta[0]},
        {-theta[1], theta[0], 0.0},
    }};
}

} // namespace fullmag::fem
