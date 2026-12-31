#pragma once

#include "cpu/frequency_domain/slepc_modal_eigen.hpp"
#include "frequency_domain/modal_eigen_request.hpp"

#include <array>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <vector>

namespace fullmag::fem::frequency_domain {

struct PoissonAirboxSharedDomainComplexCsrMatrix;
struct PoissonAirboxSharedDomainAssemblyResult;

namespace detail {

// Refill is only safe after the whole attempt was torn down and EPS no longer
// owns its per-attempt graph. Keep this decision pure so its fail-closed cases
// can be tested without fabricating an invalid PETSc/MPI object graph.
constexpr bool floquet_eps_cleanup_allows_refill(
    bool teardown_succeeded,
    bool eps_handle_live) noexcept
{
    return teardown_succeeded && !eps_handle_live;
}

constexpr bool floquet_cancellation_is_observed(
    bool sticky_result_observed,
    bool stopping_callback_observed,
    bool callback_requested_now) noexcept
{
    return sticky_result_observed || stopping_callback_observed ||
        callback_requested_now;
}

// Internal seam shared by the native solver and its deterministic candidate
// finalization regression. Inputs are already certified against the original
// Floquet descriptor; this stage only mass-deduplicates, target-ranks, and
// applies the publication count.
struct CertifiedFloquetModalCandidate {
    SLEPcModalAcceptedMode mode{};
    double target_distance = 0.0;
};

struct FloquetModalCandidateFinalization {
    bool success = false;
    const char *failure_reason = "floquet_mass_candidate_finalization_failed";
    std::vector<CertifiedFloquetModalCandidate> accepted_candidates;
};

FloquetModalCandidateFinalization finalize_certified_floquet_candidates(
    std::vector<CertifiedFloquetModalCandidate> candidates,
    std::uint64_t q_complex_dof_count,
    const PoissonAirboxSharedDomainComplexCsrMatrix *positive_tangent_mass,
    std::size_t requested_mode_count);

} // namespace detail

/*
 * Native shared-domain Floquet owner.  The five pencil blocks and positive
 * tangent-overlap metric are phase-reduced complex CSR matrices assembled
 * from one MFEM mesh/material/equilibrium payload. The metric is not a pencil
 * block. The modal solver realifies only the sparse PETSc views and keeps
 * A_qphi P^{-1} A_phiq as a MatShell action, so the dense512 diagnostic bound
 * is not part of this production contract.
 */
struct FloquetSharedDomainSparseModalOperator {
    const PoissonAirboxSharedDomainComplexCsrMatrix *a_qq = nullptr;
    const PoissonAirboxSharedDomainComplexCsrMatrix *b_qq = nullptr;
    const PoissonAirboxSharedDomainComplexCsrMatrix *d_qq = nullptr;
    const PoissonAirboxSharedDomainComplexCsrMatrix *p = nullptr;
    const PoissonAirboxSharedDomainComplexCsrMatrix *a_qphi = nullptr;
    const PoissonAirboxSharedDomainComplexCsrMatrix *a_phiq = nullptr;
    // Non-pencil physical overlap metric borrowed from full_descriptor_assembly.
    const PoissonAirboxSharedDomainComplexCsrMatrix *positive_tangent_mass = nullptr;
    std::uint64_t q_complex_dof_count = 0;
    std::uint64_t phi_dof_count = 0;
    const std::vector<double> *uniform_transverse_probe_q_y = nullptr;
    const std::vector<double> *uniform_transverse_probe_q_z = nullptr;
    const PoissonAirboxSharedDomainAssemblyResult *full_descriptor_assembly = nullptr;
    std::array<double, 3> k_rad_per_m{};
    double mu0_T_m_A = 0.0;
    const char *boundary_kind = nullptr;
    const char *gauge_policy = nullptr;
    bool perturbative_damping = false;
};

// Independently certify the exported GPU mode on the original phase-constrained
// MFEM descriptor. This post-processing neither factors nor solves a system.
struct FloquetDeviceModeCertificate {
    double magnetic_relative_residual = 0.0;
    double potential_relative_residual = 0.0;
    double scalar_phase_seam_relative_residual = 0.0;
    double tangent_frame_seam_relative_residual = 0.0;
    double cartesian_magnetic_seam_relative_residual = 0.0;
    double equilibrium_pair_relative_residual = 0.0;
    std::vector<std::complex<double>> cartesian_delta_m;
};

bool certify_floquet_device_mode(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    std::vector<std::complex<double>> &q_reduced, std::vector<std::complex<double>> &phi_reduced,
    std::complex<double> lambda, double tolerance, FloquetDeviceModeCertificate &out);

/*
 * Optional owner for one native frequency-window execution.  The object is
 * intentionally opaque here: PETSc matrices, KSP state and work vectors are
 * created and destroyed by the Floquet implementation.  It is never a
 * process-global cache and must not outlive the operator payload it borrows.
 */
struct FloquetSharedDomainSparseModalSolveContext {
    FloquetSharedDomainSparseModalSolveContext() noexcept;
    ~FloquetSharedDomainSparseModalSolveContext() noexcept;
    // Close the retained PETSc graph before publishing the outer window result.
    // False leaves the owner and process-finalization fence intact.
    bool close() noexcept;
    FloquetSharedDomainSparseModalSolveContext(
        const FloquetSharedDomainSparseModalSolveContext &) = delete;
    FloquetSharedDomainSparseModalSolveContext &operator=(
        const FloquetSharedDomainSparseModalSolveContext &) = delete;
    FloquetSharedDomainSparseModalSolveContext(
        FloquetSharedDomainSparseModalSolveContext &&) = delete;
    FloquetSharedDomainSparseModalSolveContext &operator=(
        FloquetSharedDomainSparseModalSolveContext &&) = delete;

    void *opaque = nullptr;
};

// The Floquet modal owner is the boundary between the phase-reduced Bloch
// operator and the ordinary SLEPc spectral adapter.  The spectral request is
// already realified by the caller; this owner only admits the finite-k,
// periodic, CPU contract and then executes the selected spectrum.  Keeping
// the admission here prevents a nonzero-k request from accidentally entering
// the k=0 Poisson branch or a GPU fallback.
// Private synchronous CPU fixture hook; no public C ABI or ProblemIR surface.
// Retained graph ownership keeps these buffers alive after quarantine.
struct FloquetPhiBackingStorageTestBuffers {
    std::vector<double> rhs;
    std::vector<double> solution;
};

struct FloquetPhiBackingStorageTestHarness {
    std::shared_ptr<FloquetPhiBackingStorageTestBuffers> storage;
    std::vector<unsigned char> rhs_before;
    std::vector<unsigned char> solution_before;
    std::size_t scalar_bytes = 0;
    bool factory_bound = false;
    bool before_snapshot_available = false;
    const char *reason = "production_phi_factory_not_bound";
};

FloquetPhiBackingStorageTestHarness *set_floquet_phi_backing_storage_test_harness(
    FloquetPhiBackingStorageTestHarness *harness) noexcept;
struct FloquetModalSolverAdmission {
    bool accepted = false;
    bool nonzero_k = false;
    bool dynamic_demag_k = false;
    bool frequency_window = false;
    const char *reason = "invalid_request";
};

FloquetModalSolverAdmission admit_floquet_modal_request(
    const ModalEigenRequest &request,
    const SLEPcTinyGyrotropicModalEigenRequest &spectral_request) noexcept;

FloquetModalSolverAdmission admit_floquet_modal_sparse_request(
    const ModalEigenRequest &request,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request) noexcept;

// Execute one selected spectrum/window through the existing SLEPc adapter
// after Floquet admission.  A rejected request is returned as a validation
// result and never reaches the generic or k=0 solver.
SLEPcTinyGyrotropicModalEigenResult solve_floquet_modal_spectrum(
    const ModalEigenRequest &request,
    const SLEPcTinyGyrotropicModalEigenRequest &spectral_request) noexcept;

SLEPcTinyGyrotropicModalEigenResult solve_floquet_modal_sparse_spectrum(
    const ModalEigenRequest &request,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request) noexcept;

/* Execute the native shared-domain phase-reduced operator.  This entry point
 * is kept separate from the legacy real CSR adapter so callers cannot
 * accidentally erase the complex phase or reintroduce a dense dynamic block.
 */
SLEPcTinyGyrotropicModalEigenResult
solve_floquet_shared_domain_sparse_modal_spectrum(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request) noexcept;

SLEPcTinyGyrotropicModalEigenResult
solve_floquet_shared_domain_sparse_modal_spectrum_reusing_context(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    const SLEPcSparseGyrotropicModalEigenRequest &spectral_request,
    FloquetSharedDomainSparseModalSolveContext *reuse_context) noexcept;

// Query complex negative Sylvester inertia n_-(H_f) via
// MUMPS symmetric indefinite LDL^T INFOG(12)/2 while sharing the reusable
// MUMPS METIS symbolic ordering owned by reuse_context. Set allow_jitter to
// false when either the exact endpoint or its factor is needed as a pole.
bool query_floquet_shared_domain_sylvester_inertia(
    const FloquetSharedDomainSparseModalOperator &operator_view,
    FrequencyDomainPhaseConvention phase_convention,
    double frequency_hz,
    FloquetSharedDomainSparseModalSolveContext *reuse_context,
    std::int64_t *out_n_neg_complex,
    std::uint64_t *out_symbolic_count = nullptr,
    std::uint64_t *out_numeric_count = nullptr,
    bool allow_jitter = true) noexcept;

const char *floquet_modal_solver_model() noexcept;

} // namespace fullmag::fem::frequency_domain
