#pragma once

/*
 * FEM CPU acoustic drives (IDT surface traction with .cos(), Thomsen picosecond
 * laser thermoelastic strain, harmonic surface traction, tabulated envelopes with
 * Extrapolation::Error fail-closed), displacement-form ADE-CFS-PML, and
 * quadrature-point FDT Langevin noise reproducing exact non-diagonal consistent-mass
 * and Kelvin-Voigt covariance 2 k_B T D_h dt.
 */

#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mechanical_mesh.hpp"
#include "core/fem_mechanical_solver_policy.hpp"
#include "cpu/mfem/mechanics/elastic_operators.hpp"
#include "fullmag_fem.h"

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

enum class EnvelopeExtrapolationPolicy : uint32_t {
    Zero = 0u,
    Hold = 1u,
    Error = 2u,
    Clamp = 1u, // alias for Hold (backwards compatibility)
};

enum class EnvelopeInterpolationPolicy : uint32_t {
    Linear = 0u,
    Previous = 1u,
};

struct TabulatedTimeEnvelope {
    std::vector<double> times_s;
    std::vector<double> values;
    EnvelopeInterpolationPolicy interpolation = EnvelopeInterpolationPolicy::Linear;
    EnvelopeExtrapolationPolicy extrapolation = EnvelopeExtrapolationPolicy::Error;

    bool evaluate(double t_s, double &out_val, std::string &error) const;
};

struct DriveEnvelopeRuntimeSpec {
    // 0=None, 1=Constant, 2=Sinusoidal, 3=Pulse, 4=PiecewiseLinear, 5=Sinc, 6=Tabulated
    uint32_t kind = 0u;
    std::array<double, 4> params{{0.0, 0.0, 0.0, 0.0}};
    TabulatedTimeEnvelope tabulated{};

    bool is_active() const noexcept { return kind != 0u; }
    bool evaluate(double t_s, double &out_val, std::string &error) const;
    static bool from_abi(
        const fullmag_fem_drive_envelope_desc_v1 &desc,
        DriveEnvelopeRuntimeSpec &out,
        std::string &error);
};

struct MechanicalLoadRuntimeSpec {
    // 1=BodyForce [fx,fy,fz] (N/m^3), 2=PrescribedStress [sxx,syy,szz,syz,sxz,sxy] (Pa)
    uint32_t load_kind = 0u;
    uint32_t region_marker = 0u; // 0 = all mechanical regions
    std::array<double, 6> values{{0.0, 0.0, 0.0, 0.0, 0.0, 0.0}};

    static bool from_abi(
        const fullmag_fem_mech_load_desc_v1 &desc,
        MechanicalLoadRuntimeSpec &out,
        std::string &error);
};

struct AcousticDriveRuntimeSpec {
    uint32_t kind = kFemAcousticDriveHarmonicTraction;
    uint32_t region_marker = 0u;
    uint32_t face_selector_mask = 0u;
    Vec3 amplitude_pa{0.0, 0.0, 0.0};
    double frequency_hz = 0.0;
    double phase_rad = 0.0;
    Vec3 k_vec_rad_m{0.0, 0.0, 0.0};
    double optical_absorption_depth_m = 0.0;
    double fluence_j_m2 = 0.0;
    double pulse_duration_s = 0.0; // tau_rise_s for laser, Gaussian sigma for legacy IDT
    double tau_cool_s = 0.0;       // exponential cooling decay time for Thomsen picosecond laser
    double t0_s = 0.0;
    double spot_sigma_m = 0.0; // 0 => laterally uniform
    Vec3 spot_center_m{0.0, 0.0, 0.0};
    // Optional IDT spatial finger-array mask (when idt_finger_pairs > 0 && idt_aperture_m > 0).
    double idt_aperture_m = 0.0;
    double idt_metallization_ratio = 0.5;
    uint32_t idt_finger_pairs = 0u;
    // Temporal envelope (generalized TimeEnvelopeIR or legacy tabulated_envelope).
    bool has_tabulated_envelope = false;
    TabulatedTimeEnvelope tabulated_envelope{};
    DriveEnvelopeRuntimeSpec envelope{};

    static bool from_abi(
        const fullmag_fem_acoustic_drive_desc_v1 &desc,
        AcousticDriveRuntimeSpec &out,
        std::string &error);
};

/// A Cartesian stretch in one material; zero owner uses the global mechanical bounds.
struct AdeCfsPmlLayer {
    uint32_t region_marker = 0u;
    uint32_t face_mask = 0u; // bits 0..5 = x-, x+, y-, y+, z-, z+
    double thickness_m = 0.0;
    double d_max_per_s = 0.0;
    double kappa_max = 1.0;
    double alpha_cfs_max_per_s = 0.0;
    double polynomial_order = 3.0;
    double plane_m = 0.0;
};

struct AdeCfsPmlSurface {
    uint32_t owner_marker;
    int face;
    std::vector<std::size_t> profile_indices;
};

struct AdeCfsPmlConfig : AdeCfsPmlLayer {
    bool enabled = false;
    std::vector<AdeCfsPmlLayer> layers;
    std::vector<AdeCfsPmlSurface> surfaces;
};

#if FULLMAG_HAS_MFEM_STACK

bool resolve_ade_cfs_pml(const MechanicalSubMeshSpace &space,
    const std::vector<ElasticRegionMaterial> &materials,
    const std::vector<fullmag_fem_mech_bc_desc_v1> &bcs, AdeCfsPmlConfig &config, std::string &error);

/// Evaluates all active acoustic drives (IDT, Harmonic traction, Thomsen laser)
/// and adds their consistent weak-form nodal loads into out_f_ext.
class AcousticDriveAssembler {
public:
    bool configure(
        const MechanicalSubMeshSpace &mesh_space,
        const FemElasticOperators &ops,
        const std::vector<AcousticDriveRuntimeSpec> &drives,
        std::string &error)
    {
        return configure(mesh_space, ops, drives, {}, error);
    }

    bool configure(
        const MechanicalSubMeshSpace &mesh_space,
        const FemElasticOperators &ops,
        const std::vector<AcousticDriveRuntimeSpec> &drives,
        const std::vector<MechanicalLoadRuntimeSpec> &loads,
        std::string &error);

    bool add_drive_forces(
        double t_s,
        mfem::Vector &in_out_f_ext,
        std::string &error) const;

    bool has_drives() const noexcept { return !drives_.empty() || !loads_.empty(); }

private:
    const MechanicalSubMeshSpace *mesh_space_ = nullptr;
    const FemElasticOperators *ops_ = nullptr;
    std::vector<AcousticDriveRuntimeSpec> drives_;
    std::vector<MechanicalLoadRuntimeSpec> loads_;
    std::vector<std::vector<int>> matched_bdr_elems_;
};

/// Displacement-form ADE-CFS-PML state and force/operator manager.
/// Implements exact partial-fraction memory ODEs:
///   d(psi_ij)/dt + (alpha_j + d_j/kappa_j) psi_ij = -(d_j/kappa_j^2) d(u_i)/dx_j
///   d(u_i)/dx_j_tilde = (1/kappa_j) d(u_i)/dx_j + psi_ij
/// together with exact uniaxial mass/damping/memory stretch (kappa_a M u_tt + d_a M u_t - d_a alpha_a M p_v)
/// yielding zero analytical impedance mismatch at the interior/PML boundary.
class AdeCfsPmlState {
public:
    bool initialize(
        const MechanicalSubMeshSpace &mesh_space,
        const FemElasticOperators &ops,
        const AdeCfsPmlConfig &config,
        std::string &error);

    bool is_enabled() const noexcept { return config_.enabled && !pml_elems_.empty(); }

    /// Modify consistent/lumped mass & damping inside PML zones (kappa_a stretch on M, d_a on D).
    bool assemble_pml_mass_and_damping_corrections(
        mfem::SparseMatrix &mass_mat,
        mfem::SparseMatrix &damp_mat,
        mfem::Vector &lumped_mass,
        mfem::Vector &lumped_damping,
        std::string &error) const;

    /// Compute PML internal force correction f_pml_corr(u, psi, p_v) to add to RHS
    /// (replaces unstretched elastic stress in PML elements with stretched sigma(eps_tilde)
    /// and adds +d_a alpha_a rho p_v inertia-memory term).
    void add_pml_rhs_correction(
        const mfem::Vector &u_mech,
        mfem::Vector &in_out_rhs) const;

    /// Advance auxiliary ADE memory variables (psi_ij and p_v at quadrature points)
    /// across step [t_n, t_n + dt] using exact exponential integrator.
    void advance_memory(
        const mfem::Vector &u_prev,
        const mfem::Vector &u_curr,
        const mfem::Vector &v_prev,
        const mfem::Vector &v_curr,
        double dt_s);

    void reset();

    struct Backup {
        std::vector<std::array<double, 9>> psi_q;
        mfem::Vector p_v;
    };
    Backup save_state() const;
    void restore_state(const Backup &backup);

    struct PmlProfilePoint {
        std::array<double, 3> d{{0.0, 0.0, 0.0}};
        std::array<double, 3> kappa{{1.0, 1.0, 1.0}};
        std::array<double, 3> alpha{{0.0, 0.0, 0.0}};
        bool active = false;
    };

    struct PmlElemRecord {
        int elem_idx = -1;
        int q_offset = 0;
        int n_q = 0;
        std::vector<PmlProfilePoint> q_profiles;
    };

    const std::vector<PmlElemRecord> &elements() const noexcept { return pml_elems_; }

private:
    bool eval_profile(uint32_t marker, const Vec3 &x, PmlProfilePoint &profile,
                      std::vector<uint8_t> &sampled, std::string &error) const;

    const MechanicalSubMeshSpace *mesh_space_ = nullptr;
    const FemElasticOperators *ops_ = nullptr;
    AdeCfsPmlConfig config_{};
    std::vector<PmlElemRecord> pml_elems_;
    // Auxiliary memory psi_ij (3x3 row-major) at every quadrature point of PML elements.
    std::vector<std::array<double, 9>> psi_q_;
    // Three inertia-memory components at each quadrature point, each in m.
    mfem::Vector p_v_;
};

/// Quadrature-point FDT Langevin thermal force generator reproducing exact
/// consistent-mass and Kelvin-Voigt covariance 2 k_B T D_h dt.
class QuadratureFdtLangevin {
public:
    bool initialize(
        const MechanicalSubMeshSpace &mesh_space,
        const FemElasticOperators &ops,
        double temperature_k,
        uint64_t rng_seed,
        std::string &error);

    bool is_enabled() const noexcept { return temperature_k_ > 0.0 && ops_ != nullptr; }

    /// Sample one step of Langevin force f_th [N] such that impulse dt * f_th has exact
    /// covariance 2 k_B T dt (D_mass + K_eta) across all mechanical DOFs (including off-diagonals!).
    void sample_thermal_force(
        double dt_s,
        mfem::Vector &out_f_th);

    uint64_t rng_state() const noexcept { return rng_state_; }
    void set_rng_state(uint64_t state) noexcept { rng_state_ = state; }

private:
    double next_normal();

    const MechanicalSubMeshSpace *mesh_space_ = nullptr;
    const FemElasticOperators *ops_ = nullptr;
    double temperature_k_ = 0.0;
    uint64_t rng_state_ = 0x9e3779b97f4a7c15ull;
    bool has_spare_ = false;
    double spare_normal_ = 0.0;
    // Cached PSD Cholesky/eigen square roots L_eta for Kelvin-Voigt materials by element marker.
    std::unordered_map<uint32_t, Mat6> kv_sqrt_by_marker_;
};

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
