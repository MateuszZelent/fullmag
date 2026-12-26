/*
 * AoS field runtime source contract.
 *
 * This source owns generic AoS/component field packing, unpacking, accumulation,
 * projection, and zeroing helpers used by runtime modules. It does not evaluate LLG RHS, compose H_eff, own state I/O, or publish metrics.
 */

#include "cpu/mfem/runtime/aos_field.hpp"

#include "context.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "fem_common.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <algorithm>
#include <cstdint>
#include <cmath>
#include <limits>
#include <utility>

namespace fullmag::fem {
namespace {

bool validate_periodic_local_values(
    const PeriodicNodeMapView &map,
    const double *data,
    std::string &error)
{
    if (!map.reduced()) {
        return true;
    }
    for (size_t node = 0; node < map.local_node_count; ++node) {
        const auto true_node = static_cast<size_t>(map.local_to_true[node]);
        const auto representative =
            static_cast<size_t>(map.true_representatives[true_node]);
        if (representative == node) {
            continue;
        }
        const size_t base = node * 3u;
        const size_t representative_base = representative * 3u;
        if (data[base + 0u] != data[representative_base + 0u] ||
            data[base + 1u] != data[representative_base + 1u] ||
            data[base + 2u] != data[representative_base + 2u]) {
            error = "local-node AoS field is inconsistent within periodic class at node " +
                std::to_string(node) + " representative " +
                std::to_string(representative);
            return false;
        }
    }
    return true;
}

void record_representation_conversion(
    const Context &ctx,
    std::uint64_t copies,
    std::uint64_t bytes)
{
    auto &audit = ctx.representation_audit.counters;
    audit.representation_copy_count += copies;
    audit.gather_scatter_bytes += bytes;
    if (ctx.transfer_audit.audit.hot_loop_depth > 0) {
        audit.hot_loop_representation_copy_count += copies;
        audit.hot_loop_gather_scatter_bytes += bytes;
    }
}

size_t active_node_count(const Context &ctx, size_t nodes)
{
    if (ctx.mesh.magnetic_node_mask.empty()) {
        return nodes;
    }
    size_t count = 0;
    for (uint8_t active : ctx.mesh.magnetic_node_mask) {
        if (active != 0u) {
            ++count;
        }
    }
    return count;
}

std::string magnetization_node_context(
    const Context &ctx,
    size_t node,
    size_t nodes,
    double x,
    double y,
    double z)
{
    const std::string mask_state = ctx.mesh.magnetic_node_mask.empty()
        ? "empty"
        : std::to_string(static_cast<unsigned>(ctx.mesh.magnetic_node_mask[node]));
    return " at node " + std::to_string(node) +
        " value=(" + std::to_string(x) + "," + std::to_string(y) + "," +
        std::to_string(z) + ") magnetic_mask=" + mask_state +
        " active_nodes=" + std::to_string(active_node_count(ctx, nodes)) +
        "/" + std::to_string(nodes);
}

} // namespace

bool bind_periodic_node_map(
    const Context &ctx,
    PeriodicNodeMapView &view,
    std::string &error)
{
    view = {};
    const size_t nodes = static_cast<size_t>(ctx.mesh.magnetization_dof_count());
    const auto &reduced = ctx.mesh.periodic_reduced_node;
    const auto &representatives = ctx.mesh.periodic_representative_nodes;
    view.local_node_count = nodes;
    if (reduced.empty()) {
        if (!representatives.empty() || ctx.mesh.periodic_reduced_node_count != 0) {
            error = "periodic AoS map has representatives without a reduced-node map";
            return false;
        }
        view.true_node_count = nodes;
        return true;
    }
    if (reduced.size() != nodes) {
        error = "periodic AoS reduced-node map size mismatch";
        return false;
    }
    const size_t class_count = static_cast<size_t>(ctx.mesh.periodic_reduced_node_count);
    if (class_count == 0 || representatives.size() != class_count) {
        error = "periodic AoS representative map size mismatch";
        return false;
    }
    if (ctx.mesh.periodic_map_revision == 0) {
        error = "periodic AoS map has no revision";
        return false;
    }
    for (uint32_t representative : representatives) {
        if (representative >= ctx.mesh.magnetization_dof_count()) {
            error = "periodic AoS representative references a node outside the mesh";
            return false;
        }
    }
    for (uint32_t class_index : reduced) {
        if (static_cast<size_t>(class_index) >= class_count) {
            error = "periodic AoS true-node index is out of range";
            return false;
        }
    }
    for (size_t true_node = 0; true_node < class_count; ++true_node) {
        const uint32_t representative = representatives[true_node];
        if (reduced[static_cast<size_t>(representative)] != true_node) {
            error = "periodic AoS representative does not belong to its true-node class";
            return false;
        }
    }
    view.local_to_true = reduced.data();
    view.true_representatives = representatives.data();
    view.true_node_count = class_count;
    view.revision = ctx.mesh.periodic_map_revision;
    return true;
}

bool bind_local_node_aos_vector_field(
    const Context &ctx,
    std::vector<double> &field_xyz,
    AosVectorFieldView &view,
    std::string &error)
{
    const size_t nodes = static_cast<size_t>(ctx.mesh.magnetization_dof_count());
    if (nodes > std::numeric_limits<size_t>::max() / 3u ||
        field_xyz.size() != nodes * 3u) {
        error = "local-node AoS field length mismatch";
        return false;
    }
    PeriodicNodeMapView periodic_map;
    if (!bind_periodic_node_map(ctx, periodic_map, error)) {
        return false;
    }
    view.data = field_xyz.empty() ? nullptr : field_xyz.data();
    view.node_count = nodes;
    view.space = AosVectorFieldSpace::local_nodes;
    view.periodic_map_revision = ctx.mesh.periodic_map_revision;
    return true;
}

bool bind_local_node_aos_vector_field(
    const Context &ctx,
    const std::vector<double> &field_xyz,
    ConstAosVectorFieldView &view,
    std::string &error)
{
    view = {};
    const size_t nodes = static_cast<size_t>(ctx.mesh.magnetization_dof_count());
    if (nodes > std::numeric_limits<size_t>::max() / 3u ||
        field_xyz.size() != nodes * 3u) {
        error = "local-node AoS field length mismatch";
        return false;
    }
    PeriodicNodeMapView periodic_map;
    if (!bind_periodic_node_map(ctx, periodic_map, error)) {
        return false;
    }
    view.data = field_xyz.empty() ? nullptr : field_xyz.data();
    view.node_count = nodes;
    view.space = AosVectorFieldSpace::local_nodes;
    view.periodic_map = periodic_map;
    return true;
}

#if FULLMAG_HAS_MFEM_STACK
namespace {

bool bind_mfem_state_buffers(
    Context &ctx,
    mfem::FiniteElementSpace *&fes,
    mfem::GridFunction *&mx,
    mfem::GridFunction *&my,
    mfem::GridFunction *&mz,
    mfem::Vector *&true_mx,
    mfem::Vector *&true_my,
    mfem::Vector *&true_mz,
    bool require_true_workspaces,
    std::string &error)
{
    fes = ctx.mfem_context.fes;
    mx = ctx.mfem_context.gf_mx;
    my = ctx.mfem_context.gf_my;
    mz = ctx.mfem_context.gf_mz;
    true_mx = ctx.mfem_context.true_mx;
    true_my = ctx.mfem_context.true_my;
    true_mz = ctx.mfem_context.true_mz;
    if (!ctx.mfem_context.ready || fes == nullptr || mx == nullptr || my == nullptr ||
        mz == nullptr ||
        (require_true_workspaces &&
         (true_mx == nullptr || true_my == nullptr || true_mz == nullptr))) {
        error = "MFEM state adapter requires initialized GridFunctions and true-DOF workspaces";
        return false;
    }
    if (ctx.mesh.magnetization_dof_count() > static_cast<std::uint32_t>(std::numeric_limits<int>::max())) {
        error = "MFEM state adapter local extent exceeds MFEM integer range";
        return false;
    }
    const int local_size = static_cast<int>(ctx.mesh.magnetization_dof_count());
    const int true_size = fes->GetTrueVSize();
    if (fes->GetNDofs() != local_size || mx->Size() != local_size ||
        my->Size() != local_size || mz->Size() != local_size ||
        (require_true_workspaces &&
         (true_mx->Size() != true_size || true_my->Size() != true_size ||
          true_mz->Size() != true_size))) {
        error = "MFEM state adapter local/true extent mismatch";
        return false;
    }
    return true;
}

} // namespace

bool copy_local_node_aos_to_mfem_state(
    Context &ctx,
    const std::vector<double> &local_aos,
    std::string &error)
{
    ConstAosVectorFieldView view;
    if (!bind_local_node_aos_vector_field(ctx, local_aos, view, error)) {
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }
    if (!validate_periodic_local_values(view.periodic_map, view.data, error)) {
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }
    mfem::FiniteElementSpace *fes = nullptr;
    mfem::GridFunction *mx = nullptr;
    mfem::GridFunction *my = nullptr;
    mfem::GridFunction *mz = nullptr;
    mfem::Vector *true_mx = nullptr;
    mfem::Vector *true_my = nullptr;
    mfem::Vector *true_mz = nullptr;
    if (!bind_mfem_state_buffers(
            ctx, fes, mx, my, mz, true_mx, true_my, true_mz, false, error)) {
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }
    (void)fes;
    (void)true_mx;
    (void)true_my;
    (void)true_mz;

    unpack_aos_to_existing_components(
        local_aos,
        ctx.mfem_context.m_x,
        ctx.mfem_context.m_y,
        ctx.mfem_context.m_z);
    const auto copy_component = [](const std::vector<double> &source, mfem::GridFunction &target) {
        double *host = audited_host_write(target);
        std::copy(source.begin(), source.end(), host);
    };
    copy_component(ctx.mfem_context.m_x, *mx);
    copy_component(ctx.mfem_context.m_y, *my);
    copy_component(ctx.mfem_context.m_z, *mz);
    const std::uint64_t bytes =
        2u * 3u * static_cast<std::uint64_t>(view.node_count) * sizeof(double);
    record_representation_conversion(ctx, 1u, bytes);
    return true;
}

bool copy_mfem_state_to_local_node_aos(
    Context &ctx,
    std::vector<double> &local_aos,
    std::string &error)
{
    PeriodicNodeMapView map;
    if (!bind_periodic_node_map(ctx, map, error)) {
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }
    mfem::FiniteElementSpace *fes = nullptr;
    mfem::GridFunction *mx = nullptr;
    mfem::GridFunction *my = nullptr;
    mfem::GridFunction *mz = nullptr;
    mfem::Vector *true_mx = nullptr;
    mfem::Vector *true_my = nullptr;
    mfem::Vector *true_mz = nullptr;
    if (!bind_mfem_state_buffers(
            ctx, fes, mx, my, mz, true_mx, true_my, true_mz, true, error)) {
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }

    const auto round_trip_component = [](
        mfem::GridFunction &field,
        mfem::Vector &true_values,
        std::vector<double> &host_values) {
        field.GetTrueDofs(true_values);
        field.SetFromTrueDofs(true_values);
        const double *host = audited_host_read(field);
        std::copy(host, host + field.Size(), host_values.begin());
    };
    if (ctx.mfem_context.m_x.size() != map.local_node_count ||
        ctx.mfem_context.m_y.size() != map.local_node_count ||
        ctx.mfem_context.m_z.size() != map.local_node_count) {
        error = "MFEM state adapter host component workspace extent mismatch";
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }
    round_trip_component(*mx, *true_mx, ctx.mfem_context.m_x);
    round_trip_component(*my, *true_my, ctx.mfem_context.m_y);
    round_trip_component(*mz, *true_mz, ctx.mfem_context.m_z);

    std::vector<double> recovered;
    pack_components_to_aos(
        ctx.mfem_context.m_x,
        ctx.mfem_context.m_y,
        ctx.mfem_context.m_z,
        recovered);
    if (!validate_periodic_local_values(map, recovered.data(), error)) {
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }
    const std::uint64_t local_nodes = static_cast<std::uint64_t>(map.local_node_count);
    const std::uint64_t mfem_true_dofs = static_cast<std::uint64_t>(fes->GetTrueVSize());
    const std::uint64_t bytes =
        (12u * local_nodes + 6u * mfem_true_dofs) * sizeof(double);
    record_representation_conversion(ctx, 3u, bytes);
    local_aos = std::move(recovered);
    return true;
}
#endif

void unpack_aos_to_components(
    const std::vector<double> &aos,
    std::vector<double> &x,
    std::vector<double> &y,
    std::vector<double> &z)
{
    const size_t n = aos.size() / 3u;
    x.resize(n);
    y.resize(n);
    z.resize(n);
    for (size_t i = 0; i < n; ++i) {
        x[i] = aos[i * 3u + 0u];
        y[i] = aos[i * 3u + 1u];
        z[i] = aos[i * 3u + 2u];
    }
}

void unpack_aos_to_existing_components(
    const std::vector<double> &aos,
    std::vector<double> &x,
    std::vector<double> &y,
    std::vector<double> &z)
{
    const size_t n = aos.size() / 3u;
    if (x.size() != n || y.size() != n || z.size() != n) {
        unpack_aos_to_components(aos, x, y, z);
        return;
    }
    for (size_t i = 0; i < n; ++i) {
        x[i] = aos[i * 3u + 0u];
        y[i] = aos[i * 3u + 1u];
        z[i] = aos[i * 3u + 2u];
    }
}

void pack_components_to_aos(
    const std::vector<double> &x,
    const std::vector<double> &y,
    const std::vector<double> &z,
    std::vector<double> &aos)
{
    const size_t n = x.size();
    aos.resize(n * 3u);
    for (size_t i = 0; i < n; ++i) {
        aos[i * 3u + 0u] = x[i];
        aos[i * 3u + 1u] = y[i];
        aos[i * 3u + 2u] = z[i];
    }
}

bool validate_p2_magnetization_input(
    const Context &ctx, const std::vector<double> &m_xyz, std::string &error)
{
    const size_t count = ctx.mesh.magnetization_dof_count();
    if (ctx.mesh.magnetization_edge_dofs == 0u || ctx.mesh.magnetic_node_mask.size() != count ||
        m_xyz.size() != 3u * count) {
        error = "P2 magnetization requires a complete V+E state and magnetic mask";
        return false;
    }
    constexpr double unit_tolerance = 1.e-8;
    for (size_t i = 0; i < count; ++i) {
        const double x = m_xyz[3u*i], y = m_xyz[3u*i + 1u], z = m_xyz[3u*i + 2u];
        if (ctx.mesh.magnetic_node_mask[i]) {
            const double norm = std::sqrt(x*x + y*y + z*z);
            if (std::isfinite(norm) && std::abs(norm - 1.) <= unit_tolerance) continue;
        } else if (x == 0. && y == 0. && z == 0.) {
            continue;
        }
        error = "P2 magnetization requires a unit vector on magnetic controls and zero in air" +
            magnetization_node_context(ctx, i, count, x, y, z);
        return false;
    }
    return true;
}

bool normalize_active_magnetization_aos(
    const Context &ctx,
    std::vector<double> &m_xyz,
    std::string &error)
{
    const size_t nodes = static_cast<size_t>(ctx.mesh.magnetization_dof_count());
    const size_t expected_len = nodes * 3u;
    if (m_xyz.size() != expected_len) {
        error = "magnetization normalization length mismatch";
        return false;
    }
    if (!ctx.mesh.magnetic_node_mask.empty() &&
        ctx.mesh.magnetic_node_mask.size() != nodes) {
        error = "magnetization normalization magnetic-node mask size mismatch";
        return false;
    }

    for (size_t node = 0; node < nodes; ++node) {
        const size_t base = node * 3u;
        const bool active = ctx.mesh.magnetic_node_mask.empty() ||
            ctx.mesh.magnetic_node_mask[node] != 0u;
        if (!active) {
            if (!ctx.mesh.geometry_edges.empty()) {
                // Inactive air is still present in the full state layout.
                m_xyz[base] = m_xyz[base + 1u] = m_xyz[base + 2u] = 0.;
            }
            continue;
        }
        const double x = m_xyz[base + 0u];
        const double y = m_xyz[base + 1u];
        const double z = m_xyz[base + 2u];
        if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z)) {
            error = "magnetization normalization encountered non-finite values" +
                magnetization_node_context(ctx, node, nodes, x, y, z);
            return false;
        }
        if (ctx.llb.enabled) {
            continue;
        }
        if (ctx.material_fields.allow_zero_ms) {
            const double ms_i = scalar_field_value(
                ctx.material_fields.Ms_field,
                node,
                ctx.material_fields.material.saturation_magnetisation);
            if (!(ms_i > 0.0)) {
                continue;
            }
        }
        const double norm = vector_norm3(x, y, z);
        if (!(norm >= std::numeric_limits<double>::min()) || !std::isfinite(norm)) {
            error = "active magnetic node has zero, subnormal, or invalid magnetization norm" +
                magnetization_node_context(ctx, node, nodes, x, y, z);
            return false;
        }
        const double unit_roundoff_budget =
            8.0 * std::numeric_limits<double>::epsilon();
        if (std::abs(norm - 1.0) <= unit_roundoff_budget) {
            continue;
        }
        const double inv = 1.0 / norm;
        m_xyz[base + 0u] = x * inv;
        m_xyz[base + 1u] = y * inv;
        m_xyz[base + 2u] = z * inv;
    }
    return true;
}

bool project_static_periodic_aos_checked(
    const Context &ctx,
    std::vector<double> &field_xyz,
    std::string &error)
{
    AosVectorFieldView view;
    if (!bind_local_node_aos_vector_field(ctx, field_xyz, view, error)) {
        ++ctx.representation_audit.counters.invalid_space_assertion_count;
        return false;
    }
    if (view.periodic_map_revision == 0) {
        return true;
    }
    auto &audit = ctx.representation_audit.counters;
    ++audit.representation_copy_count;
    const bool in_hot_loop = ctx.transfer_audit.audit.hot_loop_depth > 0;
    if (in_hot_loop) {
        ++audit.hot_loop_representation_copy_count;
    }
    for (size_t node = 0; node < view.node_count; ++node) {
        const uint32_t reduced = ctx.mesh.periodic_reduced_node[node];
        const uint32_t representative =
            ctx.mesh.periodic_representative_nodes[static_cast<size_t>(reduced)];
        if (representative == node) {
            continue;
        }
        const size_t dst = node * 3u;
        const size_t src = static_cast<size_t>(representative) * 3u;
        view.data[dst + 0u] = view.data[src + 0u];
        view.data[dst + 1u] = view.data[src + 1u];
        view.data[dst + 2u] = view.data[src + 2u];
        constexpr uint64_t vector_copy_bytes = 2u * 3u * sizeof(double);
        audit.gather_scatter_bytes += vector_copy_bytes;
        if (in_hot_loop) {
            audit.hot_loop_gather_scatter_bytes += vector_copy_bytes;
        }
    }
    return true;
}

RepresentationAuditCounters representation_audit_snapshot(const Context &ctx)
{
    return ctx.representation_audit.counters;
}

} // namespace fullmag::fem
