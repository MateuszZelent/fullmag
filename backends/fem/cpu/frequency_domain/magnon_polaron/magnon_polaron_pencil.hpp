#pragma once

/*
 * Congruently-Scaled FEM (k, omega) Magnon-Polaron Linearized Pencil.
 *
 * Implements:
 *   - 02-pelna-dokumentacja-fizyczna-i-wyprowadzenia-rownan.md §6.1-6.4
 *   - 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §3.4 & §5.2.3
 *   - docs/physics/0725-coupled-magnon-polaron-frequency-domain.md
 *
 * Key architectural contracts:
 *   1. Disjoint K_qq^{mel,0}(m0, u0) assembly with explicit anti-double-counting
 *      control for H_parallel_mel = m0 . H_mel0.
 *   2. Exact cross-coupling A_qu(k) with complex conjugation strictly on the row
 *      test function N_i*(x) (never on grad(phi_j)) and A_uq = A_qu^H.
 *   3. Unscaled magnetostatic potential delta_phi with row scaling -mu0 restoring
 *      exact Hermiticity [A_qphi; A_qphi^H, -mu0 P] (A_qphi = -mu0 A_phiq^H).
 *   4. Both 3D (open / Dirichlet / 3D periodic floquet_airbox) and 2.5D
 *      cross-section waveguide along canonical z:
 *        K_uu(k_z) = K_uu^(0) + i*k_z*(K_uu^(1) - (K_uu^(1))^T) + k_z^2 * K_uu^(2),
 *        A_qu(k_z) = A_qu^(0) - i*k_z * A_qu^(1).
 *   5. Mandatory diagonal congruence scaling (S_L^T, S, E_scale) eliminating
 *      kappa ~ 1e21 in FP64, with corrected row-4 signs:
 *        L_44 = +M_uu, B_34 = -M_uu, B_43 = +M_uu,
 *      and exact algebraic Schur elimination of delta_v reducing the shift-invert
 *      system dimension to N_aug = N_q + N_phi + N_u.
 *   6. Post-unscaling evaluation (Psi = S * Psi_tilde) of:
 *      - Physical phonon participation ratio chi_ph in [0, 1]
 *      - Original-descriptor block residuals max(eps_q, eps_phi, eps_u)
 *      - Dimensionally homogeneous branch-tracking energy metric M_track(omega_ref) [J]
 *      - Driven-response absorbed power P_abs(omega) >= 0.
 */

#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mechanical_mesh.hpp"
#include "fullmag_fem.h"
#include "fullmag_coupled_susceptibility.hpp"

#include <array>
#include <complex>
#include <cstdint>
#include <string>
#include <unordered_map>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem::magnon_polaron {

using Complex = std::complex<double>;

constexpr double kMu0 = 4.0 * 3.14159265358979323846 * 1.0e-7;
constexpr double kTwoPi = 2.0 * 3.14159265358979323846;

/// Sorted 0-based sparse complex CSR matrix.
struct ComplexCsrMatrix {
    int n_rows = 0;
    int n_cols = 0;
    std::vector<int> row_offsets;
    std::vector<int> col_indices;
    std::vector<Complex> values;

    int nnz() const noexcept { return static_cast<int>(values.size()); }
    bool empty() const noexcept { return n_rows == 0 || n_cols == 0; }

    void spmv(const std::vector<Complex> &x, std::vector<Complex> &y) const;
    void spmv_add(const std::vector<Complex> &x, std::vector<Complex> &y, Complex alpha = {1.0, 0.0}) const;
    Complex quadratic_form(const std::vector<Complex> &x, const std::vector<Complex> &y) const;
    double frobenius_norm() const noexcept;
    double hermitian_rel_error() const;
    double antihermitian_rel_error() const;
    ComplexCsrMatrix adjoint() const;
    ComplexCsrMatrix extract_lower_triangle(bool ensure_explicit_diagonal = true) const;
    std::vector<Complex> to_dense_row_major() const;

    /// Convert M in C^{n x n} to exact 2x2 real-split triplets R(M) in R^{2n x 2n}:
    ///   R(M) = [ Re(M)  -Im(M) ]
    ///          [ Im(M)   Re(M) ]
    /// If M is Hermitian, R(M) is strictly real symmetric.
    void append_real_split_triplets(
        int row_block_offset,
        int col_block_offset,
        int full_complex_dim,
        Complex scale,
        std::vector<int> &rows_0based,
        std::vector<int> &cols_0based,
        std::vector<double> &vals) const;
};

/// Helper for assembling ComplexCsrMatrix from unsorted/duplicate triplets.
class ComplexCsrBuilder {
public:
    ComplexCsrBuilder(int n_rows, int n_cols) : n_rows_(n_rows), n_cols_(n_cols) {}

    void reserve(size_t n) { entries_.reserve(n); }
    void add(int row, int col, Complex val) {
        if (row < 0 || row >= n_rows_ || col < 0 || col >= n_cols_) {
            return;
        }
        if (val.real() == 0.0 && val.imag() == 0.0) {
            return;
        }
        entries_.push_back({row, col, val});
    }

    ComplexCsrMatrix finalize(bool keep_explicit_diagonal = false, double drop_tol = 0.0);

private:
    struct Entry {
        int row;
        int col;
        Complex val;
    };
    int n_rows_ = 0;
    int n_cols_ = 0;
    std::vector<Entry> entries_;
};

/// Orthonormal right-handed tangent frame (e1, e2, m0) with e1 x e2 = +m0.
struct NodalTangentFrame {
    Vec3 m0{0.0, 0.0, 1.0};
    Vec3 e1{1.0, 0.0, 0.0};
    Vec3 e2{0.0, 1.0, 0.0};
};

/// Build right-handed orthonormal tangent frames at all FM nodes from SoA m0.
bool build_tangent_frames(
    const double *m0_soa,
    uint32_t n_nodes,
    std::vector<NodalTangentFrame> &out_frames,
    std::string &error);

/// Exact derivative d(Sigma_mag_{beta,gamma}) / d(m_r) at (m0, theta0) [Pa],
/// combining symmetric magnetoelastic stress sigma_mel(m) and Melcher rotational
/// antisymmetric stress sigma_rot(m, theta0).
/// Output layout: out[r][beta][gamma] for r, beta, gamma in {0, 1, 2}.
std::array<Mat3, 3> evaluate_d_sigma_mag_dm(
    const ElasticRegionMaterial &mat,
    const Vec3 &m0,
    const Vec3 &theta0);

/// Exact 3x3 symmetric Hessian d^2(e_mel^sym + e_mel^rot) / dm^2 at (m0, eps0_voigt, theta0) [J/m^3].
Mat3 evaluate_d2_e_mel_dm2(
    const ElasticRegionMaterial &mat,
    const Vec3 &m0,
    const Vec6 &eps0_voigt_lab,
    const Vec3 &theta0);

/// Exact 3x3 symmetric Hessian d^2(e_ani) / dm^2 and -d(e_ani)/dm at m0 [J/m^3]
/// for uniaxial (Ku1, Ku2) and cubic (Kc1, Kc2, Kc3) magnetocrystalline anisotropy.
void evaluate_magnetic_anisotropy_field_and_hessian(
    const ElasticRegionMaterial &mat,
    const Vec3 &m0,
    Vec3 &out_neg_de_ani_dm,
    Mat3 &out_hess_ani);

/// Physical reference scales for mandatory diagonal congruence scaling:
///   S   = diag(I_q, phi_ref * I_phi, u_ref * I_u, omega_ref * u_ref * I_v)
///   S_L = diag(I_q, -mu0 * phi_ref * I_phi, u_ref * I_u, omega_ref * u_ref * I_v)
///   L_tilde = E_scale^{-1} * S_L^T * L * S
///   B_tilde = omega_ref * E_scale^{-1} * S_L^T * B * S
struct CongruenceScales {
    double omega_ref_rad_s = 0.0;
    double u_ref_m = 1.0;
    double v_ref_m_s = 1.0;
    double phi_ref_a = 1.0;
    double p_ref_pa = 1.0;
    double phi_e_ref_v = 1.0;
    double e_scale_j = 1.0;
    double raw_si_scale_ratio = 1.0;
    double scaled_scale_ratio = 1.0;
};

/// Complete unscaled + congruently-scaled coupled magnon-polaron pencil in block order:
///   4-block state: z = [q (N_q), phi (N_phi = N_phi_demag + N_phi_e), p (N_p), u (N_u), v (N_u)]
///   3-block Schur-reduced state: x = [q (N_q), phi (N_phi), p (N_p), u (N_u)],
///     N_alg = N_phi + N_p, N_aug = N_q + N_phi + N_p + N_u.
struct CoupledMagnonPolaronPencil {
    fullmag::spectral::CartesianMagneticProbes uniform_rf;
    int n_q = 0;         // 2 * n_fm_reduced
    int n_phi = 0;       // n_phi_demag + n_phi_e (total algebraic potential DOFs)
    int n_phi_demag = 0; // magnetostatic potential DOFs (0 when demag disabled)
    int n_phi_e = 0;     // free + condensed floating piezoelectric potential DOFs (0 when piezo disabled)
    int n_p = 0;         // free P1 pressure DOFs (0 when Taylor-Hood disabled)
    int n_u = 0;         // free mechanical DOFs (essential Dirichlet BCs eliminated)
    int u_fe_order = 1;  // 1 (P1) or 2 (P2 Taylor-Hood)
    bool use_taylor_hood = false;
    int n_alg() const noexcept { return n_phi + n_p; }
    int n_aug() const noexcept { return n_q + n_phi + n_p + n_u; }
    int n_full() const noexcept { return n_q + n_phi + n_p + 2 * n_u; }

    bool lossless = true; // true iff alpha == 0 and D_uu == 0
    bool has_piezo = false;
    bool magnetic_a_qq_included_h_mel0 = false;
    // Lumped FE first-variation diagnostics for the supplied static (m0, u0).
    // The torque is derived from the same supported magnetic energy terms used
    // to assemble A_qq, including the magnetoelastic gradient at u0.
    double equilibrium_max_torque_a_m = 0.0;
    double equilibrium_rms_torque_a_m = 0.0;
    double equilibrium_max_relative_torque = 0.0;
    double equilibrium_rms_relative_torque = 0.0;
    bool equilibrium_torque_valid = false;
    std::array<double, 3> k_rad_per_m{{0.0, 0.0, 0.0}};
    double gamma0_m_a_s = 2.211e5;

    // Unscaled physical blocks (energy normalization: q rows in [J], u rows in [N], phi row unscaled [A*m]).
    ComplexCsrMatrix A_qq;          // [J] Hermitian (exchange + Zeeman + H_parallel + ani + K_qq^{mel,0})
    ComplexCsrMatrix G_qq;          // [J*s] anti-Hermitian gyrotropic block (G_qq^H = -G_qq)
    ComplexCsrMatrix D_qq;          // [J*s] Hermitian PSD Gilbert damping block
    ComplexCsrMatrix D_qu_barnett;  // [N*s] Barnett rotational Gilbert cross-damping block
    ComplexCsrMatrix D_uq_barnett;  // [N*s] = D_qu_barnett^H
    ComplexCsrMatrix M_G_qq;        // [J*s] Hermitian positive definite (mu0*Ms/gamma0) * M_T for M_track
    ComplexCsrMatrix A_qphi;        // [J/A] = -mu0 * A_phiq^H (n_q x n_phi_demag)
    ComplexCsrMatrix A_phiq;        // [A*m] (unscaled Poisson source block, n_phi_demag x n_q)
    ComplexCsrMatrix P_phi;         // [m] Hermitian SPD Poisson stiffness (n_phi_demag x n_phi_demag)
    ComplexCsrMatrix A_uphi;        // [N/V] = +K_{u,phi_e}(k) (n_u x n_phi, nonzero in piezo cols)
    ComplexCsrMatrix A_phiu;        // [C/m] = A_uphi^H (n_phi x n_u, nonzero in piezo rows)
    ComplexCsrMatrix K_phi_e;       // [C/V] Hermitian SPD dielectric stiffness (n_phi_e x n_phi_e)
    ComplexCsrMatrix A_qu;          // [N = J/m] cross-coupling (conjugation strictly on N_i*)
    ComplexCsrMatrix A_uq;          // [N = J/m] = A_qu^H
    ComplexCsrMatrix K_uu;          // [N/m] Hermitian (K_el [or K_red_el] + K_if + K_rot + K_shape)
    ComplexCsrMatrix D_uu;          // [N*s/m] Hermitian PSD mechanical damping (incl. D_if & D_uu^Barnett)
    ComplexCsrMatrix M_uu;          // [kg] Hermitian SPD mechanical mass
    ComplexCsrMatrix B_pu;          // [m^2] Taylor-Hood divergence: -int q_a* (D_k . N_J) dV
    ComplexCsrMatrix B_up;          // [m^2] = B_pu^H
    ComplexCsrMatrix C_pp;          // [m^3/Pa] Taylor-Hood pressure mass: +int (1/lambda_split) q_a* q_b dV

    // Congruent scaling factors (always computed before solve/factorization).
    CongruenceScales scales{};

    // Congruently scaled dimensionless blocks:
    //   L_tilde = E_scale^{-1} * S_L^T * L * S  (strictly Hermitian!)
    //   B_tilde = omega_ref * E_scale^{-1} * S_L^T * B * S
    ComplexCsrMatrix A_qq_s;
    ComplexCsrMatrix B_qq_s;         // omega_ref * E_scale^{-1} * (-G_qq - D_qq)
    ComplexCsrMatrix D_qu_barnett_s; // omega_ref * E_scale^{-1} * u_ref * D_qu_barnett
    ComplexCsrMatrix D_uq_barnett_s; // omega_ref * E_scale^{-1} * u_ref * D_uq_barnett == D_qu_barnett_s^H
    ComplexCsrMatrix A_qphi_s;       // E_scale^{-1} * phi_ref * A_qphi (padded to n_q x n_phi)
    ComplexCsrMatrix A_phiq_s;       // E_scale^{-1} * (-mu0 * phi_ref) * A_phiq == A_qphi_s^H (padded to n_phi x n_q)
    ComplexCsrMatrix P_phi_s;        // diag(-mu0*phi_ref^2/E_scale * P_phi, -phi_e_ref^2/E_scale * K_phi_e) < 0
    ComplexCsrMatrix A_uphi_s;       // E_scale^{-1} * u_ref * phi_e_ref * A_uphi (n_u x n_phi)
    ComplexCsrMatrix A_phiu_s;       // E_scale^{-1} * u_ref * phi_e_ref * A_phiu == A_uphi_s^H (n_phi x n_u)
    ComplexCsrMatrix B_pu_s;         // E_scale^{-1} * p_ref * u_ref * B_pu
    ComplexCsrMatrix B_up_s;         // E_scale^{-1} * p_ref * u_ref * B_up == B_pu_s^H
    ComplexCsrMatrix C_pp_s;         // E_scale^{-1} * (-p_ref^2) * C_pp (strictly negative definite!)
    ComplexCsrMatrix A_qu_s;
    ComplexCsrMatrix A_uq_s;
    ComplexCsrMatrix K_uu_s;
    ComplexCsrMatrix D_uu_s;         // omega_ref * E_scale^{-1} * u_ref^2 * D_uu
    ComplexCsrMatrix M_uu_s;         // omega_ref^2 * E_scale^{-1} * u_ref^2 * M_uu

    // Mapping between reduced/free DOFs and full nodal DOFs for mode export & drive assembly.
    std::vector<int> full_fm_node_to_reduced;  // [n_parent_nodes] -> reduced FM node or -1
    std::vector<int> full_u_dof_to_free;       // [n_mech_vdofs] -> free u index or -1
    std::vector<int> full_p_dof_to_free;       // [n_p_scalar] -> free p index or -1
    std::vector<int> u_vertex_to_scalar_dof;   // [n_mech_vertices] -> scalar DOF index in u space (P1/P2 projection)
    std::vector<int> mech_vertex_to_piezo_free; // [n_mech_vertices] -> free/floating piezo index in [0, n_phi_e) or -1
    std::vector<Complex> mech_vertex_phi_e_dirichlet; // [n_mech_vertices] harmonic Dirichlet/IDT voltage phasor [V]
    std::vector<Complex> piezo_dirichlet_lift_f_u;    // [n_u] = -K_{u,phi_e,fD}(k) * phi_D [N]
    std::vector<Complex> piezo_dirichlet_lift_f_phi_e; // [n_phi_e] = +K_{phi_e,phi_e,fD}(k) * phi_D [C]
    bool piezo_gauge_pin_applied = false;
    std::vector<std::vector<double>> free_rigid_rotations; // analytic Gamma rotations of an unconstrained elastic body
    Complex displacement_envelope_at(const std::vector<Complex> &reduced, size_t full_dof) const {
        const int index = full_u_dof_to_free[full_dof];
        return index >= 0 ? reduced[static_cast<size_t>(index)] : Complex{};
    }
    std::vector<NodalTangentFrame> tangent_frames; // [n_parent_nodes]
    double fm_volume_m3 = 0.0;
    double ms_ref_a_m = 140.0e3;
    double rho_ref_kg_m3 = 5170.0;
    int assembled_airbox_outer_facets = 0;
    bool phi_gauge_pin_applied = false;

    /// Compute mandatory congruence scaling factors and build all scaled blocks.
    void build_congruent_scaling(double omega_ref_rad_s);

    /// Assemble the congruently scaled 3-block Schur-reduced shifted impedance matrix
    /// Z_tilde(sigma_tilde) of dimension N_aug = N_q + N_phi + N_u:
    ///   [ A_qq_s - sigma_tilde * B_qq_s,   A_qphi_s,   A_qu_s                                        ]
    ///   [ A_phiq_s,                        P_phi_s,    0                                             ]
    ///   [ A_uq_s,                          0,          K_uu_s + sigma_tilde*D_uu_s + sigma_tilde^2*M_uu_s ]
    /// where sigma_tilde = i * (omega / omega_ref).
    /// When lossless == true and sigma_tilde is purely imaginary, Z_tilde is strictly Hermitian!
    ComplexCsrMatrix build_scaled_impedance_3block(Complex sigma_tilde) const;

    /// Assemble the congruently scaled 4-block pencil matrices L_tilde and i*B_tilde
    /// (dimension N_full = N_q + N_phi + 2*N_u) with exact row-4 signs:
    ///   L_44 = +M_uu_s, B_34 = -M_uu_s, B_43 = +M_uu_s.
    /// In the lossless limit both L_tilde and i*B_tilde are strictly Hermitian!
    void build_scaled_4block_L_and_iB(
        ComplexCsrMatrix &out_L_tilde,
        ComplexCsrMatrix &out_iB_tilde) const;

    /// Assemble the static mechanical+magnetic Hessian block (N_q + N_phi + N_u) at omega = 0
    /// (for exact static Hessian kernel verification in lossless HBAR Sylvester inertia).
    ComplexCsrMatrix build_scaled_static_hessian_3block() const;
};

/// Evaluated unscaled physical eigenmode observables and block residuals.
struct UnscaledModeCertification {
    Complex omega_rad_s{0.0, 0.0};
    double frequency_hz = 0.0;
    double gamma_rad_s = 0.0;
    double chi_ph = 0.0;
    double e_mag_j = 0.0;
    double e_pot_mech_j = 0.0;
    double e_kin_mech_j = 0.0;
    double eps_q = 0.0;
    double eps_phi = 0.0;
    double eps_p = 0.0;
    double eps_u = 0.0;
    double max_block_residual = 0.0;

    // Unscaled physical eigenvectors (SI units): q [1], phi [A], p [Pa], u [m], v [m/s]
    std::vector<Complex> q;
    std::vector<Complex> phi;
    std::vector<Complex> p;
    std::vector<Complex> u;
    std::vector<Complex> v;
};

/// Unscale a dimensionless 4-block eigenvector z_tilde = [q_t, phi_t, p_t, u_t, v_t]
/// (or 3-block [q_t, phi_t, p_t, u_t] with v = i*omega*u) strictly via Psi = S * Psi_tilde,
/// then compute physical chi_ph in [0, 1] and original-descriptor block residuals
/// eps_q, eps_phi, eps_p, eps_u (04 §3.4.5).
UnscaledModeCertification unscale_and_certify_mode(
    const CoupledMagnonPolaronPencil &pencil,
    Complex omega_rad_s,
    const std::vector<Complex> &q_tilde,
    const std::vector<Complex> &phi_tilde,
    const std::vector<Complex> &u_tilde,
    const std::vector<Complex> *v_tilde_opt = nullptr,
    const std::vector<Complex> *p_tilde_opt = nullptr);

/// Unscale a dimensionless 3-block driven response [q_t, phi_t, p_t, u_t] at angular frequency omega
/// and evaluate unscaled block residuals and absorbed power P_abs(omega).
struct UnscaledDrivenResponsePoint {
    double frequency_hz = 0.0;
    double omega_rad_s = 0.0;
    double eps_q = 0.0;
    double eps_phi = 0.0;
    double eps_p = 0.0;
    double eps_u = 0.0;
    double max_block_residual = 0.0;
    double absorbed_power_w = 0.0;
    std::vector<Complex> q;   // [n_q] unscaled
    std::vector<Complex> phi; // [n_phi] unscaled
    std::vector<Complex> p;   // [n_p] unscaled (Pa)
    std::vector<Complex> u;   // [n_u] unscaled (free DOFs)
    std::vector<Complex> u_full; // [n_mech_vdofs] unscaled including zero Dirichlet DOFs
};

UnscaledDrivenResponsePoint unscale_and_certify_driven_point(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_rad_s,
    const std::vector<Complex> &q_tilde,
    const std::vector<Complex> &phi_tilde,
    const std::vector<Complex> &u_tilde,
    const std::vector<Complex> &f_q_drive,
    const std::vector<Complex> &f_u_drive,
    const std::vector<Complex> *f_phi_drive_opt = nullptr,
    const std::vector<Complex> *p_tilde_opt = nullptr);

// Columns are contiguous in cuDSS column-major layout. Column zero carries
// the authored magnetic/acoustic/piezo load; columns 1:3 carry unit magnetic fields.
std::vector<Complex> scaled_driven_rhs_columns(
    const CoupledMagnonPolaronPencil &pencil, const std::vector<Complex> &f_q,
    const std::vector<Complex> &f_u, bool susceptibility,
    const std::vector<Complex> *f_phi_opt = nullptr);

bool certify_driven_column(
    const CoupledMagnonPolaronPencil &pencil, double omega, const Complex *solution,
    size_t column, const std::vector<Complex> &f_q, const std::vector<Complex> &f_u,
    double residual_tol, double *susceptibility_record, UnscaledDrivenResponsePoint &authored,
    std::string &error, const std::vector<Complex> *f_phi_opt = nullptr);

/// Dimensionally homogeneous branch-tracking inner product <Psi_a, Psi_b>_{M_track(omega_ref)} [J]
/// (02 §6.3 L1400 & 04 §3.4.5 L728):
///   M_track(omega_ref) = diag(omega_ref * M_G_qq, 0, omega_ref^2 * M_uu).
struct BranchTrackingMetrics {
    double mag_norm_j = 0.0;
    double ph_norm_j = 0.0;
    double total_norm_j = 0.0;
    double normalized_overlap = 0.0; // |<a,b>| / sqrt(<a,a><b,b>) in [0, 1]
};

BranchTrackingMetrics evaluate_m_track_overlap(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_ref_rad_s,
    const UnscaledModeCertification &mode_a,
    const UnscaledModeCertification &mode_b);

/// Retain neighboring sector inner products on the reduced spaces; the sweep
/// can then use one reference frequency for every pair without storing all modes.
class MTrackSweep {
public:
    bool append(const CoupledMagnonPolaronPencil &, const std::vector<UnscaledModeCertification> &,
                size_t valid_mode_count, std::string &error);
    bool finish(double fixed_reference, std::vector<std::vector<uint32_t>> &branch_ids,
                double &omega_ref_rad_s, std::string &error) const;
private:
    struct PhysicalMode { std::vector<Complex> q, u; };
    struct Sample {
        std::vector<std::array<double, 2>> previous_norms, current_norms;
        std::vector<std::array<Complex, 2>> products;
    };
    std::vector<int> q_map_, u_map_;
    std::vector<PhysicalMode> previous_;
    std::vector<Sample> samples_;
    uint64_t mode_count_ = 0;
    double mean_omega_ = 0.0;
};

/// Track continuous branches across consecutive k-points using M_track(omega_ref).
/// Returns permutation branch_ids[k_idx][mode_idx].
std::vector<std::vector<int>> track_branches_m_track(
    const std::vector<const CoupledMagnonPolaronPencil *> &pencils,
    const std::vector<std::vector<UnscaledModeCertification>> &modes_per_k,
    double omega_ref_rad_s);

/// Volume means on the mechanical submesh. Rows are engineering Voigt components;
/// columns use the certified solver's reduced, periodic, unconstrained DOFs.
struct HarmonicElementOperators {
    bool need_stress = false;
    ComplexCsrMatrix strain_u;
    ComplexCsrMatrix magnetic_stress_q;
    ComplexCsrMatrix pressure_p; // [n_elem x n_p] element volume-mean pressure for Taylor-Hood stress
    ComplexCsrMatrix piezo_stress_phi_e;     // [6*n_mech_elems x n_phi_e]: (1/V_e) int e^T D_k psi dV
    std::vector<Complex> piezo_stress_dirichlet; // [6*n_mech_elems]: (1/V_e) int e^T D_k phi_D dV
    std::vector<size_t> material_index;
};

/// 3D coupled FEM assembly descriptor.
struct MagnonPolaron3DAssemblyOptions {
    bool assemble_uniform_rf = false;
    bool use_taylor_hood_p2_p1 = false;
    HarmonicElementOperators *harmonic_elements = nullptr;
    std::array<double, 3> k_rad_per_m{{0.0, 0.0, 0.0}};
    double gamma0_m_a_s = 2.211e5;
    double alpha_uniform = 0.0;
    double aex_uniform_j_m = 0.0;
    std::array<double, 3> h_ext_a_m{{0.0, 0.0, 0.0}};
    double target_omega_rad_s = kTwoPi * 5.0e9;
    bool include_demag = false;
    bool include_damping = false;
    // Periodic boundary identification along x/y/z (bit 0=x, bit 1=y, bit 2=z)
    uint32_t periodic_axis_mask = 0u;
    // NEP-only guard: require the coordinate-wrap quotient to match imported
    // periodic_node_pairs exactly, rejecting any unlisted seam/coincident join.
    bool require_explicit_periodic_pair_equivalence = false;
    // Optional airbox Robin coefficient beta on non-periodic outer boundaries (0 = natural/Dirichlet)
    double airbox_robin_beta = 0.0;
    bool airbox_dirichlet_outer = false;
    // 1-based MFEM boundary attribute for outer airbox facets (box OR sphere!);
    // 0 = fallback to non-periodic axis-aligned bounding-box planes for synthetic probes.
    int airbox_outer_bdr_attr = 0;
    // 1-based MFEM boundary attributes belonging to periodic seams (excluded from outer BCs).
    std::vector<int> periodic_bdr_attrs;
    // Anti-double-counting contract: if true, magnetic H_parallel already includes H_mel0
    bool magnetic_a_qq_includes_h_mel0 = true;
    // Optional isolated single-TA polarization mask: bit 0=freeze ux, bit 1=freeze uy, bit 2=freeze uz
    uint32_t freeze_u_component_mask = 0u;
    // Optional spatially varying nodal Ms/Aex/alpha (empty => use material defaults)
    std::vector<double> nodal_ms;
    std::vector<double> nodal_aex;
    std::vector<double> nodal_alpha;
    std::array<std::vector<double>, 2> nodal_ku; // Ku1, Ku2 [J/m³].
    std::array<std::vector<double>, 3> nodal_easy_axis; // Unit vectors in lab coordinates.
    std::array<std::vector<double>, 3> nodal_kc; // Optional parent-node Kc1, Kc2, Kc3 in J/m³.
    // Static equilibrium H_demag0 [A/m] (optional, SoA 3*N_nodes)
    std::vector<double> h_demag0_soa;
    // Optional Track B1 piezoelectricity extension (eigenmodes + harmonic IDT voltage drive)
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo_ext = nullptr;
};

#if FULLMAG_HAS_MFEM_STACK

/// Assemble the full 3D coupled magnon-polaron pencil from a parent FemMeshRuntimeState,
/// MechanicalSubMeshSpace, elastic materials, mechanical constraints, certified (m0, u0),
/// and assembly options (supporting open, clamped, and 3D periodic floquet_airbox!).
bool assemble_coupled_magnon_polaron_3d(
    const FemMeshRuntimeState &parent_mesh_state,
    const MechanicalSubMeshSpace &mech_space,
    const std::vector<ElasticRegionMaterial> &materials,
    const MechanicalConstraintSet &constraints,
    const double *m0_parent_soa,
    const double *u0_mech_vdofs, // length = 3 * n_mech_vertices (byVDIM)
    const MagnonPolaron3DAssemblyOptions &opts,
    CoupledMagnonPolaronPencil &out_pencil,
    std::string &error);

/// Assemble RF magnetic drive f_q^drive [J] and mechanical harmonic traction / body force drive
/// f_u^drive [N] into reduced/free DOF ordering matching an assembled CoupledMagnonPolaronPencil.
bool assemble_coupled_driven_rhs_3d(
    const MechanicalSubMeshSpace &mech_space,
    const CoupledMagnonPolaronPencil &pencil,
    const std::array<Complex, 3> &h_rf_a_m,
    const std::vector<fullmag_fem_acoustic_drive_desc_v1> &acoustic_drives,
    std::vector<Complex> &out_f_q,
    std::vector<Complex> &out_f_u,
    std::string &error,
    std::vector<Complex> *out_f_phi_opt = nullptr);

/// Pre-assembled 2.5D cross-section waveguide template along canonical z (04 §3.4.4):
///   K_uu(k_z) = K_uu_0 + i*k_z*(K_uu_1 - K_uu_1^T) + k_z^2 * K_uu_2,
///   A_qu(k_z) = A_qu_0 - i*k_z * A_qu_1,   A_uq(k_z) = A_qu(k_z)^H.
struct Waveguide2p5DTemplate {
    int n_q = 0;
    int n_u = 0;
    bool lossless = true;
    double gamma0_m_a_s = 2.211e5;
    double fm_area_m2 = 0.0;
    double ms_ref_a_m = 140.0e3;
    double rho_ref_kg_m3 = 5170.0;

    // 5 real k_z-independent core matrices (+ magnetic/mass/damping/rotational companions)
    ComplexCsrMatrix K_uu_0;
    ComplexCsrMatrix K_uu_1;
    ComplexCsrMatrix K_uu_2;
    ComplexCsrMatrix K_rot_0;
    ComplexCsrMatrix K_rot_1;
    ComplexCsrMatrix K_rot_2;
    ComplexCsrMatrix A_qu_0;
    ComplexCsrMatrix A_qu_1;
    ComplexCsrMatrix D_qu_barnett_0;
    ComplexCsrMatrix D_qu_barnett_1;
    ComplexCsrMatrix M_uu;
    ComplexCsrMatrix D_uu_0;
    ComplexCsrMatrix D_uu_1;
    ComplexCsrMatrix D_uu_2;
    ComplexCsrMatrix A_qq_0;
    ComplexCsrMatrix A_qq_2; // exchange k_z^2 term: int 2 Aex N_i N_j (e_a . e_b) dx dy
    ComplexCsrMatrix G_qq;
    ComplexCsrMatrix D_qq;
    ComplexCsrMatrix M_G_qq;
    std::vector<int> full_u_dof_to_free;
    std::vector<NodalTangentFrame> tangent_frames;

    /// Materialize the congruently-scaled CoupledMagnonPolaronPencil at wavenumber k_z [rad/m].
    CoupledMagnonPolaronPencil materialize_at_kz(double k_z_rad_per_m, double target_omega_rad_s) const;
};

/// Build a 2.5D cross-section waveguide template on a 2D mesh in the xy-plane (tri3 / quad4),
/// keeping all 3 displacement components (u_x, u_y, u_z) and shifted gradient (d_x, d_y, -i*k_z).
bool assemble_waveguide_2p5d_template(
    mfem::Mesh &cross_section_mesh_2d,
    const std::vector<ElasticRegionMaterial> &materials,
    const std::vector<int> &essential_u_dofs,
    const double *m0_2d_soa,
    const double *u0_2d_vdofs,
    double gamma0_m_a_s,
    double alpha_uniform,
    double aex_uniform_j_m,
    const std::array<double, 3> &h_ext_a_m,
    bool periodic_x,
    bool periodic_y,
    Waveguide2p5DTemplate &out_template,
    std::string &error);

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem::magnon_polaron
