/*
 * Exchange legacy GPU upload source contract.
 *
 * This source owns validation and publication of assembled legacy sparse
 * exchange CSR data, lumped mass, inverse mass, and the lumped magnetic moment
 * of periodic classes into GPU state. It does not assemble exchange operators or compute H_ex.
 */
#include "cpu/mfem/interactions/exchange_legacy_gpu_upload.hpp"

#include "context.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/state/gpu_state.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <cmath>
#include <cstdint>
#include <limits>
#include <string>
#include <unordered_map>
#include <vector>

namespace fullmag::fem {

bool canonicalize_legacy_exchange_graph_laplacian(
    const std::vector<uint32_t> &row_offsets,
    const std::vector<uint32_t> &col_indices,
    std::vector<double> &values,
    bool materialize_diagonal,
    std::string &error)
{
    if (row_offsets.size() < 2u || row_offsets.back() != col_indices.size() ||
        values.size() != col_indices.size()) {
        error = "legacy exchange graph canonicalization received invalid CSR";
        return false;
    }
    const size_t rows = row_offsets.size() - 1u;
    std::unordered_map<uint64_t, size_t> positions;
    positions.reserve(values.size());
    std::vector<size_t> diagonal_positions(rows, values.size());
    for (size_t row = 0; row < rows; ++row) {
        for (uint32_t p = row_offsets[row]; p < row_offsets[row + 1u]; ++p) {
            const uint32_t col = col_indices[p];
            if (col >= rows) {
                error = "legacy exchange graph canonicalization column is out of bounds";
                return false;
            }
            const uint64_t key = (static_cast<uint64_t>(row) << 32u) | col;
            if (!positions.emplace(key, p).second) {
                error = "legacy exchange graph canonicalization requires unique CSR entries";
                return false;
            }
        }
    }
    for (size_t row = 0; row < rows; ++row) {
        for (uint32_t p = row_offsets[row]; p < row_offsets[row + 1u]; ++p) {
            const uint32_t col = col_indices[p];
            if (col == row) {
                diagonal_positions[row] = p;
                continue;
            }
            const uint64_t transpose_key =
                (static_cast<uint64_t>(col) << 32u) | static_cast<uint32_t>(row);
            const auto transpose = positions.find(transpose_key);
            if (transpose == positions.end()) {
                error = "legacy exchange graph canonicalization requires symmetric sparsity";
                return false;
            }
            if (row < col) {
                const double symmetric = 0.5 * (values[p] + values[transpose->second]);
                if (!std::isfinite(symmetric)) {
                    error = "legacy exchange graph canonicalization produced non-finite weight";
                    return false;
                }
                values[p] = symmetric;
                values[transpose->second] = symmetric;
            }
        }
    }
    for (size_t row = 0; row < rows; ++row) {
        double off_diagonal_sum = 0.0;
        bool has_off_diagonal = false;
        for (uint32_t p = row_offsets[row]; p < row_offsets[row + 1u]; ++p) {
            if (col_indices[p] != row) {
                has_off_diagonal = true;
                off_diagonal_sum += values[p];
            }
        }
        if (!std::isfinite(off_diagonal_sum)) {
            error = "legacy exchange graph canonicalization produced a non-finite row sum";
            return false;
        }
        if (diagonal_positions[row] == values.size()) {
            if (materialize_diagonal && has_off_diagonal) {
                error = "legacy exchange graph canonicalization cannot materialize a missing active diagonal";
                return false;
            }
            continue;
        }
        values[diagonal_positions[row]] = materialize_diagonal
            ? -off_diagonal_sum
            : 0.0;
    }
    return true;
}

#if FULLMAG_HAS_MFEM_STACK
namespace {

bool upload_exchange_csr(
    const Context &ctx,
    mfem::SparseMatrix &exchange_spmat,
    FemGpuState &device,
    TransferAudit &audit,
    std::string &error)
{
    if (!device.lifecycle.allocated) {
        return true;
    }
    const int height = exchange_spmat.Height();
    const int width = exchange_spmat.Width();
    const int nnz = exchange_spmat.NumNonZeroElems();
    if (height <= 0 || width != height || nnz < 0 ||
        static_cast<uint64_t>(height) != device.lifecycle.node_count) {
        error = "legacy sparse exchange CSR has invalid dimensions";
        return false;
    }
    if (static_cast<uint64_t>(height) > std::numeric_limits<uint32_t>::max() ||
        static_cast<uint64_t>(width) > std::numeric_limits<uint32_t>::max()) {
        error = "legacy sparse exchange CSR dimensions exceed u32 GPU indexing";
        return false;
    }
    if (ctx.integration_weights.mfem_lumped_mass.size() != static_cast<size_t>(height)) {
        error = "legacy sparse exchange CSR row count does not match lumped mass";
        return false;
    }

    const int *row_offsets_raw = exchange_spmat.GetI();
    const int *col_indices_raw = exchange_spmat.GetJ();
    const double *values_raw = exchange_spmat.GetData();
    if (row_offsets_raw == nullptr ||
        (nnz > 0 && (col_indices_raw == nullptr || values_raw == nullptr))) {
        error = "legacy sparse exchange CSR data pointers are null";
        return false;
    }

    std::vector<uint32_t> row_offsets(static_cast<size_t>(height) + 1u);
    for (int i = 0; i <= height; ++i) {
        if (row_offsets_raw[i] < 0 || row_offsets_raw[i] > nnz ||
            (i == 0 ? row_offsets_raw[i] != 0 : row_offsets_raw[i] < row_offsets_raw[i - 1])) {
            error = "legacy sparse exchange CSR row offsets are invalid";
            return false;
        }
        row_offsets[static_cast<size_t>(i)] = static_cast<uint32_t>(row_offsets_raw[i]);
    }
    if (row_offsets.back() != static_cast<uint32_t>(nnz)) {
        error = "legacy sparse exchange CSR row offsets do not match nnz";
        return false;
    }

    std::vector<uint32_t> col_indices(static_cast<size_t>(nnz));
    for (int i = 0; i < nnz; ++i) {
        if (col_indices_raw[i] < 0 || col_indices_raw[i] >= width) {
            error = "legacy sparse exchange CSR column index is out of bounds";
            return false;
        }
        col_indices[static_cast<size_t>(i)] = static_cast<uint32_t>(col_indices_raw[i]);
    }

    std::vector<double> canonical_values;
    if (nnz > 0) {
        canonical_values.assign(values_raw, values_raw + nnz);
        if (!canonicalize_legacy_exchange_graph_laplacian(
                row_offsets, col_indices, canonical_values, false, error)) {
            return false;
        }
    }

    std::vector<double> inv_lumped(ctx.integration_weights.mfem_lumped_mass.size(), 0.0);
    for (size_t i = 0; i < ctx.integration_weights.mfem_lumped_mass.size(); ++i) {
        const double mass = ctx.integration_weights.mfem_lumped_mass[i];
        inv_lumped[i] = mass > 0.0 ? 1.0 / mass : 0.0;
    }

    // Same lumped moment as exchange_mass_projection.cpp: the element-wise
    // integral of Ms for DG0 materials, otherwise the class Ms times the volume.
    std::vector<double> lumped_moment;
    if (ctx.mesh.periodic_reduced_node_count > 0u) {
        const auto &volumes = ctx.integration_weights.mfem_lumped_mass;
        if (ctx.material_fields.runtime &&
            ctx.material_fields.runtime->has_elementwise_ms() &&
            !ctx.exchange.mfem.use_consistent_mass) {
            lumped_moment = ctx.material_fields.runtime->ms_weighted_nodal_mass();
        } else if (ctx.mesh.periodic_reduced_node.size() == volumes.size()) {
            lumped_moment.resize(volumes.size());
            for (size_t i = 0; i < volumes.size(); ++i) {
                const uint32_t reduced = ctx.mesh.periodic_reduced_node[i];
                if (reduced >= ctx.mesh.periodic_representative_nodes.size()) {
                    error = "legacy sparse exchange periodic class map is invalid";
                    return false;
                }
                const double ms = scalar_field_value(
                    ctx.material_fields.Ms_field,
                    ctx.mesh.periodic_representative_nodes[reduced],
                    ctx.material_fields.material.saturation_magnetisation);
                lumped_moment[i] = ms > 0.0 ? ms * volumes[i] : 0.0;
            }
        }
        if (lumped_moment.size() != volumes.size()) {
            error = "legacy sparse exchange periodic moment does not match lumped mass";
            return false;
        }
    }

    return gpu_state_upload_exchange_legacy_sparse(
        device,
        static_cast<uint64_t>(height),
        static_cast<uint64_t>(width),
        row_offsets.data(),
        static_cast<uint64_t>(row_offsets.size()),
        col_indices.data(),
        static_cast<uint64_t>(col_indices.size()),
        canonical_values.data(),
        static_cast<uint64_t>(nnz),
        ctx.integration_weights.mfem_lumped_mass.data(),
        static_cast<uint64_t>(ctx.integration_weights.mfem_lumped_mass.size()),
        inv_lumped.data(),
        static_cast<uint64_t>(inv_lumped.size()),
        audit,
        error,
        ctx.mesh.periodic_reduced_node.data(),
        static_cast<uint64_t>(ctx.mesh.periodic_reduced_node.size()),
        ctx.mesh.periodic_representative_nodes.data(),
        static_cast<uint64_t>(ctx.mesh.periodic_representative_nodes.size()),
        static_cast<uint64_t>(ctx.mesh.periodic_reduced_node_count),
        lumped_moment.data(),
        static_cast<uint64_t>(lumped_moment.size()));
}

} // namespace

bool upload_legacy_sparse_exchange_to_gpu_state(
    Context &ctx,
    mfem::SparseMatrix &exchange_spmat,
    std::string &error)
{
    if (ctx.gpu_state.device.lifecycle.allocated &&
        (!ctx.mesh.geometry_edges.empty() || !ctx.mesh.geometry_points_m.empty())) {
        error = "Mapped exchange requires an isolated CUDA operator. fallback=none";
        return false;
    }
    return upload_exchange_csr(ctx, exchange_spmat, ctx.gpu_state.device,
                               ctx.transfer_audit.audit, error);
}

#if FULLMAG_HAS_CUDA_RUNTIME
bool upload_mapped_exchange_csr(
    const Context &ctx,
    FemGpuState &device,
    TransferAudit &audit,
    std::string &error)
{
    auto *form = ctx.exchange.mfem.exchange_form;
    if (!form || ctx.mesh.geometry_edges.empty() || ctx.mesh.geometry_points_m.empty() ||
        &device == &ctx.gpu_state.device || !device.lifecycle.allocated ||
        !device.mesh_metrics.ms_weighted_node_volumes_uploaded ||
        !device.materials.ms || !device.mesh_regions.magnetic_node_mask) {
        error = "Mapped exchange CSR requires a separate target with magnetic weights";
        return false;
    }
    return upload_exchange_csr(ctx, form->SpMat(), device, audit, error);
}
#endif
#else
bool upload_legacy_sparse_exchange_to_gpu_state(
    Context &,
    mfem::SparseMatrix &,
    std::string &error)
{
    error = "Native FEM exchange GPU upload requires the MFEM stack";
    return false;
}
#endif

} // namespace fullmag::fem
