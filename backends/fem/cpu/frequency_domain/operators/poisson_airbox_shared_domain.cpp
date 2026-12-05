#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "cpu/frequency_domain/floquet_airbox_operator.hpp"
#include "cpu/frequency_domain/floquet_k_classification.hpp"
#include "cpu/frequency_domain/mfem_linearized_operator.hpp"

#if FULLMAG_HAS_MFEM_STACK

#include "context.hpp"
#include "fem_common.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "core/fem_marker_map.hpp"
#include "frequency_domain/canonical_digest.hpp"
#include "frequency_domain/linearization_state.hpp"
#include "frequency_domain/mesh_symmetry_certificate.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <limits>
#include <map>
#include <memory>
#include <set>
#include <string>
#include <stdexcept>
#include <tuple>
#include <utility>
#include <vector>

namespace fullmag::fem::frequency_domain {
namespace {

// F01: keep the mixed-P1 frequency-domain blocks on one geometry-aware
// overintegrated policy.  Prism6 shape gradients are linear on the reference
// prism, so their products are quadratic; order 1 is therefore an
// hourglass-producing rule.  The MFEM 4.7 tetrahedron order-4 rule contains a
// negative weight, while the exchange producer requires every physical
// quadrature weight to be positive.  Use the next positive tetrahedron rule
// for compatibility with that image and retain order 4 for prism6 (triangle
// order 4 x segment order 4).  Newer MFEM releases may make simplex order4
// positive, but do not change this explicit backend policy implicitly.
constexpr int kFrequencyDomainP1TetrahedronQuadratureOrder = 5;
constexpr int kFrequencyDomainP1PrismQuadratureOrder = 4;
constexpr char kFrequencyDomainP1QuadraturePolicy[] =
    "p1_geometry_aware_tet5_prism4_positive";

struct QuadratureProvenanceKey {
    std::string geometry{};
    int finite_element_order = 0;
    int requested_quadrature_order = 0;
    int resolved_quadrature_order = 0;
    int rule_npoints = 0;

    bool operator<(const QuadratureProvenanceKey &other) const noexcept
    {
        return std::tie(
                   geometry,
                   finite_element_order,
                   requested_quadrature_order,
                   resolved_quadrature_order,
                   rule_npoints) <
            std::tie(
                other.geometry,
                other.finite_element_order,
                other.requested_quadrature_order,
                other.resolved_quadrature_order,
                other.rule_npoints);
    }
};

std::string quadrature_provenance_json(
    const std::map<QuadratureProvenanceKey, std::uint64_t> &entries,
    std::uint64_t element_count)
{
    std::string json =
        "{\"schema_version\":\"poisson_airbox_shared_domain_quadrature.v1\","
        "\"policy\":\"" + std::string(kFrequencyDomainP1QuadraturePolicy) +
        "\",\"element_count\":" + std::to_string(element_count) +
        ",\"entries\":[";
    bool first = true;
    for (const auto &[key, count] : entries) {
        if (!first) {
            json += ',';
        }
        first = false;
        json += "{\"geometry\":\"" + key.geometry +
            "\",\"finite_element_order\":" +
            std::to_string(key.finite_element_order) +
            ",\"requested_quadrature_order\":" +
            std::to_string(key.requested_quadrature_order) +
            ",\"resolved_quadrature_order\":" +
            std::to_string(key.resolved_quadrature_order) +
            ",\"rule_npoints\":" + std::to_string(key.rule_npoints) +
            ",\"element_count\":" + std::to_string(count) + "}";
    }
    json += "]}";
    return json;
}

const char *frequency_domain_p1_geometry_name(mfem::Geometry::Type geometry)
{
    switch (geometry) {
    case mfem::Geometry::TETRAHEDRON:
        return "tet4";
    case mfem::Geometry::PRISM:
        return "prism6";
    default:
        return "unsupported";
    }
}

int frequency_domain_p1_quadrature_order(mfem::Geometry::Type geometry)
{
    switch (geometry) {
    case mfem::Geometry::TETRAHEDRON:
        return kFrequencyDomainP1TetrahedronQuadratureOrder;
    case mfem::Geometry::PRISM:
        return kFrequencyDomainP1PrismQuadratureOrder;
    default:
        throw std::invalid_argument(
            "frequency-domain P1 quadrature supports only tet4 or prism6 elements");
    }
}

const mfem::IntegrationRule &frequency_domain_p1_quadrature(
    const mfem::FiniteElement &finite_element)
{
    const mfem::IntegrationRule &rule = mfem::IntRules.Get(
        finite_element.GetGeomType(),
        frequency_domain_p1_quadrature_order(finite_element.GetGeomType()));
    for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
        if (!std::isfinite(rule.IntPoint(point_index).weight) ||
            !(rule.IntPoint(point_index).weight > 0.0)) {
            throw std::invalid_argument(
                "frequency-domain P1 quadrature policy requires positive reference weights");
        }
    }
    return rule;
}

constexpr std::uint32_t kInactiveMagneticClass = std::numeric_limits<std::uint32_t>::max();

struct SparseAccumulator {
    std::uint64_t row_count = 0;
    std::uint64_t column_count = 0;
    std::vector<std::map<std::uint32_t, double>> rows{};

    SparseAccumulator(std::uint64_t rows_in, std::uint64_t columns_in)
        : row_count(rows_in)
        , column_count(columns_in)
        , rows(static_cast<std::size_t>(rows_in))
    {
    }

    void add(std::uint64_t row, std::uint64_t column, double value)
    {
        if (value == 0.0) {
            return;
        }
        rows[static_cast<std::size_t>(row)][static_cast<std::uint32_t>(column)] += value;
    }

    void finish(PoissonAirboxSharedDomainCsrMatrix &out) const
    {
        out = PoissonAirboxSharedDomainCsrMatrix{};
        out.row_count = row_count;
        out.column_count = column_count;
        out.row_offsets.reserve(rows.size() + 1u);
        out.row_offsets.push_back(0u);
        for (const auto &row : rows) {
            for (const auto &[column, value] : row) {
                if (value == 0.0) {
                    continue;
                }
                if (!std::isfinite(value)) {
                    throw std::invalid_argument(
                        "shared-domain CSR assembly produced a non-finite value");
                }
                out.column_indices.push_back(column);
                out.values.push_back(value);
            }
            if (out.values.size() > std::numeric_limits<std::uint32_t>::max()) {
                throw std::overflow_error("shared-domain CSR nnz exceeds uint32 range");
            }
            out.row_offsets.push_back(static_cast<std::uint32_t>(out.values.size()));
        }
    }
};

using Complex = std::complex<double>;

struct ComplexSparseAccumulator {
    std::uint64_t row_count = 0;
    std::uint64_t column_count = 0;
    std::vector<std::map<std::uint32_t, Complex>> rows{};

    ComplexSparseAccumulator(std::uint64_t rows_in, std::uint64_t columns_in)
        : row_count(rows_in)
        , column_count(columns_in)
        , rows(static_cast<std::size_t>(rows_in))
    {
    }

    void add(std::uint64_t row, std::uint64_t column, Complex value)
    {
        if (row >= row_count || column >= column_count ||
            column > std::numeric_limits<std::uint32_t>::max()) {
            throw std::out_of_range("shared-domain complex CSR entry is out of range");
        }
        if (value == Complex{}) {
            return;
        }
        rows[static_cast<std::size_t>(row)][static_cast<std::uint32_t>(column)] += value;
    }

    void finish(PoissonAirboxSharedDomainComplexCsrMatrix &out) const
    {
        out = PoissonAirboxSharedDomainComplexCsrMatrix{};
        out.row_count = row_count;
        out.column_count = column_count;
        out.row_offsets.reserve(rows.size() + 1u);
        out.row_offsets.push_back(0u);
        for (const auto &row : rows) {
            for (const auto &[column, value] : row) {
                if (value == Complex{}) {
                    continue;
                }
                if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
                    throw std::invalid_argument(
                        "shared-domain complex CSR assembly produced a non-finite value");
                }
                out.column_indices.push_back(column);
                out.values.push_back(value);
            }
            if (out.values.size() > std::numeric_limits<std::uint32_t>::max()) {
                throw std::overflow_error(
                    "shared-domain complex CSR nnz exceeds uint32 range");
            }
            out.row_offsets.push_back(static_cast<std::uint32_t>(out.values.size()));
        }
    }
};

bool complex_csr_is_valid(
    const PoissonAirboxSharedDomainComplexCsrMatrix &matrix) noexcept
{
    if (matrix.row_count == 0u || matrix.column_count == 0u ||
        matrix.row_count == std::numeric_limits<std::uint64_t>::max() ||
        matrix.row_count > std::numeric_limits<std::size_t>::max() ||
        matrix.row_offsets.size() !=
            static_cast<std::size_t>(matrix.row_count + 1u) ||
        matrix.column_indices.size() != matrix.values.size() ||
        matrix.row_offsets.empty() || matrix.row_offsets.front() != 0u ||
        matrix.row_offsets.back() != matrix.values.size()) {
        return false;
    }
    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        if (matrix.row_offsets[static_cast<std::size_t>(row)] >
            matrix.row_offsets[static_cast<std::size_t>(row + 1u)]) {
            return false;
        }
    }
    for (std::size_t index = 0u; index < matrix.values.size(); ++index) {
        if (matrix.column_indices[index] >= matrix.column_count ||
            !std::isfinite(matrix.values[index].real()) ||
            !std::isfinite(matrix.values[index].imag())) {
            return false;
        }
    }
    return true;
}

bool copy_mfem_complex_matrix(
    const mfem::ComplexSparseMatrix &source,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    const mfem::SparseMatrix &real = source.real();
    const mfem::SparseMatrix &imaginary = source.imag();
    if (real.Height() <= 0 || real.Width() <= 0 ||
        real.Height() != imaginary.Height() || real.Width() != imaginary.Width() ||
        static_cast<std::uint64_t>(real.Height()) >
            std::numeric_limits<std::uint32_t>::max() ||
        static_cast<std::uint64_t>(real.Width()) >
            std::numeric_limits<std::uint32_t>::max()) {
        error = "Floquet MFEM complex block has invalid dimensions";
        return false;
    }
    try {
        ComplexSparseAccumulator accumulator(
            static_cast<std::uint64_t>(real.Height()),
            static_cast<std::uint64_t>(real.Width()));
        mfem::Array<int> real_columns;
        mfem::Array<int> imaginary_columns;
        mfem::Vector real_values;
        mfem::Vector imaginary_values;
        for (int row = 0; row < real.Height(); ++row) {
            real.GetRow(row, real_columns, real_values);
            imaginary.GetRow(row, imaginary_columns, imaginary_values);
            if (real_columns.Size() != real_values.Size() ||
                imaginary_columns.Size() != imaginary_values.Size()) {
                error = "Floquet MFEM complex block row storage is inconsistent";
                return false;
            }
            for (int index = 0; index < real_columns.Size(); ++index) {
                if (real_columns[index] < 0) {
                    error = "Floquet MFEM complex block has a negative column index";
                    return false;
                }
                accumulator.add(
                    static_cast<std::uint64_t>(row),
                    static_cast<std::uint64_t>(real_columns[index]),
                    Complex(real_values[index], 0.0));
            }
            for (int index = 0; index < imaginary_columns.Size(); ++index) {
                if (imaginary_columns[index] < 0) {
                    error = "Floquet MFEM complex block has a negative column index";
                    return false;
                }
                accumulator.add(
                    static_cast<std::uint64_t>(row),
                    static_cast<std::uint64_t>(imaginary_columns[index]),
                    Complex(0.0, imaginary_values[index]));
            }
        }
        accumulator.finish(out);
        return true;
    } catch (const std::exception &exception) {
        error = exception.what();
        return false;
    }
}

bool copy_real_csr_as_complex(
    const CsrMatrixView &source,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    if (source.row_count == 0u || source.column_count == 0u ||
        source.row_offsets == nullptr ||
        source.row_offsets_len != source.row_count + 1u ||
        source.column_indices_len != source.values_len ||
        (source.values_len > 0u &&
         (source.column_indices == nullptr || source.values == nullptr)) ||
        source.row_offsets[0] != 0u ||
        source.row_offsets[source.row_count] != source.values_len) {
        error = "shared-domain real CSR block is invalid";
        return false;
    }
    for (std::uint64_t row = 0u; row < source.row_count; ++row) {
        if (source.row_offsets[row] > source.row_offsets[row + 1u]) {
            error = "shared-domain real CSR row offsets are not monotone";
            return false;
        }
    }
    for (std::uint64_t entry = 0u; entry < source.values_len; ++entry) {
        if (source.column_indices[entry] >= source.column_count ||
            !std::isfinite(source.values[entry])) {
            error = "shared-domain real CSR block contains an invalid entry";
            return false;
        }
    }
    try {
        ComplexSparseAccumulator accumulator(source.row_count, source.column_count);
        for (std::uint64_t row = 0u; row < source.row_count; ++row) {
            for (std::uint32_t entry = source.row_offsets[row];
                 entry < source.row_offsets[row + 1u];
                 ++entry) {
                accumulator.add(
                    row,
                    source.column_indices[entry],
                    Complex(source.values[entry], 0.0));
            }
        }
        accumulator.finish(out);
        return true;
    } catch (const std::exception &exception) {
        error = exception.what();
        return false;
    }
}

bool complex_csr_multiply(
    const PoissonAirboxSharedDomainComplexCsrMatrix &left,
    const PoissonAirboxSharedDomainComplexCsrMatrix &right,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    if (!complex_csr_is_valid(left) || !complex_csr_is_valid(right) ||
        left.column_count != right.row_count) {
        error = "Floquet complex CSR multiplication shape mismatch";
        return false;
    }
    try {
        ComplexSparseAccumulator accumulator(left.row_count, right.column_count);
        for (std::uint64_t row = 0u; row < left.row_count; ++row) {
            const std::uint32_t begin = left.row_offsets[static_cast<std::size_t>(row)];
            const std::uint32_t end = left.row_offsets[static_cast<std::size_t>(row + 1u)];
            for (std::uint32_t left_entry = begin; left_entry < end; ++left_entry) {
                const std::uint32_t middle = left.column_indices[left_entry];
                const Complex left_value = left.values[left_entry];
                const std::uint32_t right_begin =
                    right.row_offsets[static_cast<std::size_t>(middle)];
                const std::uint32_t right_end =
                    right.row_offsets[static_cast<std::size_t>(middle + 1u)];
                for (std::uint32_t right_entry = right_begin;
                     right_entry < right_end;
                     ++right_entry) {
                    accumulator.add(
                        row,
                        right.column_indices[right_entry],
                        left_value * right.values[right_entry]);
                }
            }
        }
        accumulator.finish(out);
        return true;
    } catch (const std::exception &exception) {
        error = exception.what();
        return false;
    }
}

bool complex_csr_conjugate_transpose(
    const PoissonAirboxSharedDomainComplexCsrMatrix &source,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    if (!complex_csr_is_valid(source)) {
        error = "Floquet complex CSR conjugate-transpose input is invalid";
        return false;
    }
    try {
        ComplexSparseAccumulator accumulator(source.column_count, source.row_count);
        for (std::uint64_t row = 0u; row < source.row_count; ++row) {
            for (std::uint32_t entry = source.row_offsets[static_cast<std::size_t>(row)];
                 entry < source.row_offsets[static_cast<std::size_t>(row + 1u)];
                 ++entry) {
                accumulator.add(
                    source.column_indices[entry],
                    row,
                    std::conj(source.values[entry]));
            }
        }
        accumulator.finish(out);
        return true;
    } catch (const std::exception &exception) {
        error = exception.what();
        return false;
    }
}

bool project_real_csr_with_complex_constraint(
    const CsrMatrixView &full_matrix,
    const PoissonAirboxSharedDomainComplexCsrMatrix &constraint,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    PoissonAirboxSharedDomainComplexCsrMatrix full_complex{};
    PoissonAirboxSharedDomainComplexCsrMatrix constrained{};
    PoissonAirboxSharedDomainComplexCsrMatrix adjoint{};
    if (!copy_real_csr_as_complex(full_matrix, full_complex, error) ||
        full_complex.row_count != constraint.row_count ||
        !complex_csr_multiply(full_complex, constraint, constrained, error) ||
        !complex_csr_conjugate_transpose(constraint, adjoint, error) ||
        !complex_csr_multiply(adjoint, constrained, out, error)) {
        if (error.empty()) {
            error = "Floquet phase projection shape mismatch";
        }
        return false;
    }
    return true;
}

bool validate_symmetric_real_tangent_mass(
    const CsrMatrixView &matrix,
    std::string &error)
{
    // The caller supplies the internally assembled real symmetric mass form;
    // require its exact CSR symmetry before constructing the Hermitian half.
    if (matrix.row_count == 0u || matrix.row_count != matrix.column_count ||
        matrix.row_count == std::numeric_limits<std::uint64_t>::max() ||
        matrix.row_count > std::numeric_limits<std::uint32_t>::max() ||
        matrix.row_offsets == nullptr ||
        matrix.row_offsets_len != matrix.row_count + 1u ||
        matrix.column_indices_len != matrix.values_len ||
        matrix.values_len == 0u ||
        matrix.values_len > std::numeric_limits<std::uint32_t>::max() ||
        matrix.column_indices == nullptr || matrix.values == nullptr ||
        matrix.row_offsets[0] != 0u ||
        matrix.row_offsets[matrix.row_count] != matrix.values_len) {
        error = "Floquet tangent mass input is not a valid square real CSR matrix";
        return false;
    }

    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        const std::uint32_t begin = matrix.row_offsets[row];
        const std::uint32_t end = matrix.row_offsets[row + 1u];
        if (begin > end || end > matrix.values_len) {
            error = "Floquet tangent mass input has invalid CSR row offsets";
            return false;
        }
        std::uint32_t previous_column = 0u;
        bool first_entry = true;
        for (std::uint32_t entry = begin; entry < end; ++entry) {
            const std::uint32_t column = matrix.column_indices[entry];
            if (column >= matrix.column_count || !std::isfinite(matrix.values[entry])) {
                error = "Floquet tangent mass input contains an invalid or non-finite entry";
                return false;
            }
            if (!first_entry && column <= previous_column) {
                error = "Floquet tangent mass input CSR rows are not strictly ordered";
                return false;
            }
            previous_column = column;
            first_entry = false;
        }
    }

    for (std::uint64_t row = 0u; row < matrix.row_count; ++row) {
        for (std::uint32_t entry = matrix.row_offsets[row];
             entry < matrix.row_offsets[row + 1u];
             ++entry) {
            const std::uint32_t column = matrix.column_indices[entry];
            const std::uint32_t reverse_begin = matrix.row_offsets[column];
            const std::uint32_t reverse_end = matrix.row_offsets[column + 1u];
            const auto reverse = std::lower_bound(
                matrix.column_indices + reverse_begin,
                matrix.column_indices + reverse_end,
                static_cast<std::uint32_t>(row));
            if (reverse == matrix.column_indices + reverse_end ||
                *reverse != row ||
                matrix.values[static_cast<std::size_t>(
                    reverse - matrix.column_indices)] != matrix.values[entry]) {
                error = "Floquet tangent mass input is not exactly symmetric";
                return false;
            }
        }
    }
    return true;
}

bool project_positive_tangent_mass_with_complex_constraint(
    const CsrMatrixView &full_mass,
    const PoissonAirboxSharedDomainComplexCsrMatrix &constraint,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    if (!validate_symmetric_real_tangent_mass(full_mass, error)) {
        return false;
    }
    if (!complex_csr_is_valid(constraint) ||
        constraint.column_count > std::numeric_limits<std::uint32_t>::max() ||
        full_mass.row_count != constraint.row_count) {
        error = "Floquet tangent mass phase-constraint shape is invalid";
        return false;
    }

    PoissonAirboxSharedDomainComplexCsrMatrix full_complex{};
    PoissonAirboxSharedDomainComplexCsrMatrix constrained{};
    PoissonAirboxSharedDomainComplexCsrMatrix adjoint{};
    if (!copy_real_csr_as_complex(full_mass, full_complex, error) ||
        !complex_csr_multiply(full_complex, constraint, constrained, error) ||
        !complex_csr_conjugate_transpose(constraint, adjoint, error)) {
        return false;
    }

    try {
        ComplexSparseAccumulator upper(adjoint.row_count, constrained.column_count);
        for (std::uint64_t row = 0u; row < adjoint.row_count; ++row) {
            for (std::uint32_t left_entry = adjoint.row_offsets[
                     static_cast<std::size_t>(row)];
                 left_entry < adjoint.row_offsets[static_cast<std::size_t>(row + 1u)];
                 ++left_entry) {
                const std::uint32_t middle = adjoint.column_indices[left_entry];
                const Complex left_value = adjoint.values[left_entry];
                for (std::uint32_t right_entry = constrained.row_offsets[
                         static_cast<std::size_t>(middle)];
                     right_entry < constrained.row_offsets[
                         static_cast<std::size_t>(middle + 1u)];
                     ++right_entry) {
                    const std::uint32_t column = constrained.column_indices[right_entry];
                    if (column < row) {
                        continue;
                    }
                    upper.add(
                        row,
                        column,
                        left_value * constrained.values[right_entry]);
                }
            }
        }

        ComplexSparseAccumulator hermitian(adjoint.row_count, constrained.column_count);
        for (std::uint64_t row = 0u; row < adjoint.row_count; ++row) {
            const auto diagonal = upper.rows[static_cast<std::size_t>(row)].find(
                static_cast<std::uint32_t>(row));
            if (diagonal == upper.rows[static_cast<std::size_t>(row)].end() ||
                !std::isfinite(diagonal->second.real()) ||
                !std::isfinite(diagonal->second.imag()) ||
                !(diagonal->second.real() > 0.0)) {
                error = "Floquet positive tangent mass projection has a non-positive diagonal";
                return false;
            }
            const double diagonal_scale = std::max(
                std::abs(diagonal->second.real()),
                std::abs(diagonal->second.imag()));
            if (std::abs(diagonal->second.imag()) >
                64.0 * std::numeric_limits<double>::epsilon() * diagonal_scale) {
                error = "Floquet positive tangent mass diagonal is not real to roundoff";
                return false;
            }
            for (const auto &[column, accumulated] :
                 upper.rows[static_cast<std::size_t>(row)]) {
                Complex value = accumulated;
                if (row == column) {
                    // C^H M C has a real diagonal for real symmetric M.
                    // Materialize that exact structure rather than retaining
                    // cancellation noise from the complex multiply.
                    value = Complex(value.real(), 0.0);
                }
                hermitian.add(row, column, value);
                if (row != column) {
                    hermitian.add(column, row, std::conj(value));
                }
            }
        }
        hermitian.finish(out);
        return true;
    } catch (const std::exception &exception) {
        error = exception.what();
        return false;
    }
}

bool project_accumulator_with_complex_constraint(
    const SparseAccumulator &full_matrix,
    const PoissonAirboxSharedDomainComplexCsrMatrix &constraint,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    PoissonAirboxSharedDomainCsrMatrix full_real{};
    full_matrix.finish(full_real);
    return project_real_csr_with_complex_constraint(
        full_real.view(), constraint, out, error);
}

void copy_error(char out[256], const char *message) noexcept
{
    if (out == nullptr) {
        return;
    }
    std::strncpy(out, message != nullptr ? message : "", 255);
    out[255] = '\0';
}

bool finite_positive(double value) noexcept
{
    return std::isfinite(value) && value > 0.0;
}

bool validate_tangent_frame_buffer(
    const TangentFrameNode *frames,
    std::uint64_t node_count,
    char error_message[256]) noexcept
{
    if (frames == nullptr) {
        copy_error(error_message, "linearization_descriptor_frame_source_invalid");
        return false;
    }
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const TangentFrameNode &frame = frames[static_cast<std::size_t>(node)];
        const double m_norm = std::sqrt(dot3(frame.m, frame.m));
        const double e1_norm = std::sqrt(dot3(frame.e1, frame.e1));
        const double e2_norm = std::sqrt(dot3(frame.e2, frame.e2));
        const double cross_e1_e2[3] = {
            frame.e1[1] * frame.e2[2] - frame.e1[2] * frame.e2[1],
            frame.e1[2] * frame.e2[0] - frame.e1[0] * frame.e2[2],
            frame.e1[0] * frame.e2[1] - frame.e1[1] * frame.e2[0],
        };
        if (!finite_positive(m_norm) || !finite_positive(e1_norm) ||
            !finite_positive(e2_norm) || std::abs(m_norm - 1.0) > 1.0e-8 ||
            std::abs(e1_norm - 1.0) > 1.0e-8 ||
            std::abs(e2_norm - 1.0) > 1.0e-8 ||
            std::abs(dot3(frame.m, frame.e1)) > 1.0e-8 ||
            std::abs(dot3(frame.m, frame.e2)) > 1.0e-8 ||
            std::abs(dot3(frame.e1, frame.e2)) > 1.0e-8 ||
            std::abs(cross_e1_e2[0] - frame.m[0]) > 1.0e-8 ||
            std::abs(cross_e1_e2[1] - frame.m[1]) > 1.0e-8 ||
            std::abs(cross_e1_e2[2] - frame.m[2]) > 1.0e-8) {
            copy_error(error_message, "linearization_descriptor_frame_source_invalid");
            return false;
        }
    }
    return true;
}

FrequencyDomainStatus validate_linearization_descriptor_common(
    const FullmagFemModalLinearizationDescriptor &descriptor,
    std::uint64_t expected_node_count,
    char error_message[256]) noexcept
{
    const std::uint32_t known_terms =
        FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_KNOWN_TERMS;
    const auto nonempty = [](const char *value) {
        return value != nullptr && value[0] != '\0';
    };
    const auto sha256 = [](const char *value) {
        if (value == nullptr || std::strlen(value) != 71u ||
            std::strncmp(value, "sha256:", 7u) != 0) {
            return false;
        }
        for (std::size_t index = 7u; index < 71u; ++index) {
            if (!std::isxdigit(static_cast<unsigned char>(value[index]))) {
                return false;
            }
        }
        return true;
    };
    const auto finite_span = [](const double *values, std::uint64_t count) {
        if (count > 0u && values == nullptr) {
            return false;
        }
        for (std::uint64_t index = 0u; index < count; ++index) {
            if (!std::isfinite(values[index])) {
                return false;
            }
        }
        return true;
    };
    const auto optional_span = [&](const void *values, std::uint64_t count) {
        return (values == nullptr && count == 0u) ||
            (values != nullptr && count > 0u);
    };
    const auto term_digest_valid = [&](std::uint32_t term, const char *digest) {
        if ((descriptor.term_presence_mask & term) != 0u) {
            return sha256(digest);
        }
        return digest == nullptr || digest[0] == '\0';
    };
    if (descriptor.abi_version != FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION ||
        descriptor.reserved0 != 0u ||
        descriptor.struct_size < sizeof(FullmagFemModalLinearizationDescriptor) ||
        descriptor.schema_version == nullptr ||
        std::strcmp(descriptor.schema_version,
                    FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA) != 0 ||
        descriptor.node_count != expected_node_count ||
        descriptor.tangent_dof_count != 2u * expected_node_count ||
        descriptor.reserved_contract_flags != 0u ||
        (descriptor.term_presence_mask & ~known_terms) != 0u ||
        !descriptor.coordinate_unit || std::strcmp(descriptor.coordinate_unit, "m") != 0 ||
        !descriptor.magnetisation_unit || std::strcmp(descriptor.magnetisation_unit, "A/m") != 0 ||
        !descriptor.time_unit || std::strcmp(descriptor.time_unit, "s") != 0 ||
        !descriptor.frequency_unit || std::strcmp(descriptor.frequency_unit, "Hz") != 0 ||
        !descriptor.angular_frequency_unit ||
            std::strcmp(descriptor.angular_frequency_unit, "rad/s") != 0 ||
        !nonempty(descriptor.linearization_state_digest) ||
        !sha256(descriptor.linearization_state_digest) ||
        !nonempty(descriptor.equilibrium_digest) || !sha256(descriptor.equilibrium_digest) ||
        !nonempty(descriptor.operator_input_digest) || !sha256(descriptor.operator_input_digest) ||
        descriptor.tangent_frame_xyz == nullptr ||
        descriptor.tangent_frame_xyz_count != 6u * expected_node_count ||
        descriptor.equilibrium_m0_xyz == nullptr ||
        descriptor.equilibrium_m0_xyz_count != 3u * expected_node_count ||
        descriptor.effective_field_h_eff0_xyz == nullptr ||
        descriptor.effective_field_h_eff0_xyz_count != 3u * expected_node_count ||
        !finite_span(descriptor.tangent_frame_xyz, descriptor.tangent_frame_xyz_count) ||
        !finite_span(descriptor.equilibrium_m0_xyz, descriptor.equilibrium_m0_xyz_count) ||
        !finite_span(descriptor.effective_field_h_eff0_xyz,
                     descriptor.effective_field_h_eff0_xyz_count) ||
        !finite_span(descriptor.external_field_h_ext0_xyz,
                     descriptor.external_field_h_ext0_xyz_count) ||
        (descriptor.external_field_h_ext0_xyz != nullptr &&
         descriptor.external_field_h_ext0_xyz_count != 3u * expected_node_count) ||
        (descriptor.alpha_per_node != nullptr &&
         descriptor.alpha_per_node_count != expected_node_count) ||
        !finite_span(descriptor.alpha_per_node, descriptor.alpha_per_node_count) ||
        !optional_span(descriptor.external_field_h_ext0_xyz,
                       descriptor.external_field_h_ext0_xyz_count) ||
        !optional_span(descriptor.alpha_per_node, descriptor.alpha_per_node_count) ||
        !term_digest_valid(FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE,
                           descriptor.exchange_term_digest) ||
        !term_digest_valid(FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD,
                           descriptor.field_term_digest) ||
        !term_digest_valid(FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY,
                           descriptor.anisotropy_term_digest) ||
        !term_digest_valid(FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI,
                           descriptor.dmi_term_digest) ||
        !term_digest_valid(FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG,
                           descriptor.demag_term_digest)) {
        copy_error(error_message, "linearization_descriptor_contract_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    const bool has_anisotropy =
        (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY) != 0u;
    if (has_anisotropy) {
        if (descriptor.uniaxial_axis_xyz == nullptr ||
            descriptor.uniaxial_axis_xyz_count != 3u * expected_node_count ||
            descriptor.uniaxial_anisotropy_field_a_per_m == nullptr ||
            (descriptor.uniaxial_anisotropy_field_count != 1u &&
             descriptor.uniaxial_anisotropy_field_count != expected_node_count) ||
            !finite_span(descriptor.uniaxial_axis_xyz, descriptor.uniaxial_axis_xyz_count) ||
            !finite_span(descriptor.uniaxial_anisotropy_field_a_per_m,
                         descriptor.uniaxial_anisotropy_field_count)) {
            copy_error(error_message, "linearization_descriptor_contract_invalid");
            return FrequencyDomainStatus::validation_error;
        }
    } else if (descriptor.uniaxial_axis_xyz != nullptr ||
               descriptor.uniaxial_axis_xyz_count != 0u ||
               descriptor.uniaxial_anisotropy_field_a_per_m != nullptr ||
               descriptor.uniaxial_anisotropy_field_count != 0u) {
        copy_error(error_message, "linearization_descriptor_contract_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    const bool has_dmi =
        (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI) != 0u;
    if (has_dmi) {
        const bool dmi_ms_valid = optional_span(
            descriptor.dmi_ms_field, descriptor.dmi_ms_field_count) &&
            (descriptor.dmi_ms_field_count == 0u ||
             descriptor.dmi_ms_field_count == expected_node_count) &&
            finite_span(descriptor.dmi_ms_field, descriptor.dmi_ms_field_count);
        if (descriptor.dmi_elements == nullptr || descriptor.dmi_element_count == 0u ||
            descriptor.dmi_lumped_mass == nullptr || descriptor.dmi_lumped_mass_count == 0u ||
            !dmi_ms_valid || !std::isfinite(descriptor.dmi_uniform_ms) ||
            (descriptor.dmi_ms_field_count == 0u && descriptor.dmi_uniform_ms <= 0.0) ||
            !finite_span(descriptor.dmi_lumped_mass, descriptor.dmi_lumped_mass_count)) {
            copy_error(error_message, "linearization_descriptor_contract_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t index = 0u; index < descriptor.dmi_element_count; ++index) {
            const auto &element = descriptor.dmi_elements[index];
            if (!std::isfinite(element.weight) || !std::isfinite(element.d) ||
                !finite_span(element.shape, 4u) || !finite_span(element.grad_shape, 12u) ||
                !finite_span(element.normal, 3u)) {
                copy_error(error_message, "linearization_descriptor_contract_invalid");
                return FrequencyDomainStatus::validation_error;
            }
            for (std::uint32_t local = 0u; local < 4u; ++local) {
                if (element.node_indices[local] >= expected_node_count) {
                    copy_error(error_message, "linearization_descriptor_contract_invalid");
                    return FrequencyDomainStatus::validation_error;
                }
            }
        }
    } else if (descriptor.dmi_elements != nullptr || descriptor.dmi_element_count != 0u ||
               descriptor.dmi_lumped_mass != nullptr || descriptor.dmi_lumped_mass_count != 0u ||
               descriptor.dmi_ms_field != nullptr || descriptor.dmi_ms_field_count != 0u) {
        copy_error(error_message, "linearization_descriptor_contract_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    const bool has_exchange =
        (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u;
    if (!has_exchange &&
        (descriptor.exchange_edges != nullptr || descriptor.exchange_edge_count != 0u)) {
        copy_error(error_message, "linearization_descriptor_contract_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    const bool has_demag =
        (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG) != 0u;
    if (has_demag && (descriptor.demag_provider_signature == nullptr ||
                     descriptor.demag_provider_signature[0] == '\0')) {
        copy_error(error_message, "linearization_descriptor_contract_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    if (!has_demag && (descriptor.demag_provider_signature != nullptr &&
                      descriptor.demag_provider_signature[0] != '\0')) {
        copy_error(error_message, "linearization_descriptor_contract_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    if (descriptor.saturation_magnetisation_a_per_m != nullptr) {
        if (descriptor.saturation_magnetisation_count != expected_node_count ||
            !finite_span(descriptor.saturation_magnetisation_a_per_m,
                         descriptor.saturation_magnetisation_count)) {
            copy_error(error_message, "linearization_descriptor_contract_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t node = 0u; node < expected_node_count; ++node) {
            if (!finite_positive(descriptor.saturation_magnetisation_a_per_m[node])) {
                copy_error(error_message, "linearization_descriptor_contract_invalid");
                return FrequencyDomainStatus::validation_error;
            }
        }
    } else if (!finite_positive(descriptor.uniform_saturation_magnetisation_a_per_m)) {
        copy_error(error_message, "linearization_descriptor_contract_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus materialize_descriptor_tangent_frames(
    const FullmagFemModalLinearizationDescriptor &descriptor,
    std::uint64_t expected_node_count,
    std::vector<TangentFrameNode> &out_frames,
    char error_message[256]) noexcept
{
    if (descriptor.abi_version !=
            FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION ||
        descriptor.struct_size < sizeof(FullmagFemModalLinearizationDescriptor) ||
        descriptor.node_count != expected_node_count ||
        descriptor.tangent_dof_count != 2u * expected_node_count ||
        descriptor.tangent_frame_xyz == nullptr ||
        descriptor.tangent_frame_xyz_count != 6u * expected_node_count ||
        descriptor.equilibrium_m0_xyz == nullptr ||
        descriptor.equilibrium_m0_xyz_count != 3u * expected_node_count) {
        copy_error(error_message,
                   "linearization_descriptor_frame_dimensions_invalid");
        return FrequencyDomainStatus::validation_error;
    }
    out_frames.assign(static_cast<std::size_t>(expected_node_count), TangentFrameNode{});
    for (std::uint64_t node = 0; node < expected_node_count; ++node) {
        TangentFrameNode &frame = out_frames[static_cast<std::size_t>(node)];
        for (int axis = 0; axis < 3; ++axis) {
            frame.m[axis] = descriptor.equilibrium_m0_xyz[3u * node + axis];
            frame.e1[axis] = descriptor.tangent_frame_xyz[6u * node + axis];
            frame.e2[axis] = descriptor.tangent_frame_xyz[6u * node + 3u + axis];
        }
    }
    if (!validate_tangent_frame_buffer(
            out_frames.data(), expected_node_count, error_message)) {
        return FrequencyDomainStatus::validation_error;
    }
    return FrequencyDomainStatus::ok;
}

bool csr_is_valid(const CsrMatrixView &matrix, std::uint64_t expected_dimension) noexcept
{
    if (matrix.row_count != expected_dimension ||
        matrix.column_count != expected_dimension ||
        matrix.row_offsets == nullptr ||
        matrix.row_offsets_len != expected_dimension + 1u ||
        matrix.column_indices_len != matrix.values_len ||
        (matrix.values_len > 0 &&
         (matrix.column_indices == nullptr || matrix.values == nullptr)) ||
        matrix.row_offsets[0] != 0u ||
        matrix.row_offsets[expected_dimension] != matrix.values_len) {
        return false;
    }
    for (std::uint64_t row = 0; row < expected_dimension; ++row) {
        if (matrix.row_offsets[row] > matrix.row_offsets[row + 1u]) {
            return false;
        }
    }
    for (std::uint64_t entry = 0; entry < matrix.values_len; ++entry) {
        if (matrix.column_indices[entry] >= expected_dimension ||
            !std::isfinite(matrix.values[entry])) {
            return false;
        }
    }
    return true;
}

bool validate_classes(
    const std::uint32_t *classes,
    std::uint64_t node_count,
    std::uint64_t class_count,
    bool allow_inactive,
    const char *name,
    std::string &error)
{
    if (classes == nullptr || class_count == 0 || class_count > node_count) {
        error = std::string(name) + " equivalence classes are missing";
        return false;
    }
    std::vector<bool> seen(static_cast<std::size_t>(class_count), false);
    for (std::uint64_t node = 0; node < node_count; ++node) {
        const std::uint32_t value = classes[node];
        if (value == kInactiveMagneticClass && allow_inactive) {
            continue;
        }
        if (value >= class_count) {
            error = std::string(name) + " equivalence class index is out of range";
            return false;
        }
        seen[static_cast<std::size_t>(value)] = true;
    }
    if (std::find(seen.begin(), seen.end(), false) != seen.end()) {
        error = std::string(name) + " equivalence classes are not complete";
        return false;
    }
    return true;
}

double node_ms(
    const PoissonAirboxSharedDomainAssemblyRequest &request,
    std::uint64_t node) noexcept
{
    return request.saturation_magnetization_a_per_m != nullptr
        ? request.saturation_magnetization_a_per_m[node]
        : request.uniform_saturation_magnetization_a_per_m;
}

double node_alpha(
    const PoissonAirboxSharedDomainAssemblyRequest &request,
    std::uint64_t node) noexcept
{
    return request.alpha_per_node != nullptr
        ? request.alpha_per_node[node]
        : request.uniform_alpha;
}

bool validate_materials(
    const PoissonAirboxSharedDomainAssemblyRequest &request,
    std::uint64_t node_count,
    std::string &error)
{
    if (request.saturation_magnetization_a_per_m != nullptr &&
        request.saturation_magnetization_count != node_count) {
        error = "shared-domain saturation magnetization count does not match the scalar mesh";
        return false;
    }
    if (request.saturation_magnetization_a_per_m == nullptr &&
        !finite_positive(request.uniform_saturation_magnetization_a_per_m)) {
        error = "shared-domain saturation magnetization must be finite and positive";
        return false;
    }
    for (std::uint64_t node = 0; node < node_count; ++node) {
        if (!finite_positive(node_ms(request, node))) {
            error = "shared-domain saturation magnetization contains a non-positive value";
            return false;
        }
    }
    if (request.dg0_ms_per_element_a_per_m != nullptr) {
        if (request.dg0_element_count != request.magnetic_element_count) {
            error = "shared-domain DG0 Ms element count does not match mesh element count";
            return false;
        }
        for (std::uint64_t elem = 0u; elem < request.dg0_element_count; ++elem) {
            const double val = request.dg0_ms_per_element_a_per_m[elem];
            if (!std::isfinite(val) || val < 0.0 ||
                (request.magnetic_element_mask != nullptr &&
                 request.magnetic_element_mask[elem] != 0u &&
                 !(val > 0.0))) {
                error = "shared-domain DG0 Ms field contains invalid or non-positive active element";
                return false;
            }
        }
    }
    return true;
}

bool validate_gilbert_damping(
    const PoissonAirboxSharedDomainAssemblyRequest &request,
    std::uint64_t node_count,
    std::string &error)
{
    if (request.alpha_per_node == nullptr && request.alpha_per_node_count != 0u) {
        error = "shared-domain Gilbert alpha count is nonzero without nodal values";
        return false;
    }
    if (request.alpha_per_node != nullptr &&
        request.alpha_per_node_count != node_count) {
        error = "shared-domain Gilbert alpha count does not match the scalar mesh";
        return false;
    }
    if (!std::isfinite(request.uniform_alpha) || request.uniform_alpha < 0.0) {
        error = "shared-domain uniform Gilbert alpha must be finite and non-negative";
        return false;
    }
    for (std::uint64_t node = 0u; node < node_count; ++node) {
        const double alpha = node_alpha(request, node);
        if (!std::isfinite(alpha) || alpha < 0.0) {
            error = "shared-domain nodal Gilbert alpha must be finite and non-negative";
            return false;
        }
    }
    return true;
}

void add_mfem_matrix(
    const mfem::SparseMatrix &matrix,
    const std::uint32_t *row_classes,
    std::uint64_t row_class_count,
    const std::uint32_t *column_classes,
    std::uint64_t column_class_count,
    std::uint32_t row_stride,
    std::uint32_t column_stride,
    SparseAccumulator &out)
{
    mfem::Array<int> columns;
    mfem::Vector values;
    for (int row = 0; row < matrix.Height(); ++row) {
        const std::uint64_t row_node = static_cast<std::uint64_t>(row) / row_stride;
        const std::uint32_t row_component = static_cast<std::uint32_t>(row) % row_stride;
        const std::uint32_t reduced_row_node = row_classes[row_node];
        if (reduced_row_node == kInactiveMagneticClass) {
            continue;
        }
        matrix.GetRow(row, columns, values);
        for (int entry = 0; entry < columns.Size(); ++entry) {
            const std::uint64_t column = static_cast<std::uint64_t>(columns[entry]);
            const std::uint64_t column_node = column / column_stride;
            const std::uint32_t column_component =
                static_cast<std::uint32_t>(column % column_stride);
            const std::uint32_t reduced_column_node = column_classes[column_node];
            if (reduced_column_node == kInactiveMagneticClass) {
                continue;
            }
            const std::uint64_t reduced_row =
                static_cast<std::uint64_t>(reduced_row_node) * row_stride + row_component;
            const std::uint64_t reduced_column =
                static_cast<std::uint64_t>(reduced_column_node) * column_stride + column_component;
            out.add(reduced_row, reduced_column, values[entry]);
        }
    }
}

void add_csr_matrix(
    const CsrMatrixView &matrix,
    const std::uint32_t *row_classes,
    const std::uint32_t *column_classes,
    std::uint32_t row_stride,
    std::uint32_t column_stride,
    SparseAccumulator &out)
{
    for (std::uint64_t row = 0; row < matrix.row_count; ++row) {
        const std::uint64_t row_node = row / row_stride;
        const std::uint32_t row_component = static_cast<std::uint32_t>(row % row_stride);
        const std::uint32_t reduced_row_node = row_classes[row_node];
        if (reduced_row_node == kInactiveMagneticClass) {
            continue;
        }
        for (std::uint32_t entry = matrix.row_offsets[row];
             entry < matrix.row_offsets[row + 1u];
             ++entry) {
            const std::uint64_t column = matrix.column_indices[entry];
            const std::uint64_t column_node = column / column_stride;
            const std::uint32_t column_component =
                static_cast<std::uint32_t>(column % column_stride);
            const std::uint32_t reduced_column_node = column_classes[column_node];
            if (reduced_column_node == kInactiveMagneticClass) {
                continue;
            }
            out.add(
                static_cast<std::uint64_t>(reduced_row_node) * row_stride + row_component,
                static_cast<std::uint64_t>(reduced_column_node) * column_stride + column_component,
                matrix.values[entry]);
        }
    }
}

void add_csr_rectangular(
    const SparseAccumulator &source,
    const std::uint32_t *row_classes,
    const std::uint32_t *column_classes,
    std::uint32_t row_stride,
    std::uint32_t column_stride,
    SparseAccumulator &out)
{
    for (std::uint64_t row = 0; row < source.row_count; ++row) {
        const std::uint64_t row_node = row / row_stride;
        const std::uint32_t row_component = static_cast<std::uint32_t>(row % row_stride);
        const std::uint32_t reduced_row_node = row_classes[row_node];
        if (reduced_row_node == kInactiveMagneticClass) {
            continue;
        }
        for (const auto &[column_u32, value] : source.rows[static_cast<std::size_t>(row)]) {
            const std::uint64_t column = column_u32;
            const std::uint64_t column_node = column / column_stride;
            const std::uint32_t column_component =
                static_cast<std::uint32_t>(column % column_stride);
            const std::uint32_t reduced_column_node = column_classes[column_node];
            if (reduced_column_node == kInactiveMagneticClass) {
                continue;
            }
            out.add(
                static_cast<std::uint64_t>(reduced_row_node) * row_stride + row_component,
                static_cast<std::uint64_t>(reduced_column_node) * column_stride + column_component,
                value);
        }
    }
}

void eliminate_rows_and_columns(
    PoissonAirboxSharedDomainCsrMatrix &matrix,
    const std::set<std::uint32_t> &rows_to_eliminate,
    const std::set<std::uint32_t> &columns_to_eliminate)
{
    std::vector<std::uint32_t> row_offsets;
    std::vector<std::uint32_t> column_indices;
    std::vector<double> values;
    row_offsets.reserve(matrix.row_offsets.size());
    row_offsets.push_back(0u);
    for (std::uint64_t row = 0; row < matrix.row_count; ++row) {
        if (rows_to_eliminate.find(static_cast<std::uint32_t>(row)) ==
            rows_to_eliminate.end()) {
            const std::uint32_t begin = matrix.row_offsets[static_cast<std::size_t>(row)];
            const std::uint32_t end = matrix.row_offsets[static_cast<std::size_t>(row + 1u)];
            for (std::uint32_t entry = begin; entry < end; ++entry) {
                if (columns_to_eliminate.find(matrix.column_indices[entry]) !=
                    columns_to_eliminate.end()) {
                    continue;
                }
                column_indices.push_back(matrix.column_indices[entry]);
                values.push_back(matrix.values[entry]);
            }
        }
        if (values.size() > std::numeric_limits<std::uint32_t>::max()) {
            throw std::overflow_error("shared-domain constrained CSR nnz exceeds uint32 range");
        }
        row_offsets.push_back(static_cast<std::uint32_t>(values.size()));
    }
    matrix.row_offsets = std::move(row_offsets);
    matrix.column_indices = std::move(column_indices);
    matrix.values = std::move(values);
}

void add_digest_matrix(
    CanonicalDigestBuilder &digest,
    const char *name,
    const PoissonAirboxSharedDomainCsrMatrix &matrix)
{
    digest.add_u64(std::string(name) + ".rows", matrix.row_count);
    digest.add_u64(std::string(name) + ".columns", matrix.column_count);
    for (std::size_t index = 0; index < matrix.values.size(); ++index) {
        digest.add_u64(
            std::string(name) + ".column[" + std::to_string(index) + "]",
            matrix.column_indices[index]);
        digest.add_double(
            std::string(name) + ".value[" + std::to_string(index) + "]",
            matrix.values[index]);
    }
}

template <typename T>
bool copy_payload_span(
    const T *source,
    std::uint64_t count,
    std::vector<T> &destination,
    std::string &error,
    const char *name)
{
    if (count > 0u && source == nullptr) {
        error = std::string("shared-domain payload ") + name + " is null";
        return false;
    }
    if (count > static_cast<std::uint64_t>(std::numeric_limits<std::size_t>::max())) {
        error = std::string("shared-domain payload ") + name + " exceeds host size_t";
        return false;
    }
    if (count == 0u) {
        destination.clear();
        return true;
    }
    destination.assign(source, source + static_cast<std::size_t>(count));
    return true;
}

struct OwnedNativeV6View {
    std::vector<std::uint32_t> region_ids{};
    std::vector<std::uint32_t> boundary_axis_masks{};
    std::vector<MeshSymmetryCertificateRegionRole> region_roles{};
    std::vector<MeshSymmetryCertificateV6Relation> generator_relations{};
    std::vector<MeshSymmetryCertificateV6Relation> closure_relations{};
    std::vector<std::uint64_t> expected_class_ids{};
    std::vector<std::string> expected_class_digest_strings{};
    std::vector<MeshSymmetryCertificateV6ClassDigest> expected_class_digests{};
    MeshSymmetryCertificateV6View view{};
};

bool copy_native_v6_view(
    const FullmagFemModalCertificateV6View &source,
    const char *schema_version,
    OwnedNativeV6View &owned,
    std::string &error)
{
    constexpr std::uint64_t kMaximumViewEntries = 64ull * 1024ull * 1024ull;
    const auto valid_count = [&](std::uint64_t count, const void *pointer) {
        return count <= kMaximumViewEntries && (count == 0u || pointer != nullptr);
    };
    if (source.node_count == 0u || source.node_count > kMaximumViewEntries ||
        source.region_ids == nullptr || source.boundary_axis_masks == nullptr ||
        !valid_count(source.region_role_count, source.region_roles) ||
        !valid_count(source.generator_relation_count, source.generator_relations) ||
        !valid_count(source.closure_relation_count, source.closure_relations) ||
        !valid_count(source.expected_class_id_count, source.expected_class_ids) ||
        !valid_count(source.expected_class_digest_count, source.expected_class_digests)) {
        error = "periodic_mesh_certificate_v6_c_abi_view_missing";
        return false;
    }
    owned.region_ids.assign(source.region_ids,
                            source.region_ids + static_cast<std::ptrdiff_t>(source.node_count));
    owned.boundary_axis_masks.assign(
        source.boundary_axis_masks,
        source.boundary_axis_masks + static_cast<std::ptrdiff_t>(source.node_count));
    owned.region_roles.reserve(static_cast<std::size_t>(source.region_role_count));
    for (std::uint64_t index = 0u; index < source.region_role_count; ++index) {
        owned.region_roles.push_back({
            source.region_roles[index].region_id,
            static_cast<MeshSymmetryCertificatePartRole>(source.region_roles[index].part_role)});
    }
    owned.generator_relations.reserve(static_cast<std::size_t>(source.generator_relation_count));
    for (std::uint64_t index = 0u; index < source.generator_relation_count; ++index) {
        const auto &relation = source.generator_relations[index];
        owned.generator_relations.push_back({
            relation.source_node,
            relation.destination_node,
            relation.axis_mask,
            static_cast<MeshSymmetryCertificateRelationKind>(relation.kind)});
    }
    owned.closure_relations.reserve(static_cast<std::size_t>(source.closure_relation_count));
    for (std::uint64_t index = 0u; index < source.closure_relation_count; ++index) {
        const auto &relation = source.closure_relations[index];
        owned.closure_relations.push_back({
            relation.source_node,
            relation.destination_node,
            relation.axis_mask,
            static_cast<MeshSymmetryCertificateRelationKind>(relation.kind)});
    }
    if (source.expected_class_id_count > 0u) {
        owned.expected_class_ids.assign(
            source.expected_class_ids,
            source.expected_class_ids +
                static_cast<std::ptrdiff_t>(source.expected_class_id_count));
    }
    owned.expected_class_digest_strings.reserve(
        static_cast<std::size_t>(source.expected_class_digest_count));
    for (std::uint64_t index = 0u; index < source.expected_class_digest_count; ++index) {
        if (source.expected_class_digests[index].sha256 == nullptr) {
            error = "periodic_mesh_certificate_v6_c_abi_class_digest_missing";
            return false;
        }
        owned.expected_class_digest_strings.emplace_back(source.expected_class_digests[index].sha256);
    }
    owned.expected_class_digests.reserve(owned.expected_class_digest_strings.size());
    for (std::size_t index = 0u; index < owned.expected_class_digest_strings.size(); ++index) {
        owned.expected_class_digests.push_back({
            source.expected_class_digests[index].canonical_class_id,
            source.expected_class_digests[index].member_count,
            owned.expected_class_digest_strings[index].c_str()});
    }
    owned.view.schema_version = schema_version;
    owned.view.view_kind = static_cast<MeshSymmetryCertificateV6ViewKind>(source.view_kind);
    owned.view.part_role = static_cast<MeshSymmetryCertificatePartRole>(source.part_role);
    owned.view.part_identity = source.part_identity;
    owned.view.topology_fingerprint = source.topology_fingerprint;
    owned.view.node_count = source.node_count;
    owned.view.region_ids = owned.region_ids.data();
    owned.view.boundary_axis_masks = owned.boundary_axis_masks.data();
    owned.view.region_roles = owned.region_roles.data();
    owned.view.region_role_count = owned.region_roles.size();
    owned.view.generator_relations = owned.generator_relations.data();
    owned.view.generator_relation_count = owned.generator_relations.size();
    owned.view.closure_relations = owned.closure_relations.data();
    owned.view.closure_relation_count = owned.closure_relations.size();
    owned.view.require_complete_closure = source.require_complete_closure != 0u;
    owned.view.expected_class_ids = owned.expected_class_ids.data();
    owned.view.expected_class_id_count = owned.expected_class_ids.size();
    owned.view.expected_class_digests = owned.expected_class_digests.data();
    owned.view.expected_class_digest_count = owned.expected_class_digests.size();
    return true;
}

bool valid_sha256_binding_digest(const char *value) noexcept
{
    if (value == nullptr || std::strlen(value) != 71u ||
        std::strncmp(value, "sha256:", 7u) != 0) {
        return false;
    }
    for (std::size_t index = 7u; index < 71u; ++index) {
        if (!std::isxdigit(static_cast<unsigned char>(value[index]))) {
            return false;
        }
    }
    return true;
}

bool validate_marker_certificate_binding(
    const FullmagFemModalSharedDomainPayload &payload,
    const OwnedNativeV6View &magnetic_view,
    const OwnedNativeV6View &scalar_view,
    std::uint64_t node_count,
    std::uint64_t &out_magnetic_node_count,
    std::string &error)
{
    out_magnetic_node_count = 0u;
    if (payload.mesh == nullptr || payload.mesh->cell_types == nullptr ||
        payload.mesh->cell_markers == nullptr ||
        payload.mesh->cell_markers_len != payload.mesh->cell_types_len ||
        payload.mesh->cell_types_len == 0u ||
        payload.mesh->cell_offsets == nullptr ||
        payload.mesh->cell_offsets_len != payload.mesh->cell_types_len + 1u ||
        payload.mesh->cell_nodes == nullptr ||
        payload.mesh->cell_offsets[0] != 0u ||
        payload.mesh->cell_offsets[payload.mesh->cell_types_len] != payload.mesh->cell_nodes_len) {
        error = "shared-domain payload has no authoritative magnetic/airbox cell marker map";
        return false;
    }
    std::vector<std::uint8_t> magnetic_node_mask(static_cast<std::size_t>(node_count), 0u);
    bool has_magnetic = false;
    bool has_airbox = false;
    for (std::uint64_t element = 0u; element < payload.mesh->cell_types_len; ++element) {
        const std::uint32_t marker = payload.mesh->cell_markers[element];
        if (marker > 1u) {
            error = "shared-domain payload uses an unknown magnetic/airbox cell marker";
            return false;
        }
        has_magnetic = has_magnetic || marker == 1u;
        has_airbox = has_airbox || marker == 0u;
        const std::uint32_t begin = payload.mesh->cell_offsets[element];
        const std::uint32_t end = payload.mesh->cell_offsets[element + 1u];
        if (begin > end || end > payload.mesh->cell_nodes_len) {
            error = "shared-domain payload has invalid cell marker topology";
            return false;
        }
        if (marker == 1u) {
            for (std::uint32_t cursor = begin; cursor < end; ++cursor) {
                const std::uint32_t node = payload.mesh->cell_nodes[cursor];
                if (node >= node_count) {
                    error = "shared-domain payload has an out-of-range magnetic cell node";
                    return false;
                }
                magnetic_node_mask[node] = 1u;
            }
        }
    }
    if (!has_magnetic || !has_airbox) {
        error = "shared-domain payload requires both magnetic and airbox cell regions";
        return false;
    }
    const std::uint64_t magnetic_node_count = static_cast<std::uint64_t>(std::count(
        magnetic_node_mask.begin(), magnetic_node_mask.end(), static_cast<std::uint8_t>(1u)));
    /* The v6 C handoff has no separate node-index map.  The only safe
       interpretation is the canonical compact ordering: magnetic nodes are
       the leading node range and scalar nodes cover the full mesh. */
    if (magnetic_view.view.node_count != magnetic_node_count ||
        scalar_view.view.node_count != node_count) {
        error = "shared-domain certificate view cardinalities do not match the marker map";
        return false;
    }
    for (std::uint64_t node = 0u; node < node_count; ++node) {
        const bool expected_magnetic = node < magnetic_node_count;
        if ((magnetic_node_mask[static_cast<std::size_t>(node)] != 0u) != expected_magnetic) {
            error = "shared-domain certificate magnetic node ordering is not bound to the marker map";
            return false;
        }
    }
    std::set<std::uint32_t> magnetic_regions;
    for (std::uint64_t index = 0u; index < magnetic_view.view.region_role_count; ++index) {
        if (magnetic_view.view.region_roles[index].part_role !=
            MeshSymmetryCertificatePartRole::magnetic) {
            error = "shared-domain magnetic certificate region role is invalid";
            return false;
        }
        magnetic_regions.insert(magnetic_view.view.region_roles[index].region_id);
    }
    std::set<std::uint32_t> scalar_regions;
    for (std::uint64_t index = 0u; index < scalar_view.view.region_role_count; ++index) {
        if (scalar_view.view.region_roles[index].part_role !=
            MeshSymmetryCertificatePartRole::scalar_airbox) {
            error = "shared-domain scalar certificate region role is invalid";
            return false;
        }
        scalar_regions.insert(scalar_view.view.region_roles[index].region_id);
    }
    for (std::uint64_t node = 0u; node < magnetic_node_count; ++node) {
        if (magnetic_regions.find(magnetic_view.view.region_ids[node]) == magnetic_regions.end()) {
            error = "shared-domain magnetic marker map is not bound to certificate regions";
            return false;
        }
    }
    for (std::uint64_t node = 0u; node < node_count; ++node) {
        if (scalar_regions.find(scalar_view.view.region_ids[node]) == scalar_regions.end()) {
            error = "shared-domain scalar marker map is not bound to certificate regions";
            return false;
        }
    }
    if (magnetic_view.view.part_identity == nullptr ||
        std::strncmp(magnetic_view.view.part_identity, "magnetic:", 9u) != 0 ||
        scalar_view.view.part_identity == nullptr ||
        std::strncmp(scalar_view.view.part_identity, "airbox:", 7u) != 0) {
        error = "shared-domain certificate part identities do not bind magnetic and airbox regions";
        return false;
    }
    out_magnetic_node_count = magnetic_node_count;
    return true;
}

bool validate_canonical_reduction_map(
    const std::vector<std::uint64_t> &canonical_class_ids,
    const std::uint32_t *reduced_node,
    std::uint64_t reduced_class_count,
    std::uint64_t global_node_count,
    bool magnetic_prefix,
    const char *name,
    std::string &error)
{
    if (reduced_node == nullptr || canonical_class_ids.empty() ||
        canonical_class_ids.size() > global_node_count) {
        error = std::string(name) + "_reduced_node_missing";
        return false;
    }
    std::set<std::uint64_t> ordered_class_ids(
        canonical_class_ids.begin(), canonical_class_ids.end());
    if (ordered_class_ids.size() != reduced_class_count) {
        error = std::string(name) + "_reduced_node_class_count_mismatch";
        return false;
    }
    std::map<std::uint64_t, std::uint32_t> canonical_to_reduced;
    std::uint32_t reduced_index = 0u;
    for (const std::uint64_t canonical_id : ordered_class_ids) {
        canonical_to_reduced.emplace(canonical_id, reduced_index++);
    }
    for (std::size_t node = 0u; node < canonical_class_ids.size(); ++node) {
        const auto expected = canonical_to_reduced.find(canonical_class_ids[node]);
        if (expected == canonical_to_reduced.end() || reduced_node[node] != expected->second) {
            error = std::string(name) + "_reduced_node_not_canonical";
            return false;
        }
    }
    if (!magnetic_prefix && canonical_class_ids.size() != global_node_count) {
        error = "scalar_reduced_node_not_canonical";
        return false;
    }
    if (magnetic_prefix) {
        for (std::uint64_t node = canonical_class_ids.size(); node < global_node_count; ++node) {
            if (reduced_node[node] != kInactiveMagneticClass) {
                error = "magnetic_reduced_node_not_canonical";
                return false;
            }
        }
    }
    return true;
}

// Note 0830, eq-k0-consistent-static-demag: static P1 demag of m0 realized with
// the same scalar space, scalar classes and outer boundary as the dynamic
// shared-domain block, recovered by magnetic-only lumped projection.
bool recompute_shared_domain_static_demag_p1(
    mfem::FiniteElementSpace &scalar_space,
    const std::vector<std::uint8_t> &magnetic_element_mask,
    const double *m0_xyz,
    const std::vector<double> &saturation_magnetization,
    double uniform_saturation_magnetization,
    const std::uint32_t *scalar_reduced_node,
    std::uint64_t scalar_reduced_node_count,
    PoissonAirboxBoundaryKind boundary_kind,
    double robin_beta,
    mfem::Array<int> &boundary_marker,
    std::vector<double> &h_demag_xyz,
    std::string &error,
    const double *dg0_ms_per_element = nullptr,
    std::uint64_t dg0_ms_element_count = 0u)
{
    mfem::Mesh *mesh = scalar_space.GetMesh();
    const int node_count = scalar_space.GetVSize();
    if (mesh == nullptr || m0_xyz == nullptr || scalar_reduced_node == nullptr ||
        scalar_reduced_node_count == 0u ||
        scalar_reduced_node_count > static_cast<std::uint64_t>(node_count) ||
        magnetic_element_mask.size() != static_cast<std::size_t>(mesh->GetNE()) ||
        (!saturation_magnetization.empty() &&
         saturation_magnetization.size() != static_cast<std::size_t>(node_count)) ||
        (dg0_ms_per_element != nullptr &&
         dg0_ms_element_count != static_cast<std::uint64_t>(mesh->GetNE()))) {
        error = "consistent static demag requires one mesh, m0 and scalar classes";
        return false;
    }
    const int reduced_count = static_cast<int>(scalar_reduced_node_count);
    const auto node_of = [](int dof) { return dof >= 0 ? dof : -1 - dof; };
    const auto ms_at = [&](int node) {
        return saturation_magnetization.empty()
            ? uniform_saturation_magnetization
            : saturation_magnetization[static_cast<std::size_t>(node)];
    };

    mfem::BilinearForm form(&scalar_space);
    form.AddDomainIntegrator(new mfem::DiffusionIntegrator());
    std::unique_ptr<mfem::ConstantCoefficient> robin_coefficient;
    if (boundary_kind == PoissonAirboxBoundaryKind::robin) {
        if (boundary_marker.Size() == 0 || !finite_positive(robin_beta)) {
            error = "consistent static demag Robin boundary is incomplete";
            return false;
        }
        robin_coefficient = std::make_unique<mfem::ConstantCoefficient>(robin_beta);
        form.AddBoundaryIntegrator(
            new mfem::BoundaryMassIntegrator(*robin_coefficient), boundary_marker);
    }
    form.Assemble();
    form.Finalize();
    const mfem::SparseMatrix &p_full = form.SpMat();
    mfem::SparseMatrix p_reduced(reduced_count, reduced_count);
    {
        const int *row_offsets = p_full.HostReadI();
        const int *columns = p_full.HostReadJ();
        const double *values = p_full.HostReadData();
        for (int row = 0; row < p_full.Height(); ++row) {
            const int reduced_row = static_cast<int>(scalar_reduced_node[row]);
            for (int cursor = row_offsets[row]; cursor < row_offsets[row + 1]; ++cursor) {
                p_reduced.Add(
                    reduced_row,
                    static_cast<int>(scalar_reduced_node[columns[cursor]]),
                    values[cursor]);
            }
        }
    }
    p_reduced.Finalize();

    mfem::Vector rhs(reduced_count);
    double *rhs_host = rhs.HostWrite();
    std::fill_n(rhs_host, reduced_count, 0.0);
    mfem::Array<int> dofs;
    mfem::Vector shape;
    mfem::DenseMatrix dshape;
    for (int element = 0; element < mesh->GetNE(); ++element) {
        if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
            continue;
        }
        const double elem_dg0_ms = dg0_ms_per_element != nullptr
            ? dg0_ms_per_element[static_cast<std::size_t>(element)]
            : 0.0;
        if (dg0_ms_per_element != nullptr && !finite_positive(elem_dg0_ms)) {
            error = "consistent static demag DG0 Ms must be positive on magnetic elements";
            return false;
        }
        scalar_space.GetElementDofs(element, dofs);
        const mfem::FiniteElement *finite_element = scalar_space.GetFE(element);
        mfem::ElementTransformation *transformation = mesh->GetElementTransformation(element);
        const mfem::IntegrationRule &rule = frequency_domain_p1_quadrature(*finite_element);
        shape.SetSize(dofs.Size());
        dshape.SetSize(dofs.Size(), 3);
        for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
            const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
            transformation->SetIntPoint(&point);
            finite_element->CalcShape(point, shape);
            finite_element->CalcPhysDShape(*transformation, dshape);
            const double weight = transformation->Weight() * point.weight;
            double ms_q = elem_dg0_ms;
            if (dg0_ms_per_element == nullptr) {
                ms_q = 0.0;
                for (int local = 0; local < dofs.Size(); ++local) {
                    ms_q += shape[local] * ms_at(node_of(dofs[local]));
                }
            }
            double magnetization[3] = {0.0, 0.0, 0.0};
            for (int local = 0; local < dofs.Size(); ++local) {
                const int node = node_of(dofs[local]);
                for (int axis = 0; axis < 3; ++axis) {
                    magnetization[axis] +=
                        shape[local] * ms_q * m0_xyz[3 * static_cast<std::size_t>(node) + axis];
                }
            }
            for (int local = 0; local < dofs.Size(); ++local) {
                const int node = node_of(dofs[local]);
                rhs_host[static_cast<int>(scalar_reduced_node[node])] += weight *
                    (magnetization[0] * dshape(local, 0) +
                     magnetization[1] * dshape(local, 1) +
                     magnetization[2] * dshape(local, 2));
            }
        }
    }

    if (boundary_kind == PoissonAirboxBoundaryKind::dirichlet) {
        mfem::Array<int> essential;
        scalar_space.GetEssentialTrueDofs(boundary_marker, essential);
        std::set<int> reduced_essential;
        for (int index = 0; index < essential.Size(); ++index) {
            reduced_essential.insert(
                static_cast<int>(scalar_reduced_node[essential[index]]));
        }
        for (const int reduced : reduced_essential) {
            p_reduced.EliminateRowCol(reduced);
            rhs_host[reduced] = 0.0;
        }
    } else if (boundary_kind == PoissonAirboxBoundaryKind::pure_neumann) {
        // The constant kernel of P is orthogonal to a consistent charge source;
        // remove the roundoff mean so CG stays in the range of P.
        rhs -= rhs.Sum() / static_cast<double>(reduced_count);
    }

    mfem::Vector potential(reduced_count);
    potential = 0.0;
    mfem::GSSmoother preconditioner(p_reduced);
    mfem::CGSolver solver;
    solver.SetOperator(p_reduced);
    solver.SetPreconditioner(preconditioner);
    solver.SetRelTol(1.0e-12);
    solver.SetAbsTol(0.0);
    solver.SetMaxIter(50000);
    solver.SetPrintLevel(0);
    solver.Mult(rhs, potential);
    if (!solver.GetConverged() && rhs.Norml2() > 0.0) {
        error = "consistent static demag P1 solve did not converge";
        return false;
    }

    // CG can leave the current potential on the device even though this
    // magnetic projection is assembled on the host.
    const double *potential_host = potential.HostRead();
    std::vector<double> field_accumulator(3u * static_cast<std::size_t>(node_count), 0.0);
    std::vector<double> mass_accumulator(static_cast<std::size_t>(node_count), 0.0);
    for (int element = 0; element < mesh->GetNE(); ++element) {
        if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
            continue;
        }
        const double elem_dg0_ms = dg0_ms_per_element != nullptr
            ? dg0_ms_per_element[static_cast<std::size_t>(element)]
            : 0.0;
        scalar_space.GetElementDofs(element, dofs);
        const mfem::FiniteElement *finite_element = scalar_space.GetFE(element);
        mfem::ElementTransformation *transformation = mesh->GetElementTransformation(element);
        const mfem::IntegrationRule &rule = frequency_domain_p1_quadrature(*finite_element);
        shape.SetSize(dofs.Size());
        dshape.SetSize(dofs.Size(), 3);
        for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
            const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
            transformation->SetIntPoint(&point);
            finite_element->CalcShape(point, shape);
            finite_element->CalcPhysDShape(*transformation, dshape);
            const double weight = transformation->Weight() * point.weight;
            double gradient[3] = {0.0, 0.0, 0.0};
            for (int local = 0; local < dofs.Size(); ++local) {
                const double value =
                    potential_host[scalar_reduced_node[node_of(dofs[local])]];
                for (int axis = 0; axis < 3; ++axis) {
                    gradient[axis] += value * dshape(local, axis);
                }
            }
            for (int local = 0; local < dofs.Size(); ++local) {
                const int node_idx = node_of(dofs[local]);
                const std::size_t node = static_cast<std::size_t>(node_idx);
                const double ms_w = dg0_ms_per_element != nullptr ? elem_dg0_ms : ms_at(node_idx);
                for (int axis = 0; axis < 3; ++axis) {
                    field_accumulator[3u * node + static_cast<std::size_t>(axis)] -=
                        ms_w * shape[local] * gradient[axis] * weight;
                }
                mass_accumulator[node] += ms_w * shape[local] * weight;
            }
        }
    }
    h_demag_xyz.assign(3u * static_cast<std::size_t>(node_count), 0.0);
    for (std::size_t node = 0; node < mass_accumulator.size(); ++node) {
        if (!(mass_accumulator[node] > 0.0)) {
            continue;
        }
        for (std::size_t axis = 0; axis < 3u; ++axis) {
            h_demag_xyz[3u * node + axis] =
                field_accumulator[3u * node + axis] / mass_accumulator[node];
            if (!std::isfinite(h_demag_xyz[3u * node + axis])) {
                error = "consistent static demag P1 field is non-finite";
                return false;
            }
        }
    }
    return true;
}

} // namespace

bool import_modal_shared_domain_mesh(
    const fullmag_fem_mesh_desc &mesh,
    fullmag::fem::FemMeshRuntimeState &out_mesh,
    std::string &error)
{
    fullmag::fem::Context context;
    if (!fullmag::fem::initialize_mesh_plan_fields(context, mesh, error)) {
        return false;
    }
    out_mesh = std::move(context.mesh);
    return true;
}

FrequencyDomainStatus compute_modal_shared_domain_map_binding_digest(
    const FullmagFemModalSharedDomainPayload &payload,
    const MeshSymmetryCertificateV6Binding &accepted_v6_binding,
    std::uint64_t magnetic_node_count,
    std::string &out_digest,
    char error_message[256]) noexcept
{
    out_digest.clear();
    copy_error(error_message, "");
    try {
        if (!accepted_v6_binding.accepted || payload.mesh == nullptr ||
            payload.mesh->nodes_xyz == nullptr || payload.mesh->nodes_xyz_len == 0u ||
            payload.mesh->nodes_xyz_len % 3u != 0u ||
            payload.mesh->cell_markers == nullptr ||
            payload.mesh->cell_markers_len != payload.mesh->cell_types_len ||
            payload.mesh->cell_offsets == nullptr ||
            payload.mesh->cell_offsets_len != payload.mesh->cell_types_len + 1u ||
            payload.mesh->cell_nodes == nullptr ||
            payload.mesh->cell_offsets[0] != 0u ||
            payload.mesh->cell_offsets[payload.mesh->cell_types_len] !=
                payload.mesh->cell_nodes_len ||
            payload.mesh_generation_identity == nullptr ||
            payload.magnetic_part_identity == nullptr ||
            payload.airbox_part_identity == nullptr ||
            payload.certificate_binding_reason == nullptr ||
            payload.scalar_reduced_node == nullptr ||
            payload.magnetic_reduced_node == nullptr) {
            copy_error(error_message, "shared_domain_map_binding_inputs_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        const std::uint64_t node_count = payload.mesh->nodes_xyz_len / 3u;
        if (magnetic_node_count == 0u || magnetic_node_count > node_count ||
            accepted_v6_binding.magnetic_canonical_class_ids.size() != magnetic_node_count ||
            accepted_v6_binding.scalar_canonical_class_ids.size() != node_count) {
            copy_error(error_message, "shared_domain_map_binding_node_order_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        std::vector<std::uint8_t> magnetic_node_mask(
            static_cast<std::size_t>(node_count), 0u);
        for (std::uint64_t element = 0u; element < payload.mesh->cell_types_len; ++element) {
            const std::uint32_t begin = payload.mesh->cell_offsets[element];
            const std::uint32_t end = payload.mesh->cell_offsets[element + 1u];
            if (begin > end || end > payload.mesh->cell_nodes_len) {
                copy_error(error_message, "shared_domain_map_binding_marker_topology_invalid");
                return FrequencyDomainStatus::validation_error;
            }
            if (payload.mesh->cell_markers[element] != 1u) {
                continue;
            }
            for (std::uint32_t cursor = begin; cursor < end; ++cursor) {
                const std::uint32_t node = payload.mesh->cell_nodes[cursor];
                if (node >= node_count) {
                    copy_error(error_message, "shared_domain_map_binding_marker_topology_invalid");
                    return FrequencyDomainStatus::validation_error;
                }
                magnetic_node_mask[node] = 1u;
            }
        }
        for (std::uint64_t node = 0u; node < node_count; ++node) {
            const bool expected_magnetic = node < magnetic_node_count;
            if ((magnetic_node_mask[static_cast<std::size_t>(node)] != 0u) !=
                expected_magnetic) {
                copy_error(error_message, "shared_domain_map_binding_node_order_invalid");
                return FrequencyDomainStatus::validation_error;
            }
        }
        CanonicalDigestBuilder digest("shared_domain_map_binding.v1");
        digest.add_string("mesh_generation_identity", payload.mesh_generation_identity);
        digest.add_string(
            "node_order_contract",
            "scalar_global_nodes_authoritative;magnetic_compact_exact_prefix");
        digest.add_u64("scalar_global_node_count", node_count);
        digest.add_u64("magnetic_compact_node_count", magnetic_node_count);
        for (std::uint64_t node = 0u; node < node_count; ++node) {
            digest.add_u64(
                "global_node_magnetic_marker[" + std::to_string(node) + "]",
                magnetic_node_mask[static_cast<std::size_t>(node)]);
        }
        for (std::uint64_t compact_node = 0u;
             compact_node < magnetic_node_count;
             ++compact_node) {
            digest.add_u64(
                "magnetic_compact_source_global_node[" +
                    std::to_string(compact_node) + "]",
                compact_node);
        }
        digest.add_string("magnetic_part_identity", payload.magnetic_part_identity);
        digest.add_string("airbox_part_identity", payload.airbox_part_identity);
        digest.add_u64("certificate_binding_status", payload.certificate_binding_status);
        digest.add_string("certificate_binding_reason", payload.certificate_binding_reason);
        digest.add_string(
            "v6_canonical_preimage_sha256",
            accepted_v6_binding.canonical_preimage_sha256);
        digest.add_string(
            "v6_magnetic_class_digest_sha256",
            accepted_v6_binding.magnetic_class_digest_sha256);
        digest.add_string(
            "v6_scalar_class_digest_sha256",
            accepted_v6_binding.scalar_class_digest_sha256);
        digest.add_u64("cell_marker_count", payload.mesh->cell_markers_len);
        for (std::uint64_t index = 0u; index < payload.mesh->cell_markers_len; ++index) {
            digest.add_u64(
                "cell_marker[" + std::to_string(index) + "]",
                payload.mesh->cell_markers[index]);
        }
        digest.add_u64(
            "magnetic_canonical_class_id_count",
            accepted_v6_binding.magnetic_canonical_class_ids.size());
        for (std::size_t index = 0u;
             index < accepted_v6_binding.magnetic_canonical_class_ids.size(); ++index) {
            digest.add_u64(
                "magnetic_canonical_class_id[" + std::to_string(index) + "]",
                accepted_v6_binding.magnetic_canonical_class_ids[index]);
        }
        digest.add_u64(
            "scalar_canonical_class_id_count",
            accepted_v6_binding.scalar_canonical_class_ids.size());
        for (std::size_t index = 0u;
             index < accepted_v6_binding.scalar_canonical_class_ids.size(); ++index) {
            digest.add_u64(
                "scalar_canonical_class_id[" + std::to_string(index) + "]",
                accepted_v6_binding.scalar_canonical_class_ids[index]);
        }
        digest.add_u64("scalar_reduced_class_count", payload.scalar_reduced_node_count);
        digest.add_u64("magnetic_reduced_class_count", payload.magnetic_reduced_node_count);
        for (std::uint64_t node = 0u; node < node_count; ++node) {
            digest.add_u64(
                "scalar_reduced_node[" + std::to_string(node) + "]",
                payload.scalar_reduced_node[node]);
            digest.add_u64(
                "magnetic_reduced_node[" + std::to_string(node) + "]",
                payload.magnetic_reduced_node[node]);
        }
        out_digest = "sha256:" + digest.sha256_hex();
        return FrequencyDomainStatus::ok;
    } catch (...) {
        copy_error(error_message, "shared_domain_map_binding_digest_failed");
        return FrequencyDomainStatus::validation_error;
    }
}

FrequencyDomainStatus validate_linearization_descriptor_contract(
    const FullmagFemModalLinearizationDescriptor &descriptor,
    std::uint64_t expected_node_count,
    char error_message[256]) noexcept
{
    return validate_linearization_descriptor_common(
        descriptor, expected_node_count, error_message);
}

FrequencyDomainStatus validate_modal_shared_domain_payload_contract(
    const FullmagFemModalSharedDomainPayload &payload,
    std::uint64_t expected_node_count,
    ModalSharedDomainValidationResult *out_validation,
    char error_message[256]) noexcept
{
    if (out_validation != nullptr) {
        *out_validation = ModalSharedDomainValidationResult{};
    }
    copy_error(error_message, "");
    try {
        constexpr std::size_t kV19PayloadSize =
            offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256) +
            sizeof(payload.acceptance_certificate_sha256);
        if (payload.abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION ||
            payload.struct_size < kV19PayloadSize) {
            copy_error(error_message,
                       "shared-domain native importer requires a full v19 acceptance-certificate prefix");
            return FrequencyDomainStatus::validation_error;
        }
        const EquilibriumAcceptanceCertificateDescriptor acceptance{
            payload.acceptance_criterion,
            payload.acceptance_metric_kind,
            payload.acceptance_unit,
            payload.acceptance_metric_value,
            payload.acceptance_threshold,
            payload.acceptance_certificate_sha256};
        char acceptance_error[128]{};
        if (validate_equilibrium_acceptance_certificate(
                acceptance, acceptance_error) != FrequencyDomainStatus::ok) {
            copy_error(error_message, acceptance_error);
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.mesh == nullptr || payload.mesh->nodes_xyz == nullptr ||
            payload.mesh->nodes_xyz_len == 0u || payload.mesh->nodes_xyz_len % 3u != 0u) {
            copy_error(error_message, "shared-domain payload has an invalid mesh node array");
            return FrequencyDomainStatus::validation_error;
        }
        const std::uint64_t node_count = payload.mesh->nodes_xyz_len / 3u;
        if (expected_node_count != 0u && expected_node_count != node_count) {
            copy_error(error_message, "shared-domain payload node count does not match the native mesh");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.linearization_descriptor == nullptr) {
            copy_error(error_message, "linearization_descriptor_missing");
            return FrequencyDomainStatus::validation_error;
        }
        char descriptor_error[256]{};
        if (validate_linearization_descriptor_common(
                *payload.linearization_descriptor, node_count, descriptor_error) !=
            FrequencyDomainStatus::ok) {
            copy_error(error_message, descriptor_error);
            return FrequencyDomainStatus::validation_error;
        }
        const auto digest_equal = [](const char *lhs, const char *rhs) {
            return lhs != nullptr && rhs != nullptr && std::strcmp(lhs, rhs) == 0;
        };
        if (!valid_sha256_binding_digest(payload.equilibrium_digest) ||
            !valid_sha256_binding_digest(payload.linearization_state_digest) ||
            !valid_sha256_binding_digest(payload.mesh_certificate_digest) ||
            !valid_sha256_binding_digest(payload.mesh_certificate_map_binding_digest) ||
            !valid_sha256_binding_digest(payload.boundary_gauge_digest) ||
            !valid_sha256_binding_digest(payload.bias_field_sample_signature) ||
            !digest_equal(payload.linearization_descriptor->linearization_state_digest,
                          payload.linearization_state_digest) ||
            !digest_equal(payload.linearization_descriptor->equilibrium_digest,
                          payload.equilibrium_digest)) {
            copy_error(error_message, "linearization_descriptor_payload_digest_mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.equilibrium_m0_xyz == nullptr ||
            payload.equilibrium_m0_xyz_count != 3u * node_count ||
            payload.linearization_descriptor->equilibrium_m0_xyz == nullptr ||
            payload.linearization_descriptor->equilibrium_m0_xyz_count != 3u * node_count) {
            copy_error(error_message, "linearization_descriptor_full_equilibrium_dimensions_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        const bool has_exchange =
            (payload.linearization_descriptor->term_presence_mask &
             FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u;
        if ((has_exchange && payload.exchange_material_view == nullptr) ||
            (!has_exchange && payload.exchange_material_view != nullptr)) {
            copy_error(error_message, "linearization_descriptor_exchange_material_binding_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.exchange_material_view != nullptr &&
            (payload.exchange_material_view->abi_version !=
                 FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION ||
             payload.exchange_material_view->struct_size <
                 sizeof(FullmagFemModalExchangeMaterialView) ||
             payload.exchange_material_view->reserved0 != 0u ||
             payload.exchange_material_view->reserved1 != 0u ||
             payload.exchange_material_view->schema_version == nullptr ||
             std::strcmp(payload.exchange_material_view->schema_version,
                         FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA) != 0 ||
             payload.exchange_material_view->material_kind !=
                 FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX ||
             !finite_positive(payload.exchange_material_view->exchange_stiffness_j_per_m))) {
            copy_error(error_message, "exchange_material_view_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.linearization_descriptor->exchange_edges != nullptr ||
            payload.linearization_descriptor->exchange_edge_count != 0u) {
            copy_error(error_message, "linearization_descriptor_exchange_graph_forbidden");
            return FrequencyDomainStatus::validation_error;
        }

        OwnedNativeV6View owned_views[4];
        if (payload.certificate_binding_v6 == nullptr ||
            payload.mesh_certificate_schema == nullptr ||
            std::strcmp(payload.mesh_certificate_schema, "periodic_mesh_certificate.v6") != 0) {
            copy_error(error_message, "shared-domain payload is missing the v6 periodic seam/corner certificate");
            return FrequencyDomainStatus::validation_error;
        }
        const FullmagFemModalCertificateV6BindingRequest &c_binding =
            *payload.certificate_binding_v6;
        if (c_binding.schema_version == nullptr ||
            std::strcmp(c_binding.schema_version, payload.mesh_certificate_schema) != 0) {
            copy_error(error_message, "periodic_mesh_certificate_v6_c_abi_schema_mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        const FullmagFemModalCertificateV6View *c_views[4] = {
            &c_binding.mesh_magnetic,
            &c_binding.payload_magnetic,
            &c_binding.mesh_scalar,
            &c_binding.payload_scalar};
        for (std::size_t index = 0u; index < 4u; ++index) {
            std::string view_error;
            if (!copy_native_v6_view(*c_views[index], payload.mesh_certificate_schema,
                                     owned_views[index], view_error)) {
                copy_error(error_message, view_error.c_str());
                return FrequencyDomainStatus::validation_error;
            }
        }
        std::uint64_t magnetic_node_count = 0u;
        std::string marker_error;
        if (!validate_marker_certificate_binding(
                payload,
                owned_views[0],
                owned_views[2],
                node_count,
                magnetic_node_count,
                marker_error)) {
            copy_error(error_message, marker_error.c_str());
            return FrequencyDomainStatus::validation_error;
        }
        // open_airbox_k0 (note 0830): an isolated airbox mesh with no periodic
        // metadata and zero pair counts. Its v6 views are identity views, so
        // only the exterior Robin boundary map is required below.
        const bool open_airbox_identity =
            payload.magnetic_pair_count == 0u && payload.airbox_pair_count == 0u &&
            payload.mesh->periodic_node_pairs_len == 0u &&
            payload.mesh->periodic_boundary_pair_markers_len == 0u &&
            payload.boundary_kind != nullptr &&
            std::strcmp(payload.boundary_kind, "robin") == 0;
        const bool periodic_airbox_identity =
            payload.magnetic_pair_count > 0u && payload.airbox_pair_count > 0u;
        if (!open_airbox_identity && !periodic_airbox_identity) {
            copy_error(error_message,
                       "shared-domain payload has incomplete periodic/open-airbox pair identity");
            return FrequencyDomainStatus::validation_error;
        }
        if ((!open_airbox_identity &&
             (payload.mesh->periodic_node_pairs == nullptr ||
              payload.mesh->periodic_node_pairs_len < 2u ||
              payload.mesh->periodic_node_pairs_len % 2u != 0u ||
              payload.mesh->periodic_boundary_pair_markers == nullptr ||
              payload.mesh->periodic_boundary_pair_markers_len == 0u)) ||
            payload.mesh->facet_roles == nullptr || payload.mesh->facet_markers == nullptr ||
            payload.mesh->facet_roles_len != payload.mesh->facet_markers_len) {
            copy_error(error_message,
                       "shared-domain payload has no authoritative periodic/open-z boundary map");
            return FrequencyDomainStatus::validation_error;
        }
        const auto mesh_pair_present = [&](std::uint64_t lhs, std::uint64_t rhs) {
            for (std::uint64_t index = 0u;
                 index + 1u < payload.mesh->periodic_node_pairs_len;
                 index += 2u) {
                const std::uint32_t first = payload.mesh->periodic_node_pairs[index];
                const std::uint32_t second = payload.mesh->periodic_node_pairs[index + 1u];
                if ((first == lhs && second == rhs) || (first == rhs && second == lhs)) {
                    return true;
                }
            }
            return false;
        };
        const auto relation_pairs_present = [&](const MeshSymmetryCertificateV6View &view) {
            for (std::uint64_t index = 0u; index < view.generator_relation_count; ++index) {
                const auto &relation = view.generator_relations[index];
                if (relation.source_node >= node_count || relation.destination_node >= node_count ||
                    !mesh_pair_present(relation.source_node, relation.destination_node)) {
                    return false;
                }
            }
            return true;
        };
        if (!relation_pairs_present(owned_views[0].view) ||
            !relation_pairs_present(owned_views[2].view)) {
            copy_error(error_message,
                       "periodic_mesh_certificate_v6_relation_missing_from_mesh_pair_map");
            return FrequencyDomainStatus::validation_error;
        }
        bool has_periodic_face = false;
        bool has_open_z_face = false;
        bool has_exterior_face = false;
        bool every_exterior_face_is_robin = true;
        for (std::uint64_t index = 0u; index < payload.mesh->facet_roles_len; ++index) {
            const std::uint32_t role = payload.mesh->facet_roles[index];
            const std::uint32_t marker = payload.mesh->facet_markers[index];
            if (role == FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM) {
                has_periodic_face = true;
            }
            if (role == FULLMAG_FEM_FACET_ROLE_EXTERIOR) {
                has_exterior_face = true;
                if (marker == payload.boundary_marker) {
                    has_open_z_face = true;
                } else {
                    every_exterior_face_is_robin = false;
                }
            }
        }
        const bool open_boundary_invalid = open_airbox_identity &&
            (has_periodic_face || !has_exterior_face || !every_exterior_face_is_robin);
        if ((open_airbox_identity && open_boundary_invalid) ||
            (!open_airbox_identity && (!has_periodic_face || !has_open_z_face))) {
            copy_error(error_message,
                       open_airbox_identity
                           ? "open_airbox_k0 payload requires identity maps, no periodic seams, and Robin on every exterior face"
                           : "shared-domain payload periodic seams or open-z boundary are not mapped");
            return FrequencyDomainStatus::validation_error;
        }
        MeshSymmetryCertificateV6BindingRequest v6_request{};
        v6_request.schema_version = payload.mesh_certificate_schema;
        v6_request.mesh_generation_identity = payload.mesh_generation_identity;
        v6_request.mesh_magnetic = owned_views[0].view;
        v6_request.payload_magnetic = owned_views[1].view;
        v6_request.mesh_scalar = owned_views[2].view;
        v6_request.payload_scalar = owned_views[3].view;
        v6_request.payload_binding_digest = payload.canonical_preimage_sha256;
        MeshSymmetryCertificateV6Binding v6_binding{};
        if (verify_mesh_symmetry_certificate_v6(v6_request, v6_binding) !=
            FrequencyDomainStatus::ok) {
            copy_error(error_message,
                       v6_binding.rejection_reason[0] != '\0'
                           ? v6_binding.rejection_reason
                           : "periodic_mesh_certificate_v6_binding_invalid");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.magnetic_part_identity == nullptr ||
            std::strcmp(
                payload.magnetic_part_identity,
                v6_request.mesh_magnetic.part_identity) != 0) {
            copy_error(error_message, "magnetic_part_identity_mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.airbox_part_identity == nullptr ||
            std::strcmp(
                payload.airbox_part_identity,
                v6_request.mesh_scalar.part_identity) != 0) {
            copy_error(error_message, "airbox_part_identity_mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.certificate_binding_status !=
            FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED) {
            copy_error(error_message, "certificate_binding_status_not_accepted");
            return FrequencyDomainStatus::validation_error;
        }
        if (payload.certificate_binding_reason == nullptr ||
            std::strcmp(payload.certificate_binding_reason, "none") != 0) {
            copy_error(error_message, "certificate_binding_reason_not_none");
            return FrequencyDomainStatus::validation_error;
        }
        std::string reduction_map_error;
        if (!validate_canonical_reduction_map(
                v6_binding.scalar_canonical_class_ids,
                payload.scalar_reduced_node,
                payload.scalar_reduced_node_count,
                node_count,
                false,
                "scalar",
                reduction_map_error) ||
            !validate_canonical_reduction_map(
                v6_binding.magnetic_canonical_class_ids,
                payload.magnetic_reduced_node,
                payload.magnetic_reduced_node_count,
                node_count,
                true,
                "magnetic",
                reduction_map_error)) {
            copy_error(error_message, reduction_map_error.c_str());
            return FrequencyDomainStatus::validation_error;
        }
        if (!valid_sha256_binding_digest(payload.canonical_preimage_sha256) ||
            !valid_sha256_binding_digest(payload.magnetic_class_digest_sha256) ||
            !valid_sha256_binding_digest(payload.scalar_class_digest_sha256) ||
            std::strcmp(payload.canonical_preimage_sha256,
                        v6_binding.canonical_preimage_sha256) != 0 ||
            std::strcmp(payload.magnetic_class_digest_sha256,
                        v6_binding.magnetic_class_digest_sha256) != 0 ||
            std::strcmp(payload.scalar_class_digest_sha256,
                        v6_binding.scalar_class_digest_sha256) != 0) {
            copy_error(error_message, "periodic_mesh_certificate_v6_binding_digest_mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        std::string canonical_map_binding_digest;
        char canonical_map_binding_error[256]{};
        if (compute_modal_shared_domain_map_binding_digest(
                payload,
                v6_binding,
                magnetic_node_count,
                canonical_map_binding_digest,
                canonical_map_binding_error) != FrequencyDomainStatus::ok) {
            copy_error(error_message, canonical_map_binding_error);
            return FrequencyDomainStatus::validation_error;
        }
        if (std::strcmp(
                payload.mesh_certificate_map_binding_digest,
                canonical_map_binding_digest.c_str()) != 0) {
            copy_error(error_message, "shared_domain_map_binding_digest_mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        char preimage_digest[96]{};
        char preimage_reason[160]{};
        if (verify_mesh_symmetry_certificate_v6_preimage(
                payload.canonical_preimage,
                payload.canonical_preimage_len,
                v6_binding.canonical_preimage_sha256,
                preimage_digest,
                sizeof(preimage_digest),
                preimage_reason,
                sizeof(preimage_reason)) != FrequencyDomainStatus::ok ||
            std::strcmp(preimage_digest, v6_binding.canonical_preimage_sha256) != 0) {
            copy_error(error_message,
                       preimage_reason[0] != '\0' ? preimage_reason
                                                   : "canonical_preimage_digest_mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        if (out_validation != nullptr) {
            std::strncpy(out_validation->canonical_preimage_sha256,
                         v6_binding.canonical_preimage_sha256,
                         sizeof(out_validation->canonical_preimage_sha256) - 1u);
            std::strncpy(out_validation->canonical_map_binding_sha256,
                         canonical_map_binding_digest.c_str(),
                         sizeof(out_validation->canonical_map_binding_sha256) - 1u);
            std::strncpy(out_validation->magnetic_class_digest_sha256,
                         v6_binding.magnetic_class_digest_sha256,
                         sizeof(out_validation->magnetic_class_digest_sha256) - 1u);
            std::strncpy(out_validation->scalar_class_digest_sha256,
                         v6_binding.scalar_class_digest_sha256,
                         sizeof(out_validation->scalar_class_digest_sha256) - 1u);
            out_validation->certificate_binding_status =
                FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
        }
        return FrequencyDomainStatus::ok;
    } catch (const std::exception &exception) {
        copy_error(error_message, exception.what());
    } catch (...) {
        copy_error(error_message, "shared-domain payload contract validation failed");
    }
    return FrequencyDomainStatus::validation_error;
}

namespace {

constexpr double kDunavant6Coords[6][3] = {
    {0.816847572980459, 0.091576213509771, 0.091576213509771},
    {0.091576213509771, 0.816847572980459, 0.091576213509771},
    {0.091576213509771, 0.091576213509771, 0.816847572980459},
    {0.108103018168070, 0.445948490915965, 0.445948490915965},
    {0.445948490915965, 0.108103018168070, 0.445948490915965},
    {0.445948490915965, 0.445948490915965, 0.108103018168070},
};
constexpr double kDunavant6Weights[6] = {
    0.109951743655322,
    0.109951743655322,
    0.109951743655322,
    0.223381589678011,
    0.223381589678011,
    0.223381589678011,
};

inline void cross3(const double a[3], const double b[3], double out[3]) noexcept
{
    out[0] = a[1] * b[2] - a[2] * b[1];
    out[1] = a[2] * b[0] - a[0] * b[2];
    out[2] = a[0] * b[1] - a[1] * b[0];
}

inline bool normalize3(const double v[3], double out[3]) noexcept
{
    const double norm = std::sqrt(dot3(v, v));
    if (!std::isfinite(norm) || !(norm > 1.0e-12)) {
        return false;
    }
    out[0] = v[0] / norm;
    out[1] = v[1] / norm;
    out[2] = v[2] / norm;
    return true;
}

bool compute_tri3_area(
    mfem::Mesh &mesh,
    const std::uint32_t nodes[3],
    double coords[3][3],
    double *out_area_m2,
    std::string &error)
{
    const std::uint64_t nv = static_cast<std::uint64_t>(mesh.GetNV());
    for (int a = 0; a < 3; ++a) {
        if (nodes[a] >= nv) {
            error = "MTJ surface facet node index out of mesh range";
            return false;
        }
        const double *vx = mesh.GetVertex(static_cast<int>(nodes[a]));
        if (vx == nullptr) {
            error = "MTJ surface facet missing vertex coordinates";
            return false;
        }
        coords[a][0] = vx[0];
        coords[a][1] = vx[1];
        coords[a][2] = vx[2];
    }
    const double ab[3] = {
        coords[1][0] - coords[0][0],
        coords[1][1] - coords[0][1],
        coords[1][2] - coords[0][2],
    };
    const double ac[3] = {
        coords[2][0] - coords[0][0],
        coords[2][1] - coords[0][1],
        coords[2][2] - coords[0][2],
    };
    double c[3]{};
    cross3(ab, ac, c);
    const double area = 0.5 * std::sqrt(dot3(c, c));
    if (!std::isfinite(area) || !(area > 0.0)) {
        error = "MTJ surface tri3 facet has zero or non-finite area";
        return false;
    }
    *out_area_m2 = area;
    return true;
}

bool match_tri3_pair_nodes(
    mfem::Mesh &mesh,
    const std::uint32_t minus_nodes[3],
    const std::uint32_t plus_nodes[3],
    double supplied_area_m2,
    std::uint32_t paired_plus_nodes[3],
    double *out_effective_area_m2,
    std::string &error)
{
    double x_minus[3][3]{};
    double x_plus[3][3]{};
    double area_minus = 0.0;
    double area_plus = 0.0;
    if (!compute_tri3_area(mesh, minus_nodes, x_minus, &area_minus, error) ||
        !compute_tri3_area(mesh, plus_nodes, x_plus, &area_plus, error)) {
        return false;
    }
    const double area_mean = 0.5 * (area_minus + area_plus);
    const double area_diff = std::abs(area_minus - area_plus);
    if (area_diff > 0.1 * std::max(area_minus, area_plus)) {
        error = "MTJ surface facet pair areas diverge beyond 10% tolerance";
        return false;
    }
    double effective_area = area_mean;
    if (supplied_area_m2 > 0.0) {
        if (std::abs(supplied_area_m2 - area_mean) >
            0.1 * std::max(supplied_area_m2, area_mean)) {
            error = "MTJ surface facet pair supplied area diverges from geometric tri3 area";
            return false;
        }
        effective_area = supplied_area_m2;
    }
    static constexpr int kPerms[6][3] = {
        {0, 1, 2}, {0, 2, 1}, {1, 0, 2}, {1, 2, 0}, {2, 0, 1}, {2, 1, 0},
    };
    int best_perm = 0;
    double best_dist2 = std::numeric_limits<double>::infinity();
    for (int p = 0; p < 6; ++p) {
        double dist2 = 0.0;
        for (int a = 0; a < 3; ++a) {
            const int b = kPerms[p][a];
            const double dx = x_minus[a][0] - x_plus[b][0];
            const double dy = x_minus[a][1] - x_plus[b][1];
            const double dz = x_minus[a][2] - x_plus[b][2];
            dist2 += dx * dx + dy * dy + dz * dz;
        }
        if (dist2 < best_dist2) {
            best_dist2 = dist2;
            best_perm = p;
        }
    }
    for (int a = 0; a < 3; ++a) {
        paired_plus_nodes[a] = plus_nodes[kPerms[best_perm][a]];
    }
    *out_effective_area_m2 = effective_area;
    return true;
}

inline void load_node_basis(
    const FullmagFemModalLinearizationDescriptor &descriptor,
    const TangentFrameNode *accepted_tangent_frames,
    std::uint32_t node,
    double m0[3],
    double e_basis[2][3]) noexcept
{
    if (accepted_tangent_frames != nullptr) {
        for (int axis = 0; axis < 3; ++axis) {
            m0[axis] = accepted_tangent_frames[node].m[axis];
            e_basis[0][axis] = accepted_tangent_frames[node].e1[axis];
            e_basis[1][axis] = accepted_tangent_frames[node].e2[axis];
        }
        return;
    }
    for (int axis = 0; axis < 3; ++axis) {
        m0[axis] = descriptor.equilibrium_m0_xyz[3u * node + axis];
        e_basis[0][axis] = descriptor.tangent_frame_xyz[6u * node + axis];
        e_basis[1][axis] = descriptor.tangent_frame_xyz[6u * node + 3u + axis];
    }
}

bool interpolate_tri3_m0_raw(
    const FullmagFemModalLinearizationDescriptor &descriptor,
    const TangentFrameNode *accepted_tangent_frames,
    const std::uint32_t nodes[3],
    const double shape[3],
    double m0_raw[3],
    std::string &error)
{
    m0_raw[0] = 0.0;
    m0_raw[1] = 0.0;
    m0_raw[2] = 0.0;
    for (int a = 0; a < 3; ++a) {
        double m_a[3]{};
        double e_dummy[2][3]{};
        load_node_basis(descriptor, accepted_tangent_frames, nodes[a], m_a, e_dummy);
        m0_raw[0] += shape[a] * m_a[0];
        m0_raw[1] += shape[a] * m_a[1];
        m0_raw[2] += shape[a] * m_a[2];
    }
    if (!std::isfinite(m0_raw[0]) || !std::isfinite(m0_raw[1]) || !std::isfinite(m0_raw[2])) {
        error = "MTJ surface equilibrium interpolation produced non-finite value";
        return false;
    }
    return true;
}

template <typename AddFn>
bool assemble_mtj_surface_hessians(
    const FullmagFemModalLinearizationDescriptor &descriptor,
    const FullmagFemModalMtjExtensionV1 &ext,
    mfem::Mesh &mesh,
    const TangentFrameNode *accepted_tangent_frames,
    AddFn &&add_entry,
    std::string &error)
{
    const std::uint32_t mask = descriptor.term_presence_mask;
    const bool has_mtj_surface_terms =
        (mask & FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS) != 0u;
    const bool use_lumped_mass = (ext.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS) != 0u;
    if (has_mtj_surface_terms && !use_lumped_mass) {
        error = "MTJ surface Hessian linearization requires FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS";
        return false;
    }

    // 1. RKKY IEC (J1, J2) over matched tri3 facet pairs via 6-pt Dunavant rule (degree 4).
    if ((mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE) != 0u) {
        for (std::uint64_t i = 0u; i < ext.rkky_facet_pair_count; ++i) {
            const auto &pair = ext.rkky_facet_pairs[i];
            if (pair.j1_j_per_m2 == 0.0 && pair.j2_j_per_m2 == 0.0) {
                continue;
            }
            std::uint32_t plus_paired[3]{};
            double area = 0.0;
            if (!match_tri3_pair_nodes(
                    mesh, pair.minus_nodes, pair.plus_nodes, pair.area_m2,
                    plus_paired, &area, error)) {
                return false;
            }
            for (int p = 0; p < 6; ++p) {
                const double *shape = kDunavant6Coords[p];
                const double w_p = area * kDunavant6Weights[p];
                double m10[3]{};
                double m20[3]{};
                if (!interpolate_tri3_m0_raw(
                        descriptor, accepted_tangent_frames, pair.minus_nodes, shape, m10, error) ||
                    !interpolate_tri3_m0_raw(
                        descriptor, accepted_tangent_frames, plus_paired, shape, m20, error)) {
                    return false;
                }
                const double c0 = dot3(m10, m20);
                const double j_eff = pair.j1_j_per_m2 + 2.0 * pair.j2_j_per_m2 * c0;
                const double j2 = pair.j2_j_per_m2;
                for (int a = 0; a < 3; ++a) {
                    const std::uint32_t n1_r = pair.minus_nodes[a];
                    const std::uint32_t n2_r = plus_paired[a];
                    double m10_a[3]{};
                    double m20_a[3]{};
                    double e1_r[2][3]{};
                    double e2_r[2][3]{};
                    load_node_basis(descriptor, accepted_tangent_frames, n1_r, m10_a, e1_r);
                    load_node_basis(descriptor, accepted_tangent_frames, n2_r, m20_a, e2_r);
                    const double diag1 = w_p * shape[a] * j_eff * dot3(m10_a, m20);
                    const double diag2 = w_p * shape[a] * j_eff * dot3(m20_a, m10);
                    for (int r = 0; r < 2; ++r) {
                        add_entry(2u * static_cast<std::uint64_t>(n1_r) + r,
                                  2u * static_cast<std::uint64_t>(n1_r) + r, diag1);
                        add_entry(2u * static_cast<std::uint64_t>(n2_r) + r,
                                  2u * static_cast<std::uint64_t>(n2_r) + r, diag2);
                    }
                    for (int b = 0; b < 3; ++b) {
                        const std::uint32_t n1_c = pair.minus_nodes[b];
                        const std::uint32_t n2_c = plus_paired[b];
                        double m_dummy[3]{};
                        double e1_c[2][3]{};
                        double e2_c[2][3]{};
                        load_node_basis(descriptor, accepted_tangent_frames, n1_c, m_dummy, e1_c);
                        load_node_basis(descriptor, accepted_tangent_frames, n2_c, m_dummy, e2_c);
                        const double wab = w_p * shape[a] * shape[b];
                        for (int r = 0; r < 2; ++r) {
                            const double e1r_dot_m20 = dot3(e1_r[r], m20);
                            const double e2r_dot_m10 = dot3(e2_r[r], m10);
                            for (int c = 0; c < 2; ++c) {
                                const double e1c_dot_m20 = dot3(e1_c[c], m20);
                                const double e2c_dot_m10 = dot3(e2_c[c], m10);
                                const double a11 = -wab * 2.0 * j2 * e1r_dot_m20 * e1c_dot_m20;
                                const double a22 = -wab * 2.0 * j2 * e2r_dot_m10 * e2c_dot_m10;
                                const double a12 = wab * (-j_eff * dot3(e1_r[r], e2_c[c]) -
                                    2.0 * j2 * e1r_dot_m20 * e2c_dot_m10);
                                const double a21 = wab * (-j_eff * dot3(e2_r[r], e1_c[c]) -
                                    2.0 * j2 * e2r_dot_m10 * e1c_dot_m20);
                                add_entry(2u * static_cast<std::uint64_t>(n1_r) + r,
                                          2u * static_cast<std::uint64_t>(n1_c) + c, a11);
                                add_entry(2u * static_cast<std::uint64_t>(n2_r) + r,
                                          2u * static_cast<std::uint64_t>(n2_c) + c, a22);
                                add_entry(2u * static_cast<std::uint64_t>(n1_r) + r,
                                          2u * static_cast<std::uint64_t>(n2_c) + c, a12);
                                add_entry(2u * static_cast<std::uint64_t>(n2_r) + r,
                                          2u * static_cast<std::uint64_t>(n1_c) + c, a21);
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Exchange Bias (J_eb, K_rot, u_eb) on single-sided tri3 facets.
    if ((mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS) != 0u) {
        for (std::uint64_t i = 0u; i < ext.exchange_bias_facet_count; ++i) {
            const auto &facet = ext.exchange_bias_facets[i];
            if (facet.j_eb_j_per_m2 == 0.0 && facet.k_rot_j_per_m2 == 0.0) {
                continue;
            }
            double coords[3][3]{};
            double area = 0.0;
            if (!compute_tri3_area(mesh, facet.nodes, coords, &area, error)) {
                return false;
            }
            if (facet.area_m2 > 0.0) {
                if (std::abs(facet.area_m2 - area) > 0.1 * std::max(facet.area_m2, area)) {
                    error = "MTJ EB tri3 supplied area diverges from geometric tri3 area";
                    return false;
                }
                area = facet.area_m2;
            }
            double u_eb[3]{};
            if (!normalize3(facet.u_eb_xyz, u_eb)) {
                error = "MTJ EB direction vector is zero or non-finite";
                return false;
            }
            for (int p = 0; p < 6; ++p) {
                const double *shape = kDunavant6Coords[p];
                const double w_p = area * kDunavant6Weights[p];
                double m0[3]{};
                if (!interpolate_tri3_m0_raw(
                        descriptor, accepted_tangent_frames, facet.nodes, shape, m0, error)) {
                    return false;
                }
                const double mu = dot3(m0, u_eb);
                const double coeff_iso =
                    facet.j_eb_j_per_m2 * mu + 2.0 * facet.k_rot_j_per_m2 * mu * mu;
                for (int a = 0; a < 3; ++a) {
                    const std::uint32_t nr = facet.nodes[a];
                    double m0_a[3]{};
                    double er[2][3]{};
                    load_node_basis(descriptor, accepted_tangent_frames, nr, m0_a, er);
                    const double mu_node = dot3(m0_a, u_eb);
                    const double diag = w_p * shape[a] *
                        (facet.j_eb_j_per_m2 + 2.0 * facet.k_rot_j_per_m2 * mu) * mu_node;
                    for (int r = 0; r < 2; ++r) {
                        add_entry(2u * static_cast<std::uint64_t>(nr) + r,
                                  2u * static_cast<std::uint64_t>(nr) + r, diag);
                    }
                    for (int b = 0; b < 3; ++b) {
                        const std::uint32_t nc = facet.nodes[b];
                        double m_dummy[3]{};
                        double ec[2][3]{};
                        load_node_basis(descriptor, accepted_tangent_frames, nc, m_dummy, ec);
                        const double wab = w_p * shape[a] * shape[b];
                        for (int r = 0; r < 2; ++r) {
                            const double er_u = dot3(er[r], u_eb);
                            for (int c = 0; c < 2; ++c) {
                                const double ec_u = dot3(ec[c], u_eb);
                                const double val = -wab * 2.0 * facet.k_rot_j_per_m2 * er_u * ec_u;
                                add_entry(2u * static_cast<std::uint64_t>(nr) + r,
                                          2u * static_cast<std::uint64_t>(nc) + c, val);
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. Interfacial PMA + linear VCMA: Ks_eff = Ks0 + xi_vcma * delta_phi0 / t_barrier.
    if ((mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY) != 0u) {
        for (std::uint64_t i = 0u; i < ext.ipma_vcma_facet_count; ++i) {
            const auto &facet = ext.ipma_vcma_facets[i];
            const double vcma_shift = (facet.xi_vcma_j_per_v_m != 0.0 && facet.delta_phi0_v != 0.0)
                ? (facet.xi_vcma_j_per_v_m * facet.delta_phi0_v / facet.t_barrier_m)
                : 0.0;
            const double ks_eff = facet.ks0_j_per_m2 + vcma_shift;
            if (ks_eff == 0.0) {
                continue;
            }
            double coords[3][3]{};
            double area = 0.0;
            if (!compute_tri3_area(mesh, facet.nodes, coords, &area, error)) {
                return false;
            }
            if (facet.area_m2 > 0.0) {
                if (std::abs(facet.area_m2 - area) > 0.1 * std::max(facet.area_m2, area)) {
                    error = "MTJ iPMA/VCMA tri3 supplied area diverges from geometric tri3 area";
                    return false;
                }
                area = facet.area_m2;
            }
            double n_hat[3]{};
            if (!normalize3(facet.n_hat_xyz, n_hat)) {
                error = "MTJ iPMA/VCMA normal vector is zero or non-finite";
                return false;
            }
            for (int p = 0; p < 6; ++p) {
                const double *shape = kDunavant6Coords[p];
                const double w_p = area * kDunavant6Weights[p];
                double m0[3]{};
                if (!interpolate_tri3_m0_raw(
                        descriptor, accepted_tangent_frames, facet.nodes, shape, m0, error)) {
                    return false;
                }
                const double mn = dot3(m0, n_hat);
                for (int a = 0; a < 3; ++a) {
                    const std::uint32_t nr = facet.nodes[a];
                    double m0_a[3]{};
                    double er[2][3]{};
                    load_node_basis(descriptor, accepted_tangent_frames, nr, m0_a, er);
                    const double diag = w_p * shape[a] * 2.0 * ks_eff * mn * dot3(m0_a, n_hat);
                    for (int r = 0; r < 2; ++r) {
                        add_entry(2u * static_cast<std::uint64_t>(nr) + r,
                                  2u * static_cast<std::uint64_t>(nr) + r, diag);
                    }
                    for (int b = 0; b < 3; ++b) {
                        const std::uint32_t nc = facet.nodes[b];
                        double m_dummy[3]{};
                        double ec[2][3]{};
                        load_node_basis(descriptor, accepted_tangent_frames, nc, m_dummy, ec);
                        const double wab = w_p * shape[a] * shape[b];
                        for (int r = 0; r < 2; ++r) {
                            const double er_n = dot3(er[r], n_hat);
                            for (int c = 0; c < 2; ++c) {
                                const double ec_n = dot3(ec[c], n_hat);
                                const double val = -wab * 2.0 * ks_eff * er_n * ec_n;
                                add_entry(2u * static_cast<std::uint64_t>(nr) + r,
                                          2u * static_cast<std::uint64_t>(nc) + c, val);
                            }
                        }
                    }
                }
            }
        }
    }

    // 4. Linearized interfacial FL-STT & DL-STT on barrier tri3 facets.
    if ((mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT) != 0u) {
        const bool fl_enabled = (ext.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT) != 0u;
        const bool dl_enabled = (ext.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT) != 0u;
        for (std::uint64_t i = 0u; i < ext.stt_facet_pair_count; ++i) {
            const auto &facet = ext.stt_facet_pairs[i];
            const double tau_fl = fl_enabled ? facet.tau_fl_j_per_m2 : 0.0;
            const double dtau_fl = fl_enabled ? facet.dtau_fl_dc0_j_per_m2 : 0.0;
            const double tau_dl = dl_enabled ? facet.tau_dl_j_per_m2 : 0.0;
            const double dtau_dl = dl_enabled ? facet.dtau_dl_dc0_j_per_m2 : 0.0;
            if (tau_fl == 0.0 && dtau_fl == 0.0 && tau_dl == 0.0 && dtau_dl == 0.0) {
                continue;
            }
            const bool fl_act = facet.fl_active != 0u;
            const bool rl_act = facet.rl_active != 0u;
            const bool fl_recv = facet.fl_receives_torque != 0u;
            const bool rl_recv = facet.rl_receives_torque != 0u;
            std::uint32_t rl_paired[3]{};
            double area = 0.0;
            if (fl_act && rl_act) {
                if (!match_tri3_pair_nodes(
                        mesh, facet.fl_nodes, facet.rl_nodes, facet.area_m2,
                        rl_paired, &area, error)) {
                    return false;
                }
            } else {
                const std::uint32_t *active_nodes = fl_act ? facet.fl_nodes : facet.rl_nodes;
                double coords[3][3]{};
                if (!compute_tri3_area(mesh, active_nodes, coords, &area, error)) {
                    return false;
                }
                if (facet.area_m2 > 0.0) {
                    if (std::abs(facet.area_m2 - area) > 0.1 * std::max(facet.area_m2, area)) {
                        error = "MTJ STT single-sided facet area diverges from geometric tri3 area";
                        return false;
                    }
                    area = facet.area_m2;
                }
            }
            for (int p = 0; p < 6; ++p) {
                const double *shape = kDunavant6Coords[p];
                const double w_p = area * kDunavant6Weights[p];
                double m10[3]{};
                double m20[3]{};
                if (fl_act) {
                    if (!interpolate_tri3_m0_raw(
                            descriptor, accepted_tangent_frames, facet.fl_nodes, shape, m10, error)) {
                        return false;
                    }
                } else {
                    if (!normalize3(facet.fl_equilibrium_m0_xyz, m10)) {
                        error = "MTJ STT fixed free-layer polarization is zero or non-finite";
                        return false;
                    }
                }
                if (rl_act) {
                    const std::uint32_t *rl_nodes_use = fl_act ? rl_paired : facet.rl_nodes;
                    if (!interpolate_tri3_m0_raw(
                            descriptor, accepted_tangent_frames, rl_nodes_use, shape, m20, error)) {
                        return false;
                    }
                } else {
                    if (!normalize3(facet.rl_equilibrium_m0_xyz, m20)) {
                        error = "MTJ STT fixed reference polarization is zero or non-finite";
                        return false;
                    }
                }
                const double c0 = dot3(m10, m20);
                // g10 = m10 x (m10 x m20) = c0 * m10 - m20
                const double g10[3] = {
                    c0 * m10[0] - m20[0],
                    c0 * m10[1] - m20[1],
                    c0 * m10[2] - m20[2],
                };
                double m1_x_m2[3]{};
                cross3(m10, m20, m1_x_m2);
                double m2_x_m1[3]{};
                cross3(m20, m10, m2_x_m1);
                double m1_x_g10[3]{};
                cross3(m10, g10, m1_x_g10);
                // g20 = m20 x (m20 x m10) = c0 * m20 - m10
                const double g20[3] = {
                    c0 * m20[0] - m10[0],
                    c0 * m20[1] - m10[1],
                    c0 * m20[2] - m10[2],
                };
                double m2_x_g20[3]{};
                cross3(m20, g20, m2_x_g20);
                for (int a = 0; a < 3; ++a) {
                    double m10_a[3]{};
                    double m20_a[3]{};
                    double e1_r[2][3]{};
                    double e2_r[2][3]{};
                    const std::uint32_t n1_r = fl_act ? facet.fl_nodes[a] : 0u;
                    const std::uint32_t n2_r = rl_act ? (fl_act ? rl_paired[a] : facet.rl_nodes[a]) : 0u;
                    if (fl_act) {
                        load_node_basis(descriptor, accepted_tangent_frames, n1_r, m10_a, e1_r);
                    }
                    if (rl_act) {
                        load_node_basis(descriptor, accepted_tangent_frames, n2_r, m20_a, e2_r);
                    }
                    if (fl_recv && (tau_fl != 0.0 || tau_dl != 0.0)) {
                        const double diag_fl =
                            -w_p * shape[a] * tau_fl * dot3(m10_a, m20) -
                            w_p * shape[a] * tau_dl * dot3(m10_a, m1_x_m2);
                        for (int r = 0; r < 2; ++r) {
                            add_entry(2u * static_cast<std::uint64_t>(n1_r) + r,
                                      2u * static_cast<std::uint64_t>(n1_r) + r, diag_fl);
                        }
                    }
                    if (rl_recv && (tau_fl != 0.0 || tau_dl != 0.0)) {
                        const double diag_rl =
                            -w_p * shape[a] * tau_fl * dot3(m20_a, m10) +
                            w_p * shape[a] * tau_dl * dot3(m20_a, m2_x_m1);
                        for (int r = 0; r < 2; ++r) {
                            add_entry(2u * static_cast<std::uint64_t>(n2_r) + r,
                                      2u * static_cast<std::uint64_t>(n2_r) + r, diag_rl);
                        }
                    }
                    for (int b = 0; b < 3; ++b) {
                        double m_dummy[3]{};
                        double e1_c[2][3]{};
                        double e2_c[2][3]{};
                        const std::uint32_t n1_c = fl_act ? facet.fl_nodes[b] : 0u;
                        const std::uint32_t n2_c = rl_act ? (fl_act ? rl_paired[b] : facet.rl_nodes[b]) : 0u;
                        if (fl_act) {
                            load_node_basis(descriptor, accepted_tangent_frames, n1_c, m_dummy, e1_c);
                        }
                        if (rl_act) {
                            load_node_basis(descriptor, accepted_tangent_frames, n2_c, m_dummy, e2_c);
                        }
                        const double wab = w_p * shape[a] * shape[b];
                        for (int r = 0; r < 2; ++r) {
                            for (int c = 0; c < 2; ++c) {
                                if (fl_recv) {
                                    double e1c_x_m20[3]{};
                                    cross3(e1_c[c], m20, e1c_x_m20);
                                    const double e1r_m20 = dot3(e1_r[r], m20);
                                    const double e1c_m20 = dot3(e1_c[c], m20);
                                    const double fl_diag = wab * dtau_fl * e1r_m20 * e1c_m20;
                                    const double dl_diag = wab * (
                                        tau_dl * dot3(e1_r[r], e1c_x_m20) -
                                        dtau_dl * dot3(e1_r[r], m1_x_g10) * e1c_m20);
                                    add_entry(2u * static_cast<std::uint64_t>(n1_r) + r,
                                              2u * static_cast<std::uint64_t>(n1_c) + c,
                                              fl_diag + dl_diag);
                                    if (rl_act) {
                                        double m1_x_e2c[3]{};
                                        cross3(m10, e2_c[c], m1_x_e2c);
                                        const double e2c_m10 = dot3(e2_c[c], m10);
                                        const double fl_12 = wab * (
                                            tau_fl * dot3(e1_r[r], e2_c[c]) +
                                            dtau_fl * e1r_m20 * e2c_m10);
                                        const double dl_12 = wab * (
                                            tau_dl * dot3(e1_r[r], m1_x_e2c) -
                                            dtau_dl * dot3(e1_r[r], m1_x_g10) * e2c_m10);
                                        add_entry(2u * static_cast<std::uint64_t>(n1_r) + r,
                                                  2u * static_cast<std::uint64_t>(n2_c) + c,
                                                  fl_12 + dl_12);
                                    }
                                }
                                if (rl_recv) {
                                    double e2c_x_m10[3]{};
                                    cross3(e2_c[c], m10, e2c_x_m10);
                                    const double e2r_m10 = dot3(e2_r[r], m10);
                                    const double e2c_m10 = dot3(e2_c[c], m10);
                                    const double fl_22 = wab * dtau_fl * e2r_m10 * e2c_m10;
                                    const double dl_22 = wab * (
                                        -tau_dl * dot3(e2_r[r], e2c_x_m10) +
                                        dtau_dl * dot3(e2_r[r], m2_x_g20) * e2c_m10);
                                    add_entry(2u * static_cast<std::uint64_t>(n2_r) + r,
                                              2u * static_cast<std::uint64_t>(n2_c) + c,
                                              fl_22 + dl_22);
                                    if (fl_act) {
                                        double m2_x_e1c[3]{};
                                        cross3(m20, e1_c[c], m2_x_e1c);
                                        const double e1c_m20 = dot3(e1_c[c], m20);
                                        const double fl_21 = wab * (
                                            tau_fl * dot3(e2_r[r], e1_c[c]) +
                                            dtau_fl * e2r_m10 * e1c_m20);
                                        const double dl_21 = wab * (
                                            -tau_dl * dot3(e2_r[r], m2_x_e1c) +
                                            dtau_dl * dot3(e2_r[r], m2_x_g20) * e1c_m20);
                                        add_entry(2u * static_cast<std::uint64_t>(n2_r) + r,
                                                  2u * static_cast<std::uint64_t>(n1_c) + c,
                                                  fl_21 + dl_21);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    return true;
}

} // namespace

FrequencyDomainStatus assemble_native_magnetic_a_qq(
    const FullmagFemModalLinearizationDescriptor &descriptor,
    mfem::FiniteElementSpace *scalar_space,
    const std::uint8_t *magnetic_element_mask,
    std::uint64_t magnetic_element_count,
    PoissonAirboxSharedDomainCsrMatrix *out_a_qq,
    char error_message[256],
    const FullmagFemModalExchangeMaterialView *exchange_material_view,
    const TangentFrameNode *accepted_tangent_frames,
    std::uint64_t accepted_tangent_frame_count,
    double accepted_max_transverse_field_a_per_m,
    const FullmagFemModalMtjExtensionV1 *mtj_extension) noexcept
{
    if (out_a_qq != nullptr) {
        *out_a_qq = PoissonAirboxSharedDomainCsrMatrix{};
    }
    copy_error(error_message, "");
    try {
        if (out_a_qq == nullptr || scalar_space == nullptr ||
            scalar_space->GetMesh() == nullptr || magnetic_element_mask == nullptr ||
            magnetic_element_count !=
                static_cast<std::uint64_t>(scalar_space->GetMesh()->GetNE())) {
            copy_error(error_message,
                       "native magnetic A_qq producer requires one MFEM mesh and element mask");
            return FrequencyDomainStatus::validation_error;
        }
        const std::uint64_t node_count =
            static_cast<std::uint64_t>(scalar_space->GetVSize());
        if (node_count > std::numeric_limits<std::uint64_t>::max() / 2u ||
            node_count > static_cast<std::uint64_t>(std::numeric_limits<std::uint32_t>::max() / 2u)) {
            copy_error(error_message,
                       "native magnetic A_qq mesh exceeds the CSR index range");
            return FrequencyDomainStatus::validation_error;
        }
        if (validate_linearization_descriptor_common(
                descriptor, node_count, error_message) != FrequencyDomainStatus::ok) {
            return FrequencyDomainStatus::validation_error;
        }
        const std::uint32_t known_terms =
            FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_KNOWN_TERMS;
        if (descriptor.abi_version !=
                FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION ||
            descriptor.struct_size < sizeof(FullmagFemModalLinearizationDescriptor) ||
            descriptor.node_count != node_count ||
            descriptor.tangent_dof_count != 2u * node_count ||
            (descriptor.term_presence_mask & ~known_terms) != 0u ||
            (descriptor.term_presence_mask & known_terms) == 0u ||
            descriptor.tangent_frame_xyz == nullptr ||
            descriptor.tangent_frame_xyz_count != 6u * node_count ||
            descriptor.equilibrium_m0_xyz == nullptr ||
            descriptor.equilibrium_m0_xyz_count != 3u * node_count ||
            descriptor.effective_field_h_eff0_xyz == nullptr ||
            descriptor.effective_field_h_eff0_xyz_count != 3u * node_count) {
            copy_error(error_message,
                       "native magnetic A_qq descriptor has incomplete dimensions or terms");
            return FrequencyDomainStatus::validation_error;
        }
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI) != 0u) {
            copy_error(error_message,
                       "native magnetic A_qq producer does not yet certify DMI weak forms");
            return FrequencyDomainStatus::unavailable;
        }
        if (mtj_extension != nullptr) {
            char mtj_error[256]{};
            const FrequencyDomainStatus mtj_status =
                fullmag::fem::frequency_domain::validate_modal_mtj_extension_v1(
                    *mtj_extension,
                    descriptor.term_presence_mask,
                    node_count,
                    magnetic_element_count,
                    mtj_error);
            if (mtj_status != FrequencyDomainStatus::ok) {
                copy_error(error_message, mtj_error);
                return mtj_status;
            }
        } else if ((descriptor.term_presence_mask &
                    FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS) != 0u) {
            copy_error(error_message,
                       "native magnetic A_qq MTJ surface term requires FullmagFemModalMtjExtensionV1");
            return FrequencyDomainStatus::validation_error;
        }
        const double *dg0_ms = (mtj_extension != nullptr && mtj_extension->dg0_materials != nullptr)
            ? mtj_extension->dg0_materials->ms_per_element_a_per_m
            : nullptr;
        const double *dg0_a_ex = (mtj_extension != nullptr && mtj_extension->dg0_materials != nullptr)
            ? mtj_extension->dg0_materials->a_ex_per_element_j_per_m
            : nullptr;
        const bool has_uniaxial =
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY) != 0u;
        double unit_anisotropy_axis[3] = {0.0, 0.0, 0.0};
        double anisotropy_field = 0.0;
        if (has_uniaxial) {
            if (node_count == 0u || descriptor.uniaxial_anisotropy_field_count != 1u) {
                copy_error(error_message,
                           "native magnetic A_qq requires one constant uniaxial field coefficient");
                return FrequencyDomainStatus::unavailable;
            }
            anisotropy_field = descriptor.uniaxial_anisotropy_field_a_per_m[0];
            for (std::uint64_t node = 0; node < node_count; ++node) {
                const double *axis = &descriptor.uniaxial_axis_xyz[3u * node];
                const double norm = std::hypot(std::hypot(axis[0], axis[1]), axis[2]);
                if (!finite_positive(norm)) {
                    copy_error(error_message,
                               "native magnetic A_qq uniaxial axis must be finite and non-zero");
                    return FrequencyDomainStatus::validation_error;
                }
                double normalized[3] = {axis[0] / norm, axis[1] / norm, axis[2] / norm};
                if (node == 0u) {
                    std::copy(normalized, normalized + 3, unit_anisotropy_axis);
                } else {
                    // u and -u define the same rank-one energy Hessian.
                    const double sign = dot3(normalized, unit_anisotropy_axis) >= 0.0 ? 1.0 : -1.0;
                    for (int component = 0; component < 3; ++component) {
                        if (std::abs(normalized[component] - sign * unit_anisotropy_axis[component]) > 1.0e-12) {
                            copy_error(error_message,
                                       "native magnetic A_qq does not yet certify spatial uniaxial axes");
                            return FrequencyDomainStatus::unavailable;
                        }
                    }
                }
            }
        }
        const bool has_exchange_material_view = exchange_material_view != nullptr;
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u &&
            !has_exchange_material_view &&
            dg0_a_ex == nullptr &&
            (descriptor.exchange_edges == nullptr || descriptor.exchange_edge_count == 0u)) {
            copy_error(error_message,
                       "native magnetic A_qq exchange term requires exchange edges or DG0 A_ex");
            return FrequencyDomainStatus::validation_error;
        }
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u &&
            has_exchange_material_view &&
            (descriptor.exchange_edges != nullptr || descriptor.exchange_edge_count != 0u)) {
            copy_error(error_message,
                       "native magnetic A_qq exchange material view forbids graph endpoints");
            return FrequencyDomainStatus::validation_error;
        }
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) == 0u &&
            (descriptor.exchange_edges != nullptr || descriptor.exchange_edge_count != 0u ||
             has_exchange_material_view)) {
            copy_error(error_message,
                       "native magnetic A_qq descriptor carries unadvertised exchange edges");
            return FrequencyDomainStatus::validation_error;
        }
        if (has_exchange_material_view &&
            (exchange_material_view->abi_version !=
                 FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION ||
             exchange_material_view->struct_size < sizeof(FullmagFemModalExchangeMaterialView) ||
             exchange_material_view->reserved0 != 0u || exchange_material_view->reserved1 != 0u ||
             exchange_material_view->schema_version == nullptr ||
             std::strcmp(exchange_material_view->schema_version,
                         FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA) != 0 ||
             exchange_material_view->material_kind != FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX ||
             !finite_positive(exchange_material_view->exchange_stiffness_j_per_m))) {
            copy_error(error_message,
                       "native magnetic A_qq exchange material view is invalid");
            return FrequencyDomainStatus::validation_error;
        }
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG) != 0u &&
            (descriptor.demag_provider_signature == nullptr ||
             descriptor.demag_provider_signature[0] == '\0' ||
             descriptor.operator_input_digest == nullptr ||
             descriptor.operator_input_digest[0] == '\0')) {
            copy_error(error_message,
                       "native magnetic A_qq demag term requires a provider signature and operator input digest");
            return FrequencyDomainStatus::validation_error;
        }
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG) != 0u &&
            std::strcmp(descriptor.demag_provider_signature,
                        descriptor.operator_input_digest) != 0) {
            copy_error(error_message,
                       "native magnetic A_qq demag provider signature does not bind the operator input digest");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t element = 0; element < magnetic_element_count; ++element) {
            if (magnetic_element_mask[element] > 1u) {
                copy_error(error_message,
                           "native magnetic A_qq element mask must contain only zero or one");
                return FrequencyDomainStatus::validation_error;
            }
        }
        mfem::Mesh *mesh = scalar_space->GetMesh();
        std::vector<std::uint8_t> magnetic_node_mask(
            static_cast<std::size_t>(node_count), 0u);
        for (int element = 0; element < mesh->GetNE(); ++element) {
            if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                continue;
            }
            mfem::Array<int> dofs;
            scalar_space->GetElementDofs(element, dofs);
            for (int local = 0; local < dofs.Size(); ++local) {
                const std::uint64_t node = static_cast<std::uint64_t>(
                    dofs[local] >= 0 ? dofs[local] : -1 - dofs[local]);
                if (node >= node_count) {
                    copy_error(error_message,
                               "native magnetic A_qq MFEM element has an out-of-range node");
                    return FrequencyDomainStatus::validation_error;
                }
                magnetic_node_mask[static_cast<std::size_t>(node)] = 1u;
            }
        }

        const auto finite_vector = [](const double *values, std::uint64_t count) {
            if (values == nullptr) {
                return false;
            }
            for (std::uint64_t index = 0; index < count; ++index) {
                if (!std::isfinite(values[index])) {
                    return false;
                }
            }
            return true;
        };
        if (!finite_vector(descriptor.tangent_frame_xyz, 6u * node_count) ||
            !finite_vector(descriptor.equilibrium_m0_xyz, 3u * node_count) ||
            !finite_vector(descriptor.effective_field_h_eff0_xyz, 3u * node_count)) {
            copy_error(error_message,
                       "native magnetic A_qq descriptor contains non-finite state data");
            return FrequencyDomainStatus::validation_error;
        }
        if (descriptor.saturation_magnetisation_a_per_m != nullptr) {
            if (descriptor.saturation_magnetisation_count != node_count ||
                !finite_vector(descriptor.saturation_magnetisation_a_per_m, node_count)) {
                copy_error(error_message,
                           "native magnetic A_qq saturation magnetisation cardinality is invalid");
                return FrequencyDomainStatus::validation_error;
            }
            for (std::uint64_t node = 0; node < node_count; ++node) {
                if (!finite_positive(descriptor.saturation_magnetisation_a_per_m[node])) {
                    copy_error(error_message,
                               "native magnetic A_qq saturation magnetisation must be positive");
                    return FrequencyDomainStatus::validation_error;
                }
            }
        } else if (!finite_positive(descriptor.uniform_saturation_magnetisation_a_per_m)) {
            copy_error(error_message,
                       "native magnetic A_qq requires a positive uniform saturation magnetisation");
            return FrequencyDomainStatus::validation_error;
        }

        const TangentFrameNode *tangent_frames = accepted_tangent_frames;
        if (tangent_frames == nullptr) {
            copy_error(error_message,
                       "native magnetic A_qq requires one accepted tangent-frame buffer");
            return FrequencyDomainStatus::validation_error;
        }
        if (accepted_tangent_frame_count != node_count) {
            copy_error(error_message,
                       "native magnetic A_qq accepted tangent frame cardinality mismatch");
            return FrequencyDomainStatus::validation_error;
        } else if (!validate_tangent_frame_buffer(
                       tangent_frames, accepted_tangent_frame_count, error_message)) {
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t node = 0u; node < node_count; ++node) {
            const TangentFrameNode &frame = tangent_frames[static_cast<std::size_t>(node)];
            for (int axis = 0; axis < 3; ++axis) {
                if (frame.m[axis] != descriptor.equilibrium_m0_xyz[3u * node + axis] ||
                    frame.e1[axis] != descriptor.tangent_frame_xyz[6u * node + axis] ||
                    frame.e2[axis] != descriptor.tangent_frame_xyz[6u * node + 3u + axis]) {
                    copy_error(error_message,
                               "linearization_descriptor_frame_source_mismatch");
                    return FrequencyDomainStatus::validation_error;
                }
            }
        }

        const std::uint64_t full_q_count = 2u * node_count;
        SparseAccumulator assembled(full_q_count, full_q_count);
        const double mu0 = fullmag::fem::kMu0;
        const auto node_ms = [&](std::uint64_t node) {
            return descriptor.saturation_magnetisation_a_per_m != nullptr
                ? descriptor.saturation_magnetisation_a_per_m[node]
                : descriptor.uniform_saturation_magnetisation_a_per_m;
        };

        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u) {
            /*
             * exchange_edges is retained only for direct producer validation
             * tests and pre-v18 compatibility.  The public ABI-v18 importer
             * requires the append-only scalar material view.  When this
             * validation-only carrier is present, it supplies one A_ex scalar;
             * its node endpoints are validated as a trusted magnetic-node
             * view but never select a graph edge or a matrix entry.  The actual
             * operator is the P1 weak form on this native MFEM mesh and
             * quadrature:
             *
             *   K[(i,c),(j,d)] += 2 A_ex
             *       (e_c(i) . e_d(j)) (grad N_i . grad N_j) w_K.
             *
             * The geometry-aware positive-weight policy is intentional:
             * prism6 P1 shape gradients are linear on the reference prism,
             * so their dot products are quadratic and order one would create
             * hourglass null modes.  MFEM order 4 is positive for prism6,
             * while the MFEM 4.7 order-4 tet rule contains a negative point
             * and is therefore not used by this exchange path; tet4 uses
             * order 5.  Newer MFEM releases may provide positive simplex
             * order4, but the explicit tet5 policy remains stable.
             * The same selected rule is used by the mixed field/coupling
             * blocks below; A_ex is not rescaled to hide quadrature error.
             *
             * Keeping this carrier interpretation explicit prevents a
             * runner-owned graph Laplacian from becoming production physics.
             */
            const double exchange_stiffness = has_exchange_material_view
                ? exchange_material_view->exchange_stiffness_j_per_m
                : (descriptor.exchange_edge_count > 0u ? descriptor.exchange_edges[0].stiffness : 0.0);
            if (dg0_a_ex == nullptr && !finite_positive(exchange_stiffness)) {
                copy_error(error_message,
                           "native magnetic A_qq exchange material stiffness must be positive");
                return FrequencyDomainStatus::validation_error;
            }
            std::set<std::pair<std::uint64_t, std::uint64_t>> seen_edges;
            for (std::uint64_t edge_index = 0;
                 !has_exchange_material_view && dg0_a_ex == nullptr &&
                 edge_index < descriptor.exchange_edge_count;
                 ++edge_index) {
                const auto &edge = descriptor.exchange_edges[edge_index];
                if (!finite_positive(edge.stiffness) ||
                    edge.stiffness != exchange_stiffness) {
                    copy_error(error_message,
                               "native magnetic A_qq exchange material view must be homogeneous");
                    return FrequencyDomainStatus::validation_error;
                }
                if (edge.node_i >= node_count || edge.node_j >= node_count ||
                    edge.node_i == edge.node_j) {
                    copy_error(error_message,
                               "native magnetic A_qq exchange material view has invalid endpoints");
                    return FrequencyDomainStatus::validation_error;
                }
                if (magnetic_node_mask[static_cast<std::size_t>(edge.node_i)] == 0u ||
                    magnetic_node_mask[static_cast<std::size_t>(edge.node_j)] == 0u) {
                    copy_error(error_message,
                               "native magnetic A_qq exchange material view endpoints must belong to the magnetic node set");
                    return FrequencyDomainStatus::validation_error;
                }
                const auto canonical_edge = std::minmax(edge.node_i, edge.node_j);
                if (!seen_edges.emplace(canonical_edge.first, canonical_edge.second).second) {
                    copy_error(error_message,
                               "native magnetic A_qq exchange material view contains duplicate endpoints");
                    return FrequencyDomainStatus::validation_error;
                }
            }

            mfem::Mesh *exchange_mesh = scalar_space->GetMesh();
            for (int element = 0; element < exchange_mesh->GetNE(); ++element) {
                if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                    continue;
                }
                const double elem_exchange_stiffness = dg0_a_ex != nullptr
                    ? dg0_a_ex[static_cast<std::size_t>(element)]
                    : exchange_stiffness;
                if (!finite_positive(elem_exchange_stiffness)) {
                    copy_error(error_message,
                               "native magnetic A_qq DG0 A_ex must be positive on magnetic elements");
                    return FrequencyDomainStatus::validation_error;
                }
                mfem::Array<int> dofs;
                scalar_space->GetElementDofs(element, dofs);
                const mfem::FiniteElement *finite_element = scalar_space->GetFE(element);
                const bool supported_p1_geometry = finite_element != nullptr &&
                    ((finite_element->GetGeomType() == mfem::Geometry::TETRAHEDRON &&
                      dofs.Size() == 4) ||
                     (finite_element->GetGeomType() == mfem::Geometry::PRISM &&
                      dofs.Size() == 6));
                if (finite_element == nullptr ||
                    finite_element->GetOrder() != 1 || !supported_p1_geometry) {
                    copy_error(error_message,
                               "native magnetic A_qq exchange supports only P1 tet4 or prism6 elements");
                    return FrequencyDomainStatus::unavailable;
                }
                mfem::ElementTransformation *transformation =
                    exchange_mesh->GetElementTransformation(element);
                const mfem::IntegrationRule &rule =
                    frequency_domain_p1_quadrature(*finite_element);
                for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
                    const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
                    transformation->SetIntPoint(&point);
                    const double weight = transformation->Weight() * point.weight;
                    if (!finite_positive(weight)) {
                        copy_error(error_message,
                                   "native magnetic A_qq exchange quadrature has non-positive weight");
                        return FrequencyDomainStatus::operator_error;
                    }
                    mfem::DenseMatrix physical_dshape(dofs.Size(), 3);
                    finite_element->CalcPhysDShape(*transformation, physical_dshape);
                    for (int local_row = 0; local_row < dofs.Size(); ++local_row) {
                        const std::uint64_t row_node = static_cast<std::uint64_t>(
                            dofs[local_row] >= 0 ? dofs[local_row] : -1 - dofs[local_row]);
                        const double row_sign = dofs[local_row] >= 0 ? 1.0 : -1.0;
                        if (row_node >= node_count ||
                            magnetic_node_mask[static_cast<std::size_t>(row_node)] == 0u) {
                            copy_error(error_message,
                                       "native magnetic A_qq exchange element has a non-magnetic node");
                            return FrequencyDomainStatus::validation_error;
                        }
                        for (int local_column = 0; local_column < dofs.Size(); ++local_column) {
                            const std::uint64_t column_node = static_cast<std::uint64_t>(
                                dofs[local_column] >= 0 ? dofs[local_column] : -1 - dofs[local_column]);
                            const double column_sign = dofs[local_column] >= 0 ? 1.0 : -1.0;
                            if (column_node >= node_count ||
                                magnetic_node_mask[static_cast<std::size_t>(column_node)] == 0u) {
                                copy_error(error_message,
                                           "native magnetic A_qq exchange element has a non-magnetic node");
                                return FrequencyDomainStatus::validation_error;
                            }
                            double gradient_dot = 0.0;
                            for (int axis = 0; axis < 3; ++axis) {
                                const double row_gradient = physical_dshape(local_row, axis);
                                const double column_gradient = physical_dshape(local_column, axis);
                                if (!std::isfinite(row_gradient) || !std::isfinite(column_gradient)) {
                                    copy_error(error_message,
                                               "native magnetic A_qq exchange gradient is non-finite");
                                    return FrequencyDomainStatus::operator_error;
                                }
                                gradient_dot += row_gradient * column_gradient;
                            }
                            const TangentFrameNode &row_frame =
                                tangent_frames[static_cast<std::size_t>(row_node)];
                            const TangentFrameNode &column_frame =
                                tangent_frames[static_cast<std::size_t>(column_node)];
                            const double *row_tangent[2] = {row_frame.e1, row_frame.e2};
                            const double *column_tangent[2] = {column_frame.e1, column_frame.e2};
                            const double coefficient =
                                row_sign * column_sign * 2.0 * elem_exchange_stiffness *
                                gradient_dot * weight;
                            for (std::uint32_t row_component = 0; row_component < 2u;
                                 ++row_component) {
                                for (std::uint32_t column_component = 0;
                                     column_component < 2u; ++column_component) {
                                    assembled.add(
                                        2u * row_node + row_component,
                                        2u * column_node + column_component,
                                        coefficient *
                                            dot3(row_tangent[row_component],
                                                 column_tangent[column_component]));
                                }
                            }
                        }
                    }
                }
            }
        }

        const bool has_stt_terms =
            mtj_extension != nullptr &&
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT) != 0u;
        const bool needs_field_or_ani =
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD) != 0u ||
            has_uniaxial;
        const std::uint32_t static_surface_mask =
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY;
        const bool has_static_surface_terms =
            mtj_extension != nullptr &&
            (descriptor.term_presence_mask & static_surface_mask) != 0u;
        const bool has_mtj_surface_terms =
            mtj_extension != nullptr &&
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS) != 0u;
        const bool use_lumped_mass =
            mtj_extension != nullptr &&
            (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS) != 0u;
        if (has_mtj_surface_terms && !use_lumped_mass) {
            copy_error(error_message,
                       "native magnetic A_qq MTJ surface terms require FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS");
            return FrequencyDomainStatus::validation_error;
        }
        std::vector<double> ms_node_weight(static_cast<std::size_t>(node_count), 0.0);
        if (needs_field_or_ani || has_mtj_surface_terms) {
            for (int element = 0; element < mesh->GetNE(); ++element) {
                if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                    continue;
                }
                const double elem_dg0_ms = dg0_ms != nullptr
                    ? dg0_ms[static_cast<std::size_t>(element)]
                    : 0.0;
                if (dg0_ms != nullptr && !finite_positive(elem_dg0_ms)) {
                    copy_error(error_message,
                               "native magnetic A_qq DG0 Ms must be positive on magnetic elements");
                    return FrequencyDomainStatus::validation_error;
                }
                mfem::Array<int> dofs;
                scalar_space->GetElementDofs(element, dofs);
                const mfem::FiniteElement *finite_element = scalar_space->GetFE(element);
                mfem::ElementTransformation *transformation = mesh->GetElementTransformation(element);
                const mfem::IntegrationRule &rule =
                    frequency_domain_p1_quadrature(*finite_element);
                mfem::Vector shape(dofs.Size());
                for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
                    const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
                    transformation->SetIntPoint(&point);
                    finite_element->CalcShape(point, shape);
                    const double weight = transformation->Weight() * point.weight;
                    if (!finite_positive(weight)) {
                        copy_error(error_message,
                                   "native magnetic A_qq field quadrature has non-positive weight");
                        return FrequencyDomainStatus::operator_error;
                    }
                    for (int local = 0; local < dofs.Size(); ++local) {
                        const std::uint64_t node = static_cast<std::uint64_t>(
                            dofs[local] >= 0 ? dofs[local] : -1 - dofs[local]);
                        const double ms_w = dg0_ms != nullptr ? elem_dg0_ms : node_ms(node);
                        if (!finite_positive(ms_w)) {
                            copy_error(error_message,
                                       "native magnetic A_qq nodal Ms must be positive");
                            return FrequencyDomainStatus::validation_error;
                        }
                        ms_node_weight[static_cast<std::size_t>(node)] +=
                            shape[local] * ms_w * weight;
                    }
                }
            }
        }

        std::vector<double> h_stt0_xyz;
        if (has_stt_terms) {
            h_stt0_xyz.assign(3u * static_cast<std::size_t>(node_count), 0.0);
            std::vector<double> f_stt0_xyz(3u * static_cast<std::size_t>(node_count), 0.0);
            const bool fl_enabled =
                (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT) != 0u;
            const bool dl_enabled =
                (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT) != 0u;
            std::string stt_error;
            for (std::uint64_t i = 0u; i < mtj_extension->stt_facet_pair_count; ++i) {
                const auto &facet = mtj_extension->stt_facet_pairs[i];
                const double tau_fl = fl_enabled ? facet.tau_fl_j_per_m2 : 0.0;
                const double tau_dl = dl_enabled ? facet.tau_dl_j_per_m2 : 0.0;
                if (tau_fl == 0.0 && tau_dl == 0.0) {
                    continue;
                }
                const bool fl_act = facet.fl_active != 0u;
                const bool rl_act = facet.rl_active != 0u;
                const bool fl_recv = facet.fl_receives_torque != 0u;
                const bool rl_recv = facet.rl_receives_torque != 0u;
                if ((fl_act && [&]() {
                        for (int a = 0; a < 3; ++a) {
                            if (facet.fl_nodes[a] >= node_count) return true;
                        }
                        return false;
                    }()) ||
                    (rl_act && [&]() {
                        for (int a = 0; a < 3; ++a) {
                            if (facet.rl_nodes[a] >= node_count) return true;
                        }
                        return false;
                    }())) {
                    copy_error(error_message,
                               "MTJ STT surface facet node is out of range for equilibrium check");
                    return FrequencyDomainStatus::validation_error;
                }
                std::uint32_t rl_paired[3]{};
                double area = 0.0;
                if (fl_act && rl_act) {
                    if (!match_tri3_pair_nodes(
                            *mesh, facet.fl_nodes, facet.rl_nodes, facet.area_m2,
                            rl_paired, &area, stt_error)) {
                        copy_error(error_message, stt_error.c_str());
                        return FrequencyDomainStatus::validation_error;
                    }
                } else {
                    const std::uint32_t *active_nodes = fl_act ? facet.fl_nodes : facet.rl_nodes;
                    double coords[3][3]{};
                    if (!compute_tri3_area(*mesh, active_nodes, coords, &area, stt_error)) {
                        copy_error(error_message, stt_error.c_str());
                        return FrequencyDomainStatus::validation_error;
                    }
                    if (facet.area_m2 > 0.0) {
                        if (std::abs(facet.area_m2 - area) > 0.1 * std::max(facet.area_m2, area)) {
                            copy_error(error_message,
                                       "MTJ STT single-sided facet area diverges from geometric tri3 area");
                            return FrequencyDomainStatus::validation_error;
                        }
                        area = facet.area_m2;
                    }
                }
                const std::uint32_t *rl_nodes_use = fl_act ? rl_paired : facet.rl_nodes;
                for (int p = 0; p < 6; ++p) {
                    const double *shape = kDunavant6Coords[p];
                    const double w_p = area * kDunavant6Weights[p];
                    double m10[3]{};
                    double m20[3]{};
                    if (fl_act) {
                        if (!interpolate_tri3_m0_raw(
                                descriptor, tangent_frames, facet.fl_nodes, shape, m10, stt_error)) {
                            copy_error(error_message, stt_error.c_str());
                            return FrequencyDomainStatus::validation_error;
                        }
                    } else if (!normalize3(facet.fl_equilibrium_m0_xyz, m10)) {
                        copy_error(error_message,
                                   "MTJ STT fixed free-layer polarization is zero or non-finite");
                        return FrequencyDomainStatus::validation_error;
                    }
                    if (rl_act) {
                        if (!interpolate_tri3_m0_raw(
                                descriptor, tangent_frames, rl_nodes_use, shape, m20, stt_error)) {
                            copy_error(error_message, stt_error.c_str());
                            return FrequencyDomainStatus::validation_error;
                        }
                    } else if (!normalize3(facet.rl_equilibrium_m0_xyz, m20)) {
                        copy_error(error_message,
                                   "MTJ STT fixed reference polarization is zero or non-finite");
                        return FrequencyDomainStatus::validation_error;
                    }
                    double m1_x_m2[3]{};
                    cross3(m10, m20, m1_x_m2);
                    double m2_x_m1[3]{};
                    cross3(m20, m10, m2_x_m1);
                    if (fl_recv) {
                        for (int a = 0; a < 3; ++a) {
                            const std::uint64_t node = static_cast<std::uint64_t>(facet.fl_nodes[a]);
                            for (int axis = 0; axis < 3; ++axis) {
                                f_stt0_xyz[3u * node + static_cast<std::size_t>(axis)] +=
                                    w_p * shape[a] * (-tau_fl * m20[axis] - tau_dl * m1_x_m2[axis]);
                            }
                        }
                    }
                    if (rl_recv) {
                        for (int a = 0; a < 3; ++a) {
                            const std::uint64_t node = static_cast<std::uint64_t>(rl_nodes_use[a]);
                            for (int axis = 0; axis < 3; ++axis) {
                                f_stt0_xyz[3u * node + static_cast<std::size_t>(axis)] +=
                                    w_p * shape[a] * (-tau_fl * m10[axis] + tau_dl * m2_x_m1[axis]);
                            }
                        }
                    }
                }
            }
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                    continue;
                }
                const double w_ms = ms_node_weight[static_cast<std::size_t>(node)];
                if (!(w_ms > 0.0)) {
                    continue;
                }
                for (int axis = 0; axis < 3; ++axis) {
                    h_stt0_xyz[3u * node + static_cast<std::size_t>(axis)] =
                        f_stt0_xyz[3u * node + static_cast<std::size_t>(axis)] / (mu0 * w_ms);
                }
            }
        }

        const bool add_static_surface_to_h_total0 =
            has_static_surface_terms &&
            (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE) != 0u;
        std::vector<double> h_surf0_xyz;
        if (add_static_surface_to_h_total0) {
            std::vector<double> f_surf0_xyz(static_cast<std::size_t>(3u * node_count), 0.0);
            std::string surf_err;
            const auto &ext = *mtj_extension;
            const auto valid_surface_tri = [&](const std::uint32_t nodes[3]) -> bool {
                for (int k = 0; k < 3; ++k) {
                    if (nodes[k] >= node_count ||
                        magnetic_node_mask[static_cast<std::size_t>(nodes[k])] == 0u) {
                        return false;
                    }
                }
                return true;
            };
            if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE) != 0u) {
                for (std::uint64_t i = 0u; i < ext.rkky_facet_pair_count; ++i) {
                    const auto &pair = ext.rkky_facet_pairs[i];
                    if (pair.j1_j_per_m2 == 0.0 && pair.j2_j_per_m2 == 0.0) {
                        continue;
                    }
                    if (!valid_surface_tri(pair.minus_nodes) ||
                        !valid_surface_tri(pair.plus_nodes)) {
                        copy_error(error_message,
                                   "MTJ RKKY surface facet node is outside the magnetic domain");
                        return FrequencyDomainStatus::validation_error;
                    }
                    std::uint32_t plus_paired[3]{};
                    double area = 0.0;
                    if (!match_tri3_pair_nodes(
                            *mesh, pair.minus_nodes, pair.plus_nodes, pair.area_m2,
                            plus_paired, &area, surf_err)) {
                        copy_error(error_message, surf_err.c_str());
                        return FrequencyDomainStatus::validation_error;
                    }
                    for (int p = 0; p < 6; ++p) {
                        const double *shape = kDunavant6Coords[p];
                        const double w_p = area * kDunavant6Weights[p];
                        double m10[3]{};
                        double m20[3]{};
                        if (!interpolate_tri3_m0_raw(
                                descriptor, accepted_tangent_frames, pair.minus_nodes, shape, m10, surf_err) ||
                            !interpolate_tri3_m0_raw(
                                descriptor, accepted_tangent_frames, plus_paired, shape, m20, surf_err)) {
                            copy_error(error_message, surf_err.c_str());
                            return FrequencyDomainStatus::validation_error;
                        }
                        const double c0 = dot3(m10, m20);
                        const double j_eff = pair.j1_j_per_m2 + 2.0 * pair.j2_j_per_m2 * c0;
                        for (int a = 0; a < 3; ++a) {
                            const double coeff = w_p * shape[a] * j_eff;
                            for (int axis = 0; axis < 3; ++axis) {
                                f_surf0_xyz[3u * pair.minus_nodes[a] + static_cast<std::size_t>(axis)] +=
                                    coeff * m20[axis];
                                f_surf0_xyz[3u * plus_paired[a] + static_cast<std::size_t>(axis)] +=
                                    coeff * m10[axis];
                            }
                        }
                    }
                }
            }
            if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS) != 0u) {
                for (std::uint64_t i = 0u; i < ext.exchange_bias_facet_count; ++i) {
                    const auto &facet = ext.exchange_bias_facets[i];
                    if (facet.j_eb_j_per_m2 == 0.0 && facet.k_rot_j_per_m2 == 0.0) {
                        continue;
                    }
                    if (!valid_surface_tri(facet.nodes)) {
                        copy_error(error_message,
                                   "MTJ exchange bias surface facet node is outside the magnetic domain");
                        return FrequencyDomainStatus::validation_error;
                    }
                    double coords[3][3]{};
                    double area = 0.0;
                    if (!compute_tri3_area(*mesh, facet.nodes, coords, &area, surf_err)) {
                        copy_error(error_message, surf_err.c_str());
                        return FrequencyDomainStatus::validation_error;
                    }
                    if (facet.area_m2 > 0.0) {
                        if (std::abs(facet.area_m2 - area) > 0.1 * std::max(facet.area_m2, area)) {
                            copy_error(error_message, "MTJ EB tri3 supplied area diverges from geometric tri3 area");
                            return FrequencyDomainStatus::validation_error;
                        }
                        area = facet.area_m2;
                    }
                    double u_eb[3]{};
                    if (!normalize3(facet.u_eb_xyz, u_eb)) {
                        copy_error(error_message, "MTJ EB direction vector is zero or non-finite");
                        return FrequencyDomainStatus::validation_error;
                    }
                    for (int p = 0; p < 6; ++p) {
                        const double *shape = kDunavant6Coords[p];
                        const double w_p = area * kDunavant6Weights[p];
                        double m0[3]{};
                        if (!interpolate_tri3_m0_raw(
                                descriptor, accepted_tangent_frames, facet.nodes, shape, m0, surf_err)) {
                            copy_error(error_message, surf_err.c_str());
                            return FrequencyDomainStatus::validation_error;
                        }
                        const double mu = dot3(m0, u_eb);
                        const double j_eff = facet.j_eb_j_per_m2 + 2.0 * facet.k_rot_j_per_m2 * mu;
                        for (int a = 0; a < 3; ++a) {
                            const double coeff = w_p * shape[a] * j_eff;
                            for (int axis = 0; axis < 3; ++axis) {
                                f_surf0_xyz[3u * facet.nodes[a] + static_cast<std::size_t>(axis)] +=
                                    coeff * u_eb[axis];
                            }
                        }
                    }
                }
            }
            if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY) != 0u) {
                for (std::uint64_t i = 0u; i < ext.ipma_vcma_facet_count; ++i) {
                    const auto &facet = ext.ipma_vcma_facets[i];
                    const double vcma_shift = (facet.xi_vcma_j_per_v_m != 0.0 && facet.delta_phi0_v != 0.0)
                        ? (facet.xi_vcma_j_per_v_m * facet.delta_phi0_v / facet.t_barrier_m)
                        : 0.0;
                    const double ks_eff = facet.ks0_j_per_m2 + vcma_shift;
                    if (ks_eff == 0.0) {
                        continue;
                    }
                    if (!valid_surface_tri(facet.nodes)) {
                        copy_error(error_message,
                                   "MTJ iPMA/VCMA surface facet node is outside the magnetic domain");
                        return FrequencyDomainStatus::validation_error;
                    }
                    double coords[3][3]{};
                    double area = 0.0;
                    if (!compute_tri3_area(*mesh, facet.nodes, coords, &area, surf_err)) {
                        copy_error(error_message, surf_err.c_str());
                        return FrequencyDomainStatus::validation_error;
                    }
                    if (facet.area_m2 > 0.0) {
                        if (std::abs(facet.area_m2 - area) > 0.1 * std::max(facet.area_m2, area)) {
                            copy_error(error_message, "MTJ iPMA/VCMA tri3 supplied area diverges from geometric tri3 area");
                            return FrequencyDomainStatus::validation_error;
                        }
                        area = facet.area_m2;
                    }
                    double n_hat[3]{};
                    if (!normalize3(facet.n_hat_xyz, n_hat)) {
                        copy_error(error_message, "MTJ iPMA/VCMA normal vector is zero or non-finite");
                        return FrequencyDomainStatus::validation_error;
                    }
                    for (int p = 0; p < 6; ++p) {
                        const double *shape = kDunavant6Coords[p];
                        const double w_p = area * kDunavant6Weights[p];
                        double m0[3]{};
                        if (!interpolate_tri3_m0_raw(
                                descriptor, accepted_tangent_frames, facet.nodes, shape, m0, surf_err)) {
                            copy_error(error_message, surf_err.c_str());
                            return FrequencyDomainStatus::validation_error;
                        }
                        const double mn = dot3(m0, n_hat);
                        for (int a = 0; a < 3; ++a) {
                            const double coeff = w_p * shape[a] * 2.0 * ks_eff * mn;
                            for (int axis = 0; axis < 3; ++axis) {
                                f_surf0_xyz[3u * facet.nodes[a] + static_cast<std::size_t>(axis)] +=
                                    coeff * n_hat[axis];
                            }
                        }
                    }
                }
            }
            h_surf0_xyz.assign(static_cast<std::size_t>(3u * node_count), 0.0);
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                    continue;
                }
                const double w_ms = ms_node_weight[static_cast<std::size_t>(node)];
                if (!finite_positive(w_ms)) {
                    copy_error(error_message,
                               "native magnetic A_qq MTJ static surface nodal Ms weight must be positive");
                    return FrequencyDomainStatus::operator_error;
                }
                for (int axis = 0; axis < 3; ++axis) {
                    h_surf0_xyz[3u * node + static_cast<std::size_t>(axis)] =
                        f_surf0_xyz[3u * node + static_cast<std::size_t>(axis)] / (mu0 * w_ms);
                }
            }
        }

        if (needs_field_or_ani || has_mtj_surface_terms) {
            constexpr double kStaticFieldParallelRelativeTolerance = 1.0e-8;
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                    continue;
                }
                const double *m0 = &descriptor.equilibrium_m0_xyz[3u * node];
                double h_total0[3]{};
                for (int axis = 0; axis < 3; ++axis) {
                    h_total0[axis] =
                        descriptor.effective_field_h_eff0_xyz[3u * node + axis] +
                        (add_static_surface_to_h_total0 ? h_surf0_xyz[3u * node + axis] : 0.0) +
                        (has_stt_terms ? h_stt0_xyz[3u * node + axis] : 0.0);
                }
                const double h_parallel = dot3(m0, h_total0);
                double h_transverse_squared = 0.0;
                double h_eff0_squared = 0.0;
                for (int axis = 0; axis < 3; ++axis) {
                    const double transverse = h_total0[axis] - h_parallel * m0[axis];
                    h_transverse_squared += transverse * transverse;
                    h_eff0_squared += h_total0[axis] * h_total0[axis];
                }
                const double tolerance = accepted_max_transverse_field_a_per_m >= 0.0
                    ? accepted_max_transverse_field_a_per_m
                    : kStaticFieldParallelRelativeTolerance *
                        std::max(1.0, std::sqrt(h_eff0_squared));
                if (std::sqrt(h_transverse_squared) > tolerance) {
                    copy_error(error_message,
                               "native magnetic A_qq static field exceeds the accepted equilibrium torque threshold");
                    return FrequencyDomainStatus::unavailable;
                }
            }
        }

        if (needs_field_or_ani) {
            const double *h_vol0_xyz =
                (mtj_extension != nullptr &&
                 mtj_extension->volume_only_h_eff0_xyz != nullptr)
                ? mtj_extension->volume_only_h_eff0_xyz
                : descriptor.effective_field_h_eff0_xyz;
            if (use_lumped_mass) {
                for (std::uint64_t node = 0u; node < node_count; ++node) {
                    if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                        continue;
                    }
                    const double w_ms = ms_node_weight[static_cast<std::size_t>(node)];
                    if (!finite_positive(w_ms)) {
                        copy_error(error_message,
                                   "native magnetic A_qq lumped nodal Ms weight must be positive");
                        return FrequencyDomainStatus::operator_error;
                    }
                    const TangentFrameNode &frame = tangent_frames[static_cast<std::size_t>(node)];
                    const double *tangent[2] = {frame.e1, frame.e2};
                    const double h_parallel = dot3(frame.m, &h_vol0_xyz[3u * node]);
                    const double coefficient = mu0 * w_ms;
                    for (std::uint32_t row_component = 0; row_component < 2u; ++row_component) {
                        for (std::uint32_t column_component = 0; column_component < 2u;
                             ++column_component) {
                            double entry = 0.0;
                            if (row_component == column_component) {
                                entry += coefficient * h_parallel;
                            }
                            if (has_uniaxial) {
                                entry -= coefficient * anisotropy_field *
                                    dot3(tangent[row_component], unit_anisotropy_axis) *
                                    dot3(tangent[column_component], unit_anisotropy_axis);
                            }
                            assembled.add(
                                2u * node + row_component,
                                2u * node + column_component,
                                entry);
                        }
                    }
                }
            } else {
                for (int element = 0; element < mesh->GetNE(); ++element) {
                    if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                        continue;
                    }
                    mfem::Array<int> dofs;
                    scalar_space->GetElementDofs(element, dofs);
                    const mfem::FiniteElement *finite_element = scalar_space->GetFE(element);
                    mfem::ElementTransformation *transformation = mesh->GetElementTransformation(element);
                    const mfem::IntegrationRule &rule =
                        frequency_domain_p1_quadrature(*finite_element);
                    for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
                        const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
                        transformation->SetIntPoint(&point);
                        mfem::Vector shape(dofs.Size());
                        finite_element->CalcShape(point, shape);
                        const double weight = transformation->Weight() * point.weight;
                        if (!finite_positive(weight)) {
                            copy_error(error_message,
                                       "native magnetic A_qq field quadrature has non-positive weight");
                            return FrequencyDomainStatus::operator_error;
                        }
                        const double elem_dg0_ms = dg0_ms != nullptr
                            ? dg0_ms[static_cast<std::size_t>(element)]
                            : 0.0;
                        if (dg0_ms != nullptr && !finite_positive(elem_dg0_ms)) {
                            copy_error(error_message,
                                       "native magnetic A_qq DG0 Ms must be positive on magnetic elements");
                            return FrequencyDomainStatus::validation_error;
                        }
                        double m0[3] = {0.0, 0.0, 0.0};
                        double h_eff0[3] = {0.0, 0.0, 0.0};
                        double ms = dg0_ms != nullptr ? elem_dg0_ms : 0.0;
                        for (int local = 0; local < dofs.Size(); ++local) {
                            const std::uint64_t node = static_cast<std::uint64_t>(
                                dofs[local] >= 0 ? dofs[local] : -1 - dofs[local]);
                            for (int axis = 0; axis < 3; ++axis) {
                                m0[axis] += shape[local] *
                                    descriptor.equilibrium_m0_xyz[3u * node + axis];
                                h_eff0[axis] += shape[local] *
                                    h_vol0_xyz[3u * node + axis];
                            }
                            if (dg0_ms == nullptr) {
                                ms += shape[local] * node_ms(node);
                            }
                        }
                        const double m_norm = std::sqrt(dot3(m0, m0));
                        if (!finite_positive(m_norm) || !finite_positive(ms)) {
                            copy_error(error_message,
                                       "native magnetic A_qq field quadrature is non-finite");
                            return FrequencyDomainStatus::operator_error;
                        }
                        for (int axis = 0; axis < 3; ++axis) {
                            m0[axis] /= m_norm;
                        }
                        const double h_parallel = dot3(m0, h_eff0);
                        for (int local_row = 0; local_row < dofs.Size(); ++local_row) {
                            const std::uint64_t row_node = static_cast<std::uint64_t>(
                                dofs[local_row] >= 0 ? dofs[local_row] : -1 - dofs[local_row]);
                            const double row_sign = dofs[local_row] >= 0 ? 1.0 : -1.0;
                            for (int local_column = 0; local_column < dofs.Size(); ++local_column) {
                                const std::uint64_t column_node = static_cast<std::uint64_t>(
                                    dofs[local_column] >= 0 ? dofs[local_column] : -1 - dofs[local_column]);
                                const double column_sign = dofs[local_column] >= 0 ? 1.0 : -1.0;
                                const TangentFrameNode &row_frame =
                                    tangent_frames[static_cast<std::size_t>(row_node)];
                                const TangentFrameNode &column_frame =
                                    tangent_frames[static_cast<std::size_t>(column_node)];
                                const double *row_tangent[2] = {row_frame.e1, row_frame.e2};
                                const double *column_tangent[2] = {column_frame.e1, column_frame.e2};
                                const double coefficient = row_sign * column_sign * weight *
                                    shape[local_row] * shape[local_column] * mu0 * ms;
                                for (std::uint32_t row_component = 0; row_component < 2u; ++row_component) {
                                    for (std::uint32_t column_component = 0; column_component < 2u;
                                         ++column_component) {
                                        assembled.add(
                                            2u * row_node + row_component,
                                            2u * column_node + column_component,
                                            coefficient *
                                                (h_parallel * dot3(row_tangent[row_component],
                                                                   column_tangent[column_component]) -
                                                 anisotropy_field *
                                                     dot3(row_tangent[row_component], unit_anisotropy_axis) *
                                                     dot3(column_tangent[column_component], unit_anisotropy_axis)));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if (mtj_extension != nullptr &&
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS) != 0u) {
            const auto check_surface_nodes = [&](const std::uint32_t *nodes, std::uint32_t count) -> bool {
                for (std::uint32_t idx = 0u; idx < count; ++idx) {
                    if (nodes[idx] >= node_count ||
                        magnetic_node_mask[static_cast<std::size_t>(nodes[idx])] == 0u) {
                        return false;
                    }
                }
                return true;
            };
            if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE) != 0u) {
                for (std::uint64_t i = 0u; i < mtj_extension->rkky_facet_pair_count; ++i) {
                    const auto &p = mtj_extension->rkky_facet_pairs[i];
                    if (!check_surface_nodes(p.minus_nodes, 3u) ||
                        !check_surface_nodes(p.plus_nodes, 3u)) {
                        copy_error(error_message,
                                   "MTJ RKKY surface facet node is outside the magnetic domain");
                        return FrequencyDomainStatus::validation_error;
                    }
                }
            }
            if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS) != 0u) {
                for (std::uint64_t i = 0u; i < mtj_extension->exchange_bias_facet_count; ++i) {
                    if (!check_surface_nodes(mtj_extension->exchange_bias_facets[i].nodes, 3u)) {
                        copy_error(error_message,
                                   "MTJ exchange bias surface facet node is outside the magnetic domain");
                        return FrequencyDomainStatus::validation_error;
                    }
                }
            }
            if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY) != 0u) {
                for (std::uint64_t i = 0u; i < mtj_extension->ipma_vcma_facet_count; ++i) {
                    if (!check_surface_nodes(mtj_extension->ipma_vcma_facets[i].nodes, 3u)) {
                        copy_error(error_message,
                                   "MTJ iPMA/VCMA surface facet node is outside the magnetic domain");
                        return FrequencyDomainStatus::validation_error;
                    }
                }
            }
            if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT) != 0u) {
                for (std::uint64_t i = 0u; i < mtj_extension->stt_facet_pair_count; ++i) {
                    const auto &f = mtj_extension->stt_facet_pairs[i];
                    if ((f.fl_active != 0u && !check_surface_nodes(f.fl_nodes, 3u)) ||
                        (f.rl_active != 0u && !check_surface_nodes(f.rl_nodes, 3u))) {
                        copy_error(error_message,
                                   "MTJ STT active surface facet node is outside the magnetic domain");
                        return FrequencyDomainStatus::validation_error;
                    }
                }
            }
            std::string mtj_surface_error;
            if (!assemble_mtj_surface_hessians(
                    descriptor,
                    *mtj_extension,
                    *mesh,
                    tangent_frames,
                    [&](std::uint64_t row, std::uint64_t col, double val) {
                        assembled.add(row, col, val);
                    },
                    mtj_surface_error)) {
                copy_error(error_message, mtj_surface_error.c_str());
                return FrequencyDomainStatus::validation_error;
            }
        }

        assembled.finish(*out_a_qq);
        return FrequencyDomainStatus::ok;
    } catch (const std::exception &exception) {
        copy_error(error_message, exception.what());
    } catch (...) {
        copy_error(error_message, "native magnetic A_qq assembly failed");
    }
    return FrequencyDomainStatus::operator_error;
}

FrequencyDomainStatus assemble_poisson_airbox_shared_domain(
    const PoissonAirboxSharedDomainAssemblyRequest &request,
    PoissonAirboxSharedDomainAssemblyResult *out_result) noexcept
{
    if (out_result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    *out_result = PoissonAirboxSharedDomainAssemblyResult{};
    out_result->status = FrequencyDomainStatus::validation_error;

    try {
        if (request.scalar_space == nullptr || request.tangent_frames == nullptr ||
            request.tangent_frame_count == 0) {
            copy_error(out_result->error_message,
                       "shared-domain assembly requires one scalar FE space and tangent frames");
            return out_result->status;
        }
        const std::uint64_t node_count =
            static_cast<std::uint64_t>(request.scalar_space->GetVSize());
        if (node_count != request.tangent_frame_count ||
            request.scalar_space->GetMesh() == nullptr ||
            request.scalar_space->GetMesh()->Dimension() != 3 ||
            request.scalar_space->GetFE(0)->GetOrder() != 1) {
            copy_error(out_result->error_message,
                       "shared-domain assembly requires a three-dimensional nodal P1 FE space");
            return out_result->status;
        }
        if (!request.equivalence_classes_complete) {
            copy_error(out_result->error_message,
                       "shared-domain assembly requires complete scalar and magnetic equivalence classes");
            return out_result->status;
        }
        std::string error;
        if (!validate_classes(
                request.scalar_reduced_node,
                node_count,
                request.scalar_reduced_node_count,
                false,
                "scalar",
                error) ||
            !validate_classes(
                request.magnetic_reduced_node,
                node_count,
                request.magnetic_reduced_node_count,
                true,
                "magnetic",
                error)) {
            copy_error(out_result->error_message, error.c_str());
            return out_result->status;
        }
        if (request.magnetic_element_mask == nullptr ||
            request.magnetic_element_count !=
                static_cast<std::uint64_t>(request.scalar_space->GetMesh()->GetNE())) {
            copy_error(out_result->error_message,
                       "shared-domain assembly requires one magnetic mask entry per mesh element");
            return out_result->status;
        }
        for (std::uint64_t element = 0; element < request.magnetic_element_count; ++element) {
            if (request.magnetic_element_mask[element] > 1u) {
                copy_error(out_result->error_message,
                           "shared-domain magnetic element mask must contain only zero or one");
                return out_result->status;
            }
        }
        if (!validate_materials(request, node_count, error) ||
            !validate_gilbert_damping(request, node_count, error) ||
            !finite_positive(request.gamma0_m_per_a_s) ||
            !finite_positive(request.mu0_T_m_A)) {
            if (error.empty()) {
                error = "shared-domain gamma0 and mu0 must be finite and positive";
            }
            copy_error(out_result->error_message, error.c_str());
            return out_result->status;
        }
        const std::uint64_t full_q_count = 2u * node_count;
        if (request.magnetic_a_qq_csr == nullptr ||
            !csr_is_valid(*request.magnetic_a_qq_csr, full_q_count)) {
            copy_error(out_result->error_message,
                       "shared-domain assembly requires a finite full magnetic A_qq CSR block");
            return out_result->status;
        }
        PoissonAirboxSharedDomainComplexCsrMatrix phase_constraint{};
        if (request.magnetic_phase_constraint != nullptr) {
            const mfem::SparseMatrix &phase_real =
                request.magnetic_phase_constraint->real();
            const mfem::SparseMatrix &phase_imag =
                request.magnetic_phase_constraint->imag();
            const std::uint64_t expected_phase_columns =
                2u * request.magnetic_reduced_node_count;
            if (phase_real.Height() != phase_imag.Height() ||
                phase_real.Width() != phase_imag.Width() ||
                phase_real.Height() != static_cast<int>(full_q_count) ||
                phase_real.Width() != static_cast<int>(expected_phase_columns)) {
                copy_error(
                    out_result->error_message,
                    "shared-domain Floquet phase constraint dimensions do not match full A_qq");
                return out_result->status;
            }
            if (!copy_mfem_complex_matrix(
                    *request.magnetic_phase_constraint,
                    phase_constraint,
                    error)) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
        }

        switch (request.boundary_kind) {
        case PoissonAirboxBoundaryKind::robin:
            if (!finite_positive(request.robin_beta) || request.robin_boundary_marker == nullptr) {
                copy_error(out_result->error_message,
                           "Robin shared-domain assembly requires beta>0 and a boundary marker");
                return out_result->status;
            }
            break;
        case PoissonAirboxBoundaryKind::dirichlet:
            if (request.robin_beta != 0.0 || request.robin_boundary_marker == nullptr) {
                copy_error(out_result->error_message,
                           "Dirichlet shared-domain assembly requires beta=0 and a boundary marker");
                return out_result->status;
            }
            break;
        case PoissonAirboxBoundaryKind::pure_neumann:
            if (request.robin_beta != 0.0 || request.robin_boundary_marker != nullptr) {
                copy_error(out_result->error_message,
                           "pure-Neumann shared-domain assembly forbids Robin data");
                return out_result->status;
            }
            break;
        default:
            copy_error(out_result->error_message, "unknown shared-domain boundary kind");
            return out_result->status;
        }

        if (request.magnetic_phase_constraint == nullptr) {
            const char *boundary_name = request.boundary_kind == PoissonAirboxBoundaryKind::dirichlet
                ? "poisson_dirichlet"
                : request.boundary_kind == PoissonAirboxBoundaryKind::robin
                    ? "poisson_robin"
                    : "pure_neumann";
            std::strncpy(
                out_result->k0_demag_probe.outer_boundary_kind,
                boundary_name,
                sizeof(out_result->k0_demag_probe.outer_boundary_kind) - 1u);
            out_result->k0_demag_probe.robin_beta = request.robin_beta;
        }

        // Build k=0 global-direction perturbations once in the same reduced
        // tangent coordinates used by the production pencil. The probe is
        // omitted for phase-reduced Floquet assembly, which has its own probe.
        if (request.magnetic_phase_constraint == nullptr) {
            PoissonAirboxK0DemagProbeAssembly &probe = out_result->k0_demag_probe;
            probe.mu0_t_m_a = request.mu0_T_m_A;
            const std::uint64_t magnetic_class_count =
                request.magnetic_reduced_node_count;
            if (magnetic_class_count == 0u ||
                magnetic_class_count >
                    static_cast<std::uint64_t>(std::numeric_limits<std::size_t>::max() / 2u)) {
                copy_error(out_result->error_message,
                           "shared-domain K0 demag probe has invalid magnetic classes");
                return out_result->status;
            }
            constexpr std::uint64_t unset_representative =
                std::numeric_limits<std::uint64_t>::max();
            std::vector<std::uint64_t> representatives(
                static_cast<std::size_t>(magnetic_class_count),
                unset_representative);
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                const std::uint32_t class_id = request.magnetic_reduced_node[node];
                if (class_id == kInactiveMagneticClass) {
                    continue;
                }
                if (class_id >= magnetic_class_count) {
                    copy_error(out_result->error_message,
                               "shared-domain K0 demag probe found an invalid magnetic class");
                    return out_result->status;
                }
                std::uint64_t &representative = representatives[class_id];
                if (representative == unset_representative) {
                    representative = node;
                }
            }
            const std::size_t q_size =
                static_cast<std::size_t>(2u * magnetic_class_count);
            probe.q_global_y.assign(q_size, 0.0);
            probe.q_global_z.assign(q_size, 0.0);
            const auto project_global_direction = [](const TangentFrameNode &frame,
                                                     const double direction[3],
                                                     double output[2]) noexcept {
                const double longitudinal = dot3(frame.m, direction);
                const double transverse[3] = {
                    direction[0] - longitudinal * frame.m[0],
                    direction[1] - longitudinal * frame.m[1],
                    direction[2] - longitudinal * frame.m[2]};
                output[0] = dot3(frame.e1, transverse);
                output[1] = dot3(frame.e2, transverse);
            };
            constexpr double global_y[3] = {0.0, 1.0, 0.0};
            constexpr double global_z[3] = {0.0, 0.0, 1.0};
            bool global_y_consistent = true;
            bool global_z_consistent = true;
            long double global_y_norm_squared = 0.0L;
            long double global_z_norm_squared = 0.0L;
            for (std::uint64_t class_id = 0u;
                 class_id < magnetic_class_count;
                 ++class_id) {
                const std::uint64_t representative = representatives[class_id];
                if (representative == unset_representative) {
                    copy_error(out_result->error_message,
                               "shared-domain K0 demag probe found a magnetic class without a representative");
                    return out_result->status;
                }
                double projected_y[2]{};
                double projected_z[2]{};
                project_global_direction(
                    request.tangent_frames[representative], global_y, projected_y);
                project_global_direction(
                    request.tangent_frames[representative], global_z, projected_z);
                const std::size_t offset = static_cast<std::size_t>(2u * class_id);
                probe.q_global_y[offset] = projected_y[0];
                probe.q_global_y[offset + 1u] = projected_y[1];
                probe.q_global_z[offset] = projected_z[0];
                probe.q_global_z[offset + 1u] = projected_z[1];
                global_y_norm_squared +=
                    static_cast<long double>(projected_y[0]) * projected_y[0] +
                    static_cast<long double>(projected_y[1]) * projected_y[1];
                global_z_norm_squared +=
                    static_cast<long double>(projected_z[0]) * projected_z[0] +
                    static_cast<long double>(projected_z[1]) * projected_z[1];
            }
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                const std::uint32_t class_id = request.magnetic_reduced_node[node];
                if (class_id == kInactiveMagneticClass) {
                    continue;
                }
                double projected_y[2]{};
                double projected_z[2]{};
                project_global_direction(
                    request.tangent_frames[node], global_y, projected_y);
                project_global_direction(
                    request.tangent_frames[node], global_z, projected_z);
                const std::size_t offset = static_cast<std::size_t>(2u * class_id);
                global_y_consistent = global_y_consistent &&
                    std::abs(projected_y[0] - probe.q_global_y[offset]) <= 1.0e-8 &&
                    std::abs(projected_y[1] - probe.q_global_y[offset + 1u]) <= 1.0e-8;
                global_z_consistent = global_z_consistent &&
                    std::abs(projected_z[0] - probe.q_global_z[offset]) <= 1.0e-8 &&
                    std::abs(projected_z[1] - probe.q_global_z[offset + 1u]) <= 1.0e-8;
            }
            probe.global_y_observable = global_y_consistent &&
                global_y_norm_squared > 1.0e-24L;
            probe.global_z_observable = global_z_consistent &&
                global_z_norm_squared > 1.0e-24L;
            probe.h_functional_global_y.assign(
                static_cast<std::size_t>(request.scalar_reduced_node_count), 0.0);
            probe.h_functional_global_z.assign(
                static_cast<std::size_t>(request.scalar_reduced_node_count), 0.0);
        }

        std::unique_ptr<mfem::ConstantCoefficient> robin_coefficient;
        mfem::BilinearForm scalar_form(request.scalar_space);
        scalar_form.AddDomainIntegrator(new mfem::DiffusionIntegrator());
        if (request.boundary_kind == PoissonAirboxBoundaryKind::robin) {
            robin_coefficient = std::make_unique<mfem::ConstantCoefficient>(request.robin_beta);
            scalar_form.AddBoundaryIntegrator(
                new mfem::BoundaryMassIntegrator(*robin_coefficient),
                *request.robin_boundary_marker);
        }
        scalar_form.Assemble();
        scalar_form.Finalize();
        std::unique_ptr<mfem::SparseMatrix> p_full(
            new mfem::SparseMatrix(scalar_form.SpMat()));

        mfem::Array<int> essential;
        if (request.boundary_kind == PoissonAirboxBoundaryKind::dirichlet) {
            request.scalar_space->GetEssentialTrueDofs(
                *request.robin_boundary_marker,
                essential);
            for (int index = 0; index < essential.Size(); ++index) {
                p_full->EliminateRowCol(essential[index]);
            }
        }

        SparseAccumulator p_reduced(
            request.scalar_reduced_node_count,
            request.scalar_reduced_node_count);
        add_mfem_matrix(
            *p_full,
            request.scalar_reduced_node,
            request.scalar_reduced_node_count,
            request.scalar_reduced_node,
            request.scalar_reduced_node_count,
            1u,
            1u,
            p_reduced);
        p_reduced.finish(out_result->p);

        SparseAccumulator a_qq_reduced(
            2u * request.magnetic_reduced_node_count,
            2u * request.magnetic_reduced_node_count);
        add_csr_matrix(
            *request.magnetic_a_qq_csr,
            request.magnetic_reduced_node,
            request.magnetic_reduced_node,
            2u,
            2u,
            a_qq_reduced);
        a_qq_reduced.finish(out_result->a_qq);

        SparseAccumulator a_phiq_full(node_count, full_q_count);
        SparseAccumulator a_qphi_full(full_q_count, node_count);
        SparseAccumulator b_qq_full(full_q_count, full_q_count);
        // The positive geometric metric is separate from the gyrotropic
        // pencil block and is retained only for phase-reduced Floquet owners.
        std::unique_ptr<SparseAccumulator> positive_tangent_mass_full;
        if (request.magnetic_phase_constraint != nullptr) {
            positive_tangent_mass_full = std::make_unique<SparseAccumulator>(
                full_q_count, full_q_count);
        }
        std::vector<double> lumped_ms_node_weight;
        std::vector<double> lumped_vol_node_weight;
        if (request.include_lumped_mass) {
            lumped_ms_node_weight.assign(static_cast<std::size_t>(node_count), 0.0);
            lumped_vol_node_weight.assign(static_cast<std::size_t>(node_count), 0.0);
        }
        mfem::Mesh *mesh = request.scalar_space->GetMesh();
        for (int element = 0; element < mesh->GetNE(); ++element) {
            if (request.magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                continue;
            }
            const double elem_dg0_ms = request.dg0_ms_per_element_a_per_m != nullptr
                ? request.dg0_ms_per_element_a_per_m[static_cast<std::size_t>(element)]
                : 0.0;
            if (request.dg0_ms_per_element_a_per_m != nullptr && !finite_positive(elem_dg0_ms)) {
                copy_error(out_result->error_message,
                           "shared-domain DG0 Ms must be positive on magnetic elements");
                out_result->status = FrequencyDomainStatus::validation_error;
                return out_result->status;
            }
            mfem::Array<int> dofs;
            request.scalar_space->GetElementDofs(element, dofs);
            const mfem::FiniteElement *finite_element = request.scalar_space->GetFE(element);
            mfem::ElementTransformation *transformation =
                mesh->GetElementTransformation(element);
            const mfem::IntegrationRule &rule =
                frequency_domain_p1_quadrature(*finite_element);
            for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
                const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
                transformation->SetIntPoint(&point);
                mfem::Vector shape(dofs.Size());
                mfem::DenseMatrix physical_dshape(dofs.Size(), 3);
                finite_element->CalcShape(point, shape);
                finite_element->CalcPhysDShape(*transformation, physical_dshape);
                const double weight = transformation->Weight() * point.weight;
                if (!finite_positive(weight)) {
                    copy_error(out_result->error_message,
                               "shared-domain mixed quadrature has non-positive weight");
                    out_result->status = FrequencyDomainStatus::operator_error;
                    return out_result->status;
                }
                double m0[3] = {0.0, 0.0, 0.0};
                double ms = 0.0;
                double alpha = 0.0;
                for (int local = 0; local < dofs.Size(); ++local) {
                    const std::uint64_t node = static_cast<std::uint64_t>(
                        dofs[local] >= 0 ? dofs[local] : -1 - dofs[local]);
                    for (int axis = 0; axis < 3; ++axis) {
                        m0[axis] += shape[local] * request.tangent_frames[node].m[axis];
                    }
                    const double local_ms = request.dg0_ms_per_element_a_per_m == nullptr
                        ? node_ms(request, node)
                        : elem_dg0_ms;
                    if (request.dg0_ms_per_element_a_per_m == nullptr) {
                        ms += shape[local] * local_ms;
                    }
                    if (request.include_lumped_mass) {
                        lumped_ms_node_weight[static_cast<std::size_t>(node)] +=
                            shape[local] * local_ms * weight;
                        lumped_vol_node_weight[static_cast<std::size_t>(node)] +=
                            shape[local] * weight;
                    }
                    if (request.include_gilbert_damping) {
                        alpha += shape[local] * node_alpha(request, node);
                    }
                }
                if (request.dg0_ms_per_element_a_per_m != nullptr) {
                    ms = elem_dg0_ms;
                }
                double gilbert_scale = 0.0;
                if (request.include_gilbert_damping && !request.include_lumped_mass) {
                    if (!std::isfinite(alpha) || alpha < 0.0) {
                        throw std::overflow_error(
                            "shared-domain Gilbert alpha interpolation became non-finite");
                    }
                    const long double scale =
                        static_cast<long double>(request.mu0_T_m_A) *
                        static_cast<long double>(ms) *
                        static_cast<long double>(alpha) /
                        static_cast<long double>(request.gamma0_m_per_a_s);
                    if (!std::isfinite(scale) ||
                        scale > static_cast<long double>(
                                    std::numeric_limits<double>::max())) {
                        throw std::overflow_error(
                            "shared-domain Gilbert damping mass coefficient overflowed");
                    }
                    gilbert_scale = static_cast<double>(scale);
                    if (!std::isfinite(gilbert_scale)) {
                        throw std::overflow_error(
                            "shared-domain Gilbert damping mass coefficient is non-finite");
                    }
                }
                const double m0_norm = std::sqrt(
                    m0[0] * m0[0] + m0[1] * m0[1] + m0[2] * m0[2]);
                if (!finite_positive(m0_norm)) {
                    copy_error(out_result->error_message,
                               "shared-domain equilibrium interpolation is non-finite");
                    return out_result->status;
                }
                m0[0] /= m0_norm;
                m0[1] /= m0_norm;
                m0[2] /= m0_norm;
                if (request.magnetic_phase_constraint == nullptr) {
                    PoissonAirboxK0DemagProbeAssembly &probe = out_result->k0_demag_probe;
                    double ms_delta_m_y[3] = {0.0, 0.0, 0.0};
                    double ms_delta_m_z[3] = {0.0, 0.0, 0.0};
                    for (int local = 0; local < dofs.Size(); ++local) {
                        const std::uint64_t node = static_cast<std::uint64_t>(
                            dofs[local] >= 0 ? dofs[local] : -1 - dofs[local]);
                        const double dof_sign = dofs[local] >= 0 ? 1.0 : -1.0;
                        const std::uint32_t class_id = request.magnetic_reduced_node[node];
                        if (class_id == kInactiveMagneticClass) {
                            continue;
                        }
                        const double local_ms = ms;
                        const std::size_t q_offset = static_cast<std::size_t>(2u * class_id);
                        const TangentFrameNode &frame = request.tangent_frames[node];
                        const double local_y[3] = {
                            frame.e1[0] * probe.q_global_y[q_offset] +
                                frame.e2[0] * probe.q_global_y[q_offset + 1u],
                            frame.e1[1] * probe.q_global_y[q_offset] +
                                frame.e2[1] * probe.q_global_y[q_offset + 1u],
                            frame.e1[2] * probe.q_global_y[q_offset] +
                                frame.e2[2] * probe.q_global_y[q_offset + 1u]};
                        const double local_z[3] = {
                            frame.e1[0] * probe.q_global_z[q_offset] +
                                frame.e2[0] * probe.q_global_z[q_offset + 1u],
                            frame.e1[1] * probe.q_global_z[q_offset] +
                                frame.e2[1] * probe.q_global_z[q_offset + 1u],
                            frame.e1[2] * probe.q_global_z[q_offset] +
                                frame.e2[2] * probe.q_global_z[q_offset + 1u]};
                        for (int axis = 0; axis < 3; ++axis) {
                            ms_delta_m_y[axis] +=
                                shape[local] * local_ms * dof_sign * local_y[axis];
                            ms_delta_m_z[axis] +=
                                shape[local] * local_ms * dof_sign * local_z[axis];
                        }
                        const std::uint32_t scalar_class =
                            request.scalar_reduced_node[node];
                        probe.h_functional_global_y[scalar_class] +=
                            -dof_sign * physical_dshape(local, 1) * weight;
                        probe.h_functional_global_z[scalar_class] +=
                            -dof_sign * physical_dshape(local, 2) * weight;
                    }
                    const double ms_delta_y_norm_squared =
                        ms_delta_m_y[0] * ms_delta_m_y[0] +
                        ms_delta_m_y[1] * ms_delta_m_y[1] +
                        ms_delta_m_y[2] * ms_delta_m_y[2];
                    const double ms_delta_z_norm_squared =
                        ms_delta_m_z[0] * ms_delta_m_z[0] +
                        ms_delta_m_z[1] * ms_delta_m_z[1] +
                        ms_delta_m_z[2] * ms_delta_m_z[2];
                    probe.magnetic_volume_m3 += weight;
                    probe.magnetization_integral_global_y_a_per_m_m3 +=
                        ms_delta_m_y[1] * weight;
                    probe.magnetization_integral_global_z_a_per_m_m3 +=
                        ms_delta_m_z[2] * weight;
                    probe.magnetic_energy_scale_global_y_j +=
                        request.mu0_T_m_A * ms_delta_y_norm_squared * weight;
                    probe.magnetic_energy_scale_global_z_j +=
                        request.mu0_T_m_A * ms_delta_z_norm_squared * weight;
                }
                for (int local_test = 0; local_test < dofs.Size(); ++local_test) {
                    const std::uint64_t test_node = static_cast<std::uint64_t>(
                        dofs[local_test] >= 0 ? dofs[local_test] : -1 - dofs[local_test]);
                    const double test_sign = dofs[local_test] >= 0 ? 1.0 : -1.0;
                    for (int local_trial = 0; local_trial < dofs.Size(); ++local_trial) {
                        const std::uint64_t trial_node = static_cast<std::uint64_t>(
                            dofs[local_trial] >= 0 ? dofs[local_trial] : -1 - dofs[local_trial]);
                        const double trial_sign = dofs[local_trial] >= 0 ? 1.0 : -1.0;
                        const double trial_ms = ms;
                        double grad_test[3] = {
                            physical_dshape(local_test, 0),
                            physical_dshape(local_test, 1),
                            physical_dshape(local_test, 2)};
                        for (std::uint32_t component = 0; component < 2u; ++component) {
                            const double *trial_frame = component == 0u
                                ? request.tangent_frames[trial_node].e1
                                : request.tangent_frames[trial_node].e2;
                            const double source_projection =
                                trial_frame[0] * grad_test[0] +
                                trial_frame[1] * grad_test[1] +
                                trial_frame[2] * grad_test[2];
                            const double source_entry =
                                -test_sign * trial_sign * trial_ms * shape[local_trial] *
                                source_projection * weight;
                            const std::uint64_t magnetic_dof = 2u * trial_node + component;
                            a_phiq_full.add(test_node, magnetic_dof, source_entry);
                            // Use the adjoint of the same nodal P1 source. An
                            // extra projection against the quadrature-point
                            // m0 changes the test field for nonuniform m0.
                            a_qphi_full.add(
                                magnetic_dof, test_node, -request.mu0_T_m_A * source_entry);
                        }
                        if (!request.include_lumped_mass) {
                            // Assemble all four tangent-component entries.  The
                            // gyrotropic block is skew-symmetric only after the
                            // complete component pair is included.
                            for (std::uint32_t row_component = 0; row_component < 2u; ++row_component) {
                                for (std::uint32_t column_component = 0; column_component < 2u; ++column_component) {
                                    const double *row_frame = row_component == 0u
                                        ? request.tangent_frames[test_node].e1
                                        : request.tangent_frames[test_node].e2;
                                    const double *column_frame = column_component == 0u
                                        ? request.tangent_frames[trial_node].e1
                                        : request.tangent_frames[trial_node].e2;
                                    const double cross_value[3] = {
                                        m0[1] * column_frame[2] - m0[2] * column_frame[1],
                                        m0[2] * column_frame[0] - m0[0] * column_frame[2],
                                        m0[0] * column_frame[1] - m0[1] * column_frame[0]};
                                    const double gyrotropic =
                                        row_frame[0] * cross_value[0] +
                                        row_frame[1] * cross_value[1] +
                                        row_frame[2] * cross_value[2];
                                    b_qq_full.add(
                                        2u * test_node + row_component,
                                        2u * trial_node + column_component,
                                        -test_sign * trial_sign * shape[local_test] *
                                            shape[local_trial] *
                                            (request.mu0_T_m_A * ms / request.gamma0_m_per_a_s) *
                                            gyrotropic * weight);
                                    if (request.include_gilbert_damping) {
                                        const double frame_dot =
                                            row_frame[0] * column_frame[0] +
                                            row_frame[1] * column_frame[1] +
                                            row_frame[2] * column_frame[2];
                                        const double damping_entry =
                                            -test_sign * trial_sign *
                                            shape[local_test] * shape[local_trial] *
                                            gilbert_scale * frame_dot * weight;
                                        if (!std::isfinite(damping_entry)) {
                                            throw std::overflow_error(
                                                "shared-domain Gilbert damping mass entry is non-finite");
                                        }
                                        b_qq_full.add(
                                            2u * test_node + row_component,
                                            2u * trial_node + column_component,
                                            damping_entry);
                                    }
                                }
                            }
                            if (positive_tangent_mass_full != nullptr) {
                                // Lift the scalar consistent P1 mass by the
                                // physical dot product of the two nodal tangent
                                // bases. No material or gyromagnetic coefficient
                                // belongs in this inner product.
                                const double scalar_mass_weight =
                                    test_sign * trial_sign *
                                    shape[local_test] * shape[local_trial] * weight;
                                for (std::uint32_t row_component = 0u; row_component < 2u;
                                     ++row_component) {
                                    const double *row_frame = row_component == 0u
                                        ? request.tangent_frames[test_node].e1
                                        : request.tangent_frames[test_node].e2;
                                    for (std::uint32_t column_component = 0u;
                                         column_component < 2u;
                                         ++column_component) {
                                        const double *column_frame = column_component == 0u
                                            ? request.tangent_frames[trial_node].e1
                                            : request.tangent_frames[trial_node].e2;
                                        const double frame_dot =
                                            row_frame[0] * column_frame[0] +
                                            row_frame[1] * column_frame[1] +
                                            row_frame[2] * column_frame[2];
                                        positive_tangent_mass_full->add(
                                            2u * test_node + row_component,
                                            2u * trial_node + column_component,
                                            scalar_mass_weight * frame_dot);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if (request.include_lumped_mass) {
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                if (request.magnetic_reduced_node[node] == kInactiveMagneticClass) {
                    continue;
                }
                const double w_ms = lumped_ms_node_weight[static_cast<std::size_t>(node)];
                const double w_vol = lumped_vol_node_weight[static_cast<std::size_t>(node)];
                if (!finite_positive(w_ms) || !finite_positive(w_vol)) {
                    copy_error(out_result->error_message,
                               "shared-domain lumped magnetic node weight must be positive");
                    out_result->status = FrequencyDomainStatus::operator_error;
                    return out_result->status;
                }
                double alpha_node = 0.0;
                if (request.include_gilbert_damping) {
                    alpha_node = node_alpha(request, node);
                    if (!std::isfinite(alpha_node) || alpha_node < 0.0) {
                        throw std::overflow_error(
                            "shared-domain Gilbert alpha nodal value became non-finite");
                    }
                }
                const long double scale_ld =
                    static_cast<long double>(request.mu0_T_m_A) *
                    static_cast<long double>(w_ms) /
                    static_cast<long double>(request.gamma0_m_per_a_s);
                if (!std::isfinite(scale_ld) ||
                    scale_ld > static_cast<long double>(std::numeric_limits<double>::max())) {
                    throw std::overflow_error(
                        "shared-domain lumped gyrotropic mass coefficient overflowed");
                }
                const double gyro_scale = static_cast<double>(scale_ld);
                const TangentFrameNode &frame = request.tangent_frames[node];
                const double cross_e2[3] = {
                    frame.m[1] * frame.e2[2] - frame.m[2] * frame.e2[1],
                    frame.m[2] * frame.e2[0] - frame.m[0] * frame.e2[2],
                    frame.m[0] * frame.e2[1] - frame.m[1] * frame.e2[0]};
                const double gyrotropic_01 =
                    frame.e1[0] * cross_e2[0] +
                    frame.e1[1] * cross_e2[1] +
                    frame.e1[2] * cross_e2[2];
                b_qq_full.add(2u * node, 2u * node + 1u, -gyro_scale * gyrotropic_01);
                b_qq_full.add(2u * node + 1u, 2u * node, +gyro_scale * gyrotropic_01);
                if (request.include_gilbert_damping) {
                    const double damp = -gyro_scale * alpha_node;
                    if (!std::isfinite(damp)) {
                        throw std::overflow_error(
                            "shared-domain lumped Gilbert damping entry is non-finite");
                    }
                    b_qq_full.add(2u * node, 2u * node, damp);
                    b_qq_full.add(2u * node + 1u, 2u * node + 1u, damp);
                }
                if (positive_tangent_mass_full != nullptr) {
                    positive_tangent_mass_full->add(2u * node, 2u * node, w_vol);
                    positive_tangent_mass_full->add(2u * node + 1u, 2u * node + 1u, w_vol);
                }
            }
        }

        SparseAccumulator a_phiq_reduced(
            request.scalar_reduced_node_count,
            2u * request.magnetic_reduced_node_count);
        SparseAccumulator a_qphi_reduced(
            2u * request.magnetic_reduced_node_count,
            request.scalar_reduced_node_count);
        SparseAccumulator b_qq_reduced(
            2u * request.magnetic_reduced_node_count,
            2u * request.magnetic_reduced_node_count);
        add_csr_rectangular(
            a_phiq_full,
            request.scalar_reduced_node,
            request.magnetic_reduced_node,
            1u,
            2u,
            a_phiq_reduced);
        add_csr_rectangular(
            a_qphi_full,
            request.magnetic_reduced_node,
            request.scalar_reduced_node,
            2u,
            1u,
            a_qphi_reduced);
        add_csr_rectangular(
            b_qq_full,
            request.magnetic_reduced_node,
            request.magnetic_reduced_node,
            2u,
            2u,
            b_qq_reduced);
        if (request.magnetic_phase_constraint != nullptr) {
            if (!project_real_csr_with_complex_constraint(
                    *request.magnetic_a_qq_csr,
                    phase_constraint,
                    out_result->floquet_a_qq,
                    error) ||
                !project_accumulator_with_complex_constraint(
                    b_qq_full,
                    phase_constraint,
                    out_result->floquet_b_qq,
                    error)) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
            b_qq_full.finish(out_result->floquet_full_b_qq);
            positive_tangent_mass_full->finish(
                out_result->floquet_full_positive_tangent_mass);
            if (!project_positive_tangent_mass_with_complex_constraint(
                    out_result->floquet_full_positive_tangent_mass.view(),
                    phase_constraint,
                    out_result->floquet_positive_tangent_mass,
                    error)) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
        }
        a_phiq_reduced.finish(out_result->a_phiq);
        a_qphi_reduced.finish(out_result->a_qphi);
        b_qq_reduced.finish(out_result->b_qq);

        if (request.boundary_kind == PoissonAirboxBoundaryKind::pure_neumann &&
            request.pure_neumann_gauge_policy ==
                PoissonAirboxPureNeumannGaugePolicy::mean_zero_augmented) {
            mfem::ConstantCoefficient one(1.0);
            mfem::LinearForm mean_form(request.scalar_space);
            mean_form.AddDomainIntegrator(new mfem::DomainLFIntegrator(one));
            mean_form.Assemble();
            out_result->phi_mean_weights.assign(
                static_cast<std::size_t>(request.scalar_reduced_node_count), 0.0);
            for (std::uint64_t node = 0; node < node_count; ++node) {
                out_result->phi_mean_weights[
                    request.scalar_reduced_node[node]] += mean_form[static_cast<int>(node)];
            }
            long double weight_sum = 0.0L;
            for (double weight : out_result->phi_mean_weights) {
                if (!finite_positive(weight)) {
                    copy_error(out_result->error_message,
                               "pure-Neumann shared-domain gauge weights must be finite and positive");
                    return out_result->status;
                }
                weight_sum += static_cast<long double>(weight);
            }
            if (!(weight_sum > 0.0L) || !std::isfinite(static_cast<double>(weight_sum))) {
                copy_error(out_result->error_message,
                           "pure-Neumann shared-domain gauge weights have zero or non-finite measure");
                return out_result->status;
            }
            const double inverse_weight_sum = 1.0 / static_cast<double>(weight_sum);
            for (double &weight : out_result->phi_mean_weights) {
                weight *= inverse_weight_sum;
            }
        } else if (request.boundary_kind == PoissonAirboxBoundaryKind::pure_neumann &&
                   request.pure_neumann_gauge_policy !=
                       PoissonAirboxPureNeumannGaugePolicy::require_invertible) {
            copy_error(out_result->error_message,
                       "pure-Neumann shared-domain assembly uses an unknown gauge policy");
            return out_result->status;
        } else if (request.boundary_kind == PoissonAirboxBoundaryKind::dirichlet) {
            std::set<std::uint32_t> reduced_dofs;
            for (int index = 0; index < essential.Size(); ++index) {
                reduced_dofs.insert(request.scalar_reduced_node[
                    static_cast<std::size_t>(essential[index])]);
            }
            out_result->dirichlet_dofs.assign(reduced_dofs.begin(), reduced_dofs.end());
            for (std::uint32_t dof : reduced_dofs) {
                if (dof < out_result->k0_demag_probe.h_functional_global_y.size()) {
                    out_result->k0_demag_probe.h_functional_global_y[dof] = 0.0;
                    out_result->k0_demag_probe.h_functional_global_z[dof] = 0.0;
                }
            }
            eliminate_rows_and_columns(
                out_result->a_phiq,
                reduced_dofs,
                {});
            eliminate_rows_and_columns(
                out_result->a_qphi,
                {},
                reduced_dofs);
        }

        const char *boundary = request.boundary_kind == PoissonAirboxBoundaryKind::robin
            ? "poisson_robin"
            : request.boundary_kind == PoissonAirboxBoundaryKind::dirichlet
                ? "poisson_dirichlet"
                : "pure_neumann";
        const char *gauge = request.boundary_kind != PoissonAirboxBoundaryKind::pure_neumann
            ? "none"
            : request.pure_neumann_gauge_policy ==
                  PoissonAirboxPureNeumannGaugePolicy::require_invertible
                ? "require_invertible"
                : "mean_zero_augmented";
        std::strncpy(out_result->boundary_kind, boundary, sizeof(out_result->boundary_kind) - 1u);
        std::strncpy(out_result->gauge_policy, gauge, sizeof(out_result->gauge_policy) - 1u);
        std::strncpy(out_result->assembly_kind, "mfem_weak_form_shared_domain",
                     sizeof(out_result->assembly_kind) - 1u);

        CanonicalDigestBuilder digest("poisson_airbox_shared_domain.assembly.v1");
        digest.add_u64("full_phi_dof_count", node_count);
        digest.add_u64("full_q_dof_count", full_q_count);
        digest.add_u64("phi_dof_count", request.scalar_reduced_node_count);
        digest.add_u64("q_dof_count", 2u * request.magnetic_reduced_node_count);
        digest.add_string("boundary_kind", boundary);
        digest.add_string("gauge_policy", gauge);
        digest.add_string("quadrature_policy", kFrequencyDomainP1QuadraturePolicy);
        std::uint64_t quadrature_element_count = 0u;
        std::map<QuadratureProvenanceKey, std::uint64_t> quadrature_entries;
        for (int element = 0; element < mesh->GetNE(); ++element) {
            if (request.magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                continue;
            }
            const mfem::FiniteElement *finite_element = request.scalar_space->GetFE(element);
            if (finite_element == nullptr) {
                throw std::invalid_argument(
                    "shared-domain quadrature provenance requires one finite element per magnetic cell");
            }
            const mfem::IntegrationRule &rule =
                frequency_domain_p1_quadrature(*finite_element);
            const std::string geometry =
                frequency_domain_p1_geometry_name(finite_element->GetGeomType());
            const int requested_quadrature_order =
                frequency_domain_p1_quadrature_order(finite_element->GetGeomType());
            const int resolved_quadrature_order = rule.GetOrder();
            const int rule_npoints = rule.GetNPoints();
            const std::string prefix =
                "quadrature.element[" + std::to_string(element) + "]";
            digest.add_string(prefix + ".topology", geometry);
            digest.add_u64(prefix + ".topology_id",
                           static_cast<std::uint64_t>(finite_element->GetGeomType()));
            digest.add_u64(prefix + ".finite_element_order",
                           static_cast<std::uint64_t>(finite_element->GetOrder()));
            digest.add_u64(prefix + ".requested_quadrature_order",
                           static_cast<std::uint64_t>(requested_quadrature_order));
            digest.add_u64(prefix + ".actual_quadrature_order",
                           static_cast<std::uint64_t>(resolved_quadrature_order));
            digest.add_u64(prefix + ".actual_quadrature_npoints",
                           static_cast<std::uint64_t>(rule_npoints));
            ++quadrature_entries[QuadratureProvenanceKey{
                geometry,
                finite_element->GetOrder(),
                requested_quadrature_order,
                resolved_quadrature_order,
                rule_npoints}];
            ++quadrature_element_count;
        }
        digest.add_u64("quadrature.element_count", quadrature_element_count);
        out_result->quadrature_provenance_json = quadrature_provenance_json(
            quadrature_entries, quadrature_element_count);
        digest.add_double("robin_beta", request.robin_beta);
        digest.add_double("gamma0_m_per_a_s", request.gamma0_m_per_a_s);
        digest.add_double("mu0_T_m_A", request.mu0_T_m_A);
        for (std::uint64_t node = 0; node < node_count; ++node) {
            digest.add_u64("scalar_class[" + std::to_string(node) + "]",
                           request.scalar_reduced_node[node]);
            digest.add_u64("magnetic_class[" + std::to_string(node) + "]",
                           request.magnetic_reduced_node[node]);
            digest.add_double("Ms[" + std::to_string(node) + "]", node_ms(request, node));
            for (int axis = 0; axis < 3; ++axis) {
                digest.add_double("m[" + std::to_string(node) + "][" + std::to_string(axis) + "]",
                                  request.tangent_frames[node].m[axis]);
            }
        }
        if (request.include_gilbert_damping) {
            digest.add_u64("gilbert_damping_active", 1u);
            if (request.alpha_per_node != nullptr) {
                for (std::uint64_t node = 0u; node < node_count; ++node) {
                    digest.add_double(
                        "alpha_per_node[" + std::to_string(node) + "]",
                        request.alpha_per_node[node]);
                }
            } else {
                digest.add_double("uniform_alpha", request.uniform_alpha);
            }
        }
        if (request.dg0_ms_per_element_a_per_m != nullptr) {
            digest.add_u64("dg0_ms.count", request.dg0_element_count);
            for (std::uint64_t elem = 0u; elem < request.dg0_element_count; ++elem) {
                digest.add_double(
                    "dg0_Ms[" + std::to_string(elem) + "]",
                    request.dg0_ms_per_element_a_per_m[elem]);
            }
        }
        if (request.mtj_extension != nullptr ||
            (request.mtj_term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS) != 0u) {
            add_modal_mtj_extension_to_digest(
                digest,
                request.mtj_extension,
                request.mtj_term_presence_mask);
        }
        out_result->include_gilbert_damping = request.include_gilbert_damping;
        out_result->include_dl_stt = modal_mtj_extension_is_non_hermitian(
            request.mtj_extension,
            request.mtj_term_presence_mask,
            false);
        out_result->non_hermitian = modal_mtj_extension_is_non_hermitian(
            request.mtj_extension,
            request.mtj_term_presence_mask,
            request.include_gilbert_damping);
        out_result->mtj_term_presence_mask = request.mtj_term_presence_mask;
        add_digest_matrix(digest, "A_qq", out_result->a_qq);
        add_digest_matrix(digest, "A_qphi", out_result->a_qphi);
        add_digest_matrix(digest, "A_phiq", out_result->a_phiq);
        add_digest_matrix(digest, "P", out_result->p);
        add_digest_matrix(digest, "B_qq", out_result->b_qq);
        const std::string hex = digest.sha256_hex();
        std::strncpy(out_result->operator_digest, hex.c_str(), sizeof(out_result->operator_digest) - 1u);

        out_result->full_q_dof_count = full_q_count;
        out_result->full_phi_dof_count = node_count;
        out_result->q_dof_count = 2u * request.magnetic_reduced_node_count;
        out_result->phi_dof_count = request.scalar_reduced_node_count;
        out_result->status = FrequencyDomainStatus::ok;
        return out_result->status;
    } catch (const std::exception &exception) {
        copy_error(out_result->error_message, exception.what());
    } catch (...) {
        copy_error(out_result->error_message, "shared-domain MFEM assembly failed");
    }
    out_result->status = FrequencyDomainStatus::operator_error;
    return out_result->status;
}

FrequencyDomainStatus assemble_poisson_airbox_shared_domain_payload(
    const FullmagFemModalSharedDomainPayload &payload,
    PoissonAirboxSharedDomainAssemblyResult *out_result,
    const FrequencyDomainFloquetPeriodicPair *floquet_periodic_pairs,
    std::uint64_t floquet_periodic_pair_count,
    const std::array<double, 3> *floquet_k_rad_per_m,
    FloquetAirboxDynamicDemagKResult *out_floquet_dynamic_demag_k,
    bool materialize_dense_floquet,
    const FullmagFemModalMtjExtensionV1 *mtj_extension) noexcept
{
    if (out_result == nullptr) {
        return FrequencyDomainStatus::validation_error;
    }
    *out_result = PoissonAirboxSharedDomainAssemblyResult{};
    out_result->status = FrequencyDomainStatus::validation_error;
    try {
        constexpr std::size_t kV16PayloadSize =
            offsetof(FullmagFemModalSharedDomainPayload, airbox_part_identity) +
            sizeof(payload.airbox_part_identity);
        constexpr std::size_t kV19PayloadSize =
            offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256) +
            sizeof(payload.acceptance_certificate_sha256);
        if (payload.abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION ||
            payload.struct_size < kV19PayloadSize) {
            copy_error(out_result->error_message,
                       "shared-domain native importer requires a full v19 acceptance-certificate prefix");
            return out_result->status;
        }
        if (payload.linearization_descriptor == nullptr) {
            copy_error(out_result->error_message, "linearization_descriptor_missing");
            return out_result->status;
        }
        if (payload.abi_version < FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION ||
            payload.abi_version > FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION ||
            payload.struct_size < kV16PayloadSize ||
            payload.mesh == nullptr || payload.equilibrium_m0_xyz == nullptr ||
            payload.equilibrium_m0_xyz_count == 0u ||
            payload.scalar_reduced_node == nullptr ||
            payload.magnetic_reduced_node == nullptr ||
            payload.scalar_reduced_node_count == 0u ||
            payload.magnetic_reduced_node_count == 0u ||
            ((payload.magnetic_pair_count == 0u) != (payload.airbox_pair_count == 0u)) ||
            (payload.magnetic_pair_count == 0u &&
             (payload.mesh == nullptr || payload.mesh->periodic_node_pairs_len != 0u ||
              payload.boundary_kind == nullptr ||
              std::strcmp(payload.boundary_kind, "robin") != 0)) ||
            payload.boundary_kind == nullptr || payload.boundary_kind[0] == '\0' ||
            payload.equilibrium_digest == nullptr || payload.equilibrium_digest[0] == '\0' ||
            payload.mesh_certificate_digest == nullptr || payload.mesh_certificate_digest[0] == '\0' ||
            payload.mesh_certificate_schema == nullptr ||
            payload.linearization_state_digest == nullptr ||
            payload.linearization_state_digest[0] == '\0' ||
            payload.linearization_m0_xyz == nullptr ||
            payload.linearization_m0_xyz_count == 0u ||
            payload.linearization_h_eff0_xyz == nullptr ||
            payload.linearization_h_eff0_xyz_count == 0u ||
            payload.linearization_h_demag0_xyz == nullptr ||
            payload.linearization_h_demag0_xyz_count == 0u ||
            payload.linearization_phi0 == nullptr ||
            payload.linearization_phi0_count == 0u ||
            payload.equilibrium_id == nullptr || payload.equilibrium_id[0] == '\0' ||
            payload.mesh_snapshot_id == nullptr || payload.mesh_snapshot_id[0] == '\0' ||
            payload.material_snapshot_id == nullptr || payload.material_snapshot_id[0] == '\0' ||
            payload.physics_snapshot_id == nullptr || payload.physics_snapshot_id[0] == '\0' ||
            payload.boundary_snapshot_id == nullptr || payload.boundary_snapshot_id[0] == '\0' ||
            payload.producer_run_id == nullptr || payload.producer_run_id[0] == '\0' ||
            payload.equilibrium_content_sha256 == nullptr ||
            payload.equilibrium_content_sha256[0] == '\0' ||
            payload.demag_model == nullptr || payload.demag_model[0] == '\0' ||
            payload.magnetic_part_identity == nullptr ||
            payload.magnetic_part_identity[0] == '\0' ||
            payload.airbox_part_identity == nullptr ||
            payload.airbox_part_identity[0] == '\0' ||
            !std::isfinite(payload.m0_norm_tolerance) || payload.m0_norm_tolerance < 0.0 ||
            std::strcmp(payload.mesh_certificate_schema, "periodic_mesh_certificate.v6") != 0) {
            copy_error(out_result->error_message,
                       "shared-domain modal payload is incomplete or uses an unsupported certificate");
            return out_result->status;
        }
        fullmag::fem::FemMeshRuntimeState source{};
        std::string error;
        if (!import_modal_shared_domain_mesh(*payload.mesh, source, error)) {
            copy_error(out_result->error_message, error.c_str());
            return out_result->status;
        }
        const std::uint64_t node_count = source.n_nodes;
        if (payload.equilibrium_m0_xyz_count != 3u * node_count ||
            payload.scalar_reduced_node_count > node_count ||
            payload.magnetic_reduced_node_count > node_count) {
            copy_error(out_result->error_message,
                       "shared-domain modal payload cardinalities do not match the mesh");
            return out_result->status;
        }
        if (payload.linearization_m0_xyz_count != 3u * node_count ||
            payload.linearization_h_eff0_xyz_count != 3u * node_count ||
            payload.linearization_h_demag0_xyz_count != 3u * node_count ||
            payload.linearization_phi0_count != node_count) {
            copy_error(out_result->error_message,
                       "shared-domain linearization fields have inconsistent cardinalities");
            return out_result->status;
        }
        std::vector<double> saturation_magnetization;
        if (payload.saturation_magnetisation_a_per_m != nullptr) {
            if (payload.saturation_magnetisation_count != node_count ||
                !copy_payload_span(payload.saturation_magnetisation_a_per_m,
                                   payload.saturation_magnetisation_count,
                                   saturation_magnetization,
                                   error,
                                   "saturation_magnetisation_a_per_m")) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
        }
        if (source.cell_markers.size() != source.n_elements) {
            copy_error(out_result->error_message,
                       source.cell_markers.empty()
                           ? "shared-domain payload is missing the magnetic/airbox cell marker map"
                           : "shared-domain payload cell marker count does not match the mesh");
            return out_result->status;
        }
        bool has_magnetic_elements = false;
        bool has_airbox_elements = false;
        std::vector<std::uint8_t> magnetic_element_mask(source.n_elements, 0u);
        for (std::size_t index = 0; index < source.cell_markers.size(); ++index) {
            const std::uint32_t marker = source.cell_markers[index];
            if (marker > 1u) {
                copy_error(out_result->error_message,
                           "shared-domain payload uses an unknown magnetic/airbox cell marker");
                return out_result->status;
            }
            magnetic_element_mask[index] = marker == 1u ? 1u : 0u;
            has_magnetic_elements = has_magnetic_elements || marker == 1u;
            has_airbox_elements = has_airbox_elements || marker == 0u;
        }
        if (!has_magnetic_elements || !has_airbox_elements) {
            copy_error(out_result->error_message,
                       "shared-domain payload requires both magnetic and airbox cell regions");
            return out_result->status;
        }
        ModalSharedDomainValidationResult validation_result{};
        char payload_contract_error[256]{};
        if (validate_modal_shared_domain_payload_contract(
                payload, node_count, &validation_result, payload_contract_error) !=
            FrequencyDomainStatus::ok) {
            copy_error(out_result->error_message, payload_contract_error);
            return out_result->status;
        }
        std::unique_ptr<mfem::Mesh> mesh;
        fullmag::fem::FemMarkerMaps marker_maps;
        if (!fullmag::fem::build_mfem_mesh(source, mesh, error, &marker_maps)) {
            copy_error(out_result->error_message, error.c_str());
            return out_result->status;
        }
        mfem::H1_FECollection collection(1, mesh->Dimension());
        mfem::FiniteElementSpace scalar_space(mesh.get(), &collection);
        std::vector<std::uint8_t> magnetic_node_mask(static_cast<std::size_t>(node_count), 0u);
        for (std::uint32_t element = 0; element < source.n_elements; ++element) {
            if (magnetic_element_mask[element] == 0u) {
                continue;
            }
            const std::uint32_t begin = source.cell_offsets[element];
            const std::uint32_t end = source.cell_offsets[element + 1u];
            for (std::uint32_t cursor = begin; cursor < end; ++cursor) {
                magnetic_node_mask[source.cell_nodes[cursor]] = 1u;
            }
        }
        const std::uint64_t magnetic_node_count = static_cast<std::uint64_t>(std::count(
            magnetic_node_mask.begin(), magnetic_node_mask.end(), static_cast<std::uint8_t>(1u)));
        if (payload.linearization_descriptor == nullptr ||
            payload.linearization_descriptor->node_count != node_count ||
            payload.linearization_descriptor->equilibrium_m0_xyz == nullptr ||
            payload.linearization_descriptor->equilibrium_m0_xyz_count != 3u * node_count ||
            payload.linearization_descriptor->effective_field_h_eff0_xyz == nullptr ||
            payload.linearization_descriptor->effective_field_h_eff0_xyz_count != 3u * node_count) {
            copy_error(out_result->error_message,
                       "linearization_descriptor_payload_state_dimensions_invalid");
            return out_result->status;
        }
        char descriptor_contract_error[256]{};
        if (validate_linearization_descriptor_common(
                *payload.linearization_descriptor,
                node_count,
                descriptor_contract_error) != FrequencyDomainStatus::ok) {
            copy_error(out_result->error_message, descriptor_contract_error);
            return out_result->status;
        }
        if (mtj_extension != nullptr) {
            char mtj_error[256]{};
            const FrequencyDomainStatus mtj_status =
                fullmag::fem::frequency_domain::validate_modal_mtj_extension_v1(
                    *mtj_extension,
                    payload.linearization_descriptor->term_presence_mask,
                    node_count,
                    source.n_elements,
                    mtj_error);
            if (mtj_status != FrequencyDomainStatus::ok) {
                copy_error(out_result->error_message, mtj_error);
                out_result->status = mtj_status;
                return out_result->status;
            }
        } else if ((payload.linearization_descriptor->term_presence_mask &
                    FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS) != 0u) {
            copy_error(out_result->error_message,
                       "shared-domain MTJ surface linearization terms require FullmagFemModalMtjExtensionV1");
            return out_result->status;
        }
        for (std::uint64_t index = 0u; index < 3u * node_count; ++index) {
            if (payload.linearization_descriptor->equilibrium_m0_xyz[index] !=
                payload.equilibrium_m0_xyz[index]) {
                copy_error(out_result->error_message,
                           "linearization_descriptor_full_equilibrium_mismatch");
                return out_result->status;
            }
            if (payload.linearization_descriptor->equilibrium_m0_xyz[index] !=
                    payload.linearization_m0_xyz[index] ||
                payload.linearization_descriptor->effective_field_h_eff0_xyz[index] !=
                    payload.linearization_h_eff0_xyz[index]) {
                copy_error(out_result->error_message,
                           "linearization_descriptor_payload_state_mismatch");
                return out_result->status;
            }
        }
        std::vector<TangentFrameNode> tangent_frames;
        char descriptor_frame_error[256]{};
        if (materialize_descriptor_tangent_frames(
                *payload.linearization_descriptor,
                node_count,
                tangent_frames,
                descriptor_frame_error) != FrequencyDomainStatus::ok) {
            copy_error(out_result->error_message, descriptor_frame_error);
            return out_result->status;
        }
        std::vector<double> linearization_m0_x(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_m0_y(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_m0_z(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_h_eff0_x(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_h_eff0_y(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_h_eff0_z(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_h_demag0_x(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_h_demag0_y(
            static_cast<std::size_t>(magnetic_node_count));
        std::vector<double> linearization_h_demag0_z(
            static_cast<std::size_t>(magnetic_node_count));
        mfem::Array<int> magnetic_attribute_marker(mesh->attributes.Max());
        const int magnetic_attribute = marker_maps.domain.attribute(1u);
        if (magnetic_attribute_marker.Size() < 1 || magnetic_attribute == 0) {
            copy_error(out_result->error_message,
                       "shared-domain magnetic FE attribute is missing");
            return out_result->status;
        }
        magnetic_attribute_marker = 0;
        magnetic_attribute_marker[magnetic_attribute - 1] = 1;
        mfem::ConstantCoefficient unit_density(1.0);
        mfem::LinearForm magnetic_lumped_mass_form(&scalar_space);
        magnetic_lumped_mass_form.AddDomainIntegrator(
            new mfem::DomainLFIntegrator(unit_density),
            magnetic_attribute_marker);
        magnetic_lumped_mass_form.Assemble();
        if (magnetic_lumped_mass_form.Size() != static_cast<int>(node_count)) {
            copy_error(out_result->error_message,
                       "shared-domain FE lumped-mass dimensions do not match the mesh");
            return out_result->status;
        }
        std::vector<double> linearization_tangent_lumped_mass(
            static_cast<std::size_t>(magnetic_node_count));
        std::uint64_t linearization_node = 0u;
        for (std::uint64_t node = 0u; node < node_count; ++node) {
            if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                continue;
            }
            const std::size_t source_offset = static_cast<std::size_t>(3u * node);
            const std::size_t destination = static_cast<std::size_t>(linearization_node);
            linearization_m0_x[destination] = payload.linearization_m0_xyz[source_offset];
            linearization_m0_y[destination] = payload.linearization_m0_xyz[source_offset + 1u];
            linearization_m0_z[destination] = payload.linearization_m0_xyz[source_offset + 2u];
            linearization_h_eff0_x[destination] = payload.linearization_h_eff0_xyz[source_offset];
            linearization_h_eff0_y[destination] = payload.linearization_h_eff0_xyz[source_offset + 1u];
            linearization_h_eff0_z[destination] = payload.linearization_h_eff0_xyz[source_offset + 2u];
            linearization_h_demag0_x[destination] = payload.linearization_h_demag0_xyz[source_offset];
            linearization_h_demag0_y[destination] = payload.linearization_h_demag0_xyz[source_offset + 1u];
            linearization_h_demag0_z[destination] = payload.linearization_h_demag0_xyz[source_offset + 2u];
            linearization_tangent_lumped_mass[destination] =
                magnetic_lumped_mass_form[static_cast<int>(node)];
            ++linearization_node;
        }
        EquilibriumArtifactDescriptor equilibrium_artifact{};
        equilibrium_artifact.equilibrium_id = payload.equilibrium_id;
        equilibrium_artifact.mesh_snapshot_id = payload.mesh_snapshot_id;
        equilibrium_artifact.material_snapshot_id = payload.material_snapshot_id;
        equilibrium_artifact.physics_snapshot_id = payload.physics_snapshot_id;
        equilibrium_artifact.boundary_snapshot_id = payload.boundary_snapshot_id;
        equilibrium_artifact.producer_run_id = payload.producer_run_id;
        equilibrium_artifact.content_sha256 = payload.equilibrium_content_sha256;
        equilibrium_artifact.m0_unit = CartesianVectorFieldView{
            linearization_m0_x.data(),
            linearization_m0_y.data(),
            linearization_m0_z.data(),
            magnetic_node_count};
        equilibrium_artifact.h_eff0_a_per_m = CartesianVectorFieldView{
            linearization_h_eff0_x.data(),
            linearization_h_eff0_y.data(),
            linearization_h_eff0_z.data(),
            magnetic_node_count};
        equilibrium_artifact.h_demag0_a_per_m = CartesianVectorFieldView{
            linearization_h_demag0_x.data(),
            linearization_h_demag0_y.data(),
            linearization_h_demag0_z.data(),
            magnetic_node_count};
        equilibrium_artifact.phi0 = payload.linearization_phi0;
        equilibrium_artifact.tangent_lumped_mass =
            linearization_tangent_lumped_mass.data();
        equilibrium_artifact.magnetic_node_count = magnetic_node_count;
        equilibrium_artifact.airbox_node_count = payload.linearization_phi0_count;
        equilibrium_artifact.tangent_lumped_mass_count =
            linearization_tangent_lumped_mass.size();
        equilibrium_artifact.accepted_for_linearization = true;
        equilibrium_artifact.acceptance = {
            payload.acceptance_criterion,
            payload.acceptance_metric_kind,
            payload.acceptance_unit,
            payload.acceptance_metric_value,
            payload.acceptance_threshold,
            payload.acceptance_certificate_sha256};
        equilibrium_artifact.demag_model = payload.demag_model;
        LinearizationBuildOptions linearization_options{};
        linearization_options.m0_norm_tolerance = payload.m0_norm_tolerance;
        linearization_options.allow_m0_renormalization = false;
        LinearizationStateNative linearization_state{};
        LinearizationDiagnostics linearization_diagnostics{};
        const FrequencyDomainStatus linearization_status =
            build_linearization_state_from_equilibrium(
                equilibrium_artifact,
                linearization_options,
                linearization_state,
                linearization_diagnostics);
        if (linearization_status != FrequencyDomainStatus::ok) {
            std::string message = "shared-domain equilibrium linearization rejected";
            if (linearization_diagnostics.reject_reason[0] != '\0') {
                message += ": ";
                message += linearization_diagnostics.reject_reason;
            }
            if (linearization_diagnostics.error_message[0] != '\0') {
                message += " (";
                message += linearization_diagnostics.error_message;
                message += ')';
            }
            copy_error(out_result->error_message, message.c_str());
            return out_result->status;
        }
        mfem::Array<int> boundary_marker;
        if (std::strcmp(payload.boundary_kind, "pure_neumann") != 0) {
            if (payload.boundary_marker == 0u) {
                copy_error(out_result->error_message,
                           "shared-domain Robin/Dirichlet payload requires a positive boundary marker");
                return out_result->status;
            }
            const int maximum_marker = std::max(1, mesh->bdr_attributes.Max());
            const int selected_attribute = marker_maps.boundary.attribute(payload.boundary_marker);
            if (selected_attribute == 0) {
                copy_error(out_result->error_message,
                           "shared-domain payload boundary marker is absent from the MFEM mesh");
                return out_result->status;
            }
            boundary_marker.SetSize(maximum_marker);
            boundary_marker = 0;
            boundary_marker[selected_attribute - 1] = 1;
            for (const std::uint32_t periodic_marker : source.periodic_boundary_marker_set) {
                const int attribute = marker_maps.boundary.attribute(periodic_marker);
                if (attribute > 0) {
                    boundary_marker[attribute - 1] = 0;
                }
            }
        }
        PoissonAirboxBoundaryKind boundary_kind;
        if (std::strcmp(payload.boundary_kind, "robin") == 0) {
            boundary_kind = PoissonAirboxBoundaryKind::robin;
        } else if (std::strcmp(payload.boundary_kind, "dirichlet") == 0) {
            boundary_kind = PoissonAirboxBoundaryKind::dirichlet;
        } else if (std::strcmp(payload.boundary_kind, "pure_neumann") == 0) {
            boundary_kind = PoissonAirboxBoundaryKind::pure_neumann;
        } else {
            copy_error(out_result->error_message,
                       "shared-domain payload uses an unknown boundary kind");
            return out_result->status;
        }
        if ((payload.linearization_descriptor->term_presence_mask &
             FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u &&
            payload.exchange_material_view == nullptr) {
            copy_error(out_result->error_message,
                       "linearization_descriptor_exchange_material_missing");
            return out_result->status;
        }
        PoissonAirboxSharedDomainAssemblyRequest request{};
        request.scalar_space = &scalar_space;
        request.tangent_frames = tangent_frames.data();
        request.tangent_frame_count = node_count;
        request.magnetic_element_mask = magnetic_element_mask.data();
        request.magnetic_element_count = magnetic_element_mask.size();
        request.saturation_magnetization_a_per_m = saturation_magnetization.empty()
            ? nullptr
            : saturation_magnetization.data();
        request.saturation_magnetization_count = saturation_magnetization.size();
        request.uniform_saturation_magnetization_a_per_m =
            payload.uniform_saturation_magnetisation_a_per_m;
        request.alpha_per_node = payload.linearization_descriptor->alpha_per_node;
        request.alpha_per_node_count =
            payload.linearization_descriptor->alpha_per_node_count;
        request.gamma0_m_per_a_s = payload.gamma0_m_per_a_s;
        request.mu0_T_m_A = fullmag::fem::kMu0;
        request.dg0_ms_per_element_a_per_m =
            (mtj_extension != nullptr && mtj_extension->dg0_materials != nullptr)
            ? mtj_extension->dg0_materials->ms_per_element_a_per_m
            : nullptr;
        request.dg0_element_count =
            (mtj_extension != nullptr && mtj_extension->dg0_materials != nullptr)
            ? mtj_extension->dg0_materials->element_count
            : 0u;
        request.mtj_term_presence_mask =
            payload.linearization_descriptor->term_presence_mask;
        request.include_gilbert_damping =
            mtj_extension != nullptr &&
            (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING) != 0u;
        request.include_lumped_mass =
            mtj_extension != nullptr &&
            (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS) != 0u;
        const bool has_floquet_wavevector = floquet_k_rad_per_m != nullptr;
        const bool has_floquet_result = out_floquet_dynamic_demag_k != nullptr;
        if (has_floquet_wavevector && mtj_extension != nullptr) {
            copy_error(
                out_result->error_message,
                "Floquet shared-domain assembly does not support FullmagFemModalMtjExtensionV1");
            out_result->status = FrequencyDomainStatus::unavailable;
            return out_result->status;
        }
        if ((!has_floquet_wavevector && has_floquet_result) ||
            (has_floquet_wavevector && materialize_dense_floquet && !has_floquet_result) ||
            (has_floquet_wavevector && !materialize_dense_floquet && has_floquet_result) ||
            (!has_floquet_wavevector && !materialize_dense_floquet)) {
            copy_error(
                out_result->error_message,
                "Floquet shared-domain request has inconsistent wavevector/dense-output policy");
            out_result->status = FrequencyDomainStatus::validation_error;
            return out_result->status;
        }
        if (has_floquet_wavevector) {
            long double floquet_k_squared = 0.0L;
            for (double component : *floquet_k_rad_per_m) {
                if (!std::isfinite(component)) {
                    copy_error(
                        out_result->error_message,
                        "Floquet dynamic demag-k wavevector must contain finite values");
                    out_result->status = FrequencyDomainStatus::validation_error;
                    return out_result->status;
                }
                floquet_k_squared += static_cast<long double>(component) * component;
            }
            const floquet_k::Classification k_classification =
                floquet_k::classify(*floquet_k_rad_per_m);
            if (k_classification == floquet_k::Classification::invalid) {
                copy_error(
                    out_result->error_message,
                    "Floquet dynamic demag-k wavevector must contain finite values");
                out_result->status = FrequencyDomainStatus::validation_error;
                return out_result->status;
            }
            if (!std::isfinite(static_cast<double>(floquet_k_squared))) {
                copy_error(
                    out_result->error_message,
                    "Floquet dynamic demag-k request requires a nonzero wavevector");
                out_result->status = FrequencyDomainStatus::validation_error;
                return out_result->status;
            }
            if (!(floquet_k_squared > 0.0L) ||
                k_classification != floquet_k::Classification::nonzero) {
                copy_error(
                    out_result->error_message,
                    "Floquet dynamic demag-k request requires a nonzero wavevector");
                out_result->status = FrequencyDomainStatus::validation_error;
                return out_result->status;
            }
            if (floquet_periodic_pairs == nullptr || floquet_periodic_pair_count == 0u) {
                copy_error(
                    out_result->error_message,
                    "Floquet dynamic demag-k request requires periodic pair payload");
                out_result->status = FrequencyDomainStatus::validation_error;
                return out_result->status;
            }
        }
        // Note 0830, eq-k0-consistent-h-parallel: the restoring scalar
        // m0 . H_eff0 must use the static demag of the same P1 operator as the
        // dynamic block. Only the component parallel to m0 is replaced, so the
        // accepted equilibrium torque and all bound input digests are unchanged.
        FullmagFemModalLinearizationDescriptor consistent_descriptor =
            *payload.linearization_descriptor;
        FullmagFemModalMtjExtensionV1 consistent_mtj_extension{};
        bool has_consistent_mtj_extension = mtj_extension != nullptr;
        if (has_consistent_mtj_extension) {
            consistent_mtj_extension = *mtj_extension;
        }
        std::vector<double> consistent_h_eff0_xyz;
        std::vector<double> consistent_volume_h_eff0_xyz;
        if ((consistent_descriptor.term_presence_mask &
             FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD) != 0u &&
            payload.linearization_h_demag0_xyz != nullptr) {
            std::vector<double> static_demag_p1;
            if (!recompute_shared_domain_static_demag_p1(
                    scalar_space,
                    magnetic_element_mask,
                    consistent_descriptor.equilibrium_m0_xyz,
                    saturation_magnetization,
                    payload.uniform_saturation_magnetisation_a_per_m,
                    payload.scalar_reduced_node,
                    payload.scalar_reduced_node_count,
                    boundary_kind,
                    payload.robin_beta,
                    boundary_marker,
                    static_demag_p1,
                    error,
                    request.dg0_ms_per_element_a_per_m,
                    request.dg0_element_count)) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
            consistent_h_eff0_xyz.assign(
                consistent_descriptor.effective_field_h_eff0_xyz,
                consistent_descriptor.effective_field_h_eff0_xyz + 3u * node_count);
            if (has_consistent_mtj_extension &&
                mtj_extension->volume_only_h_eff0_xyz != nullptr) {
                consistent_volume_h_eff0_xyz.assign(
                    mtj_extension->volume_only_h_eff0_xyz,
                    mtj_extension->volume_only_h_eff0_xyz + 3u * node_count);
            }
            double max_parallel_shift = 0.0;
            long double parallel_shift_sum = 0.0L;
            std::uint64_t shifted_nodes = 0u;
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                    continue;
                }
                const double *m0 = &consistent_descriptor.equilibrium_m0_xyz[3u * node];
                const double m_norm = std::sqrt(m0[0] * m0[0] + m0[1] * m0[1] + m0[2] * m0[2]);
                if (!finite_positive(m_norm)) {
                    continue;
                }
                double shift = 0.0;
                for (std::size_t axis = 0; axis < 3u; ++axis) {
                    shift += (m0[axis] / m_norm) *
                        (static_demag_p1[3u * node + axis] -
                         payload.linearization_h_demag0_xyz[3u * node + axis]);
                }
                for (std::size_t axis = 0; axis < 3u; ++axis) {
                    consistent_h_eff0_xyz[3u * node + axis] += shift * m0[axis] / m_norm;
                    if (!consistent_volume_h_eff0_xyz.empty()) {
                        consistent_volume_h_eff0_xyz[3u * node + axis] +=
                            shift * m0[axis] / m_norm;
                    }
                }
                max_parallel_shift = std::max(max_parallel_shift, std::abs(shift));
                parallel_shift_sum += shift;
                ++shifted_nodes;
            }
            consistent_descriptor.effective_field_h_eff0_xyz = consistent_h_eff0_xyz.data();
            if (!consistent_volume_h_eff0_xyz.empty()) {
                consistent_mtj_extension.volume_only_h_eff0_xyz =
                    consistent_volume_h_eff0_xyz.data();
            }
            std::fprintf(
                stderr,
                "[fullmag-fem] k0 consistent static demag: boundary=%s nodes=%llu "
                "mean_parallel_shift_a_per_m=%.6e max_abs_parallel_shift_a_per_m=%.6e\n",
                payload.boundary_kind,
                static_cast<unsigned long long>(shifted_nodes),
                shifted_nodes > 0u
                    ? static_cast<double>(parallel_shift_sum / shifted_nodes)
                    : 0.0,
                max_parallel_shift);
        }
        const FullmagFemModalMtjExtensionV1 *effective_mtj_extension =
            has_consistent_mtj_extension ? &consistent_mtj_extension : nullptr;
        request.mtj_extension = effective_mtj_extension;
        PoissonAirboxSharedDomainCsrMatrix native_magnetic_a_qq{};
        CsrMatrixView magnetic_a_qq{};
        {
            char native_error[256]{};
            const double accepted_max_transverse_field_a_per_m =
                std::strcmp(payload.acceptance_criterion, "torque") == 0 &&
                    std::strcmp(payload.acceptance_metric_kind, "max_torque_apm") == 0 &&
                    std::strcmp(payload.acceptance_unit, "A/m") == 0
                ? payload.acceptance_threshold
                : -1.0;
            const FrequencyDomainStatus native_status =
                assemble_native_magnetic_a_qq(
                    consistent_descriptor,
                    &scalar_space,
                    magnetic_element_mask.data(),
                    magnetic_element_mask.size(),
                    &native_magnetic_a_qq,
                    native_error,
                    payload.exchange_material_view,
                    tangent_frames.data(),
                    tangent_frames.size(),
                    accepted_max_transverse_field_a_per_m,
                    effective_mtj_extension);
            if (native_status != FrequencyDomainStatus::ok) {
                copy_error(out_result->error_message, native_error);
                out_result->status = native_status;
                return native_status;
            }
            magnetic_a_qq = native_magnetic_a_qq.view();
            request.magnetic_a_qq_csr = &magnetic_a_qq;
        }
        request.scalar_reduced_node = payload.scalar_reduced_node;
        request.scalar_reduced_node_count = payload.scalar_reduced_node_count;
        request.magnetic_reduced_node = payload.magnetic_reduced_node;
        request.magnetic_reduced_node_count = payload.magnetic_reduced_node_count;
        request.equivalence_classes_complete = true;
        request.boundary_kind = boundary_kind;
        request.robin_beta = payload.robin_beta;
        request.robin_boundary_marker = boundary_marker.Size() > 0 ? &boundary_marker : nullptr;
        if (has_floquet_wavevector) {
            request.pure_neumann_gauge_policy =
                PoissonAirboxPureNeumannGaugePolicy::require_invertible;
        }
        const auto assemble_k0 = [&]() noexcept {
            return assemble_poisson_airbox_shared_domain(request, out_result);
        };
        if (!has_floquet_wavevector) {
            return assemble_k0();
        }

        FloquetAirboxSharedDomainBlockRequest floquet_blocks_request{};
        floquet_blocks_request.scalar_space = &scalar_space;
        floquet_blocks_request.tangent_frames = tangent_frames.data();
        floquet_blocks_request.tangent_frame_count = tangent_frames.size();
        floquet_blocks_request.magnetic_element_mask = magnetic_element_mask.data();
        floquet_blocks_request.magnetic_element_count = magnetic_element_mask.size();
        floquet_blocks_request.saturation_magnetization_a_per_m =
            saturation_magnetization.empty() ? nullptr : saturation_magnetization.data();
        floquet_blocks_request.saturation_magnetization_count =
            saturation_magnetization.size();
        floquet_blocks_request.uniform_saturation_magnetization_a_per_m =
            payload.uniform_saturation_magnetisation_a_per_m;
        floquet_blocks_request.scalar_reduced_node = payload.scalar_reduced_node;
        floquet_blocks_request.scalar_reduced_node_count = payload.scalar_reduced_node_count;
        floquet_blocks_request.magnetic_reduced_node = payload.magnetic_reduced_node;
        floquet_blocks_request.magnetic_reduced_node_count = payload.magnetic_reduced_node_count;
        floquet_blocks_request.periodic_pairs = floquet_periodic_pairs;
        floquet_blocks_request.periodic_pair_count = floquet_periodic_pair_count;
        floquet_blocks_request.k_rad_per_m = *floquet_k_rad_per_m;
        switch (boundary_kind) {
        case PoissonAirboxBoundaryKind::robin:
            floquet_blocks_request.boundary_kind = FloquetAirboxBoundaryKind::robin;
            break;
        case PoissonAirboxBoundaryKind::dirichlet:
            floquet_blocks_request.boundary_kind = FloquetAirboxBoundaryKind::dirichlet;
            break;
        case PoissonAirboxBoundaryKind::pure_neumann:
            floquet_blocks_request.boundary_kind = FloquetAirboxBoundaryKind::pure_neumann;
            break;
        default:
            // Keep the request's zero value so the Floquet operator rejects
            // an impossible or future boundary kind before assembly.
            break;
        }
        floquet_blocks_request.robin_beta = payload.robin_beta;
        floquet_blocks_request.robin_boundary_marker =
            boundary_marker.Size() > 0 ? &boundary_marker : nullptr;

        FloquetAirboxSharedDomainBlockResult floquet_blocks{};
        const FrequencyDomainStatus block_status =
            assemble_floquet_airbox_shared_domain_blocks(
                floquet_blocks_request,
                &floquet_blocks);
        if (block_status != FrequencyDomainStatus::ok) {
            copy_error(out_result->error_message, floquet_blocks.error_message);
            out_result->status = block_status;
            return block_status;
        }
        /*
         * Assemble the static magnetic blocks through the same shared-domain
         * importer and phase constraint as the scalar blocks.  This is the
         * ownership boundary for the scalable path: no Rust-side dense K/G
         * descriptor is accepted, and no dense dynamic demagnetisation block
         * is needed to produce the sparse operator below.
         */
        request.magnetic_phase_constraint = floquet_blocks.tangent_constraint.get();
        const FrequencyDomainStatus static_status =
            assemble_poisson_airbox_shared_domain(request, out_result);
        if (static_status != FrequencyDomainStatus::ok) {
            return static_status;
        }
        // Retain the unprojected magnetic stiffness for an independent
        // full-field residual after the eigensolver returns. The static
        // assembler has finished consuming this owner at this point.
        out_result->floquet_full_a_qq = std::move(native_magnetic_a_qq);

        // The k=0 assembler resets the output record, so publish probes only
        // after it has produced the phase-constrained Floquet tangent blocks.
        out_result->floquet_uniform_transverse_probe_q_y =
            std::move(floquet_blocks.uniform_transverse_probe_q_y);
        out_result->floquet_uniform_transverse_probe_q_z =
            std::move(floquet_blocks.uniform_transverse_probe_q_z);
        if (out_result->floquet_uniform_transverse_probe_q_y.size() !=
                out_result->floquet_a_qq.row_count ||
            out_result->floquet_uniform_transverse_probe_q_z.size() !=
                out_result->floquet_a_qq.row_count) {
            copy_error(
                out_result->error_message,
                "Floquet shared-domain demag probe vectors do not match the tangent operator size");
            out_result->status = FrequencyDomainStatus::operator_error;
            return out_result->status;
        }

        PoissonAirboxSharedDomainComplexCsrMatrix scalar_operator{};
        PoissonAirboxSharedDomainComplexCsrMatrix scalar_constraint{};
        PoissonAirboxSharedDomainComplexCsrMatrix tangent_source{};
        PoissonAirboxSharedDomainComplexCsrMatrix tangent_constraint{};
        PoissonAirboxSharedDomainComplexCsrMatrix scalar_constraint_adjoint{};
        PoissonAirboxSharedDomainComplexCsrMatrix scalar_operator_times_constraint{};
        PoissonAirboxSharedDomainComplexCsrMatrix source_times_constraint{};
        PoissonAirboxSharedDomainComplexCsrMatrix a_qphi{};
        if (!copy_mfem_complex_matrix(
                *floquet_blocks.scalar_operator,
                scalar_operator,
                error) ||
            !copy_mfem_complex_matrix(
                *floquet_blocks.scalar_constraint,
                scalar_constraint,
                error) ||
            !copy_mfem_complex_matrix(
                *floquet_blocks.tangent_source,
                tangent_source,
                error) ||
            !copy_mfem_complex_matrix(
                *floquet_blocks.tangent_constraint,
                tangent_constraint,
                error) ||
            !complex_csr_conjugate_transpose(
                scalar_constraint,
                scalar_constraint_adjoint,
                error) ||
            !complex_csr_multiply(
                scalar_operator,
                scalar_constraint,
                scalar_operator_times_constraint,
                error) ||
            !complex_csr_multiply(
                scalar_constraint_adjoint,
                scalar_operator_times_constraint,
                out_result->floquet_p,
                error)) {
            copy_error(out_result->error_message, error.c_str());
            out_result->status = FrequencyDomainStatus::operator_error;
            return out_result->status;
        }
        // The weak Poisson equation is P phi = S q, while the modal
        // descriptor is A_phiq q + P phi = 0.  Therefore A_phiq = -S.
        // Apply the descriptor sign before either Floquet constraint is
        // projected so the reconstructed physical potential keeps its sign.
        for (auto &value : tangent_source.values) {
            value = -value;
        }
        if (!complex_csr_multiply(
                tangent_source,
                tangent_constraint,
                source_times_constraint,
                error) ||
            !complex_csr_multiply(
                scalar_constraint_adjoint,
                source_times_constraint,
                out_result->floquet_a_phiq,
                error) ||
            !complex_csr_conjugate_transpose(
                out_result->floquet_a_phiq,
                a_qphi,
                error)) {
            copy_error(out_result->error_message, error.c_str());
            out_result->status = FrequencyDomainStatus::operator_error;
            return out_result->status;
        }
        // The demag Schur complement D = -A_qphi * P^-1 * A_phiq must be a
        // positive semidefinite representation of the magnetostatic
        // self-energy.  complex_csr_conjugate_transpose only produces the
        // bare adjoint A_phiq^H; the reciprocal feedback block additionally
        // carries a -mu0 factor (matching the k=0 lane's
        // -mu0 * ms / gamma0 * torque_projection assembly above, where the
        // -gamma0 in torque_projection cancels against the 1/gamma0 in that
        // product, leaving -mu0), so apply it explicitly here:
        // A_qphi = -mu0 * A_phiq^H.
        for (auto &value : a_qphi.values) {
            value *= Complex(-request.mu0_T_m_A, 0.0);
        }
        out_result->floquet_a_qphi = std::move(a_qphi);
        if (out_result->floquet_a_qq.row_count == 0u ||
            out_result->floquet_b_qq.row_count == 0u ||
            out_result->floquet_p.row_count == 0u ||
            out_result->floquet_a_phiq.row_count == 0u ||
            out_result->floquet_a_qphi.row_count == 0u ||
            out_result->floquet_full_positive_tangent_mass.row_count != 2u * node_count ||
            out_result->floquet_full_positive_tangent_mass.column_count != 2u * node_count ||
            out_result->floquet_positive_tangent_mass.row_count !=
                2u * request.magnetic_reduced_node_count ||
            out_result->floquet_positive_tangent_mass.column_count !=
                2u * request.magnetic_reduced_node_count ||
            out_result->floquet_full_positive_tangent_mass.values.empty() ||
            out_result->floquet_positive_tangent_mass.values.empty() ||
            !csr_is_valid(
                out_result->floquet_full_positive_tangent_mass.view(), 2u * node_count) ||
            !complex_csr_is_valid(out_result->floquet_a_qq) ||
            !complex_csr_is_valid(out_result->floquet_b_qq) ||
            !complex_csr_is_valid(out_result->floquet_p) ||
            !complex_csr_is_valid(out_result->floquet_a_phiq) ||
            !complex_csr_is_valid(out_result->floquet_a_qphi) ||
            !complex_csr_is_valid(out_result->floquet_positive_tangent_mass)) {
            copy_error(
                out_result->error_message,
                "Floquet shared-domain sparse block assembly returned an invalid block");
            out_result->status = FrequencyDomainStatus::operator_error;
            return out_result->status;
        }
        out_result->floquet_sparse_operator_ready = true;

        if (boundary_kind == PoissonAirboxBoundaryKind::pure_neumann) {
            // A pure-Neumann Floquet scalar block is handled by the actual
            // phase-constrained P(k) factorization and its original residual.
            // A universal |k|*L cutoff is not a valid invertibility test:
            // phase equivalence depends on the periodic lattice vectors, and
            // the conditioning also depends on the assembled mesh/operator.
            // Never carry the k=0 mean-zero gauge into this Floquet block.
            out_result->phi_mean_weights.clear();
        }

        FloquetAirboxDynamicDemagKProblem floquet_problem{};
        floquet_problem.scalar_operator = floquet_blocks.scalar_operator.get();
        floquet_problem.scalar_constraint = floquet_blocks.scalar_constraint.get();
        floquet_problem.tangent_source = floquet_blocks.tangent_source.get();
        floquet_problem.tangent_source_convention =
            FloquetAirboxTangentSourceConvention::weak_poisson_rhs;
        floquet_problem.tangent_constraint = floquet_blocks.tangent_constraint.get();
        floquet_problem.k_rad_per_m = *floquet_k_rad_per_m;
        floquet_problem.qphi_feedback_scale = -request.mu0_T_m_A;
        floquet_problem.gauge_policy = FloquetDynamicDemagKGaugePolicy::require_invertible;
        floquet_problem.workspace_budget_bytes = 256ull * 1024ull * 1024ull;
        if (materialize_dense_floquet) {
            const FrequencyDomainStatus dynamic_status =
                assemble_floquet_airbox_dynamic_demag_k(
                    floquet_problem,
                    out_floquet_dynamic_demag_k);
            if (dynamic_status != FrequencyDomainStatus::ok) {
                copy_error(
                    out_result->error_message,
                    out_floquet_dynamic_demag_k->diagnostics.error_message);
                out_result->status = dynamic_status;
                return dynamic_status;
            }
        }
        out_result->floquet_tangent_frames = std::move(tangent_frames);
        out_result->floquet_periodic_pairs.reserve(
            static_cast<std::size_t>(floquet_periodic_pair_count));
        for (std::uint64_t index = 0u; index < floquet_periodic_pair_count; ++index) {
            const FrequencyDomainFloquetPeriodicPair &pair = floquet_periodic_pairs[index];
            out_result->floquet_periodic_pairs.push_back(FloquetDescriptorPeriodicPair{
                pair.node_a,
                pair.node_b,
                {pair.translation_m[0], pair.translation_m[1], pair.translation_m[2]},
                payload.magnetic_reduced_node[pair.node_a] != kInactiveMagneticClass});
        }
        out_result->floquet_k_rad_per_m = *floquet_k_rad_per_m;
        out_result->floquet_full_field_blocks = std::move(floquet_blocks);
        // The nonzero-k route deliberately does not populate the legacy K0
        // CSR blocks above.  Mark the result explicitly so a future caller
        // cannot mistake an otherwise successful dynamic provider for a K0
        // assembly with empty matrices.
        std::strncpy(
            out_result->assembly_kind,
            materialize_dense_floquet
                ? "floquet_dynamic_demag_k"
                : "floquet_shared_domain_sparse_matshell",
            sizeof(out_result->assembly_kind) - 1u);
        out_result->assembly_kind[sizeof(out_result->assembly_kind) - 1u] = '\0';
        out_result->status = FrequencyDomainStatus::ok;
        return out_result->status;
    } catch (const std::exception &exception) {
        copy_error(out_result->error_message, exception.what());
    } catch (...) {
        copy_error(out_result->error_message, "shared-domain modal payload import failed");
    }
    out_result->status = FrequencyDomainStatus::operator_error;
    return out_result->status;
}

} // namespace fullmag::fem::frequency_domain

#endif
