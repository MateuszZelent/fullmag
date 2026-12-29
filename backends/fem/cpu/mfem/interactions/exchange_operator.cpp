/*
 * Exchange operator source contract.
 *
 * This source owns MFEM exchange and mass bilinear-form assembly, magnetic
 * attribute selection, lumped-mass setup, and legacy sparse metadata. It does not compute H_ex, project mass, refresh runtime fields, or upload GPU state.
 */
#include "cpu/mfem/interactions/exchange_operator.hpp"

#include "context.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/exchange_legacy_gpu_upload.hpp"
#include "cpu/mfem/interactions/exchange_mass_projection.hpp"
#include "cpu/mfem/runtime/curved_tet_quadrature.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <limits>
#include <memory>
#include <stdexcept>
#include <string>
#include <type_traits>
#include <utility>
#include <vector>

#ifdef _OPENMP
#include <omp.h>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
namespace {

constexpr std::uint64_t kFnvOffsetBasis = 1469598103934665603ull;
constexpr std::uint64_t kFnvPrime = 1099511628211ull;

template <typename T>
void hash_bytes(std::uint64_t &state, const T *values, std::size_t count)
{
    static_assert(std::is_trivially_copyable_v<T>);
    const auto *bytes = reinterpret_cast<const unsigned char *>(values);
    for (std::size_t i = 0; i < count * sizeof(T); ++i) {
        state ^= static_cast<std::uint64_t>(bytes[i]);
        state *= kFnvPrime;
    }
}

template <typename T>
void hash_scalar(std::uint64_t &state, const T &value)
{
    hash_bytes(state, &value, 1u);
}

template <typename T>
void hash_vector(std::uint64_t &state, const std::vector<T> &values)
{
    const std::uint64_t size = static_cast<std::uint64_t>(values.size());
    hash_scalar(state, size);
    if (!values.empty()) {
        hash_bytes(state, values.data(), values.size());
    }
}

std::uint64_t hash_mesh_topology(const Context &ctx, const mfem::Mesh &mesh)
{
    std::uint64_t state = kFnvOffsetBasis;
    hash_scalar(state, ctx.mesh.n_nodes);
    hash_scalar(state, ctx.mesh.n_elements);
    hash_vector(state, ctx.mesh.cell_types);
    hash_vector(state, ctx.mesh.cell_offsets);
    hash_vector(state, ctx.mesh.cell_nodes);
    hash_vector(state, ctx.mesh.cell_global_ordinals);
    hash_vector(state, ctx.mesh.cell_markers);
    hash_scalar(state, mesh.GetNV());
    hash_scalar(state, mesh.GetNE());
    mfem::Array<int> vertices;
    for (int element = 0; element < mesh.GetNE(); ++element) {
        hash_scalar(state, mesh.GetElementBaseGeometry(element));
        hash_scalar(state, mesh.GetAttribute(element));
        mesh.GetElementVertices(element, vertices);
        hash_scalar(state, vertices.Size());
        for (int vertex = 0; vertex < vertices.Size(); ++vertex) {
            hash_scalar(state, vertices[vertex]);
        }
    }
    return state;
}

std::uint64_t hash_mesh_geometry(const Context &ctx, const mfem::Mesh &mesh)
{
    std::uint64_t state = kFnvOffsetBasis;
    hash_vector(state, ctx.mesh.nodes_xyz);
    if (!ctx.mesh.geometry_edges.empty()) {
        hash_vector(state, ctx.mesh.geometry_edges);
        hash_vector(state, ctx.mesh.geometry_points_m);
        if (const auto *nodes = mesh.GetNodes()) {
            hash_bytes(state, audited_host_read(*nodes), static_cast<std::size_t>(nodes->Size()));
        }
    }
    hash_scalar(state, mesh.GetNV());
    hash_scalar(state, mesh.SpaceDimension());
    for (int vertex = 0; vertex < mesh.GetNV(); ++vertex) {
        hash_bytes(
            state,
            mesh.GetVertex(vertex),
            static_cast<std::size_t>(mesh.SpaceDimension()));
    }
    return state;
}

std::array<double, 3> resolve_fallback_exchange_normal(const Context &ctx)
{
    auto normalize_or_default = [](const std::array<double, 3> &v) -> std::array<double, 3> {
        const double norm = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
        if (std::isfinite(norm) && norm > 1.0e-15) {
            return {v[0] / norm, v[1] / norm, v[2] / norm};
        }
        return {0.0, 0.0, 1.0};
    };
    if (ctx.material_fields.has_exchange_normal) {
        return normalize_or_default(ctx.material_fields.exchange_normal);
    }
    if (ctx.anisotropy.uniaxial_enabled) {
        return normalize_or_default(ctx.anisotropy.uniaxial_axis);
    }
    if (ctx.dmi.interfacial_enabled) {
        return normalize_or_default(ctx.dmi.interface_normal);
    }
    return {0.0, 0.0, 1.0};
}

std::uint64_t hash_material_coefficients(const Context &ctx)
{
    std::uint64_t state = kFnvOffsetBasis;
    hash_scalar(state, ctx.material_fields.material.saturation_magnetisation);
    hash_scalar(state, ctx.material_fields.material.exchange_stiffness);
    hash_vector(state, ctx.material_fields.Ms_field);
    hash_vector(state, ctx.material_fields.Ms_element_field);
    hash_vector(state, ctx.material_fields.A_field);
    hash_vector(state, ctx.material_fields.A_element_field);
    hash_scalar(state, ctx.material_fields.allow_zero_ms);
    hash_scalar(state, ctx.material_fields.has_exchange_stiffness_perp);
    hash_scalar(state, ctx.material_fields.exchange_stiffness_perp);
    hash_vector(state, ctx.material_fields.A_perp_field);
    if (ctx.material_fields.has_exchange_stiffness_perp ||
        !ctx.material_fields.A_perp_field.empty()) {
        // Hash only the normal source actually consumed by VdwExchangeTensorCoefficient
        // (priority: exchange_normal_field > anisotropy_axis_field > dmi_interface_normal_field
        // > scalar fallback) so post-create DMI normal updates do not falsely invalidate
        // an exchange operator that uses an explicit exchange_normal_field or anisotropy axis.
        const auto fallback_normal = resolve_fallback_exchange_normal(ctx);
        hash_bytes(state, fallback_normal.data(), fallback_normal.size());
        if (!ctx.material_fields.exchange_normal_x_field.empty()) {
            hash_scalar(state, std::uint32_t{1u});
            hash_vector(state, ctx.material_fields.exchange_normal_x_field);
            hash_vector(state, ctx.material_fields.exchange_normal_y_field);
            hash_vector(state, ctx.material_fields.exchange_normal_z_field);
        } else if (!ctx.anisotropy.uniaxial_axis_x_field.empty() &&
                   !ctx.anisotropy.uniaxial_axis_y_field.empty() &&
                   !ctx.anisotropy.uniaxial_axis_z_field.empty()) {
            hash_scalar(state, std::uint32_t{2u});
            hash_vector(state, ctx.anisotropy.uniaxial_axis_x_field);
            hash_vector(state, ctx.anisotropy.uniaxial_axis_y_field);
            hash_vector(state, ctx.anisotropy.uniaxial_axis_z_field);
        } else if (!ctx.dmi.interface_normal_x_field.empty() &&
                   !ctx.dmi.interface_normal_y_field.empty() &&
                   !ctx.dmi.interface_normal_z_field.empty()) {
            hash_scalar(state, std::uint32_t{3u});
            hash_vector(state, ctx.dmi.interface_normal_x_field);
            hash_vector(state, ctx.dmi.interface_normal_y_field);
            hash_vector(state, ctx.dmi.interface_normal_z_field);
        } else {
            hash_scalar(state, std::uint32_t{0u});
        }
    }
    return state;
}

class VdwExchangeTensorCoefficient final : public mfem::MatrixCoefficient {
public:
    VdwExchangeTensorCoefficient(
        int dim,
        mfem::Coefficient &a_par_coeff,
        mfem::Coefficient *a_perp_coeff,
        double uniform_a_perp,
        mfem::Coefficient *nx_coeff,
        mfem::Coefficient *ny_coeff,
        mfem::Coefficient *nz_coeff,
        std::array<double, 3> fallback_normal)
        : mfem::MatrixCoefficient(dim),
          a_par_coeff_(a_par_coeff),
          a_perp_coeff_(a_perp_coeff),
          uniform_a_perp_(uniform_a_perp),
          nx_coeff_(nx_coeff),
          ny_coeff_(ny_coeff),
          nz_coeff_(nz_coeff),
          fallback_normal_(fallback_normal)
    {
    }

    void Eval(
        mfem::DenseMatrix &K,
        mfem::ElementTransformation &T,
        const mfem::IntegrationPoint &ip) override
    {
        const int dim = GetHeight();
        K.SetSize(dim, dim);
        const double a_par = std::max(0.0, a_par_coeff_.Eval(T, ip));
        const double a_perp = std::max(
            0.0,
            a_perp_coeff_ != nullptr ? a_perp_coeff_->Eval(T, ip) : uniform_a_perp_);

        std::array<double, 3> n = fallback_normal_;
        if (nx_coeff_ != nullptr && ny_coeff_ != nullptr && nz_coeff_ != nullptr) {
            const double nx = nx_coeff_->Eval(T, ip);
            const double ny = ny_coeff_->Eval(T, ip);
            const double nz = nz_coeff_->Eval(T, ip);
            const double norm = std::sqrt(nx * nx + ny * ny + nz * nz);
            if (std::isfinite(norm) && norm > 1.0e-15) {
                n = {nx / norm, ny / norm, nz / norm};
            }
        }

        const double delta = a_perp - a_par;
        for (int r = 0; r < dim; ++r) {
            for (int c = 0; c < dim; ++c) {
                const double nr = (r < 3) ? n[static_cast<size_t>(r)] : 0.0;
                const double nc = (c < 3) ? n[static_cast<size_t>(c)] : 0.0;
                K(r, c) = (r == c ? a_par : 0.0) + delta * nr * nc;
            }
        }
    }

private:
    mfem::Coefficient &a_par_coeff_;
    mfem::Coefficient *a_perp_coeff_;
    double uniform_a_perp_;
    mfem::Coefficient *nx_coeff_;
    mfem::Coefficient *ny_coeff_;
    mfem::Coefficient *nz_coeff_;
    std::array<double, 3> fallback_normal_;
};

std::uint64_t hash_boundary_data(const Context &ctx, const mfem::Mesh &mesh)
{
    std::uint64_t state = kFnvOffsetBasis;
    hash_vector(state, ctx.mesh.magnetic_element_mask);
    hash_vector(state, ctx.mesh.magnetic_node_mask);
    hash_scalar(state, mesh.GetNBE());
    mfem::Array<int> vertices;
    for (int boundary = 0; boundary < mesh.GetNBE(); ++boundary) {
        hash_scalar(state, mesh.GetBdrElementGeometry(boundary));
        hash_scalar(state, mesh.GetBdrElement(boundary)->GetAttribute());
        mesh.GetBdrElementVertices(boundary, vertices);
        hash_scalar(state, vertices.Size());
        for (int vertex = 0; vertex < vertices.Size(); ++vertex) {
            hash_scalar(state, vertices[vertex]);
        }
    }
    return state;
}

std::uint64_t hash_periodic_data(const Context &ctx)
{
    std::uint64_t state = kFnvOffsetBasis;
    hash_scalar(state, ctx.mesh.periodic_reduced_node_count);
    hash_vector(state, ctx.mesh.periodic_node_pairs);
    hash_vector(state, ctx.mesh.periodic_reduced_node);
    hash_vector(state, ctx.mesh.periodic_representative_nodes);

    std::vector<std::uint32_t> boundary_markers(
        ctx.mesh.periodic_boundary_marker_set.begin(),
        ctx.mesh.periodic_boundary_marker_set.end());
    std::sort(boundary_markers.begin(), boundary_markers.end());
    hash_vector(state, boundary_markers);
    return state;
}

OperatorDependencyKey make_exchange_operator_dependency_key_impl(
    const Context &ctx,
    const mfem::Mesh &mesh,
    bool use_device)
{
    OperatorDependencyKey key;
    key.mesh_topology_revision = hash_mesh_topology(ctx, mesh);
    key.mesh_geometry_revision = hash_mesh_geometry(ctx, mesh);
    key.fe_order = ctx.base_plan.fe_order;
    key.material_coefficient_revision = hash_material_coefficients(ctx);
    key.boundary_revision = hash_boundary_data(ctx, mesh);
    key.periodic_revision = hash_periodic_data(ctx);
    key.device_mode = use_device ? 1u : 0u;
    key.device_index = static_cast<std::int32_t>(ctx.mfem_context.selected_device_index);
    return key;
}

class ExchangeSetupAttempt final {
public:
    explicit ExchangeSetupAttempt(Context &ctx) : ctx_(ctx) {}

    ~ExchangeSetupAttempt()
    {
        if (!committed_) {
            ++ctx_.exchange.mfem.operator_lifecycle.failed_setup_count;
        }
    }

    void commit() noexcept { committed_ = true; }

private:
    Context &ctx_;
    bool committed_ = false;
};

mfem::SparseMatrix *regularize_sparse_matrix_zero_rows(
    const mfem::SparseMatrix &matrix);

mfem::SparseMatrix *reduce_sparse_matrix_by_periodic_classes(
    const mfem::SparseMatrix &matrix,
    const Context &ctx)
{
    const int n_reduced = static_cast<int>(ctx.mesh.periodic_reduced_node_count);
    if (n_reduced <= 0 || matrix.Height() != static_cast<int>(ctx.mesh.n_nodes) ||
        matrix.Width() != static_cast<int>(ctx.mesh.n_nodes) ||
        ctx.mesh.periodic_reduced_node.size() != static_cast<size_t>(ctx.mesh.n_nodes)) {
        throw std::runtime_error("periodic exchange mass reduction has incompatible dimensions");
    }

    const size_t red_count = static_cast<size_t>(n_reduced);
    std::vector<uint64_t> offsets(red_count + 1u, 0u);
    const bool finalized =
        matrix.Finalized() && matrix.GetI() != nullptr && matrix.GetJ() != nullptr && matrix.GetData() != nullptr;
    if (finalized) {
        const int *mi = matrix.GetI();
        const int *mj = matrix.GetJ();
        for (int row = 0; row < matrix.Height(); ++row) {
            const int reduced_row = static_cast<int>(
                ctx.mesh.periodic_reduced_node[static_cast<size_t>(row)]);
            if (reduced_row < 0 || reduced_row >= n_reduced) {
                throw std::runtime_error("periodic exchange mass map contains an invalid row class");
            }
            for (int entry = mi[row]; entry < mi[row + 1]; ++entry) {
                const int column = mj[entry];
                if (column < 0 || column >= matrix.Width()) {
                    throw std::runtime_error(
                        "periodic exchange mass matrix contains an invalid column");
                }
                const int reduced_column = static_cast<int>(
                    ctx.mesh.periodic_reduced_node[static_cast<size_t>(column)]);
                if (reduced_column < 0 || reduced_column >= n_reduced) {
                    throw std::runtime_error(
                        "periodic exchange mass map contains an invalid column class");
                }
            }
            offsets[static_cast<size_t>(reduced_row) + 1u] +=
                static_cast<uint64_t>(mi[row + 1] - mi[row]);
        }
    } else {
        mfem::Array<int> columns;
        mfem::Vector values;
        for (int row = 0; row < matrix.Height(); ++row) {
            const int reduced_row = static_cast<int>(
                ctx.mesh.periodic_reduced_node[static_cast<size_t>(row)]);
            if (reduced_row < 0 || reduced_row >= n_reduced) {
                throw std::runtime_error("periodic exchange mass map contains an invalid row class");
            }
            matrix.GetRow(row, columns, values);
            for (int entry = 0; entry < columns.Size(); ++entry) {
                const int column = columns[entry];
                if (column < 0 || column >= matrix.Width()) {
                    throw std::runtime_error(
                        "periodic exchange mass matrix contains an invalid column");
                }
                const int reduced_column = static_cast<int>(
                    ctx.mesh.periodic_reduced_node[static_cast<size_t>(column)]);
                if (reduced_column < 0 || reduced_column >= n_reduced) {
                    throw std::runtime_error(
                        "periodic exchange mass map contains an invalid column class");
                }
            }
            offsets[static_cast<size_t>(reduced_row) + 1u] += static_cast<uint64_t>(columns.Size());
        }
    }
    for (size_t r = 1; r <= red_count; ++r) {
        offsets[r] += offsets[r - 1u];
    }

    struct ColVal {
        int col;
        double val;
    };
    std::vector<ColVal> buckets(static_cast<size_t>(offsets.back()));
    {
        std::vector<uint64_t> cursor(offsets.begin(), offsets.end() - 1);
        if (finalized) {
            const int *mi = matrix.GetI();
            const int *mj = matrix.GetJ();
            const double *md = matrix.GetData();
            for (int row = 0; row < matrix.Height(); ++row) {
                const size_t reduced_row = static_cast<size_t>(
                    ctx.mesh.periodic_reduced_node[static_cast<size_t>(row)]);
                uint64_t &dst = cursor[reduced_row];
                for (int entry = mi[row]; entry < mi[row + 1]; ++entry) {
                    buckets[static_cast<size_t>(dst++)] = ColVal{
                        static_cast<int>(
                            ctx.mesh.periodic_reduced_node[static_cast<size_t>(mj[entry])]),
                        md[entry],
                    };
                }
            }
        } else {
            mfem::Array<int> columns;
            mfem::Vector values;
            for (int row = 0; row < matrix.Height(); ++row) {
                const size_t reduced_row = static_cast<size_t>(
                    ctx.mesh.periodic_reduced_node[static_cast<size_t>(row)]);
                matrix.GetRow(row, columns, values);
                uint64_t &dst = cursor[reduced_row];
                for (int entry = 0; entry < columns.Size(); ++entry) {
                    buckets[static_cast<size_t>(dst++)] = ColVal{
                        static_cast<int>(
                            ctx.mesh.periodic_reduced_node[static_cast<size_t>(columns[entry])]),
                        values[entry],
                    };
                }
            }
        }
    }

    std::vector<int> row_nnz(red_count, 0);
#ifdef _OPENMP
#pragma omp parallel for schedule(static, 256) num_threads(std::min(omp_get_max_threads(), 8)) if (buckets.size() >= 250000u)
#endif
    for (ptrdiff_t r_idx = 0; r_idx < static_cast<ptrdiff_t>(red_count); ++r_idx) {
        const size_t r = static_cast<size_t>(r_idx);
        const uint64_t begin = offsets[r];
        const uint64_t end = offsets[r + 1u];
        if (begin == end) {
            continue;
        }
        std::stable_sort(
            buckets.data() + begin,
            buckets.data() + end,
            [](const ColVal &a, const ColVal &b) { return a.col < b.col; });
        uint64_t write = begin;
        uint64_t read = begin;
        while (read < end) {
            const int col = buckets[static_cast<size_t>(read)].col;
            double sum = 0.0;
            while (read < end && buckets[static_cast<size_t>(read)].col == col) {
                sum += buckets[static_cast<size_t>(read++)].val;
            }
            if (sum != 0.0 || col == static_cast<int>(r)) {
                buckets[static_cast<size_t>(write++)] = ColVal{col, sum};
            }
        }
        row_nnz[r] = static_cast<int>(write - begin);
    }

    std::unique_ptr<int[]> I(new int[red_count + 1u]);
    I[0] = 0;
    uint64_t total_nnz = 0;
    for (size_t r = 0; r < red_count; ++r) {
        total_nnz += static_cast<uint64_t>(row_nnz[r]);
        if (total_nnz > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
            throw std::overflow_error("periodic exchange mass matrix exceeds MFEM int nnz range");
        }
        I[r + 1u] = static_cast<int>(total_nnz);
    }
    std::unique_ptr<int[]> J(new int[static_cast<size_t>(total_nnz)]);
    std::unique_ptr<double[]> data(new double[static_cast<size_t>(total_nnz)]);
#ifdef _OPENMP
#pragma omp parallel for schedule(static, 256) num_threads(std::min(omp_get_max_threads(), 8)) if (total_nnz >= 250000u)
#endif
    for (ptrdiff_t r_idx = 0; r_idx < static_cast<ptrdiff_t>(red_count); ++r_idx) {
        const size_t r = static_cast<size_t>(r_idx);
        const int count = row_nnz[r];
        if (count <= 0) {
            continue;
        }
        const uint64_t src_base = offsets[r];
        const int dst_base = I[r];
        for (int k = 0; k < count; ++k) {
            const auto &entry = buckets[static_cast<size_t>(src_base + static_cast<uint64_t>(k))];
            J[dst_base + k] = entry.col;
            data[dst_base + k] = entry.val;
        }
    }
    std::unique_ptr<mfem::SparseMatrix> reduced(
        new mfem::SparseMatrix(I.release(), J.release(), data.release(), n_reduced, n_reduced, true, true, true));
    return regularize_sparse_matrix_zero_rows(*reduced);
}

mfem::SparseMatrix *regularize_sparse_matrix_zero_rows(
    const mfem::SparseMatrix &matrix)
{
    if (matrix.Height() != matrix.Width()) {
        throw std::runtime_error("exchange mass solve matrix must be square");
    }

    auto *regularized = new mfem::SparseMatrix(matrix.Height(), matrix.Width());
    mfem::Array<int> columns;
    mfem::Vector values;
    for (int row = 0; row < matrix.Height(); ++row) {
        matrix.GetRow(row, columns, values);
        bool has_nonzero = false;
        for (int entry = 0; entry < columns.Size(); ++entry) {
            const double value = values[entry];
            regularized->Add(row, columns[entry], value);
            has_nonzero = has_nonzero || value != 0.0;
        }
        if (!has_nonzero) {
            regularized->Add(row, row, 1.0);
        }
    }
    regularized->Finalize();
    return regularized;
}

} // namespace

OperatorDependencyKey make_exchange_operator_dependency_key(
    const Context &ctx,
    const mfem::Mesh &mesh,
    bool use_device)
{
    return make_exchange_operator_dependency_key_impl(ctx, mesh, use_device);
}

bool initialize_exchange_operator_mfem(
    Context &ctx,
    mfem::Mesh &mesh,
    mfem::FiniteElementSpace &fes,
    mfem::Coefficient &a_coeff,
    mfem::Coefficient &ms_coeff,
    std::string &error)
{
    ExchangeSetupAttempt setup_attempt(ctx);
    const bool curved = !ctx.mesh.geometry_edges.empty();
    if (curved) {
        if ((mfem::Device::IsConfigured() && mfem::Device::Allows(mfem::Backend::CUDA_MASK)) ||
            !mesh.GetNodes() ||
            fes.GetMesh() != &mesh || mesh.GetNE() <= 0 ||
            ctx.mesh.magnetic_element_mask.size() != static_cast<size_t>(mesh.GetNE())) {
            error = "Curved exchange requires the mapped CPU mesh and complete element mask";
            return false;
        }
        if (!verify_mfem_magnetization_ordering(ctx.mesh, fes, ctx.base_plan.fe_order, error)) {
            return false;
        }
        auto &runtime = ctx.material_fields.runtime;
        if (ctx.base_plan.fe_order == 2u &&
            (runtime || !ctx.material_fields.A_element_field.empty() ||
             !ctx.material_fields.Ms_element_field.empty())) {
            if (!runtime || ctx.exchange.mfem.use_consistent_mass ||
                ctx.material_fields.has_exchange_stiffness_perp ||
                !ctx.material_fields.A_perp_field.empty()) {
                error = "Mapped cellwise P2 exchange requires a scalar adapter and lumped mass";
                return false;
            }
            // The canonical CAD edge table and MFEM do not promise the same
            // ordering. Bind only after verifying the actual positive space.
            std::vector<uint32_t> controls(mesh.GetNEdges(), 0);
            mfem::Array<int> endpoints, dofs;
            for (int e = 0; e < mesh.GetNEdges(); ++e) {
                mesh.GetEdgeVertices(e, endpoints);
                fes.GetEdgeInteriorDofs(e, dofs);
                if (endpoints.Size() != 2 || dofs.Size() != 1 || dofs[0] < 0) {
                    error = "Invalid MFEM material edge topology";
                    return false;
                }
                const auto row = geometry_edge_index(ctx.mesh, endpoints[0], endpoints[1]);
                if (row >= controls.size() || controls[row] != 0u) {
                    error = "Missing or duplicate edge in the material control map";
                    return false;
                }
                controls[row] = static_cast<uint32_t>(dofs[0]);
            }
            if (!runtime->bind_bernstein_moments(ctx.mesh, controls, error)) return false;
        }
    }
    const bool use_device = mfem::Device::IsEnabled();
    auto exchange_form = std::make_unique<mfem::BilinearForm>(&fes);
    auto mass_form = std::make_unique<mfem::BilinearForm>(&fes);
    auto volume_mass_form = std::make_unique<mfem::BilinearForm>(&fes);
    auto mass_ones = std::make_unique<mfem::Vector>(fes.GetNDofs());
    auto mass_lumped = std::make_unique<mfem::Vector>(fes.GetNDofs());
    auto inv_lumped_mass = std::make_unique<mfem::Vector>(fes.GetNDofs());
    auto exchange_tmp_vec = std::make_unique<mfem::Vector>(fes.GetNDofs());
    auto exchange_out_vec = std::make_unique<mfem::Vector>(fes.GetNDofs());
    std::unique_ptr<mfem::SparseMatrix> consistent_mass_matrix;
    std::unique_ptr<mfem::GSSmoother> consistent_mass_preconditioner;
    std::unique_ptr<mfem::CGSolver> consistent_mass_solver;
    std::unique_ptr<mfem::SparseMatrix> periodic_mass_matrix;
    std::unique_ptr<mfem::GSSmoother> periodic_mass_preconditioner;
    std::unique_ptr<mfem::CGSolver> periodic_mass_solver;
    std::unique_ptr<mfem::Vector> periodic_mass_rhs;
    std::unique_ptr<mfem::Vector> periodic_mass_solution;
    std::unique_ptr<mfem::Vector> periodic_mass_residual;
    std::vector<double> integration_weights;
    std::vector<double> node_volumes;
    uint64_t legacy_sparse_rows = 0;
    uint64_t legacy_sparse_cols = 0;
    uint64_t legacy_sparse_nnz = 0;
    bool legacy_sparse_metadata_ready = false;
    // Keep Context publication deferred until every potentially-throwing
    // assembly, mass validation, and periodic reduction step has succeeded.
    mass_ones->UseDevice(use_device);
    mass_lumped->UseDevice(use_device);
    inv_lumped_mass->UseDevice(use_device);
    exchange_tmp_vec->UseDevice(use_device);
    exchange_out_vec->UseDevice(use_device);

    const int max_attr = mesh.attributes.Max();
    mfem::Array<int> magnetic_attr_marker(max_attr);
    magnetic_attr_marker = 0;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (!ctx.mesh.magnetic_element_mask.empty() &&
            static_cast<size_t>(e) < ctx.mesh.magnetic_element_mask.size() &&
            ctx.mesh.magnetic_element_mask[e] == 0u) {
            continue;
        }
        const int attr = mesh.GetAttribute(e);
        if (attr >= 1 && attr <= max_attr) {
            magnetic_attr_marker[attr - 1] = 1;
        }
    }

    if (curved) {
        for (int e = 0; e < mesh.GetNE(); ++e) {
            const int attribute = mesh.GetAttribute(e);
            if (attribute < 1 || attribute > max_attr ||
                (magnetic_attr_marker[attribute-1] != 0) != (ctx.mesh.magnetic_element_mask[e] != 0u)) {
                error = "Curved exchange requires attribute selection to match magnetic incidence";
                return false;
            }
        }
    }
    int n_active_attrs = 0;
    for (int a = 0; a < max_attr; ++a) {
        n_active_attrs += magnetic_attr_marker[a];
    }
    if (ctx.exchange.enabled && n_active_attrs == 0) {
        error = "F-01 validation: enable_exchange=true but no MFEM "
                "attributes are marked as magnetic — exchange/mass "
                "assembly would be empty.  Check element_markers.";
        return false;
    }
    if (!ctx.exchange.enabled && n_active_attrs == 0) {
        const auto active_key = make_exchange_operator_dependency_key(ctx, mesh, use_device);
        ctx.integration_weights.mfem_lumped_mass.assign(static_cast<size_t>(fes.GetNDofs()), 0.0);
        ctx.mesh.node_volumes.assign(static_cast<size_t>(fes.GetNDofs()), 0.0);
        ctx.gpu_state.legacy_exchange.legacy_sparse_metadata_ready = false;
        ctx.gpu_state.legacy_exchange.lumped_mass_ready = false;
        ctx.exchange.mfem.operator_lifecycle.active_key = active_key;
        ctx.exchange.mfem.operator_lifecycle.setup_count += 1u;
        ctx.exchange.mfem.operator_lifecycle.setup_complete = true;
        setup_attempt.commit();
        return true;
    }

    // Partial assembly is the intended end state, but MFEM 4.7 tetrahedral H1
    // can abort in `GetDofToQuad(..., DofToQuad::FULL)` before startup. Use the
    // assembled operator path so FEM can execute through device-backed SpMV.
    exchange_form->SetAssemblyLevel(mfem::AssemblyLevel::LEGACY);
    const bool use_vdw_anisotropic_exchange =
        ctx.material_fields.has_exchange_stiffness_perp ||
        !ctx.material_fields.A_perp_field.empty();
    std::unique_ptr<mfem::GridFunction> gf_a_perp;
    std::unique_ptr<mfem::GridFunctionCoefficient> a_perp_coeff;
    std::unique_ptr<mfem::GridFunction> gf_nx;
    std::unique_ptr<mfem::GridFunction> gf_ny;
    std::unique_ptr<mfem::GridFunction> gf_nz;
    std::unique_ptr<mfem::GridFunctionCoefficient> nx_coeff;
    std::unique_ptr<mfem::GridFunctionCoefficient> ny_coeff;
    std::unique_ptr<mfem::GridFunctionCoefficient> nz_coeff;
    std::unique_ptr<VdwExchangeTensorCoefficient> vdw_matrix_coeff;

    if (use_vdw_anisotropic_exchange) {
        const int ndofs = fes.GetNDofs();
        auto build_host_gf = [&](const std::vector<double> &values,
                                 const char *name,
                                 std::unique_ptr<mfem::GridFunction> &out_gf,
                                 std::unique_ptr<mfem::GridFunctionCoefficient> &out_coeff) -> bool {
            if (values.size() != static_cast<size_t>(ndofs)) {
                error = std::string("vdW anisotropic exchange field '") + name +
                    "' length " + std::to_string(values.size()) +
                    " does not match MFEM FE space ndofs=" + std::to_string(ndofs);
                return false;
            }
            out_gf = std::make_unique<mfem::GridFunction>(&fes);
            out_gf->UseDevice(false);
            std::copy(values.begin(), values.end(), out_gf->HostWrite());
            out_coeff = std::make_unique<mfem::GridFunctionCoefficient>(out_gf.get());
            return true;
        };

        if (!ctx.material_fields.A_perp_field.empty()) {
            if (!build_host_gf(
                    ctx.material_fields.A_perp_field, "A_perp_field", gf_a_perp, a_perp_coeff)) {
                return false;
            }
        }
        const std::vector<double> *src_nx = nullptr;
        const std::vector<double> *src_ny = nullptr;
        const std::vector<double> *src_nz = nullptr;
        const char *normal_src_name = nullptr;
        if (!ctx.material_fields.exchange_normal_x_field.empty()) {
            src_nx = &ctx.material_fields.exchange_normal_x_field;
            src_ny = &ctx.material_fields.exchange_normal_y_field;
            src_nz = &ctx.material_fields.exchange_normal_z_field;
            normal_src_name = "exchange_normal_field";
        } else if (!ctx.anisotropy.uniaxial_axis_x_field.empty() &&
                   !ctx.anisotropy.uniaxial_axis_y_field.empty() &&
                   !ctx.anisotropy.uniaxial_axis_z_field.empty()) {
            src_nx = &ctx.anisotropy.uniaxial_axis_x_field;
            src_ny = &ctx.anisotropy.uniaxial_axis_y_field;
            src_nz = &ctx.anisotropy.uniaxial_axis_z_field;
            normal_src_name = "anisotropy_axis_field";
        } else if (!ctx.dmi.interface_normal_x_field.empty() &&
                   !ctx.dmi.interface_normal_y_field.empty() &&
                   !ctx.dmi.interface_normal_z_field.empty()) {
            src_nx = &ctx.dmi.interface_normal_x_field;
            src_ny = &ctx.dmi.interface_normal_y_field;
            src_nz = &ctx.dmi.interface_normal_z_field;
            normal_src_name = "dmi_interface_normal_field";
        }
        if (src_nx != nullptr) {
            if (!build_host_gf(*src_nx, normal_src_name, gf_nx, nx_coeff) ||
                !build_host_gf(*src_ny, normal_src_name, gf_ny, ny_coeff) ||
                !build_host_gf(*src_nz, normal_src_name, gf_nz, nz_coeff)) {
                return false;
            }
        }

        const double uniform_a_perp = ctx.material_fields.has_exchange_stiffness_perp
            ? ctx.material_fields.exchange_stiffness_perp
            : ctx.material_fields.material.exchange_stiffness;
        vdw_matrix_coeff = std::make_unique<VdwExchangeTensorCoefficient>(
            mesh.SpaceDimension(),
            a_coeff,
            a_perp_coeff.get(),
            uniform_a_perp,
            nx_coeff.get(),
            ny_coeff.get(),
            nz_coeff.get(),
            resolve_fallback_exchange_normal(ctx));

        mfem::DiffusionIntegrator *diff_integrator = curved
            ? new CurvedTetDiffusionIntegrator(*vdw_matrix_coeff)
            : new mfem::DiffusionIntegrator(*vdw_matrix_coeff);
        // Use degree-(2*fe_order) quadrature when all magnetic elements share one
        // geometry so spatially varying A(x_q) and n_hat(x_q) integrate accurately.
        mfem::Geometry::Type single_geom = mfem::Geometry::INVALID;
        bool uniform_magnetic_geom = true;
        for (int e = 0; e < mesh.GetNE(); ++e) {
            if (!ctx.mesh.magnetic_element_mask.empty() &&
                static_cast<size_t>(e) < ctx.mesh.magnetic_element_mask.size() &&
                ctx.mesh.magnetic_element_mask[e] == 0u) {
                continue;
            }
            const mfem::Geometry::Type g = mesh.GetElementBaseGeometry(e);
            if (single_geom == mfem::Geometry::INVALID) {
                single_geom = g;
            } else if (single_geom != g) {
                uniform_magnetic_geom = false;
                break;
            }
        }
        if (!curved && uniform_magnetic_geom && single_geom != mfem::Geometry::INVALID) {
            const int quad_order =
                2 * std::max(1, static_cast<int>(ctx.base_plan.fe_order));
            diff_integrator->SetIntRule(&mfem::IntRules.Get(single_geom, quad_order));
        }
        exchange_form->AddDomainIntegrator(diff_integrator, magnetic_attr_marker);
    } else if (curved) {
        exchange_form->AddDomainIntegrator(
            new CurvedTetDiffusionIntegrator(a_coeff), magnetic_attr_marker);
    } else {
        exchange_form->AddDomainIntegrator(
            new mfem::DiffusionIntegrator(a_coeff),
            magnetic_attr_marker);
    }
    try {
        exchange_form->Assemble();
    } catch (const std::exception &exception) {
        error = std::string("MFEM exchange assembly failed: ") + exception.what();
        return false;
    }
    exchange_form->Finalize();

    auto &exchange_spmat = exchange_form->SpMat();
    const int exchange_rows = exchange_spmat.Height();
    const int exchange_nnz = exchange_spmat.NumNonZeroElems();
    const int *exchange_row_offsets_raw = exchange_spmat.GetI();
    const int *exchange_columns_raw = exchange_spmat.GetJ();
    double *exchange_values_raw = exchange_spmat.GetData();
    if (exchange_rows <= 0 || exchange_nnz < 0 ||
        exchange_row_offsets_raw == nullptr ||
        (exchange_nnz > 0 && (!exchange_columns_raw || !exchange_values_raw))) {
        error = "assembled MFEM exchange CSR is unavailable for graph canonicalization";
        return false;
    }
    std::vector<uint32_t> exchange_row_offsets(
        static_cast<std::size_t>(exchange_rows) + 1u);
    std::vector<uint32_t> exchange_columns(static_cast<std::size_t>(exchange_nnz));
    // A pure Zeeman or demag plan can have A = 0 and an empty stiffness CSR.
    std::vector<double> exchange_values;
    if (exchange_nnz > 0) {
        exchange_values.assign(exchange_values_raw, exchange_values_raw + exchange_nnz);
    }
    for (int i = 0; i <= exchange_rows; ++i) {
        if (exchange_row_offsets_raw[i] < 0) {
            error = "assembled MFEM exchange CSR has a negative row offset";
            return false;
        }
        exchange_row_offsets[static_cast<std::size_t>(i)] =
            static_cast<uint32_t>(exchange_row_offsets_raw[i]);
    }
    for (int p = 0; p < exchange_nnz; ++p) {
        if (exchange_columns_raw[p] < 0 || exchange_columns_raw[p] >= exchange_rows) {
            error = "assembled MFEM exchange CSR has an out-of-range column";
            return false;
        }
        exchange_columns[static_cast<std::size_t>(p)] =
            static_cast<uint32_t>(exchange_columns_raw[p]);
    }
    if (!canonicalize_legacy_exchange_graph_laplacian(
            exchange_row_offsets,
            exchange_columns,
            exchange_values,
            true,
            error)) {
        return false;
    }
    if (exchange_nnz > 0) {
        std::copy(exchange_values.begin(), exchange_values.end(), exchange_values_raw);
    }
    legacy_sparse_metadata_ready = true;
    legacy_sparse_rows =
        static_cast<uint64_t>(std::max(0, exchange_spmat.Height()));
    legacy_sparse_cols =
        static_cast<uint64_t>(std::max(0, exchange_spmat.Width()));
    legacy_sparse_nnz =
        static_cast<uint64_t>(std::max(0, exchange_spmat.NumNonZeroElems()));

    mass_form->SetAssemblyLevel(mfem::AssemblyLevel::LEGACY);
    auto material_mass = std::make_unique<mfem::MassIntegrator>(ms_coeff);
    auto volume_mass = std::make_unique<mfem::MassIntegrator>();
    if (curved) {
        material_mass->SetIntRule(&curved_tet_mass_rule(ctx.base_plan.fe_order, true));
        volume_mass->SetIntRule(&curved_tet_mass_rule(ctx.base_plan.fe_order, false));
    }
    mass_form->AddDomainIntegrator(material_mass.release(), magnetic_attr_marker);
    mass_form->Assemble();
    mass_form->Finalize();
    volume_mass_form->SetAssemblyLevel(mfem::AssemblyLevel::LEGACY);
    volume_mass_form->AddDomainIntegrator(volume_mass.release(), magnetic_attr_marker);
    volume_mass_form->Assemble();
    volume_mass_form->Finalize();
    prepare_exchange_mass_lumping(
        *volume_mass_form,
        *mass_ones,
        *mass_lumped,
        *inv_lumped_mass,
        integration_weights,
        use_device);
    if (integration_weights.size() !=
            static_cast<size_t>(fes.GetNDofs()) ||
        std::any_of(
            integration_weights.begin(),
            integration_weights.end(),
            [](double value) { return !std::isfinite(value) || value < 0.0; })) {
        error = "assembled MFEM magnetic volume mass row sums are invalid";
        return false;
    }
    if (curved || ctx.base_plan.fe_order == 2u) {
        if (ctx.mesh.magnetic_node_mask.size() != integration_weights.size()) {
            error = "Magnetic mass and control mask have different sizes";
            return false;
        }
        for (size_t i = 0; i < integration_weights.size(); ++i) {
            if ((ctx.mesh.magnetic_node_mask[i] != 0u) != (integration_weights[i] > 0.0)) {
                error = "Magnetic mass must be positive exactly on active Bernstein controls";
                return false;
            }
        }
    }
    if (curved) {
        // Check the actual assembled measure before publishing inverse
        // weights. A positive subnormal row can still overflow on inversion.
        const auto *inverse = inv_lumped_mass->HostRead();
        mass_form->Mult(*mass_ones, *exchange_tmp_vec);
        const auto *moment = exchange_tmp_vec->HostRead();
        const auto &runtime = ctx.material_fields.runtime;
        const bool dg0 = runtime && runtime->has_elementwise_ms();
        const auto dg0_moments = dg0 ? runtime->ms_weighted_nodal_mass() : std::vector<double>{};
        if (dg0 && dg0_moments.size() != integration_weights.size()) {
            error = "Curved exchange and DG0 mass have different control layouts";
            return false;
        }
        for (size_t i = 0; i < integration_weights.size(); ++i) {
            const bool active = ctx.mesh.magnetic_node_mask[i] != 0;
            if (!std::isfinite(inverse[i]) || (active && !(inverse[i] > 0.)) ||
                !std::isfinite(moment[i]) || moment[i] < 0. ||
                (active && !ctx.material_fields.allow_zero_ms && !(moment[i] > 0.)) ||
                (!active && moment[i] != 0.)) {
                error = "Invalid curved volume or magnetic mass at control " + std::to_string(i);
                return false;
            }
            // The analytic determinant moments and the MFEM weighted mass
            // are independent calculations of the same DG0 row integral.
            if (dg0 && (!std::isfinite(dg0_moments[i]) ||
                std::abs(dg0_moments[i] - moment[i]) >
                    1.e-9 * std::max(std::abs(dg0_moments[i]), moment[i]))) {
                error = "Inconsistent mapped DG0 magnetic mass at control " + std::to_string(i);
                return false;
            }
        }
    }
    node_volumes = integration_weights;

    const bool has_nonzero_lumped_mass = std::any_of(
        integration_weights.begin(),
        integration_weights.end(),
        [](double value) { return value > 0.0; });
    if (!has_nonzero_lumped_mass) {
        error = "FEM validation: MFEM magnetic volume mass is zero on every "
                "node in the resolved magnetic "
                "domain.  Check element_markers and magnetic region "
                "resolution.";
        return false;
    }

    if (ctx.exchange.mfem.use_consistent_mass) {
        consistent_mass_matrix.reset(
            regularize_sparse_matrix_zero_rows(mass_form->SpMat()));
        consistent_mass_preconditioner =
            std::make_unique<mfem::GSSmoother>(*consistent_mass_matrix);
        consistent_mass_solver = std::make_unique<mfem::CGSolver>();
        consistent_mass_solver->SetRelTol(1e-10);
        consistent_mass_solver->SetAbsTol(0.0);
        consistent_mass_solver->SetMaxIter(200);
        consistent_mass_solver->SetPrintLevel(0);
        consistent_mass_solver->SetPreconditioner(*consistent_mass_preconditioner);
        consistent_mass_solver->SetOperator(*consistent_mass_matrix);

        const bool has_periodic_mass_map =
            ctx.mesh.periodic_reduced_node_count > 0 &&
            ctx.mesh.periodic_reduced_node.size() == static_cast<size_t>(ctx.mesh.n_nodes);
        if (has_periodic_mass_map) {
            periodic_mass_matrix.reset(
                reduce_sparse_matrix_by_periodic_classes(mass_form->SpMat(), ctx));
            periodic_mass_preconditioner =
                std::make_unique<mfem::GSSmoother>(*periodic_mass_matrix);
            periodic_mass_solver = std::make_unique<mfem::CGSolver>();
            periodic_mass_solver->SetRelTol(1e-10);
            periodic_mass_solver->SetAbsTol(0.0);
            periodic_mass_solver->SetMaxIter(std::max(
                200,
                static_cast<int>(ctx.mesh.periodic_reduced_node_count) * 10));
            periodic_mass_solver->SetPrintLevel(0);
            periodic_mass_solver->SetPreconditioner(*periodic_mass_preconditioner);
            periodic_mass_solver->SetOperator(*periodic_mass_matrix);
            periodic_mass_rhs = std::make_unique<mfem::Vector>(
                static_cast<int>(ctx.mesh.periodic_reduced_node_count));
            periodic_mass_solution = std::make_unique<mfem::Vector>(
                static_cast<int>(ctx.mesh.periodic_reduced_node_count));
            periodic_mass_residual = std::make_unique<mfem::Vector>(
                static_cast<int>(ctx.mesh.periodic_reduced_node_count));
            *periodic_mass_solution = 0.0;
            *periodic_mass_residual = 0.0;
        }
    }

    const auto active_key = make_exchange_operator_dependency_key(ctx, mesh, use_device);
    ctx.exchange.mfem.exchange_form = exchange_form.release();
    ctx.exchange.mfem.mass_form = mass_form.release();
    ctx.exchange.mfem.mass_ones = mass_ones.release();
    ctx.exchange.mfem.mass_lumped = mass_lumped.release();
    ctx.exchange.mfem.inv_lumped_mass = inv_lumped_mass.release();
    ctx.exchange.mfem.tmp_vec = exchange_tmp_vec.release();
    ctx.exchange.mfem.out_vec = exchange_out_vec.release();
    ctx.exchange.mfem.consistent_mass_matrix = consistent_mass_matrix.release();
    ctx.exchange.mfem.consistent_mass_preconditioner = consistent_mass_preconditioner.release();
    ctx.exchange.mfem.consistent_mass_solver = consistent_mass_solver.release();
    ctx.exchange.mfem.periodic_mass_matrix = periodic_mass_matrix.release();
    ctx.exchange.mfem.periodic_mass_preconditioner = periodic_mass_preconditioner.release();
    ctx.exchange.mfem.periodic_mass_solver = periodic_mass_solver.release();
    ctx.exchange.mfem.periodic_mass_rhs = periodic_mass_rhs.release();
    ctx.exchange.mfem.periodic_mass_solution = periodic_mass_solution.release();
    ctx.exchange.mfem.periodic_mass_residual = periodic_mass_residual.release();
    ctx.exchange.mfem.periodic_mass_setup_count =
        ctx.exchange.mfem.periodic_mass_matrix != nullptr ? 1u : 0u;
    ctx.integration_weights.mfem_lumped_mass = std::move(integration_weights);
    ctx.mesh.node_volumes = std::move(node_volumes);
    ctx.gpu_state.legacy_exchange.legacy_sparse_metadata_ready =
        legacy_sparse_metadata_ready;
    ctx.gpu_state.legacy_exchange.legacy_sparse_rows = legacy_sparse_rows;
    ctx.gpu_state.legacy_exchange.legacy_sparse_cols = legacy_sparse_cols;
    ctx.gpu_state.legacy_exchange.legacy_sparse_nnz = legacy_sparse_nnz;
    ctx.gpu_state.legacy_exchange.lumped_mass_ready = true;
    ctx.exchange.mfem.operator_lifecycle.active_key = active_key;
    ctx.exchange.mfem.operator_lifecycle.setup_count += 1u;
    ctx.exchange.mfem.operator_lifecycle.setup_complete = true;
    setup_attempt.commit();
    return true;
}
#endif

} // namespace fullmag::fem
