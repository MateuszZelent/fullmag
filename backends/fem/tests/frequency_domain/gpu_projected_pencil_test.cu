#include "gpu/cuda/frequency_domain/modal_projected_pencil.cuh"

#include <cuda_runtime.h>

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <vector>

namespace {

namespace gpu = fullmag::fem::frequency_domain::gpu;
using Complex = std::complex<double>;
using Matrix = std::vector<Complex>;

void check(bool pass, const char *message)
{
    if (!pass) {
        std::fprintf(stderr, "GPU projected pencil: %s\n", message);
        std::exit(1);
    }
}

void check_cuda(cudaError_t status)
{
    check(status == cudaSuccess, cudaGetErrorString(status));
}

template <class T>
class DeviceBuffer {
public:
    explicit DeviceBuffer(std::size_t count)
    {
        check_cuda(cudaMalloc(reinterpret_cast<void **>(&data), count * sizeof(T)));
    }

    ~DeviceBuffer() { cudaFree(data); }
    DeviceBuffer(const DeviceBuffer &) = delete;
    DeviceBuffer &operator=(const DeviceBuffer &) = delete;
    T *data = nullptr;
};

Matrix multiply(const Matrix &a, const Matrix &b, int n, bool adjoint_b = false)
{
    Matrix output(n * n);
    for (int j = 0; j < n; ++j) {
        for (int k = 0; k < n; ++k) {
            const Complex coefficient = adjoint_b ? std::conj(b[j + n * k]) : b[k + n * j];
            for (int i = 0; i < n; ++i) {
                output[i + n * j] += a[i + n * k] * coefficient;
            }
        }
    }
    return output;
}

std::vector<double2> as_double2(const Matrix &input)
{
    std::vector<double2> result;
    result.reserve(input.size());
    for (const Complex value : input) {
        result.push_back(make_double2(value.real(), value.imag()));
    }
    return result;
}

void verify(const Matrix &a, const Matrix &b, const std::vector<double> &expected,
            gpu::ProjectedPencilStatus expected_status = gpu::ProjectedPencilStatus::converged)
{
    const int n = static_cast<int>(expected.size());
    const std::size_t extent = static_cast<std::size_t>(n) * n;
    const auto input_a = as_double2(a);
    const auto input_b = as_double2(b);
    DeviceBuffer<double2> a_dev(extent), b_dev(extent), work_a(extent), work_b(extent), x_dev(extent);
    DeviceBuffer<double> values_dev(n);
    DeviceBuffer<gpu::ProjectedPencilStatus> status_dev(1);
    cudaStream_t stream = nullptr;
    check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
    check_cuda(cudaMemcpyAsync(a_dev.data, input_a.data(), extent * sizeof(double2),
                               cudaMemcpyHostToDevice, stream));
    check_cuda(cudaMemcpyAsync(b_dev.data, input_b.data(), extent * sizeof(double2),
                               cudaMemcpyHostToDevice, stream));
    // Verify that a warmed call can be inserted into a device-only iteration.
    check_cuda(gpu::launch_projected_pencil(
        n, a_dev.data, b_dev.data, work_a.data, work_b.data,
        x_dev.data, values_dev.data, status_dev.data, stream));
    check_cuda(cudaMemsetAsync(status_dev.data, 0xff, sizeof(gpu::ProjectedPencilStatus), stream));
    check_cuda(cudaStreamSynchronize(stream));
    check_cuda(cudaStreamBeginCapture(stream, cudaStreamCaptureModeThreadLocal));
    check_cuda(gpu::launch_projected_pencil(
        n, a_dev.data, b_dev.data, work_a.data, work_b.data,
        x_dev.data, values_dev.data, status_dev.data, stream));
    cudaGraph_t graph = nullptr;
    check_cuda(cudaStreamEndCapture(stream, &graph));
    cudaGraphNode_t node = nullptr;
    std::size_t nodes = 0;
    check_cuda(cudaGraphGetNodes(graph, nullptr, &nodes));
    check(nodes == 1, "projection must capture one CUDA graph node");
    check_cuda(cudaGraphGetNodes(graph, &node, &nodes));
    check(node != nullptr, "missing captured CUDA graph node");
    cudaGraphNodeType type = cudaGraphNodeTypeEmpty;
    check_cuda(cudaGraphNodeGetType(node, &type));
    check(type == cudaGraphNodeTypeKernel, "projection graph must contain only a kernel");
    cudaGraphExec_t executable = nullptr;
    check_cuda(cudaGraphInstantiate(&executable, graph, 0));
    check_cuda(cudaGraphLaunch(executable, stream));
    check_cuda(cudaStreamSynchronize(stream));
    check_cuda(cudaGraphExecDestroy(executable));
    check_cuda(cudaGraphDestroy(graph));
    check_cuda(cudaStreamDestroy(stream));
    gpu::ProjectedPencilStatus status{};
    check_cuda(cudaMemcpy(&status, status_dev.data, sizeof(status), cudaMemcpyDeviceToHost));
    check(status == expected_status, "unexpected device eigenproblem status");
    if (status != gpu::ProjectedPencilStatus::converged) {
        return;
    }

    std::vector<double2> output(extent);
    std::vector<double> values(n);
    check_cuda(cudaMemcpy(output.data(), x_dev.data, extent * sizeof(double2), cudaMemcpyDeviceToHost));
    check_cuda(cudaMemcpy(values.data(), values_dev.data, n * sizeof(double), cudaMemcpyDeviceToHost));
    Matrix x(extent);
    for (std::size_t i = 0; i < extent; ++i) {
        x[i] = Complex(output[i].x, output[i].y);
    }
    const Matrix ax = multiply(a, x, n);
    const Matrix bx = multiply(b, x, n);
    double max_error = 0.0;
    double max_backward_error = 0.0;
    double max_b_orthogonality_error = 0.0;
    double a_norm2 = 0.0;
    double b_norm2 = 0.0;
    double reference_scale = 0.0;
    for (int i = 0; i < n; ++i) {
        reference_scale = std::max(reference_scale, std::abs(expected[i]));
    }
    if (reference_scale == 0.0) {
        reference_scale = 1.0;
    }
    for (std::size_t i = 0; i < extent; ++i) {
        a_norm2 += std::norm(a[i]);
        b_norm2 += std::norm(b[i]);
    }
    for (int j = 0; j < n; ++j) {
        check(std::isfinite(values[j]) && (j == 0 || values[j - 1] <= values[j]),
              "eigenvalues must be finite and ordered");
        max_error = std::max(max_error, std::abs(values[j] - expected[j]) / reference_scale);
        double residual2 = 0.0;
        double x_norm2 = 0.0;
        for (int i = 0; i < n; ++i) {
            check(std::isfinite(x[i + n * j].real()) && std::isfinite(x[i + n * j].imag()),
                  "eigenvectors must be finite");
            residual2 += std::norm(ax[i + n * j] - values[j] * bx[i + n * j]);
            x_norm2 += std::norm(x[i + n * j]);
        }
        const double denominator = std::sqrt(x_norm2) * (std::sqrt(a_norm2) + std::abs(values[j]) * std::sqrt(b_norm2));
        check(denominator > 0.0 || residual2 == 0.0, "invalid original-pencil residual");
        if (denominator > 0.0) {
            max_backward_error = std::max(max_backward_error, std::sqrt(residual2) / denominator);
        }
        for (int k = 0; k < n; ++k) {
            Complex overlap{};
            for (int i = 0; i < n; ++i) {
                overlap += std::conj(x[i + n * k]) * bx[i + n * j];
            }
            max_b_orthogonality_error = std::max(max_b_orthogonality_error,
                std::abs(overlap - Complex(j == k ? 1.0 : 0.0)));
        }
    }
    std::fprintf(stderr, "GPU projected pencil n=%d eigenvalue_error=%.3e residual=%.3e b_orthogonality=%.3e\n",
                 n, max_error, max_backward_error, max_b_orthogonality_error);
    check(max_error <= 1.0e-12 && max_backward_error <= 1.0e-12 && max_b_orthogonality_error <= 1.0e-12,
          "generalized eigensystem failed independent original-pencil checks");
}

void verify_synthetic(int n)
{
    std::vector<double> values(n);
    Matrix l(n * n), unitary(n * n);
    for (int j = 0; j < n; ++j) {
        values[j] = j < 3 ? -1.0 : static_cast<double>(j - 4) / n;
        l[j + n * j] = 0.6 + static_cast<double>(j) / n;
        for (int i = j + 1; i < n; ++i) {
            l[i + n * j] = Complex(std::sin(i + j), std::cos(i - j)) / (5.0 * n);
        }
        for (int i = 0; i < n; ++i) {
            unitary[i + n * j] = std::polar(1.0 / std::sqrt(n), 6.283185307179586 * i * j / n);
        }
    }
    const Matrix rotated = multiply(l, unitary, n);
    Matrix weighted = rotated;
    for (int j = 0; j < n; ++j) {
        for (int i = 0; i < n; ++i) {
            weighted[i + n * j] *= values[j];
        }
    }
    verify(multiply(weighted, rotated, n, true), multiply(l, l, n, true), values);
}

void verify_physical(const char *input_path)
{
    std::ifstream input(input_path);
    int n = 0;
    input >> n;
    check(input.good() && n >= 1 && n <= gpu::max_projected_pencil_dimension, "invalid physical fixture dimension");
    Matrix a(n * n), b(n * n);
    for (auto *matrix : {&a, &b}) {
        for (auto &value : *matrix) {
            double real = 0.0, imag = 0.0;
            input >> real >> imag;
            value = Complex(real, imag);
        }
    }
    std::vector<double> values(n);
    for (auto &value : values) {
        input >> value;
    }
    check(!input.fail(), "short physical fixture");
    verify(a, b, values);
}

} // namespace

void verify_gpu_projected_pencil()
{
    for (const int dimension : {1, 2, 11, 40, 65, 128}) {
        verify_synthetic(dimension);
    }
    verify(Matrix(1), Matrix{1.0}, {0.0});
    verify(Matrix{1.0, 0.0, 0.0, 1.0}, Matrix{1.0, 0.0, 0.0, -1.0}, {0.0, 0.0},
           gpu::ProjectedPencilStatus::not_positive_definite);
    // R-2: Subnormal positive pivot must not overflow 1/sqrt(pivot) into invalid_pencil.
    verify(Matrix{1.0, 0.0, 0.0, 1.0}, Matrix{1.0, 0.0, 0.0, 1.0e-315}, {0.0, 0.0},
           gpu::ProjectedPencilStatus::not_positive_definite);
    // R-2: Deflated mode handles zero/Goldstone and soft-negative directions cleanly
    // while recovering exact positive-energy eigenvalues.
    {
        // 3x3 diagonal pencil: B = diag(-0.02, 2.0, 5.0), A = diag(0.5, 4.0, -10.0)
        // Active positive modes: mu = 4/2 = 2.0 and -10/5 = -2.0 (sorted: -2.0, 2.0, deflated 0.0).
        const int n = 3;
        const std::size_t extent = 9;
        Matrix a(extent), b(extent);
        a[0] = 0.5; a[4] = 4.0; a[8] = -10.0;
        b[0] = -0.02; b[4] = 2.0; b[8] = 5.0;
        const auto in_a = as_double2(a);
        const auto in_b = as_double2(b);
        DeviceBuffer<double2> da(extent), db(extent), wa(extent), wb(extent), dx(extent);
        DeviceBuffer<double> dval(n);
        DeviceBuffer<gpu::ProjectedPencilStatus> dstat(1);
        cudaStream_t stream = nullptr;
        check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
        check_cuda(cudaMemcpyAsync(da.data, in_a.data(), extent * sizeof(double2), cudaMemcpyHostToDevice, stream));
        check_cuda(cudaMemcpyAsync(db.data, in_b.data(), extent * sizeof(double2), cudaMemcpyHostToDevice, stream));
        check_cuda(gpu::launch_projected_pencil(
            n, da.data, db.data, wa.data, wb.data, dx.data, dval.data, dstat.data, stream, /*allow_deflation=*/true));
        check_cuda(cudaStreamSynchronize(stream));
        check_cuda(cudaStreamDestroy(stream));
        gpu::ProjectedPencilStatus st{};
        std::vector<double> vals(n);
        check_cuda(cudaMemcpy(&st, dstat.data, sizeof(st), cudaMemcpyDeviceToHost));
        check_cuda(cudaMemcpy(vals.data(), dval.data, n * sizeof(double), cudaMemcpyDeviceToHost));
        check(st == gpu::ProjectedPencilStatus::converged, "R-2 deflated projected pencil must converge");
        check(std::abs(vals[0] - (-2.0)) < 1e-12 && std::abs(vals[1] - 2.0) < 1e-12 && vals[2] == 0.0,
              "R-2 deflated projected pencil returned wrong eigenvalues");
        std::fprintf(stderr, "GPU projected pencil R-2 deflated Goldstone/soft-mode test passed!\n");
    }
    // #65-2: Stiff diagonal-scale pencil (cond(B) = 1e9, matching 7 GHz vs 10^6 GHz thin-film
    // exchange modes in M_H = V^H H V). Symmetric diagonal equilibration must preserve <1e-12
    // accuracy on the small-B subspace instead of flooring at ~1e-5.
    {
        constexpr int n = 8;
        constexpr std::size_t extent = n * n;
        Matrix a(extent), b(extent);
        // First 4 columns have B_ii ~ 1e-9 (low-freq target modes with large |theta| ~ 1e3),
        // last 4 columns have B_ii ~ 1.0 (stiff exchange modes with tiny |theta| ~ 1e-6).
        const double b_diag[n] = {1.0e-9, 2.0e-9, 3.0e-9, 4.0e-9, 0.25, 0.5, 0.75, 1.0};
        const double exact_mu[n] = {-2500.0, -800.0, 1.0e-6, 2.0e-6, 3.0e-6, 4.0e-6, 1200.0, 4000.0};
        const double target_mu[n] = {4000.0, 1200.0, -800.0, -2500.0, 1.0e-6, 2.0e-6, 3.0e-6, 4.0e-6};
        // Mix softly with a small Hermitian off-diagonal coupling preserving SPD B.
        for (int i = 0; i < n; ++i) {
            b[i + n * i] = b_diag[i];
            a[i + n * i] = target_mu[i] * b_diag[i];
        }
        // Apply a small 2x2 unitary mixing inside the low-B block and high-B block
        // to exercise full Jacobi rotation paths without changing eigenvalues.
        auto mix_pair = [&](Matrix &mat, int p, int q, double angle) {
            const double c = std::cos(angle), s = std::sin(angle);
            Matrix tmp = mat;
            for (int row = 0; row < n; ++row) {
                tmp[row + n * p] = c * mat[row + n * p] + s * mat[row + n * q];
                tmp[row + n * q] = -s * mat[row + n * p] + c * mat[row + n * q];
            }
            mat = tmp;
            for (int col = 0; col < n; ++col) {
                mat[p + n * col] = c * tmp[p + n * col] + s * tmp[q + n * col];
                mat[q + n * col] = -s * tmp[p + n * col] + c * tmp[q + n * col];
            }
        };
        mix_pair(a, 0, 1, 0.35);
        mix_pair(b, 0, 1, 0.35);
        mix_pair(a, 2, 3, -0.42);
        mix_pair(b, 2, 3, -0.42);
        mix_pair(a, 4, 5, 0.28);
        mix_pair(b, 4, 5, 0.28);

        const auto in_a = as_double2(a);
        const auto in_b = as_double2(b);
        DeviceBuffer<double2> da(extent), db(extent), wa(extent), wb(extent), dx(extent);
        DeviceBuffer<double> dval(n);
        DeviceBuffer<gpu::ProjectedPencilStatus> dstat(1);
        cudaStream_t stream = nullptr;
        check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
        check_cuda(cudaMemcpyAsync(da.data, in_a.data(), extent * sizeof(double2), cudaMemcpyHostToDevice, stream));
        check_cuda(cudaMemcpyAsync(db.data, in_b.data(), extent * sizeof(double2), cudaMemcpyHostToDevice, stream));
        check_cuda(gpu::launch_projected_pencil(
            n, da.data, db.data, wa.data, wb.data, dx.data, dval.data, dstat.data, stream, /*allow_deflation=*/true));
        check_cuda(cudaStreamSynchronize(stream));
        check_cuda(cudaStreamDestroy(stream));
        gpu::ProjectedPencilStatus st{};
        std::vector<double> vals(n);
        check_cuda(cudaMemcpy(&st, dstat.data, sizeof(st), cudaMemcpyDeviceToHost));
        check_cuda(cudaMemcpy(vals.data(), dval.data, n * sizeof(double), cudaMemcpyDeviceToHost));
        check(st == gpu::ProjectedPencilStatus::converged, "#65-2 stiff projected pencil must converge");
        for (int j = 0; j < n; ++j) {
            const double scale_ref = std::max(1.0, std::abs(exact_mu[j]));
            check(std::abs(vals[j] - exact_mu[j]) <= 1.0e-12 * scale_ref,
                  "#65-2 stiff projected pencil lost accuracy on small-B modes");
        }
        std::fprintf(stderr, "GPU projected pencil #65-2 stiff cond(B)=1e9 equilibration test passed!\n");
    }
    if (const char *path = std::getenv("FULLMAG_GPU_PROJECTED_PENCIL_INPUT")) {
        verify_physical(path);
    }
}
