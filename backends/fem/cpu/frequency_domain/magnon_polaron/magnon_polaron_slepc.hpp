#pragma once

/*
 * CPU Multi-Window SLEPc EPS_GNHEP Eigensolver, Lossless Parallel MUMPS
 * Sylvester Inertia HBAR Mode Counting (ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0),
 * CPU Complex Driven Response (oneMKL PARDISO mtype=13 / MUMPS),
 * and Dense LAPACK Reference Oracle for Coupled FEM Magnon-Polaron Pencils.
 */

#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.hpp"

#include <cstdint>
#include <functional>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
#include <mpi.h>
#endif

namespace fullmag::fem {
struct Context;
}

namespace fullmag::fem::magnon_polaron {

/// Exact lossless Sylvester inertia query result from parallel MUMPS (04 §5.2.3).
struct SylvesterInertiaResult {
    bool valid = false;
    int64_t nu_neg_herm = 0;       // exact Hermitian negative eigenvalue count = n_neg_real / 2
    int64_t n_neg_real = 0;        // INFOG(12) on real-split R(Z_tilde)
    int64_t n_zero_real = 0;       // INFOG(28) on real-split R(Z_tilde)
    int icntl13 = 0;
    int icntl24 = 0;
    int icntl35 = 0;
    int infog1 = 0;
    int infog28 = 0;
    int mpi_size = 1;
    double evaluated_omega_rad_s = 0.0;
};

/// Options for SLEPc EPS_GNHEP single-window / multi-window eigensolve.
struct MagnonPolaronEigenOptions {
    int requested_mode_count = 6;
    double target_omega_rad_s = kTwoPi * 5.0e9;
    bool lowest_positive = false;
    int certified_static_null_dim = -1; // supplied by the Lowest static-energy certificate
    bool use_frequency_window = false;
    double omega_min_rad_s = 0.0;
    double omega_max_rad_s = 0.0;
    bool use_sylvester_inertia = false;
    int max_modes_per_window = 12;
    double modal_residual_tol = 1.0e-8;
    int max_slepc_iterations = 500;
    double slepc_tol = 1.0e-11;
};

/// Result of SLEPc / HBAR multi-window coupled eigensolve.
struct MagnonPolaronEigenResult {
    bool ok = false;
    std::string solver_family; // "slepc_eps_gnhep" or "cudss_complex_block_ritz"
    std::vector<UnscaledModeCertification> modes;
    int complete_finite_dimension = -1;
    int sylvester_total_modes = -1;
    int window_count = 1;
    SylvesterInertiaResult min_inertia{};
    SylvesterInertiaResult max_inertia{};
    int static_hessian_null_dim = -1;
    bool base_inertia_matches_kernel = false;
    int mpi_size = 1;
    int cudss_npivots = -2;  // -2 unused, -1 unavailable, otherwise measured.
};

/// Options for coupled driven frequency response sweep.
struct MagnonPolaronDrivenResult {
    bool ok = false;
    std::string solver_family;
    std::vector<UnscaledDrivenResponsePoint> points;
    double max_block_residual = 0.0;
    int cudss_npivots = -2;  // -2 unused, -1 unavailable, otherwise measured.
};

#if FULLMAG_HAS_MFEM_STACK

struct LowestDenseOps {
    using Matrix = std::vector<Complex>;
    const char *family;
    std::function<bool(int, int, const Matrix &, Matrix &, std::string &)> solve;
    std::function<bool(int, const Matrix &, Matrix &, Matrix &, std::string &)> eig;
    std::function<bool(int, const Matrix &, const Matrix &, Matrix &, std::string &)> gemm;
};
bool solve_complete_lowest(const CoupledMagnonPolaronPencil &, const MagnonPolaronEigenOptions &,
                           const LowestDenseOps &, MagnonPolaronEigenResult &, std::string &);

using LowestInertiaQuery = std::function<bool(double, const ComplexCsrMatrix *, int &, double &, std::string &)>;
using LowestWindowSolve = std::function<bool(const MagnonPolaronEigenOptions &, MagnonPolaronEigenResult &, std::string &)>;
using LowestFullSolve = std::function<bool(const CoupledMagnonPolaronPencil &, const MagnonPolaronEigenOptions &,
                                           MagnonPolaronEigenResult &, std::string &)>;
bool solve_magnon_polaron_lowest(const CoupledMagnonPolaronPencil &, const MagnonPolaronEigenOptions &,
                                 const LowestInertiaQuery &, const LowestWindowSolve &, const LowestFullSolve &,
                                 MagnonPolaronEigenResult &, std::string &);

/// Query exact lossless Hermitian Sylvester inertia nu_-(Z_tilde(omega)) using
/// parallel MpiMumpsElasticSolver with ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0.
/// STRICTLY FAIL-CLOSED for damped pencils (!pencil.lossless) or omega <= 0!
bool compute_lossless_sylvester_inertia_mumps(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_rad_s,
#if defined(MFEM_USE_MPI)
    MPI_Comm comm,
#endif
    SylvesterInertiaResult &out_result,
    std::string &error, const ComplexCsrMatrix *static_test = nullptr);

/// Verify exact kernel dimension d_null of the full static Hessian H_stat
/// (including K_uu^rot) using parallel MUMPS null-pivot detection (ICNTL(24)=1)
/// or small-model symmetric eigendecomposition.
bool compute_static_hessian_kernel_dim(
    const CoupledMagnonPolaronPencil &pencil,
#if defined(MFEM_USE_MPI)
    MPI_Comm comm,
#endif
    int &out_null_dim_herm,
    std::string &error,
    bool force_mumps = false);

/// Solve a single target/window with two-matrix SLEPc EPS_GNHEP
/// (EPSKRYLOVSCHUR + STSINVERT + STSetShift + EPSSetTarget + EPS_TARGET_MAGNITUDE)
/// using exact algebraic Schur elimination of delta_v inside PCSHELL (size N_aug).
bool solve_magnon_polaron_slepc_single_window(
    const CoupledMagnonPolaronPencil &pencil,
    double target_omega_rad_s,
    int requested_physical_modes,
    double modal_residual_tol,
    double slepc_tol,
    int max_iters,
    std::vector<UnscaledModeCertification> &out_modes,
    std::string &error);

/// Multi-window SLEPc EPS_GNHEP driver with optional lossless HBAR Sylvester inertia
/// window partitioning on MPI_Comm (np = 1, 2, 4, ...).
bool solve_magnon_polaron_slepc(
    const CoupledMagnonPolaronPencil &pencil,
    const MagnonPolaronEigenOptions &opts,
#if defined(MFEM_USE_MPI)
    MPI_Comm comm,
#endif
    MagnonPolaronEigenResult &out_result,
    std::string &error);

/// Solve coupled driven frequency response Z_tilde(omega_m) x_tilde = b_tilde on CPU
/// using Intel oneMKL PARDISO (mtype=13, iparm[23]=10) or parallel MUMPS.
bool solve_magnon_polaron_driven_cpu(
    const CoupledMagnonPolaronPencil &pencil,
    const std::vector<double> &frequencies_hz,
    const std::vector<Complex> &f_q_drive,
    const std::vector<Complex> &f_u_drive,
    double residual_tol,
    MagnonPolaronDrivenResult &out_result,
    std::string &error, double *out_susceptibility = nullptr,
    const std::vector<Complex> *f_phi_drive_opt = nullptr);

/// Small-model dense LAPACK reference eigensolver (for certifying HBAR Sylvester inertia
/// counts and frequencies on small verification models with zero duplicates / zero omissions).
bool solve_magnon_polaron_dense_reference(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_min_rad_s,
    double omega_max_rad_s,
    std::vector<UnscaledModeCertification> &out_modes,
    std::string &error);

/// High-level runtime entrypoint wired to fullmag_fem_solve_coupled_magnon_polaron_v1 / _ext_v1 / _v21_v1.
bool execute_coupled_magnon_polaron_api(
    fullmag::fem::Context &ctx,
    const fullmag_fem_magnon_polaron_desc_v1 &desc,
    uint64_t u0_value_count,
    const std::array<Complex, 3> &h_rf_a_m,
    double omega_min_rad_s,
    double omega_max_rad_s,
    bool include_damping,
    bool use_gpu,
    bool use_sylvester_inertia,
    uint32_t periodic_axis_mask,
    fullmag_fem_magnon_polaron_result_v1 &out,
    double *out_absorbed_power_w,
    double *out_mean_delta_u_re_im,
    double *out_disp_amplitude_m,
    uint32_t *out_mode_count_found,
    double *out_strain, double *out_stress, uint64_t tensor_capacity,
    std::string &error, int32_t *out_max_cudss_pivots = nullptr,
    uint32_t *out_branch_ids = nullptr, double *out_tracking_omega_ref_rad_s = nullptr,
    double *out_susceptibility = nullptr,
    const fullmag_fem_mechanics_v21_ext_v1 *v21 = nullptr,
    const fullmag_fem_mechanics_v22_ext_v1 *v22 = nullptr,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo = nullptr,
    double *out_phi_e_re_im = nullptr,
    uint64_t phi_e_capacity = 0u,
    const fullmag_fem_dispersive_nep_options_v1 *dispersive_nep_options = nullptr,
    fullmag_fem_dispersive_nep_certificate_v1 *dispersive_nep_certificate = nullptr);

/// Run Task 13 kernel & physics verification probes returning JSON.
bool run_fem_magnon_polaron_probe_json(
    const char *case_name,
    std::string &out_json,
    std::string &error);

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem::magnon_polaron
