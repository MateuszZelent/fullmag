#pragma once

/*
 * GPU Complex cuDSS (CUDSS_C_64F) Shift-and-Invert Block-Ritz Eigensolver,
 * Lossless Hermitian cuDSS Sylvester Inertia, and Frequency-Sweep Driven Response
 * for Congruently-Scaled FEM Magnon-Polaron Pencils.
 *
 * Implements 04-implementacja-numeryczna-fem-cudss-mkl-mpi.md §3.4 & §4.1.5:
 *   - Exact algebraic Schur reduction of delta_v on GPU (factorized size N_aug = N_q + N_phi + N_u)
 *   - CUDSS_MTYPE_HERMITIAN + CUDSS_MVIEW_LOWER for lossless Hermitian pencils,
 *     CUDSS_MTYPE_GENERAL + CUDSS_MVIEW_FULL for damped/non-Hermitian pencils
 *   - Single CUDSS_PHASE_ANALYSIS reused across frequency sweeps with in-place CUDA kernel
 *     update_complex_impedance_csr_kernel and FULL CUDSS_PHASE_FACTORIZATION per omega_m
 *   - Explicit CUDSS_DATA_INFO == 0 and CUDSS_DATA_NPIVOTS == 0 verification
 *   - Safe asynchronous execution WITHOUT CUDA_LAUNCH_BLOCKING.
 */

#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.hpp"
#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.hpp"

#include <string>
#include <vector>

namespace fullmag::fem::magnon_polaron::gpu {

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED

/// Query lossless Hermitian Sylvester negative inertia nu_-(Z_tilde(omega)) on GPU via cuDSS
/// (CUDSS_C_64F, CUDSS_MTYPE_HERMITIAN, CUDSS_MVIEW_LOWER, CUDSS_DATA_NPIVOTS == 0).
/// STRICTLY FAIL-CLOSED for damped pencils (!pencil.lossless) or omega <= 0.
bool compute_lossless_sylvester_inertia_cudss(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_rad_s,
    int &out_nu_neg_herm,
    int &out_npivots,
    std::string &error,
    double *out_eval_omega_rad_s = nullptr, const ComplexCsrMatrix *static_test = nullptr);

/// Solve coupled magnon-polaron eigenproblem on GPU via complex cuDSS Shift-and-Invert
/// Block-Ritz subspace iteration with exact device-resident Schur elimination of delta_v.
bool solve_magnon_polaron_gpu_block_ritz(
    const CoupledMagnonPolaronPencil &pencil,
    const MagnonPolaronEigenOptions &opts,
    MagnonPolaronEigenResult &out_result,
    std::string &error);

/// Solve coupled magnon-polaron driven frequency response sweep on GPU via complex cuDSS
/// (CUDSS_C_64F): single CUDSS_PHASE_ANALYSIS + GPU kernel value update + full
/// CUDSS_PHASE_FACTORIZATION + CUDSS_PHASE_SOLVE per omega_m.
bool solve_magnon_polaron_driven_gpu_cudss(
    const CoupledMagnonPolaronPencil &pencil,
    const std::vector<double> &frequencies_hz,
    const std::vector<Complex> &f_q_drive,
    const std::vector<Complex> &f_u_drive,
    double residual_tol,
    MagnonPolaronDrivenResult &out_result,
    std::string &error, double *out_susceptibility = nullptr,
    const std::vector<Complex> *f_phi_drive_opt = nullptr);

#endif // FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_CUDSS_ENABLED

} // namespace fullmag::fem::magnon_polaron::gpu
