#pragma once

#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"

#include <cstddef>

namespace fullmag::fem::nonlinear::gpu::linear_cuda {

void pack_real(
    const double *input, std::size_t magnetic_dofs, std::size_t first_column,
    std::size_t columns, double *packed, Workspace &workspace);
void pack_complex(
    const Complex64 *input, std::size_t magnetic_dofs, std::size_t first_column,
    std::size_t columns, Complex64 *packed, Workspace &workspace);
void residual_real(
    const double *matrix, const double *rhs, const double *solution,
    std::size_t rows, std::size_t columns, double *relative, Workspace &workspace);
void residual_complex(
    const Complex64 *matrix, const Complex64 *rhs, const Complex64 *solution,
    std::size_t rows, std::size_t columns, double *relative, Workspace &workspace);
void add_real_field(
    const double *field, const double *spin_mass, std::size_t magnetic_dofs,
    std::size_t first_column, std::size_t columns, double *output,
    Workspace &workspace);
void add_complex_field(
    const Complex64 *field, const double *spin_mass, std::size_t magnetic_dofs,
    std::size_t first_column, std::size_t columns, Complex64 *output,
    Workspace &workspace);
void exchange_real(
    const double *matrix, const double *input, std::size_t spin_count,
    std::size_t first_column, std::size_t columns, double *output,
    Workspace &workspace);
void exchange_complex(
    const Complex64 *matrix, const Complex64 *input, std::size_t spin_count,
    std::size_t first_column, std::size_t columns, Complex64 *output,
    Workspace &workspace);
void scale_real_matrix(double *matrix, std::size_t rows, std::size_t columns,
                       const double *row_scale, double factor, Workspace &workspace);
void scale_complex_matrix(Complex64 *matrix, std::size_t rows, std::size_t columns,
                          const double *row_scale, double factor, Workspace &workspace);
void split_complex(
    const Complex64 *input, std::size_t count, double *real, double *imag,
    Workspace &workspace);
void combine_complex(
    const double *real, const double *imag, std::size_t count,
    Complex64 *output, Workspace &workspace);
void zero_complex(Complex64 *output, std::size_t count, Workspace &workspace);

} // namespace fullmag::fem::nonlinear::gpu::linear_cuda
