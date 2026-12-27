// ── GPU CUDA exchange kernels source contract ─────────────────────────
// This source owns legacy sparse exchange CUDA wrapper implementations. It
// does not own exchange readiness planning, MFEM exchange assembly, CPU
// fallback exchange, RK step orchestration, local interaction kernels, or C ABI
// entrypoints.

#include "gpu/cuda/exchange/exchange_kernels.hpp"
#include "gpu/cuda/relaxation/double_double.cuh"

#include <cub/cub.cuh>

#include <cfloat>
#include <cmath>

namespace fullmag::fem {

static constexpr int kBlockSize = 256;

struct ExchangeDoubleDouble {
    double hi;
    double lo;
};

__device__ __forceinline__ ExchangeDoubleDouble exchange_two_sum(double a, double b)
{
    const double hi = a + b;
    const double b_virtual = hi - a;
    const double lo = (a - (hi - b_virtual)) + (b - b_virtual);
    return {hi, lo};
}

__device__ __forceinline__ ExchangeDoubleDouble exchange_two_diff(double a, double b)
{
    const double hi = a - b;
    const double b_virtual = a - hi;
    const double lo = (a - (hi + b_virtual)) + (b_virtual - b);
    return {hi, lo};
}

__device__ __forceinline__ ExchangeDoubleDouble exchange_dd_add(
    ExchangeDoubleDouble a,
    ExchangeDoubleDouble b)
{
    const ExchangeDoubleDouble sum = exchange_two_sum(a.hi, b.hi);
    const ExchangeDoubleDouble correction =
        exchange_two_sum(sum.lo, a.lo + b.lo);
    const ExchangeDoubleDouble normalized =
        exchange_two_sum(sum.hi, correction.hi);
    return {normalized.hi, normalized.lo + correction.lo};
}

__device__ __forceinline__ ExchangeDoubleDouble exchange_dd_sub(
    ExchangeDoubleDouble a,
    ExchangeDoubleDouble b)
{
    return exchange_dd_add(a, {-b.hi, -b.lo});
}

__device__ __forceinline__ ExchangeDoubleDouble exchange_dd_mul(
    ExchangeDoubleDouble a,
    ExchangeDoubleDouble b)
{
    const double product = a.hi * b.hi;
    const double product_error = fma(a.hi, b.hi, -product);
    const double correction =
        product_error + a.hi * b.lo + a.lo * b.hi + a.lo * b.lo;
    return exchange_two_sum(product, correction);
}

__device__ __forceinline__ ExchangeDoubleDouble exchange_dd_scale(
    ExchangeDoubleDouble value,
    double scale)
{
    const double product = value.hi * scale;
    const double correction =
        fma(value.hi, scale, -product) + value.lo * scale;
    return exchange_two_sum(product, correction);
}

__device__ __forceinline__ ExchangeDoubleDouble exchange_polarized_edge_term(
    double m0_row,
    double m1_row,
    double m0_col,
    double m1_col,
    double edge_weight)
{
    const ExchangeDoubleDouble row_difference = exchange_two_diff(m1_row, m0_row);
    const ExchangeDoubleDouble col_difference = exchange_two_diff(m1_col, m0_col);
    const ExchangeDoubleDouble row_sum = exchange_two_sum(m1_row, m0_row);
    const ExchangeDoubleDouble col_sum = exchange_two_sum(m1_col, m0_col);
    return exchange_dd_scale(
        exchange_dd_mul(
            exchange_dd_sub(row_difference, col_difference),
            exchange_dd_sub(row_sum, col_sum)),
        edge_weight);
}

__device__ __forceinline__ double exchange_polarized_operand_scale(
    double m0_row,
    double m1_row,
    double m0_col,
    double m1_col)
{
    const ExchangeDoubleDouble change_difference = exchange_dd_sub(
        exchange_two_diff(m1_row, m0_row),
        exchange_two_diff(m1_col, m0_col));
    const ExchangeDoubleDouble endpoint_sum_difference = exchange_dd_sub(
        exchange_two_sum(m1_row, m0_row),
        exchange_two_sum(m1_col, m0_col));
    return (fabs(change_difference.hi) + fabs(change_difference.lo)) *
        (fabs(endpoint_sum_difference.hi) +
         fabs(endpoint_sum_difference.lo));
}

template <bool Compensated>
__global__ void legacy_sparse_exchange_kernel(
    const uint32_t *__restrict__ csr_row_offsets,
    const uint32_t *__restrict__ csr_col_indices,
    const double *__restrict__ csr_values,
    const double *__restrict__ m_component,
    const double *__restrict__ ms,
    const double *__restrict__ inv_lumped_mass,
    const uint8_t *__restrict__ magnetic_node_mask,
    double *__restrict__ h_component,
    int rows)
{
    constexpr double kMu0 = 1.2566370614359172953850573533118e-6;

    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[row] == 0u) {
        h_component[row] = 0.0;
        return;
    }

    const double ms_i = ms[row];
    const double inv_mass = inv_lumped_mass[row];
    if (ms_i <= 0.0 || inv_mass <= 0.0) {
        h_component[row] = 0.0;
        return;
    }

    const double m_row = m_component[row];
    const uint32_t begin = csr_row_offsets[row];
    const uint32_t end = csr_row_offsets[row + 1];
    if constexpr (Compensated) {
        gpu_relax_dd::Value km{0.0, 0.0};
        for (uint32_t cursor = begin; cursor < end; ++cursor) {
            const uint32_t col = csr_col_indices[cursor];
            if (col != static_cast<uint32_t>(row)) {
                km = gpu_relax_dd::add(
                    km,
                    gpu_relax_dd::scale(
                        gpu_relax_dd::two_diff(
                            m_component[col], m_row),
                        csr_values[cursor]));
            }
        }
        h_component[row] =
            -(2.0 / (kMu0 * ms_i)) * gpu_relax_dd::rounded(km) * inv_mass;
    } else {
        double km = 0.0;
        for (uint32_t cursor = begin; cursor < end; ++cursor) {
            const uint32_t col = csr_col_indices[cursor];
            if (col != static_cast<uint32_t>(row)) {
                km = fma(csr_values[cursor], m_component[col] - m_row, km);
            }
        }
        h_component[row] = -(2.0 / (kMu0 * ms_i)) * km * inv_mass;
    }
}

__global__ void exchange_row_scale_kernel(
    const double *__restrict__ ms,
    double *__restrict__ row_scale,
    int rows)
{
    constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    const double ms_i = ms[row];
    // Preserve the legacy guard exactly: non-positive finite Ms yields a
    // zero field, while NaN still propagates and is caught by the existing
    // downstream finite-vector validation instead of being silently masked.
    row_scale[row] = ms_i <= 0.0 ? 0.0 : -(2.0 / (kMu0 * ms_i));
}

template <bool Compensated>
__global__ void legacy_sparse_exchange_xyz_kernel(
    const uint32_t *__restrict__ csr_row_offsets,
    const uint32_t *__restrict__ csr_col_indices,
    const double *__restrict__ csr_values,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ row_scale,
    const double *__restrict__ inv_lumped_mass,
    const uint8_t *__restrict__ magnetic_node_mask,
    double *__restrict__ hx,
    double *__restrict__ hy,
    double *__restrict__ hz,
    int rows)
{
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[row] == 0u) {
        hx[row] = 0.0;
        hy[row] = 0.0;
        hz[row] = 0.0;
        return;
    }
    const double material_scale = row_scale[row];
    const double inv_mass = inv_lumped_mass[row];
    if (material_scale == 0.0 || inv_mass <= 0.0) {
        hx[row] = 0.0;
        hy[row] = 0.0;
        hz[row] = 0.0;
        return;
    }
    const double mx_row = mx[row];
    const double my_row = my[row];
    const double mz_row = mz[row];
    const uint32_t begin = csr_row_offsets[row];
    const uint32_t end = csr_row_offsets[row + 1];
    if constexpr (Compensated) {
        gpu_relax_dd::Value kx{0.0, 0.0};
        gpu_relax_dd::Value ky{0.0, 0.0};
        gpu_relax_dd::Value kz{0.0, 0.0};
        for (uint32_t cursor = begin; cursor < end; ++cursor) {
            const uint32_t col = csr_col_indices[cursor];
            if (col == static_cast<uint32_t>(row)) {
                continue;
            }
            const double weight = csr_values[cursor];
            kx = gpu_relax_dd::add(kx, gpu_relax_dd::scale(
                gpu_relax_dd::two_diff(mx[col], mx_row), weight));
            ky = gpu_relax_dd::add(ky, gpu_relax_dd::scale(
                gpu_relax_dd::two_diff(my[col], my_row), weight));
            kz = gpu_relax_dd::add(kz, gpu_relax_dd::scale(
                gpu_relax_dd::two_diff(mz[col], mz_row), weight));
        }
        hx[row] = material_scale * gpu_relax_dd::rounded(kx) * inv_mass;
        hy[row] = material_scale * gpu_relax_dd::rounded(ky) * inv_mass;
        hz[row] = material_scale * gpu_relax_dd::rounded(kz) * inv_mass;
    } else {
        double kx = 0.0;
        double ky = 0.0;
        double kz = 0.0;
        for (uint32_t cursor = begin; cursor < end; ++cursor) {
            const uint32_t col = csr_col_indices[cursor];
            if (col == static_cast<uint32_t>(row)) {
                continue;
            }
            const double weight = csr_values[cursor];
            kx = fma(weight, mx[col] - mx_row, kx);
            ky = fma(weight, my[col] - my_row, ky);
            kz = fma(weight, mz[col] - mz_row, kz);
        }
        hx[row] = material_scale * kx * inv_mass;
        hy[row] = material_scale * ky * inv_mass;
        hz[row] = material_scale * kz * inv_mass;
    }
}

__global__ void legacy_sparse_exchange_energy_blocks_kernel(
    const uint32_t *__restrict__ csr_row_offsets,
    const uint32_t *__restrict__ csr_col_indices,
    const double *__restrict__ csr_values,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ block_sums,
    int rows)
{
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    double local = 0.0;
    if (row < rows) {
        const uint32_t begin = csr_row_offsets[row];
        const uint32_t end = csr_row_offsets[row + 1];
        for (uint32_t cursor = begin; cursor < end; ++cursor) {
            const uint32_t col = csr_col_indices[cursor];
            if (col == static_cast<uint32_t>(row)) {
                continue;
            }
            const double value = csr_values[cursor];
            const double dx = mx[row] - mx[col];
            const double dy = my[row] - my[col];
            const double dz = mz[row] - mz[col];
            local += -0.5 * value *
                (dx * dx + dy * dy + dz * dz);
        }
    }

    typedef cub::BlockReduce<double, 256> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    const double block_sum = BlockReduce(temp_storage).Sum(local);
    if (threadIdx.x == 0) {
        block_sums[blockIdx.x] = block_sum;
    }
}

__global__ void periodic_reduced_exchange_energy_blocks_kernel(
    const uint32_t *__restrict__ reduced_row_offsets,
    const uint32_t *__restrict__ reduced_col_indices,
    const double *__restrict__ reduced_values,
    const uint32_t *__restrict__ periodic_reduced_representative_nodes,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ block_sums,
    int reduced_rows)
{
    const int reduced = blockIdx.x * blockDim.x + threadIdx.x;
    double local = 0.0;
    if (reduced < reduced_rows) {
        const uint32_t row_node = periodic_reduced_representative_nodes[reduced];
        const double row_x = mx[row_node];
        const double row_y = my[row_node];
        const double row_z = mz[row_node];
        for (uint32_t cursor = reduced_row_offsets[reduced];
             cursor < reduced_row_offsets[reduced + 1u]; ++cursor) {
            const uint32_t col_reduced = reduced_col_indices[cursor];
            const uint32_t col_node =
                periodic_reduced_representative_nodes[col_reduced];
            const double dx = row_x - mx[col_node];
            const double dy = row_y - my[col_node];
            const double dz = row_z - mz[col_node];
            local += -0.5 * reduced_values[cursor] *
                (dx * dx + dy * dy + dz * dz);
        }
    }

    typedef cub::BlockReduce<double, 256> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    const double block_sum = BlockReduce(temp_storage).Sum(local);
    if (threadIdx.x == 0) {
        block_sums[blockIdx.x] = block_sum;
    }
}

__global__ void legacy_sparse_exchange_difference_blocks_kernel(
    const uint32_t *rows, const uint32_t *cols, const double *values,
    const double *m0x, const double *m0y, const double *m0z,
    const double *m1x, const double *m1y, const double *m1z,
    double *block_sums, double *block_absolute_terms, int n)
{
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    double local = 0.0;
    double local_absolute = 0.0;
    if (row < n) {
        for (uint32_t p = rows[row]; p < rows[row + 1]; ++p) {
            const uint32_t col = cols[p];
            if (col == static_cast<uint32_t>(row)) {
                continue;
            }
            const double a = values[p];
            const double edge_weight = -0.5 * a;
            const ExchangeDoubleDouble term_x_dd = exchange_polarized_edge_term(
                m0x[row], m1x[row], m0x[col], m1x[col], edge_weight);
            const ExchangeDoubleDouble term_y_dd = exchange_polarized_edge_term(
                m0y[row], m1y[row], m0y[col], m1y[col], edge_weight);
            const ExchangeDoubleDouble term_z_dd = exchange_polarized_edge_term(
                m0z[row], m1z[row], m0z[col], m1z[col], edge_weight);
            const double term_x = term_x_dd.hi + term_x_dd.lo;
            const double term_y = term_y_dd.hi + term_y_dd.lo;
            const double term_z = term_z_dd.hi + term_z_dd.lo;
            local += term_x + term_y + term_z;
            const double input_scale_x = exchange_polarized_operand_scale(
                m0x[row], m1x[row], m0x[col], m1x[col]);
            const double input_scale_y = exchange_polarized_operand_scale(
                m0y[row], m1y[row], m0y[col], m1y[col]);
            const double input_scale_z = exchange_polarized_operand_scale(
                m0z[row], m1z[row], m0z[col], m1z[col]);
            local_absolute +=
                fabs(term_x_dd.hi) + fabs(term_x_dd.lo) +
                fabs(term_y_dd.hi) + fabs(term_y_dd.lo) +
                fabs(term_z_dd.hi) + fabs(term_z_dd.lo) +
                DBL_EPSILON * fabs(edge_weight) *
                    (input_scale_x + input_scale_y + input_scale_z);
        }
    }
    typedef cub::BlockReduce<double, 256> BlockReduce;
    __shared__ typename BlockReduce::TempStorage delta_storage;
    __shared__ typename BlockReduce::TempStorage absolute_storage;
    const double sum = BlockReduce(delta_storage).Sum(local);
    const double absolute_sum =
        BlockReduce(absolute_storage).Sum(local_absolute);
    if (threadIdx.x == 0) {
        block_sums[blockIdx.x] = sum;
        block_absolute_terms[blockIdx.x] = absolute_sum;
    }
}

__global__ void periodic_reduced_exchange_difference_blocks_kernel(
    const uint32_t *__restrict__ reduced_row_offsets,
    const uint32_t *__restrict__ reduced_col_indices,
    const double *__restrict__ reduced_values,
    const uint32_t *__restrict__ periodic_reduced_representative_nodes,
    const double *__restrict__ m0x,
    const double *__restrict__ m0y,
    const double *__restrict__ m0z,
    const double *__restrict__ m1x,
    const double *__restrict__ m1y,
    const double *__restrict__ m1z,
    double *__restrict__ block_sums,
    double *__restrict__ block_absolute_terms,
    int reduced_rows)
{
    const int reduced = blockIdx.x * blockDim.x + threadIdx.x;
    double local = 0.0;
    double local_absolute = 0.0;
    if (reduced < reduced_rows) {
        const uint32_t row_node = periodic_reduced_representative_nodes[reduced];
        for (uint32_t cursor = reduced_row_offsets[reduced];
             cursor < reduced_row_offsets[reduced + 1u]; ++cursor) {
            const uint32_t col_reduced = reduced_col_indices[cursor];
            const uint32_t col_node =
                periodic_reduced_representative_nodes[col_reduced];
            const double edge_weight = -0.5 * reduced_values[cursor];
            const ExchangeDoubleDouble term_x_dd = exchange_polarized_edge_term(
                m0x[row_node], m1x[row_node], m0x[col_node], m1x[col_node],
                edge_weight);
            const ExchangeDoubleDouble term_y_dd = exchange_polarized_edge_term(
                m0y[row_node], m1y[row_node], m0y[col_node], m1y[col_node],
                edge_weight);
            const ExchangeDoubleDouble term_z_dd = exchange_polarized_edge_term(
                m0z[row_node], m1z[row_node], m0z[col_node], m1z[col_node],
                edge_weight);
            local += term_x_dd.hi + term_x_dd.lo +
                term_y_dd.hi + term_y_dd.lo +
                term_z_dd.hi + term_z_dd.lo;

            const double input_scale_x = exchange_polarized_operand_scale(
                m0x[row_node], m1x[row_node], m0x[col_node], m1x[col_node]);
            const double input_scale_y = exchange_polarized_operand_scale(
                m0y[row_node], m1y[row_node], m0y[col_node], m1y[col_node]);
            const double input_scale_z = exchange_polarized_operand_scale(
                m0z[row_node], m1z[row_node], m0z[col_node], m1z[col_node]);
            local_absolute +=
                fabs(term_x_dd.hi) + fabs(term_x_dd.lo) +
                fabs(term_y_dd.hi) + fabs(term_y_dd.lo) +
                fabs(term_z_dd.hi) + fabs(term_z_dd.lo) +
                DBL_EPSILON * fabs(edge_weight) *
                    (input_scale_x + input_scale_y + input_scale_z);
        }
    }

    typedef cub::BlockReduce<double, 256> BlockReduce;
    __shared__ typename BlockReduce::TempStorage delta_storage;
    __shared__ typename BlockReduce::TempStorage absolute_storage;
    const double sum = BlockReduce(delta_storage).Sum(local);
    const double absolute_sum =
        BlockReduce(absolute_storage).Sum(local_absolute);
    if (threadIdx.x == 0) {
        block_sums[blockIdx.x] = sum;
        block_absolute_terms[blockIdx.x] = absolute_sum;
    }
}

__global__ void periodic_legacy_sparse_exchange_kernel(
    const uint32_t *__restrict__ csr_row_offsets,
    const uint32_t *__restrict__ csr_col_indices,
    const double *__restrict__ csr_values,
    const double *__restrict__ m_component,
    const double *__restrict__ ms,
    const double *__restrict__ lumped_mass,
    const uint32_t *__restrict__ periodic_reduced_node,
    const uint32_t *__restrict__ periodic_representative_nodes,
    const uint8_t *__restrict__ magnetic_node_mask,
    double *__restrict__ h_component,
    int rows)
{
    constexpr double kMu0 = 1.2566370614359172953850573533118e-6;

    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[row] == 0u) {
        h_component[row] = 0.0;
        return;
    }

    const uint32_t reduced = periodic_reduced_node[row];
    const uint32_t representative = periodic_representative_nodes[row];
    if (representative >= static_cast<uint32_t>(rows)) {
        h_component[row] = 0.0;
        return;
    }

    double reduced_km = 0.0;
    double reduced_mass = 0.0;
    for (int source_row = 0; source_row < rows; ++source_row) {
        if (periodic_reduced_node[source_row] != reduced) {
            continue;
        }
        reduced_mass += lumped_mass[source_row];
        double km = 0.0;
        const uint32_t begin = csr_row_offsets[source_row];
        const uint32_t end = csr_row_offsets[source_row + 1];
        for (uint32_t cursor = begin; cursor < end; ++cursor) {
            const uint32_t col = csr_col_indices[cursor];
            if (col != static_cast<uint32_t>(source_row)) {
                km += csr_values[cursor] *
                    (m_component[col] - m_component[source_row]);
            }
        }
        reduced_km += km;
    }

    const double ms_i = ms[representative];
    if (ms_i <= 0.0 || reduced_mass <= 0.0) {
        h_component[row] = 0.0;
        return;
    }
    h_component[row] = -(2.0 / (kMu0 * ms_i)) * reduced_km / reduced_mass;
}

template <bool Compensated>
__global__ void periodic_reduced_exchange_kernel(
    const uint32_t *__restrict__ reduced_row_offsets,
    const uint32_t *__restrict__ reduced_col_indices,
    const double *__restrict__ reduced_values,
    const double *__restrict__ reduced_moment,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const uint32_t *__restrict__ periodic_representative_nodes,
    double *__restrict__ reduced_hx,
    double *__restrict__ reduced_hy,
    double *__restrict__ reduced_hz,
    int reduced_rows)
{
    constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
    const int reduced = blockIdx.x * blockDim.x + threadIdx.x;
    if (reduced >= reduced_rows) {
        return;
    }
    const uint32_t representative = periodic_representative_nodes[reduced];
    // Divide by the class moment. ms[representative] * class_volume is wrong at
    // a material interface, where the nodes of one class differ in effective Ms.
    const double moment = reduced_moment[reduced];
    if (moment <= 0.0) {
        reduced_hx[reduced] = 0.0;
        reduced_hy[reduced] = 0.0;
        reduced_hz[reduced] = 0.0;
        return;
    }
    const double mrx = mx[representative];
    const double mry = my[representative];
    const double mrz = mz[representative];
    const double scale = -(2.0 / kMu0) / moment;
    if constexpr (Compensated) {
        gpu_relax_dd::Value kx{0.0, 0.0};
        gpu_relax_dd::Value ky{0.0, 0.0};
        gpu_relax_dd::Value kz{0.0, 0.0};
        for (uint32_t p = reduced_row_offsets[reduced];
             p < reduced_row_offsets[reduced + 1u]; ++p) {
            const uint32_t col_representative =
                periodic_representative_nodes[reduced_col_indices[p]];
            const double weight = reduced_values[p];
            kx = gpu_relax_dd::add(kx, gpu_relax_dd::scale(
                gpu_relax_dd::two_diff(mx[col_representative], mrx), weight));
            ky = gpu_relax_dd::add(ky, gpu_relax_dd::scale(
                gpu_relax_dd::two_diff(my[col_representative], mry), weight));
            kz = gpu_relax_dd::add(kz, gpu_relax_dd::scale(
                gpu_relax_dd::two_diff(mz[col_representative], mrz), weight));
        }
        reduced_hx[reduced] = scale * gpu_relax_dd::rounded(kx);
        reduced_hy[reduced] = scale * gpu_relax_dd::rounded(ky);
        reduced_hz[reduced] = scale * gpu_relax_dd::rounded(kz);
    } else {
        double kx = 0.0;
        double ky = 0.0;
        double kz = 0.0;
        for (uint32_t p = reduced_row_offsets[reduced];
             p < reduced_row_offsets[reduced + 1u]; ++p) {
            const uint32_t col_representative =
                periodic_representative_nodes[reduced_col_indices[p]];
            const double weight = reduced_values[p];
            kx = fma(weight, mx[col_representative] - mrx, kx);
            ky = fma(weight, my[col_representative] - mry, ky);
            kz = fma(weight, mz[col_representative] - mrz, kz);
        }
        reduced_hx[reduced] = scale * kx;
        reduced_hy[reduced] = scale * ky;
        reduced_hz[reduced] = scale * kz;
    }
}

__global__ void periodic_reduced_exchange_lift_kernel(
    const uint32_t *__restrict__ periodic_reduced_node,
    const uint8_t *__restrict__ magnetic_node_mask,
    const double *__restrict__ reduced_hx,
    const double *__restrict__ reduced_hy,
    const double *__restrict__ reduced_hz,
    double *__restrict__ hx,
    double *__restrict__ hy,
    double *__restrict__ hz,
    int rows)
{
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[row] == 0u) {
        hx[row] = 0.0;
        hy[row] = 0.0;
        hz[row] = 0.0;
        return;
    }
    const uint32_t reduced = periodic_reduced_node[row];
    hx[row] = reduced_hx[reduced];
    hy[row] = reduced_hy[reduced];
    hz[row] = reduced_hz[reduced];
}

void fullmag_cuda_legacy_sparse_exchange(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values,
    const double *m_component,
    const double *ms,
    const double *inv_lumped_mass,
    const uint8_t *magnetic_node_mask,
    double *h_component,
    int rows,
    cudaStream_t stream,
    bool compensated_accumulation)
{
    if (rows <= 0) {
        return;
    }
    const int num_blocks = (rows + kBlockSize - 1) / kBlockSize;
    if (compensated_accumulation) {
        legacy_sparse_exchange_kernel<true><<<num_blocks, kBlockSize, 0, stream>>>(
            csr_row_offsets,
            csr_col_indices,
            csr_values,
            m_component,
            ms,
            inv_lumped_mass,
            magnetic_node_mask,
            h_component,
            rows);
    } else {
        legacy_sparse_exchange_kernel<false><<<num_blocks, kBlockSize, 0, stream>>>(
            csr_row_offsets,
            csr_col_indices,
            csr_values,
            m_component,
            ms,
            inv_lumped_mass,
            magnetic_node_mask,
            h_component,
            rows);
    }
}

void fullmag_cuda_prepare_exchange_row_scale(
    const double *ms,
    double *row_scale,
    int rows,
    cudaStream_t stream)
{
    const int num_blocks = (rows + kBlockSize - 1) / kBlockSize;
    exchange_row_scale_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        ms, row_scale, rows);
}

void fullmag_cuda_legacy_sparse_exchange_xyz(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values,
    const double *mx,
    const double *my,
    const double *mz,
    const double *row_scale,
    const double *inv_lumped_mass,
    const uint8_t *magnetic_node_mask,
    double *hx,
    double *hy,
    double *hz,
    int rows,
    cudaStream_t stream,
    bool compensated_accumulation)
{
    if (rows <= 0) {
        return;
    }
    const int num_blocks = (rows + kBlockSize - 1) / kBlockSize;
    if (compensated_accumulation) {
        legacy_sparse_exchange_xyz_kernel<true><<<num_blocks, kBlockSize, 0, stream>>>(
            csr_row_offsets, csr_col_indices, csr_values,
            mx, my, mz, row_scale, inv_lumped_mass, magnetic_node_mask,
            hx, hy, hz, rows);
    } else {
        legacy_sparse_exchange_xyz_kernel<false><<<num_blocks, kBlockSize, 0, stream>>>(
            csr_row_offsets, csr_col_indices, csr_values,
            mx, my, mz, row_scale, inv_lumped_mass, magnetic_node_mask,
            hx, hy, hz, rows);
    }
}

void fullmag_cuda_periodic_legacy_sparse_exchange(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values,
    const double *m_component,
    const double *ms,
    const double *lumped_mass,
    const uint32_t *periodic_reduced_node,
    const uint32_t *periodic_representative_nodes,
    const uint8_t *magnetic_node_mask,
    double *h_component,
    int rows,
    cudaStream_t stream)
{
    const int num_blocks = (rows + kBlockSize - 1) / kBlockSize;
    periodic_legacy_sparse_exchange_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        csr_row_offsets,
        csr_col_indices,
        csr_values,
        m_component,
        ms,
        lumped_mass,
        periodic_reduced_node,
        periodic_representative_nodes,
        magnetic_node_mask,
        h_component,
        rows);
}

void fullmag_cuda_periodic_reduced_exchange_xyz(
    const uint32_t *reduced_row_offsets,
    const uint32_t *reduced_col_indices,
    const double *reduced_values,
    const double *reduced_moment,
    const double *mx,
    const double *my,
    const double *mz,
    const uint32_t *periodic_reduced_node,
    const uint32_t *periodic_representative_nodes,
    const uint8_t *magnetic_node_mask,
    double *reduced_hx,
    double *reduced_hy,
    double *reduced_hz,
    double *hx,
    double *hy,
    double *hz,
    int rows,
    int reduced_rows,
    cudaStream_t stream,
    bool compensated_accumulation)
{
    if (rows <= 0 || reduced_rows <= 0) {
        return;
    }
    const int reduced_blocks = (reduced_rows + kBlockSize - 1) / kBlockSize;
    if (compensated_accumulation) {
        periodic_reduced_exchange_kernel<true><<<reduced_blocks, kBlockSize, 0, stream>>>(
            reduced_row_offsets,
            reduced_col_indices,
            reduced_values,
            reduced_moment,
            mx,
            my,
            mz,
            periodic_representative_nodes,
            reduced_hx,
            reduced_hy,
            reduced_hz,
            reduced_rows);
    } else {
        periodic_reduced_exchange_kernel<false><<<reduced_blocks, kBlockSize, 0, stream>>>(
            reduced_row_offsets,
            reduced_col_indices,
            reduced_values,
            reduced_moment,
            mx,
            my,
            mz,
            periodic_representative_nodes,
            reduced_hx,
            reduced_hy,
            reduced_hz,
            reduced_rows);
    }
    const int row_blocks = (rows + kBlockSize - 1) / kBlockSize;
    periodic_reduced_exchange_lift_kernel<<<row_blocks, kBlockSize, 0, stream>>>(
        periodic_reduced_node,
        magnetic_node_mask,
        reduced_hx,
        reduced_hy,
        reduced_hz,
        hx,
        hy,
        hz,
        rows);
}

void fullmag_cuda_legacy_sparse_exchange_energy_blocks(
    const uint32_t *csr_row_offsets,
    const uint32_t *csr_col_indices,
    const double *csr_values,
    const double *mx,
    const double *my,
    const double *mz,
    double *block_sums,
    int rows,
    cudaStream_t stream)
{
    const int num_blocks = (rows + kBlockSize - 1) / kBlockSize;
    legacy_sparse_exchange_energy_blocks_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        csr_row_offsets,
        csr_col_indices,
        csr_values,
        mx,
        my,
        mz,
        block_sums,
        rows);
}

void fullmag_cuda_periodic_reduced_exchange_energy_blocks(
    const uint32_t *reduced_row_offsets,
    const uint32_t *reduced_col_indices,
    const double *reduced_values,
    const uint32_t *periodic_reduced_representative_nodes,
    const double *mx,
    const double *my,
    const double *mz,
    double *block_sums,
    int reduced_rows,
    cudaStream_t stream)
{
    const int num_blocks = (reduced_rows + kBlockSize - 1) / kBlockSize;
    periodic_reduced_exchange_energy_blocks_kernel<<<num_blocks, kBlockSize, 0, stream>>>(
        reduced_row_offsets,
        reduced_col_indices,
        reduced_values,
        periodic_reduced_representative_nodes,
        mx,
        my,
        mz,
        block_sums,
        reduced_rows);
}

void fullmag_cuda_legacy_sparse_exchange_difference_blocks(
    const uint32_t *rows, const uint32_t *cols, const double *values,
    const double *m0x, const double *m0y, const double *m0z,
    const double *m1x, const double *m1y, const double *m1z,
    double *blocks, double *block_absolute_terms, int n, cudaStream_t stream)
{
    legacy_sparse_exchange_difference_blocks_kernel<<<(n + kBlockSize - 1) / kBlockSize, kBlockSize, 0, stream>>>(
        rows, cols, values, m0x, m0y, m0z, m1x, m1y, m1z,
        blocks, block_absolute_terms, n);
}

void fullmag_cuda_periodic_reduced_exchange_difference_blocks(
    const uint32_t *reduced_row_offsets,
    const uint32_t *reduced_col_indices,
    const double *reduced_values,
    const uint32_t *periodic_reduced_representative_nodes,
    const double *current_mx,
    const double *current_my,
    const double *current_mz,
    const double *trial_mx,
    const double *trial_my,
    const double *trial_mz,
    double *block_delta,
    double *block_absolute_terms,
    int reduced_rows,
    cudaStream_t stream)
{
    periodic_reduced_exchange_difference_blocks_kernel<<<
        (reduced_rows + kBlockSize - 1) / kBlockSize,
        kBlockSize,
        0,
        stream>>>(
        reduced_row_offsets,
        reduced_col_indices,
        reduced_values,
        periodic_reduced_representative_nodes,
        current_mx,
        current_my,
        current_mz,
        trial_mx,
        trial_my,
        trial_mz,
        block_delta,
        block_absolute_terms,
        reduced_rows);
}

} // namespace fullmag::fem
