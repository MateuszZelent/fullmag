#pragma once

#include "cpu/mfem/common/sparse_linear_solver.hpp"

#include <mfem.hpp>

#include <array>
#include <cstdint>
#include <limits>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem::transport {

enum class ChargeGauge {
    Missing,
    BoundaryReference,
    ZeroMeanPotential,
};

enum class SpinInterfaceModel {
    TransparentConformingH1,
    MixingBrokenH1,
};

enum class TransportConstitutiveModel {
    OneWay,
    Reciprocal,
};

struct SteadyTransportParameters {
    TransportConstitutiveModel constitutive_model = TransportConstitutiveModel::OneWay;
    double sigma_s_spm = 1.0;
    double sigma_parallel_spm = 1.0;
    double sigma_perpendicular_spm = 1.0;
    double sigma_ahe_spm = 0.0;
    double polarization_p = 0.0;
    double theta_sh = 0.0;
    double lambda_sf_m = 1.0;
    double lambda_j_m = std::numeric_limits<double>::infinity();
    double lambda_phi_m = std::numeric_limits<double>::infinity();
    double gamma_e_per_ts = 1.76085963023e11;
    double saturation_magnetization_apm = 1.0;
    double relative_tolerance = 1.0e-12;
    int maximum_iterations = 1000;
    SpinInterfaceModel interface_model = SpinInterfaceModel::TransparentConformingH1;
    fullmag::fem::multiphysics::SparseExecutionTarget execution_target =
        fullmag::fem::multiphysics::SparseExecutionTarget::Cpu;
    fullmag::fem::multiphysics::SparseCpuBackendPolicy cpu_backend =
        fullmag::fem::multiphysics::SparseCpuBackendPolicy::Auto;
};

struct ChargeSolveDiagnostics {
    bool converged = false;
    int iterations = 0;
    double relative_residual = std::numeric_limits<double>::infinity();
    double net_boundary_current_a = std::numeric_limits<double>::infinity();
    std::array<double, 3> current_density_volume_average_apm2{};
    std::string resolved_solver;
};

struct ChargeTerminalCurrentSolution {
    ChargeSolveDiagnostics diagnostics;
    std::vector<double> terminal_voltage_v;
    std::vector<double> measured_outward_current_a;
    std::vector<int> gauge_terminal_indices;
};

struct SpinSolveDiagnostics {
    bool converged = false;
    int iterations = 0;
    double relative_residual = std::numeric_limits<double>::infinity();
    std::array<double, 3> boundary_spin_flux_a{};
    std::array<double, 3> reaction_integral_a{};
    std::array<double, 3> angular_momentum_balance_apm2{};
    std::array<double, 3> torque_volume_average_per_s{};
    double torque_l2_per_s = 0.0;
    std::array<double, 3> spin_potential_top_minus_bottom_v{};
    std::string resolved_solver;
};

struct ReciprocalSolveDiagnostics {
    ChargeSolveDiagnostics charge;
    SpinSolveDiagnostics spin;
};

// CPU-double M1/M2 reference oracle for transparent interfaces. It owns its MFEM spaces,
// forms, solves, projections and diagnostics; Context and mfem_bridge own none
// of this physics. Mixing/SML requires broken-H1 mortar coupling and is
// rejected until that separately versioned realization exists.
class SteadyTransportOracle {
public:
    static constexpr const char *formula_version =
        "transport_constitutive.one_way.fullmag.v1";
    static constexpr const char *operator_version =
        "fem_charge_spin_conforming_h1_p1.transparent.v1";

    SteadyTransportOracle(
        mfem::Mesh &mesh,
        mfem::Coefficient &charge_conductivity,
        mfem::VectorCoefficient &magnetization,
        const SteadyTransportParameters &parameters);
    ~SteadyTransportOracle();

    SteadyTransportOracle(const SteadyTransportOracle &) = delete;
    SteadyTransportOracle &operator=(const SteadyTransportOracle &) = delete;

    ChargeSolveDiagnostics solve_charge(
        const mfem::Array<int> &dirichlet_boundary_marker,
        mfem::Coefficient &boundary_potential,
        ChargeGauge gauge);

    ChargeTerminalCurrentSolution solve_charge_terminal_currents(
        const std::vector<std::vector<int>> &terminal_boundary_attributes,
        const std::vector<double> &requested_outward_current_a);

    SpinSolveDiagnostics solve_spin(
        const mfem::Array<int> &dirichlet_boundary_marker,
        mfem::VectorCoefficient *boundary_spin_potential);

    ReciprocalSolveDiagnostics solve_reciprocal(
        const mfem::Array<int> &charge_dirichlet_boundary_marker,
        mfem::Coefficient &boundary_potential,
        const mfem::Array<int> &spin_dirichlet_boundary_marker,
        mfem::VectorCoefficient *boundary_spin_potential,
        ChargeGauge gauge);

    const mfem::GridFunction &electric_potential() const;
    const mfem::GridFunction &charge_current_density() const;
    double boundary_current_a(int boundary_attribute);
    double boundary_weak_current_a(int boundary_attribute) const;
    const mfem::GridFunction &spin_potential() const;
    const mfem::GridFunction &spin_current_tensor() const;
    const mfem::GridFunction &transport_torque() const;

private:
    friend class SteadyTransportSession;
    class Impl;
    std::unique_ptr<Impl> impl_;
};

/*
 * Persistent session for repeated M1/M2 steady transport evaluations.
 *
 * Owns and caches the imported mfem::Mesh, FE spaces, DOF maps, static charge
 * operator/solution (with exact affine envelope scaling), reusable BilinearForm
 * & SparseLinearSolver workspaces, and the consistent L2 project_torque mass
 * matrix across RK substeps.  Warm-starts spin (M1) and coupled_state (M2)
 * via defect correction with exact independent residual certification.
 *
 * Thread safety: single-owner / externally synchronized (Send, not Sync).
 */
struct SteadyTransportSessionDiagnostics {
    ChargeSolveDiagnostics charge;
    SpinSolveDiagnostics spin;
    std::uint64_t charge_cache_hits = 0;
    std::uint64_t charge_solve_count = 0;
    std::uint64_t mesh_rebuild_count = 0;
    int warm_start_iterations = 0;
    bool warm_start_used = false;
    bool charge_scaled_from_cache = false;
};

class SteadyTransportSession {
public:
    SteadyTransportSession(
        std::unique_ptr<mfem::Mesh> mesh,
        const std::vector<double> &charge_conductivity_spm_per_element,
        const SteadyTransportParameters &parameters);
    ~SteadyTransportSession();

    SteadyTransportSession(const SteadyTransportSession &) = delete;
    SteadyTransportSession &operator=(const SteadyTransportSession &) = delete;

    /*
     * Evaluate the M1 one-way charge+spin transport solve on the cached mesh
     * and FE spaces.  Reuses or affinely scales the cached static charge
     * solution when charge BCs are unchanged or uniformly scaled about a
     * reference potential, and warm-starts the spin linear solve.
     */
    SteadyTransportSessionDiagnostics evaluate_m1(
        const double *magnetization_xyz,
        std::uint64_t magnetization_xyz_len,
        const mfem::Array<int> &charge_dirichlet_marker,
        const std::vector<double> &charge_dirichlet_attr_values,
        ChargeGauge charge_gauge,
        const mfem::Array<int> &spin_dirichlet_marker,
        mfem::VectorCoefficient *spin_boundary_potential);

    /*
     * Evaluate the M2 reciprocal coupled charge+spin transport solve on the
     * cached mesh and FE spaces with warm-start defect correction.
     */
    SteadyTransportSessionDiagnostics evaluate_m2(
        const double *magnetization_xyz,
        std::uint64_t magnetization_xyz_len,
        const mfem::Array<int> &charge_dirichlet_marker,
        mfem::Coefficient &charge_boundary_potential,
        const mfem::Array<int> &spin_dirichlet_marker,
        mfem::VectorCoefficient *spin_boundary_potential,
        ChargeGauge charge_gauge);

    const mfem::GridFunction &electric_potential() const;
    const mfem::GridFunction &charge_current_density() const;
    const mfem::GridFunction &spin_potential() const;
    const mfem::GridFunction &spin_current_tensor() const;
    const mfem::GridFunction &transport_torque() const;

    const mfem::Mesh &mesh() const;
    std::uint64_t node_count() const;
    std::uint64_t session_id() const;
    std::uint64_t charge_cache_hits() const;
    std::uint64_t charge_solve_count() const;
    std::uint64_t mesh_rebuild_count() const;

    /* Reset warm-start state (e.g. after a rejected RK step). */
    void invalidate_warm_start();

private:
    class SessionImpl;
    std::unique_ptr<SessionImpl> impl_;
};

} // namespace fullmag::fem::transport
