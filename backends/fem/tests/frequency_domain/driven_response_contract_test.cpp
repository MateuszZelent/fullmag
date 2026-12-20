#include "fullmag_fem.h"

#include "cpu/frequency_domain/engines/sparse_direct/cpu_sparse_direct_engine.hpp"
#include "cpu/frequency_domain/mfem_operator_context.hpp"
#include "cpu/frequency_domain/production_cpu_driven_response.hpp"

#include <chrono>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <string>
#include <vector>

namespace {

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

bool contains(const char *haystack, const char *needle)
{
    return haystack != nullptr && std::strstr(haystack, needle) != nullptr;
}

using fullmag::fem::frequency_domain::CachedMfemOperatorContext;
using fullmag::fem::frequency_domain::CpuSparseDirectRealSplitProblem;
using fullmag::fem::frequency_domain::CpuSparseDirectSolveResult;
using fullmag::fem::frequency_domain::CpuSparseDirectSymbolicCacheStats;
using fullmag::fem::frequency_domain::FrequencyDomainBoundaryKind;
using fullmag::fem::frequency_domain::FrequencyDomainDemagKind;
using fullmag::fem::frequency_domain::FrequencyDomainStatus;
using fullmag::fem::frequency_domain::MfemOperatorContextCacheStats;
using fullmag::fem::frequency_domain::MfemOperatorContextDiagnostics;
using fullmag::fem::frequency_domain::MfemOperatorContextRequest;
using fullmag::fem::frequency_domain::ProductionCpuDrivenResponseProblem;
using fullmag::fem::frequency_domain::ProductionCpuDrivenResponseResult;
using fullmag::fem::frequency_domain::TangentFrameNode;
using fullmag::fem::frequency_domain::acquire_cached_mfem_operator_context;
using fullmag::fem::frequency_domain::clear_cpu_sparse_direct_symbolic_cache;
using fullmag::fem::frequency_domain::clear_mfem_operator_context_cache;
using fullmag::fem::frequency_domain::cpu_sparse_direct_symbolic_cache_stats;
using fullmag::fem::frequency_domain::mfem_operator_context_cache_stats;
using fullmag::fem::frequency_domain::solve_cpu_sparse_direct_real_split;
using fullmag::fem::frequency_domain::solve_production_cpu_driven_response;

void test_mfem_operator_context_multi_k_cache_reuse()
{
    clear_mfem_operator_context_cache();

    const double nodes_xyz[12] = {
        0.0, 0.0, 0.0,
        1.0e-8, 0.0, 0.0,
        0.0, 1.0e-8, 0.0,
        0.0, 0.0, 1.0e-8,
    };
    const std::uint32_t elements[4] = {0u, 1u, 2u, 3u};
    const std::uint32_t material_ids[1] = {1u};
    TangentFrameNode tangent_nodes[4]{};
    for (int i = 0; i < 4; ++i) {
        tangent_nodes[i].m[0] = 0.0;
        tangent_nodes[i].m[1] = 0.0;
        tangent_nodes[i].m[2] = 1.0;
        tangent_nodes[i].e1[0] = 1.0;
        tangent_nodes[i].e1[1] = 0.0;
        tangent_nodes[i].e1[2] = 0.0;
        tangent_nodes[i].e2[0] = 0.0;
        tangent_nodes[i].e2[1] = 1.0;
        tangent_nodes[i].e2[2] = 0.0;
    }

    MfemOperatorContextRequest req{};
    req.node_count = 4u;
    req.element_count = 1u;
    req.element_node_count = 4u;
    req.material_region_count = 1u;
    req.nodes_xyz = nodes_xyz;
    req.elements = elements;
    req.element_material_ids = material_ids;
    req.tangent_nodes = tangent_nodes;
    req.operator_request.node_count = 4u;
    req.operator_request.tangent_dof_count = 8u;
    req.operator_request.boundary_kind = FrequencyDomainBoundaryKind::floquet_bloch;
    req.operator_request.demag_kind = FrequencyDomainDemagKind::none;
    req.operator_request.alpha = 0.02;
    req.operator_request.gamma0 = 2.212761569e5;
    req.operator_request.include_exchange = true;
    req.operator_request.include_zeeman = true;
    req.has_mfem_mesh = true;

    std::shared_ptr<const CachedMfemOperatorContext> ctx0;
    std::shared_ptr<const CachedMfemOperatorContext> ctx1;
    std::shared_ptr<const CachedMfemOperatorContext> ctx2;
    MfemOperatorContextDiagnostics diag{};
    bool hit0 = true;
    bool hit1 = false;
    bool hit2 = false;

    check(acquire_cached_mfem_operator_context(req, &ctx0, &diag, &hit0) ==
              FrequencyDomainStatus::ok,
          "first MFEM operator context acquisition must succeed");
    check(!hit0 && ctx0 != nullptr, "first MFEM operator context acquisition must be a cache miss");

    // Subsequent k-points reuse the exact k-independent MFEM context.
    check(acquire_cached_mfem_operator_context(req, &ctx1, &diag, &hit1) ==
              FrequencyDomainStatus::ok,
          "second MFEM operator context acquisition must succeed");
    check(hit1 && ctx1.get() == ctx0.get(),
          "second multi-k acquisition must hit and reuse the cached MFEM operator context");

    check(acquire_cached_mfem_operator_context(req, &ctx2, &diag, &hit2) ==
              FrequencyDomainStatus::ok,
          "third MFEM operator context acquisition must succeed");
    check(hit2 && ctx2.get() == ctx0.get(),
          "third multi-k acquisition must hit and reuse the cached MFEM operator context");

    MfemOperatorContextCacheStats stats = mfem_operator_context_cache_stats();
    check(stats.misses == 1u && stats.hits == 2u && stats.entries == 1u,
          "multi-k MFEM operator context cache must record 1 miss and 2 hits");

    // Perturbing the equilibrium tangent frame must invalidate (miss) cleanly.
    tangent_nodes[0].m[0] = 0.1;
    tangent_nodes[0].m[2] = std::sqrt(1.0 - 0.01);
    std::shared_ptr<const CachedMfemOperatorContext> ctx3;
    bool hit3 = true;
    check(acquire_cached_mfem_operator_context(req, &ctx3, &diag, &hit3) ==
              FrequencyDomainStatus::ok,
          "perturbed equilibrium MFEM operator context acquisition must succeed");
    check(!hit3 && ctx3.get() != ctx0.get(),
          "equilibrium change must produce a fresh MFEM operator context entry");
    stats = mfem_operator_context_cache_stats();
    check(stats.misses == 2u && stats.entries == 2u,
          "equilibrium change must increment MFEM operator context misses");
    clear_mfem_operator_context_cache();
}

struct TwoDofLinearSystem {
    double k[4];
    double m[4];
};

FrequencyDomainStatus apply_two_dof_stiffness(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    (void)error_message;
    const auto *sys = static_cast<const TwoDofLinearSystem *>(user_data);
    out[0] = sys->k[0] * in[0] + sys->k[1] * in[1];
    out[1] = sys->k[2] * in[0] + sys->k[3] * in[1];
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_two_dof_mass(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    (void)error_message;
    const auto *sys = static_cast<const TwoDofLinearSystem *>(user_data);
    out[0] = sys->m[0] * in[0] + sys->m[1] * in[1];
    out[1] = sys->m[2] * in[0] + sys->m[3] * in[1];
    return FrequencyDomainStatus::ok;
}

void test_cpu_krylov_workspace_and_sparse_direct_symbolic_reuse()
{
    const double alpha = 0.05;
    const double omega0 = 2.0 * 3.14159265358979323846 * 2.5e9;
    TwoDofLinearSystem sys{
        {0.35 * omega0, omega0, -omega0, 0.25 * omega0},
        {1.0, alpha, -alpha, 1.0},
    };
    const double freqs[3] = {1.5e9, 2.5e9, 3.8e9};
    const double drive_re[2] = {1.25e6, -0.4e6};
    const double drive_im[2] = {0.2e6, 0.75e6};
    double resp_re[6]{};
    double resp_im[6]{};
    double res_l2[3]{};
    double rel_res_l2[3]{};

    ProductionCpuDrivenResponseProblem krylov_prob{};
    krylov_prob.tangent_dof_count = 2u;
    krylov_prob.frequencies_hz = freqs;
    krylov_prob.frequency_count = 3u;
    krylov_prob.drive_real = drive_re;
    krylov_prob.drive_imag = drive_im;
    krylov_prob.apply_stiffness = apply_two_dof_stiffness;
    krylov_prob.apply_mass = apply_two_dof_mass;
    krylov_prob.operator_user_data = &sys;
    krylov_prob.relative_tolerance = 1.0e-12;
    krylov_prob.max_iterations = 64u;
    krylov_prob.restart_iterations = 16u;
    krylov_prob.out_response_real = resp_re;
    krylov_prob.out_response_imag = resp_im;
    krylov_prob.response_capacity = 6u;
    krylov_prob.out_residual_l2_norm = res_l2;
    krylov_prob.out_relative_residual_l2_norm = rel_res_l2;
    krylov_prob.residual_capacity = 3u;

    ProductionCpuDrivenResponseResult krylov_res{};
    check(solve_production_cpu_driven_response(krylov_prob, &krylov_res) ==
              FrequencyDomainStatus::ok,
          "CPU Krylov multi-frequency sweep with reused workspace must succeed");
    check(krylov_res.completed_frequency_count == 3u,
          "CPU Krylov sweep must complete all 3 frequencies");

    clear_cpu_sparse_direct_symbolic_cache();
    for (int f = 0; f < 3; ++f) {
        const double omega = 2.0 * 3.14159265358979323846 * freqs[f];
        const std::complex<double> a00(sys.k[0], -omega * sys.m[0]);
        const std::complex<double> a01(sys.k[1], -omega * sys.m[1]);
        const std::complex<double> a10(sys.k[2], -omega * sys.m[2]);
        const std::complex<double> a11(sys.k[3], -omega * sys.m[3]);
        const std::complex<double> b0(drive_re[0], drive_im[0]);
        const std::complex<double> b1(drive_re[1], drive_im[1]);
        const std::complex<double> det = a00 * a11 - a01 * a10;
        const std::complex<double> x0 = (a11 * b0 - a01 * b1) / det;
        const std::complex<double> x1 = (-a10 * b0 + a00 * b1) / det;
        const double err = std::hypot(
            std::abs(std::complex<double>(resp_re[2 * f], resp_im[2 * f]) - x0),
            std::abs(std::complex<double>(resp_re[2 * f + 1], resp_im[2 * f + 1]) - x1));
        const double ref_norm = std::hypot(std::abs(x0), std::abs(x1));
        check(err / ref_norm < 1.0e-11,
              "CPU Krylov sweep with reused workspace diverged from exact analytical solution");

        double direct_re[2]{};
        double direct_im[2]{};
        CpuSparseDirectRealSplitProblem direct_prob{};
        direct_prob.tangent_dof_count = 2u;
        direct_prob.frequency_hz = freqs[f];
        direct_prob.stiffness_matrix_row_major = sys.k;
        direct_prob.stiffness_value_count = 4u;
        direct_prob.mass_matrix_row_major = sys.m;
        direct_prob.mass_value_count = 4u;
        direct_prob.drive_real = drive_re;
        direct_prob.drive_real_count = 2u;
        direct_prob.drive_imag = drive_im;
        direct_prob.drive_imag_count = 2u;
        direct_prob.out_response_real = direct_re;
        direct_prob.out_response_imag = direct_im;
        direct_prob.response_capacity = 2u;
        CpuSparseDirectSolveResult direct_res{};
        const FrequencyDomainStatus direct_status =
            solve_cpu_sparse_direct_real_split(direct_prob, &direct_res);
        if (direct_status == FrequencyDomainStatus::ok) {
            const double direct_err = std::hypot(
                std::abs(std::complex<double>(direct_re[0], direct_im[0]) - x0),
                std::abs(std::complex<double>(direct_re[1], direct_im[1]) - x1));
            check(direct_err / ref_norm < 1.0e-11,
                  "CPU sparse-direct symbolic reuse solution diverged from analytical oracle");
        } else {
            check(direct_status == FrequencyDomainStatus::unavailable,
                  "CPU sparse-direct must either succeed (PETSc) or report unavailable");
        }
    }
    const CpuSparseDirectSymbolicCacheStats direct_stats =
        cpu_sparse_direct_symbolic_cache_stats();
    if (direct_stats.numeric_factorizations == 3u) {
        check(direct_stats.symbolic_factorizations == 1u && direct_stats.symbolic_reuses == 2u,
              "CPU sparse-direct sweep must perform 1 symbolic factorization and 2 reuses");
    }
    clear_cpu_sparse_direct_symbolic_cache();
}

void test_production_cpu_macrospin_absolute_phase()
{
    namespace fs = std::filesystem;
    constexpr double gamma0 = 2.211e5; // m/(A s)
    constexpr double alpha = 0.01;
    constexpr double h0 = 8.0e4; // A/m
    constexpr double hx = 10.0; // A/m
    constexpr double two_pi = 6.2831853071795864769;
    constexpr double omega0 = gamma0 * h0;
    const double frequencies_hz[] = {0.1 * omega0 / two_pi, omega0 / two_pi};
    const double equilibrium[] = {0.0, 0.0, 1.0};
    // The second pass uses the P1 ABI with a static longitudinal shift.
    // The net field and hence the analytic response must be unchanged.
    // At +z the tangent axes are x,y. The runner supplies -gamma0 m0 x h.
    const double drive[] = {0.0, -gamma0 * hx};
    for (const int sample : {1, -1, 2, -2}) {
        const int sigma = sample > 0 ? 1 : -1;
        const bool p1 = std::abs(sample) == 2;
        const double row_scale[] = {1.0};
        const double internal[] = {p1 ? -0.25 * h0 : 0.0};
        const double bias[] = {0.0, 0.0, h0 - internal[0]};
        const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
        const fs::path root = fs::temp_directory_path() /
            ("fullmag-fmr-macrospin-" + std::to_string(stamp));
        check(fs::create_directory(root), "macrospin test needs a fresh output directory");
        const std::string output = root.string();
        fullmag_fem_frequency_domain_driven_response_request request{};
        request.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
        request.struct_size = sizeof(request);
        request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
        request.phase_convention = sigma > 0
            ? FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T
            : FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T;
        request.node_count = 1;
        request.tangent_dof_count = 2;
        request.gamma0 = gamma0;
        request.alpha = alpha;
        request.frequencies_hz = frequencies_hz;
        request.frequency_count = 2;
        request.mfem_operator_enabled = 1;
        request.mfem_include_zeeman = 1;
        request.mfem_equilibrium_m = equilibrium;
        request.mfem_equilibrium_m_value_count = 3;
        request.mfem_h_ext_a_per_m = bias;
        request.mfem_h_ext_value_count = 3;
        request.drive_kind = FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS;
        request.require_nonzero_rhs = 1;
        request.mfem_drive_real = drive;
        request.mfem_drive_real_value_count = 2;
        request.reserved_contract_flags =
            FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI <<
            FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
        request.solver_absolute_tolerance = 1.0e-14;
        request.solver_relative_tolerance = 1.0e-12;
        request.solver_max_iterations = 32;
        request.solver_restart_iterations = 8;
        request.output_directory = output.c_str();
        request.write_response_fields = 1;
        request.write_partial_artifacts = 1;

        fullmag_fem_frequency_domain_solve_result result{};
        const int status = p1
            ? fullmag_fem_frequency_domain_solve_driven_response_p1_cpu_v1(
                &request, nullptr, nullptr, nullptr, row_scale, internal, 1, &result)
            : fullmag_fem_frequency_domain_solve_driven_response(&request, &result);
        const bool completed = status == FULLMAG_FEM_OK &&
            result.status == FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK &&
            result.completed_frequency_count == 2;
        const bool production_gmres =
            contains(result.diagnostics_json, "\"requested_execution_lane\":\"production_cpu\"") &&
            contains(result.diagnostics_json, "\"matrix_free_solver\":true") &&
            contains(result.diagnostics_json, "\"krylov_solver\":\"gmres\"") &&
            contains(result.diagnostics_json, "\"assembled_mfem_operator_solver\":false") &&
            contains(result.diagnostics_json, "\"validation_fallback_used\":false");
        if (completed && production_gmres && p1) {
            const char *key = "\"right_preconditioner_probe_relative_residual_l2_norm\":";
            const char *probe = std::strstr(result.diagnostics_json, key);
            double relative = -1.;
            check(contains(result.diagnostics_json, "\"right_preconditioner_probe_available\":true") &&
                  probe != nullptr && std::sscanf(probe + std::strlen(key), "%lf", &relative) == 1 &&
                  relative >= 0. && relative < 1.e-10,
                  "P1 block Jacobi must invert the signed macrospin pencil");
        }
        if (!completed || !production_gmres) {
            std::fprintf(stderr, "Macrospin sigma=%d failed, %s\n%s\n", sigma,
                         result.error_message ? result.error_message : "",
                         result.diagnostics_json ? result.diagnostics_json : "");
        }
        fullmag_fem_frequency_domain_solve_result_release(&result);

        double xyz[2][6]{};
        bool fields_complete = true;
        for (int k = 0; k < 2; ++k) {
            std::ifstream field(root / "response/field_payloads.zarr" /
                ("frequency_000" + std::to_string(k)) / "vector_xyz_complex/0.0.0",
                std::ios::binary);
            field.read(reinterpret_cast<char *>(xyz[k]), sizeof(xyz[k]));
            fields_complete = fields_complete && field && field.peek() == std::char_traits<char>::eof();
        }
        fs::remove_all(root);
        check(completed, "production macrospin sweep must complete both frequencies");
        check(production_gmres, "macrospin response must use production CPU matrix-free GMRES");
        check(fields_complete, "each macrospin Zarr chunk must contain three complex XYZ values");

        // Gilbert susceptibility from the applied field, independent of the solver matrix.
        for (int k = 0; k < 2; ++k) {
            const double omega = two_pi * frequencies_hz[k];
            const std::complex<double> iw(0.0, sigma * omega);
            const auto d = omega0 + alpha * iw;
            const auto scale = gamma0 * hx / (d * d - omega * omega);
            const std::complex<double> x(xyz[k][0], xyz[k][1]);
            const std::complex<double> y(xyz[k][2], xyz[k][3]);
            const std::complex<double> z(xyz[k][4], xyz[k][5]);
            const double error_x = std::abs(x - d * scale) / std::abs(d * scale);
            const double error_y = std::abs(y + iw * scale) / std::abs(iw * scale);
            if (!(error_x < 1.0e-9 && error_y < 1.0e-9)) {
                std::fprintf(stderr, "Macrospin sigma=%d f=%.17g Hz, relative errors X=%g Y=%g\n",
                             sigma, frequencies_hz[k], error_x, error_y);
            }
            check(error_x < 1.0e-9, "macrospin X must match the complex response along the drive");
            check(error_y < 1.0e-9, "macrospin Y must match the complex cross response");
            check(std::abs(z) < 1.0e-14, "macrospin response must be tangent to +z");
        }
    }
}

void test_explicit_c_abi_contract_flags_encoding()
{
    const std::uint32_t packed =
        ((FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI
          << FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT) &
         FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK) |
        ((FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON
          << FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT) &
         FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK);
    check((FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK &
           FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK) == 0u,
          "preconditioner and gpu_demag_mode bitfields must not overlap");
    check(((packed & FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK) >>
           FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT) ==
              FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI,
          "preconditioner bitfield must round-trip cleanly");
    check(((packed & FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK) >>
           FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT) ==
              FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON,
          "gpu_demag_mode bitfield must round-trip cleanly");
}

} // namespace

int main()
{
    const double frequencies_hz[] = {1.0e9, 1.5e9};
    const double excitation_field_A_m[] = {0.0, 1.0, 0.0};

    FullmagFemDrivenResponseRequest invalid{};
    invalid.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    invalid.operator_request.abi_version = 999u;
    FullmagFemFrequencyDomainResult invalid_result =
        fullmag_fem_driven_response_solve(&invalid);
    check(invalid_result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "invalid driven ABI must return validation_error");
    check(contains(invalid_result.diagnostics_json, "unsupported_abi_version"),
          "invalid driven ABI exposes diagnostics");
    fullmag_fem_frequency_domain_result_destroy(&invalid_result);

    FullmagFemDrivenResponseRequest request{};
    request.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    request.operator_request.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    request.operator_request.mesh_asset_id = "mesh";
    request.operator_request.equilibrium_source_kind = "relax";
    request.operator_request.gamma_rad_s_T = 1.760859e11;
    request.operator_request.mu0_T_m_A = 1.25663706212e-6;
    request.operator_request.alpha = 0.01;
    request.frequencies_hz = frequencies_hz;
    request.frequency_count = 2;
    request.excitation_field_A_m = excitation_field_A_m;
    request.excitation_field_len = 3;
    request.excitation_phase_rad = 0.0;
    request.residual_tolerance = 1.0e-8;
    request.max_linear_iterations = 256;

    FullmagFemFrequencyDomainResult result = fullmag_fem_driven_response_solve(&request);
    check(result.status == FULLMAG_FEM_FD_VALIDATION_ERROR,
          "legacy driven contract rejects missing operator payload");
    check(contains(result.diagnostics_json, "\"study_product\":\"driven_response\""),
          "driven diagnostics preserve study_product");
    check(contains(result.result_json, "\"status\":\"validation_error\""),
          "driven result json reports validation_error");
    fullmag_fem_frequency_domain_result_destroy(&result);

    test_mfem_operator_context_multi_k_cache_reuse();
    test_cpu_krylov_workspace_and_sparse_direct_symbolic_reuse();
    test_production_cpu_macrospin_absolute_phase();
    test_explicit_c_abi_contract_flags_encoding();

    return 0;
}
