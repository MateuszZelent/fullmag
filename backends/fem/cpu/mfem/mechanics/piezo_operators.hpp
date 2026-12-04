#pragma once

/*
 * FEM CPU quasi-electrostatic piezoelectric operators (Track B1 / Gate G12):
 *   - Scalar H1(P_p) potential space (p in {1, 2}) restricted to piezo-active elements
 *   - Exact symmetric bilinear blocks:
 *       K_u_phi   = +int_{Omega_p} B_u^T e^T grad(psi) dV   [N / V]
 *       K_phi_phi = +int_{Omega_p} grad(psi)^T eps^S grad(psi) dV  [C / V]
 *   - Electric BCs: OpenCircuit, Grounded, DirichletPotential, FloatingElectrode
 *     (exact equipotential condensation into 1 master DOF per electrode_index with Q_0 RHS),
 *     IdtVoltageDrive (alternating finger strip mask with natural D_n = 0 gaps)
 *   - Unpinned piezo connected-component charge neutrality check & gauge pinning
 *   - Pre-factored SPD K_phi_phi solver (oneMKL PARDISO mtype=2 / MUMPS / Cholesky / PCG)
 *   - Energies (E_elec, H_piezo), Gauss residual norm, and GPU export helpers.
 */

#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mechanical_mesh.hpp"
#include "cpu/mfem/mechanics/absorbers_drives_fdt.hpp"
#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"
#include "cpu/mfem/mechanics/mumps_elastic_solver.hpp"
#include "fullmag_fem.h"

#include <array>
#include <complex>
#include <cstdint>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

class FemElasticOperators;

/// Parsed lab-frame piezoelectric material properties for one mechanical region.
struct PiezoRegionMaterial {
    uint32_t cell_marker = 0u;
    bool piezo_active = false;
    // Row-major 3x6 lab-frame piezoelectric stress tensor e_{kM} [C/m^2],
    // Voigt engineering strain order [11, 22, 33, 23, 13, 12].
    std::array<std::array<double, 6>, 3> e_voigt_lab{};
    // Symmetric SPD clamped-strain permittivity tensor epsilon^S_{ij} [F/m].
    Mat3 eps_s_lab{};
    double free_charge_density_c_m3 = 0.0;
};

/// Parsed electric boundary condition runtime specification.
struct PiezoElectricBcRuntimeSpec {
    uint32_t facet_marker = 0u;
    uint32_t kind = FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT;
    uint32_t face_mask = 0u;
    uint32_t region_marker = 0u;
    uint32_t electrode_index = UINT32_MAX;
    uint32_t finger_pairs = 0u;
    bool bipolar = true;
    double voltage_v = 0.0;
    std::complex<double> voltage_phasor{0.0, 0.0};
    double total_charge_c = 0.0;
    Vec3 center_m{0.0, 0.0, 0.0};
    Vec3 direction_unit{1.0, 0.0, 0.0};
    double pitch_m = 0.0;
    double metallization_ratio = 0.5;
    double aperture_m = 0.0;
    double frequency_hz = 0.0;
    double phase_rad = 0.0;
    DriveEnvelopeRuntimeSpec envelope{};

    /// Evaluate scalar voltage drive V(t_s) [V] for DirichletPotential or IdtVoltageDrive.
    bool evaluate_voltage_at_time(double t_s, double &out_v, std::string &error) const;

    /// Evaluate harmonic complex phasor voltage [V] for FrequencyResponse.
    std::complex<double> evaluate_harmonic_phasor() const noexcept;
};

/// Piezoelectric energy & Gauss constraint telemetry snapshot.
struct PiezoTelemetrySnapshot {
    bool piezo_active = false;
    uint32_t potential_order = 1u;
    uint64_t potential_dofs = 0u;
    uint64_t floating_electrode_dofs = 0u;
    double e_elec_j = 0.0;
    double h_piezo_j = 0.0;
    double gauss_residual_norm = 0.0;
    double max_abs_phi_e_v = 0.0;
};

/// Validate and unpack fullmag_fem_mechanics_piezo_ext_v1 into host structures.
bool parse_piezo_ext_abi(
    const fullmag_fem_mechanics_piezo_ext_v1 &abi,
    uint32_t &out_potential_order,
    uint32_t &out_gauss_solver_policy,
    double &out_gauss_rel_tol,
    double &out_gauss_abs_tol,
    std::vector<PiezoRegionMaterial> &out_regions,
    std::vector<PiezoElectricBcRuntimeSpec> &out_bcs,
    std::string &error);

/// Evaluate whether a point x_phys on a boundary facet with outward normal n_out
/// lies inside an IDT finger strip, returning true and the dimensionless finger polarity
/// (+0.5/-0.5 for bipolar, +1.0/0.0 for unipolar) if inside a metallized finger,
/// or false if in an inter-finger gap / outside aperture (natural D_n = 0).
bool evaluate_idt_finger_polarity(
    const PiezoElectricBcRuntimeSpec &bc,
    const Vec3 &x_phys,
    const Vec3 &n_out,
    double &out_weight) noexcept;

#if FULLMAG_HAS_MFEM_STACK

class FemPiezoOperators {
public:
    FemPiezoOperators() = default;
    ~FemPiezoOperators() = default;

    FemPiezoOperators(const FemPiezoOperators &) = delete;
    FemPiezoOperators &operator=(const FemPiezoOperators &) = delete;

    bool initialize(
        const MechanicalSubMeshSpace &mesh_space,
        const FemElasticOperators &elastic_ops,
        const fullmag_fem_mechanics_piezo_ext_v1 &piezo_abi,
        std::string &error);

    bool active() const noexcept { return active_; }
    uint32_t potential_order() const noexcept { return potential_order_; }
    int num_raw_dofs() const noexcept { return n_raw_dofs_; }
    int num_condensed_dofs() const noexcept { return n_cond_dofs_; }
    int num_floating_dofs() const noexcept { return n_floating_dofs_; }
    uint32_t gauss_solver_policy() const noexcept { return gauss_solver_policy_; }
    double gauss_rel_tol() const noexcept { return gauss_rel_tol_; }
    double gauss_abs_tol() const noexcept { return gauss_abs_tol_; }

    const mfem::FiniteElementSpace *phi_fespace() const noexcept { return phi_fespace_.get(); }
    const mfem::SparseMatrix &k_u_phi() const noexcept { return *k_u_phi_; }
    const mfem::SparseMatrix &k_phi_u() const noexcept { return *k_phi_u_; }
    const mfem::SparseMatrix &k_phi_phi() const noexcept { return *k_phi_phi_; }
    const mfem::SparseMatrix &k_phi_phi_elim() const noexcept { return *k_phi_phi_elim_; }

    /// Static RHS vector q_phi_static = -(q_free + q_elec) for saddle-point bottom block:
    ///   K_u_phi^T u - K_phi_phi phi = q_phi_static  <=>  K_phi_phi phi = K_u_phi^T u - q_phi_static.
    const mfem::Vector &q_phi_static() const noexcept { return q_phi_static_; }
    /// Positive Gauss source q_gauss_rhs = +(q_free + q_elec) = -q_phi_static.
    const mfem::Vector &q_gauss_rhs() const noexcept { return q_gauss_rhs_; }

    const std::vector<int> &raw_to_cond() const noexcept { return raw_to_cond_; }
    const std::vector<uint8_t> &ess_mask() const noexcept { return ess_mask_; }
    const std::vector<int> &ess_bc_owner() const noexcept { return ess_bc_owner_; }
    const std::vector<double> &ess_spatial_weight() const noexcept { return ess_spatial_weight_; }
    const std::vector<int> &gauge_pinned_dofs() const noexcept { return gauge_pinned_dofs_; }
    const std::vector<PiezoElectricBcRuntimeSpec> &electric_bcs() const noexcept { return electric_bcs_; }

    const PiezoRegionMaterial *material_for_element(int elem_idx) const noexcept;
    bool has_time_varying_dirichlet() const noexcept { return has_time_varying_dirichlet_; }

    /// Evaluate condensed Dirichlet potential vector phi_D(t_s) (zero on free/floating DOFs).
    bool evaluate_dirichlet_potential(
        double t_s,
        mfem::Vector &out_phi_dir,
        std::string &error) const;

    /// Solve pre-factored SPD Gauss system K_phi_phi * phi = K_u_phi^T * u + q_gauss_rhs
    /// subject to phi|_D = phi_D(t_s), returning full condensed potential out_phi_cond
    /// and unpreconditioned free+floating Gauss residual norm.
    bool solve_gauss_given_u(
        const mfem::Vector &u_mech,
        double t_s,
        mfem::Vector &out_phi_cond,
        double &out_gauss_residual_norm,
        std::string &error) const;

    /// Apply Schur-stiffened piezoelectric stiffness contribution:
    ///   y_out += K_u_phi * (K_phi_phi_ff^{-1} * (K_u_phi^T * x_in))
    /// (zero Dirichlet potential, zero charge) for stiffened CFL spectral radius estimation.
    bool apply_schur_stiffness(
        const mfem::Vector &x_u,
        mfem::Vector &y_u_accum,
        std::string &error) const;

    /// Compute exact electric energy E_elec, electric enthalpy H_piezo,
    /// unpreconditioned Gauss residual norm, and max |phi_e|.
    PiezoTelemetrySnapshot evaluate_telemetry(
        const mfem::Vector &u_mech,
        const mfem::Vector &phi_cond,
        double e_el_j) const;

    /// Expand condensed potential vector [n_cond_dofs] to raw scalar H1 vector [n_raw_dofs].
    void expand_condensed_to_raw(
        const mfem::Vector &phi_cond,
        std::vector<double> &out_phi_raw) const;

    /// Compute nodal vertex phi_e [n_mech], volume-weighted E = -grad(phi_e) [3*n_mech],
    /// and D = e:eps + eps^S E [3*n_mech] on mechanical submesh vertices.
    bool reconstruct_piezo_fields(
        const mfem::Vector &u_mech,
        const mfem::Vector &phi_cond,
        std::vector<double> &out_phi_e,
        std::vector<double> &out_e_field_3,
        std::vector<double> &out_d_field_3,
        std::string &error) const;

    /// Evaluate piezoelectric stress contribution -e^T E = +e^T grad(phi_e) at a quadrature point
    /// of element elem_idx given pre-expanded raw potential phi_raw.
    bool evaluate_element_piezo_stress_at_ip(
        int elem_idx,
        const mfem::IntegrationPoint &ip,
        mfem::ElementTransformation &tr,
        const std::vector<double> &phi_raw,
        Vec6 &out_sigma_piezo) const;

    /// Recommended congruence potential scale s_phi [V/m] balancing ||K_uu|| and ||s_phi^2 K_phi_phi||.
    double compute_congruent_phi_scale(const mfem::SparseMatrix &k_uu) const noexcept;

private:
    bool solve_k_phi_phi_elim(
        const mfem::Vector &rhs,
        mfem::Vector &sol,
        std::string &error) const;

    const MechanicalSubMeshSpace *mesh_space_ = nullptr;
    const FemElasticOperators *elastic_ops_ = nullptr;

    bool active_ = false;
    uint32_t potential_order_ = 1u;
    uint32_t gauss_solver_policy_ = FULLMAG_FEM_PIEZO_GAUSS_SOLVER_AUTO;
    double gauss_rel_tol_ = 1.0e-12;
    double gauss_abs_tol_ = 1.0e-15;

    std::unordered_map<uint32_t, PiezoRegionMaterial> materials_by_marker_;
    std::vector<PiezoElectricBcRuntimeSpec> electric_bcs_;

    std::unique_ptr<mfem::H1_FECollection> phi_fec_;
    std::unique_ptr<mfem::FiniteElementSpace> phi_fespace_;
    std::unique_ptr<mfem::H1_FECollection> linear_fec_;

    int n_raw_dofs_ = 0;
    int n_cond_dofs_ = 0;
    int n_floating_dofs_ = 0;
    bool has_time_varying_dirichlet_ = false;

    std::vector<int> raw_to_cond_;
    std::vector<uint8_t> ess_mask_;
    std::vector<int> ess_bc_owner_;
    std::vector<double> ess_spatial_weight_;
    std::vector<int> gauge_pinned_dofs_;
    std::vector<int> floating_master_dofs_;

    std::unique_ptr<mfem::SparseMatrix> k_u_phi_;
    std::unique_ptr<mfem::SparseMatrix> k_phi_u_;
    std::unique_ptr<mfem::SparseMatrix> k_phi_phi_;
    std::unique_ptr<mfem::SparseMatrix> k_phi_phi_elim_;

    mfem::Vector q_free_cond_;
    mfem::Vector q_elec_cond_;
    mfem::Vector q_gauss_rhs_;
    mfem::Vector q_phi_static_;

    // Pre-factored SPD direct solver backends for K_phi_phi_elim_.
    enum class GaussDirectKind {
        None,
        MklPardiso,
        Mumps,
        DenseCholesky,
        Pcg,
    };
    GaussDirectKind gauss_direct_kind_ = GaussDirectKind::None;
    mutable std::unique_ptr<CpuMklPardisoSolver> mkl_gauss_solver_;
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
    mutable std::unique_ptr<MpiMumpsElasticSolver> mumps_gauss_solver_;
#endif
    std::vector<double> dense_chol_lower_;
};

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
