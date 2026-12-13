#include "gpu/cuda/frequency_domain/nonlinear/orbit_field_linear.cuh"

#include <cmath>
#include <cstdint>

namespace fullmag::fem::nonlinear::gpu::linear_cuda {
namespace {
constexpr unsigned kThreads = 128u;

__device__ __forceinline__ std::size_t linear_index()
{
    return static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
}

__device__ __forceinline__ Complex64 cadd(Complex64 a, Complex64 b)
{
    return {a.real + b.real, a.imag + b.imag};
}
__device__ __forceinline__ Complex64 csub(Complex64 a, Complex64 b)
{
    return {a.real - b.real, a.imag - b.imag};
}
__device__ __forceinline__ Complex64 cmul(Complex64 a, Complex64 b)
{
    return {a.real * b.real - a.imag * b.imag,
            a.real * b.imag + a.imag * b.real};
}
__device__ __forceinline__ double cabs(Complex64 a)
{
    return hypot(a.real, a.imag);
}

__global__ void pack_real_kernel(
    const double *input, std::uint64_t dofs, std::uint64_t first,
    std::uint64_t columns, double *packed, unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = dofs * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t column = i / dofs;
        const std::uint64_t row = i - column * dofs;
        packed[i] = input[(first + column) * dofs + row];
    }
}

__global__ void pack_complex_kernel(
    const Complex64 *input, std::uint64_t dofs, std::uint64_t first,
    std::uint64_t columns, Complex64 *packed, unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = dofs * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t column = i / dofs;
        const std::uint64_t row = i - column * dofs;
        packed[i] = input[(first + column) * dofs + row];
    }
}

__global__ void residual_real_kernel(
    const double *matrix, const double *rhs, const double *solution,
    std::uint64_t rows, std::uint64_t columns, double *relative,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t column = blockIdx.x;
    if (column >= columns) return;
    double residual = 0.0, rhs_norm = 0.0;
    for (std::uint64_t row = threadIdx.x; row < rows; row += blockDim.x) {
        double value = 0.0;
        for (std::uint64_t j = 0; j < rows; ++j) {
            value = fma(matrix[row + j * rows], solution[j + column * rows], value);
        }
        residual = fmax(residual, fabs(value - rhs[row + column * rows]));
        rhs_norm = fmax(rhs_norm, fabs(rhs[row + column * rows]));
    }
    __shared__ double reduce_residual[kThreads];
    __shared__ double reduce_rhs[kThreads];
    reduce_residual[threadIdx.x] = residual;
    reduce_rhs[threadIdx.x] = rhs_norm;
    __syncthreads();
    for (unsigned stride = blockDim.x / 2; stride; stride >>= 1) {
        if (threadIdx.x < stride) {
            reduce_residual[threadIdx.x] = fmax(reduce_residual[threadIdx.x],
                                                 reduce_residual[threadIdx.x + stride]);
            reduce_rhs[threadIdx.x] = fmax(reduce_rhs[threadIdx.x],
                                            reduce_rhs[threadIdx.x + stride]);
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        relative[column] = reduce_residual[0] / fmax(reduce_rhs[0], 1.e-300);
    }
}

__global__ void residual_complex_kernel(
    const Complex64 *matrix, const Complex64 *rhs, const Complex64 *solution,
    std::uint64_t rows, std::uint64_t columns, double *relative,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t column = blockIdx.x;
    if (column >= columns) return;
    double residual = 0.0, rhs_norm = 0.0;
    for (std::uint64_t row = threadIdx.x; row < rows; row += blockDim.x) {
        Complex64 value{0.0, 0.0};
        for (std::uint64_t j = 0; j < rows; ++j) {
            value = cadd(value, cmul(matrix[row + j * rows], solution[j + column * rows]));
        }
        residual = fmax(residual, cabs(csub(value, rhs[row + column * rows])));
        rhs_norm = fmax(rhs_norm, cabs(rhs[row + column * rows]));
    }
    __shared__ double reduce_residual[kThreads];
    __shared__ double reduce_rhs[kThreads];
    reduce_residual[threadIdx.x] = residual;
    reduce_rhs[threadIdx.x] = rhs_norm;
    __syncthreads();
    for (unsigned stride = blockDim.x / 2; stride; stride >>= 1) {
        if (threadIdx.x < stride) {
            reduce_residual[threadIdx.x] = fmax(reduce_residual[threadIdx.x],
                                                 reduce_residual[threadIdx.x + stride]);
            reduce_rhs[threadIdx.x] = fmax(reduce_rhs[threadIdx.x],
                                            reduce_rhs[threadIdx.x + stride]);
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        relative[column] = reduce_residual[0] / fmax(reduce_rhs[0], 1.e-300);
    }
}

__global__ void add_real_field_kernel(
    const double *field, const double *mass, std::uint64_t dofs,
    std::uint64_t first, std::uint64_t columns, double *output,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = dofs * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t column = i / dofs;
        const std::uint64_t row = i - column * dofs;
        output[(first + column) * dofs + row] -= field[i] / mass[row / 3u];
    }
}

__global__ void add_complex_field_kernel(
    const Complex64 *field, const double *mass, std::uint64_t dofs,
    std::uint64_t first, std::uint64_t columns, Complex64 *output,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = dofs * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t column = i / dofs;
        const std::uint64_t row = i - column * dofs;
        const Complex64 value = field[i];
        auto &target = output[(first + column) * dofs + row];
        target.real -= value.real / mass[row / 3u];
        target.imag -= value.imag / mass[row / 3u];
    }
}

__global__ void exchange_real_kernel(
    const double *matrix, const double *input, std::uint64_t spins,
    std::uint64_t first, std::uint64_t columns, double *output,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t dofs = 3u * spins;
    const std::uint64_t total = dofs * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t col = i / dofs;
        const std::uint64_t local = i - col * dofs;
        const std::uint64_t target = local / 3u, xyz = local % 3u;
        double sum = 0.0;
        for (std::uint64_t source = 0; source < spins; ++source) {
            sum = fma(matrix[target + source * spins],
                      input[(first + col) * dofs + 3u * source + xyz], sum);
        }
        output[(first + col) * dofs + local] += sum;
    }
}

__global__ void exchange_complex_kernel(
    const Complex64 *matrix, const Complex64 *input, std::uint64_t spins,
    std::uint64_t first, std::uint64_t columns, Complex64 *output,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t dofs = 3u * spins;
    const std::uint64_t total = dofs * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t col = i / dofs;
        const std::uint64_t local = i - col * dofs;
        const std::uint64_t target = local / 3u, xyz = local % 3u;
        Complex64 sum{0.0, 0.0};
        for (std::uint64_t source = 0; source < spins; ++source) {
            const Complex64 a = matrix[target + source * spins];
            const Complex64 b = input[(first + col) * dofs + 3u * source + xyz];
            sum = cadd(sum, cmul(a, b));
        }
        auto &value = output[(first + col) * dofs + local];
        value.real += sum.real;
        value.imag += sum.imag;
    }
}

__global__ void scale_real_matrix_kernel(
    double *matrix, std::uint64_t rows, std::uint64_t columns,
    const double *scale, double factor, unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = rows * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t row = i % rows;
        matrix[i] *= factor * scale[row];
    }
}

__global__ void scale_complex_matrix_kernel(
    Complex64 *matrix, std::uint64_t rows, std::uint64_t columns,
    const double *scale, double factor, unsigned long long *counter)
{
    mark_kernel(counter);
    const std::uint64_t total = rows * columns;
    for (std::uint64_t i = linear_index(); i < total;
         i += static_cast<std::uint64_t>(gridDim.x) * blockDim.x) {
        const std::uint64_t row = i % rows;
        matrix[i].real *= factor * scale[row];
        matrix[i].imag *= factor * scale[row];
    }
}

unsigned blocks(std::size_t count)
{
    const std::size_t value = count / kThreads + (count % kThreads != 0u);
    if (value == 0u) {
        throw std::length_error("orbit-field linear CUDA grid cannot be empty");
    }
    return static_cast<unsigned>(std::min<std::size_t>(value, 65535u));
}

} // namespace

void pack_real(const double *input, std::size_t dofs, std::size_t first,
               std::size_t columns, double *packed, Workspace &ws)
{
    pack_real_kernel<<<blocks(dofs * columns), kThreads, 0, ws.stream()>>>(
        input, dofs, first, columns, packed, ws.counter());
    ws.launched("orbit_field_poisson_pack_real");
}
void pack_complex(const Complex64 *input, std::size_t dofs, std::size_t first,
                  std::size_t columns, Complex64 *packed, Workspace &ws)
{
    pack_complex_kernel<<<blocks(dofs * columns), kThreads, 0, ws.stream()>>>(
        input, dofs, first, columns, packed, ws.counter());
    ws.launched("orbit_field_poisson_pack_complex");
}
void residual_real(const double *matrix, const double *rhs, const double *solution,
                   std::size_t rows, std::size_t columns, double *relative, Workspace &ws)
{
    residual_real_kernel<<<static_cast<unsigned>(columns), kThreads, 0, ws.stream()>>>(
        matrix, rhs, solution, rows, columns, relative, ws.counter());
    ws.launched("orbit_field_poisson_residual_real");
}
void residual_complex(const Complex64 *matrix, const Complex64 *rhs, const Complex64 *solution,
                      std::size_t rows, std::size_t columns, double *relative, Workspace &ws)
{
    residual_complex_kernel<<<static_cast<unsigned>(columns), kThreads, 0, ws.stream()>>>(
        matrix, rhs, solution, rows, columns, relative, ws.counter());
    ws.launched("orbit_field_poisson_residual_complex");
}
void add_real_field(const double *field, const double *mass, std::size_t dofs,
                    std::size_t first, std::size_t columns, double *output, Workspace &ws)
{
    add_real_field_kernel<<<blocks(dofs * columns), kThreads, 0, ws.stream()>>>(
        field, mass, dofs, first, columns, output, ws.counter());
    ws.launched("orbit_field_poisson_recover_real");
}
void add_complex_field(const Complex64 *field, const double *mass, std::size_t dofs,
                       std::size_t first, std::size_t columns, Complex64 *output, Workspace &ws)
{
    add_complex_field_kernel<<<blocks(dofs * columns), kThreads, 0, ws.stream()>>>(
        field, mass, dofs, first, columns, output, ws.counter());
    ws.launched("orbit_field_poisson_recover_complex");
}
void exchange_real(const double *matrix, const double *input, std::size_t spins,
                   std::size_t first, std::size_t columns, double *output, Workspace &ws)
{
    exchange_real_kernel<<<blocks(3u * spins * columns), kThreads, 0, ws.stream()>>>(
        matrix, input, spins, first, columns, output, ws.counter());
    ws.launched("orbit_field_exchange_bloch_real");
}
void exchange_complex(const Complex64 *matrix, const Complex64 *input, std::size_t spins,
                      std::size_t first, std::size_t columns, Complex64 *output, Workspace &ws)
{
    exchange_complex_kernel<<<blocks(3u * spins * columns), kThreads, 0, ws.stream()>>>(
        matrix, input, spins, first, columns, output, ws.counter());
    ws.launched("orbit_field_exchange_bloch_complex");
}
void scale_real_matrix(double *matrix, std::size_t rows, std::size_t columns,
                       const double *scale, double factor, Workspace &ws)
{
    scale_real_matrix_kernel<<<blocks(rows * columns), kThreads, 0, ws.stream()>>>(
        matrix, rows, columns, scale, factor, ws.counter());
    ws.launched("orbit_field_exchange_scale_real");
}
void scale_complex_matrix(Complex64 *matrix, std::size_t rows, std::size_t columns,
                          const double *scale, double factor, Workspace &ws)
{
    scale_complex_matrix_kernel<<<blocks(rows * columns), kThreads, 0, ws.stream()>>>(
        matrix, rows, columns, scale, factor, ws.counter());
    ws.launched("orbit_field_exchange_scale_complex");
}


namespace {
__global__ void split_complex_kernel(
    const Complex64 *input, std::size_t count, double *real, double *imag,
    unsigned long long *counter)
{
    mark_kernel(counter);
    const std::size_t stride = static_cast<std::size_t>(gridDim.x) * blockDim.x;
    for (std::size_t i = linear_index(); i < count; i += stride) {
        real[i] = input[i].real;
        imag[i] = input[i].imag;
    }
}

__global__ void combine_complex_kernel(
    const double *real, const double *imag, std::size_t count,
    Complex64 *output, unsigned long long *counter)
{
    mark_kernel(counter);
    const std::size_t stride = static_cast<std::size_t>(gridDim.x) * blockDim.x;
    for (std::size_t i = linear_index(); i < count; i += stride) {
        output[i] = {real[i], imag[i]};
    }
}

__global__ void zero_complex_kernel(
    Complex64 *output, std::size_t count, unsigned long long *counter)
{
    mark_kernel(counter);
    const std::size_t stride = static_cast<std::size_t>(gridDim.x) * blockDim.x;
    for (std::size_t i = linear_index(); i < count; i += stride) {
        output[i] = {0.0, 0.0};
    }
}
} // namespace

void split_complex(const Complex64 *input, std::size_t count,
                   double *real, double *imag, Workspace &ws)
{
    split_complex_kernel<<<blocks(count), kThreads, 0, ws.stream()>>>(
        input, count, real, imag, ws.counter());
    ws.launched("orbit_field_split_complex");
}
void combine_complex(const double *real, const double *imag, std::size_t count,
                     Complex64 *output, Workspace &ws)
{
    combine_complex_kernel<<<blocks(count), kThreads, 0, ws.stream()>>>(
        real, imag, count, output, ws.counter());
    ws.launched("orbit_field_combine_complex");
}
void zero_complex(Complex64 *output, std::size_t count, Workspace &ws)
{
    zero_complex_kernel<<<blocks(count), kThreads, 0, ws.stream()>>>(
        output, count, ws.counter());
    ws.launched("orbit_field_zero_complex");
}

} // namespace fullmag::fem::nonlinear::gpu::linear_cuda
