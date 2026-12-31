#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "cpu/mfem/interactions/curved_poisson.hpp"
#include "cpu/frequency_domain/floquet_airbox_operator.hpp"
#include "cpu/frequency_domain/floquet_k_classification.hpp"
#include "cpu/frequency_domain/mfem_linearized_operator.hpp"

#include <cstring>

#if FULLMAG_HAS_MFEM_STACK

#include "context.hpp"
#include "fem_common.hpp"
#include "dmi_weak_residual.hpp"
#include "core/cubic_anisotropy_derivatives.hpp"
#include "core/fem_mesh.hpp"
#include "core/petsc_slepc_runtime.hpp"
#include "cpu/mfem/interactions/periodic_potential_classes.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "core/fem_marker_map.hpp"
#include "frequency_domain/canonical_digest.hpp"
#include "frequency_domain/linearization_state.hpp"
#include "frequency_domain/mesh_symmetry_certificate.hpp"

#if FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/modal_poisson_lu.hpp"
#include <petscksp.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdio>
#include <deque>
#include <limits>
#include <map>
#ifdef _OPENMP
#include <omp.h>
#endif
#include <memory>
#include <mutex>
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
constexpr char kFrequencyDomainCurvedQuadraturePolicy[] =
    "tet10_duffy_volume7_face8_adaptive_diffusion_v1";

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
    std::uint64_t element_count,
    const char *policy)
{
    std::string json =
        "{\"schema_version\":\"poisson_airbox_shared_domain_quadrature.v1\","
        "\"policy\":\"" + std::string(policy) +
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
    mfem::Mesh &mesh, const mfem::FiniteElement &finite_element)
{
    if (poisson_curved(mesh)) return curved_tet_rule<5>();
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
    struct Row {
        std::vector<std::uint32_t> cols{};
        std::vector<double> vals{};
    };

    std::uint64_t row_count = 0;
    std::uint64_t column_count = 0;
    std::vector<Row> rows{};

    SparseAccumulator(std::uint64_t rows_in, std::uint64_t columns_in)
        : row_count(rows_in)
        , column_count(columns_in)
        , rows(static_cast<std::size_t>(rows_in))
    {
    }

    void reserve(std::size_t /*expected_entries*/) {}

    void add(std::uint64_t row, std::uint64_t column, double value)
    {
        if (value == 0.0) {
            return;
        }
        if (row >= row_count || column >= column_count ||
            row > std::numeric_limits<std::uint32_t>::max() ||
            column > std::numeric_limits<std::uint32_t>::max()) {
            throw std::out_of_range("shared-domain CSR entry is out of range");
        }
        Row &target = rows[static_cast<std::size_t>(row)];
        const auto col = static_cast<std::uint32_t>(column);
        const auto it = std::lower_bound(target.cols.begin(), target.cols.end(), col);
        const auto idx = static_cast<std::size_t>(it - target.cols.begin());
        if (it != target.cols.end() && *it == col) {
            target.vals[idx] += value;
        } else {
            target.cols.insert(it, col);
            target.vals.insert(
                target.vals.begin() + static_cast<std::ptrdiff_t>(idx),
                value);
        }
    }

    void finish(PoissonAirboxSharedDomainCsrMatrix &out) const
    {
        out = PoissonAirboxSharedDomainCsrMatrix{};
        out.row_count = row_count;
        out.column_count = column_count;
        const std::size_t nrows = rows.size();
        out.row_offsets.assign(nrows + 1u, 0u);
        std::uint64_t total_nnz = 0u;
        for (std::size_t r = 0u; r < nrows; ++r) {
            const Row &row = rows[r];
            for (std::size_t k = 0u; k < row.cols.size(); ++k) {
                const double value = row.vals[k];
                if (value == 0.0) {
                    continue;
                }
                if (!std::isfinite(value)) {
                    throw std::invalid_argument(
                        "shared-domain CSR assembly produced a non-finite value");
                }
                ++total_nnz;
            }
            if (total_nnz > std::numeric_limits<std::uint32_t>::max()) {
                throw std::overflow_error("shared-domain CSR nnz exceeds uint32 range");
            }
            out.row_offsets[r + 1u] = static_cast<std::uint32_t>(total_nnz);
        }
        out.column_indices.resize(static_cast<std::size_t>(total_nnz));
        out.values.resize(static_cast<std::size_t>(total_nnz));
        std::size_t write = 0u;
        for (std::size_t r = 0u; r < nrows; ++r) {
            const Row &row = rows[r];
            for (std::size_t k = 0u; k < row.cols.size(); ++k) {
                const double value = row.vals[k];
                if (value == 0.0) {
                    continue;
                }
                out.column_indices[write] = row.cols[k];
                out.values[write] = value;
                ++write;
            }
        }
    }
};

using Complex = std::complex<double>;

struct ComplexSparseAccumulator {
    struct Triplet {
        std::uint32_t row;
        std::uint32_t col;
        Complex value;
    };

    std::uint64_t row_count = 0;
    std::uint64_t column_count = 0;
    std::vector<Triplet> triplets{};

    ComplexSparseAccumulator(std::uint64_t rows_in, std::uint64_t columns_in)
        : row_count(rows_in)
        , column_count(columns_in)
    {
    }

    void reserve(std::size_t expected_entries)
    {
        triplets.reserve(expected_entries);
    }

    void add(std::uint64_t row, std::uint64_t column, Complex value)
    {
        if (row >= row_count || column >= column_count ||
            row > std::numeric_limits<std::uint32_t>::max() ||
            column > std::numeric_limits<std::uint32_t>::max()) {
            throw std::out_of_range("shared-domain complex CSR entry is out of range");
        }
        if (value == Complex{}) {
            return;
        }
        triplets.push_back(Triplet{
            static_cast<std::uint32_t>(row),
            static_cast<std::uint32_t>(column),
            value,
        });
    }

    void finish(PoissonAirboxSharedDomainComplexCsrMatrix &out) const
    {
        out = PoissonAirboxSharedDomainComplexCsrMatrix{};
        out.row_count = row_count;
        out.column_count = column_count;
        const std::size_t rows = static_cast<std::size_t>(row_count);
        out.row_offsets.assign(rows + 1u, 0u);
        if (triplets.empty()) {
            return;
        }

        std::vector<std::uint64_t> offsets(rows + 1u, 0u);
        for (const auto &t : triplets) {
            ++offsets[static_cast<std::size_t>(t.row) + 1u];
        }
        for (std::size_t r = 1u; r <= rows; ++r) {
            offsets[r] += offsets[r - 1u];
        }

        struct ColVal {
            std::uint32_t col;
            Complex value;
        };
        std::vector<ColVal> buckets(triplets.size());
        {
            std::vector<std::uint64_t> cursor(offsets.begin(), offsets.end() - 1);
            for (const auto &t : triplets) {
                const std::uint64_t dst = cursor[static_cast<std::size_t>(t.row)]++;
                buckets[static_cast<std::size_t>(dst)] = ColVal{t.col, t.value};
            }
        }

        std::vector<std::uint32_t> row_nnz(rows, 0u);
        std::vector<std::uint8_t> row_nonfinite(rows, 0u);
#ifdef _OPENMP
#pragma omp parallel for schedule(static, 256) num_threads(std::min(omp_get_max_threads(), 8)) if (buckets.size() >= 250000u)
#endif
        for (std::ptrdiff_t r_idx = 0; r_idx < static_cast<std::ptrdiff_t>(rows); ++r_idx) {
            const std::size_t r = static_cast<std::size_t>(r_idx);
            const std::uint64_t begin = offsets[r];
            const std::uint64_t end = offsets[r + 1u];
            if (begin == end) {
                continue;
            }
            std::stable_sort(
                buckets.data() + begin,
                buckets.data() + end,
                [](const ColVal &a, const ColVal &b) { return a.col < b.col; });
            std::uint64_t write = begin;
            std::uint64_t read = begin;
            while (read < end) {
                const std::uint32_t col = buckets[static_cast<std::size_t>(read)].col;
                Complex sum{};
                while (read < end && buckets[static_cast<std::size_t>(read)].col == col) {
                    sum += buckets[static_cast<std::size_t>(read++)].value;
                }
                if (sum == Complex{}) {
                    continue;
                }
                if (!std::isfinite(sum.real()) || !std::isfinite(sum.imag())) {
                    row_nonfinite[r] = 1u;
                    break;
                }
                buckets[static_cast<std::size_t>(write++)] = ColVal{col, sum};
            }
            row_nnz[r] = static_cast<std::uint32_t>(write - begin);
        }

        for (std::size_t r = 0u; r < rows; ++r) {
            if (row_nonfinite[r] != 0u) {
                throw std::invalid_argument(
                    "shared-domain complex CSR assembly produced a non-finite value");
            }
        }
        std::uint64_t total_nnz = 0u;
        for (std::size_t r = 0u; r < rows; ++r) {
            total_nnz += row_nnz[r];
            if (total_nnz > std::numeric_limits<std::uint32_t>::max()) {
                throw std::overflow_error(
                    "shared-domain complex CSR nnz exceeds uint32 range");
            }
            out.row_offsets[r + 1u] = static_cast<std::uint32_t>(total_nnz);
        }
        out.column_indices.resize(static_cast<std::size_t>(total_nnz));
        out.values.resize(static_cast<std::size_t>(total_nnz));
#ifdef _OPENMP
#pragma omp parallel for schedule(static, 256) num_threads(std::min(omp_get_max_threads(), 8)) if (total_nnz >= 250000u)
#endif
        for (std::ptrdiff_t r_idx = 0; r_idx < static_cast<std::ptrdiff_t>(rows); ++r_idx) {
            const std::size_t r = static_cast<std::size_t>(r_idx);
            const std::uint32_t count = row_nnz[r];
            if (count == 0u) {
                continue;
            }
            const std::uint64_t src_base = offsets[r];
            const std::uint32_t dst_base = out.row_offsets[r];
            for (std::uint32_t k = 0u; k < count; ++k) {
                const auto &e = buckets[static_cast<std::size_t>(src_base + k)];
                out.column_indices[dst_base + k] = e.col;
                out.values[dst_base + k] = e.value;
            }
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
        accumulator.reserve(
            static_cast<std::size_t>(real.NumNonZeroElems()) +
            static_cast<std::size_t>(imaginary.NumNonZeroElems()));
        const bool real_finalized =
            real.Finalized() && real.GetI() != nullptr &&
            (real.NumNonZeroElems() == 0 || (real.GetJ() != nullptr && real.GetData() != nullptr));
        const bool imag_finalized =
            imaginary.Finalized() && imaginary.GetI() != nullptr &&
            (imaginary.NumNonZeroElems() == 0 ||
             (imaginary.GetJ() != nullptr && imaginary.GetData() != nullptr));
        if (real_finalized && imag_finalized) {
            const int *ri = real.GetI();
            const int *rj = real.GetJ();
            const double *rd = real.GetData();
            const int *ii = imaginary.GetI();
            const int *ij = imaginary.GetJ();
            const double *id = imaginary.GetData();
            for (int row = 0; row < real.Height(); ++row) {
                for (int index = ri[row]; index < ri[row + 1]; ++index) {
                    if (rj[index] < 0) {
                        error = "Floquet MFEM complex block has a negative column index";
                        return false;
                    }
                    accumulator.add(
                        static_cast<std::uint64_t>(row),
                        static_cast<std::uint64_t>(rj[index]),
                        Complex(rd[index], 0.0));
                }
                for (int index = ii[row]; index < ii[row + 1]; ++index) {
                    if (ij[index] < 0) {
                        error = "Floquet MFEM complex block has a negative column index";
                        return false;
                    }
                    accumulator.add(
                        static_cast<std::uint64_t>(row),
                        static_cast<std::uint64_t>(ij[index]),
                        Complex(0.0, id[index]));
                }
            }
        } else {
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
        bool strictly_sorted_nonzero = true;
        for (std::uint64_t row = 0u; row < source.row_count && strictly_sorted_nonzero; ++row) {
            const std::uint32_t begin = source.row_offsets[row];
            const std::uint32_t end = source.row_offsets[row + 1u];
            for (std::uint32_t entry = begin; entry < end; ++entry) {
                if (source.values[entry] == 0.0 ||
                    (entry > begin &&
                     source.column_indices[entry] <= source.column_indices[entry - 1u])) {
                    strictly_sorted_nonzero = false;
                    break;
                }
            }
        }
        if (strictly_sorted_nonzero) {
            out = PoissonAirboxSharedDomainComplexCsrMatrix{};
            out.row_count = source.row_count;
            out.column_count = source.column_count;
            out.row_offsets.assign(
                source.row_offsets,
                source.row_offsets + static_cast<std::size_t>(source.row_count + 1u));
            out.column_indices.assign(
                source.column_indices,
                source.column_indices + static_cast<std::size_t>(source.values_len));
            out.values.resize(static_cast<std::size_t>(source.values_len));
            for (std::size_t entry = 0u; entry < static_cast<std::size_t>(source.values_len); ++entry) {
                out.values[entry] = Complex(source.values[entry], 0.0);
            }
            return true;
        }
        ComplexSparseAccumulator accumulator(source.row_count, source.column_count);
        accumulator.reserve(static_cast<std::size_t>(source.values_len));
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
        const std::size_t out_rows = static_cast<std::size_t>(source.column_count);
        bool strictly_sorted_nonzero = true;
        for (std::uint64_t row = 0u; row < source.row_count && strictly_sorted_nonzero; ++row) {
            const std::uint32_t begin = source.row_offsets[static_cast<std::size_t>(row)];
            const std::uint32_t end = source.row_offsets[static_cast<std::size_t>(row + 1u)];
            for (std::uint32_t entry = begin; entry < end; ++entry) {
                if (source.values[entry] == Complex{} ||
                    (entry > begin &&
                     source.column_indices[entry] <= source.column_indices[entry - 1u])) {
                    strictly_sorted_nonzero = false;
                    break;
                }
            }
        }
        if (strictly_sorted_nonzero &&
            source.row_count <= std::numeric_limits<std::uint32_t>::max()) {
            out = PoissonAirboxSharedDomainComplexCsrMatrix{};
            out.row_count = source.column_count;
            out.column_count = source.row_count;
            out.row_offsets.assign(out_rows + 1u, 0u);
            for (std::uint32_t col : source.column_indices) {
                ++out.row_offsets[static_cast<std::size_t>(col) + 1u];
            }
            for (std::size_t r = 1u; r <= out_rows; ++r) {
                out.row_offsets[r] += out.row_offsets[r - 1u];
            }
            const std::size_t nnz = source.values.size();
            out.column_indices.resize(nnz);
            out.values.resize(nnz);
            std::vector<std::uint32_t> cursor(
                out.row_offsets.begin(), out.row_offsets.end() - 1);
            // Visiting source rows in ascending order guarantees strictly
            // increasing transposed column indices in every output row.
            for (std::uint64_t row = 0u; row < source.row_count; ++row) {
                const std::uint32_t row_u32 = static_cast<std::uint32_t>(row);
                const std::uint32_t begin = source.row_offsets[static_cast<std::size_t>(row)];
                const std::uint32_t end = source.row_offsets[static_cast<std::size_t>(row + 1u)];
                for (std::uint32_t entry = begin; entry < end; ++entry) {
                    const std::uint32_t dst_row = source.column_indices[entry];
                    const std::uint32_t pos = cursor[static_cast<std::size_t>(dst_row)]++;
                    out.column_indices[pos] = row_u32;
                    out.values[pos] = std::conj(source.values[entry]);
                }
            }
            return true;
        }
        ComplexSparseAccumulator accumulator(source.column_count, source.row_count);
        accumulator.reserve(source.values.size());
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

struct MonomialConstraintMap {
    std::vector<std::uint32_t> col;
    std::vector<Complex> val;
    std::uint64_t reduced_cols = 0u;
};

// Detects periodic/Floquet phase constraint matrices where every row maps to
// at most one reduced column (with a single complex phase factor).
bool extract_monomial_constraint(
    const PoissonAirboxSharedDomainComplexCsrMatrix &constraint,
    MonomialConstraintMap &out)
{
    if (!complex_csr_is_valid(constraint) ||
        constraint.column_count > std::numeric_limits<std::uint32_t>::max()) {
        return false;
    }
    const std::size_t rows = static_cast<std::size_t>(constraint.row_count);
    out.col.assign(rows, kInactiveMagneticClass);
    out.val.assign(rows, Complex{});
    out.reduced_cols = constraint.column_count;
    for (std::size_t r = 0u; r < rows; ++r) {
        const std::uint32_t begin = constraint.row_offsets[r];
        const std::uint32_t end = constraint.row_offsets[r + 1u];
        if (end - begin > 1u) {
            return false;
        }
        if (end - begin == 1u) {
            out.col[r] = constraint.column_indices[begin];
            out.val[r] = constraint.values[begin];
        }
    }
    return true;
}

// Fast single-pass L^H * M * R when L and R are monomial phase constraints.
bool project_complex_csr_by_constraints(
    const PoissonAirboxSharedDomainComplexCsrMatrix &left_constraint,
    const PoissonAirboxSharedDomainComplexCsrMatrix &matrix,
    const PoissonAirboxSharedDomainComplexCsrMatrix &right_constraint,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    if (!complex_csr_is_valid(left_constraint) ||
        !complex_csr_is_valid(matrix) ||
        !complex_csr_is_valid(right_constraint) ||
        left_constraint.row_count != matrix.row_count ||
        right_constraint.row_count != matrix.column_count) {
        error = "Floquet phase projection shape mismatch";
        return false;
    }
    MonomialConstraintMap left_map{};
    MonomialConstraintMap right_map{};
    if (extract_monomial_constraint(left_constraint, left_map) &&
        extract_monomial_constraint(right_constraint, right_map)) {
        try {
            ComplexSparseAccumulator accumulator(left_map.reduced_cols, right_map.reduced_cols);
            accumulator.reserve(matrix.values.size());
            for (std::uint64_t r = 0u; r < matrix.row_count; ++r) {
                const std::uint32_t out_row = left_map.col[static_cast<std::size_t>(r)];
                if (out_row == kInactiveMagneticClass) {
                    continue;
                }
                const Complex left_conj = std::conj(left_map.val[static_cast<std::size_t>(r)]);
                const std::uint32_t begin = matrix.row_offsets[static_cast<std::size_t>(r)];
                const std::uint32_t end = matrix.row_offsets[static_cast<std::size_t>(r + 1u)];
                for (std::uint32_t e = begin; e < end; ++e) {
                    const std::uint32_t c = matrix.column_indices[e];
                    const std::uint32_t out_col = right_map.col[static_cast<std::size_t>(c)];
                    if (out_col == kInactiveMagneticClass) {
                        continue;
                    }
                    accumulator.add(
                        out_row,
                        out_col,
                        left_conj * (matrix.values[e] * right_map.val[static_cast<std::size_t>(c)]));
                }
            }
            accumulator.finish(out);
            return true;
        } catch (const std::exception &exception) {
            error = exception.what();
            return false;
        }
    }
    PoissonAirboxSharedDomainComplexCsrMatrix right_applied{};
    PoissonAirboxSharedDomainComplexCsrMatrix left_adjoint{};
    return complex_csr_multiply(matrix, right_constraint, right_applied, error) &&
        complex_csr_conjugate_transpose(left_constraint, left_adjoint, error) &&
        complex_csr_multiply(left_adjoint, right_applied, out, error);
}

bool project_real_csr_with_complex_constraint(
    const CsrMatrixView &full_matrix,
    const PoissonAirboxSharedDomainComplexCsrMatrix &constraint,
    PoissonAirboxSharedDomainComplexCsrMatrix &out,
    std::string &error)
{
    MonomialConstraintMap map{};
    if (full_matrix.row_count == constraint.row_count &&
        full_matrix.column_count == constraint.row_count &&
        full_matrix.row_offsets != nullptr &&
        full_matrix.row_offsets_len == full_matrix.row_count + 1u &&
        full_matrix.column_indices_len == full_matrix.values_len &&
        (full_matrix.values_len == 0u ||
         (full_matrix.column_indices != nullptr && full_matrix.values != nullptr)) &&
        extract_monomial_constraint(constraint, map)) {
        try {
            ComplexSparseAccumulator accumulator(map.reduced_cols, map.reduced_cols);
            accumulator.reserve(static_cast<std::size_t>(full_matrix.values_len));
            for (std::uint64_t r = 0u; r < full_matrix.row_count; ++r) {
                const std::uint32_t begin = full_matrix.row_offsets[r];
                const std::uint32_t end = full_matrix.row_offsets[r + 1u];
                if (begin > end || end > full_matrix.values_len) {
                    error = "shared-domain real CSR row offsets are not monotone";
                    return false;
                }
                const std::uint32_t out_row = map.col[static_cast<std::size_t>(r)];
                const Complex left_conj = std::conj(map.val[static_cast<std::size_t>(r)]);
                for (std::uint32_t e = begin; e < end; ++e) {
                    const std::uint32_t c = full_matrix.column_indices[e];
                    const double v = full_matrix.values[e];
                    if (c >= full_matrix.column_count || !std::isfinite(v)) {
                        error = "shared-domain real CSR block contains an invalid entry";
                        return false;
                    }
                    if (out_row == kInactiveMagneticClass) {
                        continue;
                    }
                    const std::uint32_t out_col = map.col[static_cast<std::size_t>(c)];
                    if (out_col == kInactiveMagneticClass) {
                        continue;
                    }
                    accumulator.add(
                        out_row,
                        out_col,
                        left_conj * (Complex(v, 0.0) * map.val[static_cast<std::size_t>(c)]));
                }
            }
            accumulator.finish(out);
            return true;
        } catch (const std::exception &exception) {
            error = exception.what();
            return false;
        }
    }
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

    try {
        MonomialConstraintMap mono_map{};
        PoissonAirboxSharedDomainComplexCsrMatrix upper_csr{};
        if (extract_monomial_constraint(constraint, mono_map)) {
            ComplexSparseAccumulator upper(mono_map.reduced_cols, mono_map.reduced_cols);
            upper.reserve(static_cast<std::size_t>(full_mass.values_len));
            for (std::uint64_t r = 0u; r < full_mass.row_count; ++r) {
                const std::uint32_t out_row = mono_map.col[static_cast<std::size_t>(r)];
                if (out_row == kInactiveMagneticClass) {
                    continue;
                }
                const Complex left_conj = std::conj(mono_map.val[static_cast<std::size_t>(r)]);
                for (std::uint32_t e = full_mass.row_offsets[r];
                     e < full_mass.row_offsets[r + 1u];
                     ++e) {
                    const std::uint32_t c = full_mass.column_indices[e];
                    const std::uint32_t out_col = mono_map.col[static_cast<std::size_t>(c)];
                    if (out_col == kInactiveMagneticClass || out_col < out_row) {
                        continue;
                    }
                    upper.add(
                        out_row,
                        out_col,
                        left_conj * (Complex(full_mass.values[e], 0.0) *
                                     mono_map.val[static_cast<std::size_t>(c)]));
                }
            }
            upper.finish(upper_csr);
        } else {
            PoissonAirboxSharedDomainComplexCsrMatrix full_complex{};
            PoissonAirboxSharedDomainComplexCsrMatrix constrained{};
            PoissonAirboxSharedDomainComplexCsrMatrix adjoint{};
            if (!copy_real_csr_as_complex(full_mass, full_complex, error) ||
                !complex_csr_multiply(full_complex, constraint, constrained, error) ||
                !complex_csr_conjugate_transpose(constraint, adjoint, error)) {
                return false;
            }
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
            upper.finish(upper_csr);
        }

        ComplexSparseAccumulator hermitian(upper_csr.row_count, upper_csr.column_count);
        hermitian.reserve(upper_csr.values.size() * 2u);
        for (std::uint64_t row = 0u; row < upper_csr.row_count; ++row) {
            const std::uint32_t begin = upper_csr.row_offsets[static_cast<std::size_t>(row)];
            const std::uint32_t end = upper_csr.row_offsets[static_cast<std::size_t>(row + 1u)];
            const std::uint32_t row_u32 = static_cast<std::uint32_t>(row);
            const auto diag_it = std::lower_bound(
                upper_csr.column_indices.begin() + begin,
                upper_csr.column_indices.begin() + end,
                row_u32);
            if (diag_it == upper_csr.column_indices.begin() + end || *diag_it != row_u32) {
                error = "Floquet positive tangent mass projection has a non-positive diagonal";
                return false;
            }
            const Complex diag_val =
                upper_csr.values[static_cast<std::size_t>(diag_it - upper_csr.column_indices.begin())];
            if (!std::isfinite(diag_val.real()) ||
                !std::isfinite(diag_val.imag()) ||
                !(diag_val.real() > 0.0)) {
                error = "Floquet positive tangent mass projection has a non-positive diagonal";
                return false;
            }
            const double diagonal_scale = std::max(
                std::abs(diag_val.real()),
                std::abs(diag_val.imag()));
            if (std::abs(diag_val.imag()) >
                64.0 * std::numeric_limits<double>::epsilon() * diagonal_scale) {
                error = "Floquet positive tangent mass diagonal is not real to roundoff";
                return false;
            }
            for (std::uint32_t e = begin; e < end; ++e) {
                const std::uint32_t column = upper_csr.column_indices[e];
                Complex value = upper_csr.values[e];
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
    char error_message[256],
    bool has_interactions_extension = false) noexcept
{
    const std::uint32_t known_terms =
        FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_KNOWN_TERMS |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_IEC |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DAMPING;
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
        const bool has_legacy_uniaxial =
            descriptor.uniaxial_axis_xyz != nullptr ||
            descriptor.uniaxial_axis_xyz_count != 0u ||
            descriptor.uniaxial_anisotropy_field_a_per_m != nullptr ||
            descriptor.uniaxial_anisotropy_field_count != 0u;
        if ((!has_interactions_extension || has_legacy_uniaxial) &&
            (descriptor.uniaxial_axis_xyz == nullptr ||
             descriptor.uniaxial_axis_xyz_count != 3u * expected_node_count ||
             descriptor.uniaxial_anisotropy_field_a_per_m == nullptr ||
             (descriptor.uniaxial_anisotropy_field_count != 1u &&
              descriptor.uniaxial_anisotropy_field_count != expected_node_count) ||
             !finite_span(descriptor.uniaxial_axis_xyz, descriptor.uniaxial_axis_xyz_count) ||
             !finite_span(descriptor.uniaxial_anisotropy_field_a_per_m,
                          descriptor.uniaxial_anisotropy_field_count))) {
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
        const bool has_legacy_dmi =
            descriptor.dmi_elements != nullptr || descriptor.dmi_element_count != 0u ||
            descriptor.dmi_lumped_mass != nullptr || descriptor.dmi_lumped_mass_count != 0u;
        if (!has_interactions_extension || has_legacy_dmi) {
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

void reduce_mfem_matrix_to_csr(
    const mfem::SparseMatrix &matrix,
    const std::uint32_t *row_classes,
    std::uint64_t reduced_rows,
    const std::uint32_t *column_classes,
    std::uint64_t reduced_columns,
    PoissonAirboxSharedDomainCsrMatrix &out)
{
    out = PoissonAirboxSharedDomainCsrMatrix{};
    out.row_count = reduced_rows;
    out.column_count = reduced_columns;
    const std::size_t nrows = static_cast<std::size_t>(reduced_rows);
    out.row_offsets.assign(nrows + 1u, 0u);
    if (nrows == 0u) {
        return;
    }

    const int full_rows = matrix.Height();
    const bool finalized =
        matrix.Finalized() && matrix.GetI() != nullptr &&
        (matrix.NumNonZeroElems() == 0 ||
         (matrix.GetJ() != nullptr && matrix.GetData() != nullptr));
    std::vector<std::uint64_t> offsets(nrows + 1u, 0u);
    if (finalized) {
        const int *mi = matrix.GetI();
        const int *mj = matrix.GetJ();
        const double *md = matrix.GetData();
        for (int row = 0; row < full_rows; ++row) {
            const std::uint32_t rr = row_classes[static_cast<std::size_t>(row)];
            if (rr == kInactiveMagneticClass) {
                continue;
            }
            std::uint64_t row_cnt = 0u;
            for (int k = mi[row]; k < mi[row + 1]; ++k) {
                if (md[k] != 0.0 &&
                    column_classes[static_cast<std::size_t>(mj[k])] != kInactiveMagneticClass) {
                    ++row_cnt;
                }
            }
            offsets[static_cast<std::size_t>(rr) + 1u] += row_cnt;
        }
    } else {
        mfem::Array<int> cols;
        mfem::Vector vals;
        for (int row = 0; row < full_rows; ++row) {
            const std::uint32_t rr = row_classes[static_cast<std::size_t>(row)];
            if (rr == kInactiveMagneticClass) {
                continue;
            }
            matrix.GetRow(row, cols, vals);
            std::uint64_t row_cnt = 0u;
            for (int k = 0; k < cols.Size(); ++k) {
                if (vals[k] != 0.0 &&
                    column_classes[static_cast<std::size_t>(cols[k])] != kInactiveMagneticClass) {
                    ++row_cnt;
                }
            }
            offsets[static_cast<std::size_t>(rr) + 1u] += row_cnt;
        }
    }
    for (std::size_t r = 1u; r <= nrows; ++r) {
        offsets[r] += offsets[r - 1u];
    }
    if (offsets.back() == 0u) {
        return;
    }

    struct ColVal {
        std::uint32_t col;
        double value;
    };
    std::vector<ColVal> buckets(static_cast<std::size_t>(offsets.back()));
    {
        std::vector<std::uint64_t> cursor(offsets.begin(), offsets.end() - 1);
        if (finalized) {
            const int *mi = matrix.GetI();
            const int *mj = matrix.GetJ();
            const double *md = matrix.GetData();
            for (int row = 0; row < full_rows; ++row) {
                const std::uint32_t rr = row_classes[static_cast<std::size_t>(row)];
                if (rr == kInactiveMagneticClass) {
                    continue;
                }
                std::uint64_t &dst = cursor[static_cast<std::size_t>(rr)];
                for (int k = mi[row]; k < mi[row + 1]; ++k) {
                    const double v = md[k];
                    if (v == 0.0) {
                        continue;
                    }
                    const std::uint32_t rc = column_classes[static_cast<std::size_t>(mj[k])];
                    if (rc == kInactiveMagneticClass) {
                        continue;
                    }
                    buckets[static_cast<std::size_t>(dst++)] = ColVal{rc, v};
                }
            }
        } else {
            mfem::Array<int> cols;
            mfem::Vector vals;
            for (int row = 0; row < full_rows; ++row) {
                const std::uint32_t rr = row_classes[static_cast<std::size_t>(row)];
                if (rr == kInactiveMagneticClass) {
                    continue;
                }
                matrix.GetRow(row, cols, vals);
                std::uint64_t &dst = cursor[static_cast<std::size_t>(rr)];
                for (int k = 0; k < cols.Size(); ++k) {
                    const double v = vals[k];
                    if (v == 0.0) {
                        continue;
                    }
                    const std::uint32_t rc = column_classes[static_cast<std::size_t>(cols[k])];
                    if (rc == kInactiveMagneticClass) {
                        continue;
                    }
                    buckets[static_cast<std::size_t>(dst++)] = ColVal{rc, v};
                }
            }
        }
    }

    std::vector<std::uint32_t> row_nnz(nrows, 0u);
    std::vector<std::uint8_t> row_nonfinite(nrows, 0u);
#ifdef _OPENMP
#pragma omp parallel for schedule(static, 256) num_threads(std::min(omp_get_max_threads(), 8)) if (buckets.size() >= 250000u)
#endif
    for (std::ptrdiff_t r_idx = 0; r_idx < static_cast<std::ptrdiff_t>(nrows); ++r_idx) {
        const std::size_t r = static_cast<std::size_t>(r_idx);
        const std::uint64_t begin = offsets[r];
        const std::uint64_t end = offsets[r + 1u];
        if (begin == end) {
            continue;
        }
        std::stable_sort(
            buckets.data() + begin,
            buckets.data() + end,
            [](const ColVal &a, const ColVal &b) { return a.col < b.col; });
        std::uint64_t write = begin;
        std::uint64_t read = begin;
        while (read < end) {
            const std::uint32_t col = buckets[static_cast<std::size_t>(read)].col;
            double sum = 0.0;
            while (read < end && buckets[static_cast<std::size_t>(read)].col == col) {
                sum += buckets[static_cast<std::size_t>(read++)].value;
            }
            if (sum == 0.0) {
                continue;
            }
            if (!std::isfinite(sum)) {
                row_nonfinite[r] = 1u;
                break;
            }
            buckets[static_cast<std::size_t>(write++)] = ColVal{col, sum};
        }
        row_nnz[r] = static_cast<std::uint32_t>(write - begin);
    }
    for (std::size_t r = 0u; r < nrows; ++r) {
        if (row_nonfinite[r] != 0u) {
            throw std::invalid_argument("shared-domain CSR assembly produced a non-finite value");
        }
    }
    std::uint64_t total_nnz = 0u;
    for (std::size_t r = 0u; r < nrows; ++r) {
        total_nnz += row_nnz[r];
        if (total_nnz > std::numeric_limits<std::uint32_t>::max()) {
            throw std::overflow_error("shared-domain CSR nnz exceeds uint32 range");
        }
        out.row_offsets[r + 1u] = static_cast<std::uint32_t>(total_nnz);
    }
    out.column_indices.resize(static_cast<std::size_t>(total_nnz));
    out.values.resize(static_cast<std::size_t>(total_nnz));
#ifdef _OPENMP
#pragma omp parallel for schedule(static, 256) num_threads(std::min(omp_get_max_threads(), 8)) if (total_nnz >= 250000u)
#endif
    for (std::ptrdiff_t r_idx = 0; r_idx < static_cast<std::ptrdiff_t>(nrows); ++r_idx) {
        const std::size_t r = static_cast<std::size_t>(r_idx);
        const std::uint32_t count = row_nnz[r];
        if (count == 0u) {
            continue;
        }
        const std::uint64_t src_base = offsets[r];
        const std::uint32_t dst_base = out.row_offsets[r];
        for (std::uint32_t k = 0u; k < count; ++k) {
            const auto &e = buckets[static_cast<std::size_t>(src_base + k)];
            out.column_indices[dst_base + k] = e.col;
            out.values[dst_base + k] = e.value;
        }
    }
}

void scale_transpose_real_csr(
    const PoissonAirboxSharedDomainCsrMatrix &source,
    double scale,
    PoissonAirboxSharedDomainCsrMatrix &out)
{
    out = PoissonAirboxSharedDomainCsrMatrix{};
    out.row_count = source.column_count;
    out.column_count = source.row_count;
    const std::size_t out_rows = static_cast<std::size_t>(out.row_count);
    out.row_offsets.assign(out_rows + 1u, 0u);
    const std::size_t nnz = source.values.size();
    if (nnz == 0u || scale == 0.0) {
        return;
    }
    for (std::size_t e = 0u; e < nnz; ++e) {
        if (scale * source.values[e] != 0.0) {
            ++out.row_offsets[static_cast<std::size_t>(source.column_indices[e]) + 1u];
        }
    }
    for (std::size_t r = 1u; r <= out_rows; ++r) {
        out.row_offsets[r] += out.row_offsets[r - 1u];
    }
    const std::size_t out_nnz = static_cast<std::size_t>(out.row_offsets.back());
    out.column_indices.resize(out_nnz);
    out.values.resize(out_nnz);
    std::vector<std::uint32_t> cursor(out.row_offsets.begin(), out.row_offsets.end() - 1);
    for (std::uint64_t row = 0u; row < source.row_count; ++row) {
        const std::uint32_t begin = source.row_offsets[static_cast<std::size_t>(row)];
        const std::uint32_t end = source.row_offsets[static_cast<std::size_t>(row + 1u)];
        for (std::uint32_t e = begin; e < end; ++e) {
            const double val = scale * source.values[e];
            if (val == 0.0) {
                continue;
            }
            if (!std::isfinite(val)) {
                throw std::invalid_argument("shared-domain CSR assembly produced a non-finite value");
            }
            const std::uint32_t dst_row = source.column_indices[e];
            const std::uint32_t dst = cursor[static_cast<std::size_t>(dst_row)]++;
            out.column_indices[dst] = static_cast<std::uint32_t>(row);
            out.values[dst] = val;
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
    for (std::uint64_t row = 0u; row < source.row_count; ++row) {
        const std::uint64_t row_node = row / row_stride;
        const std::uint32_t row_component = static_cast<std::uint32_t>(row % row_stride);
        const std::uint32_t reduced_row_node = row_classes[row_node];
        if (reduced_row_node == kInactiveMagneticClass) {
            continue;
        }
        const auto &src_row = source.rows[static_cast<std::size_t>(row)];
        const std::uint64_t reduced_row =
            static_cast<std::uint64_t>(reduced_row_node) * row_stride + row_component;
        for (std::size_t k = 0u; k < src_row.cols.size(); ++k) {
            const double val = src_row.vals[k];
            if (val == 0.0) {
                continue;
            }
            const std::uint64_t column = src_row.cols[k];
            const std::uint64_t column_node = column / column_stride;
            const std::uint32_t column_component =
                static_cast<std::uint32_t>(column % column_stride);
            const std::uint32_t reduced_column_node = column_classes[column_node];
            if (reduced_column_node == kInactiveMagneticClass) {
                continue;
            }
            out.add(
                reduced_row,
                static_cast<std::uint64_t>(reduced_column_node) * column_stride + column_component,
                val);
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

void add_digest_complex_matrix(
    CanonicalDigestBuilder &digest,
    const char *name,
    const PoissonAirboxSharedDomainComplexCsrMatrix &matrix)
{
    digest.add_u64(std::string(name) + ".rows", matrix.row_count);
    digest.add_u64(std::string(name) + ".columns", matrix.column_count);
    digest.add_u64(std::string(name) + ".nnz", static_cast<std::uint64_t>(matrix.values.size()));
    for (std::size_t row = 0; row < matrix.row_offsets.size(); ++row) {
        digest.add_u64(
            std::string(name) + ".row_offset[" + std::to_string(row) + "]",
            matrix.row_offsets[row]);
    }
    for (std::size_t index = 0; index < matrix.values.size(); ++index) {
        digest.add_u64(
            std::string(name) + ".column[" + std::to_string(index) + "]",
            matrix.column_indices[index]);
        digest.add_double(
            std::string(name) + ".real[" + std::to_string(index) + "]",
            matrix.values[index].real());
        digest.add_double(
            std::string(name) + ".imag[" + std::to_string(index) + "]",
            matrix.values[index].imag());
    }
}

const FullmagFemModalInteractionsExtensionV1 *extract_interactions_extension(
    const FullmagFemModalSharedDomainPayload &payload) noexcept
{
    constexpr std::size_t kV6ExtEnd =
        offsetof(FullmagFemModalSharedDomainPayload, interactions_extension) +
        sizeof(payload.interactions_extension);
    if (payload.struct_size < kV6ExtEnd) {
        return nullptr;
    }
    return payload.interactions_extension;
}

bool validate_interactions_extension(
    const FullmagFemModalInteractionsExtensionV1 *ext,
    std::uint64_t node_count,
    char error_message[256]) noexcept
{
    if (ext == nullptr) {
        return true;
    }
    constexpr std::uint64_t kKnownFlags =
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DAMPING_PERTURBATIVE_FIRST_ORDER |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2 |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1 |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG;
    if (ext->abi_version != FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_ABI_VERSION ||
        ext->struct_size < sizeof(FullmagFemModalInteractionsExtensionV1) ||
        ext->reserved0 != 0u ||
        (ext->flags & ~kKnownFlags) != 0u) {
        copy_error(error_message, "interactions_extension_v1_header_invalid");
        return false;
    }
    if ((ext->flags & FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2) != 0u &&
        (ext->flags & FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1) != 0u) {
        copy_error(error_message, "conflicting_potential_order_flags");
        return false;
    }
    const auto finite_opt_span = [&](const double *ptr, std::uint64_t count, std::uint64_t expected) {
        if (ptr == nullptr) {
            return count == 0u;
        }
        if (count != expected) {
            return false;
        }
        for (std::uint64_t i = 0u; i < count; ++i) {
            if (!std::isfinite(ptr[i])) {
                return false;
            }
        }
        return true;
    };
    const auto finite_arr3 = [](const double v[3]) {
        return std::isfinite(v[0]) && std::isfinite(v[1]) && std::isfinite(v[2]);
    };
    if (!finite_opt_span(ext->exchange_stiffness_per_node_j_per_m,
                         ext->exchange_stiffness_per_node_count, node_count) ||
        !std::isfinite(ext->uniform_ku1_j_per_m3) || !std::isfinite(ext->uniform_ku2_j_per_m3) ||
        !finite_arr3(ext->uniform_uniaxial_axis_xyz) ||
        !finite_opt_span(ext->ku1_per_node_j_per_m3, ext->ku1_per_node_count, node_count) ||
        !finite_opt_span(ext->ku2_per_node_j_per_m3, ext->ku2_per_node_count, node_count) ||
        !finite_opt_span(ext->uniaxial_axis_per_node_xyz, ext->uniaxial_axis_per_node_xyz_count, 3u * node_count) ||
        !std::isfinite(ext->uniform_kc1_j_per_m3) || !std::isfinite(ext->uniform_kc2_j_per_m3) || !std::isfinite(ext->uniform_kc3_j_per_m3) ||
        !finite_arr3(ext->cubic_axis1_xyz) || !finite_arr3(ext->cubic_axis2_xyz) ||
        !finite_opt_span(ext->kc1_per_node_j_per_m3, ext->kc1_per_node_count, node_count) ||
        !finite_opt_span(ext->kc2_per_node_j_per_m3, ext->kc2_per_node_count, node_count) ||
        !finite_opt_span(ext->kc3_per_node_j_per_m3, ext->kc3_per_node_count, node_count) ||
        !std::isfinite(ext->uniform_interfacial_dmi_j_per_m2) ||
        !std::isfinite(ext->uniform_bulk_dmi_j_per_m2) ||
        !std::isfinite(ext->uniform_rotated_interfacial_dmi_j_per_m2) ||
        !finite_arr3(ext->dmi_interface_normal_xyz) ||
        !finite_opt_span(ext->interfacial_dmi_per_node_j_per_m2, ext->interfacial_dmi_per_node_count, node_count) ||
        !finite_opt_span(ext->bulk_dmi_per_node_j_per_m2, ext->bulk_dmi_per_node_count, node_count) ||
        !std::isfinite(ext->surface_anisotropy_ks_j_per_m2) ||
        !finite_arr3(ext->surface_anisotropy_axis_xyz) ||
        !finite_arr3(ext->robin_origin_xyz) ||
        !std::isfinite(ext->static_demag_p1_transverse_torque_tolerance_a_per_m) ||
        ext->static_demag_p1_transverse_torque_tolerance_a_per_m < 0.0) {
        copy_error(error_message, "interactions_extension_v1_field_invalid");
        return false;
    }
    if ((ext->iec_pairs == nullptr && ext->iec_pair_count != 0u) ||
        (ext->iec_pairs != nullptr && ext->iec_pair_count == 0u)) {
        copy_error(error_message, "interactions_extension_v1_iec_pair_span_invalid");
        return false;
    }
    for (std::uint64_t i = 0u; i < ext->iec_pair_count; ++i) {
        const FullmagFemModalIecPair &p = ext->iec_pairs[i];
        if (p.node_a >= node_count || p.node_b >= node_count || p.node_a == p.node_b ||
            !std::isfinite(p.j1_j_per_m2) || !std::isfinite(p.j2_j_per_m2) ||
            !finite_positive(p.area_m2)) {
            copy_error(error_message, "interactions_extension_v1_iec_pair_invalid");
            return false;
        }
    }
    return true;
}

std::array<double, 3> compute_magnetic_domain_centroid(
    mfem::Mesh &mesh,
    const std::uint8_t *magnetic_element_mask,
    std::uint64_t magnetic_element_count)
{
    if (poisson_curved(mesh)) {
        return poisson_curved_centroid(mesh, magnetic_element_mask, magnetic_element_count);
    }
    double vol_sum = 0.0;
    std::array<double, 3> sum{0.0, 0.0, 0.0};
    mfem::Vector pt(3);
    const int ne = mesh.GetNE();
    for (int elem = 0; elem < ne; ++elem) {
        if (magnetic_element_mask == nullptr ||
            static_cast<std::uint64_t>(elem) >= magnetic_element_count ||
            magnetic_element_mask[static_cast<std::size_t>(elem)] == 0u) {
            continue;
        }
        mfem::ElementTransformation *tr = mesh.GetElementTransformation(elem);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(
            mesh.GetElementBaseGeometry(elem), 1);
        for (int p = 0; p < ir.GetNPoints(); ++p) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(p);
            tr->SetIntPoint(&ip);
            const double w = tr->Weight() * ip.weight;
            tr->Transform(ip, pt);
            vol_sum += w;
            for (int a = 0; a < 3; ++a) {
                sum[static_cast<std::size_t>(a)] += w * pt[a];
            }
        }
    }
    if (vol_sum > 0.0) {
        for (int a = 0; a < 3; ++a) {
            sum[static_cast<std::size_t>(a)] /= vol_sum;
        }
    }
    return sum;
}

void assemble_local_robin_boundary_matrix(
    mfem::FiniteElementSpace &scalar_space,
    const mfem::Array<int> &boundary_marker,
    const std::array<double, 3> &origin_xyz,
    double robin_local_scale,
    mfem::SparseMatrix &out_matrix)
{
    mfem::Mesh *mesh = scalar_space.GetMesh();
    const double scale = robin_local_scale > 0.0 ? robin_local_scale : 2.0;
    mfem::Array<int> bdofs;
    mfem::Vector shape;
    mfem::Vector x_pt(3);
    mfem::Vector normal(3);
    mfem::Vector elem_center(3);
    for (int be = 0; be < mesh->GetNBE(); ++be) {
        const int attr = mesh->GetBdrAttribute(be);
        if (attr <= 0 || attr > boundary_marker.Size() ||
            boundary_marker[attr - 1] == 0) {
            continue;
        }
        int adj_elem = -1;
        int adj_info = 0;
        mesh->GetBdrElementAdjacentElement(be, adj_elem, adj_info);
        if (adj_elem < 0) {
            continue;
        }
        mesh->GetElementCenter(adj_elem, elem_center);
        const mfem::FiniteElement *bfe = scalar_space.GetBE(be);
        mfem::ElementTransformation *btr = mesh->GetBdrElementTransformation(be);
        scalar_space.GetBdrElementDofs(be, bdofs);
        shape.SetSize(bdofs.Size());
        const bool curved = poisson_curved(*mesh);
        const bool flip = curved && poisson_flip_normal(*mesh, be, adj_elem);
        const auto &ir = curved ? curved_tri_rule<5>() : mfem::IntRules.Get(
            bfe->GetGeomType(), std::max(4, 2 * bfe->GetOrder() + 2));
        for (int p = 0; p < ir.GetNPoints(); ++p) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(p);
            btr->SetIntPoint(&ip);
            bfe->CalcShape(ip, shape);
            btr->Transform(ip, x_pt);
            mfem::CalcOrtho(btr->Jacobian(), normal);
            const double n_norm = normal.Norml2();
            if (!(n_norm > 0.0) || !std::isfinite(n_norm)) {
                if (curved) throw std::runtime_error("Degenerate curved Robin face");
                continue;
            }
            double n_unit[3] = {normal[0] / n_norm, normal[1] / n_norm, normal[2] / n_norm};
            const double out_dot =
                (x_pt[0] - elem_center[0]) * n_unit[0] +
                (x_pt[1] - elem_center[1]) * n_unit[1] +
                (x_pt[2] - elem_center[2]) * n_unit[2];
            if (curved ? flip : out_dot < 0.0) {
                n_unit[0] = -n_unit[0];
                n_unit[1] = -n_unit[1];
                n_unit[2] = -n_unit[2];
            }
            const double rx = x_pt[0] - origin_xyz[0];
            const double ry = x_pt[1] - origin_xyz[1];
            const double rz = x_pt[2] - origin_xyz[2];
            const double r2 = rx * rx + ry * ry + rz * rz;
            if (!(r2 > 0.0) || !std::isfinite(r2)) {
                continue;
            }
            const double r_dot_n = rx * n_unit[0] + ry * n_unit[1] + rz * n_unit[2];
            const double beta_local = scale * std::max(0.0, r_dot_n / r2);
            if (!(beta_local > 0.0) || !std::isfinite(beta_local)) {
                continue;
            }
            const double w = btr->Weight() * ip.weight * beta_local;
            for (int i = 0; i < bdofs.Size(); ++i) {
                const int ri = bdofs[i] >= 0 ? bdofs[i] : -1 - bdofs[i];
                const double si = bdofs[i] >= 0 ? 1.0 : -1.0;
                for (int j = 0; j < bdofs.Size(); ++j) {
                    const int cj = bdofs[j] >= 0 ? bdofs[j] : -1 - bdofs[j];
                    const double sj = bdofs[j] >= 0 ? 1.0 : -1.0;
                    out_matrix.Add(ri, cj, w * si * sj * shape[i] * shape[j]);
                }
            }
        }
    }
    out_matrix.Finalize();
}

struct StaticDemagP1CacheEntry {
    std::string key;
    std::vector<double> h_demag_xyz;
};

struct StaticDemagP1Cache {
    static constexpr std::size_t kMaxEntries = 8u;
    std::mutex mutex;
    std::deque<StaticDemagP1CacheEntry> entries;

    bool lookup(const std::string &key, std::vector<double> &out)
    {
        std::lock_guard<std::mutex> lock(mutex);
        for (const auto &entry : entries) {
            if (entry.key == key) {
                out = entry.h_demag_xyz;
                return true;
            }
        }
        return false;
    }

    void store(std::string key, const std::vector<double> &values)
    {
        std::lock_guard<std::mutex> lock(mutex);
        for (auto &entry : entries) {
            if (entry.key == key) {
                entry.h_demag_xyz = values;
                return;
            }
        }
        if (entries.size() >= kMaxEntries) {
            entries.pop_front();
        }
        entries.push_back(StaticDemagP1CacheEntry{std::move(key), values});
    }
};

StaticDemagP1Cache &static_demag_p1_cache()
{
    static StaticDemagP1Cache cache;
    return cache;
}

bool solve_static_demag_p1_linear_system(
    mfem::SparseMatrix &p_reduced,
    mfem::Vector &rhs,
    bool pure_neumann,
    mfem::Vector &potential,
    std::string &error)
{
    const int n = p_reduced.Height();
    potential.SetSize(n);
    potential = 0.0;
    if (rhs.Norml2() == 0.0) {
        return true;
    }
    if (pure_neumann) {
        rhs -= rhs.Sum() / static_cast<double>(n);
    }

#if FULLMAG_FEM_WITH_SLEPC
    // Use PETSc/MUMPS direct solve when PETSc is already initialized in this
    // process (avoids triggering MPI init in non-PETSc unit tests while giving
    // exact 1e-14 millisecond solves instead of 50k CG+GS iterations on all
    // solver runs, R-14).
    {
        std::lock_guard<std::mutex> petsc_lock(
            fullmag::fem::runtime::petsc_slepc_process_mutex());
        PetscBool petsc_init = PETSC_FALSE;
        PetscBool petsc_fin = PETSC_FALSE;
        if (!fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked() &&
            PetscInitialized(&petsc_init) == 0 && petsc_init == PETSC_TRUE &&
            PetscFinalized(&petsc_fin) == 0 && petsc_fin == PETSC_FALSE) {
            const int *I = p_reduced.HostReadI();
            const int *J = p_reduced.HostReadJ();
            const double *D = p_reduced.HostReadData();
            std::vector<PetscInt> nnz(static_cast<std::size_t>(n), 0);
            double pin_diag = 1.0;
            for (int r = 0; r < n; ++r) {
                nnz[static_cast<std::size_t>(r)] = static_cast<PetscInt>(I[r + 1] - I[r]);
                if (r == 0) {
                    for (int k = I[0]; k < I[1]; ++k) {
                        if (J[k] == 0 && std::isfinite(D[k]) && std::abs(D[k]) > 0.0) {
                            pin_diag = std::abs(D[k]);
                            break;
                        }
                    }
                }
            }
            Mat A = nullptr;
            Vec b = nullptr;
            Vec x = nullptr;
            KSP ksp = nullptr;
            PC pc = nullptr;
            bool ok =
                MatCreateSeqAIJ(PETSC_COMM_SELF, n, n, 0, nnz.data(), &A) == 0 &&
                MatSetOption(A, MAT_NEW_NONZERO_ALLOCATION_ERR, PETSC_FALSE) == 0;
            if (ok) {
                std::vector<PetscInt> cols;
                std::vector<PetscScalar> vals;
                for (int r = 0; r < n && ok; ++r) {
                    const int row_len = I[r + 1] - I[r];
                    cols.resize(static_cast<std::size_t>(row_len));
                    vals.resize(static_cast<std::size_t>(row_len));
                    bool saw_diag0 = false;
                    for (int k = 0; k < row_len; ++k) {
                        const int c = J[I[r] + k];
                        double v = D[I[r] + k];
                        if (pure_neumann && r == 0 && c == 0) {
                            v += pin_diag;
                            saw_diag0 = true;
                        }
                        cols[static_cast<std::size_t>(k)] = static_cast<PetscInt>(c);
                        vals[static_cast<std::size_t>(k)] = static_cast<PetscScalar>(v);
                    }
                    if (pure_neumann && r == 0 && !saw_diag0) {
                        cols.push_back(0);
                        vals.push_back(static_cast<PetscScalar>(pin_diag));
                    }
                    const PetscInt pr = static_cast<PetscInt>(r);
                    ok = MatSetValues(
                        A, 1, &pr, static_cast<PetscInt>(cols.size()),
                        cols.data(), vals.data(), INSERT_VALUES) == 0;
                }
            }
            ok = ok &&
                MatAssemblyBegin(A, MAT_FINAL_ASSEMBLY) == 0 &&
                MatAssemblyEnd(A, MAT_FINAL_ASSEMBLY) == 0 &&
                MatSetOption(A, MAT_SYMMETRIC, PETSC_TRUE) == 0 &&
                VecCreateSeq(PETSC_COMM_SELF, n, &b) == 0 &&
                VecCreateSeq(PETSC_COMM_SELF, n, &x) == 0;
            if (ok) {
                PetscScalar *b_arr = nullptr;
                const double *rhs_host = rhs.HostRead();
                if (VecGetArray(b, &b_arr) == 0) {
                    for (int i = 0; i < n; ++i) {
                        b_arr[i] = static_cast<PetscScalar>(rhs_host[i]);
                    }
                    VecRestoreArray(b, &b_arr);
                } else {
                    ok = false;
                }
            }
            PetscPushErrorHandler(PetscReturnErrorHandler, nullptr);
            ok = ok &&
                KSPCreate(PETSC_COMM_SELF, &ksp) == 0 &&
                KSPSetOperators(ksp, A, A) == 0 &&
                KSPSetType(ksp, KSPPREONLY) == 0 &&
                KSPGetPC(ksp, &pc) == 0 &&
                configure_modal_poisson_lu(pc, MAT_SHIFT_NONE) == 0 &&
                KSPSetUp(ksp) == 0 &&
                KSPSolve(ksp, b, x) == 0;
            PetscPopErrorHandler();
            if (ok) {
                const PetscScalar *x_arr = nullptr;
                if (VecGetArrayRead(x, &x_arr) == 0) {
                    double *pot_host = potential.HostWrite();
                    for (int i = 0; i < n; ++i) {
                        pot_host[i] = static_cast<double>(PetscRealPart(x_arr[i]));
                    }
                    VecRestoreArrayRead(x, &x_arr);
                    if (pure_neumann) {
                        potential -= potential.Sum() / static_cast<double>(n);
                    }
                } else {
                    ok = false;
                }
            }
            if (ksp != nullptr) KSPDestroy(&ksp);
            if (x != nullptr) VecDestroy(&x);
            if (b != nullptr) VecDestroy(&b);
            if (A != nullptr) MatDestroy(&A);
            if (ok) {
                return true;
            }
        }
    }
#endif

#ifdef MFEM_USE_SUITESPARSE
    {
        mfem::SparseMatrix p_copy(p_reduced);
        if (pure_neumann) {
            const double d0 = std::abs(p_copy(0, 0));
            p_copy.Add(0, 0, d0 > 0.0 ? d0 : 1.0);
        }
        mfem::UMFPackSolver umfpack;
        umfpack.Control[UMFPACK_ORDERING] = UMFPACK_ORDERING_METIS;
        umfpack.SetOperator(p_copy);
        umfpack.Mult(rhs, potential);
        if (pure_neumann) {
            potential -= potential.Sum() / static_cast<double>(n);
        }
        if (std::isfinite(potential.Norml2())) {
            return true;
        }
    }
#endif

    // Fallback: SPD-pinned CG with symmetric Gauss-Seidel preconditioner.
    mfem::SparseMatrix p_work(p_reduced);
    if (pure_neumann) {
        const double d0 = std::abs(p_work(0, 0));
        p_work.Add(0, 0, d0 > 0.0 ? d0 : 1.0);
    }
    mfem::GSSmoother preconditioner(p_work);
    mfem::CGSolver solver;
    solver.SetOperator(p_work);
    solver.SetPreconditioner(preconditioner);
    solver.SetRelTol(1.0e-12);
    solver.SetAbsTol(0.0);
    solver.SetMaxIter(50000);
    solver.SetPrintLevel(0);
    solver.Mult(rhs, potential);
    if (!solver.GetConverged()) {
        error = "consistent static demag P1 solve did not converge";
        return false;
    }
    if (pure_neumann) {
        potential -= potential.Sum() / static_cast<double>(n);
    }
    return true;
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

// Note 0830, eq-k0-consistent-static-demag & eq-open-airbox-p1-p2-coupling:
// static demag of m0 realized with the same scalar potential space V_phi
// (P1 or P2), scalar classes and static outer boundary as the dynamic
// shared-domain block, recovered onto nodal P1 magnetization DOFs by
// magnetic-class-reduced lumped projection (R-1 / R-14). For dynamic DtN Robin,
// static k=0 demag uses pure_neumann (C-1).
bool recompute_shared_domain_static_demag_p1(
    mfem::FiniteElementSpace &scalar_space,
    const std::vector<std::uint8_t> &magnetic_element_mask,
    const double *m0_xyz,
    const std::vector<double> &saturation_magnetization,
    double uniform_saturation_magnetization,
    const std::uint32_t *scalar_reduced_node,
    std::uint64_t scalar_reduced_node_count,
    const std::uint32_t *magnetic_reduced_node,
    std::uint64_t magnetic_reduced_node_count,
    PoissonAirboxBoundaryKind static_boundary_kind,
    double robin_beta,
    double robin_local_scale,
    bool has_robin_origin,
    const std::array<double, 3> &robin_origin_xyz,
    mfem::Array<int> &boundary_marker,
    std::vector<double> &h_demag_xyz,
    std::string &error,
    const double *dg0_ms_per_element = nullptr,
    std::uint64_t dg0_ms_element_count = 0u,
    mfem::FiniteElementSpace *potential_space = nullptr,
    const std::uint32_t *potential_reduced_dof = nullptr,
    std::uint64_t potential_reduced_dof_count = 0u)
{
    mfem::Mesh *mesh = scalar_space.GetMesh();
    const int node_count = scalar_space.GetVSize();
    mfem::FiniteElementSpace &phi_space =
        potential_space != nullptr ? *potential_space : scalar_space;
    const int phi_dof_count = phi_space.GetVSize();
    const int phi_order = phi_space.GetFE(0)->GetOrder();
    const bool is_mixed_p2 = phi_order > 1;
    if (mesh == nullptr || phi_space.GetMesh() != mesh ||
        m0_xyz == nullptr || scalar_reduced_node == nullptr ||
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
    const bool use_explicit_p2_map =
        is_mixed_p2 && potential_reduced_dof != nullptr && potential_reduced_dof_count > 0u;
    if (is_mixed_p2 && !use_explicit_p2_map &&
        scalar_reduced_node_count != static_cast<std::uint64_t>(node_count)) {
        error = "consistent static demag P2 potential requires periodic P2 DOF classes or open non-periodic scalar classes";
        return false;
    }
    if (use_explicit_p2_map &&
        potential_reduced_dof_count > static_cast<std::uint64_t>(phi_dof_count)) {
        error = "consistent static demag P2 potential reduced DOF count exceeds full P2 DOFs";
        return false;
    }
    const int reduced_count = is_mixed_p2
        ? (use_explicit_p2_map ? static_cast<int>(potential_reduced_dof_count) : phi_dof_count)
        : static_cast<int>(scalar_reduced_node_count);
    const auto node_of = [](int dof) { return dof >= 0 ? dof : -1 - dof; };
    const auto dof_sign_of = [](int dof) { return dof >= 0 ? 1.0 : -1.0; };
    const auto phi_reduced_of = [&](int phi_dof) -> int {
        if (is_mixed_p2) {
            return use_explicit_p2_map
                ? static_cast<int>(potential_reduced_dof[static_cast<std::size_t>(phi_dof)])
                : phi_dof;
        }
        return static_cast<int>(scalar_reduced_node[static_cast<std::size_t>(phi_dof)]);
    };
    const auto ms_at = [&](int node) {
        return saturation_magnetization.empty()
            ? uniform_saturation_magnetization
            : saturation_magnetization[static_cast<std::size_t>(node)];
    };

    // Dynamic DtN Robin beta = |k_parallel| applies only to k != 0; at static
    // k = 0 the exact DtN limit is pure Neumann (beta = 0).
    const PoissonAirboxBoundaryKind effective_bc =
        static_boundary_kind == PoissonAirboxBoundaryKind::dtn_robin
            ? PoissonAirboxBoundaryKind::pure_neumann
            : static_boundary_kind;

    mfem::BilinearForm form(&phi_space);
    form.AddDomainIntegrator(poisson_diffusion_integrator(*mesh));
    std::unique_ptr<mfem::ConstantCoefficient> robin_coefficient;
    if (effective_bc == PoissonAirboxBoundaryKind::robin) {
        if (boundary_marker.Size() == 0 || !finite_positive(robin_beta)) {
            error = "consistent static demag Robin boundary is incomplete";
            return false;
        }
        robin_coefficient = std::make_unique<mfem::ConstantCoefficient>(robin_beta);
        form.AddBoundaryIntegrator(
            poisson_boundary_mass(*mesh, new mfem::BoundaryMassIntegrator(*robin_coefficient)), boundary_marker);
    }
    form.Assemble();
    form.Finalize();
    std::unique_ptr<mfem::SparseMatrix> p_full_storage;
    const mfem::SparseMatrix *p_full_ptr = &form.SpMat();
    if (effective_bc == PoissonAirboxBoundaryKind::robin_local) {
        if (boundary_marker.Size() == 0) {
            error = "consistent static demag local Robin boundary is incomplete";
            return false;
        }
        const std::array<double, 3> origin = has_robin_origin
            ? robin_origin_xyz
            : compute_magnetic_domain_centroid(
                  *mesh, magnetic_element_mask.data(), magnetic_element_mask.size());
        mfem::SparseMatrix local_robin_mat(phi_dof_count, phi_dof_count);
        assemble_local_robin_boundary_matrix(
            phi_space, boundary_marker, origin, robin_local_scale, local_robin_mat);
        p_full_storage.reset(mfem::Add(1.0, form.SpMat(), 1.0, local_robin_mat));
        p_full_ptr = p_full_storage.get();
    }
    const mfem::SparseMatrix &p_full = *p_full_ptr;
    mfem::SparseMatrix p_reduced(reduced_count, reduced_count);
    {
        const int *row_offsets = p_full.HostReadI();
        const int *columns = p_full.HostReadJ();
        const double *values = p_full.HostReadData();
        for (int row = 0; row < p_full.Height(); ++row) {
            const int reduced_row = phi_reduced_of(row);
            for (int cursor = row_offsets[row]; cursor < row_offsets[row + 1]; ++cursor) {
                p_reduced.Add(
                    reduced_row,
                    phi_reduced_of(columns[cursor]),
                    values[cursor]);
            }
        }
    }
    p_reduced.Finalize();

    mfem::Vector rhs(reduced_count);
    double *rhs_host = rhs.HostWrite();
    std::fill_n(rhs_host, reduced_count, 0.0);
    mfem::Array<int> mag_dofs;
    mfem::Array<int> phi_dofs;
    mfem::Vector mag_shape;
    mfem::DenseMatrix phi_dshape;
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
        scalar_space.GetElementDofs(element, mag_dofs);
        phi_space.GetElementDofs(element, phi_dofs);
        const mfem::FiniteElement *mag_fe = scalar_space.GetFE(element);
        const mfem::FiniteElement *phi_fe = phi_space.GetFE(element);
        mfem::ElementTransformation *transformation = mesh->GetElementTransformation(element);
        const mfem::IntegrationRule &rule = is_mixed_p2 && !poisson_curved(*mesh)
            ? mfem::IntRules.Get(
                  phi_fe->GetGeomType(),
                  std::max(frequency_domain_p1_quadrature_order(mag_fe->GetGeomType()),
                           2 * phi_fe->GetOrder()))
            : frequency_domain_p1_quadrature(*mesh, *mag_fe);
        mag_shape.SetSize(mag_dofs.Size());
        phi_dshape.SetSize(phi_dofs.Size(), 3);
        for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
            const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
            transformation->SetIntPoint(&point);
            mag_fe->CalcShape(point, mag_shape);
            phi_fe->CalcPhysDShape(*transformation, phi_dshape);
            const double weight = transformation->Weight() * point.weight;
            double ms_q = elem_dg0_ms;
            if (dg0_ms_per_element == nullptr) {
                ms_q = 0.0;
                for (int local = 0; local < mag_dofs.Size(); ++local) {
                    ms_q += mag_shape[local] * ms_at(node_of(mag_dofs[local]));
                }
            }
            double magnetization[3] = {0.0, 0.0, 0.0};
            for (int local = 0; local < mag_dofs.Size(); ++local) {
                const int node = node_of(mag_dofs[local]);
                const double m_sign = dof_sign_of(mag_dofs[local]);
                for (int axis = 0; axis < 3; ++axis) {
                    magnetization[axis] +=
                        m_sign * mag_shape[local] * ms_q *
                        m0_xyz[3 * static_cast<std::size_t>(node) + axis];
                }
            }
            for (int local = 0; local < phi_dofs.Size(); ++local) {
                const int phi_dof = node_of(phi_dofs[local]);
                const double p_sign = dof_sign_of(phi_dofs[local]);
                rhs_host[phi_reduced_of(phi_dof)] += weight * p_sign *
                    (magnetization[0] * phi_dshape(local, 0) +
                     magnetization[1] * phi_dshape(local, 1) +
                     magnetization[2] * phi_dshape(local, 2));
            }
        }
    }

    if (effective_bc == PoissonAirboxBoundaryKind::dirichlet) {
        mfem::Array<int> essential;
        phi_space.GetEssentialTrueDofs(boundary_marker, essential);
        std::set<int> reduced_essential;
        for (int index = 0; index < essential.Size(); ++index) {
            reduced_essential.insert(phi_reduced_of(essential[index]));
        }
        // Compute mean interior diagonal for conditioned Dirichlet diagonal scaling.
        double diag_sum = 0.0;
        std::size_t diag_count = 0u;
        for (int r = 0; r < reduced_count; ++r) {
            if (reduced_essential.count(r) == 0u) {
                const double d = p_reduced(r, r);
                if (std::isfinite(d) && d > 0.0) {
                    diag_sum += d;
                    ++diag_count;
                }
            }
        }
        const double diag_scale = diag_count > 0u
            ? (diag_sum / static_cast<double>(diag_count))
            : 1.0;
        for (const int reduced : reduced_essential) {
            p_reduced.EliminateRowCol(reduced, mfem::Operator::DIAG_ZERO);
            p_reduced.Set(reduced, reduced, diag_scale);
            rhs_host[reduced] = 0.0;
        }
    }

    mfem::Vector potential(reduced_count);
    if (!solve_static_demag_p1_linear_system(
            p_reduced,
            rhs,
            effective_bc == PoissonAirboxBoundaryKind::pure_neumann,
            potential,
            error)) {
        return false;
    }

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
        scalar_space.GetElementDofs(element, mag_dofs);
        phi_space.GetElementDofs(element, phi_dofs);
        const mfem::FiniteElement *mag_fe = scalar_space.GetFE(element);
        const mfem::FiniteElement *phi_fe = phi_space.GetFE(element);
        mfem::ElementTransformation *transformation = mesh->GetElementTransformation(element);
        const mfem::IntegrationRule &rule = is_mixed_p2 && !poisson_curved(*mesh)
            ? mfem::IntRules.Get(
                  phi_fe->GetGeomType(),
                  std::max(frequency_domain_p1_quadrature_order(mag_fe->GetGeomType()),
                           2 * phi_fe->GetOrder()))
            : frequency_domain_p1_quadrature(*mesh, *mag_fe);
        mag_shape.SetSize(mag_dofs.Size());
        phi_dshape.SetSize(phi_dofs.Size(), 3);
        for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
            const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
            transformation->SetIntPoint(&point);
            mag_fe->CalcShape(point, mag_shape);
            phi_fe->CalcPhysDShape(*transformation, phi_dshape);
            const double weight = transformation->Weight() * point.weight;
            double ms_q = elem_dg0_ms;
            if (dg0_ms_per_element == nullptr) {
                ms_q = 0.0;
                for (int local = 0; local < mag_dofs.Size(); ++local) {
                    ms_q += mag_shape[local] * ms_at(node_of(mag_dofs[local]));
                }
            }
            double gradient[3] = {0.0, 0.0, 0.0};
            for (int local = 0; local < phi_dofs.Size(); ++local) {
                const double p_sign = dof_sign_of(phi_dofs[local]);
                const double value =
                    p_sign * potential_host[phi_reduced_of(node_of(phi_dofs[local]))];
                for (int axis = 0; axis < 3; ++axis) {
                    gradient[axis] += value * phi_dshape(local, axis);
                }
            }
            for (int local = 0; local < mag_dofs.Size(); ++local) {
                const int node_idx = node_of(mag_dofs[local]);
                const std::size_t node = static_cast<std::size_t>(node_idx);
                const double numerator_ms = dg0_ms_per_element != nullptr
                    ? elem_dg0_ms
                    : ms_q;
                const double denominator_ms = dg0_ms_per_element != nullptr
                    ? elem_dg0_ms
                    : ms_at(node_idx);
                for (int axis = 0; axis < 3; ++axis) {
                    field_accumulator[3u * node + static_cast<std::size_t>(axis)] -=
                        numerator_ms * mag_shape[local] * gradient[axis] * weight;
                }
                mass_accumulator[node] += denominator_ms * mag_shape[local] * weight;
            }
        }
    }
    h_demag_xyz.assign(3u * static_cast<std::size_t>(node_count), 0.0);
    // R-14: Reduce field_accumulator and mass_accumulator over periodic
    // magnetic equivalence classes so seam nodes preserve exact periodicity.
    if (magnetic_reduced_node != nullptr && magnetic_reduced_node_count > 0u) {
        std::vector<double> class_field(
            3u * static_cast<std::size_t>(magnetic_reduced_node_count), 0.0);
        std::vector<double> class_mass(
            static_cast<std::size_t>(magnetic_reduced_node_count), 0.0);
        for (std::size_t node = 0u; node < mass_accumulator.size(); ++node) {
            const std::uint32_t cls = magnetic_reduced_node[node];
            if (cls == kInactiveMagneticClass || cls >= magnetic_reduced_node_count) {
                continue;
            }
            class_mass[static_cast<std::size_t>(cls)] += mass_accumulator[node];
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                class_field[3u * static_cast<std::size_t>(cls) + axis] +=
                    field_accumulator[3u * node + axis];
            }
        }
        for (std::size_t node = 0u; node < mass_accumulator.size(); ++node) {
            const std::uint32_t cls = magnetic_reduced_node[node];
            if (cls == kInactiveMagneticClass || cls >= magnetic_reduced_node_count ||
                !(class_mass[static_cast<std::size_t>(cls)] > 0.0)) {
                continue;
            }
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                h_demag_xyz[3u * node + axis] =
                    class_field[3u * static_cast<std::size_t>(cls) + axis] /
                    class_mass[static_cast<std::size_t>(cls)];
                if (!std::isfinite(h_demag_xyz[3u * node + axis])) {
                    error = "consistent static demag P1 field is non-finite";
                    return false;
                }
            }
        }
    } else {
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
    }
    return true;
}

} // namespace

bool import_modal_shared_domain_mesh(
    const fullmag_fem_mesh_desc &mesh,
    fullmag::fem::FemMeshRuntimeState &out_mesh,
    std::string &error)
{
    // Topology and gradient adapters can consume a validated Tet10 map
    // without creating a solver. A curved descriptor cannot carry periodic
    // seams. Retain the derived periodic classes for linear descriptors.
    if (mesh.abi_version == FULLMAG_FEM_MESH_DESC_ABI_VERSION &&
        mesh.struct_size == sizeof(mesh) &&
        (mesh.geometry_edges || mesh.geometry_edges_len ||
         mesh.geometry_points_m || mesh.geometry_points_m_len)) {
        return fullmag::fem::import_mesh_descriptor(mesh, out_mesh, error);
    }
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
    char error_message[256],
    bool has_interactions_extension) noexcept
{
    return validate_linearization_descriptor_common(
        descriptor, expected_node_count, error_message, has_interactions_extension);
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
        const FullmagFemModalInteractionsExtensionV1 *interactions_ext =
            extract_interactions_extension(payload);
        if (!validate_interactions_extension(interactions_ext, node_count, error_message)) {
            return FrequencyDomainStatus::validation_error;
        }
        char descriptor_error[256]{};
        if (validate_linearization_descriptor_common(
                *payload.linearization_descriptor,
                node_count,
                descriptor_error,
                interactions_ext != nullptr) !=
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
        const bool ext_has_spatial_aex =
            interactions_ext != nullptr &&
            interactions_ext->exchange_stiffness_per_node_j_per_m != nullptr;
        if ((has_exchange && payload.exchange_material_view == nullptr && !ext_has_spatial_aex) ||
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
        // open_airbox_k0 (note 0830 + R-3): an isolated airbox mesh with no
        // periodic metadata and zero pair counts. Its v6 views are identity
        // views, and coercive exterior BCs (robin, robin_local, dirichlet) are
        // admitted on all exterior faces.
        const bool open_airbox_boundary_supported =
            payload.boundary_kind != nullptr &&
            (std::strcmp(payload.boundary_kind, "robin") == 0 ||
             std::strcmp(payload.boundary_kind, "robin_local") == 0 ||
             std::strcmp(payload.boundary_kind, "dirichlet") == 0);
        const bool open_airbox_identity =
            payload.magnetic_pair_count == 0u && payload.airbox_pair_count == 0u &&
            payload.mesh->periodic_node_pairs_len == 0u &&
            payload.mesh->periodic_boundary_pair_markers_len == 0u &&
            open_airbox_boundary_supported;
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
        const bool mapped = (ext.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE) != 0u;
        const std::uint64_t stride = mapped ? FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT : 1u;
        for (std::uint64_t i = 0u; i < ext.rkky_facet_pair_count; i += stride) {
            const auto &pair = ext.rkky_facet_pairs[i];
            if (!mapped && pair.j1_j_per_m2 == 0.0 && pair.j2_j_per_m2 == 0.0) {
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
                const auto &coeff = ext.rkky_facet_pairs[i + (mapped ? static_cast<std::uint64_t>(p) : 0u)];
                if (coeff.j1_j_per_m2 == 0.0 && coeff.j2_j_per_m2 == 0.0) {
                    continue;
                }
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
                const double j_eff = coeff.j1_j_per_m2 + 2.0 * coeff.j2_j_per_m2 * c0;
                const double j2 = coeff.j2_j_per_m2;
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
    const FullmagFemModalMtjExtensionV1 *mtj_extension,
    const FullmagFemModalInteractionsExtensionV1 *interactions_extension,
    const fullmag::fem::FemMarkerMaps *marker_maps,
    const std::uint32_t *periodic_boundary_markers,
    std::uint64_t periodic_boundary_marker_count,
    const std::uint32_t *magnetic_reduced_node,
    std::uint64_t magnetic_reduced_node_count) noexcept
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
        if (!validate_interactions_extension(interactions_extension, node_count, error_message)) {
            return FrequencyDomainStatus::validation_error;
        }
        if (validate_linearization_descriptor_common(
                descriptor, node_count, error_message, interactions_extension != nullptr) !=
            FrequencyDomainStatus::ok) {
            return FrequencyDomainStatus::validation_error;
        }
        const std::uint32_t known_terms =
            FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_KNOWN_TERMS |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_IEC |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DAMPING;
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
        const bool ext_has_dmi = interactions_extension != nullptr && (
            interactions_extension->uniform_interfacial_dmi_j_per_m2 != 0.0 ||
            interactions_extension->uniform_bulk_dmi_j_per_m2 != 0.0 ||
            interactions_extension->uniform_rotated_interfacial_dmi_j_per_m2 != 0.0 ||
            interactions_extension->interfacial_dmi_per_node_j_per_m2 != nullptr ||
            interactions_extension->bulk_dmi_per_node_j_per_m2 != nullptr);
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI) != 0u &&
            interactions_extension == nullptr) {
            copy_error(error_message,
                       "native magnetic A_qq producer requires interactions_extension v1 for DMI weak forms");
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
        const bool ext_has_uniaxial = interactions_extension != nullptr && (
            interactions_extension->uniform_ku1_j_per_m3 != 0.0 ||
            interactions_extension->uniform_ku2_j_per_m3 != 0.0 ||
            interactions_extension->ku1_per_node_j_per_m3 != nullptr ||
            interactions_extension->ku2_per_node_j_per_m3 != nullptr);
        const bool ext_has_cubic = interactions_extension != nullptr && (
            interactions_extension->uniform_kc1_j_per_m3 != 0.0 ||
            interactions_extension->uniform_kc2_j_per_m3 != 0.0 ||
            interactions_extension->uniform_kc3_j_per_m3 != 0.0 ||
            interactions_extension->kc1_per_node_j_per_m3 != nullptr ||
            interactions_extension->kc2_per_node_j_per_m3 != nullptr ||
            interactions_extension->kc3_per_node_j_per_m3 != nullptr);
        const bool has_legacy_uniaxial =
            !ext_has_uniaxial &&
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY) != 0u &&
            descriptor.uniaxial_anisotropy_field_a_per_m != nullptr &&
            descriptor.uniaxial_axis_xyz != nullptr;
        double unit_anisotropy_axis[3] = {0.0, 0.0, 0.0};
        double anisotropy_field = 0.0;
        if (has_legacy_uniaxial) {
            if (node_count == 0u ||
                (descriptor.uniaxial_anisotropy_field_count != 1u &&
                 descriptor.uniaxial_anisotropy_field_count != node_count)) {
                copy_error(error_message,
                           "native magnetic A_qq uniaxial field count must be 1 or node_count");
                return FrequencyDomainStatus::validation_error;
            }
            for (std::uint64_t node = 0; node < node_count; ++node) {
                const double *axis = &descriptor.uniaxial_axis_xyz[3u * node];
                const double norm = std::hypot(std::hypot(axis[0], axis[1]), axis[2]);
                if (!finite_positive(norm)) {
                    copy_error(error_message,
                               "native magnetic A_qq uniaxial axis must be finite and non-zero");
                    return FrequencyDomainStatus::validation_error;
                }
                if (node == 0u) {
                    unit_anisotropy_axis[0] = axis[0] / norm;
                    unit_anisotropy_axis[1] = axis[1] / norm;
                    unit_anisotropy_axis[2] = axis[2] / norm;
                    anisotropy_field = descriptor.uniaxial_anisotropy_field_a_per_m[0];
                }
            }
        }
        const bool has_any_anisotropy = has_legacy_uniaxial || ext_has_uniaxial || ext_has_cubic;
        const bool ext_has_spatial_aex = interactions_extension != nullptr &&
            interactions_extension->exchange_stiffness_per_node_j_per_m != nullptr;
        const bool use_lumped_mass =
            (mtj_extension != nullptr &&
             (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS) != 0u) ||
            (interactions_extension != nullptr &&
             (interactions_extension->flags &
              FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG) != 0u);
        const bool consistent_static_exchange = !use_lumped_mass &&
            dg0_ms == nullptr &&
            interactions_extension != nullptr &&
            ((interactions_extension->flags &
              FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE) != 0u);
        const bool has_exchange_material_view = exchange_material_view != nullptr;
        const bool has_ext_spatial_aex = interactions_extension != nullptr &&
            interactions_extension->exchange_stiffness_per_node_j_per_m != nullptr &&
            interactions_extension->exchange_stiffness_per_node_count == node_count;
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u &&
            !has_exchange_material_view && !has_ext_spatial_aex && dg0_a_ex == nullptr &&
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

        std::vector<double> consistent_ex_residual_xyz;
        std::vector<double> consistent_ex_lumped_vol;
        bool has_consistent_ex_data = false;
        if ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u) {
            const double uniform_exchange_stiffness = (ext_has_spatial_aex || dg0_a_ex != nullptr)
                ? 0.0
                : (has_exchange_material_view
                       ? exchange_material_view->exchange_stiffness_j_per_m
                       : (descriptor.exchange_edge_count > 0u ? descriptor.exchange_edges[0].stiffness : 0.0));
            if (!ext_has_spatial_aex && dg0_a_ex == nullptr && !finite_positive(uniform_exchange_stiffness)) {
                copy_error(error_message,
                           "native magnetic A_qq exchange material stiffness must be positive");
                return FrequencyDomainStatus::validation_error;
            }
            if (ext_has_spatial_aex) {
                for (std::uint64_t node = 0u; node < node_count; ++node) {
                    if (magnetic_node_mask[static_cast<std::size_t>(node)] != 0u &&
                        !finite_positive(interactions_extension->exchange_stiffness_per_node_j_per_m[node])) {
                        copy_error(error_message,
                                   "native magnetic A_qq spatial A_ex must be positive on magnetic nodes");
                        return FrequencyDomainStatus::validation_error;
                    }
                }
            }
            std::set<std::pair<std::uint64_t, std::uint64_t>> seen_edges;
            for (std::uint64_t edge_index = 0;
                 !ext_has_spatial_aex && !has_exchange_material_view && dg0_a_ex == nullptr &&
                 edge_index < descriptor.exchange_edge_count;
                 ++edge_index) {
                const auto &edge = descriptor.exchange_edges[edge_index];
                if (!finite_positive(edge.stiffness) ||
                    edge.stiffness != uniform_exchange_stiffness) {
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

            if (consistent_static_exchange) {
                consistent_ex_residual_xyz.assign(3u * static_cast<std::size_t>(node_count), 0.0);
                consistent_ex_lumped_vol.assign(static_cast<std::size_t>(node_count), 0.0);
                has_consistent_ex_data = true;
            }
            mfem::Mesh *exchange_mesh = scalar_space->GetMesh();
            for (int element = 0; element < exchange_mesh->GetNE(); ++element) {
                if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                    continue;
                }
                const double elem_exchange_stiffness = dg0_a_ex != nullptr
                    ? dg0_a_ex[static_cast<std::size_t>(element)]
                    : uniform_exchange_stiffness;
                if (!ext_has_spatial_aex && !finite_positive(elem_exchange_stiffness)) {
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
                    frequency_domain_p1_quadrature(*mesh, *finite_element);
                mfem::Vector shape(dofs.Size());
                mfem::DenseMatrix physical_dshape(dofs.Size(), 3);
                for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
                    const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
                    transformation->SetIntPoint(&point);
                    const double weight = transformation->Weight() * point.weight;
                    if (!finite_positive(weight)) {
                        copy_error(error_message,
                                   "native magnetic A_qq exchange quadrature has non-positive weight");
                        return FrequencyDomainStatus::operator_error;
                    }
                    if (ext_has_spatial_aex || has_consistent_ex_data) {
                        finite_element->CalcShape(point, shape);
                    }
                    finite_element->CalcPhysDShape(*transformation, physical_dshape);
                    double local_aex = elem_exchange_stiffness;
                    if (ext_has_spatial_aex) {
                        local_aex = 0.0;
                        for (int k = 0; k < dofs.Size(); ++k) {
                            const std::uint64_t knode = static_cast<std::uint64_t>(
                                dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                            local_aex += shape[k] *
                                interactions_extension->exchange_stiffness_per_node_j_per_m[knode];
                        }
                        if (!finite_positive(local_aex)) {
                            copy_error(error_message,
                                       "native magnetic A_qq interpolated spatial A_ex is non-positive");
                            return FrequencyDomainStatus::operator_error;
                        }
                    }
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
                        if (has_consistent_ex_data) {
                            consistent_ex_lumped_vol[static_cast<std::size_t>(row_node)] +=
                                shape[local_row] * weight;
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
                            const double coefficient =
                                row_sign * column_sign * 2.0 * local_aex *
                                gradient_dot * weight;
                            if (has_consistent_ex_data) {
                                const double *m0_col = &descriptor.equilibrium_m0_xyz[3u * column_node];
                                for (int axis = 0; axis < 3; ++axis) {
                                    consistent_ex_residual_xyz[3u * row_node + static_cast<std::size_t>(axis)] +=
                                        coefficient * m0_col[axis];
                                }
                            }
                            const TangentFrameNode &row_frame =
                                tangent_frames[static_cast<std::size_t>(row_node)];
                            const TangentFrameNode &column_frame =
                                tangent_frames[static_cast<std::size_t>(column_node)];
                            const double *row_tangent[2] = {row_frame.e1, row_frame.e2};
                            const double *column_tangent[2] = {column_frame.e1, column_frame.e2};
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
            // R-2: Add exact discrete diagonal static-exchange restoring term
            // -(m0_i . R_ex_i) so Goldstone rotations of arbitrary nonuniform
            // textures have identically zero discrete exchange gap.
            if (has_consistent_ex_data) {
                for (std::uint64_t node = 0u; node < node_count; ++node) {
                    if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                        continue;
                    }
                    const double *m0 = &descriptor.equilibrium_m0_xyz[3u * node];
                    const double *r_ex = &consistent_ex_residual_xyz[3u * node];
                    const double diag_restoring = -(m0[0] * r_ex[0] + m0[1] * r_ex[1] + m0[2] * r_ex[2]);
                    assembled.add(2u * node, 2u * node, diag_restoring);
                    assembled.add(2u * node + 1u, 2u * node + 1u, diag_restoring);
                }
            }
        }

        // Build effective h_eff0 used for the consistent N_i N_j static field
        // integral: when R-2 consistent static exchange is active, subtract
        // the lumped P1 exchange field H_ex0 = -R_ex / (mu0 * Ms * V) so it is
        // not double-counted alongside the exact discrete diagonal term above.
        std::vector<double> residual_h_eff0_storage;
        const double *base_field_integral_h_eff0 =
            (mtj_extension != nullptr &&
             mtj_extension->volume_only_h_eff0_xyz != nullptr)
            ? mtj_extension->volume_only_h_eff0_xyz
            : descriptor.effective_field_h_eff0_xyz;
        const double *field_integral_h_eff0 = base_field_integral_h_eff0;
        if (has_consistent_ex_data &&
            ((descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD) != 0u ||
             has_any_anisotropy)) {
            residual_h_eff0_storage.assign(
                base_field_integral_h_eff0,
                base_field_integral_h_eff0 + 3u * node_count);
            std::vector<double> class_r_ex;
            std::vector<double> class_vol;
            const bool reduce_classes =
                magnetic_reduced_node != nullptr && magnetic_reduced_node_count > 0u;
            if (reduce_classes) {
                class_r_ex.assign(3u * static_cast<std::size_t>(magnetic_reduced_node_count), 0.0);
                class_vol.assign(static_cast<std::size_t>(magnetic_reduced_node_count), 0.0);
                for (std::uint64_t node = 0u; node < node_count; ++node) {
                    const std::uint32_t cls = magnetic_reduced_node[node];
                    if (cls == kInactiveMagneticClass || cls >= magnetic_reduced_node_count) {
                        continue;
                    }
                    class_vol[cls] += consistent_ex_lumped_vol[static_cast<std::size_t>(node)];
                    for (int a = 0; a < 3; ++a) {
                        class_r_ex[3u * cls + static_cast<std::size_t>(a)] +=
                            consistent_ex_residual_xyz[3u * node + static_cast<std::size_t>(a)];
                    }
                }
            }
            for (std::uint64_t node = 0u; node < node_count; ++node) {
                if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                    continue;
                }
                const double ms = node_ms(node);
                double vol = consistent_ex_lumped_vol[static_cast<std::size_t>(node)];
                const double *r_ex = &consistent_ex_residual_xyz[3u * node];
                if (reduce_classes) {
                    const std::uint32_t cls = magnetic_reduced_node[node];
                    if (cls != kInactiveMagneticClass && cls < magnetic_reduced_node_count) {
                        vol = class_vol[cls];
                        r_ex = &class_r_ex[3u * cls];
                    }
                }
                if (vol > 0.0 && ms > 0.0) {
                    const double inv_scale = 1.0 / (mu0 * ms * vol);
                    // Subtract H_ex0 = -r_ex / (mu0 * ms * vol) => add +r_ex * inv_scale.
                    for (int a = 0; a < 3; ++a) {
                        residual_h_eff0_storage[3u * node + static_cast<std::size_t>(a)] +=
                            r_ex[a] * inv_scale;
                    }
                }
            }
            field_integral_h_eff0 = residual_h_eff0_storage.data();
        }

        const auto normalize_vec3 = [](const double in[3], double out[3], const double fallback[3]) {
            const double norm = std::hypot(std::hypot(in[0], in[1]), in[2]);
            if (finite_positive(norm)) {
                out[0] = in[0] / norm;
                out[1] = in[1] / norm;
                out[2] = in[2] / norm;
            } else {
                out[0] = fallback[0];
                out[1] = fallback[1];
                out[2] = fallback[2];
            }
        };
        const bool has_stt_terms =
            mtj_extension != nullptr &&
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT) != 0u;
        const bool needs_field_or_ani =
            (descriptor.term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD) != 0u ||
            has_any_anisotropy;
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
        if (has_mtj_surface_terms && !use_lumped_mass) {
            copy_error(error_message,
                       "native magnetic A_qq MTJ surface terms require FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS");
            return FrequencyDomainStatus::validation_error;
        }
        std::vector<double> ms_node_weight(static_cast<std::size_t>(node_count), 0.0);
        std::vector<double> vol_node_weight(static_cast<std::size_t>(node_count), 0.0);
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
                    frequency_domain_p1_quadrature(*mesh, *finite_element);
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
                        vol_node_weight[static_cast<std::size_t>(node)] +=
                            shape[local] * weight;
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
                const bool mapped = (ext.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE) != 0u;
                const std::uint64_t stride = mapped ? FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT : 1u;
                for (std::uint64_t i = 0u; i < ext.rkky_facet_pair_count; i += stride) {
                    const auto &pair = ext.rkky_facet_pairs[i];
                    if (!mapped && pair.j1_j_per_m2 == 0.0 && pair.j2_j_per_m2 == 0.0) {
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
                        const auto &coeff = ext.rkky_facet_pairs[i + (mapped ? static_cast<std::uint64_t>(p) : 0u)];
                        if (coeff.j1_j_per_m2 == 0.0 && coeff.j2_j_per_m2 == 0.0) {
                            continue;
                        }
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
                        const double j_eff = coeff.j1_j_per_m2 + 2.0 * coeff.j2_j_per_m2 * c0;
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
                : field_integral_h_eff0;
            if (use_lumped_mass) {
                constexpr double kDefaultAxisZ[3] = {0.0, 0.0, 1.0};
                constexpr double kDefaultAxisX[3] = {1.0, 0.0, 0.0};
                constexpr double kDefaultAxisY[3] = {0.0, 1.0, 0.0};
                for (std::uint64_t node = 0u; node < node_count; ++node) {
                    if (magnetic_node_mask[static_cast<std::size_t>(node)] == 0u) {
                        continue;
                    }
                    const double w_ms = ms_node_weight[static_cast<std::size_t>(node)];
                    const double w_vol = vol_node_weight[static_cast<std::size_t>(node)];
                    if (!finite_positive(w_ms) || !finite_positive(w_vol)) {
                        copy_error(error_message,
                                   "native magnetic A_qq lumped nodal Ms/volume weight must be positive");
                        return FrequencyDomainStatus::operator_error;
                    }
                    const TangentFrameNode &frame = tangent_frames[static_cast<std::size_t>(node)];
                    const double *tangent[2] = {frame.e1, frame.e2};
                    const double h_parallel = dot3(frame.m, &h_vol0_xyz[3u * node]);
                    const double coefficient = mu0 * w_ms;
                    double hess_ani_weighted[3][3]{};
                    if (ext_has_uniaxial) {
                        const double ku1 = interactions_extension->ku1_per_node_j_per_m3 != nullptr
                            ? interactions_extension->ku1_per_node_j_per_m3[node]
                            : interactions_extension->uniform_ku1_j_per_m3;
                        const double ku2 = interactions_extension->ku2_per_node_j_per_m3 != nullptr
                            ? interactions_extension->ku2_per_node_j_per_m3[node]
                            : interactions_extension->uniform_ku2_j_per_m3;
                        const double *u_raw =
                            interactions_extension->uniaxial_axis_per_node_xyz != nullptr
                            ? &interactions_extension->uniaxial_axis_per_node_xyz[3u * node]
                            : interactions_extension->uniform_uniaxial_axis_xyz;
                        double u_hat[3]{};
                        normalize_vec3(u_raw, u_hat, kDefaultAxisZ);
                        const double mu = dot3(frame.m, u_hat);
                        const double coeff = (-2.0 * ku1 - 12.0 * ku2 * mu * mu) * w_vol;
                        for (int a = 0; a < 3; ++a) {
                            for (int b = 0; b < 3; ++b) {
                                hess_ani_weighted[a][b] += coeff * u_hat[a] * u_hat[b];
                            }
                        }
                    } else if (has_legacy_uniaxial) {
                        const double hk = descriptor.uniaxial_anisotropy_field_count == node_count
                            ? descriptor.uniaxial_anisotropy_field_a_per_m[node]
                            : anisotropy_field;
                        double u_hat[3]{};
                        if (descriptor.uniaxial_axis_xyz != nullptr) {
                            normalize_vec3(&descriptor.uniaxial_axis_xyz[3u * node], u_hat, kDefaultAxisZ);
                        } else {
                            u_hat[0] = unit_anisotropy_axis[0];
                            u_hat[1] = unit_anisotropy_axis[1];
                            u_hat[2] = unit_anisotropy_axis[2];
                        }
                        const double coeff = -coefficient * hk;
                        for (int a = 0; a < 3; ++a) {
                            for (int b = 0; b < 3; ++b) {
                                hess_ani_weighted[a][b] += coeff * u_hat[a] * u_hat[b];
                            }
                        }
                    }
                    if (ext_has_cubic) {
                        const double kc1 = interactions_extension->kc1_per_node_j_per_m3 != nullptr
                            ? interactions_extension->kc1_per_node_j_per_m3[node]
                            : interactions_extension->uniform_kc1_j_per_m3;
                        const double kc2 = interactions_extension->kc2_per_node_j_per_m3 != nullptr
                            ? interactions_extension->kc2_per_node_j_per_m3[node]
                            : interactions_extension->uniform_kc2_j_per_m3;
                        const double kc3 = interactions_extension->kc3_per_node_j_per_m3 != nullptr
                            ? interactions_extension->kc3_per_node_j_per_m3[node]
                            : interactions_extension->uniform_kc3_j_per_m3;
                        double c1[3]{}, c2[3]{}, c3[3]{};
                        normalize_vec3(interactions_extension->cubic_axis1_xyz, c1, kDefaultAxisX);
                        const double proj12 = dot3(interactions_extension->cubic_axis2_xyz, c1);
                        double c2_orth[3] = {
                            interactions_extension->cubic_axis2_xyz[0] - proj12 * c1[0],
                            interactions_extension->cubic_axis2_xyz[1] - proj12 * c1[1],
                            interactions_extension->cubic_axis2_xyz[2] - proj12 * c1[2]};
                        if (!finite_positive(std::hypot(std::hypot(c2_orth[0], c2_orth[1]), c2_orth[2]))) {
                            const double *alt = std::abs(c1[0]) < 0.9 ? kDefaultAxisX : kDefaultAxisY;
                            const double p = dot3(alt, c1);
                            c2_orth[0] = alt[0] - p * c1[0];
                            c2_orth[1] = alt[1] - p * c1[1];
                            c2_orth[2] = alt[2] - p * c1[2];
                        }
                        normalize_vec3(c2_orth, c2, kDefaultAxisY);
                        c3[0] = c1[1] * c2[2] - c1[2] * c2[1];
                        c3[1] = c1[2] * c2[0] - c1[0] * c2[2];
                        c3[2] = c1[0] * c2[1] - c1[1] * c2[0];
                        const double m_c[3] = {dot3(frame.m, c1), dot3(frame.m, c2), dot3(frame.m, c3)};
                        const auto deriv = fullmag::fem::cubic_crystal_derivatives(m_c, kc1, kc2, kc3);
                        const double *axes[3] = {c1, c2, c3};
                        for (int p = 0; p < 3; ++p) {
                            for (int q_idx = 0; q_idx < 3; ++q_idx) {
                                const double hpq = deriv.hessian[p][q_idx] * w_vol;
                                if (hpq == 0.0) continue;
                                for (int a = 0; a < 3; ++a) {
                                    for (int b = 0; b < 3; ++b) {
                                        hess_ani_weighted[a][b] += hpq * axes[p][a] * axes[q_idx][b];
                                    }
                                }
                            }
                        }
                    }
                    for (std::uint32_t row_component = 0; row_component < 2u; ++row_component) {
                        const double *er = tangent[row_component];
                        for (std::uint32_t column_component = 0; column_component < 2u;
                             ++column_component) {
                            const double *ec = tangent[column_component];
                            double entry = row_component == column_component
                                ? coefficient * h_parallel
                                : 0.0;
                            for (int a = 0; a < 3; ++a) {
                                for (int b = 0; b < 3; ++b) {
                                    entry += er[a] * hess_ani_weighted[a][b] * ec[b];
                                }
                            }
                            assembled.add(
                                2u * node + row_component,
                                2u * node + column_component,
                                entry);
                        }
                    }
                }
            } else {
                const double *consistent_h_eff0 = field_integral_h_eff0;
                constexpr double kDefaultAxisZ[3] = {0.0, 0.0, 1.0};
                constexpr double kDefaultAxisX[3] = {1.0, 0.0, 0.0};
                constexpr double kDefaultAxisY[3] = {0.0, 1.0, 0.0};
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
                        frequency_domain_p1_quadrature(*mesh, *finite_element);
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
                                    consistent_h_eff0[3u * node + axis];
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

                    // Assemble exact 3x3 symmetric anisotropy Hessian d^2 e_ani / dm^2 [J/m^3]
                    // at this quadrature point (C-2: full Ku1, Ku2, Kc1..3 + spatial fields/axes).
                    double hess_ani[3][3]{};
                    if (ext_has_uniaxial) {
                        double ku1 = interactions_extension->uniform_ku1_j_per_m3;
                        double ku2 = interactions_extension->uniform_ku2_j_per_m3;
                        if (interactions_extension->ku1_per_node_j_per_m3 != nullptr) {
                            ku1 = 0.0;
                            for (int k = 0; k < dofs.Size(); ++k) {
                                const std::uint64_t kn = static_cast<std::uint64_t>(
                                    dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                                ku1 += shape[k] * interactions_extension->ku1_per_node_j_per_m3[kn];
                            }
                        }
                        if (interactions_extension->ku2_per_node_j_per_m3 != nullptr) {
                            ku2 = 0.0;
                            for (int k = 0; k < dofs.Size(); ++k) {
                                const std::uint64_t kn = static_cast<std::uint64_t>(
                                    dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                                ku2 += shape[k] * interactions_extension->ku2_per_node_j_per_m3[kn];
                            }
                        }
                        double u_raw[3] = {
                            interactions_extension->uniform_uniaxial_axis_xyz[0],
                            interactions_extension->uniform_uniaxial_axis_xyz[1],
                            interactions_extension->uniform_uniaxial_axis_xyz[2]};
                        if (interactions_extension->uniaxial_axis_per_node_xyz != nullptr) {
                            u_raw[0] = u_raw[1] = u_raw[2] = 0.0;
                            const double *ref_u = &interactions_extension->uniaxial_axis_per_node_xyz[
                                3u * static_cast<std::uint64_t>(dofs[0] >= 0 ? dofs[0] : -1 - dofs[0])];
                            for (int k = 0; k < dofs.Size(); ++k) {
                                const std::uint64_t kn = static_cast<std::uint64_t>(
                                    dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                                const double *uk = &interactions_extension->uniaxial_axis_per_node_xyz[3u * kn];
                                const double sgn = dot3(uk, ref_u) >= 0.0 ? 1.0 : -1.0;
                                for (int a = 0; a < 3; ++a) u_raw[a] += shape[k] * sgn * uk[a];
                            }
                        }
                        double u_hat[3]{};
                        normalize_vec3(u_raw, u_hat, kDefaultAxisZ);
                        const double mu = dot3(m0, u_hat);
                        const double coeff = -2.0 * ku1 - 12.0 * ku2 * mu * mu;
                        for (int a = 0; a < 3; ++a) {
                            for (int b = 0; b < 3; ++b) {
                                hess_ani[a][b] += coeff * u_hat[a] * u_hat[b];
                            }
                        }
                    } else if (has_legacy_uniaxial) {
                        double hk = descriptor.uniaxial_anisotropy_field_count == 1u
                            ? descriptor.uniaxial_anisotropy_field_a_per_m[0]
                            : 0.0;
                        if (descriptor.uniaxial_anisotropy_field_count == node_count) {
                            for (int k = 0; k < dofs.Size(); ++k) {
                                const std::uint64_t kn = static_cast<std::uint64_t>(
                                    dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                                hk += shape[k] * descriptor.uniaxial_anisotropy_field_a_per_m[kn];
                            }
                        }
                        double u_raw[3] = {0.0, 0.0, 0.0};
                        const double *ref_u = &descriptor.uniaxial_axis_xyz[
                            3u * static_cast<std::uint64_t>(dofs[0] >= 0 ? dofs[0] : -1 - dofs[0])];
                        for (int k = 0; k < dofs.Size(); ++k) {
                            const std::uint64_t kn = static_cast<std::uint64_t>(
                                dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                            const double *uk = &descriptor.uniaxial_axis_xyz[3u * kn];
                            const double sgn = dot3(uk, ref_u) >= 0.0 ? 1.0 : -1.0;
                            for (int a = 0; a < 3; ++a) u_raw[a] += shape[k] * sgn * uk[a];
                        }
                        double u_hat[3]{};
                        normalize_vec3(u_raw, u_hat, kDefaultAxisZ);
                        const double coeff = -mu0 * ms * hk;
                        for (int a = 0; a < 3; ++a) {
                            for (int b = 0; b < 3; ++b) {
                                hess_ani[a][b] += coeff * u_hat[a] * u_hat[b];
                            }
                        }
                    }
                    if (ext_has_cubic) {
                        double kc1 = interactions_extension->uniform_kc1_j_per_m3;
                        double kc2 = interactions_extension->uniform_kc2_j_per_m3;
                        double kc3 = interactions_extension->uniform_kc3_j_per_m3;
                        if (interactions_extension->kc1_per_node_j_per_m3 != nullptr) {
                            kc1 = 0.0;
                            for (int k = 0; k < dofs.Size(); ++k) {
                                const std::uint64_t kn = static_cast<std::uint64_t>(
                                    dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                                kc1 += shape[k] * interactions_extension->kc1_per_node_j_per_m3[kn];
                            }
                        }
                        if (interactions_extension->kc2_per_node_j_per_m3 != nullptr) {
                            kc2 = 0.0;
                            for (int k = 0; k < dofs.Size(); ++k) {
                                const std::uint64_t kn = static_cast<std::uint64_t>(
                                    dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                                kc2 += shape[k] * interactions_extension->kc2_per_node_j_per_m3[kn];
                            }
                        }
                        if (interactions_extension->kc3_per_node_j_per_m3 != nullptr) {
                            kc3 = 0.0;
                            for (int k = 0; k < dofs.Size(); ++k) {
                                const std::uint64_t kn = static_cast<std::uint64_t>(
                                    dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                                kc3 += shape[k] * interactions_extension->kc3_per_node_j_per_m3[kn];
                            }
                        }
                        double c1_raw[3] = {
                            interactions_extension->cubic_axis1_xyz[0],
                            interactions_extension->cubic_axis1_xyz[1],
                            interactions_extension->cubic_axis1_xyz[2]};
                        double c2_raw[3] = {
                            interactions_extension->cubic_axis2_xyz[0],
                            interactions_extension->cubic_axis2_xyz[1],
                            interactions_extension->cubic_axis2_xyz[2]};
                        double c1[3]{}, c2[3]{}, c3[3]{};
                        normalize_vec3(c1_raw, c1, kDefaultAxisX);
                        const double proj12 = dot3(c2_raw, c1);
                        double c2_orth[3] = {
                            c2_raw[0] - proj12 * c1[0],
                            c2_raw[1] - proj12 * c1[1],
                            c2_raw[2] - proj12 * c1[2]};
                        if (!finite_positive(std::hypot(std::hypot(c2_orth[0], c2_orth[1]), c2_orth[2]))) {
                            const double *alt = std::abs(c1[0]) < 0.9 ? kDefaultAxisX : kDefaultAxisY;
                            const double p = dot3(alt, c1);
                            c2_orth[0] = alt[0] - p * c1[0];
                            c2_orth[1] = alt[1] - p * c1[1];
                            c2_orth[2] = alt[2] - p * c1[2];
                        }
                        normalize_vec3(c2_orth, c2, kDefaultAxisY);
                        c3[0] = c1[1] * c2[2] - c1[2] * c2[1];
                        c3[1] = c1[2] * c2[0] - c1[0] * c2[2];
                        c3[2] = c1[0] * c2[1] - c1[1] * c2[0];
                        const double m_c[3] = {dot3(m0, c1), dot3(m0, c2), dot3(m0, c3)};
                        const auto deriv = fullmag::fem::cubic_crystal_derivatives(m_c, kc1, kc2, kc3);
                        const double *axes[3] = {c1, c2, c3};
                        for (int p = 0; p < 3; ++p) {
                            for (int q_idx = 0; q_idx < 3; ++q_idx) {
                                const double hpq = deriv.hessian[p][q_idx];
                                if (hpq == 0.0) continue;
                                for (int a = 0; a < 3; ++a) {
                                    for (int b = 0; b < 3; ++b) {
                                        hess_ani[a][b] += hpq * axes[p][a] * axes[q_idx][b];
                                    }
                                }
                            }
                        }
                    }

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
                            const double mass_w = row_sign * column_sign * weight *
                                shape[local_row] * shape[local_column];
                            for (std::uint32_t row_component = 0; row_component < 2u; ++row_component) {
                                const double *er = row_tangent[row_component];
                                for (std::uint32_t column_component = 0; column_component < 2u;
                                     ++column_component) {
                                    const double *ec = column_tangent[column_component];
                                    double ani_proj = 0.0;
                                    for (int a = 0; a < 3; ++a) {
                                        for (int b = 0; b < 3; ++b) {
                                            ani_proj += er[a] * hess_ani[a][b] * ec[b];
                                        }
                                    }
                                    assembled.add(
                                        2u * row_node + row_component,
                                        2u * column_node + column_component,
                                        mass_w * (mu0 * ms * h_parallel * dot3(er, ec) + ani_proj));
                                }
                            }
                        }
                    }
                }
            }
            }
        }

        // C-2: Hermitian Bulk, Interfacial, and Rotated-Interfacial DMI weak
        // bilinear energy Hessian (real symmetric on full mesh -> strictly
        // Hermitian C_q(k)^H A_qq^DMI C_q(k) under Floquet projection!).
        if (ext_has_dmi) {
            constexpr double kDefaultNormalZ[3] = {0.0, 0.0, 1.0};
            double dmi_normal[3]{};
            normalize_vec3(
                interactions_extension->dmi_interface_normal_xyz,
                dmi_normal,
                kDefaultNormalZ);
            for (int element = 0; element < mesh->GetNE(); ++element) {
                if (magnetic_element_mask[static_cast<std::size_t>(element)] == 0u) {
                    continue;
                }
                mfem::Array<int> dofs;
                scalar_space->GetElementDofs(element, dofs);
                const mfem::FiniteElement *finite_element = scalar_space->GetFE(element);
                mfem::ElementTransformation *transformation = mesh->GetElementTransformation(element);
                const mfem::IntegrationRule &rule =
                    frequency_domain_p1_quadrature(*mesh, *finite_element);
                mfem::Vector shape(dofs.Size());
                mfem::DenseMatrix physical_dshape(dofs.Size(), 3);
                for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
                    const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
                    transformation->SetIntPoint(&point);
                    finite_element->CalcShape(point, shape);
                    finite_element->CalcPhysDShape(*transformation, physical_dshape);
                    const double weight = transformation->Weight() * point.weight;
                    if (!finite_positive(weight)) {
                        copy_error(error_message,
                                   "native magnetic A_qq DMI quadrature has non-positive weight");
                        return FrequencyDomainStatus::operator_error;
                    }
                    double d_ind = interactions_extension->uniform_interfacial_dmi_j_per_m2;
                    if (interactions_extension->interfacial_dmi_per_node_j_per_m2 != nullptr) {
                        d_ind = 0.0;
                        for (int k = 0; k < dofs.Size(); ++k) {
                            const std::uint64_t kn = static_cast<std::uint64_t>(
                                dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                            d_ind += shape[k] *
                                interactions_extension->interfacial_dmi_per_node_j_per_m2[kn];
                        }
                    }
                    double d_bulk = interactions_extension->uniform_bulk_dmi_j_per_m2;
                    if (interactions_extension->bulk_dmi_per_node_j_per_m2 != nullptr) {
                        d_bulk = 0.0;
                        for (int k = 0; k < dofs.Size(); ++k) {
                            const std::uint64_t kn = static_cast<std::uint64_t>(
                                dofs[k] >= 0 ? dofs[k] : -1 - dofs[k]);
                            d_bulk += shape[k] *
                                interactions_extension->bulk_dmi_per_node_j_per_m2[kn];
                        }
                    }
                    const double d_rot = interactions_extension->uniform_rotated_interfacial_dmi_j_per_m2;
                    if (d_ind == 0.0 && d_bulk == 0.0 && d_rot == 0.0) {
                        continue;
                    }
                    for (int local_row = 0; local_row < dofs.Size(); ++local_row) {
                        const std::uint64_t row_node = static_cast<std::uint64_t>(
                            dofs[local_row] >= 0 ? dofs[local_row] : -1 - dofs[local_row]);
                        const double row_sign = dofs[local_row] >= 0 ? 1.0 : -1.0;
                        const TangentFrameNode &row_frame =
                            tangent_frames[static_cast<std::size_t>(row_node)];
                        const double *row_tangent[2] = {row_frame.e1, row_frame.e2};
                        for (int local_col = 0; local_col < dofs.Size(); ++local_col) {
                            const std::uint64_t col_node = static_cast<std::uint64_t>(
                                dofs[local_col] >= 0 ? dofs[local_col] : -1 - dofs[local_col]);
                            const double col_sign = dofs[local_col] >= 0 ? 1.0 : -1.0;
                            const TangentFrameNode &col_frame =
                                tangent_frames[static_cast<std::size_t>(col_node)];
                            const double *col_tangent[2] = {col_frame.e1, col_frame.e2};
                            const double w_signed = row_sign * col_sign * weight;
                            for (std::uint32_t col_comp = 0u; col_comp < 2u; ++col_comp) {
                                const double *ec = col_tangent[col_comp];
                                fullmag::fem::DmiElementData data{};
                                data.weight = w_signed;
                                data.shape = shape[local_row];
                                for (int dir = 0; dir < 3; ++dir) {
                                    data.grad_shape[dir] = physical_dshape(local_row, dir);
                                }
                                for (int comp = 0; comp < 3; ++comp) {
                                    data.m_q[comp] = shape[local_col] * ec[comp];
                                    for (int dir = 0; dir < 3; ++dir) {
                                        data.grad_m[comp][dir] =
                                            ec[comp] * physical_dshape(local_col, dir);
                                    }
                                }
                                double res[3] = {0.0, 0.0, 0.0};
                                if (d_ind != 0.0) {
                                    fullmag::fem::dmi_accumulate_interfacial_residual(
                                        data, dmi_normal, d_ind, res);
                                }
                                if (d_bulk != 0.0) {
                                    fullmag::fem::dmi_accumulate_bulk_residual(data, d_bulk, res);
                                }
                                if (d_rot != 0.0) {
                                    fullmag::fem::dmi_accumulate_rotated_interfacial_residual(
                                        data, d_rot, res);
                                }
                                for (std::uint32_t row_comp = 0u; row_comp < 2u; ++row_comp) {
                                    const double val = dot3(row_tangent[row_comp], res);
                                    if (val != 0.0) {
                                        assembled.add(
                                            2u * row_node + row_comp,
                                            2u * col_node + col_comp,
                                            val);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // C-2: Surface Anisotropy Ks (exact 2nd variation on FM boundary faces:
        // delta^2 E_s = int_{Gamma_FM} 2*Ks * [(m0.u_s)^2 (e_c.e_d) - (e_c.u_s)(e_d.u_s)] N_i N_j dS).
        if (interactions_extension != nullptr &&
            interactions_extension->surface_anisotropy_ks_j_per_m2 != 0.0) {
            const double ks = interactions_extension->surface_anisotropy_ks_j_per_m2;
            const double axis_norm = std::hypot(
                std::hypot(interactions_extension->surface_anisotropy_axis_xyz[0],
                           interactions_extension->surface_anisotropy_axis_xyz[1]),
                interactions_extension->surface_anisotropy_axis_xyz[2]);
            const bool use_face_normal = !finite_positive(axis_norm);
            double fixed_us[3] = {0.0, 0.0, 1.0};
            if (!use_face_normal) {
                fixed_us[0] = interactions_extension->surface_anisotropy_axis_xyz[0] / axis_norm;
                fixed_us[1] = interactions_extension->surface_anisotropy_axis_xyz[1] / axis_norm;
                fixed_us[2] = interactions_extension->surface_anisotropy_axis_xyz[2] / axis_norm;
            }
            std::set<int> periodic_bdr_attrs;
            if (marker_maps != nullptr && periodic_boundary_markers != nullptr) {
                for (std::uint64_t i = 0u; i < periodic_boundary_marker_count; ++i) {
                    const int attr = marker_maps->boundary.attribute(periodic_boundary_markers[i]);
                    if (attr > 0) {
                        periodic_bdr_attrs.insert(attr);
                    }
                }
            }
            int required_bdr_attr = 0;
            if (interactions_extension->surface_anisotropy_boundary_marker != 0u) {
                required_bdr_attr = marker_maps != nullptr
                    ? marker_maps->boundary.attribute(
                          interactions_extension->surface_anisotropy_boundary_marker)
                    : static_cast<int>(interactions_extension->surface_anisotropy_boundary_marker);
            }
            // Map boundary face index -> boundary attribute so exterior FM faces
            // can be filtered against periodic seams or explicit surface markers.
            std::map<int, int> face_to_bdr_attr;
            for (int be = 0; be < mesh->GetNBE(); ++be) {
                face_to_bdr_attr[mesh->GetBdrElementFaceIndex(be)] = mesh->GetBdrAttribute(be);
            }
            mfem::Array<int> face_dofs;
            mfem::Vector shape;
            mfem::Vector normal(3);
            mfem::Vector fm_center(3);
            mfem::Vector face_pt(3);
            for (int face = 0; face < mesh->GetNumFaces(); ++face) {
                int e1 = -1;
                int e2 = -1;
                mesh->GetFaceElements(face, &e1, &e2);
                const bool m1 = e1 >= 0 &&
                    static_cast<std::uint64_t>(e1) < magnetic_element_count &&
                    magnetic_element_mask[static_cast<std::size_t>(e1)] != 0u;
                const bool m2 = e2 >= 0 &&
                    static_cast<std::uint64_t>(e2) < magnetic_element_count &&
                    magnetic_element_mask[static_cast<std::size_t>(e2)] != 0u;
                if (m1 == m2) {
                    // Skip interior FM-to-FM and air-to-air faces.
                    continue;
                }
                const auto bdr_it = face_to_bdr_attr.find(face);
                if (bdr_it != face_to_bdr_attr.end()) {
                    if (periodic_bdr_attrs.count(bdr_it->second) != 0u) {
                        continue;
                    }
                    if (required_bdr_attr > 0 && bdr_it->second != required_bdr_attr) {
                        continue;
                    }
                } else if (required_bdr_attr > 0) {
                    // Explicit boundary marker selected exterior faces only.
                    continue;
                }
                const int fm_elem = m1 ? e1 : e2;
                mesh->GetElementCenter(fm_elem, fm_center);
                const mfem::FiniteElement *ffe = scalar_space->GetFaceElement(face);
                mfem::FaceElementTransformations *ftr =
                    mesh->GetFaceElementTransformations(face);
                if (ffe == nullptr || ftr == nullptr || ftr->Face == nullptr) {
                    continue;
                }
                scalar_space->GetFaceDofs(face, face_dofs);
                shape.SetSize(face_dofs.Size());
                const auto &ir = poisson_curved(*mesh) ? curved_tri_rule<5>() :
                    mfem::IntRules.Get(ffe->GetGeomType(), std::max(4, 2 * ffe->GetOrder() + 2));
                for (int p = 0; p < ir.GetNPoints(); ++p) {
                    const mfem::IntegrationPoint &ip = ir.IntPoint(p);
                    ftr->Face->SetIntPoint(&ip);
                    ffe->CalcShape(ip, shape);
                    const double w = ftr->Face->Weight() * ip.weight;
                    if (!finite_positive(w)) {
                        continue;
                    }
                    double m0_f[3] = {0.0, 0.0, 0.0};
                    for (int k = 0; k < face_dofs.Size(); ++k) {
                        const std::uint64_t kn = static_cast<std::uint64_t>(
                            face_dofs[k] >= 0 ? face_dofs[k] : -1 - face_dofs[k]);
                        for (int a = 0; a < 3; ++a) {
                            m0_f[a] += shape[k] * descriptor.equilibrium_m0_xyz[3u * kn + a];
                        }
                    }
                    const double mn = std::sqrt(dot3(m0_f, m0_f));
                    if (!finite_positive(mn)) continue;
                    m0_f[0] /= mn;
                    m0_f[1] /= mn;
                    m0_f[2] /= mn;

                    double us[3] = {fixed_us[0], fixed_us[1], fixed_us[2]};
                    if (use_face_normal) {
                        mfem::CalcOrtho(ftr->Face->Jacobian(), normal);
                        const double nn = normal.Norml2();
                        if (!finite_positive(nn)) continue;
                        us[0] = normal[0] / nn;
                        us[1] = normal[1] / nn;
                        us[2] = normal[2] / nn;
                        ftr->Face->Transform(ip, face_pt);
                        const double out_dot =
                            (face_pt[0] - fm_center[0]) * us[0] +
                            (face_pt[1] - fm_center[1]) * us[1] +
                            (face_pt[2] - fm_center[2]) * us[2];
                        if (out_dot < 0.0) {
                            us[0] = -us[0];
                            us[1] = -us[1];
                            us[2] = -us[2];
                        }
                    }
                    const double m0_dot_us = dot3(m0_f, us);
                    const double m0_dot_us_sq = m0_dot_us * m0_dot_us;
                    for (int lr = 0; lr < face_dofs.Size(); ++lr) {
                        const std::uint64_t rn = static_cast<std::uint64_t>(
                            face_dofs[lr] >= 0 ? face_dofs[lr] : -1 - face_dofs[lr]);
                        const double rs = face_dofs[lr] >= 0 ? 1.0 : -1.0;
                        const TangentFrameNode &rf = tangent_frames[static_cast<std::size_t>(rn)];
                        const double *rt[2] = {rf.e1, rf.e2};
                        for (int lc = 0; lc < face_dofs.Size(); ++lc) {
                            const std::uint64_t cn = static_cast<std::uint64_t>(
                                face_dofs[lc] >= 0 ? face_dofs[lc] : -1 - face_dofs[lc]);
                            const double cs = face_dofs[lc] >= 0 ? 1.0 : -1.0;
                            const TangentFrameNode &cf = tangent_frames[static_cast<std::size_t>(cn)];
                            const double *ct[2] = {cf.e1, cf.e2};
                            const double sw = rs * cs * w * shape[lr] * shape[lc] * (2.0 * ks);
                            for (std::uint32_t rc = 0u; rc < 2u; ++rc) {
                                const double er_us = dot3(rt[rc], us);
                                for (std::uint32_t cc = 0u; cc < 2u; ++cc) {
                                    const double ec_us = dot3(ct[cc], us);
                                    const double val = sw * (
                                        m0_dot_us_sq * dot3(rt[rc], ct[cc]) - er_us * ec_us);
                                    if (val != 0.0) {
                                        assembled.add(2u * rn + rc, 2u * cn + cc, val);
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

        // C-2: Interlayer Exchange Coupling (IEC / RKKY bilinear J1 + biquadratic J2).
        if (interactions_extension != nullptr && interactions_extension->iec_pair_count > 0u) {
            for (std::uint64_t idx = 0u; idx < interactions_extension->iec_pair_count; ++idx) {
                const FullmagFemModalIecPair &p = interactions_extension->iec_pairs[idx];
                const std::uint64_t a = p.node_a;
                const std::uint64_t b = p.node_b;
                const double *ma = &descriptor.equilibrium_m0_xyz[3u * a];
                const double *mb = &descriptor.equilibrium_m0_xyz[3u * b];
                const TangentFrameNode &fa = tangent_frames[static_cast<std::size_t>(a)];
                const TangentFrameNode &fb = tangent_frames[static_cast<std::size_t>(b)];
                const double *ea[2] = {fa.e1, fa.e2};
                const double *eb[2] = {fb.e1, fb.e2};
                const double c = dot3(ma, mb);
                const double area = p.area_m2;
                const double j1 = p.j1_j_per_m2;
                const double j2 = p.j2_j_per_m2;
                const double self_diag = area * (j1 * c + 2.0 * j2 * c * c);
                const double cross_iso = -area * (j1 + 2.0 * j2 * c);
                for (std::uint32_t r = 0u; r < 2u; ++r) {
                    const double ea_mb_r = dot3(ea[r], mb);
                    const double eb_ma_r = dot3(eb[r], ma);
                    for (std::uint32_t s = 0u; s < 2u; ++s) {
                        const double ea_mb_s = dot3(ea[s], mb);
                        const double eb_ma_s = dot3(eb[s], ma);
                        // Self (a, a) and (b, b)
                        const double aa = (r == s ? self_diag : 0.0) -
                            2.0 * area * j2 * ea_mb_r * ea_mb_s;
                        const double bb = (r == s ? self_diag : 0.0) -
                            2.0 * area * j2 * eb_ma_r * eb_ma_s;
                        if (aa != 0.0) assembled.add(2u * a + r, 2u * a + s, aa);
                        if (bb != 0.0) assembled.add(2u * b + r, 2u * b + s, bb);
                        // Cross (a, b) and symmetric (b, a)
                        const double ab = cross_iso * dot3(ea[r], eb[s]) -
                            2.0 * area * j2 * ea_mb_r * dot3(eb[s], ma);
                        if (ab != 0.0) {
                            assembled.add(2u * a + r, 2u * b + s, ab);
                            assembled.add(2u * b + s, 2u * a + r, ab);
                        }
                    }
                }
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
        mfem::FiniteElementSpace &phi_space =
            request.potential_space != nullptr ? *request.potential_space : *request.scalar_space;
        if (phi_space.GetMesh() != request.scalar_space->GetMesh()) {
            copy_error(out_result->error_message,
                       "shared-domain potential space must share the exact MFEM mesh as scalar_space");
            return out_result->status;
        }
        const int phi_order = phi_space.GetFE(0)->GetOrder();
        if (phi_order != 1 && phi_order != 2) {
            copy_error(out_result->error_message,
                       "shared-domain potential space supports only H1 order 1 or 2");
            return out_result->status;
        }
        const bool is_mixed_p2 = phi_order > 1;
        const std::uint64_t full_phi_count =
            static_cast<std::uint64_t>(phi_space.GetVSize());
        const bool has_explicit_phi_map =
            is_mixed_p2 &&
            request.potential_reduced_dof != nullptr &&
            request.potential_reduced_dof_count > 0u;
        if (is_mixed_p2) {
            mfem::Mesh *check_mesh = request.scalar_space->GetMesh();
            for (int elem = 0; elem < check_mesh->GetNE(); ++elem) {
                if (check_mesh->GetElementBaseGeometry(elem) == mfem::Geometry::PYRAMID) {
                    copy_error(out_result->error_message,
                               "shared-domain P2 potential space is unsupported on meshes containing pyramid elements");
                    return out_result->status;
                }
            }
            if (has_explicit_phi_map) {
                std::string phi_class_error;
                if (!validate_classes(
                        request.potential_reduced_dof,
                        full_phi_count,
                        request.potential_reduced_dof_count,
                        false,
                        "potential_p2",
                        phi_class_error)) {
                    copy_error(out_result->error_message, phi_class_error.c_str());
                    return out_result->status;
                }
            } else if (request.magnetic_phase_constraint == nullptr ||
                       !request.skip_k0_blocks_for_floquet) {
                if (request.scalar_reduced_node_count != node_count ||
                    request.scalar_reduced_node == nullptr) {
                    copy_error(out_result->error_message,
                               "shared-domain P2 potential space requires periodic P2 DOF classes or open non-periodic scalar classes");
                    return out_result->status;
                }
                for (std::uint64_t idx = 0u; idx < node_count; ++idx) {
                    if (request.scalar_reduced_node[idx] != static_cast<std::uint32_t>(idx)) {
                        copy_error(out_result->error_message,
                                   "shared-domain P2 potential space requires explicit P2 classes for non-identity scalar classes");
                        return out_result->status;
                    }
                }
            }
        }
        const std::uint64_t reduced_phi_count = is_mixed_p2
            ? (has_explicit_phi_map ? request.potential_reduced_dof_count : full_phi_count)
            : request.scalar_reduced_node_count;
        std::vector<std::uint32_t> identity_phi_reduced;
        if (is_mixed_p2 && !has_explicit_phi_map) {
            identity_phi_reduced.resize(static_cast<std::size_t>(full_phi_count));
            for (std::uint64_t idx = 0u; idx < full_phi_count; ++idx) {
                identity_phi_reduced[static_cast<std::size_t>(idx)] =
                    static_cast<std::uint32_t>(idx);
            }
        }
        const std::uint32_t *phi_reduced_map = is_mixed_p2
            ? (has_explicit_phi_map ? request.potential_reduced_dof : identity_phi_reduced.data())
            : request.scalar_reduced_node;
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
        case PoissonAirboxBoundaryKind::dtn_robin:
            if (!finite_positive(request.robin_beta) || request.robin_boundary_marker == nullptr) {
                copy_error(out_result->error_message,
                           "Robin/DtN shared-domain assembly requires beta>0 and a boundary marker");
                return out_result->status;
            }
            break;
        case PoissonAirboxBoundaryKind::robin_local:
            if (request.robin_boundary_marker == nullptr ||
                !std::isfinite(request.robin_local_scale) || request.robin_local_scale < 0.0) {
                copy_error(out_result->error_message,
                           "local Robin shared-domain assembly requires a boundary marker and non-negative scale");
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

        const bool is_floquet_phase_path = request.magnetic_phase_constraint != nullptr;
        const bool skip_k0_blocks = is_floquet_phase_path && request.skip_k0_blocks_for_floquet;
        const auto boundary_token = [](PoissonAirboxBoundaryKind kind) -> const char * {
            switch (kind) {
            case PoissonAirboxBoundaryKind::robin:
                return "poisson_robin";
            case PoissonAirboxBoundaryKind::dtn_robin:
                return "poisson_dtn_robin";
            case PoissonAirboxBoundaryKind::robin_local:
                return "poisson_robin_local";
            case PoissonAirboxBoundaryKind::dirichlet:
                return "poisson_dirichlet";
            case PoissonAirboxBoundaryKind::pure_neumann:
            default:
                return "pure_neumann";
            }
        };
        if (!is_floquet_phase_path) {
            std::strncpy(
                out_result->k0_demag_probe.outer_boundary_kind,
                boundary_token(request.boundary_kind),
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
                static_cast<std::size_t>(reduced_phi_count), 0.0);
            probe.h_functional_global_z.assign(
                static_cast<std::size_t>(reduced_phi_count), 0.0);
        }

        mfem::Mesh *mesh = request.scalar_space->GetMesh();
        std::set<std::uint32_t> reduced_dirichlet_dofs;
        // C-6: Skip redundant k=0 P and A_qq assembly when assembling the
        // production sparse Floquet operator (Floquet builds its own complex blocks).
        if (!skip_k0_blocks) {
            std::unique_ptr<mfem::ConstantCoefficient> robin_coefficient;
            mfem::BilinearForm scalar_form(&phi_space);
            scalar_form.AddDomainIntegrator(poisson_diffusion_integrator(*mesh));
            if (request.boundary_kind == PoissonAirboxBoundaryKind::robin ||
                request.boundary_kind == PoissonAirboxBoundaryKind::dtn_robin) {
                robin_coefficient = std::make_unique<mfem::ConstantCoefficient>(request.robin_beta);
                scalar_form.AddBoundaryIntegrator(
                    poisson_boundary_mass(*mesh, new mfem::BoundaryMassIntegrator(*robin_coefficient)),
                    *request.robin_boundary_marker);
            }
            scalar_form.Assemble();
            scalar_form.Finalize();
            std::unique_ptr<mfem::SparseMatrix> p_full(
                new mfem::SparseMatrix(scalar_form.SpMat()));
            if (request.boundary_kind == PoissonAirboxBoundaryKind::robin_local) {
                const std::array<double, 3> origin = request.has_robin_origin
                    ? request.robin_origin_xyz
                    : compute_magnetic_domain_centroid(
                          *mesh,
                          request.magnetic_element_mask,
                          request.magnetic_element_count);
                mfem::SparseMatrix local_robin_mat(
                    static_cast<int>(full_phi_count), static_cast<int>(full_phi_count));
                assemble_local_robin_boundary_matrix(
                    phi_space,
                    *request.robin_boundary_marker,
                    origin,
                    request.robin_local_scale,
                    local_robin_mat);
                p_full.reset(mfem::Add(1.0, *p_full, 1.0, local_robin_mat));
            }

            if (request.boundary_kind == PoissonAirboxBoundaryKind::dirichlet) {
                // R-6: Close essential DOFs over periodic scalar_reduced_node
                // equivalence classes BEFORE eliminating on p_full, and scale
                // eliminated diagonals to the mean interior diagonal so P has
                // no 1e8 scale jump against h ~ 1e-8.
                mfem::Array<int> raw_essential;
                phi_space.GetEssentialTrueDofs(
                    *request.robin_boundary_marker,
                    raw_essential);
                for (int index = 0; index < raw_essential.Size(); ++index) {
                    const int dof = raw_essential[index];
                    if (dof >= 0 && static_cast<std::uint64_t>(dof) < full_phi_count) {
                        reduced_dirichlet_dofs.insert(
                            phi_reduced_map[static_cast<std::size_t>(dof)]);
                    }
                }
                double diag_sum = 0.0;
                std::size_t diag_count = 0u;
                for (std::uint64_t dof = 0u; dof < full_phi_count; ++dof) {
                    if (reduced_dirichlet_dofs.count(phi_reduced_map[dof]) == 0u) {
                        const double d = (*p_full)(static_cast<int>(dof), static_cast<int>(dof));
                        if (std::isfinite(d) && d > 0.0) {
                            diag_sum += d;
                            ++diag_count;
                        }
                    }
                }
                const double diag_scale = diag_count > 0u
                    ? (diag_sum / static_cast<double>(diag_count))
                    : 1.0;
                for (std::uint64_t dof = 0u; dof < full_phi_count; ++dof) {
                    if (reduced_dirichlet_dofs.count(phi_reduced_map[dof]) != 0u) {
                        p_full->EliminateRowCol(static_cast<int>(dof), mfem::Operator::DIAG_ZERO);
                        p_full->Set(static_cast<int>(dof), static_cast<int>(dof), diag_scale);
                    }
                }
            }

            reduce_mfem_matrix_to_csr(
                *p_full,
                phi_reduced_map,
                reduced_phi_count,
                phi_reduced_map,
                reduced_phi_count,
                out_result->p);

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
        }

        std::unique_ptr<SparseAccumulator> a_phiq_full;
        if (!skip_k0_blocks) {
            a_phiq_full = std::make_unique<SparseAccumulator>(full_phi_count, full_q_count);
        }
        SparseAccumulator b_qq_full(full_q_count, full_q_count);
        std::unique_ptr<SparseAccumulator> d_qq_full;
        if (request.assemble_separate_damping_matrix) {
            d_qq_full = std::make_unique<SparseAccumulator>(full_q_count, full_q_count);
        }
        // The positive geometric metric is separate from the gyrotropic
        // pencil block and is retained only for phase-reduced Floquet owners.
        std::unique_ptr<SparseAccumulator> positive_tangent_mass_full;
        if (is_floquet_phase_path) {
            positive_tangent_mass_full = std::make_unique<SparseAccumulator>(
                full_q_count, full_q_count);
        }
        std::vector<double> lumped_ms_node_weight;
        std::vector<double> lumped_vol_node_weight;
        if (request.include_lumped_mass) {
            lumped_ms_node_weight.assign(static_cast<std::size_t>(node_count), 0.0);
            lumped_vol_node_weight.assign(static_cast<std::size_t>(node_count), 0.0);
        }
        const bool need_alpha_interp =
            request.include_gilbert_damping || request.assemble_separate_damping_matrix;
        mfem::Array<int> dofs;
        mfem::Array<int> phi_dofs;
        mfem::Vector shape;
        mfem::DenseMatrix phi_physical_dshape;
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
            request.scalar_space->GetElementDofs(element, dofs);
            phi_space.GetElementDofs(element, phi_dofs);
            const mfem::FiniteElement *finite_element = request.scalar_space->GetFE(element);
            const mfem::FiniteElement *phi_element = phi_space.GetFE(element);
            mfem::ElementTransformation *transformation =
                mesh->GetElementTransformation(element);
            const mfem::IntegrationRule &rule = is_mixed_p2 && !poisson_curved(*mesh)
                ? mfem::IntRules.Get(
                      phi_element->GetGeomType(),
                      std::max(frequency_domain_p1_quadrature_order(finite_element->GetGeomType()),
                               2 * phi_element->GetOrder()))
                : frequency_domain_p1_quadrature(*mesh, *finite_element);
            shape.SetSize(dofs.Size());
            phi_physical_dshape.SetSize(phi_dofs.Size(), 3);
            for (int point_index = 0; point_index < rule.GetNPoints(); ++point_index) {
                const mfem::IntegrationPoint &point = rule.IntPoint(point_index);
                transformation->SetIntPoint(&point);
                finite_element->CalcShape(point, shape);
                phi_element->CalcPhysDShape(*transformation, phi_physical_dshape);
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
                    if (need_alpha_interp) {
                        alpha += shape[local] * node_alpha(request, node);
                    }
                }
                if (request.dg0_ms_per_element_a_per_m != nullptr) {
                    ms = elem_dg0_ms;
                }
                double gilbert_scale = 0.0;
                if (need_alpha_interp && !request.include_lumped_mass) {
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
                    }
                    for (int local_phi = 0; local_phi < phi_dofs.Size(); ++local_phi) {
                        const std::uint64_t phi_dof = static_cast<std::uint64_t>(
                            phi_dofs[local_phi] >= 0 ? phi_dofs[local_phi] : -1 - phi_dofs[local_phi]);
                        const double phi_sign = phi_dofs[local_phi] >= 0 ? 1.0 : -1.0;
                        const std::uint32_t scalar_class = phi_reduced_map[phi_dof];
                        probe.h_functional_global_y[scalar_class] +=
                            -phi_sign * phi_physical_dshape(local_phi, 1) * weight;
                        probe.h_functional_global_z[scalar_class] +=
                            -phi_sign * phi_physical_dshape(local_phi, 2) * weight;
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
                if (!skip_k0_blocks) {
                    for (int local_test = 0; local_test < phi_dofs.Size(); ++local_test) {
                        const std::uint64_t test_phi_dof = static_cast<std::uint64_t>(
                            phi_dofs[local_test] >= 0 ? phi_dofs[local_test] : -1 - phi_dofs[local_test]);
                        const double test_sign = phi_dofs[local_test] >= 0 ? 1.0 : -1.0;
                        const double grad_test[3] = {
                            phi_physical_dshape(local_test, 0),
                            phi_physical_dshape(local_test, 1),
                            phi_physical_dshape(local_test, 2)};
                        for (int local_trial = 0; local_trial < dofs.Size(); ++local_trial) {
                            const std::uint64_t trial_node = static_cast<std::uint64_t>(
                                dofs[local_trial] >= 0 ? dofs[local_trial] : -1 - dofs[local_trial]);
                            const double trial_sign = dofs[local_trial] >= 0 ? 1.0 : -1.0;
                            for (std::uint32_t component = 0; component < 2u; ++component) {
                                const double *trial_frame = component == 0u
                                    ? request.tangent_frames[trial_node].e1
                                    : request.tangent_frames[trial_node].e2;
                                const double source_projection =
                                    trial_frame[0] * grad_test[0] +
                                    trial_frame[1] * grad_test[1] +
                                    trial_frame[2] * grad_test[2];
                                const double source_entry =
                                    -test_sign * trial_sign * ms * shape[local_trial] *
                                    source_projection * weight;
                                const std::uint64_t magnetic_dof = 2u * trial_node + component;
                                a_phiq_full->add(test_phi_dof, magnetic_dof, source_entry);
                            }
                        }
                    }
                }
                for (int local_test = 0; local_test < dofs.Size(); ++local_test) {
                    const std::uint64_t test_node = static_cast<std::uint64_t>(
                        dofs[local_test] >= 0 ? dofs[local_test] : -1 - dofs[local_test]);
                    const double test_sign = dofs[local_test] >= 0 ? 1.0 : -1.0;
                    for (int local_trial = 0; local_trial < dofs.Size(); ++local_trial) {
                        const std::uint64_t trial_node = static_cast<std::uint64_t>(
                            dofs[local_trial] >= 0 ? dofs[local_trial] : -1 - dofs[local_trial]);
                        const double trial_sign = dofs[local_trial] >= 0 ? 1.0 : -1.0;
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
                                    if (need_alpha_interp) {
                                        const double frame_dot =
                                            row_frame[0] * column_frame[0] +
                                            row_frame[1] * column_frame[1] +
                                            row_frame[2] * column_frame[2];
                                        const double positive_damping_entry =
                                            test_sign * trial_sign *
                                            shape[local_test] * shape[local_trial] *
                                            gilbert_scale * frame_dot * weight;
                                        if (!std::isfinite(positive_damping_entry)) {
                                            throw std::overflow_error(
                                                "shared-domain Gilbert damping mass entry is non-finite");
                                        }
                                        if (d_qq_full != nullptr) {
                                            d_qq_full->add(
                                                2u * test_node + row_component,
                                                2u * trial_node + column_component,
                                                positive_damping_entry);
                                        }
                                        if (request.include_gilbert_damping &&
                                            !request.assemble_separate_damping_matrix) {
                                            b_qq_full.add(
                                                2u * test_node + row_component,
                                                2u * trial_node + column_component,
                                                -positive_damping_entry);
                                        }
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
                if (need_alpha_interp) {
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
                if (need_alpha_interp) {
                    const double positive_damp = gyro_scale * alpha_node;
                    if (!std::isfinite(positive_damp)) {
                        throw std::overflow_error(
                            "shared-domain lumped Gilbert damping entry is non-finite");
                    }
                    if (d_qq_full != nullptr) {
                        d_qq_full->add(2u * node, 2u * node, positive_damp);
                        d_qq_full->add(2u * node + 1u, 2u * node + 1u, positive_damp);
                    }
                    if (request.include_gilbert_damping &&
                        !request.assemble_separate_damping_matrix) {
                        b_qq_full.add(2u * node, 2u * node, -positive_damp);
                        b_qq_full.add(2u * node + 1u, 2u * node + 1u, -positive_damp);
                    }
                }
                if (positive_tangent_mass_full != nullptr) {
                    positive_tangent_mass_full->add(2u * node, 2u * node, w_vol);
                    positive_tangent_mass_full->add(2u * node + 1u, 2u * node + 1u, w_vol);
                }
            }
        }

        if (!skip_k0_blocks) {
            SparseAccumulator a_phiq_reduced(
                reduced_phi_count,
                2u * request.magnetic_reduced_node_count);
            add_csr_rectangular(
                *a_phiq_full,
                phi_reduced_map,
                request.magnetic_reduced_node,
                1u,
                2u,
                a_phiq_reduced);
            a_phiq_reduced.finish(out_result->a_phiq);
            // Form A_qphi as the exact algebraic transpose -mu0 * A_phiq^T
            // in O(nnz) via two-pass counting sort: guarantees 0-ULP symmetry
            // for MUMPS LDL^T and GPU cuDSS.
            scale_transpose_real_csr(
                out_result->a_phiq,
                -request.mu0_T_m_A,
                out_result->a_qphi);
        }
        if (!is_floquet_phase_path) {
            SparseAccumulator b_qq_reduced(
                2u * request.magnetic_reduced_node_count,
                2u * request.magnetic_reduced_node_count);
            add_csr_rectangular(
                b_qq_full,
                request.magnetic_reduced_node,
                request.magnetic_reduced_node,
                2u,
                2u,
                b_qq_reduced);
            b_qq_reduced.finish(out_result->b_qq);
            if (d_qq_full != nullptr) {
                SparseAccumulator d_qq_reduced(
                    2u * request.magnetic_reduced_node_count,
                    2u * request.magnetic_reduced_node_count);
                add_csr_rectangular(
                    *d_qq_full,
                    request.magnetic_reduced_node,
                    request.magnetic_reduced_node,
                    2u,
                    2u,
                    d_qq_reduced);
                d_qq_reduced.finish(out_result->d_qq);
            }
        } else {
            b_qq_full.finish(out_result->floquet_full_b_qq);
            if (!project_real_csr_with_complex_constraint(
                    *request.magnetic_a_qq_csr,
                    phase_constraint,
                    out_result->floquet_a_qq,
                    error) ||
                !project_real_csr_with_complex_constraint(
                    out_result->floquet_full_b_qq.view(),
                    phase_constraint,
                    out_result->floquet_b_qq,
                    error)) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
            if (d_qq_full != nullptr &&
                !project_accumulator_with_complex_constraint(
                    *d_qq_full,
                    phase_constraint,
                    out_result->floquet_d_qq,
                    error)) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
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

        if (request.boundary_kind == PoissonAirboxBoundaryKind::pure_neumann &&
            request.pure_neumann_gauge_policy ==
                PoissonAirboxPureNeumannGaugePolicy::mean_zero_augmented) {
            out_result->phi_mean_weights.assign(
                static_cast<std::size_t>(reduced_phi_count), 0.0);
            if (!is_mixed_p2) {
                mfem::ConstantCoefficient one(1.0);
                mfem::LinearForm mean_form(&phi_space);
                auto *mean = new mfem::DomainLFIntegrator(one);
                if (poisson_curved(*mesh)) mean->SetIntRule(&curved_tet_rule<5>());
                mean_form.AddDomainIntegrator(mean);
                mean_form.Assemble();
                for (std::uint64_t dof = 0; dof < full_phi_count; ++dof) {
                    out_result->phi_mean_weights[
                        phi_reduced_map[dof]] += mean_form[static_cast<int>(dof)];
                }
            } else {
                // On H1(P2) tetrahedra, vertex basis functions have negative
                // integral (-V/20 < 0), whereas diagonal L2 mass int phi_i^2 dV
                // is strictly positive for every DOF on every cell type and
                // normalizes to w^T * 1 = 1, removing only the constant
                // pure-Neumann shift without affecting grad(phi) or eigenvalues.
                mfem::ConstantCoefficient one(1.0);
                mfem::MassIntegrator mass_integrator(one);
                if (poisson_curved(*mesh)) mass_integrator.SetIntRule(&curved_tet_rule<5>());
                mfem::Array<int> element_dofs;
                mfem::DenseMatrix element_mass;
                const int element_count = mesh->GetNE();
                for (int element = 0; element < element_count; ++element) {
                    phi_space.GetElementDofs(element, element_dofs);
                    const mfem::FiniteElement *fe = phi_space.GetFE(element);
                    mfem::ElementTransformation *tr =
                        mesh->GetElementTransformation(element);
                    mass_integrator.AssembleElementMatrix(*fe, *tr, element_mass);
                    for (int a = 0; a < element_dofs.Size(); ++a) {
                        const int raw_dof = element_dofs[a];
                        const int dof = raw_dof >= 0 ? raw_dof : (-1 - raw_dof);
                        if (dof >= 0 &&
                            static_cast<std::uint64_t>(dof) < full_phi_count) {
                            out_result->phi_mean_weights[phi_reduced_map[dof]] +=
                                element_mass(a, a);
                        }
                    }
                }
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
        } else if (request.boundary_kind == PoissonAirboxBoundaryKind::dirichlet &&
                   !skip_k0_blocks) {
            out_result->dirichlet_dofs.assign(
                reduced_dirichlet_dofs.begin(), reduced_dirichlet_dofs.end());
            for (std::uint32_t dof : reduced_dirichlet_dofs) {
                if (dof < out_result->k0_demag_probe.h_functional_global_y.size()) {
                    out_result->k0_demag_probe.h_functional_global_y[dof] = 0.0;
                    out_result->k0_demag_probe.h_functional_global_z[dof] = 0.0;
                }
            }
            eliminate_rows_and_columns(
                out_result->a_phiq,
                reduced_dirichlet_dofs,
                {});
            eliminate_rows_and_columns(
                out_result->a_qphi,
                {},
                reduced_dirichlet_dofs);
        }

        const char *boundary = boundary_token(request.boundary_kind);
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
        std::strncpy(
            out_result->damping_mode,
            request.assemble_separate_damping_matrix
                ? "perturbative_first_order"
                : (request.include_gilbert_damping ? "exact_non_hermitian" : "ignore"),
            sizeof(out_result->damping_mode) - 1u);

        CanonicalDigestBuilder digest("poisson_airbox_shared_domain.assembly.v1");
        digest.add_u64("full_phi_dof_count", full_phi_count);
        digest.add_u64("full_q_dof_count", full_q_count);
        digest.add_u64("phi_dof_count", reduced_phi_count);
        digest.add_u64("q_dof_count", 2u * request.magnetic_reduced_node_count);
        if (is_mixed_p2) {
            digest.add_u64("potential_order", static_cast<std::uint64_t>(phi_order));
        }
        digest.add_string("boundary_kind", boundary);
        digest.add_string("gauge_policy", gauge);
        const bool curved = poisson_curved(*mesh);
        const char *policy = curved ? kFrequencyDomainCurvedQuadraturePolicy :
                                      kFrequencyDomainP1QuadraturePolicy;
        digest.add_string("quadrature_policy", policy);
        if (curved) {
            const auto &nodes = *mesh->GetNodes();
            const auto *coordinates = nodes.HostRead();
            digest.add_u64("geometry.coordinate_count", static_cast<std::uint64_t>(nodes.Size()));
            for (int i = 0; i < nodes.Size(); ++i) digest.add_double("x", coordinates[i]);
        }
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
                frequency_domain_p1_quadrature(*mesh, *finite_element);
            const std::string geometry =
                frequency_domain_p1_geometry_name(finite_element->GetGeomType());
            const int requested_quadrature_order = curved ? 7 :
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
            quadrature_entries, quadrature_element_count, policy);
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
        out_result->full_phi_dof_count = full_phi_count;
        out_result->q_dof_count = 2u * request.magnetic_reduced_node_count;
        out_result->phi_dof_count = reduced_phi_count;
        out_result->magnetization_order = 1u;
        out_result->potential_order = static_cast<std::uint32_t>(phi_order);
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

namespace {

// The cache owns only the unphased magnetic Hessian. All Bloch constraints,
// Poisson blocks, projected matrices and their factorizations remain per q.
// A single entry bounds the lifetime and memory use to the current path.
struct BdmmAssemblyCacheState {
    std::uint64_t depth = 0;
    std::uint64_t hits = 0;
    std::string key{};
    PoissonAirboxSharedDomainCsrMatrix a_qq{};
};

thread_local BdmmAssemblyCacheState bdmm_assembly_cache;

// Keys are exact, process-local copies of the input values. They contain no
// addresses and do not rely on caller-provided identity strings alone. A
// bounded key also makes caching optional for very large meshes.
class BdmmAssemblyCacheKey {
public:
    template <typename T>
    bool scalar(const T &value)
    {
        return bytes(&value, 1u);
    }

    template <typename T>
    bool bytes(const T *data, std::uint64_t count)
    {
        constexpr std::size_t kMaxKeyBytes = 256u * 1024u * 1024u;
        if (count > (kMaxKeyBytes - value.size()) / sizeof(T) ||
            (count != 0u && data == nullptr)) {
            return false;
        }
        if (count != 0u) {
            value.append(reinterpret_cast<const char *>(data),
                         static_cast<std::size_t>(count) * sizeof(T));
        }
        return true;
    }

    template <typename T>
    bool span(const T *data, std::uint64_t count)
    {
        return scalar(count) && bytes(data, count);
    }

    bool string(const char *text)
    {
        const std::uint64_t size = text != nullptr ? std::strlen(text) : 0u;
        return scalar(size) && bytes(text, size);
    }

    std::string value{};
};

// Limit reuse to the exchange, static-field and dynamic-demag model. More
// complex interactions have additional input views and retain normal assembly.
// The payload has already passed the shared-domain contract validation.
bool make_bdmm_magnetic_hessian_key(
    const FullmagFemModalSharedDomainPayload &payload,
    const FullmagFemModalLinearizationDescriptor &descriptor,
    const std::vector<std::uint8_t> &magnetic_element_mask,
    double accepted_max_transverse_field_a_per_m,
    const FullmagFemModalMtjExtensionV1 *mtj_extension,
    const FullmagFemModalInteractionsExtensionV1 *interactions,
    std::string &out_key) noexcept
{
    constexpr std::uint32_t kSupportedTerms = FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD | FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG;
    constexpr std::uint32_t kSupportedFlags =
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1 |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2 |
        FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG;
    if (mtj_extension != nullptr || payload.mesh == nullptr ||
        (descriptor.term_presence_mask & ~kSupportedTerms) != 0u ||
        descriptor.exchange_edges != nullptr || descriptor.exchange_edge_count != 0u ||
        descriptor.node_count > std::numeric_limits<std::uint64_t>::max() / 6u ||
        descriptor.tangent_frame_xyz_count != 6u * descriptor.node_count ||
        descriptor.equilibrium_m0_xyz_count != 3u * descriptor.node_count ||
        descriptor.effective_field_h_eff0_xyz_count != 3u * descriptor.node_count ||
        (descriptor.saturation_magnetisation_a_per_m != nullptr &&
         descriptor.saturation_magnetisation_count != descriptor.node_count)) {
        return false;
    }
    if (interactions != nullptr &&
        ((interactions->flags & ~kSupportedFlags) != 0u ||
         interactions->uniform_ku1_j_per_m3 != 0.0 ||
         interactions->uniform_ku2_j_per_m3 != 0.0 ||
         interactions->ku1_per_node_j_per_m3 != nullptr ||
         interactions->ku2_per_node_j_per_m3 != nullptr ||
         interactions->uniform_kc1_j_per_m3 != 0.0 ||
         interactions->uniform_kc2_j_per_m3 != 0.0 ||
         interactions->uniform_kc3_j_per_m3 != 0.0 ||
         interactions->kc1_per_node_j_per_m3 != nullptr ||
         interactions->kc2_per_node_j_per_m3 != nullptr ||
         interactions->kc3_per_node_j_per_m3 != nullptr ||
         interactions->uniform_interfacial_dmi_j_per_m2 != 0.0 ||
         interactions->uniform_bulk_dmi_j_per_m2 != 0.0 ||
         interactions->uniform_rotated_interfacial_dmi_j_per_m2 != 0.0 ||
         interactions->interfacial_dmi_per_node_j_per_m2 != nullptr ||
         interactions->bulk_dmi_per_node_j_per_m2 != nullptr ||
         interactions->surface_anisotropy_ks_j_per_m2 != 0.0 ||
         interactions->iec_pairs != nullptr || interactions->iec_pair_count != 0u ||
         (interactions->exchange_stiffness_per_node_j_per_m != nullptr &&
          interactions->exchange_stiffness_per_node_count != descriptor.node_count))) {
        return false;
    }
    try {
        // A hit bypasses the native producer, so keep its interaction contract
        // validation even when the physical inputs match a previously valid entry.
        char validation_error[256]{};
        if (!validate_interactions_extension(interactions, descriptor.node_count, validation_error)) {
            return false;
        }
        const fullmag_fem_mesh_desc &mesh = *payload.mesh;
        BdmmAssemblyCacheKey key;
        if (!key.scalar(mesh.abi_version) ||
            !key.span(mesh.nodes_xyz, mesh.nodes_xyz_len) ||
            !key.span(mesh.geometry_edges, mesh.geometry_edges_len) ||
            !key.span(mesh.geometry_points_m, mesh.geometry_points_m_len) ||
            !key.span(mesh.cell_types, mesh.cell_types_len) ||
            !key.span(mesh.cell_offsets, mesh.cell_offsets_len) ||
            !key.span(mesh.cell_nodes, mesh.cell_nodes_len) ||
            !key.span(mesh.cell_global_ordinals, mesh.cell_global_ordinals_len) ||
            !key.span(mesh.cell_markers, mesh.cell_markers_len) ||
            !key.span(mesh.facet_types, mesh.facet_types_len) ||
            !key.span(mesh.facet_roles, mesh.facet_roles_len) ||
            !key.span(mesh.facet_offsets, mesh.facet_offsets_len) ||
            !key.span(mesh.facet_nodes, mesh.facet_nodes_len) ||
            !key.span(mesh.facet_global_ordinals, mesh.facet_global_ordinals_len) ||
            !key.span(mesh.facet_markers, mesh.facet_markers_len) ||
            !key.span(mesh.periodic_node_pairs, mesh.periodic_node_pairs_len) ||
            !key.span(mesh.periodic_boundary_pair_markers, mesh.periodic_boundary_pair_markers_len) ||
            !key.span(magnetic_element_mask.data(), magnetic_element_mask.size()) ||
            !key.scalar(payload.magnetic_reduced_node_count) ||
            !key.span(payload.magnetic_reduced_node, descriptor.node_count) ||
            !key.scalar(descriptor.term_presence_mask) ||
            !key.span(descriptor.tangent_frame_xyz, descriptor.tangent_frame_xyz_count) ||
            !key.span(descriptor.equilibrium_m0_xyz, descriptor.equilibrium_m0_xyz_count) ||
            !key.span(descriptor.effective_field_h_eff0_xyz, descriptor.effective_field_h_eff0_xyz_count) ||
            !key.scalar(descriptor.saturation_magnetisation_a_per_m != nullptr) ||
            !key.span(descriptor.saturation_magnetisation_a_per_m,
                      descriptor.saturation_magnetisation_count) ||
            !key.scalar(descriptor.uniform_saturation_magnetisation_a_per_m) ||
            !key.string(descriptor.demag_provider_signature) ||
            !key.string(descriptor.operator_input_digest) ||
            !key.scalar(accepted_max_transverse_field_a_per_m) ||
            !key.scalar(payload.exchange_material_view != nullptr) ||
            (payload.exchange_material_view != nullptr &&
             (!key.scalar(payload.exchange_material_view->abi_version) ||
              !key.scalar(payload.exchange_material_view->struct_size) ||
              !key.scalar(payload.exchange_material_view->reserved0) ||
              !key.scalar(payload.exchange_material_view->reserved1) ||
              !key.string(payload.exchange_material_view->schema_version) ||
              !key.scalar(payload.exchange_material_view->material_kind) ||
              !key.scalar(payload.exchange_material_view->exchange_stiffness_j_per_m))) ||
            !key.scalar(interactions != nullptr) ||
            (interactions != nullptr &&
             (!key.scalar(interactions->flags) ||
              !key.scalar(interactions->exchange_stiffness_per_node_j_per_m != nullptr) ||
              !key.span(interactions->exchange_stiffness_per_node_j_per_m,
                        interactions->exchange_stiffness_per_node_count)))) {
            return false;
        }
        out_key = std::move(key.value);
        return true;
    } catch (...) {
        // Cache allocation failures must not change ordinary assembly.
        return false;
    }
}

} // namespace

FrequencyDomainStatus assemble_poisson_airbox_shared_domain_payload(
    const FullmagFemModalSharedDomainPayload &payload,
    PoissonAirboxSharedDomainAssemblyResult *out_result,
    const FrequencyDomainFloquetPeriodicPair *floquet_periodic_pairs,
    std::uint64_t floquet_periodic_pair_count,
    const std::array<double, 3> *floquet_k_rad_per_m,
    FloquetAirboxDynamicDemagKResult *out_floquet_dynamic_demag_k,
    bool materialize_dense_floquet,
    const FullmagFemModalMtjExtensionV1 *mtj_extension,
    bool include_gilbert_damping,
    bool assemble_separate_damping_matrix,
    double request_uniform_alpha) noexcept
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
        const FullmagFemModalInteractionsExtensionV1 *interactions_ext =
            extract_interactions_extension(payload);
        if (payload.abi_version < FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION ||
            payload.abi_version > FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION ||
            payload.struct_size < kV16PayloadSize ||
            payload.mesh == nullptr || payload.equilibrium_m0_xyz == nullptr ||
            payload.equilibrium_m0_xyz_count == 0u ||
            payload.scalar_reduced_node == nullptr ||
            payload.magnetic_reduced_node == nullptr ||
            payload.scalar_reduced_node_count == 0u ||
            payload.magnetic_reduced_node_count == 0u ||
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
        // The modal payload also owns unqualified Floquet and eigen paths.
        // Geometry-aware DOF preparation must not grant solver admission.
        if (!fullmag::fem::require_linear_solver_geometry(*payload.mesh, error) ||
            !import_modal_shared_domain_mesh(*payload.mesh, source, error)) {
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
        const bool request_p2_potential = interactions_ext != nullptr &&
            ((interactions_ext->flags & FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2) != 0u);
        std::unique_ptr<mfem::H1_FECollection> potential_collection;
        std::unique_ptr<mfem::FiniteElementSpace> potential_space;
        int resolved_potential_order = 1;
        if (request_p2_potential) {
            for (int elem = 0; elem < mesh->GetNE(); ++elem) {
                if (mesh->GetElementBaseGeometry(elem) == mfem::Geometry::PYRAMID) {
                    copy_error(out_result->error_message,
                               "shared-domain P2 potential is unsupported on meshes containing pyramid elements");
                    return out_result->status;
                }
            }
            potential_collection = std::make_unique<mfem::H1_FECollection>(2, mesh->Dimension());
            potential_space = std::make_unique<mfem::FiniteElementSpace>(
                mesh.get(), potential_collection.get());
            resolved_potential_order = 2;
        }
        mfem::FiniteElementSpace *effective_potential_space =
            potential_space != nullptr ? potential_space.get() : &scalar_space;
        std::vector<std::uint32_t> periodic_p2_reduced_dof;
        std::uint64_t periodic_p2_reduced_dof_count = 0u;
        if (resolved_potential_order > 1 &&
            (payload.magnetic_pair_count != 0u ||
             payload.airbox_pair_count != 0u ||
             payload.scalar_reduced_node_count != node_count)) {
            std::vector<std::array<double, 3>> vertex_translations;
            const std::uint32_t *pair_ptr =
                (payload.mesh != nullptr && payload.mesh->periodic_node_pairs != nullptr &&
                 payload.mesh->periodic_node_pairs_len > 0u)
                    ? payload.mesh->periodic_node_pairs
                    : nullptr;
            const std::uint64_t pair_len =
                pair_ptr != nullptr ? payload.mesh->periodic_node_pairs_len : 0u;
            std::vector<std::array<double, 3>> p2_dof_translations;
            if (!fullmag::fem::build_periodic_vertex_translations_from_mesh(
                    *mesh,
                    payload.scalar_reduced_node,
                    payload.scalar_reduced_node_count,
                    pair_ptr,
                    pair_len,
                    vertex_translations,
                    error) ||
                !fullmag::fem::build_periodic_potential_dof_classes(
                    *mesh,
                    *effective_potential_space,
                    payload.scalar_reduced_node,
                    payload.scalar_reduced_node_count,
                    vertex_translations,
                    periodic_p2_reduced_dof,
                    p2_dof_translations,
                    periodic_p2_reduced_dof_count,
                    error)) {
                copy_error(out_result->error_message, error.c_str());
                return out_result->status;
            }
        }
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
                descriptor_contract_error,
                interactions_ext != nullptr) != FrequencyDomainStatus::ok) {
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
        const bool local_robin_flag = interactions_ext != nullptr &&
            ((interactions_ext->flags & FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN) != 0u);
        if (std::strcmp(payload.boundary_kind, "robin_local") == 0 ||
            (std::strcmp(payload.boundary_kind, "robin") == 0 && local_robin_flag)) {
            boundary_kind = PoissonAirboxBoundaryKind::robin_local;
        } else if (std::strcmp(payload.boundary_kind, "dtn_robin") == 0) {
            boundary_kind = PoissonAirboxBoundaryKind::dtn_robin;
        } else if (std::strcmp(payload.boundary_kind, "robin") == 0) {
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
        const double resolved_robin_local_scale =
            (boundary_kind == PoissonAirboxBoundaryKind::robin_local &&
             finite_positive(payload.robin_beta))
            ? payload.robin_beta
            : 2.0;
        const bool resolved_has_robin_origin = interactions_ext != nullptr &&
            ((interactions_ext->flags & FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN) != 0u);
        const std::array<double, 3> resolved_robin_origin = resolved_has_robin_origin
            ? std::array<double, 3>{
                  interactions_ext->robin_origin_xyz[0],
                  interactions_ext->robin_origin_xyz[1],
                  interactions_ext->robin_origin_xyz[2]}
            : std::array<double, 3>{0.0, 0.0, 0.0};
        const bool ext_has_spatial_aex = interactions_ext != nullptr &&
            interactions_ext->exchange_stiffness_per_node_j_per_m != nullptr;
        if ((payload.linearization_descriptor->term_presence_mask &
             FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u &&
            payload.exchange_material_view == nullptr &&
            !ext_has_spatial_aex) {
            copy_error(out_result->error_message,
                       "linearization_descriptor_exchange_material_missing");
            return out_result->status;
        }
        PoissonAirboxSharedDomainAssemblyRequest request{};
        request.scalar_space = &scalar_space;
        request.potential_space = effective_potential_space;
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
        request.include_gilbert_damping = include_gilbert_damping;
        request.assemble_separate_damping_matrix = assemble_separate_damping_matrix;
        request.alpha_per_node = payload.linearization_descriptor->alpha_per_node;
        request.alpha_per_node_count =
            payload.linearization_descriptor->alpha_per_node_count;
        request.uniform_alpha = request_uniform_alpha;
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
            include_gilbert_damping ||
            (mtj_extension != nullptr &&
             (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING) != 0u);
        request.include_lumped_mass =
            (mtj_extension != nullptr &&
             (mtj_extension->mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS) != 0u) ||
            (interactions_ext != nullptr &&
             (interactions_ext->flags &
              FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG) != 0u);
        request.robin_local_scale = resolved_robin_local_scale;
        request.has_robin_origin = resolved_has_robin_origin;
        request.robin_origin_xyz = resolved_robin_origin;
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
        // Note 0830, eq-k0-consistent-h-parallel + R-1/R-14: the restoring scalar
        // m0 . H_eff0 must use the static demag of the same P1 operator as the
        // dynamic block (with static pure_neumann when dynamic BC is dtn_robin),
        // cached across k points, and with full transverse torque ||m0 x H_eff0_P1||
        // measured, reported, and optionally enforced.
        FullmagFemModalLinearizationDescriptor consistent_descriptor =
            *payload.linearization_descriptor;
        FullmagFemModalMtjExtensionV1 consistent_mtj_extension{};
        bool has_consistent_mtj_extension = mtj_extension != nullptr;
        if (has_consistent_mtj_extension) {
            consistent_mtj_extension = *mtj_extension;
        }
        std::vector<double> consistent_h_eff0_xyz;
        std::vector<double> consistent_volume_h_eff0_xyz;
        double static_demag_p1_max_transverse_torque = 0.0;
        std::uint64_t static_demag_max_torque_node = 0u;
        std::array<double, 3> static_demag_max_torque_xyz{0.0, 0.0, 0.0};
        bool static_demag_p1_computed = false;
        bool static_demag_p1_cache_hit = false;
        const double accepted_max_transverse_field_a_per_m =
            std::strcmp(payload.acceptance_criterion, "torque") == 0 &&
                std::strcmp(payload.acceptance_metric_kind, "max_torque_apm") == 0 &&
                std::strcmp(payload.acceptance_unit, "A/m") == 0
            ? payload.acceptance_threshold
            : -1.0;
        if ((consistent_descriptor.term_presence_mask &
             FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD) != 0u &&
            payload.linearization_h_demag0_xyz != nullptr) {
            const bool force_static_neumann =
                boundary_kind == PoissonAirboxBoundaryKind::dtn_robin ||
                (interactions_ext != nullptr &&
                 ((interactions_ext->flags &
                   FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN) != 0u));
            const PoissonAirboxBoundaryKind static_bc =
                force_static_neumann ? PoissonAirboxBoundaryKind::pure_neumann : boundary_kind;
            CanonicalDigestBuilder cache_key_builder("static_demag_p1_cache.v1");
            cache_key_builder.add_string("mesh_snapshot_id", payload.mesh_snapshot_id);
            cache_key_builder.add_string("equilibrium_digest", payload.equilibrium_digest);
            cache_key_builder.add_string("material_snapshot_id", payload.material_snapshot_id);
            cache_key_builder.add_u64("node_count", node_count);
            cache_key_builder.add_u64("scalar_reduced_count", payload.scalar_reduced_node_count);
            cache_key_builder.add_u64("magnetic_reduced_count", payload.magnetic_reduced_node_count);
            cache_key_builder.add_u64("static_bc", static_cast<std::uint64_t>(static_bc));
            if (resolved_potential_order > 1) {
                cache_key_builder.add_u64(
                    "potential_order",
                    static_cast<std::uint64_t>(resolved_potential_order));
            }
            cache_key_builder.add_double(
                "static_robin_beta",
                static_bc == PoissonAirboxBoundaryKind::robin ? payload.robin_beta : 0.0);
            cache_key_builder.add_double("robin_local_scale", resolved_robin_local_scale);
            cache_key_builder.add_u64("has_robin_origin", resolved_has_robin_origin ? 1u : 0u);
            for (int a = 0; a < 3; ++a) {
                cache_key_builder.add_double(
                    "robin_origin[" + std::to_string(a) + "]",
                    resolved_robin_origin[static_cast<std::size_t>(a)]);
            }
            const std::string cache_key = cache_key_builder.sha256_hex();

            std::vector<double> static_demag_p1;
            static_demag_p1_cache_hit =
                request.dg0_ms_per_element_a_per_m == nullptr &&
                static_demag_p1_cache().lookup(cache_key, static_demag_p1) &&
                static_demag_p1.size() == 3u * static_cast<std::size_t>(node_count);
            if (!static_demag_p1_cache_hit) {
                if (!recompute_shared_domain_static_demag_p1(
                        scalar_space,
                        magnetic_element_mask,
                        consistent_descriptor.equilibrium_m0_xyz,
                        saturation_magnetization,
                        payload.uniform_saturation_magnetisation_a_per_m,
                        payload.scalar_reduced_node,
                        payload.scalar_reduced_node_count,
                        payload.magnetic_reduced_node,
                        payload.magnetic_reduced_node_count,
                        static_bc,
                        payload.robin_beta,
                        resolved_robin_local_scale,
                        resolved_has_robin_origin,
                        resolved_robin_origin,
                        boundary_marker,
                        static_demag_p1,
                        error,
                        request.dg0_ms_per_element_a_per_m,
                        request.dg0_element_count,
                        effective_potential_space,
                        periodic_p2_reduced_dof.empty() ? nullptr : periodic_p2_reduced_dof.data(),
                        periodic_p2_reduced_dof_count)) {
                    copy_error(out_result->error_message, error.c_str());
                    return out_result->status;
                }
                if (request.dg0_ms_per_element_a_per_m == nullptr) {
                    static_demag_p1_cache().store(cache_key, static_demag_p1);
                }
            }
            static_demag_p1_computed = true;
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
                const double m_hat[3] = {m0[0] / m_norm, m0[1] / m_norm, m0[2] / m_norm};
                double h_full_p1[3]{};
                double shift = 0.0;
                for (std::size_t axis = 0; axis < 3u; ++axis) {
                    const double delta_hd =
                        static_demag_p1[3u * node + axis] -
                        payload.linearization_h_demag0_xyz[3u * node + axis];
                    h_full_p1[axis] = consistent_h_eff0_xyz[3u * node + axis] + delta_hd;
                    shift += m_hat[axis] * delta_hd;
                }
                // R-1: Measure full 3D transverse torque ||m0 x H_eff0_P1||_2.
                const double tx = m_hat[1] * h_full_p1[2] - m_hat[2] * h_full_p1[1];
                const double ty = m_hat[2] * h_full_p1[0] - m_hat[0] * h_full_p1[2];
                const double tz = m_hat[0] * h_full_p1[1] - m_hat[1] * h_full_p1[0];
                const double torque_norm = std::sqrt(tx * tx + ty * ty + tz * tz);
                if (!std::isfinite(torque_norm)) {
                    out_result->magnetization_order = 1u;
                    out_result->potential_order =
                        static_cast<std::uint32_t>(resolved_potential_order);
                    out_result->static_demag_p1_computed = static_demag_p1_computed;
                    out_result->static_demag_p1_cache_hit = static_demag_p1_cache_hit;
                    out_result->static_demag_max_transverse_torque_node = node;
                    out_result->status = FrequencyDomainStatus::validation_error;
                    copy_error(out_result->error_message,
                               "static_demag_p1_transverse_torque_non_finite");
                    return FrequencyDomainStatus::validation_error;
                }
                if (torque_norm > static_demag_p1_max_transverse_torque) {
                    static_demag_p1_max_transverse_torque = torque_norm;
                    static_demag_max_torque_node = node;
                    if (static_cast<int>(node) < mesh->GetNV()) {
                        const double *vx = mesh->GetVertex(static_cast<int>(node));
                        static_demag_max_torque_xyz = {vx[0], vx[1], vx[2]};
                    }
                }
                for (std::size_t axis = 0; axis < 3u; ++axis) {
                    consistent_h_eff0_xyz[3u * node + axis] += shift * m_hat[axis];
                    if (!consistent_volume_h_eff0_xyz.empty()) {
                        consistent_volume_h_eff0_xyz[3u * node + axis] += shift * m_hat[axis];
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
                "[fullmag-fem] k0 consistent static demag: potential_order=%d boundary=%s cache_hit=%d nodes=%llu "
                "mean_parallel_shift_a_per_m=%.6e max_abs_parallel_shift_a_per_m=%.6e "
                "max_transverse_torque_a_per_m=%.6e worst_node=%llu\n",
                resolved_potential_order,
                payload.boundary_kind,
                static_demag_p1_cache_hit ? 1 : 0,
                static_cast<unsigned long long>(shifted_nodes),
                shifted_nodes > 0u
                    ? static_cast<double>(parallel_shift_sum / shifted_nodes)
                    : 0.0,
                max_parallel_shift,
                static_demag_p1_max_transverse_torque,
                static_cast<unsigned long long>(static_demag_max_torque_node));
            if (interactions_ext != nullptr &&
                ((interactions_ext->flags &
                  FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE) != 0u)) {
                const double torque_tol =
                    interactions_ext->static_demag_p1_transverse_torque_tolerance_a_per_m > 0.0
                        ? interactions_ext->static_demag_p1_transverse_torque_tolerance_a_per_m
                        : accepted_max_transverse_field_a_per_m;
                if (torque_tol > 0.0 && static_demag_p1_max_transverse_torque > torque_tol) {
                    out_result->magnetization_order = 1u;
                    out_result->potential_order =
                        static_cast<std::uint32_t>(resolved_potential_order);
                    out_result->static_demag_p1_computed = static_demag_p1_computed;
                    out_result->static_demag_p1_cache_hit = static_demag_p1_cache_hit;
                    out_result->static_demag_p1_max_transverse_torque_a_per_m =
                        static_demag_p1_max_transverse_torque;
                    out_result->static_demag_max_transverse_torque_node =
                        static_demag_max_torque_node;
                    out_result->static_demag_max_transverse_torque_xyz =
                        static_demag_max_torque_xyz;
                    out_result->status = FrequencyDomainStatus::validation_error;
                    char msg_buf[256];
                    std::snprintf(
                        msg_buf,
                        sizeof(msg_buf),
                        "static_demag_p1_transverse_torque_exceeded: max=%.6e A/m > tol=%.6e A/m at node=%llu pos_m=(%.3e,%.3e,%.3e)",
                        static_demag_p1_max_transverse_torque,
                        torque_tol,
                        static_cast<unsigned long long>(static_demag_max_torque_node),
                        static_demag_max_torque_xyz[0],
                        static_demag_max_torque_xyz[1],
                        static_demag_max_torque_xyz[2]);
                    copy_error(out_result->error_message, msg_buf);
                    return FrequencyDomainStatus::validation_error;
                }
            }
        }
        const FullmagFemModalMtjExtensionV1 *effective_mtj_extension =
            has_consistent_mtj_extension ? &consistent_mtj_extension : nullptr;
        request.mtj_extension = effective_mtj_extension;
        std::vector<std::uint32_t> periodic_bdr_markers_vec(
            source.periodic_boundary_marker_set.begin(),
            source.periodic_boundary_marker_set.end());
        PoissonAirboxSharedDomainCsrMatrix native_magnetic_a_qq{};
        CsrMatrixView magnetic_a_qq{};
        {
            std::string cache_key;
            const bool cacheable = bdmm_assembly_cache.depth == 1u &&
                make_bdmm_magnetic_hessian_key(
                    payload, consistent_descriptor, magnetic_element_mask,
                    accepted_max_transverse_field_a_per_m, effective_mtj_extension,
                    interactions_ext, cache_key);
            bool cache_hit = false;
            if (cacheable && !bdmm_assembly_cache.key.empty() &&
                bdmm_assembly_cache.key == cache_key) {
                try {
                    native_magnetic_a_qq = bdmm_assembly_cache.a_qq;
                    if (bdmm_assembly_cache.hits < std::numeric_limits<std::uint64_t>::max()) {
                        ++bdmm_assembly_cache.hits;
                    }
                    cache_hit = true;
                } catch (...) {
                    // Retry the ordinary producer if the cached copy cannot be allocated.
                }
            }
            if (!cache_hit) {
                char native_error[256]{};
                const FrequencyDomainStatus native_status = assemble_native_magnetic_a_qq(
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
                    effective_mtj_extension,
                    interactions_ext,
                    &marker_maps,
                    periodic_bdr_markers_vec.empty() ? nullptr : periodic_bdr_markers_vec.data(),
                    periodic_bdr_markers_vec.size(),
                    payload.magnetic_reduced_node,
                    payload.magnetic_reduced_node_count);
                if (native_status != FrequencyDomainStatus::ok) {
                    copy_error(out_result->error_message, native_error);
                    out_result->status = native_status;
                    return native_status;
                }
                if (cacheable) {
                    // Invalidate the previous key before copying, including
                    // when allocation fails partway through the copy.
                    bdmm_assembly_cache.key.clear();
                    try {
                        bdmm_assembly_cache.a_qq = native_magnetic_a_qq;
                        bdmm_assembly_cache.key = std::move(cache_key);
                    } catch (...) {
                        bdmm_assembly_cache.a_qq = PoissonAirboxSharedDomainCsrMatrix{};
                    }
                }
            }
            magnetic_a_qq = native_magnetic_a_qq.view();
            request.magnetic_a_qq_csr = &magnetic_a_qq;
        }
        request.scalar_reduced_node = payload.scalar_reduced_node;
        request.scalar_reduced_node_count = payload.scalar_reduced_node_count;
        request.potential_reduced_dof =
            periodic_p2_reduced_dof.empty() ? nullptr : periodic_p2_reduced_dof.data();
        request.potential_reduced_dof_count = periodic_p2_reduced_dof_count;
        request.magnetic_reduced_node = payload.magnetic_reduced_node;
        request.magnetic_reduced_node_count = payload.magnetic_reduced_node_count;
        request.equivalence_classes_complete = true;
        double effective_robin_beta = payload.robin_beta;
        if (boundary_kind == PoissonAirboxBoundaryKind::dtn_robin &&
            effective_robin_beta == 0.0 &&
            has_floquet_wavevector && floquet_k_rad_per_m != nullptr) {
            effective_robin_beta = std::sqrt(
                (*floquet_k_rad_per_m)[0] * (*floquet_k_rad_per_m)[0] +
                (*floquet_k_rad_per_m)[1] * (*floquet_k_rad_per_m)[1] +
                (*floquet_k_rad_per_m)[2] * (*floquet_k_rad_per_m)[2]);
        }
        request.boundary_kind = boundary_kind;
        request.robin_beta = effective_robin_beta;
        request.robin_boundary_marker = boundary_marker.Size() > 0 ? &boundary_marker : nullptr;
        if (has_floquet_wavevector) {
            request.pure_neumann_gauge_policy =
                PoissonAirboxPureNeumannGaugePolicy::require_invertible;
        }
        const auto assemble_k0 = [&]() noexcept {
            const FrequencyDomainStatus st =
                assemble_poisson_airbox_shared_domain(request, out_result);
            out_result->static_demag_p1_max_transverse_torque_a_per_m =
                static_demag_p1_max_transverse_torque;
            out_result->static_demag_max_transverse_torque_node =
                static_demag_max_torque_node;
            out_result->static_demag_max_transverse_torque_xyz =
                static_demag_max_torque_xyz;
            out_result->static_demag_p1_computed = static_demag_p1_computed;
            out_result->static_demag_p1_cache_hit = static_demag_p1_cache_hit;
            return st;
        };
        if (!has_floquet_wavevector) {
            return assemble_k0();
        }

        FloquetAirboxSharedDomainBlockRequest floquet_blocks_request{};
        floquet_blocks_request.scalar_space = &scalar_space;
        floquet_blocks_request.potential_space = effective_potential_space;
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
        case PoissonAirboxBoundaryKind::dtn_robin:
            floquet_blocks_request.boundary_kind = FloquetAirboxBoundaryKind::dtn_robin;
            break;
        case PoissonAirboxBoundaryKind::robin_local:
            floquet_blocks_request.boundary_kind = FloquetAirboxBoundaryKind::robin_local;
            break;
        case PoissonAirboxBoundaryKind::dirichlet:
            floquet_blocks_request.boundary_kind = FloquetAirboxBoundaryKind::dirichlet;
            break;
        case PoissonAirboxBoundaryKind::pure_neumann:
            floquet_blocks_request.boundary_kind = FloquetAirboxBoundaryKind::pure_neumann;
            break;
        default:
            break;
        }
        floquet_blocks_request.robin_beta = effective_robin_beta;
        floquet_blocks_request.robin_local_scale = resolved_robin_local_scale;
        floquet_blocks_request.has_robin_origin = resolved_has_robin_origin;
        floquet_blocks_request.robin_origin_xyz = resolved_robin_origin;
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
        request.skip_k0_blocks_for_floquet = !materialize_dense_floquet;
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
            !project_complex_csr_by_constraints(
                scalar_constraint,
                scalar_operator,
                scalar_constraint,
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
        if (!project_complex_csr_by_constraints(
                scalar_constraint,
                tangent_source,
                tangent_constraint,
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
        out_result->phi_dof_count = out_result->floquet_p.row_count;
        out_result->full_phi_dof_count =
            static_cast<std::uint64_t>(effective_potential_space->GetVSize());
        out_result->potential_order = static_cast<std::uint32_t>(resolved_potential_order);
        out_result->static_demag_p1_max_transverse_torque_a_per_m =
            static_demag_p1_max_transverse_torque;
        out_result->static_demag_p1_computed = static_demag_p1_computed;
        out_result->static_demag_p1_cache_hit = static_demag_p1_cache_hit;
        // C-6: Compute canonical Floquet operator_digest over k, boundary kind,
        // robin_beta, and all final complex Floquet blocks so k=0, +k, -k are
        // uniquely and canonically identified.
        {
            CanonicalDigestBuilder floquet_digest(
                "poisson_airbox_shared_domain.floquet_assembly.v2");
            floquet_digest.add_string("base_operator_digest", out_result->operator_digest);
            if (resolved_potential_order > 1) {
                floquet_digest.add_u64(
                    "potential_order",
                    static_cast<std::uint64_t>(resolved_potential_order));
            }
            floquet_digest.add_double("k_x", out_result->floquet_k_rad_per_m[0]);
            floquet_digest.add_double("k_y", out_result->floquet_k_rad_per_m[1]);
            floquet_digest.add_double("k_z", out_result->floquet_k_rad_per_m[2]);
            floquet_digest.add_string("boundary_kind", out_result->boundary_kind);
            floquet_digest.add_string("gauge_policy", out_result->gauge_policy);
            floquet_digest.add_double("robin_beta", effective_robin_beta);
            add_digest_complex_matrix(floquet_digest, "floquet_A_qq", out_result->floquet_a_qq);
            add_digest_complex_matrix(floquet_digest, "floquet_B_qq", out_result->floquet_b_qq);
            add_digest_complex_matrix(floquet_digest, "floquet_P", out_result->floquet_p);
            add_digest_complex_matrix(floquet_digest, "floquet_A_qphi", out_result->floquet_a_qphi);
            add_digest_complex_matrix(floquet_digest, "floquet_A_phiq", out_result->floquet_a_phiq);
            if (!out_result->floquet_d_qq.values.empty()) {
                add_digest_complex_matrix(floquet_digest, "floquet_D_qq", out_result->floquet_d_qq);
            }
            const std::string floquet_hex = floquet_digest.sha256_hex();
            std::strncpy(
                out_result->operator_digest,
                floquet_hex.c_str(),
                sizeof(out_result->operator_digest) - 1u);
            out_result->operator_digest[sizeof(out_result->operator_digest) - 1u] = '\0';
        }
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

extern "C" FULLMAG_FEM_API int fullmag_fem_compute_p2_tet4_edge_dofs(
    const fullmag_fem_mesh_desc *mesh_desc,
    uint32_t *out_edge_dofs,
    uint64_t out_edge_dof_count,
    uint64_t *out_phi_dof_count,
    char *error_buffer,
    size_t error_buffer_len)
{
    auto write_err = [&](const char *msg) {
        if (error_buffer != nullptr && error_buffer_len > 0u) {
            std::strncpy(error_buffer, msg ? msg : "unknown error", error_buffer_len - 1u);
            error_buffer[error_buffer_len - 1u] = '\0';
        }
    };
    if (mesh_desc == nullptr || out_edge_dofs == nullptr || out_phi_dof_count == nullptr) {
        write_err("fullmag_fem_compute_p2_tet4_edge_dofs requires non-null pointers");
        return -1;
    }
    try {
        fullmag::fem::FemMeshRuntimeState source{};
        std::string error;
        if (!import_modal_shared_domain_mesh(*mesh_desc, source, error)) {
            write_err(error.c_str());
            return -1;
        }
        if (out_edge_dof_count != 6u * static_cast<std::uint64_t>(source.n_elements)) {
            write_err("out_edge_dof_count must equal 6 * element_count");
            return -1;
        }
        std::unique_ptr<mfem::Mesh> mesh;
        fullmag::fem::FemMarkerMaps marker_maps;
        if (!fullmag::fem::build_mfem_mesh(source, mesh, error, &marker_maps)) {
            write_err(error.c_str());
            return -1;
        }
        if (mesh->Dimension() != 3 || static_cast<std::size_t>(mesh->GetNE()) != source.n_elements) {
            write_err("P2 tet4 edge DOF map requires a 3D mesh matching source element count");
            return -1;
        }
        mfem::H1_FECollection p2_fec(2, mesh->Dimension());
        mfem::FiniteElementSpace p2_space(mesh.get(), &p2_fec);
        const std::uint64_t phi_dofs = static_cast<std::uint64_t>(p2_space.GetTrueVSize());
        const int n_edges = mesh->GetNEdges();
        std::unordered_map<std::uint64_t, std::uint32_t> edge_dof_by_pair;
        edge_dof_by_pair.reserve(static_cast<std::size_t>(n_edges) * 2u);
        mfem::Array<int> edge_verts;
        mfem::Array<int> edge_dofs;
        for (int e = 0; e < n_edges; ++e) {
            mesh->GetEdgeVertices(e, edge_verts);
            p2_space.GetEdgeInteriorDofs(e, edge_dofs);
            if (edge_verts.Size() != 2 || edge_dofs.Size() != 1 || edge_dofs[0] < 0) {
                write_err("unexpected MFEM H1 P2 edge DOF layout");
                return -1;
            }
            const std::uint32_t a = static_cast<std::uint32_t>(std::min(edge_verts[0], edge_verts[1]));
            const std::uint32_t b = static_cast<std::uint32_t>(std::max(edge_verts[0], edge_verts[1]));
            const std::uint64_t key = (static_cast<std::uint64_t>(a) << 32u) | static_cast<std::uint64_t>(b);
            edge_dof_by_pair[key] = static_cast<std::uint32_t>(edge_dofs[0]);
        }
        static constexpr int kLocalPairs[6][2] = {{0, 1}, {0, 2}, {0, 3}, {1, 2}, {1, 3}, {2, 3}};
        mfem::Array<int> elem_verts;
        for (int elem = 0; elem < mesh->GetNE(); ++elem) {
            if (mesh->GetElementType(elem) != mfem::Element::TETRAHEDRON) {
                write_err("fullmag_fem_compute_p2_tet4_edge_dofs requires tetrahedral elements");
                return -1;
            }
            mesh->GetElementVertices(elem, elem_verts);
            if (elem_verts.Size() != 4) {
                write_err("tetrahedron element vertex count mismatch");
                return -1;
            }
            for (int p = 0; p < 6; ++p) {
                const int va = elem_verts[kLocalPairs[p][0]];
                const int vb = elem_verts[kLocalPairs[p][1]];
                const std::uint32_t a = static_cast<std::uint32_t>(std::min(va, vb));
                const std::uint32_t b = static_cast<std::uint32_t>(std::max(va, vb));
                const std::uint64_t key = (static_cast<std::uint64_t>(a) << 32u) | static_cast<std::uint64_t>(b);
                const auto it = edge_dof_by_pair.find(key);
                if (it == edge_dof_by_pair.end() || it->second >= phi_dofs) {
                    write_err("missing MFEM P2 edge DOF for tetrahedron edge");
                    return -1;
                }
                out_edge_dofs[6u * static_cast<std::size_t>(elem) + static_cast<std::size_t>(p)] = it->second;
            }
        }
        *out_phi_dof_count = phi_dofs;
        return 0;
    } catch (const std::exception &ex) {
        write_err(ex.what());
        return -1;
    } catch (...) {
        write_err("fullmag_fem_compute_p2_tet4_edge_dofs failed with unknown exception");
        return -1;
    }
}

namespace {

struct P2VolumeAverageGradientWorkspace {
    std::unique_ptr<mfem::Mesh> mesh;
    std::unique_ptr<mfem::H1_FECollection> collection;
    std::unique_ptr<mfem::FiniteElementSpace> space;
    std::unique_ptr<mfem::GridFunction> real_field;
    std::unique_ptr<mfem::GridFunction> imag_field;
    std::uint64_t phi_dof_count = 0u;
    std::uint64_t element_count = 0u;
};

void write_p2_gradient_workspace_error(
    char *error_buffer,
    std::size_t error_buffer_len,
    const char *message)
{
    if (error_buffer != nullptr && error_buffer_len > 0u) {
        std::strncpy(error_buffer, message == nullptr ? "unknown error" : message,
                     error_buffer_len - 1u);
        error_buffer[error_buffer_len - 1u] = '\0';
    }
}

} // namespace

extern "C" FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_create_v1(
    const fullmag_fem_mesh_desc *mesh_desc,
    void **out_workspace,
    std::uint64_t *out_phi_dof_count,
    std::uint64_t *out_element_count,
    char *error_buffer,
    std::size_t error_buffer_len)
{
    write_p2_gradient_workspace_error(error_buffer, error_buffer_len, "");
    if (out_workspace != nullptr) {
        *out_workspace = nullptr;
    }
    if (out_phi_dof_count != nullptr) {
        *out_phi_dof_count = 0u;
    }
    if (out_element_count != nullptr) {
        *out_element_count = 0u;
    }
    if (mesh_desc == nullptr || out_workspace == nullptr ||
        out_phi_dof_count == nullptr || out_element_count == nullptr) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 volume-average gradient workspace create requires non-null outputs and mesh");
        return -1;
    }
    try {
        fullmag::fem::FemMeshRuntimeState source{};
        std::string error;
        if (!import_modal_shared_domain_mesh(*mesh_desc, source, error)) {
            write_p2_gradient_workspace_error(error_buffer, error_buffer_len, error.c_str());
            return -1;
        }
        auto workspace = std::make_unique<P2VolumeAverageGradientWorkspace>();
        fullmag::fem::FemMarkerMaps marker_maps;
        if (!fullmag::fem::build_mfem_mesh(source, workspace->mesh, error, &marker_maps)) {
            write_p2_gradient_workspace_error(error_buffer, error_buffer_len, error.c_str());
            return -1;
        }
        if (workspace->mesh == nullptr || workspace->mesh->Dimension() != 3 ||
            workspace->mesh->GetNE() <= 0 ||
            static_cast<std::uint64_t>(workspace->mesh->GetNE()) != source.n_elements) {
            write_p2_gradient_workspace_error(
                error_buffer, error_buffer_len,
                "P2 volume-average gradient workspace requires a non-empty 3D source mesh");
            return -1;
        }
        for (int element = 0; element < workspace->mesh->GetNE(); ++element) {
            const auto geometry = workspace->mesh->GetElementGeometry(element);
            if (geometry != mfem::Geometry::TETRAHEDRON &&
                geometry != mfem::Geometry::PRISM &&
                geometry != mfem::Geometry::CUBE) {
                write_p2_gradient_workspace_error(
                    error_buffer, error_buffer_len,
                    "P2 volume-average gradient supports tet4, prism6, and hex8 elements");
                return -1;
            }
        }
        workspace->collection = std::make_unique<mfem::H1_FECollection>(
            2, workspace->mesh->Dimension());
        workspace->space = std::make_unique<mfem::FiniteElementSpace>(
            workspace->mesh.get(), workspace->collection.get());
        workspace->phi_dof_count =
            static_cast<std::uint64_t>(workspace->space->GetTrueVSize());
        workspace->element_count = static_cast<std::uint64_t>(workspace->mesh->GetNE());
        if (workspace->phi_dof_count == 0u) {
            write_p2_gradient_workspace_error(
                error_buffer, error_buffer_len,
                "P2 volume-average gradient workspace has no true DOFs");
            return -1;
        }
        workspace->real_field = std::make_unique<mfem::GridFunction>(workspace->space.get());
        workspace->imag_field = std::make_unique<mfem::GridFunction>(workspace->space.get());
        for (int element = 0; element < workspace->mesh->GetNE(); ++element) {
            const mfem::FiniteElement *fe = workspace->space->GetFE(element);
            if (fe == nullptr || fe->GetOrder() != 2 || fe->GetDof() <= 0) {
                write_p2_gradient_workspace_error(
                    error_buffer, error_buffer_len,
                    "P2 volume-average gradient workspace could not create an H1(P2) element basis");
                return -1;
            }
        }
        *out_phi_dof_count = workspace->phi_dof_count;
        *out_element_count = workspace->element_count;
        *out_workspace = workspace.release();
        return 0;
    } catch (const std::exception &exception) {
        write_p2_gradient_workspace_error(error_buffer, error_buffer_len, exception.what());
    } catch (...) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 volume-average gradient workspace creation failed with unknown exception");
    }
    return -1;
}

extern "C" FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_evaluate_v1(
    void *opaque_workspace,
    const double *phi_re,
    const double *phi_im,
    std::uint64_t phi_dof_count,
    double *out_element_field_re_im,
    std::uint64_t out_element_field_re_im_count,
    char *error_buffer,
    std::size_t error_buffer_len)
{
    write_p2_gradient_workspace_error(error_buffer, error_buffer_len, "");
    if (opaque_workspace == nullptr || phi_re == nullptr || phi_im == nullptr ||
        out_element_field_re_im == nullptr) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 volume-average gradient evaluation requires non-null pointers");
        return -1;
    }
    auto &workspace = *static_cast<P2VolumeAverageGradientWorkspace *>(opaque_workspace);
    if (phi_dof_count != workspace.phi_dof_count ||
        workspace.element_count > std::numeric_limits<std::uint64_t>::max() / 6u ||
        out_element_field_re_im_count != 6u * workspace.element_count) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 volume-average gradient input/output dimensions do not match workspace");
        return -1;
    }
    try {
        mfem::Vector real_true(static_cast<int>(workspace.phi_dof_count));
        mfem::Vector imag_true(static_cast<int>(workspace.phi_dof_count));
        for (std::uint64_t dof = 0u; dof < workspace.phi_dof_count; ++dof) {
            if (!std::isfinite(phi_re[dof]) || !std::isfinite(phi_im[dof])) {
                write_p2_gradient_workspace_error(
                    error_buffer, error_buffer_len,
                    "P2 volume-average gradient input contains a non-finite coefficient");
                return -1;
            }
            real_true[static_cast<int>(dof)] = phi_re[dof];
            imag_true[static_cast<int>(dof)] = phi_im[dof];
        }
        workspace.real_field->SetFromTrueDofs(real_true);
        workspace.imag_field->SetFromTrueDofs(imag_true);

        mfem::Vector grad_re(3), grad_im(3);
        const auto output_index = [](std::uint64_t element, std::size_t axis) {
            return static_cast<std::size_t>(element) * 6u + axis * 2u;
        };
        for (int element = 0; element < workspace.mesh->GetNE(); ++element) {
            const mfem::FiniteElement *fe = workspace.space->GetFE(element);
            mfem::ElementTransformation *transformation =
                workspace.mesh->GetElementTransformation(element);
            const auto &rule = poisson_curved(*workspace.mesh) ? curved_tet_rule<5>() :
                mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder() + 4);
            long double volume = 0.0L;
            long double gradient_re[3] = {0.0L, 0.0L, 0.0L};
            long double gradient_im[3] = {0.0L, 0.0L, 0.0L};
            for (int q = 0; q < rule.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &point = rule.IntPoint(q);
                transformation->SetIntPoint(&point);
                const double jacobian_weight = transformation->Weight();
                const double weight = point.weight * jacobian_weight;
                if (!std::isfinite(jacobian_weight) || jacobian_weight <= 0.0 ||
                    !std::isfinite(point.weight) || !std::isfinite(weight)) {
                    write_p2_gradient_workspace_error(
                        error_buffer, error_buffer_len,
                        "P2 volume-average gradient requires finite quadrature weights and positive Jacobians");
                    return -1;
                }
                workspace.real_field->GetGradient(*transformation, grad_re);
                workspace.imag_field->GetGradient(*transformation, grad_im);
                volume += static_cast<long double>(weight);
                for (std::size_t axis = 0u; axis < 3u; ++axis) {
                    if (!std::isfinite(grad_re[static_cast<int>(axis)]) ||
                        !std::isfinite(grad_im[static_cast<int>(axis)])) {
                        write_p2_gradient_workspace_error(
                            error_buffer, error_buffer_len,
                            "P2 volume-average gradient produced a non-finite element gradient");
                        return -1;
                    }
                    gradient_re[axis] += static_cast<long double>(weight) *
                        static_cast<long double>(grad_re[static_cast<int>(axis)]);
                    gradient_im[axis] += static_cast<long double>(weight) *
                        static_cast<long double>(grad_im[static_cast<int>(axis)]);
                }
            }
            if (!(volume > 0.0L) || !std::isfinite(volume)) {
                write_p2_gradient_workspace_error(
                    error_buffer, error_buffer_len,
                    "P2 volume-average gradient element has invalid volume");
                return -1;
            }
            for (std::size_t axis = 0u; axis < 3u; ++axis) {
                const double average_re = static_cast<double>(-gradient_re[axis] / volume);
                const double average_im = static_cast<double>(-gradient_im[axis] / volume);
                if (!std::isfinite(average_re) || !std::isfinite(average_im)) {
                    write_p2_gradient_workspace_error(
                        error_buffer, error_buffer_len,
                        "P2 volume-average gradient element average is non-finite");
                    return -1;
                }
                const std::size_t index = output_index(static_cast<std::uint64_t>(element), axis);
                out_element_field_re_im[index] = average_re;
                out_element_field_re_im[index + 1u] = average_im;
            }
        }
        return 0;
    } catch (const std::exception &exception) {
        write_p2_gradient_workspace_error(error_buffer, error_buffer_len, exception.what());
    } catch (...) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 volume-average gradient evaluation failed with unknown exception");
    }
    return -1;
}

extern "C" FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_periodic_dof_map_v1(
    void *opaque_workspace,
    const std::uint32_t *vertex_reduced_class,
    std::uint64_t vertex_class_count,
    const std::uint32_t *periodic_node_pairs,
    std::uint64_t periodic_node_pairs_len,
    std::uint32_t *out_dof_reduced_class,
    std::uint32_t *out_dof_phase_vertex_pair,
    std::uint64_t out_dof_count,
    std::uint64_t *out_reduced_phi_dof_count,
    char *error_buffer,
    std::size_t error_buffer_len)
{
    write_p2_gradient_workspace_error(error_buffer, error_buffer_len, "");
    if (opaque_workspace == nullptr || vertex_reduced_class == nullptr ||
        vertex_class_count == 0u || out_dof_reduced_class == nullptr ||
        out_dof_phase_vertex_pair == nullptr || out_reduced_phi_dof_count == nullptr) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 periodic DOF map requires non-null workspace and output buffers");
        return -1;
    }
    auto &workspace = *static_cast<P2VolumeAverageGradientWorkspace *>(opaque_workspace);
    if (workspace.mesh == nullptr || workspace.space == nullptr ||
        out_dof_count != workspace.phi_dof_count) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 periodic DOF map output buffer length does not match workspace DOF count");
        return -1;
    }
    try {
        std::string error;
        std::vector<std::array<double, 3>> vertex_translations;
        if (!fullmag::fem::build_periodic_vertex_translations_from_mesh(
                *workspace.mesh,
                vertex_reduced_class,
                vertex_class_count,
                periodic_node_pairs,
                periodic_node_pairs_len,
                vertex_translations,
                error)) {
            write_p2_gradient_workspace_error(error_buffer, error_buffer_len, error.c_str());
            return -1;
        }
        std::vector<std::uint32_t> dof_reduced_class;
        std::vector<std::array<double, 3>> dof_translations;
        std::vector<std::array<std::uint32_t, 2>> dof_phase_vertex_pairs;
        std::uint64_t reduced_phi_count = 0u;
        if (!fullmag::fem::build_periodic_potential_dof_classes(
                *workspace.mesh,
                *workspace.space,
                vertex_reduced_class,
                vertex_class_count,
                vertex_translations,
                dof_reduced_class,
                dof_translations,
                reduced_phi_count,
                error,
                &dof_phase_vertex_pairs)) {
            write_p2_gradient_workspace_error(error_buffer, error_buffer_len, error.c_str());
            return -1;
        }
        if (dof_reduced_class.size() != static_cast<std::size_t>(workspace.phi_dof_count) ||
            dof_phase_vertex_pairs.size() != static_cast<std::size_t>(workspace.phi_dof_count)) {
            write_p2_gradient_workspace_error(
                error_buffer, error_buffer_len,
                "P2 periodic DOF class map length mismatch");
            return -1;
        }
        for (std::uint64_t d = 0u; d < workspace.phi_dof_count; ++d) {
            out_dof_reduced_class[static_cast<std::size_t>(d)] =
                dof_reduced_class[static_cast<std::size_t>(d)];
            out_dof_phase_vertex_pair[2u * static_cast<std::size_t>(d)] =
                dof_phase_vertex_pairs[static_cast<std::size_t>(d)][0];
            out_dof_phase_vertex_pair[2u * static_cast<std::size_t>(d) + 1u] =
                dof_phase_vertex_pairs[static_cast<std::size_t>(d)][1];
        }
        *out_reduced_phi_dof_count = reduced_phi_count;
        return 0;
    } catch (const std::exception &exception) {
        write_p2_gradient_workspace_error(error_buffer, error_buffer_len, exception.what());
    } catch (...) {
        write_p2_gradient_workspace_error(
            error_buffer, error_buffer_len,
            "P2 periodic DOF map failed with unknown exception");
    }
    return -1;
}

extern "C" FULLMAG_FEM_API void fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(
    void *opaque_workspace)
{
    delete static_cast<P2VolumeAverageGradientWorkspace *>(opaque_workspace);
}

} // namespace fullmag::fem::frequency_domain

#else

extern "C" FULLMAG_FEM_API int fullmag_fem_compute_p2_tet4_edge_dofs(
    const fullmag_fem_mesh_desc *,
    uint32_t *,
    uint64_t,
    uint64_t *,
    char *error_buffer,
    size_t error_buffer_len)
{
    if (error_buffer != nullptr && error_buffer_len > 0u) {
        std::strncpy(error_buffer, "MFEM stack unavailable for P2 edge DOF map", error_buffer_len - 1u);
        error_buffer[error_buffer_len - 1u] = '\0';
    }
    return -1;
}

extern "C" FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_create_v1(
    const fullmag_fem_mesh_desc *,
    void **out_workspace,
    std::uint64_t *out_phi_dof_count,
    std::uint64_t *out_element_count,
    char *error_buffer,
    std::size_t error_buffer_len)
{
    if (out_workspace != nullptr) *out_workspace = nullptr;
    if (out_phi_dof_count != nullptr) *out_phi_dof_count = 0u;
    if (out_element_count != nullptr) *out_element_count = 0u;
    if (error_buffer != nullptr && error_buffer_len > 0u) {
        std::strncpy(error_buffer, "MFEM stack unavailable for P2 volume-average gradient", error_buffer_len - 1u);
        error_buffer[error_buffer_len - 1u] = '\0';
    }
    return -1;
}

extern "C" FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_evaluate_v1(
    void *,
    const double *,
    const double *,
    std::uint64_t,
    double *,
    std::uint64_t,
    char *error_buffer,
    std::size_t error_buffer_len)
{
    if (error_buffer != nullptr && error_buffer_len > 0u) {
        std::strncpy(error_buffer, "MFEM stack unavailable for P2 volume-average gradient", error_buffer_len - 1u);
        error_buffer[error_buffer_len - 1u] = '\0';
    }
    return -1;
}

extern "C" FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_periodic_dof_map_v1(
    void *,
    const std::uint32_t *,
    std::uint64_t,
    const std::uint32_t *,
    std::uint64_t,
    std::uint32_t *,
    std::uint32_t *,
    std::uint64_t,
    std::uint64_t *out_reduced_phi_dof_count,
    char *error_buffer,
    std::size_t error_buffer_len)
{
    if (out_reduced_phi_dof_count != nullptr) *out_reduced_phi_dof_count = 0u;
    if (error_buffer != nullptr && error_buffer_len > 0u) {
        std::strncpy(error_buffer, "MFEM stack unavailable for P2 periodic DOF map", error_buffer_len - 1u);
        error_buffer[error_buffer_len - 1u] = '\0';
    }
    return -1;
}

extern "C" FULLMAG_FEM_API void fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(void *) {}

#endif

namespace fullmag::fem::frequency_domain {

void begin_bdmm_assembly_cache() noexcept
{
#if FULLMAG_HAS_MFEM_STACK
    if (bdmm_assembly_cache.depth == 0u) {
        bdmm_assembly_cache.hits = 0u;
    }
    // Nested scopes suspend reuse until the outer scope resumes.
    if (bdmm_assembly_cache.depth < std::numeric_limits<std::uint64_t>::max()) {
        ++bdmm_assembly_cache.depth;
    }
#endif
}

void end_bdmm_assembly_cache() noexcept
{
#if FULLMAG_HAS_MFEM_STACK
    if (bdmm_assembly_cache.depth == 0u) {
        return;
    }
    if (--bdmm_assembly_cache.depth == 0u) {
        std::string{}.swap(bdmm_assembly_cache.key);
        bdmm_assembly_cache.a_qq = PoissonAirboxSharedDomainCsrMatrix{};
    }
#endif
}

std::uint64_t bdmm_assembly_cache_hits() noexcept
{
#if FULLMAG_HAS_MFEM_STACK
    return bdmm_assembly_cache.hits;
#else
    return 0u;
#endif
}

} // namespace fullmag::fem::frequency_domain
