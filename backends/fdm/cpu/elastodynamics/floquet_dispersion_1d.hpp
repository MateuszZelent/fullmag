#ifndef FULLMAG_FDM_FLOQUET_DISPERSION_1D_HPP
#define FULLMAG_FDM_FLOQUET_DISPERSION_1D_HPP

/*
 * floquet_dispersion_1d.hpp — Task 14 Congruently-Scaled FDM Spectral Solvers:
 *   1. 1D-in-z Virieux Staggered Floquet-Bloch Multilayer Eigensolver
 *      - CPU: oneMKL LAPACK zgeev (Fullmag::MklGnuThread, libgomp.so.1 ONLY)
 *      - GPU: NVIDIA cuSOLVER cusolverDnXgeev (CUDA_C_64F, NO silent CPU fallback)
 *   2. 3D Virieux Harmonic Balance Driven Frequency-Response Solver
 *      - CPU: oneMKL PARDISO mtype=13 (Fullmag::MklGnuThread)
 *      - GPU: NVIDIA cuDSS CUDSS_C_64F (measured pivots and certified SI residuals)
 */

#include "fullmag_fdm.h"

#include <complex>
#include <functional>
#include <cstdint>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {
namespace spectral {

using Complex = std::complex<double>;

/* Top-level C ABI implementation entrypoints (implemented in floquet_dispersion_1d.cpp) */
bool solve_floquet_1d_ext(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out);

bool solve_floquet_1d_v21(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out);

bool solve_floquet_1d_v22(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out);

bool solve_floquet_1d_piezo(
    const fullmag_fdm_floquet_1d_ext_desc_v1 &desc,
    const fullmag_fdm_floquet_1d_piezo_desc_v1 &piezo,
    fullmag_fdm_floquet_1d_ext_result_v1 &out,
    std::string &err_out);

bool solve_harmonic_balance_3d(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out, double *out_u_cell_re_im = nullptr, uint64_t u_double_count = 0,
    double *out_strain = nullptr, double *out_stress = nullptr, uint64_t tensor_double_count = 0);

bool solve_harmonic_balance_3d_v21(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out, double *out_u_cell_re_im = nullptr, uint64_t u_double_count = 0,
    double *out_strain = nullptr, double *out_stress = nullptr, uint64_t tensor_double_count = 0);

bool solve_harmonic_balance_3d_v22(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out, double *out_u_cell_re_im = nullptr, uint64_t u_double_count = 0,
    double *out_strain = nullptr, double *out_stress = nullptr, uint64_t tensor_double_count = 0);

bool solve_harmonic_balance_3d_piezo(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 &desc,
    const fullmag_fdm_piezo_desc_v1 &piezo,
    fullmag_fdm_harmonic_balance_3d_result_v1 &out,
    std::string &err_out,
    double *out_u_cell_re_im = nullptr, uint64_t u_double_count = 0,
    double *out_phi_e_re_im = nullptr, uint64_t phi_e_double_count = 0,
    double *out_strain = nullptr, double *out_stress = nullptr, uint64_t tensor_double_count = 0);

bool run_fdm_spectral_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out);

/* GPU backend hooks (implemented in gpu/cuda/elastodynamics/floquet_dispersion_1d.cu
 * when FULLMAG_HAS_CUDA == 1; fail-closed stubs in floquet_dispersion_1d.cpp otherwise). */
bool gpu_cusolver_zgeev_colmajor(
    int n,
    const std::vector<Complex> &a_colmajor,
    std::vector<Complex> &out_evals,
    std::vector<Complex> &out_vr_colmajor,
    std::string &err_out);

using HarmonicSolutionConsumer = std::function<bool(size_t frequency, size_t column, const Complex *solution)>;

bool gpu_cudss_harmonic_balance_sweep(
    int n,
    bool use_hermitian,
    const std::vector<int> &row_offsets,
    const std::vector<int> &col_indices,
    const std::vector<Complex> &l_vals,
    const std::vector<Complex> &b1_vals,
    const std::vector<Complex> &m2_vals,
    const std::vector<double> &w_scaled,
    const std::vector<Complex> &rhs_columns, size_t column_count,
    const HarmonicSolutionConsumer &consume,
    uint64_t &out_npivots_total,
    std::string &err_out);

} // namespace spectral
} // namespace fdm
} // namespace fullmag

#endif /* FULLMAG_FDM_FLOQUET_DISPERSION_1D_HPP */
