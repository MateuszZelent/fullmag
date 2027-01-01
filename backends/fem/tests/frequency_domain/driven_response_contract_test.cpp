#include "fullmag_fem.h"

#include "cpu/frequency_domain/engines/sparse_direct/cpu_sparse_direct_engine.hpp"
#include "cpu/frequency_domain/mfem_operator_context.hpp"
#include "cpu/frequency_domain/production_cpu_driven_response.hpp"
#include "frequency_domain/driven_response_solver.hpp"
#include "frequency_domain/operator_terms.hpp"

#include <chrono>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <string>
#include <utility>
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
    check(krylov_res.max_iterations_for_frequency > 0u &&
              krylov_res.max_iterations_for_frequency <= krylov_res.total_iteration_count &&
              krylov_res.max_iterations_for_frequency < krylov_prob.max_iterations,
          "The measured iteration maximum must exclude the configured ceiling");
    check(krylov_res.initial_relative_residual_l2_norm <= 1.0,
          "Reusing a previous frequency may not worsen the zero initial guess");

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
    // Sample 2 uses the P1 ABI with a static longitudinal shift. Sample 3 adds
    // an easy axis along m0. As the ABI requires, its row includes m0 . H_ani0,
    // and the net field must still contain that term exactly once.
    // The net field and hence the analytic response must be unchanged.
    // At +z the tangent axes are x,y. The runner supplies -gamma0 m0 x h.
    const double drive[] = {0.0, -gamma0 * hx};
    for (const int sample : {1, -1, 2, -2, 3, -3}) {
        const int sigma = sample > 0 ? 1 : -1;
        const bool p1 = std::abs(sample) >= 2;
        const double row_scale[] = {1.0};
        const double easy_axis[] = {0.0, 0.0, 1.0};
        const double anisotropy_field = std::abs(sample) == 3 ? 0.5 * h0 : 0.0;
        const double internal[] = {(p1 ? -0.25 * h0 : 0.0) + anisotropy_field};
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
        if (anisotropy_field != 0.0) {
            request.mfem_uniaxial_anisotropy_axis = easy_axis;
            request.mfem_uniaxial_anisotropy_axis_value_count = 3;
            request.mfem_uniaxial_anisotropy_field_a_per_m = anisotropy_field;
        }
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

void test_physical_macrospin_dc_kittel_anisotropy_exchange_and_dmi_cpu()
{
    using namespace fullmag::fem::frequency_domain;
    constexpr double kGamma0 = 2.2127614886e5;
    constexpr double kTwoPi = 6.283185307179586476925286766559005768;
    constexpr double kH0 = 8.0e4;
    constexpr double kAlpha = 0.05;
    constexpr double kMs = 8.0e5;
    constexpr double kHrf = 100.0;
    const double f0 = (kGamma0 * kH0) / kTwoPi;

    TangentFrameNode node{};
    node.m[0] = 0.0; node.m[1] = 0.0; node.m[2] = 1.0;
    node.e1[0] = 1.0; node.e1[1] = 0.0; node.e1[2] = 0.0;
    node.e2[0] = 0.0; node.e2[1] = 1.0; node.e2[2] = 0.0;

    // h_rf = (kHrf, 0, 0) in tangent basis => b = (+gamma0 * h2, -gamma0 * h1) = (0, -gamma0 * kHrf)
    const double h_ext[3] = {0.0, 0.0, kH0};
    const double drive_re[2] = {0.0, -kGamma0 * kHrf};
    const double drive_im[2] = {0.0, 0.0};

    auto read_first_q1_from_sweep = [](const char *dir, double &out_re, double &out_im) -> bool {
        char sweep_path[512]{};
        std::snprintf(sweep_path, sizeof(sweep_path), "%s/response/magnetic_response_sweep.v1.json", dir);
        FILE *f = std::fopen(sweep_path, "rb");
        if (f == nullptr) {
            return false;
        }
        std::string content;
        char buf[4096];
        std::size_t n = 0;
        while ((n = std::fread(buf, 1, sizeof(buf), f)) > 0) {
            content.append(buf, n);
        }
        std::fclose(f);
        const char *pos = std::strstr(content.c_str(), "\"m_complex\":[[");
        if (pos == nullptr) {
            return false;
        }
        return std::sscanf(pos + 14, "%lf,%lf", &out_re, &out_im) == 2;
    };
    const char *tmp_dir = "/tmp/fullmag_stage2_phys_test";
    if (std::system("rm -rf /tmp/fullmag_stage2_phys_test && mkdir -p /tmp/fullmag_stage2_phys_test") != 0) {
        check(false, "failed to prepare temp dir for stage 2 physics test");
    }

    auto run_macrospin = [&](
                             double freq_hz,
                             FrequencyDomainPhaseConvention conv,
                             bool enable_aniso,
                             double hk_a_per_m,
                             double &out_q1_re,
                             double &out_q1_im) {
        if (std::system("rm -rf /tmp/fullmag_stage2_phys_test/*") != 0) {}
        DrivenFrequencyResponseSolveRequest req{};
        req.output_directory = tmp_dir;
        req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
        req.phase_convention = conv;
        req.solve_request.phase_convention = conv;
        req.solve_request.operator_request.node_count = 1u;
        req.solve_request.operator_request.tangent_dof_count = 2u;
        req.solve_request.operator_request.alpha = kAlpha;
        req.solve_request.operator_request.gamma0 = kGamma0;
        req.solve_request.frequencies_hz = &freq_hz;
        req.solve_request.frequency_count = 1u;
        req.solve_request.write_response_fields = true;
        req.solver_options.relative_tolerance = 1.0e-12;
        req.solver_options.max_iterations = 64u;
        req.mfem_validation_problem.enabled = true;
        req.mfem_validation_problem.descriptor.node_count = 1u;
        req.mfem_validation_problem.descriptor.full_dof_count = 3u;
        req.mfem_validation_problem.descriptor.tangent_dof_count = 2u;
        req.mfem_validation_problem.descriptor.zeeman_enabled = true;
        req.mfem_validation_problem.descriptor.uniaxial_anisotropy_enabled = enable_aniso;
        req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::open_boundary;
        req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
        req.mfem_validation_problem.layout.node_count = 1u;
        req.mfem_validation_problem.layout.full_dof_count = 3u;
        req.mfem_validation_problem.layout.tangent_dof_count = 2u;
        req.mfem_validation_problem.nodes = &node;
        req.mfem_validation_problem.node_count = 1u;
        req.mfem_validation_problem.h_ext_a_per_m = h_ext;
        req.mfem_validation_problem.h_ext_value_count = 3u;
        const double axis[3] = {0.0, 0.0, 1.0};
        if (enable_aniso) {
            req.mfem_validation_problem.uniaxial_anisotropy_axis = axis;
            req.mfem_validation_problem.uniaxial_anisotropy_axis_value_count = 3u;
            req.mfem_validation_problem.uniaxial_anisotropy_field_a_per_m = hk_a_per_m;
        }
        req.mfem_validation_problem.observable_uniform_ms = kMs;
        req.mfem_validation_problem.drive_real = drive_re;
        req.mfem_validation_problem.drive_real_value_count = 2u;
        req.mfem_validation_problem.drive_imag = drive_im;
        req.mfem_validation_problem.drive_imag_value_count = 2u;

        DrivenFrequencyResponseSolveResult res{};
        const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
        check(st == FrequencyDomainStatus::ok, "CPU macrospin driven response solve failed");
        check(read_first_q1_from_sweep(tmp_dir, out_q1_re, out_q1_im),
              "CPU macrospin sweep json missing m_complex");
        release_driven_frequency_response_result(&res);
    };

    // 1. Near-DC paramagnetic alignment: q1(omega -> 0) = +h_rf / H0 > 0
    double q1_re = 0.0, q1_im = 0.0;
    run_macrospin(1.0, FrequencyDomainPhaseConvention::exp_i_omega_t, false, 0.0, q1_re, q1_im);
    const double expected_dc = kHrf / kH0;
    check(std::abs(q1_re - expected_dc) < 1.0e-5 * expected_dc,
          "CPU macrospin near-DC q1 must equal +h_rf / H0 (paramagnetic alignment)");

    // 2. Resonance causal sign under exp(+i*omega*t): Im(q1) < 0, and under exp(-i*omega*t): Im(q1) > 0
    run_macrospin(f0, FrequencyDomainPhaseConvention::exp_i_omega_t, false, 0.0, q1_re, q1_im);
    check(q1_im < -0.5 * kHrf / (2.0 * kAlpha * kH0),
          "CPU macrospin at Kittel resonance under exp(+i*omega*t) must have Im(q1) < 0");
    double q1_re_minus = 0.0, q1_im_minus = 0.0;
    run_macrospin(f0, FrequencyDomainPhaseConvention::exp_minus_i_omega_t, false, 0.0, q1_re_minus, q1_im_minus);
    check(q1_im_minus > 0.5 * kHrf / (2.0 * kAlpha * kH0),
          "CPU macrospin at Kittel resonance under exp(-i*omega*t) must have Im(q1) > 0");
    check(std::abs(q1_im + q1_im_minus) < 1.0e-9 * std::abs(q1_im),
          "CPU macrospin Im(q1) must flip sign exactly between exp(+i*omega*t) and exp(-i*omega*t)");

    // 3. Uniaxial easy-axis anisotropy u || m0 shifts effective restoring field to H0 + Hk
    constexpr double kHk = 4.0e4;
    run_macrospin(1.0, FrequencyDomainPhaseConvention::exp_i_omega_t, true, kHk, q1_re, q1_im);
    const double expected_aniso_dc = kHrf / (kH0 + kHk);
    check(std::abs(q1_re - expected_aniso_dc) < 1.0e-5 * expected_aniso_dc,
          "CPU uniaxial easy-axis anisotropy u || m0 must shift restoring field to H0 + Hk");

    // 4. Two-node exchange restoring sign: antisymmetric drive with positive edge stiffness s > 0
    //    must increase restoring field from H0 to H0 + 2*s.
    {
        const TangentFrameNode two_nodes[2] = {node, node};
        constexpr double kEdgeS = 2.0e4;
        const TangentOperatorEdgeBlock edge{
            FrequencyDomainOperatorTermKind::exchange, 0u, 1u, kEdgeS};
        const double anti_drive_re[4] = {0.0, -kGamma0 * kHrf, 0.0, +kGamma0 * kHrf};
        const double anti_drive_im[4] = {0.0, 0.0, 0.0, 0.0};
        const double freq_dc = 1.0;
        if (std::system("rm -rf /tmp/fullmag_stage2_phys_test/*") != 0) {}
        DrivenFrequencyResponseSolveRequest req{};
        req.output_directory = tmp_dir;
        req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
        req.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
        req.solve_request.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
        req.solve_request.operator_request.node_count = 2u;
        req.solve_request.operator_request.tangent_dof_count = 4u;
        req.solve_request.operator_request.alpha = kAlpha;
        req.solve_request.operator_request.gamma0 = kGamma0;
        req.solve_request.frequencies_hz = &freq_dc;
        req.solve_request.frequency_count = 1u;
        req.solve_request.write_response_fields = true;
        req.solver_options.relative_tolerance = 1.0e-12;
        req.solver_options.max_iterations = 64u;
        req.mfem_validation_problem.enabled = true;
        req.mfem_validation_problem.descriptor.node_count = 2u;
        req.mfem_validation_problem.descriptor.full_dof_count = 6u;
        req.mfem_validation_problem.descriptor.tangent_dof_count = 4u;
        req.mfem_validation_problem.descriptor.zeeman_enabled = true;
        req.mfem_validation_problem.descriptor.exchange_enabled = true;
        req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::open_boundary;
        req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
        req.mfem_validation_problem.layout.node_count = 2u;
        req.mfem_validation_problem.layout.full_dof_count = 6u;
        req.mfem_validation_problem.layout.tangent_dof_count = 4u;
        req.mfem_validation_problem.nodes = two_nodes;
        req.mfem_validation_problem.node_count = 2u;
        req.mfem_validation_problem.exchange_edges = &edge;
        req.mfem_validation_problem.exchange_edge_count = 1u;
        req.mfem_validation_problem.h_ext_a_per_m = h_ext;
        req.mfem_validation_problem.h_ext_value_count = 3u;
        req.mfem_validation_problem.observable_uniform_ms = kMs;
        req.mfem_validation_problem.drive_real = anti_drive_re;
        req.mfem_validation_problem.drive_real_value_count = 4u;
        req.mfem_validation_problem.drive_imag = anti_drive_im;
        req.mfem_validation_problem.drive_imag_value_count = 4u;
        DrivenFrequencyResponseSolveResult res{};
        const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
        check(st == FrequencyDomainStatus::ok, "CPU exchange restoring sign solve failed");
        double ex_q1_re = 0.0, ex_q1_im = 0.0;
        check(read_first_q1_from_sweep(tmp_dir, ex_q1_re, ex_q1_im),
              "CPU exchange sweep json missing m_complex");
        release_driven_frequency_response_result(&res);
        const double expected_ex_dc = kHrf / (kH0 + 2.0 * kEdgeS);
        check(std::abs(ex_q1_re - expected_ex_dc) < 1.0e-4 * expected_ex_dc,
              "CPU exchange edge stiffness must act as restoring field H0 + 2*s (not destabilizing H0 - 2*s)");
    }

    // 5. DMI with spatially varying dmi_ms_field and dmi_uniform_ms == 0 must be accepted
    {
        const TangentFrameNode four_nodes[4] = {node, node, node, node};
        MfemDmiElementTangentData elem{};
        elem.kind = MfemDmiInteractionKind::bulk;
        elem.node_indices[0] = 0u; elem.node_indices[1] = 1u;
        elem.node_indices[2] = 2u; elem.node_indices[3] = 3u;
        elem.weight = 1.0e-27;
        elem.d = 1.0e-3;
        elem.shape[0] = elem.shape[1] = elem.shape[2] = elem.shape[3] = 0.25;
        elem.grad_shape[0][0] = -1.0e8; elem.grad_shape[1][0] = 1.0e8;
        elem.grad_shape[2][1] = 1.0e8; elem.grad_shape[3][2] = 1.0e8;
        const double mass[4] = {1.0e-27, 1.0e-27, 1.0e-27, 1.0e-27};
        const double ms_field[4] = {8.0e5, 8.0e5, 6.0e5, 6.0e5};
        const double d_re[8] = {0.0, -kGamma0 * kHrf, 0.0, -kGamma0 * kHrf, 0.0, -kGamma0 * kHrf, 0.0, -kGamma0 * kHrf};
        const double d_im[8] = {};
        const double freq = 1.0e9;
        DrivenFrequencyResponseSolveRequest req{};
        req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
        req.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
        req.solve_request.operator_request.node_count = 4u;
        req.solve_request.operator_request.tangent_dof_count = 8u;
        req.solve_request.operator_request.alpha = kAlpha;
        req.solve_request.operator_request.gamma0 = kGamma0;
        req.solve_request.frequencies_hz = &freq;
        req.solve_request.frequency_count = 1u;
        req.solver_options.relative_tolerance = 1.0e-10;
        req.solver_options.max_iterations = 128u;
        req.mfem_validation_problem.enabled = true;
        req.mfem_validation_problem.descriptor.node_count = 4u;
        req.mfem_validation_problem.descriptor.full_dof_count = 12u;
        req.mfem_validation_problem.descriptor.tangent_dof_count = 8u;
        req.mfem_validation_problem.descriptor.element_node_count = 4u;
        req.mfem_validation_problem.descriptor.zeeman_enabled = true;
        req.mfem_validation_problem.descriptor.dmi_enabled = true;
        req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::open_boundary;
        req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
        req.mfem_validation_problem.layout.node_count = 4u;
        req.mfem_validation_problem.layout.full_dof_count = 12u;
        req.mfem_validation_problem.layout.tangent_dof_count = 8u;
        req.mfem_validation_problem.nodes = four_nodes;
        req.mfem_validation_problem.node_count = 4u;
        req.mfem_validation_problem.h_ext_a_per_m = h_ext;
        req.mfem_validation_problem.h_ext_value_count = 3u;
        req.mfem_validation_problem.dmi_elements = &elem;
        req.mfem_validation_problem.dmi_element_count = 1u;
        req.mfem_validation_problem.dmi_lumped_mass = mass;
        req.mfem_validation_problem.dmi_lumped_mass_value_count = 4u;
        req.mfem_validation_problem.dmi_ms_field = ms_field;
        req.mfem_validation_problem.dmi_ms_field_value_count = 4u;
        req.mfem_validation_problem.dmi_uniform_ms = 0.0;
        req.mfem_validation_problem.observable_ms_field = ms_field;
        req.mfem_validation_problem.observable_ms_field_len = 4u;
        req.mfem_validation_problem.drive_real = d_re;
        req.mfem_validation_problem.drive_real_value_count = 8u;
        req.mfem_validation_problem.drive_imag = d_im;
        req.mfem_validation_problem.drive_imag_value_count = 8u;
        DrivenFrequencyResponseSolveResult res{};
        const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
        if (st != FrequencyDomainStatus::ok) {
            std::fprintf(stderr, "CPU DMI status=%u error=%s\n",
                         static_cast<unsigned>(st),
                         res.error_message != nullptr ? res.error_message : "(null)");
        }
        check(st == FrequencyDomainStatus::ok,
              "CPU DMI with spatially varying dmi_ms_field and dmi_uniform_ms==0 must succeed");
        release_driven_frequency_response_result(&res);
    }

    // 6. ABI v15 linearization_physics: static_h_eff_parallel, exchange_inv_mu0_ms_volume,
    //    and physical absorbed power density (W/m^3) positive under both phase conventions.
    {
        auto read_sweep_text = [](const char *dir) -> std::string {
            char sweep_path[512]{};
            std::snprintf(sweep_path, sizeof(sweep_path), "%s/response/magnetic_response_sweep.v1.json", dir);
            FILE *f = std::fopen(sweep_path, "rb");
            if (f == nullptr) {
                return "";
            }
            std::string content;
            char buf[4096];
            std::size_t n = 0;
            while ((n = std::fread(buf, 1, sizeof(buf), f)) > 0) {
                content.append(buf, n);
            }
            std::fclose(f);
            return content;
        };
        auto read_double_field = [](const std::string &json, const char *key, double &out_val) -> bool {
            const std::size_t pos = json.find(key);
            if (pos == std::string::npos) {
                return false;
            }
            return std::sscanf(json.c_str() + pos + std::strlen(key), "%lf", &out_val) == 1;
        };

        // 6a. static_h_eff_parallel shifts effective restoring field H0 -> H0 + H_static_par
        constexpr double kStaticPar = -3.0e4; // e.g., static perpendicular demag shift
        const double static_par_arr[1] = {kStaticPar};
        const double node_vol[1] = {2.5e-24};
        const double h_tan_re[2] = {kHrf, 0.0};
        const double h_tan_im[2] = {0.0, 0.0};
        DrivenFrequencyResponseLinearizationPhysics lin_phys{};
        lin_phys.static_h_eff_parallel_a_per_m = static_par_arr;
        lin_phys.static_h_eff_parallel_a_per_m_len = 1u;
        lin_phys.h_drive_tangent_real = h_tan_re;
        lin_phys.h_drive_tangent_real_len = 2u;
        lin_phys.h_drive_tangent_imag = h_tan_im;
        lin_phys.h_drive_tangent_imag_len = 2u;
        lin_phys.observable_node_volumes_m3 = node_vol;
        lin_phys.observable_node_volumes_m3_len = 1u;
        lin_phys.excitation_kind = "spatial_rf_profile";

        const double f_shifted = (kGamma0 * (kH0 + kStaticPar)) / kTwoPi;
        constexpr double kMu0 = 1.2566370614359172954e-6;
        // Analytical absorbed power density at shifted Kittel resonance:
        // p_abs = (1 / (4 * alpha)) * mu0 * Ms * gamma0 * |h_rf|^2 (for small alpha).
        const double expected_p_abs =
            (kMu0 * kMs * kGamma0 * kHrf * kHrf) / (4.0 * kAlpha);
        for (FrequencyDomainPhaseConvention conv : {
                 FrequencyDomainPhaseConvention::exp_i_omega_t,
                 FrequencyDomainPhaseConvention::exp_minus_i_omega_t}) {
            if (std::system("rm -rf /tmp/fullmag_stage2_phys_test/*") != 0) {}
            const double freqs[2] = {1.0, f_shifted};
            DrivenFrequencyResponseSolveRequest req{};
            req.output_directory = tmp_dir;
            req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
            req.phase_convention = conv;
            req.solve_request.phase_convention = conv;
            req.solve_request.operator_request.node_count = 1u;
            req.solve_request.operator_request.tangent_dof_count = 2u;
            req.solve_request.operator_request.alpha = kAlpha;
            req.solve_request.operator_request.gamma0 = kGamma0;
            req.solve_request.frequencies_hz = freqs;
            req.solve_request.frequency_count = 2u;
            req.solve_request.write_response_fields = false;
            req.solver_options.relative_tolerance = 1.0e-12;
            req.solver_options.max_iterations = 64u;
            req.mfem_validation_problem.enabled = true;
            req.mfem_validation_problem.descriptor.node_count = 1u;
            req.mfem_validation_problem.descriptor.full_dof_count = 3u;
            req.mfem_validation_problem.descriptor.tangent_dof_count = 2u;
            req.mfem_validation_problem.descriptor.zeeman_enabled = true;
            req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::open_boundary;
            req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
            req.mfem_validation_problem.layout.node_count = 1u;
            req.mfem_validation_problem.layout.full_dof_count = 3u;
            req.mfem_validation_problem.layout.tangent_dof_count = 2u;
            req.mfem_validation_problem.nodes = &node;
            req.mfem_validation_problem.node_count = 1u;
            req.mfem_validation_problem.h_ext_a_per_m = h_ext;
            req.mfem_validation_problem.h_ext_value_count = 3u;
            req.mfem_validation_problem.observable_uniform_ms = kMs;
            req.mfem_validation_problem.drive_real = drive_re;
            req.mfem_validation_problem.drive_real_value_count = 2u;
            req.mfem_validation_problem.drive_imag = drive_im;
            req.mfem_validation_problem.drive_imag_value_count = 2u;
            req.linearization_physics = &lin_phys;

            DrivenFrequencyResponseSolveResult res{};
            const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
            check(st == FrequencyDomainStatus::ok, "ABI v15 linearization_physics solve failed");
            release_driven_frequency_response_result(&res);

            const std::string sweep = read_sweep_text(tmp_dir);
            check(contains(sweep.c_str(), "\"kind\":\"physical_absorbed_power_density\""),
                  "ABI v15 must emit physical_absorbed_power_density provenance");
            check(contains(sweep.c_str(), "\"units\":\"W/m^3\""),
                  "ABI v15 must emit W/m^3 units");
            check(contains(sweep.c_str(), "\"volume_weighted\":true"),
                  "ABI v15 must report volume_weighted=true when node volumes are provided");
            check(contains(sweep.c_str(), "\"excitation_provenance\":{\"kind\":\"spatial_rf_profile\""),
                  "ABI v15 must forward excitation_kind into excitation_provenance");
            check(contains(sweep.c_str(), "\"excitation_kind\":\"spatial_rf_profile\""),
                  "ABI v15 must identify the spatial excitation in the sweep header");

            double dc_q1_re = 0.0, dc_q1_im = 0.0;
            check(read_first_q1_from_sweep(tmp_dir, dc_q1_re, dc_q1_im),
                  "ABI v15 sweep missing DC m_complex");
            const double expected_shifted_dc = kHrf / (kH0 + kStaticPar);
            check(std::abs(dc_q1_re - expected_shifted_dc) < 1.0e-5 * expected_shifted_dc,
                  "ABI v15 static_h_eff_parallel must shift DC restoring field to H0 + H_static_par");

            // Read second frequency point (at shifted resonance) absorbed_power_density
            const std::size_t second_pt = sweep.find("\"frequency_index\":1");
            check(second_pt != std::string::npos, "ABI v15 sweep missing second frequency point");
            double p_abs_res = 0.0;
            check(read_double_field(sweep.substr(second_pt), "\"absorbed_power_density\":", p_abs_res),
                  "ABI v15 sweep missing absorbed_power_density");
            check(p_abs_res > 0.0,
                  "ABI v15 physical absorbed_power_density must be positive under both phase conventions");
            check(std::abs(p_abs_res - expected_p_abs) / expected_p_abs < 2.0e-2,
                  "ABI v15 physical absorbed_power_density at resonance must match analytical W/m^3");

            if (conv != FrequencyDomainPhaseConvention::exp_i_omega_t) {
                continue;
            }
            // ABI v16: the drive is tilted by 45 degrees from m0, so the full
            // field norm is twice the tangent one. The longitudinal half does
            // not drive m0 and must change the susceptibility only.
            const auto read_chi = [&](const std::string &json, std::complex<double> &chi) {
                const char *key = "\"susceptibility_tensor\":[[";
                const std::size_t pos = json.find(key);
                double re = 0.0, im = 0.0;
                if (pos == std::string::npos ||
                    std::sscanf(json.c_str() + pos + std::strlen(key), "%lf,%lf", &re, &im) != 2) {
                    return false;
                }
                chi = {re, im};
                return true;
            };
            std::complex<double> chi_tangent, chi_applied;
            check(read_chi(sweep.substr(second_pt), chi_tangent), "ABI v15 sweep missing susceptibility");
            const double tangent_norm = node_vol[0] * kHrf * kHrf;
            lin_phys.applied_field_norm_sq_a2_m = 2.0 * tangent_norm;
            if (std::system("rm -rf /tmp/fullmag_stage2_phys_test/*") != 0) {}
            DrivenFrequencyResponseSolveResult applied_res{};
            check(solve_driven_frequency_response(req, &applied_res) == FrequencyDomainStatus::ok,
                  "applied-field normalization solve failed");
            release_driven_frequency_response_result(&applied_res);
            const std::string applied = read_sweep_text(tmp_dir);
            const std::size_t applied_pt = applied.find("\"frequency_index\":1");
            double applied_p_abs = 0.0;
            check(applied_pt != std::string::npos && read_chi(applied.substr(applied_pt), chi_applied) &&
                      read_double_field(applied.substr(applied_pt), "\"absorbed_power_density\":", applied_p_abs),
                  "applied-field sweep missing observables");
            check(std::abs(chi_applied - 0.5 * chi_tangent) < 1.0e-12 * std::abs(chi_tangent),
                  "susceptibility must be normalized by the full applied field");
            check(std::abs(applied_p_abs - p_abs_res) < 1.0e-12 * p_abs_res,
                  "absorbed power must not depend on the longitudinal drive");
            check(contains(applied.c_str(), "\"basis\":\"applied_field_a_per_m\"") &&
                      contains(applied.c_str(), "\"kind\":\"volume_averaged_absorbed_power_density\"") &&
                      !contains(applied.c_str(), "\"basis\":\"local_tangent_h_rf\""),
                  "applied-field normalization must publish its own basis");
            // A full norm below the tangent norm is inconsistent input.
            lin_phys.applied_field_norm_sq_a2_m = 0.5 * tangent_norm;
            DrivenFrequencyResponseSolveResult bad_res{};
            check(solve_driven_frequency_response(req, &bad_res) != FrequencyDomainStatus::ok,
                  "a field norm below the tangent norm must be rejected");
            release_driven_frequency_response_result(&bad_res);
            lin_phys.applied_field_norm_sq_a2_m = 0.0;
        }

        // 6b. exchange_inv_mu0_ms_volume scales 2-node exchange stiffness to H0 + 2*w*s
        {
            const TangentFrameNode two_nodes[2] = {node, node};
            constexpr double kEdgeS = 1.0e4;
            constexpr double kInvW = 3.5;
            const double inv_w_arr[2] = {kInvW, kInvW};
            const TangentOperatorEdgeBlock edge{
                FrequencyDomainOperatorTermKind::exchange, 0u, 1u, kEdgeS};
            const double anti_drive_re[4] = {0.0, -kGamma0 * kHrf, 0.0, +kGamma0 * kHrf};
            const double anti_drive_im[4] = {0.0, 0.0, 0.0, 0.0};
            const double freq_dc = 1.0;
            DrivenFrequencyResponseLinearizationPhysics ex_phys{};
            ex_phys.exchange_inv_mu0_ms_volume = inv_w_arr;
            ex_phys.exchange_inv_mu0_ms_volume_len = 2u;
            if (std::system("rm -rf /tmp/fullmag_stage2_phys_test/*") != 0) {}
            DrivenFrequencyResponseSolveRequest req{};
            req.output_directory = tmp_dir;
            req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
            req.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
            req.solve_request.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
            req.solve_request.operator_request.node_count = 2u;
            req.solve_request.operator_request.tangent_dof_count = 4u;
            req.solve_request.operator_request.alpha = kAlpha;
            req.solve_request.operator_request.gamma0 = kGamma0;
            req.solve_request.frequencies_hz = &freq_dc;
            req.solve_request.frequency_count = 1u;
            req.solver_options.relative_tolerance = 1.0e-12;
            req.solver_options.max_iterations = 64u;
            req.mfem_validation_problem.enabled = true;
            req.mfem_validation_problem.descriptor.node_count = 2u;
            req.mfem_validation_problem.descriptor.full_dof_count = 6u;
            req.mfem_validation_problem.descriptor.tangent_dof_count = 4u;
            req.mfem_validation_problem.descriptor.zeeman_enabled = true;
            req.mfem_validation_problem.descriptor.exchange_enabled = true;
            req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::open_boundary;
            req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
            req.mfem_validation_problem.layout.node_count = 2u;
            req.mfem_validation_problem.layout.full_dof_count = 6u;
            req.mfem_validation_problem.layout.tangent_dof_count = 4u;
            req.mfem_validation_problem.nodes = two_nodes;
            req.mfem_validation_problem.node_count = 2u;
            req.mfem_validation_problem.exchange_edges = &edge;
            req.mfem_validation_problem.exchange_edge_count = 1u;
            req.mfem_validation_problem.h_ext_a_per_m = h_ext;
            req.mfem_validation_problem.h_ext_value_count = 3u;
            req.mfem_validation_problem.drive_real = anti_drive_re;
            req.mfem_validation_problem.drive_real_value_count = 4u;
            req.mfem_validation_problem.drive_imag = anti_drive_im;
            req.mfem_validation_problem.drive_imag_value_count = 4u;
            req.linearization_physics = &ex_phys;
            DrivenFrequencyResponseSolveResult res{};
            const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
            check(st == FrequencyDomainStatus::ok, "ABI v15 exchange_inv_mu0_ms_volume solve failed");
            release_driven_frequency_response_result(&res);
            double ex_w_re = 0.0, ex_w_im = 0.0;
            check(read_first_q1_from_sweep(tmp_dir, ex_w_re, ex_w_im),
                  "ABI v15 weighted exchange sweep missing m_complex");
            const double expected_w_dc = kHrf / (kH0 + 2.0 * kInvW * kEdgeS);
            check(std::abs(ex_w_re - expected_w_dc) < 1.0e-4 * expected_w_dc,
                  "ABI v15 exchange_inv_mu0_ms_volume must scale restoring field to H0 + 2*w*s");
        }
    }

    // 7. 4-node 2D periodic corner Floquet BFS projection must be exact and idempotent
    {
        const TangentFrameNode four_nodes[4] = {node, node, node, node};
        constexpr double kKx = 3.0e6;
        constexpr double kKy = 5.0e6;
        constexpr double kLx = 1.0e-7;
        constexpr double kLy = 1.0e-7;
        const double phi_x = -kKx * kLx;
        const double phi_y = -kKy * kLy;
        const FrequencyDomainFloquetPeriodicPair pairs[4] = {
            {"x_01", 0u, 1u, true, {kLx, 0.0, 0.0}, true, phi_x},
            {"x_23", 2u, 3u, true, {kLx, 0.0, 0.0}, true, phi_x},
            {"y_02", 0u, 2u, true, {0.0, kLy, 0.0}, true, phi_y},
            {"y_13", 1u, 3u, true, {0.0, kLy, 0.0}, true, phi_y},
        };
        const std::complex<double> p0(1.0, 0.0);
        const std::complex<double> p1(std::cos(phi_x), std::sin(phi_x));
        const std::complex<double> p2(std::cos(phi_y), std::sin(phi_y));
        const std::complex<double> p3(std::cos(phi_x + phi_y), std::sin(phi_x + phi_y));
        const std::complex<double> phases[4] = {p0, p1, p2, p3};
        double f_re[8]{};
        double f_im[8]{};
        for (int u = 0; u < 4; ++u) {
            const std::complex<double> b1 = phases[u] * std::complex<double>(0.0, 0.0);
            const std::complex<double> b2 = phases[u] * std::complex<double>(-kGamma0 * kHrf, 0.0);
            f_re[2 * u] = b1.real();
            f_im[2 * u] = b1.imag();
            f_re[2 * u + 1] = b2.real();
            f_im[2 * u + 1] = b2.imag();
        }
        if (std::system("rm -rf /tmp/fullmag_stage2_phys_test/*") != 0) {}
        const double freq = f0;
        DrivenFrequencyResponseSolveRequest req{};
        req.output_directory = tmp_dir;
        req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
        req.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
        req.solve_request.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
        req.has_floquet_k_vector = true;
        req.floquet_k_vector_rad_per_m[0] = kKx;
        req.floquet_k_vector_rad_per_m[1] = kKy;
        req.floquet_k_vector_rad_per_m[2] = 0.0;
        req.floquet_periodic_pairs = pairs;
        req.floquet_periodic_pair_count = 4u;
        req.solve_request.operator_request.node_count = 4u;
        req.solve_request.operator_request.tangent_dof_count = 8u;
        req.solve_request.operator_request.alpha = kAlpha;
        req.solve_request.operator_request.gamma0 = kGamma0;
        req.solve_request.frequencies_hz = &freq;
        req.solve_request.frequency_count = 1u;
        req.solver_options.relative_tolerance = 1.0e-12;
        req.solver_options.max_iterations = 64u;
        req.mfem_validation_problem.enabled = true;
        req.mfem_validation_problem.descriptor.node_count = 4u;
        req.mfem_validation_problem.descriptor.full_dof_count = 12u;
        req.mfem_validation_problem.descriptor.tangent_dof_count = 8u;
        req.mfem_validation_problem.descriptor.zeeman_enabled = true;
        req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::floquet_bloch;
        req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
        req.mfem_validation_problem.layout.node_count = 4u;
        req.mfem_validation_problem.layout.full_dof_count = 12u;
        req.mfem_validation_problem.layout.tangent_dof_count = 8u;
        req.mfem_validation_problem.nodes = four_nodes;
        req.mfem_validation_problem.node_count = 4u;
        req.mfem_validation_problem.h_ext_a_per_m = h_ext;
        req.mfem_validation_problem.h_ext_value_count = 3u;
        req.mfem_validation_problem.drive_real = f_re;
        req.mfem_validation_problem.drive_real_value_count = 8u;
        req.mfem_validation_problem.drive_imag = f_im;
        req.mfem_validation_problem.drive_imag_value_count = 8u;

        DrivenFrequencyResponseSolveResult res{};
        const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
        if (st != FrequencyDomainStatus::ok) {
            std::fprintf(stderr, "Floquet 2D corner status=%u error=%s\n",
                         static_cast<unsigned>(st),
                         res.error_message != nullptr ? res.error_message : "(null)");
        }
        check(st == FrequencyDomainStatus::ok, "4-node 2D periodic corner Floquet CPU solve failed");
        release_driven_frequency_response_result(&res);

        // Parse all 8 complex components from m_complex and verify Bloch corner phases
        char sweep_path[512]{};
        std::snprintf(sweep_path, sizeof(sweep_path), "%s/response/magnetic_response_sweep.v1.json", tmp_dir);
        FILE *fp = std::fopen(sweep_path, "rb");
        check(fp != nullptr, "Floquet 2D corner sweep json missing");
        std::string sweep;
        char buf[4096];
        std::size_t n = 0;
        while ((n = std::fread(buf, 1, sizeof(buf), fp)) > 0) {
            sweep.append(buf, n);
        }
        std::fclose(fp);
        const char *pos = std::strstr(sweep.c_str(), "\"m_complex\":[");
        check(pos != nullptr, "Floquet 2D corner sweep missing m_complex");
        pos += 13;
        std::complex<double> q[8]{};
        for (int idx = 0; idx < 8; ++idx) {
            double re = 0.0, im = 0.0;
            const char *lbr = std::strchr(pos, '[');
            check(lbr != nullptr && std::sscanf(lbr + 1, "%lf,%lf", &re, &im) == 2,
                  "Floquet 2D corner m_complex parse error");
            q[idx] = std::complex<double>(re, im);
            pos = std::strchr(lbr, ']');
            check(pos != nullptr, "Floquet 2D corner m_complex bracket error");
            ++pos;
        }
        for (int u = 1; u < 4; ++u) {
            for (int c = 0; c < 2; ++c) {
                const std::complex<double> expected = phases[u] * q[c];
                check(std::abs(q[2 * u + c] - expected) <= 1.0e-11 * std::max(1.0, std::abs(expected)),
                      "Floquet 2D corner BFS projection must satisfy exact Bloch phase on all 4 corners");
            }
        }
    }
}

void test_c_abi_v15_safety_strict_gpu_and_bfs_loop_guards()
{
    using namespace fullmag::fem::frequency_domain;
    // 1. Extended ABI _v15 rejects abi_version == 0 and safely zeros *out_result
    {
        fullmag_fem_frequency_domain_driven_response_request c_req{};
        c_req.abi_version = 0u;
        c_req.struct_size = 0u;
        fullmag_fem_frequency_domain_linearization_physics_v1 lin_phys{};
        lin_phys.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION;
        lin_phys.struct_size = sizeof(lin_phys);

        fullmag_fem_frequency_domain_solve_result c_res{};
        c_res.error_message = reinterpret_cast<char *>(0x1);
        c_res.diagnostics_json = reinterpret_cast<char *>(0x1);
        const int rc = fullmag_fem_frequency_domain_solve_driven_response_v15(
            &c_req,
            nullptr,
            nullptr,
            nullptr,
            &lin_phys,
            &c_res);
        check(rc == FULLMAG_FEM_ERR_INVALID,
              "_v15 must reject legacy abi_version=0 bypass");
        check(c_res.error_message == nullptr && c_res.diagnostics_json == nullptr,
              "_v15 early error must zero-initialize *out_result");
        fullmag_fem_frequency_domain_solve_result_release(&c_res);
    }

    // 1b. _v16 rejects a missing field norm, missing tangent drive and the
    // opposite phase convention before reading any borrowed array
    {
        fullmag_fem_frequency_domain_driven_response_request c_req{};
        c_req.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
        c_req.struct_size = sizeof(c_req);
        c_req.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
        c_req.node_count = 1u;
        c_req.tangent_dof_count = 2u;
        const double h_tangent[2] = {1.0, 0.0};
        const double volume[1] = {1.0e-24};
        fullmag_fem_frequency_domain_linearization_physics_v1 lin_phys{};
        lin_phys.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION;
        lin_phys.struct_size = sizeof(lin_phys);
        lin_phys.h_drive_tangent_real = h_tangent;
        lin_phys.h_drive_tangent_real_len = 2u;
        lin_phys.observable_node_volumes_m3 = volume;
        lin_phys.observable_node_volumes_m3_len = 1u;
        const auto rejects = [&](double norm_sq) {
            fullmag_fem_frequency_domain_solve_result c_res{};
            const int rc = fullmag_fem_frequency_domain_solve_driven_response_v16(
                &c_req, nullptr, nullptr, nullptr, &lin_phys, norm_sq, &c_res);
            fullmag_fem_frequency_domain_solve_result_release(&c_res);
            return rc == FULLMAG_FEM_ERR_INVALID;
        };
        check(rejects(0.0) && rejects(-1.0e-24) && rejects(std::nan("")),
              "_v16 must reject a nonpositive or nonfinite field norm");
        c_req.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T;
        check(rejects(1.0e-24), "_v16 must reject exp(-i omega t)");
        c_req.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
        lin_phys.h_drive_tangent_real = nullptr;
        check(rejects(1.0e-24), "_v16 must reject a missing tangent drive field");
    }

    // 2. Overlong / unterminated excitation_kind is rejected safely
    {
        fullmag_fem_frequency_domain_driven_response_request c_req{};
        c_req.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
        c_req.struct_size = sizeof(c_req);
        char unterminated[140];
        std::memset(unterminated, 'x', sizeof(unterminated));
        fullmag_fem_frequency_domain_linearization_physics_v1 lin_phys{};
        lin_phys.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION;
        lin_phys.struct_size = sizeof(lin_phys);
        lin_phys.excitation_kind = unterminated;

        fullmag_fem_frequency_domain_solve_result c_res{};
        const int rc = fullmag_fem_frequency_domain_solve_driven_response_v15(
            &c_req,
            nullptr,
            nullptr,
            nullptr,
            &lin_phys,
            &c_res);
        check(rc == FULLMAG_FEM_ERR_INVALID,
              "_v15 must reject unterminated/overlong excitation_kind");
        fullmag_fem_frequency_domain_solve_result_release(&c_res);
    }

    // 3. strict_gpu = true rejects hybrid_cpu_poisson on production_gpu
    {
        const double m0[3] = {0.0, 0.0, 1.0};
        TangentFrameNode node{};
        TangentFrameDiagnostics frame_diag{};
        check(build_tangent_frame(m0, 1u, &node, &frame_diag) == FrequencyDomainStatus::ok,
              "strict_gpu guard tangent frame failed");
        const double freq = 1.0e9;
        const double h_ext[3] = {0.0, 0.0, 1.0e5};
        const double drive_re[2] = {1.0, 0.0};
        DrivenFrequencyResponseSolveRequest req{};
        req.abi_version = kDrivenFrequencyResponseSolveRequestAbiVersion;
        req.struct_size = sizeof(req);
        req.reserved_contract_flags =
            (FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON
             << FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT) &
            FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK;
        req.execution_lane = DrivenFrequencyResponseExecutionLane::production_gpu;
        req.solve_request.operator_request.node_count = 1u;
        req.solve_request.operator_request.tangent_dof_count = 2u;
        req.solve_request.operator_request.alpha = 0.01;
        req.solve_request.operator_request.gamma0 = 2.2127614886e5;
        req.solve_request.operator_request.include_zeeman = true;
        req.solve_request.operator_request.strict_gpu = true;
        req.solve_request.frequencies_hz = &freq;
        req.solve_request.frequency_count = 1u;
        req.mfem_validation_problem.enabled = true;
        req.mfem_validation_problem.descriptor.node_count = 1u;
        req.mfem_validation_problem.descriptor.full_dof_count = 3u;
        req.mfem_validation_problem.descriptor.tangent_dof_count = 2u;
        req.mfem_validation_problem.descriptor.zeeman_enabled = true;
        req.mfem_validation_problem.descriptor.mfem_mesh_available = true;
        req.mfem_validation_problem.layout.node_count = 1u;
        req.mfem_validation_problem.layout.full_dof_count = 3u;
        req.mfem_validation_problem.layout.tangent_dof_count = 2u;
        req.mfem_validation_problem.layout.tangent_components_per_node = 2u;
        req.mfem_validation_problem.layout.tangent_stride = 2u;
        req.mfem_validation_problem.nodes = &node;
        req.mfem_validation_problem.node_count = 1u;
        req.mfem_validation_problem.h_ext_a_per_m = h_ext;
        req.mfem_validation_problem.h_ext_value_count = 3u;
        req.mfem_validation_problem.drive_real = drive_re;
        req.mfem_validation_problem.drive_real_value_count = 2u;

        DrivenFrequencyResponseSolveResult res{};
        const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
        check(st == FrequencyDomainStatus::unavailable,
              "strict_gpu=true must reject hybrid_cpu_poisson on production_gpu");
        check(contains(res.diagnostics_json, "strict_gpu_rejects_hybrid_cpu_poisson"),
              "strict_gpu rejection must report strict_gpu_rejects_hybrid_cpu_poisson");
        release_driven_frequency_response_result(&res);
    }

    // 4. Inconsistent 3-node Floquet phase cycle is rejected by BFS loop check
    {
        const double m0[9] = {0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0};
        TangentFrameNode nodes[3]{};
        TangentFrameDiagnostics frame_diag{};
        check(build_tangent_frame(m0, 3u, nodes, &frame_diag) == FrequencyDomainStatus::ok,
              "3-node BFS loop tangent frame failed");
        const FrequencyDomainFloquetPeriodicPair bad_cycle[3] = {
            {"c01", 0u, 1u, true, {1.0e-7, 0.0, 0.0}, true, 0.4},
            {"c12", 1u, 2u, true, {0.0, 1.0e-7, 0.0}, true, 0.4},
            {"c20", 2u, 0u, true, {-1.0e-7, -1.0e-7, 0.0}, true, 0.4},
        };
        const double freq = 1.0e9;
        const double h_ext[3] = {0.0, 0.0, 1.0e5};
        const double drive_re[6] = {1.0, 0.0, 1.0, 0.0, 1.0, 0.0};
        DrivenFrequencyResponseSolveRequest req{};
        req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
        req.has_floquet_k_vector = true;
        req.floquet_k_vector_rad_per_m[0] = 4.0e6;
        req.floquet_periodic_pairs = bad_cycle;
        req.floquet_periodic_pair_count = 3u;
        req.solve_request.operator_request.node_count = 3u;
        req.solve_request.operator_request.tangent_dof_count = 6u;
        req.solve_request.operator_request.alpha = 0.02;
        req.solve_request.operator_request.gamma0 = 2.2127614886e5;
        req.solve_request.frequencies_hz = &freq;
        req.solve_request.frequency_count = 1u;
        req.mfem_validation_problem.enabled = true;
        req.mfem_validation_problem.descriptor.node_count = 3u;
        req.mfem_validation_problem.descriptor.full_dof_count = 9u;
        req.mfem_validation_problem.descriptor.tangent_dof_count = 6u;
        req.mfem_validation_problem.descriptor.zeeman_enabled = true;
        req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::floquet_bloch;
        req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
        req.mfem_validation_problem.layout.node_count = 3u;
        req.mfem_validation_problem.layout.full_dof_count = 9u;
        req.mfem_validation_problem.layout.tangent_dof_count = 6u;
        req.mfem_validation_problem.nodes = nodes;
        req.mfem_validation_problem.node_count = 3u;
        req.mfem_validation_problem.h_ext_a_per_m = h_ext;
        req.mfem_validation_problem.h_ext_value_count = 3u;
        req.mfem_validation_problem.drive_real = drive_re;
        req.mfem_validation_problem.drive_real_value_count = 6u;

        DrivenFrequencyResponseSolveResult res{};
        const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
        check(st == FrequencyDomainStatus::validation_error,
              "inconsistent 3-node Floquet phase cycle must fail validation");
        release_driven_frequency_response_result(&res);
    }
}

void test_multi_element_3d_fem_standing_spin_wave_mesh_convergence_and_textured_dmi()
{
    using namespace fullmag::fem::frequency_domain;
    constexpr double kPi = 3.141592653589793238462643383279502884;
    constexpr double kMu0 = 1.25663706143591729538505735331180115e-6;
    constexpr double kGamma0 = 2.2127614886e5;
    constexpr double kMs = 8.0e5;
    constexpr double kAex = 1.3e-11;
    constexpr double kH0 = 1.0e5;
    constexpr double kHk = 2.0e4;
    constexpr double kAlpha = 0.02;
    constexpr double kHrf = 50.0;
    constexpr double kLx = 100.0e-9;
    constexpr double kLy = 20.0e-9;
    constexpr double kLz = 20.0e-9;

    // Analytical n=1 standing spin-wave effective restoring field along x:
    // H_eff,1 = H0 + Hk + (2 * Aex / (mu0 * Ms)) * (pi / Lx)^2
    const double k1 = kPi / kLx;
    const double h_ex_1 = (2.0 * kAex / (kMu0 * kMs)) * (k1 * k1);
    const double h_res_1 = kH0 + kHk + h_ex_1;
    // Probe at DC-limit (1 Hz) where chi_11_exact = Ms / H_res_1
    const double chi_dc_exact = kMs / h_res_1;

    auto invert_tet_grads = [](const double p[4][3], double &vol, double grad[4][3]) {
        // B_col_j = p_{j+1} - p_0
        double b[3][3]{};
        for (int j = 0; j < 3; ++j) {
            for (int r = 0; r < 3; ++r) {
                b[r][j] = p[j + 1][r] - p[0][r];
            }
        }
        const double det =
            b[0][0] * (b[1][1] * b[2][2] - b[1][2] * b[2][1]) -
            b[0][1] * (b[1][0] * b[2][2] - b[1][2] * b[2][0]) +
            b[0][2] * (b[1][0] * b[2][1] - b[1][1] * b[2][0]);
        vol = std::abs(det) / 6.0;
        double inv_bt[3][3]{};
        const double inv_det = 1.0 / det;
        inv_bt[0][0] =  (b[1][1] * b[2][2] - b[1][2] * b[2][1]) * inv_det;
        inv_bt[0][1] = -(b[1][0] * b[2][2] - b[1][2] * b[2][0]) * inv_det;
        inv_bt[0][2] =  (b[1][0] * b[2][1] - b[1][1] * b[2][0]) * inv_det;
        inv_bt[1][0] = -(b[0][1] * b[2][2] - b[0][2] * b[2][1]) * inv_det;
        inv_bt[1][1] =  (b[0][0] * b[2][2] - b[0][2] * b[2][0]) * inv_det;
        inv_bt[1][2] = -(b[0][0] * b[2][1] - b[0][1] * b[2][0]) * inv_det;
        inv_bt[2][0] =  (b[0][1] * b[1][2] - b[0][2] * b[1][1]) * inv_det;
        inv_bt[2][1] = -(b[0][0] * b[1][2] - b[0][2] * b[1][0]) * inv_det;
        inv_bt[2][2] =  (b[0][0] * b[1][1] - b[0][1] * b[1][0]) * inv_det;
        // Reference grads: g1=(1,0,0), g2=(0,1,0), g3=(0,0,1), g0=(-1,-1,-1)
        for (int r = 0; r < 3; ++r) {
            grad[1][r] = inv_bt[r][0];
            grad[2][r] = inv_bt[r][1];
            grad[3][r] = inv_bt[r][2];
            grad[0][r] = -(grad[1][r] + grad[2][r] + grad[3][r]);
        }
    };

    // Kuhn 6-tet subdivision of unit cube [0,1]^3 with vertices idx(dx,dy,dz) = dx + 2*dy + 4*dz
    constexpr int kKuhnTets[6][4] = {
        {0, 1, 3, 7},
        {0, 1, 5, 7},
        {0, 2, 3, 7},
        {0, 2, 6, 7},
        {0, 4, 5, 7},
        {0, 4, 6, 7},
    };

    const int nx_levels[3] = {6, 12, 24};
    double rel_errors[3]{};
    const char *tmp_3d = "/tmp/fullmag_3d_fem_conv_test";

    for (int lvl = 0; lvl < 3; ++lvl) {
        const int nx = nx_levels[lvl];
        const int ny = 2;
        const int nz = 2;
        const auto v_id = [&](int ix, int iy, int iz) -> std::uint64_t {
            return static_cast<std::uint64_t>((iz * (ny + 1) + iy) * (nx + 1) + ix);
        };
        const std::uint64_t n_nodes =
            static_cast<std::uint64_t>((nx + 1) * (ny + 1) * (nz + 1));
        std::vector<double> coords(static_cast<std::size_t>(n_nodes * 3), 0.0);
        for (int iz = 0; iz <= nz; ++iz) {
            for (int iy = 0; iy <= ny; ++iy) {
                for (int ix = 0; ix <= nx; ++ix) {
                    const std::uint64_t id = v_id(ix, iy, iz);
                    coords[3 * id + 0] = kLx * static_cast<double>(ix) / static_cast<double>(nx);
                    coords[3 * id + 1] = kLy * static_cast<double>(iy) / static_cast<double>(ny);
                    coords[3 * id + 2] = kLz * static_cast<double>(iz) / static_cast<double>(nz);
                }
            }
        }

        std::vector<double> node_vol(static_cast<std::size_t>(n_nodes), 0.0);
        std::map<std::pair<std::uint64_t, std::uint64_t>, double> edge_map;
        std::vector<MfemDmiElementTangentData> dmi_elems;

        for (int iz = 0; iz < nz; ++iz) {
            for (int iy = 0; iy < ny; ++iy) {
                for (int ix = 0; ix < nx; ++ix) {
                    std::uint64_t cube_v[8]{};
                    for (int dz = 0; dz < 2; ++dz) {
                        for (int dy = 0; dy < 2; ++dy) {
                            for (int dx = 0; dx < 2; ++dx) {
                                cube_v[dx + 2 * dy + 4 * dz] = v_id(ix + dx, iy + dy, iz + dz);
                            }
                        }
                    }
                    for (int t = 0; t < 6; ++t) {
                        std::uint64_t tv[4]{};
                        double p[4][3]{};
                        for (int a = 0; a < 4; ++a) {
                            tv[a] = cube_v[kKuhnTets[t][a]];
                            for (int r = 0; r < 3; ++r) {
                                p[a][r] = coords[3 * tv[a] + r];
                            }
                        }
                        double vol = 0.0;
                        double grad[4][3]{};
                        invert_tet_grads(p, vol, grad);
                        for (int a = 0; a < 4; ++a) {
                            node_vol[static_cast<std::size_t>(tv[a])] += 0.25 * vol;
                        }
                        for (int a = 0; a < 4; ++a) {
                            for (int b = a + 1; b < 4; ++b) {
                                const double dot_g =
                                    grad[a][0] * grad[b][0] +
                                    grad[a][1] * grad[b][1] +
                                    grad[a][2] * grad[b][2];
                                // Off-diagonal FEM stiffness entry K_ab = 2 * Aex * vol * (grad N_a . grad N_b);
                                // native edge block stores positive coupling s_ab = -K_ab.
                                const double s_ab = -2.0 * kAex * vol * dot_g;
                                const auto key = tv[a] < tv[b]
                                    ? std::make_pair(tv[a], tv[b])
                                    : std::make_pair(tv[b], tv[a]);
                                edge_map[key] += s_ab;
                            }
                        }
                        if (lvl == 1) {
                            MfemDmiElementTangentData de{};
                            de.kind = MfemDmiInteractionKind::interfacial;
                            for (int a = 0; a < 4; ++a) {
                                de.node_indices[a] = tv[a];
                                de.shape[a] = 0.25;
                                for (int r = 0; r < 3; ++r) {
                                    de.grad_shape[a][r] = grad[a][r];
                                }
                            }
                            de.weight = vol;
                            de.d = 0.5e-3;
                            de.normal[0] = 0.0;
                            de.normal[1] = 0.0;
                            de.normal[2] = 1.0;
                            dmi_elems.push_back(de);
                        }
                    }
                }
            }
        }

        std::vector<TangentOperatorEdgeBlock> edges;
        edges.reserve(edge_map.size());
        for (const auto &kv : edge_map) {
            if (std::abs(kv.second) > 1.0e-30) {
                edges.push_back(TangentOperatorEdgeBlock{
                    FrequencyDomainOperatorTermKind::exchange,
                    kv.first.first,
                    kv.first.second,
                    kv.second,
                });
            }
        }

        std::vector<double> m0_xyz(static_cast<std::size_t>(n_nodes * 3), 0.0);
        for (std::uint64_t u = 0; u < n_nodes; ++u) {
            m0_xyz[3 * u + 2] = 1.0;
        }
        std::vector<TangentFrameNode> nodes(static_cast<std::size_t>(n_nodes));
        TangentFrameDiagnostics frame_diag{};
        check(build_tangent_frame(m0_xyz.data(), n_nodes, nodes.data(), &frame_diag) ==
                  FrequencyDomainStatus::ok,
              "3D FEM standing-wave tangent frame build failed");

        std::vector<double> inv_mu0_ms_vol(static_cast<std::size_t>(n_nodes), 0.0);
        std::vector<double> h_drive_re(static_cast<std::size_t>(2 * n_nodes), 0.0);
        std::vector<double> h_drive_im(static_cast<std::size_t>(2 * n_nodes), 0.0);
        std::vector<double> drive_re(static_cast<std::size_t>(2 * n_nodes), 0.0);
        std::vector<double> drive_im(static_cast<std::size_t>(2 * n_nodes), 0.0);
        for (std::uint64_t u = 0; u < n_nodes; ++u) {
            inv_mu0_ms_vol[u] = 1.0 / (kMu0 * kMs * node_vol[u]);
            const double x = coords[3 * u + 0];
            const double hx = kHrf * std::cos(k1 * x);
            const double h1 = hx * nodes[u].e1[0];
            const double h2 = hx * nodes[u].e2[0];
            h_drive_re[2 * u + 0] = h1;
            h_drive_re[2 * u + 1] = h2;
            // b = (+gamma0 * h2, -gamma0 * h1)
            drive_re[2 * u + 0] = +kGamma0 * h2;
            drive_re[2 * u + 1] = -kGamma0 * h1;
        }

        const double h_ext[3] = {0.0, 0.0, kH0};
        const double u_axis[3] = {0.0, 0.0, 1.0};
        const double freq_dc = 1.0;
        if (std::system("rm -rf /tmp/fullmag_3d_fem_conv_test && mkdir -p /tmp/fullmag_3d_fem_conv_test") != 0) {}

        DrivenFrequencyResponseLinearizationPhysics lin_phys{};
        lin_phys.exchange_inv_mu0_ms_volume = inv_mu0_ms_vol.data();
        lin_phys.exchange_inv_mu0_ms_volume_len = n_nodes;
        lin_phys.h_drive_tangent_real = h_drive_re.data();
        lin_phys.h_drive_tangent_real_len = 2 * n_nodes;
        lin_phys.h_drive_tangent_imag = h_drive_im.data();
        lin_phys.h_drive_tangent_imag_len = 2 * n_nodes;
        lin_phys.observable_node_volumes_m3 = node_vol.data();
        lin_phys.observable_node_volumes_m3_len = n_nodes;
        lin_phys.excitation_kind = "spatial_rf_profile";

        DrivenFrequencyResponseSolveRequest req{};
        req.abi_version = kDrivenFrequencyResponseSolveRequestAbiVersion;
        req.struct_size = sizeof(req);
        req.output_directory = tmp_3d;
        req.execution_lane = DrivenFrequencyResponseExecutionLane::production_cpu;
        req.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
        req.solve_request.phase_convention = FrequencyDomainPhaseConvention::exp_i_omega_t;
        req.solve_request.operator_request.node_count = n_nodes;
        req.solve_request.operator_request.tangent_dof_count = 2 * n_nodes;
        req.solve_request.operator_request.alpha = kAlpha;
        req.solve_request.operator_request.gamma0 = kGamma0;
        req.solve_request.frequencies_hz = &freq_dc;
        req.solve_request.frequency_count = 1u;
        req.solver_options.relative_tolerance = 1.0e-12;
        req.solver_options.max_iterations = 512u;
        req.mfem_validation_problem.enabled = true;
        req.mfem_validation_problem.descriptor.node_count = n_nodes;
        req.mfem_validation_problem.descriptor.full_dof_count = 3 * n_nodes;
        req.mfem_validation_problem.descriptor.tangent_dof_count = 2 * n_nodes;
        req.mfem_validation_problem.descriptor.zeeman_enabled = true;
        req.mfem_validation_problem.descriptor.uniaxial_anisotropy_enabled = true;
        req.mfem_validation_problem.descriptor.exchange_enabled = true;
        req.mfem_validation_problem.descriptor.boundary_kind = FrequencyDomainBoundaryKind::open_boundary;
        req.mfem_validation_problem.descriptor.demag_kind = FrequencyDomainDemagKind::none;
        req.mfem_validation_problem.layout.node_count = n_nodes;
        req.mfem_validation_problem.layout.full_dof_count = 3 * n_nodes;
        req.mfem_validation_problem.layout.tangent_dof_count = 2 * n_nodes;
        req.mfem_validation_problem.nodes = nodes.data();
        req.mfem_validation_problem.node_count = n_nodes;
        req.mfem_validation_problem.exchange_edges = edges.data();
        req.mfem_validation_problem.exchange_edge_count = edges.size();
        req.mfem_validation_problem.h_ext_a_per_m = h_ext;
        req.mfem_validation_problem.h_ext_value_count = 3u;
        req.mfem_validation_problem.uniaxial_anisotropy_axis = u_axis;
        req.mfem_validation_problem.uniaxial_anisotropy_axis_value_count = 3u;
        req.mfem_validation_problem.uniaxial_anisotropy_field_a_per_m = kHk;
        req.mfem_validation_problem.observable_uniform_ms = kMs;
        req.mfem_validation_problem.drive_real = drive_re.data();
        req.mfem_validation_problem.drive_real_value_count = 2 * n_nodes;
        req.mfem_validation_problem.drive_imag = drive_im.data();
        req.mfem_validation_problem.drive_imag_value_count = 2 * n_nodes;
        req.linearization_physics = &lin_phys;

        DrivenFrequencyResponseSolveResult res{};
        const FrequencyDomainStatus st = solve_driven_frequency_response(req, &res);
        check(st == FrequencyDomainStatus::ok, "3D FEM multi-element standing-wave solve failed");
        release_driven_frequency_response_result(&res);

        char sweep_path[512]{};
        std::snprintf(sweep_path, sizeof(sweep_path), "%s/response/magnetic_response_sweep.v1.json", tmp_3d);
        FILE *fp = std::fopen(sweep_path, "rb");
        check(fp != nullptr, "3D FEM sweep json missing");
        std::string sweep;
        char buf[4096];
        std::size_t n = 0;
        while ((n = std::fread(buf, 1, sizeof(buf), fp)) > 0) {
            sweep.append(buf, n);
        }
        std::fclose(fp);
        const std::size_t tensor_pos = sweep.find("\"susceptibility_tensor\":[[");
        check(tensor_pos != std::string::npos, "3D FEM sweep missing susceptibility_tensor");
        double chi_re = 0.0, chi_im = 0.0;
        check(std::sscanf(sweep.c_str() + tensor_pos + 26, "%lf,%lf", &chi_re, &chi_im) == 2,
              "3D FEM susceptibility_tensor parse failed");
        rel_errors[lvl] = std::abs(chi_re - chi_dc_exact) / chi_dc_exact;

        // On lvl == 1 (288 3D tetrahedra, 117 nodes), also test non-collinear 3D spiral texture
        // with exchange + Zeeman + uniaxial anisotropy + interfacial DMI + explicit block_jacobi!
        if (lvl == 1) {
            std::vector<double> tex_m0(static_cast<std::size_t>(n_nodes * 3), 0.0);
            for (std::uint64_t u = 0; u < n_nodes; ++u) {
                const double x = coords[3 * u + 0];
                const double theta = 0.35 * std::sin(kPi * x / kLx);
                tex_m0[3 * u + 0] = std::sin(theta);
                tex_m0[3 * u + 1] = 0.0;
                tex_m0[3 * u + 2] = std::cos(theta);
            }
            std::vector<TangentFrameNode> tex_nodes(static_cast<std::size_t>(n_nodes));
            check(build_tangent_frame(tex_m0.data(), n_nodes, tex_nodes.data(), &frame_diag) ==
                      FrequencyDomainStatus::ok,
                  "3D textured spiral tangent frame build failed");
            for (std::uint64_t u = 0; u < n_nodes; ++u) {
                const double hy = kHrf;
                const double h1 = hy * tex_nodes[u].e1[1];
                const double h2 = hy * tex_nodes[u].e2[1];
                h_drive_re[2 * u + 0] = h1;
                h_drive_re[2 * u + 1] = h2;
                drive_re[2 * u + 0] = +kGamma0 * h2;
                drive_re[2 * u + 1] = -kGamma0 * h1;
            }
            const double freq_rf = (kGamma0 * (kH0 + kHk)) / (2.0 * kPi);
            DrivenFrequencyResponseSolveRequest tex_req = req;
            tex_req.reserved_contract_flags =
                (FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI
                 << FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT) &
                FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK;
            tex_req.solve_request.frequencies_hz = &freq_rf;
            tex_req.mfem_validation_problem.descriptor.dmi_enabled = true;
            tex_req.mfem_validation_problem.descriptor.element_count = dmi_elems.size();
            tex_req.mfem_validation_problem.descriptor.element_node_count = 4u;
            tex_req.mfem_validation_problem.nodes = tex_nodes.data();
            tex_req.mfem_validation_problem.dmi_elements = dmi_elems.data();
            tex_req.mfem_validation_problem.dmi_element_count = dmi_elems.size();
            tex_req.mfem_validation_problem.dmi_lumped_mass = node_vol.data();
            tex_req.mfem_validation_problem.dmi_lumped_mass_value_count = n_nodes;
            tex_req.mfem_validation_problem.dmi_uniform_ms = kMs;

            if (std::system("rm -rf /tmp/fullmag_3d_fem_conv_test/*") != 0) {}
            DrivenFrequencyResponseSolveResult tex_res{};
            const FrequencyDomainStatus tex_st = solve_driven_frequency_response(tex_req, &tex_res);
            check(tex_st == FrequencyDomainStatus::ok,
                  "3D textured spiral FEM solve with exchange + Zeeman + anisotropy + DMI + block_jacobi failed");
            check(contains(tex_res.diagnostics_json, "\"complete\":true"),
                  "3D textured spiral FEM solve must complete");
            release_driven_frequency_response_result(&tex_res);

            FILE *tfp = std::fopen(sweep_path, "rb");
            check(tfp != nullptr, "3D textured spiral sweep json missing");
            std::string tex_sweep;
            while ((n = std::fread(buf, 1, sizeof(buf), tfp)) > 0) {
                tex_sweep.append(buf, n);
            }
            std::fclose(tfp);
            const std::size_t p_pos = tex_sweep.find("\"absorbed_power_density\":");
            check(p_pos != std::string::npos, "3D textured spiral sweep missing absorbed_power_density");
            double tex_p_abs = 0.0;
            check(std::sscanf(tex_sweep.c_str() + p_pos + 25, "%lf", &tex_p_abs) == 1 && tex_p_abs > 0.0,
                  "3D textured spiral FEM solve must produce positive physical absorbed_power_density");
        }
    }

    if (std::system("rm -rf /tmp/fullmag_3d_fem_conv_test") != 0) {}
    check(rel_errors[0] > rel_errors[1] && rel_errors[1] > rel_errors[2],
          "3D FEM standing-spin-wave mesh refinement must converge monotonically (Nx=6 -> 12 -> 24)");
    check(rel_errors[0] / rel_errors[1] > 3.2 && rel_errors[1] / rel_errors[2] > 3.2,
          "3D FEM standing-spin-wave P1 mesh refinement must exhibit O(h^2) convergence rate");
    check(rel_errors[2] < 5.0e-3,
          "3D FEM 576-tetrahedron mesh must match analytical standing-spin-wave susceptibility within 0.5%");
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
    test_physical_macrospin_dc_kittel_anisotropy_exchange_and_dmi_cpu();
    test_c_abi_v15_safety_strict_gpu_and_bfs_loop_guards();
    test_multi_element_3d_fem_standing_spin_wave_mesh_convergence_and_textured_dmi();
    std::puts("PASS: FEM CPU driven response");

    return 0;
}
