#include "cpu/frequency_domain/dispersive_nep/dispersive_nep.hpp"
#include "cpu/frequency_domain/dispersive_nep/frequency_window.hpp"

#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <limits>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem::magnon_polaron::dispersive_nep {
namespace {

using Complex = magnon_polaron::Complex;

constexpr double kMinRelativePoleSeparation = 1.0e-10;
constexpr int kMaxPoleCertificateDofs = 4096;
constexpr double kMaxRelativeEquilibriumTorque = 1.0e-6;

bool poll_interruption(const Options &options, const char *stage, std::string &error)
{
    if (!options.interrupted || !options.interrupted()) return false;
    error = std::string("dispersive NEP interrupted ") + stage;
    return true;
}

double vector_norm(const std::vector<Complex> &values)
{
    long double sum = 0.0L;
    for (const Complex &value : values) {
        sum += static_cast<long double>(std::norm(value));
    }
    return std::sqrt(static_cast<double>(sum));
}

bool finite_complex(Complex value)
{
    return std::isfinite(value.real()) && std::isfinite(value.imag());
}

bool is_zero_pivot_factorization_failure(const std::string &error)
{
    // PARDISO phase 22 error -4 reports a zero pivot/numerical factorization
    // failure. Other errors (memory, bad CSR, runtime faults) remain fatal.
    return error.find("phase 22 (factorize) failed with error=-4") != std::string::npos;
}

bool validate_dynamic_demag_blocks(const CoupledMagnonPolaronPencil &pencil, std::string &error)
{
    if (pencil.n_phi == 0) return true;
    const int n_q = pencil.n_q;
    const int n_phi = pencil.n_phi;
    if (n_phi != pencil.n_phi_demag ||
        pencil.P_phi.n_rows != n_phi || pencil.P_phi.n_cols != n_phi ||
        pencil.A_phiq.n_rows != n_phi || pencil.A_phiq.n_cols != n_q ||
        pencil.A_qphi.n_rows != n_q || pencil.A_qphi.n_cols != n_phi) {
        error = "dispersive NEP dynamic demagnetization blocks have inconsistent dimensions";
        return false;
    }

    const double hermitian_error = pencil.P_phi.hermitian_rel_error();
    if (!std::isfinite(hermitian_error) || hermitian_error > 1.0e-10) {
        error = "dispersive NEP dynamic Poisson block is not Hermitian in the original complex system";
        return false;
    }

    // Validate A_qphi = -mu0 * A_phiq^H using sparse accumulation. This keeps
    // the check proportional to the assembled nonzeros rather than allocating
    // a dense q-by-phi comparison matrix.
    const ComplexCsrMatrix adjoint = pencil.A_phiq.adjoint();
    ComplexCsrBuilder reciprocity_builder(n_q, n_phi);
    reciprocity_builder.reserve(static_cast<size_t>(pencil.A_qphi.nnz() + adjoint.nnz()));
    for (int row = 0; row < n_q; ++row) {
        for (int offset = pencil.A_qphi.row_offsets[static_cast<size_t>(row)];
             offset < pencil.A_qphi.row_offsets[static_cast<size_t>(row + 1)]; ++offset) {
            reciprocity_builder.add(
                row,
                pencil.A_qphi.col_indices[static_cast<size_t>(offset)],
                pencil.A_qphi.values[static_cast<size_t>(offset)]);
        }
        for (int offset = adjoint.row_offsets[static_cast<size_t>(row)];
             offset < adjoint.row_offsets[static_cast<size_t>(row + 1)]; ++offset) {
            reciprocity_builder.add(
                row,
                adjoint.col_indices[static_cast<size_t>(offset)],
                magnon_polaron::kMu0 * adjoint.values[static_cast<size_t>(offset)]);
        }
    }
    const ComplexCsrMatrix reciprocity_residual = reciprocity_builder.finalize(true);
    const double reciprocity_scale = pencil.A_qphi.frobenius_norm() +
        magnon_polaron::kMu0 * pencil.A_phiq.frobenius_norm() + 1.0e-300;
    const double reciprocity_error = reciprocity_residual.frobenius_norm() / reciprocity_scale;
    if (!std::isfinite(reciprocity_error) || reciprocity_error > 1.0e-10) {
        error = "dispersive NEP magnetostatic coupling is not reciprocal in the original complex system";
        return false;
    }
    return true;
}

ComplexCsrMatrix linear_combination(
    const ComplexCsrMatrix &a,
    Complex scale_a,
    const ComplexCsrMatrix &b,
    Complex scale_b,
    const ComplexCsrMatrix &c,
    Complex scale_c)
{
    if (a.n_rows <= 0 || a.n_rows != a.n_cols ||
        b.n_rows != a.n_rows || b.n_cols != a.n_cols ||
        c.n_rows != a.n_rows || c.n_cols != a.n_cols) {
        return {};
    }
    ComplexCsrBuilder builder(a.n_rows, a.n_cols);
    builder.reserve(static_cast<size_t>(a.nnz() + b.nnz() + c.nnz()));
    const auto append = [&](const ComplexCsrMatrix &matrix, Complex scale) {
        if (scale == Complex{}) return;
        for (int row = 0; row < matrix.n_rows; ++row) {
            for (int offset = matrix.row_offsets[static_cast<size_t>(row)];
                 offset < matrix.row_offsets[static_cast<size_t>(row + 1)]; ++offset) {
                builder.add(row, matrix.col_indices[static_cast<size_t>(offset)],
                            scale * matrix.values[static_cast<size_t>(offset)]);
            }
        }
    };
    append(a, scale_a);
    append(b, scale_b);
    append(c, scale_c);
    return builder.finalize(true);
}

bool to_mkl_complex_csr(
    const ComplexCsrMatrix &matrix,
    std::vector<int64_t> &row_offsets,
    std::vector<int64_t> &columns,
    std::vector<double> &values,
    std::string &error)
{
    error.clear();
    if (matrix.n_rows <= 0 || matrix.n_rows != matrix.n_cols ||
        matrix.row_offsets.size() != static_cast<size_t>(matrix.n_rows + 1) ||
        matrix.col_indices.size() != matrix.values.size()) {
        error = "dispersive NEP sparse solve received an invalid square CSR matrix";
        return false;
    }

    row_offsets.assign(static_cast<size_t>(matrix.n_rows + 1), 0);
    columns.clear();
    values.clear();
    columns.reserve(static_cast<size_t>(matrix.nnz() + matrix.n_rows));
    values.reserve(2u * static_cast<size_t>(matrix.nnz() + matrix.n_rows));
    for (int row = 0; row < matrix.n_rows; ++row) {
        row_offsets[static_cast<size_t>(row)] = static_cast<int64_t>(columns.size());
        bool has_diagonal = false;
        for (int offset = matrix.row_offsets[static_cast<size_t>(row)];
             offset < matrix.row_offsets[static_cast<size_t>(row + 1)]; ++offset) {
            const int column = matrix.col_indices[static_cast<size_t>(offset)];
            if (column < 0 || column >= matrix.n_cols) {
                error = "dispersive NEP CSR column index is outside the matrix";
                return false;
            }
            if (!has_diagonal && column > row) {
                columns.push_back(row);
                values.push_back(0.0);
                values.push_back(0.0);
                has_diagonal = true;
            }
            if (column == row) has_diagonal = true;
            columns.push_back(column);
            values.push_back(matrix.values[static_cast<size_t>(offset)].real());
            values.push_back(matrix.values[static_cast<size_t>(offset)].imag());
        }
        if (!has_diagonal) {
            columns.push_back(row);
            values.push_back(0.0);
            values.push_back(0.0);
        }
    }
    row_offsets[static_cast<size_t>(matrix.n_rows)] = static_cast<int64_t>(columns.size());
    return true;
}

class SparseComplexFactor {
public:
    bool factorize(const ComplexCsrMatrix &matrix, std::string &error)
    {
        std::vector<int64_t> ia;
        std::vector<int64_t> ja;
        std::vector<double> values;
        if (!to_mkl_complex_csr(matrix, ia, ja, values, error)) return false;
        return solver_.factorize_csr(
            matrix.n_rows,
            13,
            fullmag::fem::parse_fem_mkl_ooc_mode_env(),
            ia,
            ja,
            values,
            error);
    }

    bool solve(const std::vector<Complex> &rhs, std::vector<Complex> &solution, std::string &error)
    {
        if (!solver_.is_factorized() || rhs.size() != static_cast<size_t>(solver_.n())) {
            error = "dispersive NEP sparse solve dimension/factorization mismatch";
            return false;
        }
        std::vector<double> rhs_interleaved(2u * rhs.size());
        std::vector<double> solution_interleaved(2u * rhs.size(), 0.0);
        for (size_t i = 0; i < rhs.size(); ++i) {
            rhs_interleaved[2u * i] = rhs[i].real();
            rhs_interleaved[2u * i + 1u] = rhs[i].imag();
        }
        if (!solver_.solve_csr(rhs_interleaved.data(), solution_interleaved.data(), error)) return false;
        solution.resize(rhs.size());
        for (size_t i = 0; i < rhs.size(); ++i) {
            solution[i] = Complex(solution_interleaved[2u * i], solution_interleaved[2u * i + 1u]);
        }
        return true;
    }

private:
    fullmag::fem::CpuMklPardisoSolver solver_;
};

class PoissonFactorCache {
public:
    bool solve(
        const ComplexCsrMatrix &matrix,
        const std::vector<Complex> &rhs,
        std::vector<Complex> &solution,
        std::string &error)
    {
        if (matrix_ != nullptr && matrix_ != &matrix) {
            error = "dispersive NEP Poisson factor cache was reused for a different matrix";
            return false;
        }
        if (matrix_ == nullptr) {
            if (!factor_.factorize(matrix, error)) return false;
            matrix_ = &matrix;
            ++factorization_count_;
        }
        return factor_.solve(rhs, solution, error);
    }

    uint32_t factorization_count() const noexcept { return factorization_count_; }

private:
    SparseComplexFactor factor_;
    const ComplexCsrMatrix *matrix_ = nullptr;
    uint32_t factorization_count_ = 0u;
};

bool verify_sparse_solver_available(std::string &error)
{
    SparseComplexFactor factor;
    const ComplexCsrMatrix identity{
        1, 1, {0, 1}, {0}, {{1.0, 0.0}}};
    if (!factor.factorize(identity, error)) {
        error = "dispersive NEP requires oneMKL PARDISO for original Schur certification: " + error;
        return false;
    }
    std::vector<Complex> solution;
    if (!factor.solve({Complex{1.0, 0.0}}, solution, error) || solution.size() != 1u ||
        std::abs(solution[0] - Complex{1.0, 0.0}) > 1.0e-12) {
        error = "dispersive NEP oneMKL PARDISO availability probe failed: " + error;
        return false;
    }
    return true;
}

bool coefficients_are_real(const CoupledMagnonPolaronPencil &pencil)
{
    const std::array<const ComplexCsrMatrix *, 25> matrices{{
        &pencil.A_qq, &pencil.G_qq, &pencil.D_qq, &pencil.A_qu, &pencil.A_uq,
        &pencil.D_qu_barnett, &pencil.D_uq_barnett,
        &pencil.K_uu, &pencil.D_uu, &pencil.M_uu, &pencil.A_qphi, &pencil.A_phiq,
        &pencil.P_phi, &pencil.A_uphi, &pencil.A_phiu, &pencil.C_pp,
        &pencil.A_qq_s, &pencil.B_qq_s, &pencil.A_qphi_s, &pencil.A_phiq_s,
        &pencil.P_phi_s, &pencil.A_qu_s, &pencil.A_uq_s,
        &pencil.K_uu_s, &pencil.M_uu_s,
    }};
    double scale = 1.0;
    double max_imag = 0.0;
    for (const ComplexCsrMatrix *matrix : matrices) {
        if (matrix == nullptr) continue;
        for (const Complex &value : matrix->values) {
            scale = std::max(scale, std::abs(value));
            max_imag = std::max(max_imag, std::abs(value.imag()));
        }
    }
    return max_imag <= 1.0e-12 * scale;
}

double upper_norm_from_sum_squares(long double sum_squares, size_t accumulation_terms)
{
    if (!(sum_squares >= 0.0L) || !std::isfinite(sum_squares)) {
        return std::numeric_limits<double>::infinity();
    }
    const long double norm = std::sqrt(sum_squares);
    if (!std::isfinite(norm)) return std::numeric_limits<double>::infinity();
    if (norm == 0.0L) return 0.0;
    const long double eps = std::numeric_limits<double>::epsilon();
    const long double guard =
        1.0L + 16.0L * static_cast<long double>(accumulation_terms + 1u) * eps;
    const double rounded = static_cast<double>(norm * guard);
    return std::nextafter(rounded, std::numeric_limits<double>::infinity());
}

double upper_frobenius_norm(const ComplexCsrMatrix &matrix)
{
    long double sum_squares = 0.0L;
    for (const Complex &value : matrix.values) {
        if (!finite_complex(value)) return std::numeric_limits<double>::infinity();
        sum_squares += static_cast<long double>(value.real()) * value.real() +
                       static_cast<long double>(value.imag()) * value.imag();
    }
    return upper_norm_from_sum_squares(sum_squares, matrix.values.size());
}

double relative_acoustic_pole_separation(
    SparseComplexFactor &zu_factor,
    const ComplexCsrMatrix &zu,
    int n,
    const Options &options,
    std::string &error)
{
    // Verify every inverse column while retaining only one RHS/solution at a
    // time. Above the work cap this check is incomplete, so no pole certificate
    // is issued and the candidate will fail the pole-separation gate.
    if (n <= 0 || n > kMaxPoleCertificateDofs || zu.n_rows != n || zu.n_cols != n) return 0.0;
    const double zu_norm_upper = upper_frobenius_norm(zu);
    if (!(zu_norm_upper > 0.0) || !std::isfinite(zu_norm_upper)) return 0.0;

    long double inverse_sum_squares = 0.0L;
    long double residual_sum_squares = 0.0L;
    std::vector<Complex> rhs(static_cast<size_t>(n), Complex{});
    std::vector<Complex> inverse_column;
    std::vector<Complex> product;
    for (int column = 0; column < n; ++column) {
        if (poll_interruption(options, "during acoustic-pole certification", error)) return 0.0;
        std::fill(rhs.begin(), rhs.end(), Complex{});
        rhs[static_cast<size_t>(column)] = Complex{1.0, 0.0};
        if (!zu_factor.solve(rhs, inverse_column, error)) return 0.0;
        if (poll_interruption(options, "during acoustic-pole certification", error)) return 0.0;
        if (inverse_column.size() != static_cast<size_t>(n)) {
            error = "dispersive NEP acoustic-pole solve returned a malformed inverse column";
            return 0.0;
        }
        for (const Complex &value : inverse_column) {
            if (!finite_complex(value)) return 0.0;
            inverse_sum_squares += static_cast<long double>(value.real()) * value.real() +
                                   static_cast<long double>(value.imag()) * value.imag();
        }

        zu.spmv(inverse_column, product);
        if (product.size() != static_cast<size_t>(n)) return 0.0;
        for (int row = 0; row < n; ++row) {
            Complex residual = -product[static_cast<size_t>(row)];
            if (row == column) residual += Complex{1.0, 0.0};
            if (!finite_complex(residual)) return 0.0;
            residual_sum_squares += static_cast<long double>(residual.real()) * residual.real() +
                                    static_cast<long double>(residual.imag()) * residual.imag();
        }
    }

    const double inverse_norm_upper = upper_norm_from_sum_squares(
        inverse_sum_squares, static_cast<size_t>(n) * static_cast<size_t>(n));
    const double residual_norm_upper = upper_norm_from_sum_squares(
        residual_sum_squares, static_cast<size_t>(n) * static_cast<size_t>(n));
    if (!(inverse_norm_upper > 0.0) || !std::isfinite(inverse_norm_upper) ||
        !std::isfinite(residual_norm_upper)) {
        return 0.0;
    }

    const long double eps = std::numeric_limits<double>::epsilon();
    // Complex sparse dot products, accumulation and subtraction of I are
    // rounded in double precision. This deliberately loose gamma bound covers
    // up to n complex products per row; || |Z_u| |B| ||_F is bounded by the
    // Frobenius product ||Z_u||_F ||B||_F.
    const long double raw_dot_gamma = 64.0L * (static_cast<long double>(n) + 1.0L) * eps;
    if (!(raw_dot_gamma < 1.0L)) return 0.0;
    const long double dot_gamma = raw_dot_gamma / (1.0L - raw_dot_gamma);
    const long double norm_product_upper =
        static_cast<long double>(zu_norm_upper) * inverse_norm_upper;
    if (!std::isfinite(norm_product_upper)) return 0.0;
    const long double residual_error_guard =
        dot_gamma * norm_product_upper +
        8.0L * eps * (std::sqrt(static_cast<long double>(n)) + norm_product_upper);
    const long double residual_upper =
        static_cast<long double>(residual_norm_upper) + residual_error_guard;
    if (!(residual_upper < 1.0L) || !std::isfinite(residual_upper)) return 0.0;

    // If R = I - Z_u B and ||R|| < 1, then
    // Z_u^-1 = B (I - R)^-1 and sigma_min(Z_u) >= (1 - ||R||)/||B||.
    // Divide by an upper bound for ||Z_u||_F to obtain the relative distance.
    const long double numerator_lower = std::nextafter(1.0L - residual_upper, 0.0L);
    const long double denominator_upper = norm_product_upper;
    if (!(numerator_lower > 0.0L) || !(denominator_upper > 0.0L) || !std::isfinite(denominator_upper)) return 0.0;
    const long double lower_bound = numerator_lower / denominator_upper;
    const double rounded = static_cast<double>(lower_bound);
    return std::max(0.0, std::nextafter(rounded, 0.0));
}

bool certify_original_schur_operator(
    const CoupledMagnonPolaronPencil &pencil,
    const Options &options,
    const UnscaledModeCertification &mode,
    PoissonFactorCache &poisson_factor_cache,
    ModeCertificate &certificate,
    std::string &error)
{
    error.clear();
    const int n_q = pencil.n_q;
    const int n_u = pencil.n_u;
    const int n_phi = pencil.n_phi;
    if (n_q <= 0 || n_u <= 0 || pencil.n_p != 0 || pencil.n_phi_e != 0 ||
        static_cast<int>(mode.q.size()) != n_q || static_cast<int>(mode.u.size()) != n_u ||
        !(pencil.scales.omega_ref_rad_s > 0.0) || !(pencil.scales.u_ref_m > 0.0)) {
        error = "dispersive NEP Schur certification requires q/u modes, P1 displacement, and no pressure or piezo DOFs";
        return false;
    }

    const Complex lambda = Complex{0.0, 1.0} * mode.omega_rad_s;
    const Complex sigma = lambda / pencil.scales.omega_ref_rad_s;
    if (!finite_complex(lambda) || !finite_complex(sigma)) {
        error = "dispersive NEP candidate has a nonfinite scaled frequency";
        return false;
    }

    const ComplexCsrMatrix zu_scaled = linear_combination(
        pencil.K_uu_s, {1.0, 0.0},
        pencil.D_uu_s, sigma,
        pencil.M_uu_s, sigma * sigma);
    const ComplexCsrMatrix zu_original = linear_combination(
        pencil.K_uu, {1.0, 0.0},
        pencil.D_uu, lambda,
        pencil.M_uu, lambda * lambda);
    if (zu_scaled.n_rows != n_u || zu_scaled.n_cols != n_u || zu_scaled.nnz() == 0 ||
        zu_original.n_rows != n_u || zu_original.n_cols != n_u || zu_original.nnz() == 0) {
        error = "dispersive NEP mechanical impedance Z_u(omega) is empty or malformed";
        return false;
    }
    SparseComplexFactor zu_factor;
    if (!zu_factor.factorize(zu_scaled, error)) return false;

    std::vector<Complex> q = mode.q;
    std::vector<Complex> rhs_u_scaled;
    pencil.A_uq_s.spmv(q, rhs_u_scaled);
    if (pencil.D_uq_barnett_s.nnz() > 0) {
        pencil.D_uq_barnett_s.spmv_add(q, rhs_u_scaled, sigma);
    }

    std::vector<Complex> rhs_u_original;
    pencil.A_uq.spmv(q, rhs_u_original);
    if (pencil.D_uq_barnett.nnz() > 0) {
        pencil.D_uq_barnett.spmv_add(q, rhs_u_original, lambda);
    }
    std::vector<Complex> zu_u;
    zu_original.spmv(mode.u, zu_u);
    std::vector<Complex> acoustic_residual(static_cast<size_t>(n_u));
    for (int i = 0; i < n_u; ++i) {
        acoustic_residual[static_cast<size_t>(i)] =
            zu_u[static_cast<size_t>(i)] + rhs_u_original[static_cast<size_t>(i)];
    }
    const double lambda_abs = std::abs(lambda);
    const double elastic_scale = pencil.K_uu.frobenius_norm() +
        lambda_abs * pencil.D_uu.frobenius_norm() +
        std::norm(lambda) * pencil.M_uu.frobenius_norm();
    const double coupling_scale = pencil.A_uq.frobenius_norm() +
        lambda_abs * pencil.D_uq_barnett.frobenius_norm();
    // Normalize by the norms of the operator blocks and mode vectors. On a
    // symmetry-decoupled magnetic mode the acoustic right-hand side cancels,
    // so using its computed norm would measure roundoff against roundoff.
    const double acoustic_denominator = elastic_scale * vector_norm(mode.u) +
        coupling_scale * vector_norm(q) + 1.0e-300;
    certificate.acoustic_backward_error = vector_norm(acoustic_residual) / acoustic_denominator;

    std::vector<Complex> x_scaled;
    if (!zu_factor.solve(rhs_u_scaled, x_scaled, error)) return false;
    std::vector<Complex> x_original(x_scaled.size());
    for (size_t i = 0; i < x_scaled.size(); ++i) {
        x_original[i] = pencil.scales.u_ref_m * x_scaled[i];
    }
    certificate.pole_separation = relative_acoustic_pole_separation(
        zu_factor, zu_scaled, n_u, options, error);
    if (!error.empty()) return false;

    std::vector<Complex> phi;
    if (n_phi > 0) {
        if (pencil.P_phi_s.n_rows != n_phi || pencil.P_phi_s.n_cols != n_phi ||
            pencil.A_phiq_s.n_rows != n_phi ||
            pencil.A_phiq_s.n_cols != n_q || pencil.A_qphi_s.n_rows != n_q ||
            pencil.A_qphi_s.n_cols != n_phi) {
            error = "dispersive NEP magnetic Poisson Schur blocks have inconsistent dimensions";
            return false;
        }
        std::vector<Complex> rhs_phi;
        pencil.A_phiq_s.spmv(q, rhs_phi);
        for (Complex &value : rhs_phi) value = -value;
        if (!poisson_factor_cache.solve(pencil.P_phi_s, rhs_phi, phi, error)) return false;
        for (Complex &value : phi) value *= pencil.scales.phi_ref_a;

        // Independently certify the reconstructed potential against the
        // original, unscaled P1 Poisson equation used by the complex Schur.
        // The certificate ABI's existing max_block_residual also includes the
        // descriptor phi block residual; this remains a separately gated NEP
        // reconstruction check without changing the v1 ABI layout.
        std::vector<Complex> p_phi_phi;
        std::vector<Complex> a_phi_q;
        pencil.P_phi.spmv(phi, p_phi_phi);
        pencil.A_phiq.spmv(q, a_phi_q);
        std::vector<Complex> potential_residual(static_cast<size_t>(n_phi));
        for (int i = 0; i < n_phi; ++i) {
            potential_residual[static_cast<size_t>(i)] =
                p_phi_phi[static_cast<size_t>(i)] + a_phi_q[static_cast<size_t>(i)];
        }
        const double potential_scale = pencil.P_phi.frobenius_norm() * vector_norm(phi) +
            pencil.A_phiq.frobenius_norm() * vector_norm(q) + 1.0e-300;
        certificate.potential_backward_error = vector_norm(potential_residual) / potential_scale;
    }

    std::vector<Complex> z_m;
    std::vector<Complex> a_qq_q;
    std::vector<Complex> g_qq_q;
    std::vector<Complex> d_qq_q;
    pencil.A_qq.spmv(q, a_qq_q);
    pencil.G_qq.spmv(q, g_qq_q);
    pencil.D_qq.spmv(q, d_qq_q);
    z_m.resize(static_cast<size_t>(n_q));
    for (int i = 0; i < n_q; ++i) {
        z_m[static_cast<size_t>(i)] = a_qq_q[static_cast<size_t>(i)] +
            lambda * g_qq_q[static_cast<size_t>(i)] + lambda * d_qq_q[static_cast<size_t>(i)];
    }
    std::vector<Complex> a_qphi_phi(static_cast<size_t>(n_q), Complex{});
    if (n_phi > 0) {
        pencil.A_qphi.spmv(phi, a_qphi_phi);
        for (int i = 0; i < n_q; ++i) z_m[static_cast<size_t>(i)] += a_qphi_phi[static_cast<size_t>(i)];
    }
    std::vector<Complex> coupling_x;
    std::vector<Complex> a_qu_x;
    std::vector<Complex> d_qu_x;
    pencil.A_qu.spmv(x_original, a_qu_x);
    pencil.D_qu_barnett.spmv(x_original, d_qu_x);
    coupling_x.resize(static_cast<size_t>(n_q));
    for (int i = 0; i < n_q; ++i) {
        coupling_x[static_cast<size_t>(i)] = a_qu_x[static_cast<size_t>(i)] +
            lambda * d_qu_x[static_cast<size_t>(i)];
    }
    std::vector<Complex> schur_residual(static_cast<size_t>(n_q));
    for (int i = 0; i < n_q; ++i) {
        schur_residual[static_cast<size_t>(i)] = z_m[static_cast<size_t>(i)] - coupling_x[static_cast<size_t>(i)];
    }
    const double schur_denominator = vector_norm(a_qq_q) +
        std::abs(lambda) * vector_norm(g_qq_q) +
        std::abs(lambda) * vector_norm(d_qq_q) + vector_norm(a_qphi_phi) +
        vector_norm(a_qu_x) + std::abs(lambda) * vector_norm(d_qu_x) + 1.0e-300;
    certificate.backward_error = vector_norm(schur_residual) / schur_denominator;

    const double mechanical_energy = mode.e_pot_mech_j + mode.e_kin_mech_j;
    const double total_energy = mode.e_mag_j + mechanical_energy;
    certificate.magnetic_participation = total_energy > 0.0
        ? std::clamp(mode.e_mag_j / total_energy, 0.0, 1.0)
        : 0.0;
    return std::isfinite(certificate.backward_error) &&
           std::isfinite(certificate.acoustic_backward_error) &&
           std::isfinite(certificate.potential_backward_error) &&
           std::isfinite(certificate.pole_separation) &&
           std::isfinite(certificate.magnetic_participation);
}

} // namespace

bool run_poisson_factor_reuse_probe(
    uint32_t &candidate_count,
    uint32_t &factorization_count,
    double &max_potential_backward_error,
    std::string &error)
{
    candidate_count = 0u;
    factorization_count = 0u;
    max_potential_backward_error = 0.0;
    error.clear();

    const auto scalar = [](Complex value) {
        ComplexCsrBuilder builder(1, 1);
        builder.add(0, 0, value);
        return builder.finalize(true);
    };
    CoupledMagnonPolaronPencil pencil;
    pencil.n_q = 1;
    pencil.n_u = 1;
    pencil.n_phi = 1;
    pencil.n_phi_demag = 1;
    pencil.scales.omega_ref_rad_s = 1.0;
    pencil.scales.u_ref_m = 1.0;
    pencil.scales.e_scale_j = 1.0;

    const double mu0 = magnon_polaron::kMu0;
    pencil.scales.phi_ref_a = 1.0 / std::sqrt(mu0);
    pencil.A_qq = scalar({-mu0, 0.0});
    pencil.G_qq = scalar({0.0, 0.0});
    pencil.D_qq = scalar({0.0, 0.0});
    pencil.A_qu = scalar({0.0, 0.0});
    pencil.A_uq = scalar({0.0, 0.0});
    pencil.D_qu_barnett = scalar({0.0, 0.0});
    pencil.D_uq_barnett = scalar({0.0, 0.0});
    pencil.K_uu = scalar({4.0, 0.0});
    pencil.D_uu = scalar({0.0, 0.0});
    pencil.M_uu = scalar({1.0, 0.0});
    pencil.A_phiq = scalar({-1.0, 0.0});
    pencil.A_qphi = scalar({mu0, 0.0});
    pencil.P_phi = scalar({1.0, 0.0});
    const double scaled_magnetostatic_coupling = mu0 * pencil.scales.phi_ref_a;
    pencil.A_phiq_s = scalar({scaled_magnetostatic_coupling, 0.0});
    pencil.A_qphi_s = scalar({scaled_magnetostatic_coupling, 0.0});
    pencil.P_phi_s = scalar({-mu0 * pencil.scales.phi_ref_a * pencil.scales.phi_ref_a, 0.0});
    pencil.A_qu_s = scalar({0.0, 0.0});
    pencil.A_uq_s = scalar({0.0, 0.0});
    pencil.D_qu_barnett_s = scalar({0.0, 0.0});
    pencil.D_uq_barnett_s = scalar({0.0, 0.0});
    pencil.K_uu_s = pencil.K_uu;
    pencil.D_uu_s = pencil.D_uu;
    pencil.M_uu_s = pencil.M_uu;

    Options options;
    PoissonFactorCache poisson_factor_cache;
    constexpr std::array<double, 3> omegas{{1.2, 1.3, 1.4}};
    for (double omega : omegas) {
        UnscaledModeCertification mode;
        mode.omega_rad_s = {omega, 0.0};
        mode.e_mag_j = 1.0;
        // Keep the operator fixed while exercising distinct complex right-hand sides.
        mode.q = {{omega, omega - 1.0}};
        mode.u = {{0.0, 0.0}};
        ModeCertificate certificate{};
        if (!certify_original_schur_operator(
                pencil, options, mode, poisson_factor_cache, certificate, error)) {
            return false;
        }
        if (!std::isfinite(certificate.potential_backward_error)) {
            error = "dispersive NEP Poisson factor reuse probe produced a nonfinite residual";
            return false;
        }
        ++candidate_count;
        max_potential_backward_error = std::max(
            max_potential_backward_error, certificate.potential_backward_error);
    }
    factorization_count = poisson_factor_cache.factorization_count();
    if (candidate_count != omegas.size() || factorization_count != 1u ||
        max_potential_backward_error > 1.0e-12) {
        error = "dispersive NEP Poisson factor reuse probe did not certify three candidates with one accurate factorization";
        return false;
    }
    return true;
}

bool solve(
    const CoupledMagnonPolaronPencil &pencil,
    const Options &options,
    Result &out,
    std::string &error)
{
    error.clear();
    out = {};
    const auto window = AngularFrequencyWindow::from_hz(options.frequency_min_hz, options.frequency_max_hz);
    if (!(window.valid() &&
          std::isfinite(options.backward_error_tol) && options.backward_error_tol > 0.0 &&
          options.backward_error_tol <= 1.0e-3 &&
          std::isfinite(options.min_magnetic_participation) &&
          options.min_magnetic_participation > 0.0 && options.min_magnetic_participation <= 1.0 &&
          options.max_candidates > 0u && options.max_candidates <= 256u)) {
        error = "dispersive NEP options require a finite positive frequency window, valid residual/participation bounds, and 1..=256 candidates";
        return false;
    }
    for (double component : pencil.k_rad_per_m) {
        if (!std::isfinite(component)) {
            error = "dispersive NEP requires a finite real Bloch wave vector";
            return false;
        }
    }
    const bool gamma_sector =
        pencil.k_rad_per_m == std::array<double, 3>{0.0, 0.0, 0.0};
    if (pencil.n_q <= 0 || pencil.n_u <= 0 || pencil.n_p != 0 || pencil.n_phi_e != 0 ||
        pencil.n_phi != pencil.n_phi_demag || !(pencil.scales.omega_ref_rad_s > 0.0)) {
        error = "dispersive NEP v1 supports magnetic q, finite elastic u, magnetostatic potential, and P1/P1 displacement only";
        return false;
    }
    if (pencil.n_u > kMaxPoleCertificateDofs) {
        error = "FEM dispersive NEP pole certification supports up to 4096 free displacement DOFs";
        return false;
    }
    if (!validate_dynamic_demag_blocks(pencil, error)) return false;
    const bool real_coefficients = coefficients_are_real(pencil);
    if (gamma_sector && !real_coefficients) {
        error = "dispersive NEP at k=0 requires real finite-slab coefficients";
        return false;
    }
    if (!pencil.equilibrium_torque_valid ||
        !std::isfinite(pencil.equilibrium_max_torque_a_m) ||
        !std::isfinite(pencil.equilibrium_rms_torque_a_m) ||
        !std::isfinite(pencil.equilibrium_rms_relative_torque) ||
        !std::isfinite(pencil.equilibrium_max_relative_torque) ||
        pencil.equilibrium_max_torque_a_m < 0.0 ||
        pencil.equilibrium_rms_torque_a_m < 0.0 ||
        pencil.equilibrium_rms_relative_torque < 0.0 ||
        pencil.equilibrium_rms_relative_torque > kMaxRelativeEquilibriumTorque ||
        pencil.equilibrium_max_relative_torque < 0.0 ||
        pencil.equilibrium_max_relative_torque > kMaxRelativeEquilibriumTorque) {
        error = "dispersive NEP requires a finite assembled static magnetic first variation with maximum pointwise relative torque <= 1e-6";
        return false;
    }
#if !defined(FULLMAG_FEM_WITH_SLEPC) || !FULLMAG_FEM_WITH_SLEPC
    error = "dispersive NEP requires an MFEM + SLEPc CPU build";
    return false;
#else
    if (!verify_sparse_solver_available(error)) return false;

    const double omega_min = window.min_rad_s;
    const double omega_max = window.max_rad_s;
    if (!(pencil.A_qu.frobenius_norm() > 0.0) || !(pencil.A_uq.frobenius_norm() > 0.0)) {
        error = "finite_elastic_slab dispersive NEP requires nonzero assembled magnetoelastic coupling";
        return false;
    }
    if (poll_interruption(options, "before EPS", error)) return false;
    MagnonPolaronEigenOptions eigen_options{};
    eigen_options.requested_mode_count = static_cast<int>(options.max_candidates);
    eigen_options.target_omega_rad_s = window.midpoint_rad_s();
    eigen_options.use_frequency_window = true;
    eigen_options.omega_min_rad_s = omega_min;
    eigen_options.omega_max_rad_s = omega_max;
    eigen_options.use_sylvester_inertia = false;
    eigen_options.max_modes_per_window = 12;
    eigen_options.modal_residual_tol = std::min(options.backward_error_tol, 1.0e-8);
    eigen_options.slepc_tol = 1.0e-12;
    eigen_options.max_slepc_iterations = 500;

    MagnonPolaronEigenResult raw{};
    bool eigensolve_ok = false;
#if defined(MFEM_USE_MPI)
    fullmag::fem::ensure_mpi_initialized();
    MPI_Comm active_comm = MPI_COMM_WORLD;
    eigensolve_ok = solve_magnon_polaron_slepc(pencil, eigen_options, active_comm, raw, error);
#else
    eigensolve_ok = solve_magnon_polaron_slepc(pencil, eigen_options, raw, error);
#endif
    if (poll_interruption(options, "after EPS", error)) return false;
    if (!eigensolve_ok) return false;

    out.candidates_found = static_cast<uint32_t>(std::min<size_t>(
        raw.modes.size(), std::numeric_limits<uint32_t>::max()));
    PoissonFactorCache poisson_factor_cache;
    for (UnscaledModeCertification &mode : raw.modes) {
        if (poll_interruption(options, "between candidate certifications", error)) return false;
        const double omega_real = mode.omega_rad_s.real();
        if (!std::isfinite(omega_real) || omega_real < omega_min || omega_real > omega_max ||
            !finite_complex(mode.omega_rad_s)) {
            ++out.candidates_rejected;
            continue;
        }
        ModeCertificate certificate{};
        if (!certify_original_schur_operator(
                pencil, options, mode, poisson_factor_cache, certificate, error)) {
            if (is_zero_pivot_factorization_failure(error)) {
                error.clear();
                ++out.candidates_rejected;
                continue;
            }
            if (error.empty()) error = "dispersive NEP original Schur certification produced a nonfinite metric";
            return false;
        }
        const double passive_tolerance = 1.0e-12 * std::max(std::abs(omega_real), 1.0);
        const bool schur_ok = certificate.backward_error <= options.backward_error_tol;
        const bool acoustic_ok = certificate.acoustic_backward_error <= options.backward_error_tol;
        const bool potential_ok = certificate.potential_backward_error <= options.backward_error_tol;
        const bool pole_separated = certificate.pole_separation >= kMinRelativePoleSeparation;
        const bool magnetic = certificate.magnetic_participation >= options.min_magnetic_participation;
        const bool passive = mode.omega_rad_s.imag() >= -passive_tolerance;
        const bool real_symmetry = gamma_sector && real_coefficients && schur_ok && acoustic_ok && potential_ok;
        if (!schur_ok || !acoustic_ok || !potential_ok || !pole_separated || !magnetic || !passive ||
            (gamma_sector && !real_symmetry)) {
            ++out.candidates_rejected;
            continue;
        }
        certificate.flags =
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_SCHUR_OK |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_ACOUSTIC_OK |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_POLE_SEPARATED |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_MAGNETIC |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_PASSIVE;
        if (real_symmetry) {
            certificate.flags |= FULLMAG_FEM_DISPERSIVE_NEP_CERT_REAL_SYMMETRY;
        }
        out.modes.push_back({std::move(mode), certificate});
    }
    std::sort(out.modes.begin(), out.modes.end(), [](const CertifiedMode &a, const CertifiedMode &b) {
        return a.mode.frequency_hz < b.mode.frequency_hz;
    });
    if (out.modes.size() > options.max_candidates) {
        out.candidates_rejected += static_cast<uint32_t>(out.modes.size() - options.max_candidates);
        out.modes.resize(options.max_candidates);
    }
    out.ok = true;
    return true;
#endif
}

} // namespace fullmag::fem::magnon_polaron::dispersive_nep
