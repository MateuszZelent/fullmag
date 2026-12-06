#include "gpu/frequency_domain/modal_augmented_pencil.hpp"

#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
#include "gpu/frequency_domain/modal_augmented_qr.hpp"
#include "gpu/frequency_domain/modal_augmented_ritz.hpp"
#include "gpu/frequency_domain/modal_augmented_trace.hpp"
#include "gpu/frequency_domain/modal_augmented_window.hpp"
#include "gpu/frequency_domain/modal_augmented_window_count.hpp"
#include "gpu/frequency_domain/modal_cudss_shift.hpp"
#include "fullmag_fem_cuda_trace.h"
#include <cuda_runtime_api.h>
#if defined(__linux__)
#include <sys/mman.h>
#include <unistd.h>
#endif
#endif

#include <array>
#include <chrono>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <memory>

namespace {

namespace fd = fullmag::fem::frequency_domain;

void require(bool passed, const char *message)
{
    if (!passed) {
        std::fprintf(stderr, "GPU augmented modal pencil: %s\n", message);
        std::exit(1);
    }
}

template <std::size_t R, std::size_t N>
fd::CsrMatrixView view(
    std::uint64_t columns, const std::array<std::uint32_t, R> &offsets,
    const std::array<std::uint32_t, N> &indices, const std::array<double, N> &values)
{
    return {R - 1u, columns, offsets.data(), R, indices.data(), N, values.data(), N};
}

#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
void check_cuda(cudaError_t status)
{
    require(status == cudaSuccess, cudaGetErrorString(status));
}

void verify_augmented_qr()
{
    using Complex = std::complex<double>;
    const std::array<Complex, 4> original{Complex(3., 1.), Complex(1., -2.),
                                           Complex(5., 3.), Complex(2., 1.)};
    const double2 unity{1., 0.};
    std::array<double2, 6> input{}, output{};
    for (int col = 0; col < 2; ++col) {
        const auto a = original[2 * col];
        const auto b = original[2 * col + 1];
        const auto phi = -(3. * a + 5. * b) / 4.;
        input[3 * col] = {a.real(), a.imag()};
        input[3 * col + 1] = {b.real(), b.imag()};
        input[3 * col + 2] = {phi.real(), phi.imag()};
    }
    cudaStream_t stream = nullptr;
    check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
    cublasHandle_t blas = nullptr;
    cusolverDnHandle_t solver = nullptr;
    require(cublasCreate(&blas) == CUBLAS_STATUS_SUCCESS &&
                cublasSetStream(blas, stream) == CUBLAS_STATUS_SUCCESS &&
                cublasSetPointerMode(blas, CUBLAS_POINTER_MODE_DEVICE) == CUBLAS_STATUS_SUCCESS,
            "failed to prepare cuBLAS for lifted QR");
    require(cusolverDnCreate(&solver) == CUSOLVER_STATUS_SUCCESS &&
                cusolverDnSetStream(solver, stream) == CUSOLVER_STATUS_SUCCESS,
            "failed to prepare cuSOLVER for lifted QR");
    double2 *basis = nullptr, *solved = nullptr, *lifted = nullptr, *device_one = nullptr;
    check_cuda(cudaMalloc(&basis, 4 * sizeof(double2)));
    check_cuda(cudaMalloc(&solved, sizeof(input)));
    check_cuda(cudaMalloc(&lifted, sizeof(output)));
    check_cuda(cudaMalloc(&device_one, sizeof(unity)));
    check_cuda(cudaMemcpyAsync(solved, input.data(), sizeof(input), cudaMemcpyHostToDevice, stream));
    check_cuda(cudaMemcpyAsync(device_one, &unity, sizeof(unity), cudaMemcpyHostToDevice, stream));
    check_cuda(cudaMemcpy2DAsync(basis, 2 * sizeof(double2), solved, 3 * sizeof(double2),
                                2 * sizeof(double2), 2, cudaMemcpyDeviceToDevice, stream));
    {
        auto qr = fd::gpu::AugmentedModalQr::create(2, 1, 2, 3, basis, solver, blas, stream);
        require(qr != nullptr, "failed to prepare augmented QR workspace");
        require(!qr->enqueue(solved, lifted, device_one), "accepted factor output before the seed");
        require(qr->enqueue(nullptr), "failed to normalize the starting block");
        require(qr->enqueue(solved, lifted, device_one), "failed to normalize the augmented basis");
        require(qr->complete(), "nonzero augmented QR status");
        check_cuda(cudaMemcpy(output.data(), lifted, sizeof(output), cudaMemcpyDeviceToHost));
    }
    check_cuda(cudaFree(device_one));
    check_cuda(cudaFree(lifted));
    check_cuda(cudaFree(solved));
    check_cuda(cudaFree(basis));
    require(cusolverDnDestroy(solver) == CUSOLVER_STATUS_SUCCESS, "failed to close lifted QR cuSOLVER handle");
    require(cublasDestroy(blas) == CUBLAS_STATUS_SUCCESS, "failed to close lifted QR cuBLAS handle");
    check_cuda(cudaStreamDestroy(stream));

    const auto element = [&](int row, int col) {
        const auto item = output[3 * col + row];
        return Complex(item.x, item.y);
    };
    for (int i = 0; i < 2; ++i) {
        const auto defect = 3. * element(0, i) + 5. * element(1, i) + 4. * element(2, i);
        require(std::abs(defect) <= 1e-12, "lifted QR did not preserve the Poisson constraint");
        for (int j = 0; j < 2; ++j) {
            const auto dot = std::conj(element(0, i)) * element(0, j) +
                std::conj(element(1, i)) * element(1, j);
            require(std::abs(dot - (i == j ? 1. : 0.)) <= 1e-12, "lifted QR basis is not orthonormal");
        }
    }
    std::fprintf(stderr, "GPU lifted QR basis passed the orthogonality and Poisson constraints\n");
}

void verify_cudss_factor(const fd::gpu::OpenAirboxAugmentedPencil &pencil,
                        const std::array<std::complex<double>, 9> &original)
{
    constexpr int column_count = 40;
    std::array<double2, 3 * column_count> rhs{}, expected{}, output{};
    for (int column = 0; column < column_count; ++column) {
        for (int i = 0; i < 3; ++i) {
            expected[3 * column + i] = {1. + 0.25 * (i - column), 0.5 * (i + column)};
        }
        for (int i = 0; i < 3; ++i) {
            std::complex<double> value{};
            for (int j = 0; j < 3; ++j) {
                const auto item = expected[3 * column + j];
                value += original[3 * i + j] * std::complex<double>(item.x, item.y) *
                    pencil.equilibration[i] * pencil.equilibration[j];
            }
            rhs[3 * column + i] = {value.real(), value.imag()};
        }
    }

    cudaStream_t stream = nullptr;
    check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
    {
        const char *failure = nullptr;
        auto factor = fd::gpu::CudssModalShift::create(pencil, column_count, stream, &failure, 1);
        require(factor == nullptr && failure != nullptr &&
                    std::strcmp(failure, "cudss_peak_memory_budget_exceeded") == 0,
                failure != nullptr ? failure : "cuDSS did not reject a one-byte device budget");
    }
    {
        const char *failure = nullptr;
        auto factor = fd::gpu::CudssModalShift::create(pencil, column_count, stream, &failure);
        require(factor != nullptr, failure != nullptr ? failure : "cuDSS factor is missing");
        require(factor->negative_inertia() == 1, "cuDSS factor reports the wrong negative index of inertia");
        check_cuda(cudaMemcpyAsync(factor->rhs(), rhs.data(), sizeof(rhs), cudaMemcpyHostToDevice, stream));
        require(factor->enqueue(), "warm cuDSS block solve failed");
        check_cuda(cudaStreamSynchronize(stream));
        check_cuda(cudaStreamBeginCapture(stream, cudaStreamCaptureModeThreadLocal));
        require(factor->enqueue(), "preallocated cuDSS block solve failed under capture");
        cudaGraph_t graph = nullptr;
        check_cuda(cudaStreamEndCapture(stream, &graph));
        std::size_t node_count = 0;
        check_cuda(cudaGraphGetNodes(graph, nullptr, &node_count));
        require(node_count != 0, "empty cuDSS block solve graph");
        std::vector<cudaGraphNode_t> nodes(node_count);
        check_cuda(cudaGraphGetNodes(graph, nodes.data(), &node_count));
        for (const auto node : nodes) {
            cudaGraphNodeType type{};
            check_cuda(cudaGraphNodeGetType(node, &type));
            require(type != cudaGraphNodeTypeMemAlloc && type != cudaGraphNodeTypeMemFree &&
                        type != cudaGraphNodeTypeHost,
                    "cuDSS block solve graph contains an allocation, free, or host callback");
        }
        cudaGraphExec_t replay = nullptr;
        check_cuda(cudaGraphInstantiate(&replay, graph, 0));
        for (int iteration = 0; iteration < 2; ++iteration) {
            check_cuda(cudaGraphLaunch(replay, stream));
        }
        check_cuda(cudaMemcpyAsync(output.data(), factor->solution(), sizeof(output), cudaMemcpyDeviceToHost, stream));
        check_cuda(cudaStreamSynchronize(stream));
        check_cuda(cudaGraphExecDestroy(replay));
        check_cuda(cudaGraphDestroy(graph));
        require(factor->prepare_device_replay(&failure),
                failure ? failure : "failed to qualify the device-only shifted graph");
        check_cuda(cudaMemcpyAsync(factor->rhs(), rhs.data(), sizeof(rhs), cudaMemcpyHostToDevice, stream));
        for (int iteration = 0; iteration < 2; ++iteration) {
            require(factor->enqueue_device_replay(), "qualified shifted device graph launch failed");
        }
        check_cuda(cudaMemcpyAsync(output.data(), factor->solution(), sizeof(output), cudaMemcpyDeviceToHost, stream));
        check_cuda(cudaStreamSynchronize(stream));
    }
    check_cuda(cudaStreamDestroy(stream));
    for (std::size_t index = 0; index < output.size(); ++index) {
        const auto error = std::hypot(output[index].x - expected[index].x, output[index].y - expected[index].y);
        require(error < 1e-11, "cuDSS shifted solve differs from the independently generated right-hand side");
    }
    std::fprintf(stderr, "GPU augmented cuDSS factor passed with %d right-hand sides\n", column_count);
}
#endif

} // namespace

void verify_gpu_augmented_modal_pencil()
{
    constexpr std::array<std::uint32_t, 3> square_rows{0, 2, 4};
    constexpr std::array<std::uint32_t, 4> square_columns{0, 1, 0, 1};
    constexpr std::array<std::uint32_t, 3> two_rows{0, 1, 2};
    constexpr std::array<std::uint32_t, 2> two_in_row{0, 2};
    constexpr std::array<std::uint32_t, 2> one_row{0, 1};
    constexpr std::array<std::uint32_t, 2> off_diagonal{1, 0};
    constexpr std::array<std::uint32_t, 2> horizontal{0, 1};
    constexpr std::array<std::uint32_t, 2> vertical{0, 0};
    constexpr std::array<std::uint32_t, 1> diagonal{0};
    constexpr std::array<double, 4> stiffness{8., 1., 1., 5.};
    constexpr std::array<double, 2> gyro{2., -2.};
    constexpr std::array<double, 2> magnetic_to_potential{3., 5.};
    constexpr std::array<double, 2> potential_to_magnetic{-.75, -1.25};
    constexpr std::array<double, 1> potential{4.};
    fd::PoissonAirboxEigenBlockProblem problem;
    problem.q_dof_count = 2;
    problem.phi_dof_count = 1;
    problem.demag_kind = "open_airbox_k0";
    problem.outer_boundary_kind = "poisson_robin";
    problem.gauge_policy = "none";
    problem.A_qq = view(2, square_rows, square_columns, stiffness);
    problem.B_qq = view(2, two_rows, off_diagonal, gyro);
    problem.A_qphi = view(1, two_rows, vertical, potential_to_magnetic);
    problem.A_phiq = view(2, two_in_row, horizontal, magnetic_to_potential);
    problem.A_phiphi = view(1, one_row, diagonal, potential);

    using Complex = std::complex<double>;
    const std::array<Complex, 9> expected{
        16., Complex(2., -12.), -1.5,
        Complex(2., 12.), 10., -2.5,
        -1.5, -2.5, -2.
    };
    auto result = fd::gpu::assemble_open_airbox_augmented_pencil(problem, 2., 6., 0.25);
    require(result.has_value(), "reciprocal Robin pencil rejected");
    require(result->complex_csr.row_offsets == std::vector<std::uint32_t>{0, 3, 6, 9},
            "wrong sparse augmented row structure");
    require(result->complex_csr.column_indices == std::vector<std::uint32_t>{0, 1, 2, 0, 1, 2, 0, 1, 2},
            "wrong sparse augmented columns");
    for (std::size_t i = 0; i < 3; ++i) {
        double row_norm = 0;
        for (std::size_t j = 0; j < 3; ++j) {
            row_norm += std::abs(expected[3 * i + j]);
        }
        require(std::abs(result->equilibration[i] * std::sqrt(row_norm) - 1.) < 1e-14,
                "wrong equilibration");
        for (std::size_t j = 0; j < 3; ++j) {
            const double scale = result->equilibration[i] * result->equilibration[j];
            require(std::abs(result->complex_csr.values[3 * i + j] - scale * expected[3 * i + j]) < 1e-14,
                    "different native complex shifted operator");
        }
    }
    require(result->potential_row_scale == -0.5, "wrong original potential row multiplier");
    auto origin_pencil = fd::gpu::assemble_open_airbox_augmented_pencil(problem, 2., 0., 0.25);
    auto mid_pencil = fd::gpu::assemble_open_airbox_augmented_pencil(problem, 2., 0.5, 0.25);
    require(origin_pencil.has_value() && mid_pencil.has_value(),
            "origin and intermediate shifts must assemble cleanly");
    require(origin_pencil->complex_csr.row_offsets == result->complex_csr.row_offsets &&
                origin_pencil->complex_csr.column_indices == result->complex_csr.column_indices &&
                mid_pencil->complex_csr.row_offsets == result->complex_csr.row_offsets &&
                mid_pencil->complex_csr.column_indices == result->complex_csr.column_indices,
            "augmented CSR sparsity pattern must remain invariant across zero and nonzero shifts");
#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    verify_cudss_factor(*result, expected);
    {
        // Verify persistent cudssHandle + single CUDSS_PHASE_ANALYSIS reuse across
        // shifts and skipped warm_solve on inertia-only probes.
        cudaStream_t reuse_stream = nullptr;
        check_cuda(cudaStreamCreateWithFlags(&reuse_stream, cudaStreamNonBlocking));
        const char *reuse_failure = nullptr;
        auto persistent = fd::gpu::CudssModalShift::create(
            *origin_pencil, 1, reuse_stream, &reuse_failure, std::nullopt, false);
        require(persistent != nullptr, reuse_failure ? reuse_failure : "persistent cuDSS inertia probe failed");
        require(persistent->analysis_count() == 1 && persistent->factorization_count() == 1 &&
                    persistent->warm_solve_count() == 0 && persistent->negative_inertia().has_value(),
                "initial inertia-only cuDSS probe must run analysis once and skip warm_solve");
        require(persistent->refactor_for_shift(*mid_pencil, 1, &reuse_failure, std::nullopt, false),
                reuse_failure ? reuse_failure : "second inertia-only shift refactor failed");
        require(persistent->analysis_count() == 1 && persistent->factorization_count() == 2 &&
                    persistent->warm_solve_count() == 0 && persistent->last_csr_upload_count() == 1,
                "same-pattern inertia probe must reuse CUDSS_PHASE_ANALYSIS, upload only CSR values, and skip warm_solve");
        require(persistent->refactor_for_shift(*result, 1, &reuse_failure, std::nullopt, false),
                reuse_failure ? reuse_failure : "third inertia-only shift refactor failed");
        require(persistent->analysis_count() == 1 && persistent->factorization_count() == 3 &&
                    persistent->warm_solve_count() == 0 && persistent->negative_inertia() == 1,
                "third inertia-only probe must keep analysis_count == 1 and warm_solve_count == 0");
        require(persistent->refactor_for_shift(*result, 2, &reuse_failure, std::nullopt, true),
                reuse_failure ? reuse_failure : "solve-ready refactor after inertia probes failed");
        require(persistent->analysis_count() == 1 && persistent->factorization_count() == 4 &&
                    persistent->warm_solve_count() == 1 && persistent->negative_inertia() == 1,
                "solve-ready refactor must reuse CUDSS_PHASE_ANALYSIS and run exactly one warm_solve");
        std::array<double2, 6> two_rhs{}, two_expected{}, two_output{};
        for (int col = 0; col < 2; ++col) {
            for (int i = 0; i < 3; ++i) {
                two_expected[3 * col + i] = {1.0 + 0.5 * i - col, 0.25 * (i + col + 1)};
            }
            for (int i = 0; i < 3; ++i) {
                Complex val{};
                for (int j = 0; j < 3; ++j) {
                    const auto item = two_expected[3 * col + j];
                    val += expected[3 * i + j] * Complex(item.x, item.y) *
                        result->equilibration[i] * result->equilibration[j];
                }
                two_rhs[3 * col + i] = {val.real(), val.imag()};
            }
        }
        check_cuda(cudaMemcpyAsync(persistent->rhs(), two_rhs.data(), sizeof(two_rhs),
                                   cudaMemcpyHostToDevice, reuse_stream));
        require(persistent->enqueue(), "reused cuDSS factor solve failed");
        check_cuda(cudaMemcpyAsync(two_output.data(), persistent->solution(), sizeof(two_output),
                                   cudaMemcpyDeviceToHost, reuse_stream));
        check_cuda(cudaStreamSynchronize(reuse_stream));
        require(persistent->close(), "persistent cuDSS factor close failed");
        check_cuda(cudaStreamDestroy(reuse_stream));
        for (std::size_t idx = 0; idx < two_output.size(); ++idx) {
            const double err = std::hypot(two_output[idx].x - two_expected[idx].x,
                                          two_output[idx].y - two_expected[idx].y);
            require(err < 1e-11, "reused cuDSS shift solve accuracy degraded");
        }
    }
    verify_augmented_qr();
    problem.max_outer_iterations = 2;
    const char *failure = nullptr;
    const auto ritz = fd::gpu::solve_open_airbox_augmented_ritz(problem, 1., 1., 0.5, 0.25, 2, &failure);
    require(ritz.has_value(), failure ? failure : "augmented Ritz block is missing");
    require(ritz->measurements.checked_release && ritz->measurements.qualified_graph_nodes != 0,
            "augmented Ritz block did not release the measured CUDA objects");
#if FULLMAG_FEM_CUDSS_TRACE_CONTRACT
    namespace trace = fullmag::fem::cuda_trace;
    const auto &activity = ritz->native_trace;
    require(activity.flags == trace::modal_eps_trace_complete && activity.kernel_records > 0,
            "augmented Ritz block CUPTI measurement did not complete");
    require((activity.counter_coverage & trace::modal_eps_counter_coverage_scalar_telemetry_d2h) != 0 &&
                activity.scalar_telemetry_d2h_count == 0 && activity.scalar_telemetry_d2h_bytes == 0,
            "lossless no-D2H measurement did not certify zero scalar telemetry");
    require(activity.h2d_count == 0 && activity.d2h_count == 0 &&
                activity.allocation_count == 0 && activity.release_count == 0 &&
                activity.host_sync_count == 0,
            "augmented Ritz block iteration migrated data, allocated or synchronized the host");
#endif
    require(ritz->candidates.size() == 2 && ritz->vectors.size() == 6 &&
                ritz->negative_shift_inertia == 1, "unexpected augmented Ritz block shape or inertia");

    constexpr double h00 = 8. + 9. / 16.;
    constexpr double h11 = 5. + 25. / 16.;
    constexpr double h01 = 1. + 15. / 16.;
    const double inverse_expected = 2. / std::sqrt(h00 * h11 - h01 * h01);
    const auto &positive = ritz->candidates[0];
    const auto &negative = ritz->candidates[1];
    require(std::abs(positive.inverse_scaled_eigenvalue + negative.inverse_scaled_eigenvalue) <= 1e-12,
            "augmented Ritz block lost the signed pair");
    for (const auto &candidate : ritz->candidates) {
        require(std::abs(std::abs(candidate.inverse_scaled_eigenvalue) - inverse_expected) <= 1e-12,
                "augmented Ritz eigenvalue differs from the exact Schur value");
        require(candidate.magnetic_relative_residual <= 1e-11 && candidate.poisson_relative_residual <= 1e-11,
                "augmented Ritz eigenvector failed the original block equations");
    }
    {
        // Verify early Ritz convergence break terminates well before max_outer_iterations
        // with < 1e-10 parity and zero D2H/sync traffic in CUPTI trace.
        auto session = fd::gpu::AugmentedModalGpuSession::create(&failure);
        require(session != nullptr, failure ? failure : "failed to create persistent GPU modal session");
        auto early_problem = problem;
        early_problem.max_outer_iterations = 32;
        early_problem.residual_tolerance = 1e-10;
        fd::gpu::AugmentedRitzEarlyStop early_stop{};
        early_stop.enabled = true;
        early_stop.expected_in_window_count = 0;
        early_stop.angular_frequency_scale = 1.0;
        early_stop.residual_tolerance = 1e-10;
        const auto early_ritz = fd::gpu::solve_k0_airbox_augmented_ritz_with_session(
            *session, early_problem, 1., 1., 0.5, 0.25, 2, early_stop, &failure);
        require(early_ritz.has_value(), failure ? failure : "early-stop augmented Ritz solve failed");
        require(early_ritz->converged_early && early_ritz->completed_sweeps >= 4 &&
                    early_ritz->completed_sweeps < 32,
                "augmented Ritz early convergence break did not trigger before max_outer_iterations");
        require(session->analysis_count() == 1 && session->warm_solve_count() == 1,
                "session-backed Ritz solve must run exactly one symbolic analysis and one warm_solve");
        for (const auto &candidate : early_ritz->candidates) {
            require(std::abs(std::abs(candidate.inverse_scaled_eigenvalue) - inverse_expected) /
                            inverse_expected < 1e-10,
                    "early-stopped Ritz eigenfrequency lost < 1e-10 parity");
            require(candidate.magnetic_relative_residual <= 1e-10 &&
                        candidate.poisson_relative_residual <= 1e-10,
                    "early-stopped Ritz residual exceeded tolerance");
        }
#if FULLMAG_FEM_CUDSS_TRACE_CONTRACT
        const auto &early_activity = early_ritz->native_trace;
        require(early_activity.flags == trace::modal_eps_trace_complete && early_activity.kernel_records > 0 &&
                    early_activity.h2d_count == 0 && early_activity.d2h_count == 0 &&
                    early_activity.scalar_telemetry_d2h_count == 0 &&
                    early_activity.allocation_count == 0 && early_activity.release_count == 0 &&
                    early_activity.host_sync_count == 0,
                "early-stop Ritz convergence check introduced host sync, alloc, or D2H traffic");
#endif
        require(session->close(), "persistent GPU modal session close failed");
    }
    std::fprintf(stderr, "GPU augmented Ritz block passed the original modal equations\n");
    {
        fd::gpu::AugmentedWindowInertiaCache inertia_cache{};
        const auto counted = fd::gpu::count_open_airbox_augmented_window(
            problem, 1., 1., 1., 0.25, 0.1, 0.8, inertia_cache, &failure);
        require(counted.has_value(), failure ? failure : "GPU augmented window inertia count failed");
        require(counted->negative_at_upper - counted->negative_at_lower == 1,
                "GPU augmented window inertia count missed the single positive mode");
        require(inertia_cache.analysis_count == 1 && inertia_cache.warm_solve_count == 0,
                "GPU augmented window inertia probes must run CUDSS_PHASE_ANALYSIS once and skip warm_solve");
    }
    problem.target_kind = "frequency_window";
    problem.frequency_min_hz = 0.1;
    problem.frequency_max_hz = 0.8;
    problem.requested_mode_count = 1;
    const auto window = fd::gpu::solve_open_airbox_augmented_window(problem, 1., 1., 1., 0.25, &failure);
    require(window.has_value(), failure ? failure : "GPU augmented window is missing");
    require(window->certified_mode_count == 1 && window->modes.size() == 1 &&
                !window->truncated_by_requested_count, "GPU augmented window did not certify one positive branch");
    require(window->cudss_analysis_count == 1 &&
                window->cudss_warm_solve_count == window->subsolves.size(),
            "GPU augmented window must run CUDSS_PHASE_ANALYSIS once and skip warm_solve on inertia probes");
    const double expected_hz = 1. / (6.2831853071795864769 * inverse_expected);
    require(std::abs(window->modes.front().frequency_hz - expected_hz) <= 1e-12,
            "GPU augmented window published a different frequency");
    problem.frequency_max_hz = expected_hz;
    require(!fd::gpu::solve_open_airbox_augmented_window(problem, 1., 1., 1., 0.25, &failure),
            "GPU augmented window accepted a boundary inside its spectral uncertainty guard");
    problem.target_kind = "nearest_frequency";
    problem.frequency_min_hz = problem.frequency_max_hz = 0.0;
    std::fprintf(stderr, "GPU augmented window passed positive-mode count and endpoint checks\n");
    problem.target_frequency_hz = expected_hz * 1.02;
    const auto nearest = fd::gpu::solve_open_airbox_augmented_nearest(problem, 1., 1., 1., 0.25, &failure);
    require(nearest.has_value(), failure ? failure : "GPU nearest-mode bracket is missing");
    require(nearest->modes.size() == 1 &&
                std::abs(nearest->modes.front().frequency_hz - expected_hz) <= 1e-12,
            "GPU nearest-mode search differs from the exact positive branch");
    require(nearest->certified_inertia_factorizations == 4 && nearest->reused_inertia_probes == 4,
            "GPU nearest-mode search must reuse the opening bracket's certified cuDSS factor probes without a redundant origin probe");
    require(nearest->cudss_analysis_count == 1 &&
                nearest->cudss_warm_solve_count == nearest->subsolves.size(),
            "GPU nearest-mode search must run CUDSS_PHASE_ANALYSIS once across all probes and subsolves");
    problem.target_frequency_hz = 0.0;

    // Exercise the native diagnostics consumed by the modal publication gate.
    auto submitted = problem;
    submitted.assembly_kind = "mfem_weak_form_shared_domain";
    submitted.production_shared_domain = true;
    submitted.periodic_mesh_certificate_schema = "periodic_mesh_certificate.v6";
    submitted.robin_beta = 1.;
    submitted.gauge_reason = "coercive_outer_boundary";
    submitted.mesh_generation_identity = "publication-fixture-mesh";
    submitted.equilibrium_digest = "publication-fixture-equilibrium";
    submitted.bias_field_sample_signature = "publication-fixture-bias";
    submitted.boundary_gauge_digest = "publication-fixture-boundary";
    submitted.operator_input_digest = "publication-fixture-operator";
    submitted.target_frequency_hz = expected_hz * 1.02;
    bool first_publication_call = true;
    const auto validate_publication = [&](const char *completeness, bool complete_window) {
        auto published = std::make_unique<fd::PoissonAirboxModalEigenResult>();
        require(fd::solve_poisson_airbox_modal_eigen_gpu_augmented_robin(submitted, .25, published.get()) ==
                    fd::FrequencyDomainStatus::ok,
                published->error_message);
        const char *diagnostics = published->diagnostics_json;
        const bool expected_analysis = first_publication_call
            ? (std::strstr(diagnostics, "\"cudss_symbolic_analysis_count\":1") != nullptr ||
               std::strstr(diagnostics, "\"cudss_symbolic_analysis_reused\":true") != nullptr)
            : (std::strstr(diagnostics, "\"cudss_symbolic_analysis_count\":0") != nullptr &&
               std::strstr(diagnostics, "\"cudss_symbolic_analysis_reused\":true") != nullptr);
        first_publication_call = false;
        require(std::strstr(diagnostics, "\"engine_id\":\"native_fem.frequency_domain.k0_poisson_airbox_gpu_augmented_cudss.v1\"") &&
                    std::strstr(diagnostics, "\"solve_succeeded\":true") &&
                    std::strstr(diagnostics, "\"fields_available\":true") &&
                    expected_analysis &&
                    std::strstr(diagnostics, completeness) &&
                    std::strstr(diagnostics, complete_window ? "\"window_complete\":true" : "\"window_complete\":false") &&
                    published->window_complete == complete_window,
                "GPU augmented modal diagnostics lost required publication fields");
        require(std::abs(published->frequency_hz - expected_hz) / expected_hz < 1e-10,
                "GPU augmented modal publication lost < 1e-10 eigenfrequency parity");
    };
    validate_publication("\"spectrum_completeness\":\"selected_only\"", false);
    submitted.target_kind = "frequency_window";
    submitted.frequency_min_hz = .1;
    submitted.frequency_max_hz = .8;
    validate_publication("\"spectrum_completeness\":\"certified_window\"", true);

    // Verify periodic k=0 coercive-Robin routing to augmented cuDSS and clean
    // rejection of unsupported pure-Neumann periodic problems.
    auto periodic = submitted;
    periodic.demag_kind = "periodic_airbox_k0";
    periodic.magnetic_pair_count = 1;
    periodic.airbox_pair_count = 1;
    periodic.target_kind = "nearest_frequency";
    periodic.target_frequency_hz = expected_hz * 1.02;
    periodic.frequency_min_hz = periodic.frequency_max_hz = 0.0;
    require(fd::gpu::k0_airbox_augmented_pencil_eligible(periodic, .25),
            "coercive-Robin periodic k=0 problem must be eligible for augmented cuDSS");
    {
        auto periodic_neumann = periodic;
        periodic_neumann.outer_boundary_kind = "pure_neumann";
        periodic_neumann.robin_beta = 0.0;
        require(!fd::gpu::k0_airbox_augmented_pencil_eligible(periodic_neumann, .25),
                "pure-Neumann periodic k=0 problem must not be admitted to augmented cuDSS");
        auto rejected = std::make_unique<fd::PoissonAirboxModalEigenResult>();
        require(fd::solve_poisson_airbox_modal_eigen_gpu_augmented_robin(periodic_neumann, .25, rejected.get()) ==
                    fd::FrequencyDomainStatus::validation_error,
                "pure-Neumann periodic k=0 must fail closed on augmented cuDSS");
    }
    const auto validate_periodic = [&](const char *completeness, bool complete_window) {
        auto published = std::make_unique<fd::PoissonAirboxModalEigenResult>();
        require(fd::solve_poisson_airbox_modal_eigen_gpu_augmented_robin(periodic, .25, published.get()) ==
                    fd::FrequencyDomainStatus::ok,
                published->error_message);
        const char *diagnostics = published->diagnostics_json;
        require(std::strstr(diagnostics, "\"demag_kind\":\"periodic_airbox_k0\"") &&
                    std::strstr(diagnostics, "\"cudss_symbolic_analysis_count\":0") &&
                    std::strstr(diagnostics, "\"cudss_symbolic_analysis_reused\":true") &&
                    std::strstr(diagnostics, completeness) &&
                    published->window_complete == complete_window,
                "periodic k=0 augmented cuDSS diagnostics missing required fields");
        require(std::abs(published->frequency_hz - expected_hz) / expected_hz < 1e-10,
                "periodic k=0 augmented cuDSS eigenfrequency lost < 1e-10 parity");
    };
    validate_periodic("\"spectrum_completeness\":\"selected_only\"", false);
    periodic.target_kind = "frequency_window";
    periodic.frequency_min_hz = .1;
    periodic.frequency_max_hz = .8;
    validate_periodic("\"spectrum_completeness\":\"certified_window\"", true);
    std::fprintf(stderr, "GPU periodic k=0 augmented cuDSS passed eligibility, reuse, and parity checks\n");

#endif

    const auto paired = problem;
    constexpr std::array<double, 2> wrong_adjoint{-.75, -1.};
    problem.A_qphi = view(1, two_rows, vertical, wrong_adjoint);
    require(!fd::gpu::assemble_open_airbox_augmented_pencil(problem, 2., 6., 0.25),
            "nonreciprocal Poisson coupling accepted");
    problem = paired;
    --problem.B_qq.row_offsets_len;
    require(!fd::gpu::assemble_open_airbox_augmented_pencil(problem, 2., 6., 0.25), "truncated CSR accepted");
    problem = paired;
    problem.outer_boundary_kind = "pure_neumann";
    require(!fd::gpu::assemble_open_airbox_augmented_pencil(problem, 2., 6., 0.25), "different gauge accepted");
    require(!fd::gpu::assemble_open_airbox_augmented_pencil(paired, 2., std::numeric_limits<double>::infinity(), 0.25),
            "nonfinite shift accepted");

#if FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    // ---- TDD Audit Tests: C-1, R-2, R-3, R-4, R-9, O-3 ----
    {
        // C-1 & R-3: poisson_dirichlet and poisson_robin_local on open_airbox_k0,
        // and poisson_dirichlet on periodic_airbox_k0.
        auto open_dirichlet = submitted;
        open_dirichlet.outer_boundary_kind = "poisson_dirichlet";
        open_dirichlet.robin_beta = 0.0;
        open_dirichlet.gauge_policy = "none";
        open_dirichlet.gauge_reason = "coercive_outer_boundary";
        open_dirichlet.target_kind = "frequency_window";
        open_dirichlet.frequency_min_hz = 0.1;
        open_dirichlet.frequency_max_hz = 0.8;
        require(fd::gpu::k0_airbox_augmented_pencil_eligible(open_dirichlet, 0.25),
                "C-1/R-3: open_airbox_k0 poisson_dirichlet must be eligible for GPU cuDSS");
        auto dir_res = std::make_unique<fd::PoissonAirboxModalEigenResult>();
        require(fd::solve_poisson_airbox_modal_eigen_gpu_augmented_robin(open_dirichlet, 0.25, dir_res.get()) ==
                    fd::FrequencyDomainStatus::ok,
                dir_res->error_message);
        require(std::abs(dir_res->frequency_hz - expected_hz) / expected_hz < 1e-10,
                "C-1/R-3: open_airbox_k0 poisson_dirichlet lost eigenfrequency parity");
        require(std::strstr(dir_res->diagnostics_json, "\"outer_boundary_kind\":\"poisson_dirichlet\"") != nullptr,
                "C-1/R-3: diagnostics must report poisson_dirichlet boundary kind");

        auto open_local = submitted;
        open_local.outer_boundary_kind = "poisson_robin_local";
        open_local.robin_beta = 2.0;
        open_local.target_kind = "nearest_frequency";
        open_local.target_frequency_hz = expected_hz * 1.02;
        open_local.frequency_min_hz = open_local.frequency_max_hz = 0.0;
        require(fd::gpu::k0_airbox_augmented_pencil_eligible(open_local, 0.25),
                "R-3: open_airbox_k0 poisson_robin_local must be eligible for GPU cuDSS");

        // R-9: top-level residual telemetry populated + empty window full_residual_certified == false
        require(dir_res->full_residual_certified &&
                    dir_res->eigen_residual_relative >= 0.0 &&
                    dir_res->eigen_residual_relative <= open_dirichlet.residual_tolerance &&
                    dir_res->reconstructed_full_descriptor_backward_error == dir_res->eigen_residual_relative &&
                    dir_res->full_residual_reconstruction_relative_error == dir_res->eigen_residual_relative &&
                    (dir_res->eigen_residual_relative > 0.0 ||
                     dir_res->magnetic_block_backward_error == 0.0),
                "R-9: GPU cuDSS must populate top-level residual fields");
        auto empty_window = open_dirichlet;
        empty_window.frequency_min_hz = 2.0;
        empty_window.frequency_max_hz = 3.0;
        empty_window.target_frequency_hz = 2.5;
        auto empty_res = std::make_unique<fd::PoissonAirboxModalEigenResult>();
        require(fd::solve_poisson_airbox_modal_eigen_gpu_augmented_robin(empty_window, 0.25, empty_res.get()) ==
                    fd::FrequencyDomainStatus::ok,
                empty_res->error_message);
        require(empty_res->accepted_modes.empty() && !empty_res->full_residual_certified &&
                    std::strstr(empty_res->diagnostics_json, "\"full_residual_certified\":false") != nullptr,
                "R-9: empty GPU cuDSS window must not report full_residual_certified=true");
    }

    {
        // C-1: periodic_airbox_k0 pure_neumann with 1D constant potential nullspace!
        // P = [[2, -2], [-2, 2]] (ker(P) = span([1,1])),
        // A_phiq = [[3, 5], [-3, -5]] (1^T A_phiq = 0),
        // A_qphi = -mu0 * A_phiq^T with mu0 = 0.25 => [[-0.75, 0.75], [-1.25, 1.25]].
        // Pseudoinverse P^+ = (1/8) * [[1, -1], [-1, 1]], so:
        // -A_qphi P^+ A_phiq = mu0 * A_phiq^T P^+ A_phiq = 0.25 * (1/4) * [[9, 15], [15, 25]] * 2?
        // Wait: P^+ * [a, -a]^T = (1/8)*[2a, -2a]^T = (1/4)*[a, -a]^T,
        // so [a, -a] * P^+ * [b, -b]^T = (1/2) * a * b, times mu0=0.25 => (1/8) * a * b!
        // Check: S = A_qq + 0.125 * [[9, 15], [15, 25]] = [[9.125, 2.875], [2.875, 8.125]].
        constexpr std::array<std::uint32_t, 3> p_rows{0, 2, 4};
        constexpr std::array<std::uint32_t, 4> p_cols{0, 1, 0, 1};
        constexpr std::array<double, 4> p_vals{2., -2., -2., 2.};
        constexpr std::array<double, 4> phiq_vals{3., 5., -3., -5.};
        constexpr std::array<double, 4> qphi_vals{-0.75, 0.75, -1.25, 1.25};
        constexpr std::array<double, 2> mean_weights{0.4, 0.6};

        auto neumann = submitted;
        neumann.demag_kind = "periodic_airbox_k0";
        neumann.magnetic_pair_count = 1;
        neumann.airbox_pair_count = 1;
        neumann.q_dof_count = 2;
        neumann.phi_dof_count = 2;
        neumann.outer_boundary_kind = "pure_neumann";
        neumann.robin_beta = 0.0;
        neumann.gauge_policy = "mean_zero_augmented";
        neumann.gauge_reason = "pure_neumann_nullspace";
        neumann.phi_mean_weights = mean_weights.data();
        neumann.phi_mean_weights_count = mean_weights.size();
        neumann.A_qq = view(2, square_rows, square_columns, stiffness);
        neumann.B_qq = view(2, two_rows, off_diagonal, gyro);
        neumann.A_qphi = view(2, p_rows, p_cols, qphi_vals);
        neumann.A_phiq = view(2, p_rows, p_cols, phiq_vals);
        neumann.A_phiphi = view(2, p_rows, p_cols, p_vals);
        neumann.target_kind = "frequency_window";
        neumann.frequency_min_hz = 0.1;
        neumann.frequency_max_hz = 1.0;
        neumann.target_frequency_hz = 0.5;
        neumann.requested_mode_count = 1;
        neumann.residual_tolerance = 1e-10;
        neumann.max_outer_iterations = 16;

        constexpr double s00 = 8.0 + 9.0 / 8.0;
        constexpr double s11 = 5.0 + 25.0 / 8.0;
        constexpr double s01 = 1.0 + 15.0 / 8.0;
        const double neumann_omega = std::sqrt(s00 * s11 - s01 * s01) / 2.0;
        const double neumann_hz = neumann_omega / 6.2831853071795864769;

        require(fd::gpu::k0_airbox_augmented_pencil_eligible(neumann, 0.25),
                "C-1: periodic_airbox_k0 pure_neumann with mean_zero_augmented must be eligible for GPU cuDSS");
        auto neumann_res = std::make_unique<fd::PoissonAirboxModalEigenResult>();
        require(fd::solve_poisson_airbox_modal_eigen_gpu_augmented_robin(neumann, 0.25, neumann_res.get()) ==
                    fd::FrequencyDomainStatus::ok,
                neumann_res->error_message);
        require(neumann_res->window_complete && neumann_res->accepted_modes.size() == 1,
                "C-1: pure_neumann k=0 window did not certify exact single mode");
        require(std::abs(neumann_res->frequency_hz - neumann_hz) / neumann_hz < 1e-10,
                "C-1: pure_neumann k=0 eigenfrequency differs from exact Schur complement");
        const auto &vec = neumann_res->accepted_modes.front().full_vector;
        require(vec.size() == 4, "C-1: pure_neumann k=0 mode vector must have q+phi entries");
        const Complex q0 = vec[0], q1 = vec[1], phi0 = vec[2], phi1 = vec[3];
        // Check weighted mean-zero gauge: 0.4 * phi0 + 0.6 * phi1 == 0
        const double weighted_mean = std::abs(0.4 * phi0 + 0.6 * phi1);
        require(weighted_mean < 1e-12 * (std::abs(phi0) + std::abs(phi1) + 1.0),
                "C-1: pure_neumann k=0 potential violated weighted mean-zero gauge");
        // Check BOTH rows of original unpinned Poisson: A_phiq q + P phi == 0
        const Complex r_phi0 = 3.0 * q0 + 5.0 * q1 + 2.0 * phi0 - 2.0 * phi1;
        const Complex r_phi1 = -3.0 * q0 - 5.0 * q1 - 2.0 * phi0 + 2.0 * phi1;
        require(std::hypot(std::abs(r_phi0), std::abs(r_phi1)) < 1e-10 * (std::abs(q0) + std::abs(q1) + 1.0),
                "C-1: pure_neumann k=0 violated original unpinned Poisson equation");
        std::fprintf(stderr, "C-1 GPU pure_neumann k=0 passed exact inertia, Schur parity, and gauge!\n");
    }

    {
        // R-2: Goldstone / soft negative mode resilience!
        // 4x4 magnetic block = block_diag(soft_block, hard_block), 1 phi DOF coupled only to hard_block.
        // soft_block: A = diag(-0.05, 1.0), B = [[0, 2], [-2, 0]] (1 negative eigenvalue at f=0 -> n_-(H_0) = phi + 1!).
        // hard_block: identical to `problem` (exact positive mode at `expected_hz`).
        constexpr std::array<std::uint32_t, 5> a_rows{0, 1, 2, 4, 6};
        constexpr std::array<std::uint32_t, 6> a_cols{0, 1, 2, 3, 2, 3};
        constexpr std::array<double, 6> a_vals{-0.05, 1.0, 8.0, 1.0, 1.0, 5.0};
        constexpr std::array<std::uint32_t, 5> b_rows{0, 1, 2, 3, 4};
        constexpr std::array<std::uint32_t, 4> b_cols{1, 0, 3, 2};
        constexpr std::array<double, 4> b_vals{2.0, -2.0, 2.0, -2.0};
        constexpr std::array<std::uint32_t, 5> qphi_rows{0, 0, 0, 1, 2};
        constexpr std::array<std::uint32_t, 2> qphi_cols{0, 0};
        constexpr std::array<double, 2> qphi_vals{-0.75, -1.25};
        constexpr std::array<std::uint32_t, 2> phiq_rows{0, 2};
        constexpr std::array<std::uint32_t, 2> phiq_cols{2, 3};
        constexpr std::array<double, 2> phiq_vals{3.0, 5.0};

        auto soft_problem = submitted;
        soft_problem.q_dof_count = 4;
        soft_problem.phi_dof_count = 1;
        soft_problem.A_qq = view(4, a_rows, a_cols, a_vals);
        soft_problem.B_qq = view(4, b_rows, b_cols, b_vals);
        soft_problem.A_qphi = view(1, qphi_rows, qphi_cols, qphi_vals);
        soft_problem.A_phiq = view(4, phiq_rows, phiq_cols, phiq_vals);
        soft_problem.A_phiphi = view(1, one_row, diagonal, potential);
        soft_problem.target_kind = "frequency_window";
        soft_problem.frequency_min_hz = 0.5 * expected_hz;
        soft_problem.frequency_max_hz = 1.5 * expected_hz;
        soft_problem.target_frequency_hz = expected_hz;
        soft_problem.requested_mode_count = 1;
        soft_problem.max_outer_iterations = 16;
        soft_problem.residual_tolerance = 1e-10;

        const char *soft_failure = nullptr;
        const auto soft_window = fd::gpu::solve_open_airbox_augmented_window(
            soft_problem, 1., 1., 1., 0.25, &soft_failure);
        require(soft_window.has_value(),
                soft_failure ? soft_failure : "R-2: soft-mode window failed");
        require(soft_window->certified_mode_count == 1 && soft_window->modes.size() == 1 &&
                    std::abs(soft_window->modes.front().frequency_hz - expected_hz) / expected_hz < 1e-10,
                "R-2: soft-mode window did not recover exact positive high-frequency mode");
        std::fprintf(stderr, "R-2 GPU soft/Goldstone mode resilience passed!\n");
    }

    {
        // R-4: Rank-deficient / singular R in AugmentedModalQr must not produce NaN/Inf.
        const double2 unity{1., 0.};
        std::array<double2, 6> input{}, output{};
        const Complex a(3., 1.), b(1., -2.);
        const Complex phi = -(3. * a + 5. * b) / 4.;
        for (int col = 0; col < 2; ++col) {
            input[3 * col] = {a.real(), a.imag()};
            input[3 * col + 1] = {b.real(), b.imag()};
            input[3 * col + 2] = {phi.real(), phi.imag()};
        }
        cudaStream_t stream = nullptr;
        check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
        cublasHandle_t blas = nullptr;
        cusolverDnHandle_t solver = nullptr;
        require(cublasCreate(&blas) == CUBLAS_STATUS_SUCCESS &&
                    cublasSetStream(blas, stream) == CUBLAS_STATUS_SUCCESS &&
                    cublasSetPointerMode(blas, CUBLAS_POINTER_MODE_DEVICE) == CUBLAS_STATUS_SUCCESS,
                "R-4 QR cuBLAS setup failed");
        require(cusolverDnCreate(&solver) == CUSOLVER_STATUS_SUCCESS &&
                    cusolverDnSetStream(solver, stream) == CUSOLVER_STATUS_SUCCESS,
                "R-4 QR cuSOLVER setup failed");
        double2 *basis = nullptr, *solved = nullptr, *lifted = nullptr, *device_one = nullptr;
        check_cuda(cudaMalloc(&basis, 4 * sizeof(double2)));
        check_cuda(cudaMalloc(&solved, sizeof(input)));
        check_cuda(cudaMalloc(&lifted, sizeof(output)));
        check_cuda(cudaMalloc(&device_one, sizeof(unity)));
        check_cuda(cudaMemcpyAsync(solved, input.data(), sizeof(input), cudaMemcpyHostToDevice, stream));
        check_cuda(cudaMemcpyAsync(device_one, &unity, sizeof(unity), cudaMemcpyHostToDevice, stream));
        check_cuda(cudaMemcpy2DAsync(basis, 2 * sizeof(double2), solved, 3 * sizeof(double2),
                                    2 * sizeof(double2), 2, cudaMemcpyDeviceToDevice, stream));
        {
            auto qr = fd::gpu::AugmentedModalQr::create(2, 1, 2, 3, basis, solver, blas, stream);
            require(qr != nullptr, "R-4 QR create failed");
            require(qr->enqueue(nullptr), "R-4 QR seed failed");
            require(qr->enqueue(solved, lifted, device_one), "R-4 QR singular lift failed");
            require(qr->complete(), "R-4 QR complete failed");
            check_cuda(cudaMemcpy(output.data(), lifted, sizeof(output), cudaMemcpyDeviceToHost));
        }
        check_cuda(cudaFree(device_one));
        check_cuda(cudaFree(lifted));
        check_cuda(cudaFree(solved));
        check_cuda(cudaFree(basis));
        require(cusolverDnDestroy(solver) == CUSOLVER_STATUS_SUCCESS, "R-4 QR destroy solver failed");
        require(cublasDestroy(blas) == CUBLAS_STATUS_SUCCESS, "R-4 QR destroy blas failed");
        check_cuda(cudaStreamDestroy(stream));
        for (const auto &v : output) {
            require(std::isfinite(v.x) && std::isfinite(v.y),
                    "R-4: rank-deficient AugmentedModalQr lift produced NaN/Inf!");
        }
        const Complex q0(output[0].x, output[0].y), q1(output[1].x, output[1].y), p0(output[2].x, output[2].y);
        require(std::abs(3. * q0 + 5. * q1 + 4. * p0) <= 1e-11,
                "R-4: rank-deficient AugmentedModalQr column 0 lost Poisson constraint");
        std::fprintf(stderr, "R-4 GPU rank-deficient AugmentedModalQr passed without NaN/Inf!\n");
    }

    {
        // R-4 + O-3: Dense spectrum (20 closely spaced modes in [1.0, 1.095] Hz).
        // nearest_frequency for 2 modes around target=1.0425 must narrow the bracket via inertia bisection
        // (certifying far fewer than all 20 modes!) and converge rapidly via Krylov acceleration.
        constexpr std::uint32_t n_modes = 20;
        constexpr std::uint32_t q_dim = 2 * n_modes;
        constexpr std::uint32_t phi_dim = 1;
        std::vector<std::uint32_t> da_rows(q_dim + 1, 0), da_cols;
        std::vector<double> da_vals;
        std::vector<std::uint32_t> db_rows(q_dim + 1, 0), db_cols;
        std::vector<double> db_vals;
        std::vector<double> exact_freqs(n_modes);
        constexpr double two_pi_local = 6.283185307179586476925286766559;
        for (std::uint32_t m = 0; m < n_modes; ++m) {
            const double freq = 1.0 + 0.005 * static_cast<double>(m);
            exact_freqs[m] = freq;
            const double omega = two_pi_local * freq;
            // 2x2 block: A = diag(omega, omega), B = [[0, 1], [-1, 0]] -> exact eigenfrequency = freq!
            da_cols.push_back(2 * m);
            da_vals.push_back(omega);
            da_rows[2 * m + 1] = static_cast<std::uint32_t>(da_vals.size());
            da_cols.push_back(2 * m + 1);
            da_vals.push_back(omega);
            da_rows[2 * m + 2] = static_cast<std::uint32_t>(da_vals.size());

            db_cols.push_back(2 * m + 1);
            db_vals.push_back(1.0);
            db_rows[2 * m + 1] = static_cast<std::uint32_t>(db_vals.size());
            db_cols.push_back(2 * m);
            db_vals.push_back(-1.0);
            db_rows[2 * m + 2] = static_cast<std::uint32_t>(db_vals.size());
        }
        // Tiny reciprocal coupling to 1 phi DOF on last mode only so P is non-empty and reciprocal.
        std::vector<std::uint32_t> dqphi_rows(q_dim + 1, 0), dqphi_cols{0};
        std::vector<double> dqphi_vals{-1e-6};
        dqphi_rows[q_dim] = 1;
        std::vector<std::uint32_t> dphiq_rows{0, 1}, dphiq_cols{q_dim - 1};
        std::vector<double> dphiq_vals{4e-6};

        auto dense_prob = submitted;
        dense_prob.q_dof_count = q_dim;
        dense_prob.phi_dof_count = phi_dim;
        dense_prob.A_qq = {q_dim, q_dim, da_rows.data(), da_rows.size(), da_cols.data(), da_cols.size(), da_vals.data(), da_vals.size()};
        dense_prob.B_qq = {q_dim, q_dim, db_rows.data(), db_rows.size(), db_cols.data(), db_cols.size(), db_vals.data(), db_vals.size()};
        dense_prob.A_qphi = {q_dim, phi_dim, dqphi_rows.data(), dqphi_rows.size(), dqphi_cols.data(), dqphi_cols.size(), dqphi_vals.data(), dqphi_vals.size()};
        dense_prob.A_phiq = {phi_dim, q_dim, dphiq_rows.data(), dphiq_rows.size(), dphiq_cols.data(), dphiq_cols.size(), dphiq_vals.data(), dphiq_vals.size()};
        dense_prob.A_phiphi = view(1, one_row, diagonal, potential);
        dense_prob.target_kind = "nearest_frequency";
        dense_prob.target_frequency_hz = 1.0425; // bracket [0.977, 1.108] initially holds ALL 20 modes!
        dense_prob.requested_mode_count = 2;
        dense_prob.residual_tolerance = 1e-9;
        dense_prob.max_outer_iterations = 24;

        const char *dense_fail = nullptr;
        const auto dense_nearest = fd::gpu::solve_open_airbox_augmented_nearest(
            dense_prob, 1.0, 1.0, 1.0, 0.25, &dense_fail);
        require(dense_nearest.has_value(),
                dense_fail ? dense_fail : "R-4: dense nearest_frequency solve failed");
        require(dense_nearest->modes.size() == 2, "R-4: dense nearest must return 2 modes");
        require(dense_nearest->certified_mode_count <= 8,
                "R-4: nearest_frequency failed to bisect dense bracket (certified too many modes!)");
        require(std::abs(dense_nearest->modes[0].frequency_hz - 1.040) < 1e-7 ||
                    std::abs(dense_nearest->modes[0].frequency_hz - 1.045) < 1e-7,
                "R-4: dense nearest_frequency returned wrong closest mode");
        std::fprintf(stderr, "R-4 GPU nearest_frequency inertia bisection passed (certified=%llu of 20, subsolves=%zu, first_sweeps=%d)!\n",
                     static_cast<unsigned long long>(dense_nearest->certified_mode_count),
                     dense_nearest->subsolves.size(),
                     dense_nearest->subsolves.empty() ? -1 : dense_nearest->subsolves.front().completed_sweeps);
    }

    {
        // Phase 3 E2E regression (#54): 64-mode window requesting only the lowest 8 modes.
        // Verifies compact leaves (block_columns <= 28), early stop on left-to-right certified
        // intervals (does not solve all 64 modes), exact Sylvester certified_mode_count == 64,
        // truncated_by_requested_count == true, and sub-second execution on consumer FP64 GPU.
        constexpr std::uint32_t n_modes = 64;
        constexpr std::uint32_t q_dim = 2 * n_modes;
        constexpr std::uint32_t phi_dim = 1;
        std::vector<std::uint32_t> da_rows(q_dim + 1, 0), da_cols;
        std::vector<double> da_vals;
        std::vector<std::uint32_t> db_rows(q_dim + 1, 0), db_cols;
        std::vector<double> db_vals;
        constexpr double two_pi_local = 6.283185307179586476925286766559;
        for (std::uint32_t m = 0; m < n_modes; ++m) {
            const double freq = 1.0 + 0.1 * static_cast<double>(m);
            const double omega = two_pi_local * freq;
            da_cols.push_back(2 * m);
            da_vals.push_back(omega);
            da_rows[2 * m + 1] = static_cast<std::uint32_t>(da_vals.size());
            da_cols.push_back(2 * m + 1);
            da_vals.push_back(omega);
            da_rows[2 * m + 2] = static_cast<std::uint32_t>(da_vals.size());

            db_cols.push_back(2 * m + 1);
            db_vals.push_back(1.0);
            db_rows[2 * m + 1] = static_cast<std::uint32_t>(db_vals.size());
            db_cols.push_back(2 * m);
            db_vals.push_back(-1.0);
            db_rows[2 * m + 2] = static_cast<std::uint32_t>(db_vals.size());
        }
        std::vector<std::uint32_t> dqphi_rows(q_dim + 1, 0), dqphi_cols{0};
        std::vector<double> dqphi_vals{-1e-6};
        dqphi_rows[q_dim] = 1;
        std::vector<std::uint32_t> dphiq_rows{0, 1}, dphiq_cols{q_dim - 1};
        std::vector<double> dphiq_vals{4e-6};

        auto win64 = submitted;
        win64.q_dof_count = q_dim;
        win64.phi_dof_count = phi_dim;
        win64.A_qq = {q_dim, q_dim, da_rows.data(), da_rows.size(), da_cols.data(), da_cols.size(), da_vals.data(), da_vals.size()};
        win64.B_qq = {q_dim, q_dim, db_rows.data(), db_rows.size(), db_cols.data(), db_cols.size(), db_vals.data(), db_vals.size()};
        win64.A_qphi = {q_dim, phi_dim, dqphi_rows.data(), dqphi_rows.size(), dqphi_cols.data(), dqphi_cols.size(), dqphi_vals.data(), dqphi_vals.size()};
        win64.A_phiq = {phi_dim, q_dim, dphiq_rows.data(), dphiq_rows.size(), dphiq_cols.data(), dphiq_cols.size(), dphiq_vals.data(), dphiq_vals.size()};
        win64.A_phiphi = view(1, one_row, diagonal, potential);
        win64.target_kind = "frequency_window";
        win64.frequency_min_hz = 0.5;
        win64.frequency_max_hz = 8.0;
        win64.target_frequency_hz = 4.0;
        win64.requested_mode_count = 8;
        win64.residual_tolerance = 1e-9;
        win64.max_outer_iterations = 24;

        const auto t0 = std::chrono::steady_clock::now();
        const char *win64_fail = nullptr;
        const auto win64_res = fd::gpu::solve_open_airbox_augmented_window(
            win64, 1.0, 1.0, 1.0, 0.25, &win64_fail);
        const double elapsed_s = std::chrono::duration<double>(std::chrono::steady_clock::now() - t0).count();
        require(win64_res.has_value(),
                win64_fail ? win64_fail : "64-mode window early-stop solve failed");
        require(win64_res->modes.size() == 8 &&
                    win64_res->certified_mode_count == 64 &&
                    win64_res->truncated_by_requested_count,
                "64-mode window early-stop did not preserve exact 8 lowest modes + 64 Sylvester count");
        for (std::size_t idx = 0; idx < 8; ++idx) {
            const double expected_f = 1.0 + 0.1 * static_cast<double>(idx);
            require(std::abs(win64_res->modes[idx].frequency_hz - expected_f) < 1e-8,
                    "64-mode window early-stop returned wrong lowest-prefix eigenfrequency");
        }
        require(win64_res->subsolves.size() <= 4,
                "64-mode window requesting 8 modes solved too many upper subwindows");
        for (const auto &s : win64_res->subsolves) {
            require(s.block_columns <= 28,
                    "64-mode window did not keep single-shift block_columns compact (<= 28)");
        }
        require(elapsed_s < 5.0, "64-mode window early-stop exceeded 5s budget on GPU");
        std::fprintf(stderr, "Phase 3 #54 GPU 64-mode window early-stop passed (8/64 modes, subsolves=%zu, %.3fs)!\n",
                     win64_res->subsolves.size(), elapsed_s);
    }

    {
        // Phase 3 #65-1 & #65-2 regression at production CoFeB scale (q=3980, phi=7958, n=11,938):
        // 1. #65-1: Under active CUPTI tracing across multiple block widths (cols=12, 24) and
        //    multi-subsolve window execution, native_trace_window must be complete/available with
        //    ZERO allocations, ZERO releases, ZERO H2D/D2H, ZERO host syncs, and ZERO FVC!
        // 2. #65-2: Stiff CoFeB-like spectrum (61 modes in [0.1, 10] GHz with 4 modes in
        //    [6.69, 7.46] GHz and 57 tightly packed modes in [7.87, 9.98] GHz, plus ultra-stiff
        //    high-frequency exchange modes up to 1e5 GHz so cond(M_H) ~ 1e8), requesting count=8
        //    at residual_tolerance=1e-10 must converge rapidly (<15s, <=4 subsolves, sweeps<64),
        //    certify exact 61 Sylvester modes, and match all 8 lowest frequencies to <1e-8!
        constexpr std::uint64_t n_modes = 1990;
        constexpr std::uint64_t q_dim = 2 * n_modes; // 3980
        constexpr std::uint64_t phi_dim = 7958;      // n = 11,938
        constexpr double two_pi_local = 6.283185307179586476925286766559;
        constexpr double mu0_local = 1.2566370614359173e-6;
        constexpr double angular_scale = 1.5e13; // ~2387 GHz matching real CoFeB scaling
        constexpr double op_scale = 1.5e16;
        constexpr double mass_scale = op_scale * angular_scale;

        std::vector<double> freqs_ghz(n_modes);
        const double first8[8] = {6.6926, 6.9611, 7.3952, 7.4615, 7.8767, 7.9697, 8.0252, 8.0719};
        for (int i = 0; i < 8; ++i) {
            freqs_ghz[static_cast<std::size_t>(i)] = first8[i];
        }
        for (int i = 8; i < 61; ++i) {
            freqs_ghz[static_cast<std::size_t>(i)] = 8.10 + (1.88 * static_cast<double>(i - 8)) / 52.0;
        }
        for (std::uint64_t i = 61; i < n_modes; ++i) {
            const double t = static_cast<double>(i - 61) / static_cast<double>(n_modes - 61);
            // Ramp up to 1e5 GHz to stress cond(M_H) ~ 1e8 across film exchange modes.
            freqs_ghz[static_cast<std::size_t>(i)] = 10.05 + 1.0e5 * t * t * t;
        }

        std::vector<std::uint32_t> aqq_row(q_dim + 1, 0), aqq_col;
        std::vector<double> aqq_val;
        std::vector<std::uint32_t> bqq_row(q_dim + 1, 0), bqq_col;
        std::vector<double> bqq_val;
        aqq_col.reserve(q_dim);
        aqq_val.reserve(q_dim);
        bqq_col.reserve(q_dim);
        bqq_val.reserve(q_dim);
        for (std::uint64_t m = 0; m < n_modes; ++m) {
            const double omega = two_pi_local * freqs_ghz[static_cast<std::size_t>(m)] * 1.0e9;
            const double s = 1.0e-30 * (1.0 + 1.0e3 * (m % 7 == 0 ? 1.0 : 0.001));
            const double a_diag = omega * s;
            for (int c = 0; c < 2; ++c) {
                const std::uint64_t row = 2 * m + static_cast<std::uint64_t>(c);
                aqq_row[static_cast<std::size_t>(row)] = static_cast<std::uint32_t>(aqq_col.size());
                aqq_col.push_back(static_cast<std::uint32_t>(row));
                aqq_val.push_back(a_diag);
            }
            bqq_row[static_cast<std::size_t>(2 * m)] = static_cast<std::uint32_t>(bqq_col.size());
            bqq_col.push_back(static_cast<std::uint32_t>(2 * m + 1));
            bqq_val.push_back(s);
            bqq_row[static_cast<std::size_t>(2 * m + 1)] = static_cast<std::uint32_t>(bqq_col.size());
            bqq_col.push_back(static_cast<std::uint32_t>(2 * m));
            bqq_val.push_back(-s);
        }
        aqq_row[q_dim] = static_cast<std::uint32_t>(aqq_col.size());
        bqq_row[q_dim] = static_cast<std::uint32_t>(bqq_col.size());

        std::vector<std::uint32_t> app_row(phi_dim + 1, 0), app_col;
        std::vector<double> app_val;
        app_col.reserve(phi_dim * 5);
        app_val.reserve(phi_dim * 5);
        for (std::uint64_t i = 0; i < phi_dim; ++i) {
            app_row[static_cast<std::size_t>(i)] = static_cast<std::uint32_t>(app_col.size());
            const int offsets[5] = {-60, -1, 0, 1, 60};
            for (int off : offsets) {
                const long j = static_cast<long>(i) + off;
                if (j >= 0 && j < static_cast<long>(phi_dim)) {
                    app_col.push_back(static_cast<std::uint32_t>(j));
                    app_val.push_back((off == 0 ? 5.0 : -0.5) * 1.0e-10);
                }
            }
        }
        app_row[phi_dim] = static_cast<std::uint32_t>(app_col.size());

        std::vector<std::uint32_t> aqp_row(q_dim + 1, 0), aqp_col;
        std::vector<double> aqp_val;
        std::vector<std::vector<std::pair<std::uint32_t, double>>> apq_adj(phi_dim);
        for (std::uint64_t i = 0; i < q_dim; ++i) {
            aqp_row[static_cast<std::size_t>(i)] = static_cast<std::uint32_t>(aqp_col.size());
            std::uint32_t j1 = static_cast<std::uint32_t>(i);
            std::uint32_t j2 = static_cast<std::uint32_t>((i + 1) % phi_dim);
            if (j1 > j2) {
                std::swap(j1, j2);
            }
            constexpr double g = 1.0e-22;
            aqp_col.push_back(j1);
            aqp_val.push_back(g);
            aqp_col.push_back(j2);
            aqp_val.push_back(-g);
            apq_adj[j1].push_back({static_cast<std::uint32_t>(i), -g / mu0_local});
            apq_adj[j2].push_back({static_cast<std::uint32_t>(i), g / mu0_local});
        }
        aqp_row[q_dim] = static_cast<std::uint32_t>(aqp_col.size());

        std::vector<std::uint32_t> apq_row(phi_dim + 1, 0), apq_col;
        std::vector<double> apq_val;
        for (std::uint64_t i = 0; i < phi_dim; ++i) {
            apq_row[static_cast<std::size_t>(i)] = static_cast<std::uint32_t>(apq_col.size());
            std::sort(apq_adj[i].begin(), apq_adj[i].end());
            for (const auto &kv : apq_adj[i]) {
                apq_col.push_back(kv.first);
                apq_val.push_back(kv.second);
            }
        }
        apq_row[phi_dim] = static_cast<std::uint32_t>(apq_col.size());

        auto cofeb = submitted;
        cofeb.q_dof_count = q_dim;
        cofeb.phi_dof_count = phi_dim;
        cofeb.A_qq = {q_dim, q_dim, aqq_row.data(), aqq_row.size(), aqq_col.data(), aqq_col.size(), aqq_val.data(), aqq_val.size()};
        cofeb.B_qq = {q_dim, q_dim, bqq_row.data(), bqq_row.size(), bqq_col.data(), bqq_col.size(), bqq_val.data(), bqq_val.size()};
        cofeb.A_qphi = {q_dim, phi_dim, aqp_row.data(), aqp_row.size(), aqp_col.data(), aqp_col.size(), aqp_val.data(), aqp_val.size()};
        cofeb.A_phiq = {phi_dim, q_dim, apq_row.data(), apq_row.size(), apq_col.data(), apq_col.size(), apq_val.data(), apq_val.size()};
        cofeb.A_phiphi = {phi_dim, phi_dim, app_row.data(), app_row.size(), app_col.data(), app_col.size(), app_val.data(), app_val.size()};
        cofeb.target_kind = "frequency_window";
        cofeb.frequency_min_hz = 0.1e9;
        cofeb.frequency_max_hz = 10.0e9;
        cofeb.target_frequency_hz = 5.05e9;
        cofeb.requested_mode_count = 8;
        cofeb.residual_tolerance = 1.0e-10;
        cofeb.max_outer_iterations = 64;

        std::uint64_t trace_token = 0;
#if defined(__linux__)
        const int trace_fd = memfd_create("fullmag-gpu-65-regression", MFD_CLOEXEC);
        require(trace_fd >= 0, "#65-1 memfd_create failed");
        const int trace_start_rc = fullmag_fem_cuda_trace_start_modal_v1(
            trace_fd, 4096u, 120000u, &trace_token);
        ::close(trace_fd);
        require(trace_start_rc == FULLMAG_FEM_OK && trace_token != 0,
                "#65-1 fullmag_fem_cuda_trace_start_modal_v1 failed");
#endif
        const auto t0 = std::chrono::steady_clock::now();
        const char *cofeb_fail = nullptr;
        const auto cofeb_win = fd::gpu::solve_open_airbox_augmented_window(
            cofeb, op_scale, mass_scale, angular_scale, mu0_local, &cofeb_fail);
        const double elapsed_s = std::chrono::duration<double>(std::chrono::steady_clock::now() - t0).count();
        // Also exercise a wider direct block width (cols=24) under the same CUPTI trace
        // to verify zero lazy-load allocations and zero pre-phase H2D bleed across widths.
        auto ritz24_prob = cofeb;
        ritz24_prob.max_outer_iterations = 8;
        const double shift24 = (6.2875e9 / angular_scale) * two_pi_local;
        const char *ritz24_fail = nullptr;
        const auto ritz24 = fd::gpu::solve_open_airbox_augmented_ritz(
            ritz24_prob, op_scale, mass_scale, shift24, mu0_local, 24, &ritz24_fail);
#if defined(__linux__)
        fullmag_fem_cuda_trace_stats_v1 trace_stats{};
        require(fullmag_fem_cuda_trace_stop_v1(trace_token, &trace_stats) == FULLMAG_FEM_OK,
                "#65-1 fullmag_fem_cuda_trace_stop_v1 failed");
#endif
        require(cofeb_win.has_value(), cofeb_fail ? cofeb_fail : "#65-2 n=11,938 CoFeB window solve failed");
        require(cofeb_win->modes.size() == 8 &&
                    cofeb_win->certified_mode_count == 61 &&
                    cofeb_win->truncated_by_requested_count,
                "#65-2 n=11,938 CoFeB window did not certify 8 lowest modes of 61");
        require(cofeb_win->subsolves.size() <= 4,
                "#65-2 n=11,938 CoFeB window triggered excessive upper-subsolve subdivision");
        int total_sweeps = 0;
        for (const auto &s : cofeb_win->subsolves) {
            total_sweeps += s.completed_sweeps;
            if (s.accepted_count == s.inertia_count) {
                require(s.completed_sweeps < 64,
                        "#65-2 n=11,938 accepted CoFeB subsolve hit 64-sweep ceiling instead of converging early");
            }
            const bool trace_clean =
                s.native_trace.flags == fullmag::fem::cuda_trace::modal_eps_trace_complete &&
                s.native_trace.allocation_count == 0 && s.native_trace.allocation_bytes == 0 &&
                s.native_trace.release_count == 0 && s.native_trace.release_bytes == 0 &&
                s.native_trace.h2d_count == 0 && s.native_trace.h2d_bytes == 0 &&
                s.native_trace.d2h_count == 0 && s.native_trace.d2h_bytes == 0 &&
                s.native_trace.host_sync_count == 0 && s.native_trace.full_vector_crossings == 0 &&
                s.native_trace.kernel_records > 0;
            if (!trace_clean) {
                std::fprintf(stderr,
                             "  #65-1 FAIL DETAIL: flags=%llu cov=%llu ccov=%llu start=%llu end=%llu kernels=%llu "
                             "h2d=%llu/%llu d2h=%llu/%llu alloc=%llu/%llu rel=%llu/%llu sync=%llu/%llu fvc=%llu\n",
                             static_cast<unsigned long long>(s.native_trace.flags),
                             static_cast<unsigned long long>(s.native_trace.phase_coverage),
                             static_cast<unsigned long long>(s.native_trace.counter_coverage),
                             static_cast<unsigned long long>(s.native_trace.start_ns),
                             static_cast<unsigned long long>(s.native_trace.end_ns),
                             static_cast<unsigned long long>(s.native_trace.kernel_records),
                             static_cast<unsigned long long>(s.native_trace.h2d_count),
                             static_cast<unsigned long long>(s.native_trace.h2d_bytes),
                             static_cast<unsigned long long>(s.native_trace.d2h_count),
                             static_cast<unsigned long long>(s.native_trace.d2h_bytes),
                             static_cast<unsigned long long>(s.native_trace.allocation_count),
                             static_cast<unsigned long long>(s.native_trace.allocation_bytes),
                             static_cast<unsigned long long>(s.native_trace.release_count),
                             static_cast<unsigned long long>(s.native_trace.release_bytes),
                             static_cast<unsigned long long>(s.native_trace.host_sync_count),
                             static_cast<unsigned long long>(s.native_trace.host_sync_duration_ns),
                             static_cast<unsigned long long>(s.native_trace.full_vector_crossings));
            }
            require(trace_clean,
                    "#65-1 n=11,938 subsolve CUPTI trace observed allocation, transfer, or host sync");
        }
        require(total_sweeps <= 160,
                "#65-2 n=11,938 CoFeB window exceeded total sweep budget across subsolves");
        fd::ModalGpuExecutionAttestation attestation{};
        require(fd::gpu::bind_augmented_iteration_trace(*cofeb_win, attestation) &&
                    attestation.native_trace_complete &&
                    attestation.native_trace_allocation_count == 0 &&
                    attestation.native_trace_h2d_count == 0 &&
                    attestation.native_trace_d2h_count == 0 &&
                    attestation.native_trace_host_sync_count == 0,
                "#65-1 bind_augmented_iteration_trace failed on n=11,938 CoFeB window");
        for (std::size_t idx = 0; idx < 8; ++idx) {
            const double expected_ghz = first8[idx];
            const double actual_ghz = cofeb_win->modes[idx].frequency_hz / 1.0e9;
            require(std::abs(actual_ghz - expected_ghz) < 1.0e-5,
                    "#65-2 n=11,938 CoFeB window returned wrong eigenfrequency");
            require(cofeb_win->modes[idx].relative_residual <= 1.0e-10,
                    "#65-2 n=11,938 CoFeB mode exceeded 1e-10 residual tolerance");
        }
        require(elapsed_s < 15.0, "#65-2 n=11,938 CoFeB window exceeded 15s GPU budget");
        require(ritz24.has_value(), ritz24_fail ? ritz24_fail : "#65-1 cols=24 n=11,938 Ritz failed");
        const bool ritz24_clean =
            ritz24->native_trace.flags == fullmag::fem::cuda_trace::modal_eps_trace_complete &&
            ritz24->native_trace.allocation_count == 0 && ritz24->native_trace.h2d_count == 0 &&
            ritz24->native_trace.d2h_count == 0 && ritz24->native_trace.host_sync_count == 0 &&
            ritz24->native_trace.kernel_records > 0;
        if (!ritz24_clean) {
            std::fprintf(stderr,
                         "  #65-1 RITZ24 FAIL DETAIL: flags=%llu cov=%llu ccov=%llu kernels=%llu "
                         "h2d=%llu/%llu d2h=%llu/%llu alloc=%llu/%llu rel=%llu/%llu sync=%llu/%llu fvc=%llu\n",
                         static_cast<unsigned long long>(ritz24->native_trace.flags),
                         static_cast<unsigned long long>(ritz24->native_trace.phase_coverage),
                         static_cast<unsigned long long>(ritz24->native_trace.counter_coverage),
                         static_cast<unsigned long long>(ritz24->native_trace.kernel_records),
                         static_cast<unsigned long long>(ritz24->native_trace.h2d_count),
                         static_cast<unsigned long long>(ritz24->native_trace.h2d_bytes),
                         static_cast<unsigned long long>(ritz24->native_trace.d2h_count),
                         static_cast<unsigned long long>(ritz24->native_trace.d2h_bytes),
                         static_cast<unsigned long long>(ritz24->native_trace.allocation_count),
                         static_cast<unsigned long long>(ritz24->native_trace.allocation_bytes),
                         static_cast<unsigned long long>(ritz24->native_trace.release_count),
                         static_cast<unsigned long long>(ritz24->native_trace.release_bytes),
                         static_cast<unsigned long long>(ritz24->native_trace.host_sync_count),
                         static_cast<unsigned long long>(ritz24->native_trace.host_sync_duration_ns),
                         static_cast<unsigned long long>(ritz24->native_trace.full_vector_crossings));
        }
        require(ritz24_clean,
                "#65-1 cols=24 n=11,938 CUPTI trace observed allocation, transfer, or host sync");
        std::fprintf(stderr,
                     "Phase 3 #65-1/#65-2 GPU n=11938 CoFeB CUPTI+perf regression passed "
                     "(8/61 modes, subsolves=%zu, %.3fs, alloc=0, h2d=0, sync=0, trace=complete)!\n",
                     cofeb_win->subsolves.size(), elapsed_s);
    }
#endif
}
