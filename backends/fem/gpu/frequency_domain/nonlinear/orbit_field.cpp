#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_material_fields.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/orbit_field.cuh"
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/cuda/runtime/gpu_state_runtime.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <exception>
#include <limits>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem::nonlinear::gpu {
namespace {
constexpr double kMu0 = 1.2566370614359172953850573533118e-6;

const std::vector<std::size_t> &empty_indices() noexcept
{
    static const std::vector<std::size_t> value;
    return value;
}
const std::vector<double> &empty_doubles() noexcept
{
    static const std::vector<double> value;
    return value;
}

bool finite_values(const double *data, std::size_t count)
{
    return data != nullptr && std::all_of(data, data + count, [](double x) { return std::isfinite(x); });
}

bool checked_mesh_extent(std::size_t nodes, std::size_t &values)
{
    if (nodes == 0u || nodes > std::numeric_limits<std::uint32_t>::max() ||
        nodes > std::numeric_limits<std::size_t>::max() / 3u) {
        return false;
    }
    values = nodes * 3u;
    return true;
}

} // namespace

struct OrbitField::Impl {
    enum class Mode { conservative, driven };

    Context *context = nullptr;
    Workspace *workspace = nullptr;
    OrbitFieldView view{};
    bool prepared = false;
    bool autonomous_prepared = false;
    bool periodic_cell = false;
    bool periodic_bloch_ready = false;
    double autonomous_reference_current = 0.0;
    std::array<double, 3> prepared_q{};

    std::vector<std::size_t> magnetic_nodes;
    std::vector<std::size_t> orbit_nodes;
    std::vector<std::size_t> orbit_spin_index_by_node;
    std::vector<double> weights;
    std::vector<double> alpha_by_spin;
    std::vector<double> reference_full;

    Buffer<std::uint32_t> spin_to_node_buffer;
    Buffer<std::uint32_t> node_to_spin_buffer;
    Buffer<double> spin_weights_buffer;
    Buffer<double> inverse_exchange_ms_mass_buffer;
    Buffer<double> reference_compact_buffer;
    Buffer<double> reference_full_buffer;

    Impl(Context &ctx, Workspace &ws) : context(&ctx), workspace(&ws) {}

    void reset() noexcept
    {
        prepared = false;
        autonomous_prepared = false;
        periodic_cell = false;
        periodic_bloch_ready = false;
        autonomous_reference_current = 0.0;
        prepared_q = {};
        view = {};
        magnetic_nodes.clear();
        orbit_nodes.clear();
        orbit_spin_index_by_node.clear();
        weights.clear();
        alpha_by_spin.clear();
        reference_full.clear();
        spin_to_node_buffer = Buffer<std::uint32_t>{};
        node_to_spin_buffer = Buffer<std::uint32_t>{};
        spin_weights_buffer = Buffer<double>{};
        inverse_exchange_ms_mass_buffer = Buffer<double>{};
        reference_compact_buffer = Buffer<double>{};
        reference_full_buffer = Buffer<double>{};
    }

    bool validate_and_bind(Mode mode, std::string &error)
    {
        reset();
        auto &ctx = *context;
        auto &gpu = ctx.gpu_state.device;
        std::size_t full_values = 0u;
        if (!ctx.mfem_context.ready || !mfem_device_requests_gpu(ctx) ||
            ctx.mfem_context.selected_device_index < 0 ||
            ctx.mfem_context.selected_device_index != workspace->stats().device_ordinal ||
            ctx.base_plan.fe_order != 1u || ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE) {
            error = "FEM GPU orbit requires an initialized selected-device P1 FP64 GPU context";
            return false;
        }
        if (!checked_mesh_extent(static_cast<std::size_t>(ctx.mesh.n_nodes), full_values) ||
            ctx.mesh.magnetic_node_mask.size() != static_cast<std::size_t>(ctx.mesh.n_nodes) ||
            ctx.state.m_xyz.size() != full_values) {
            error = "FEM GPU orbit requires consistent P1 mesh, magnetic mask, and magnetization extents";
            return false;
        }
        if (!ctx.base_plan.precession_enabled ||
            !std::isfinite(ctx.material_fields.material.gyromagnetic_ratio) ||
            ctx.material_fields.material.gyromagnetic_ratio <= 0.0) {
            error = "FEM GPU orbit requires precession and a positive finite gyromagnetic ratio";
            return false;
        }
        const auto &material = ctx.material_fields.material;
        const auto valid_node_field = [nodes = static_cast<std::size_t>(ctx.mesh.n_nodes)](
                                          const std::vector<double> &field) {
            return field.empty() ||
                (field.size() == nodes &&
                 std::all_of(field.begin(), field.end(), [](double x) { return std::isfinite(x); }));
        };
        if (!std::isfinite(material.saturation_magnetisation) || material.saturation_magnetisation <= 0.0 ||
            !valid_node_field(ctx.material_fields.Ms_field) ||
            !valid_node_field(ctx.material_fields.A_field) ||
            !valid_node_field(ctx.material_fields.alpha_field) ||
            !valid_node_field(ctx.material_fields.Ku_field) ||
            !valid_node_field(ctx.material_fields.Ku2_field) ||
            !valid_node_field(ctx.material_fields.Kc1_field) ||
            !valid_node_field(ctx.material_fields.Kc2_field) ||
            !valid_node_field(ctx.material_fields.Kc3_field)) {
            error = "FEM GPU orbit requires finite scalar and node-wise P1 material fields with exact mesh extents";
            return false;
        }
        if (mode == Mode::conservative) {
            if (!std::isfinite(material.damping) || material.damping != 0.0 ||
                std::any_of(ctx.material_fields.alpha_field.begin(), ctx.material_fields.alpha_field.end(),
                            [](double x) { return !std::isfinite(x) || x != 0.0; })) {
                error = "Conservative FEM GPU orbit requires zero Gilbert damping at every magnetic node";
                return false;
            }
        } else {
            if (!std::isfinite(material.damping) || material.damping < 0.0 ||
                (!ctx.material_fields.alpha_field.empty() &&
                 ctx.material_fields.alpha_field.size() != static_cast<std::size_t>(ctx.mesh.n_nodes)) ||
                std::any_of(ctx.material_fields.alpha_field.begin(), ctx.material_fields.alpha_field.end(),
                            [](double x) { return !std::isfinite(x) || x < 0.0; })) {
                error = "Driven FEM GPU orbit requires finite non-negative nodal Gilbert damping";
                return false;
            }
        }
        const auto drive_extent = static_cast<std::size_t>(ctx.mesh.n_nodes) * 3u;
        const bool materialized_drive_is_invalid = ctx.zeeman.h_drive_materialized &&
            (ctx.zeeman.h_drive_xyz.size() != drive_extent ||
             !finite_values(ctx.zeeman.h_drive_xyz.data(), ctx.zeeman.h_drive_xyz.size()));
        const bool materialized_drive_is_nonzero = ctx.zeeman.h_drive_materialized &&
            std::any_of(ctx.zeeman.h_drive_xyz.begin(), ctx.zeeman.h_drive_xyz.end(),
                        [](double x) { return x != 0.0; });
        if (!ctx.zeeman.regional_drives.empty() || materialized_drive_is_invalid ||
            materialized_drive_is_nonzero ||
            ctx.stt.zhang_li_enabled || ctx.stt.slonczewski_enabled || ctx.sot.enabled ||
            ctx.thermal_brown.temperature != 0.0 || ctx.oersted.has_cylinder ||
            ctx.oersted.has_explicit_field || ctx.oersted.has_scaled_basis_field ||
            ctx.oersted.has_stage_callback || ctx.stage_transport.has_stage_callback ||
            ctx.tunnel_transport.enabled || ctx.tier2_spin_transport.enabled ||
            ctx.magnetoelastic.enabled ||
            (ctx.cpu_mechanics != nullptr && ctx.cpu_mechanics->active) || gpu_mechanics_is_active(ctx) ||
            ctx.interlayer_exchange.enabled || ctx.exchange_bias.enabled ||
            ctx.interfacial_anisotropy.enabled || ctx.dmi.interfacial_enabled ||
            ctx.dmi.rotated_interfacial_enabled || ctx.dmi.bulk_enabled) {
            error = "FEM GPU orbit supports only static Zeeman, exchange, and local uniaxial/cubic anisotropy fields";
            return false;
        }
        if (ctx.demag.enabled) {
            error = "FEM GPU orbit demagnetization requires the P2 Poisson orbit operator, which is not prepared for this context";
            return false;
        }
        if (ctx.frozen_spins.enabled() || !ctx.mesh.periodic_node_pairs.empty()) {
            error = "FEM GPU orbit constraints for frozen or periodic nodes are unavailable in the finite 2A operator";
            return false;
        }
        if (!ctx.material_fields.Ms_element_field.empty() &&
            (ctx.anisotropy.uniaxial_enabled || ctx.anisotropy.cubic_enabled)) {
            error = "FEM GPU local anisotropy requires nodal or scalar Ms, not elementwise Ms";
            return false;
        }
        if (!finite_values(ctx.state.m_xyz.data(), ctx.state.m_xyz.size()) ||
            (ctx.zeeman.has_external_field &&
             !std::all_of(ctx.zeeman.external_field_am.begin(), ctx.zeeman.external_field_am.end(),
                          [](double x) { return std::isfinite(x); }))) {
            error = "FEM GPU orbit reference magnetization or static field is non-finite";
            return false;
        }

        const auto nodes = static_cast<std::size_t>(ctx.mesh.n_nodes);
        magnetic_nodes.clear();
        orbit_nodes.clear();
        orbit_spin_index_by_node.assign(nodes, std::numeric_limits<std::size_t>::max());
        std::vector<std::uint32_t> spin_to_node;
        std::vector<std::uint32_t> node_to_spin(nodes, UINT32_MAX);
        for (std::size_t node = 0u; node < nodes; ++node) {
            if (ctx.mesh.magnetic_node_mask[node] == 0u) continue;
            if (spin_to_node.size() >= std::numeric_limits<std::uint32_t>::max()) {
                error = "FEM GPU orbit magnetic spin count exceeds the supported 32-bit device map";
                return false;
            }
            const auto spin = spin_to_node.size();
            magnetic_nodes.push_back(node);
            orbit_nodes.push_back(node);
            orbit_spin_index_by_node[node] = spin;
            spin_to_node.push_back(static_cast<std::uint32_t>(node));
            node_to_spin[node] = static_cast<std::uint32_t>(spin);
        }
        if (spin_to_node.empty()) {
            error = "FEM GPU orbit requires at least one active magnetic P1 node";
            return false;
        }

        std::vector<double> nodal_ms_mass;
        if (!compute_ms_weighted_nodal_mass(ctx, nodal_ms_mass, error) ||
            nodal_ms_mass.size() != nodes) {
            if (error.empty()) error = "FEM GPU orbit could not assemble positive P1 Ms-weighted nodal masses";
            return false;
        }
        std::vector<double> inverse_exchange_ms_mass(nodes, 0.0);
        if (ctx.exchange.enabled) {
            const bool has_elementwise_ms = !ctx.material_fields.Ms_element_field.empty();
            const auto &volume_mass = ctx.integration_weights.mfem_lumped_mass;
            if (!has_elementwise_ms && volume_mass.size() != nodes) {
                error = "FEM GPU exchange requires the MFEM P1 lumped-volume mass matching the mesh";
                return false;
            }
            for (std::size_t node = 0u; node < nodes; ++node) {
                if (ctx.mesh.magnetic_node_mask[node] == 0u) continue;
                double row_mass = nodal_ms_mass[node];
                if (!has_elementwise_ms) {
                    const double ms = ctx.material_fields.Ms_field.empty()
                        ? material.saturation_magnetisation
                        : ctx.material_fields.Ms_field[node];
                    row_mass = ms * volume_mass[node];
                }
                if (!std::isfinite(row_mass) || row_mass <= 0.0 ||
                    !std::isfinite(1.0 / row_mass)) {
                    error = "FEM GPU exchange requires a positive finite CPU-equivalent Ms lumped row mass";
                    return false;
                }
                inverse_exchange_ms_mass[node] = 1.0 / row_mass;
            }
        }
        weights.clear();
        alpha_by_spin.clear();
        weights.reserve(spin_to_node.size());
        alpha_by_spin.reserve(spin_to_node.size());
        reference_full = ctx.state.m_xyz;
        std::vector<double> reference_compact(3u * spin_to_node.size());
        for (std::size_t spin = 0u; spin < spin_to_node.size(); ++spin) {
            const auto node = static_cast<std::size_t>(spin_to_node[spin]);
            const double mass = nodal_ms_mass[node];
            const double weight = kMu0 * mass / material.gyromagnetic_ratio;
            if (!std::isfinite(mass) || mass <= 0.0 || !std::isfinite(weight) || weight <= 0.0) {
                error = "FEM GPU orbit requires a positive finite Ms-weighted mass at every active node";
                return false;
            }
            weights.push_back(weight);
            const double alpha = ctx.material_fields.alpha_field.empty()
                ? material.damping : ctx.material_fields.alpha_field[node];
            alpha_by_spin.push_back(alpha);
            std::copy_n(reference_full.data() + 3u * node, 3u, reference_compact.data() + 3u * spin);
        }

        if (gpu.mesh_regions.node_count != ctx.mesh.n_nodes ||
            gpu.mesh_regions.magnetic_node_mask == nullptr) {
            error = "FEM GPU orbit requires an uploaded device magnetic-node mask";
            return false;
        }
        if (ctx.exchange.enabled) {
            if (ctx.exchange.mfem.use_consistent_mass || !ctx.gpu_state.legacy_exchange.legacy_sparse_metadata_ready ||
                !ctx.gpu_state.legacy_exchange.lumped_mass_ready || !gpu.legacy_exchange.uploaded ||
                gpu.legacy_exchange.rows != ctx.mesh.n_nodes || gpu.legacy_exchange.cols != ctx.mesh.n_nodes ||
                gpu.legacy_exchange.csr_row_offsets == nullptr || gpu.legacy_exchange.csr_col_indices == nullptr ||
                gpu.legacy_exchange.csr_values == nullptr || gpu.materials.ms == nullptr ||
                gpu.materials.node_count != ctx.mesh.n_nodes) {
                error = "FEM GPU nonlinear orbit requires the uploaded lumped-mass CSR exchange operator and device Ms";
                return false;
            }
        }
        if (gpu.materials.ms == nullptr || gpu.materials.alpha == nullptr ||
            gpu.materials.node_count != ctx.mesh.n_nodes) {
            error = "FEM GPU orbit requires device-resident Ms and Gilbert damping";
            return false;
        }
        if (ctx.anisotropy.uniaxial_enabled &&
            (gpu.materials.ku == nullptr || gpu.materials.ku2 == nullptr ||
             gpu.materials.anisotropy_axis_x == nullptr || gpu.materials.anisotropy_axis_y == nullptr ||
             gpu.materials.anisotropy_axis_z == nullptr)) {
            error = "FEM GPU uniaxial anisotropy requires device Ku, Ku2, and easy-axis arrays";
            return false;
        }
        if (ctx.anisotropy.cubic_enabled &&
            (gpu.materials.kc1 == nullptr || gpu.materials.kc2 == nullptr || gpu.materials.kc3 == nullptr)) {
            error = "FEM GPU cubic anisotropy requires device Kc1/Kc2/Kc3 arrays";
            return false;
        }
        if (ctx.zeeman.has_external_field && !finite_values(ctx.zeeman.external_field_am.data(), 3u)) {
            error = "FEM GPU static Zeeman field is non-finite";
            return false;
        }

        auto &ws = *workspace;
        spin_to_node_buffer = Buffer<std::uint32_t>(ws, spin_to_node.size());
        node_to_spin_buffer = Buffer<std::uint32_t>(ws, node_to_spin.size());
        spin_weights_buffer = Buffer<double>(ws, weights.size());
        if (ctx.exchange.enabled) {
            inverse_exchange_ms_mass_buffer = Buffer<double>(ws, inverse_exchange_ms_mass.size());
        }
        reference_compact_buffer = Buffer<double>(ws, reference_compact.size());
        reference_full_buffer = Buffer<double>(ws, reference_full.size());
        spin_to_node_buffer.upload(spin_to_node.data(), spin_to_node.size());
        node_to_spin_buffer.upload(node_to_spin.data(), node_to_spin.size());
        spin_weights_buffer.upload(weights.data(), weights.size());
        if (ctx.exchange.enabled) {
            inverse_exchange_ms_mass_buffer.upload(
                inverse_exchange_ms_mass.data(), inverse_exchange_ms_mass.size());
        }
        reference_compact_buffer.upload(reference_compact.data(), reference_compact.size());
        reference_full_buffer.upload(reference_full.data(), reference_full.size());

        view = {};
        view.full_node_count = nodes;
        view.spin_count = spin_to_node.size();
        view.spin_to_node = spin_to_node_buffer.data();
        view.node_to_spin = node_to_spin_buffer.data();
        view.magnetic_node_mask = gpu.mesh_regions.magnetic_node_mask;
        view.exchange = {
            gpu.legacy_exchange.rows,
            gpu.legacy_exchange.nnz,
            gpu.legacy_exchange.csr_row_offsets,
            gpu.legacy_exchange.csr_col_indices,
            gpu.legacy_exchange.csr_values,
        };
        view.inverse_exchange_ms_mass = inverse_exchange_ms_mass_buffer.data();
        view.saturation_magnetisation = gpu.materials.ms;
        view.gilbert_damping = gpu.materials.alpha;
        view.spin_weights_j_s = spin_weights_buffer.data();
        view.reference_m_xyz = reference_compact_buffer.data();
        view.reference_full_m_xyz = reference_full_buffer.data();
        view.uniaxial_ku = gpu.materials.ku;
        view.uniaxial_ku2 = gpu.materials.ku2;
        view.uniaxial_axis_x = gpu.materials.anisotropy_axis_x;
        view.uniaxial_axis_y = gpu.materials.anisotropy_axis_y;
        view.uniaxial_axis_z = gpu.materials.anisotropy_axis_z;
        view.cubic_kc1 = gpu.materials.kc1;
        view.cubic_kc2 = gpu.materials.kc2;
        view.cubic_kc3 = gpu.materials.kc3;
        view.gamma0_m_per_a_s = material.gyromagnetic_ratio;
        view.uniform_ms_a_per_m = material.saturation_magnetisation;
        view.uniform_alpha = material.damping;
        view.uniform_ku_j_per_m3 = ctx.anisotropy.uniaxial_Ku;
        view.uniform_ku2_j_per_m3 = ctx.anisotropy.uniaxial_Ku2;
        view.uniform_kc1_j_per_m3 = ctx.anisotropy.cubic_Kc1;
        view.uniform_kc2_j_per_m3 = ctx.anisotropy.cubic_Kc2;
        view.uniform_kc3_j_per_m3 = ctx.anisotropy.cubic_Kc3;
        if (ctx.zeeman.has_external_field) {
            std::copy(ctx.zeeman.external_field_am.begin(), ctx.zeeman.external_field_am.end(), view.external_h_xyz_a_per_m);
        }
        std::copy(ctx.anisotropy.uniaxial_axis.begin(), ctx.anisotropy.uniaxial_axis.end(), view.uniaxial_axis);
        std::copy(ctx.anisotropy.cubic_axis1.begin(), ctx.anisotropy.cubic_axis1.end(), view.cubic_axis1);
        std::copy(ctx.anisotropy.cubic_axis2.begin(), ctx.anisotropy.cubic_axis2.end(), view.cubic_axis2);
        if (ctx.exchange.enabled) view.flags |= orbit_field_exchange;
        if (ctx.anisotropy.uniaxial_enabled) view.flags |= orbit_field_uniaxial;
        if (ctx.anisotropy.cubic_enabled) view.flags |= orbit_field_cubic;
        prepared = true;
        periodic_cell = false;
        return true;
    }
};

OrbitField::OrbitField(Context &context, Workspace &workspace)
    : impl_(new Impl(context, workspace)) {}
OrbitField::~OrbitField() { delete impl_; }
OrbitField::OrbitField(OrbitField &&other) noexcept : impl_(std::exchange(other.impl_, nullptr)) {}
OrbitField &OrbitField::operator=(OrbitField &&other) noexcept
{
    if (this != &other) {
        delete impl_;
        impl_ = std::exchange(other.impl_, nullptr);
    }
    return *this;
}

bool OrbitField::prepare(std::string &error)
{
    if (impl_ == nullptr) { error = "FEM GPU orbit field is moved from"; return false; }
    try { return impl_->validate_and_bind(Impl::Mode::conservative, error); }
    catch (const std::exception &e) { impl_->reset(); error = e.what(); return false; }
}
bool OrbitField::prepare_driven(std::string &error)
{
    if (impl_ == nullptr) { error = "FEM GPU orbit field is moved from"; return false; }
    try { return impl_->validate_and_bind(Impl::Mode::driven, error); }
    catch (const std::exception &e) { impl_->reset(); error = e.what(); return false; }
}
bool OrbitField::prepare_autonomous(std::string &error)
{
    if (impl_ == nullptr) { error = "FEM GPU orbit field is moved from"; return false; }
    impl_->reset();
    error = "FEM GPU autonomous CPP/SOT torque binding is not available";
    return false;
}
bool OrbitField::prepare_periodic_cell_bloch(const double q[3], std::string &error)
{
    if (impl_ == nullptr || q == nullptr || !finite_values(q, 3u)) {
        error = "FEM GPU periodic-cell Bloch preparation received an invalid Q vector";
        return false;
    }
    impl_->reset();
    error = "FEM GPU periodic-cell complex M_Q/K_Q and P2 Poisson operators are not prepared";
    return false;
}

std::size_t OrbitField::spin_count() const noexcept { return impl_ != nullptr ? impl_->orbit_nodes.size() : 0u; }
const std::vector<std::size_t> &OrbitField::magnetic_nodes() const noexcept { return impl_ != nullptr ? impl_->magnetic_nodes : empty_indices(); }
const std::vector<std::size_t> &OrbitField::orbit_nodes() const noexcept { return impl_ != nullptr ? impl_->orbit_nodes : empty_indices(); }
const std::vector<std::size_t> &OrbitField::orbit_spin_index_by_node() const noexcept { return impl_ != nullptr ? impl_->orbit_spin_index_by_node : empty_indices(); }
const std::vector<double> &OrbitField::spin_weights_j_s() const noexcept { return impl_ != nullptr ? impl_->weights : empty_doubles(); }
const std::vector<double> &OrbitField::alpha_by_spin() const noexcept { return impl_ != nullptr ? impl_->alpha_by_spin : empty_doubles(); }
const std::vector<double> &OrbitField::reference_m_xyz() const noexcept { return impl_ != nullptr ? impl_->reference_full : empty_doubles(); }
bool OrbitField::has_periodic_cell() const noexcept { return impl_ != nullptr && impl_->periodic_cell; }
bool OrbitField::uses_periodic_bloch_demag() const noexcept { return impl_ != nullptr && impl_->periodic_bloch_ready; }
double OrbitField::autonomous_reference_current_a_per_m2() const noexcept { return impl_ != nullptr ? impl_->autonomous_reference_current : 0.0; }
const double *OrbitField::spin_weights_j_s_device() const noexcept { return impl_ != nullptr && impl_->prepared ? impl_->view.spin_weights_j_s : nullptr; }
const double *OrbitField::reference_m_xyz_device() const noexcept { return impl_ != nullptr && impl_->prepared ? impl_->view.reference_m_xyz : nullptr; }
OrbitFieldView OrbitField::device_view() const noexcept { return impl_ != nullptr ? impl_->view : OrbitFieldView{}; }
Workspace &OrbitField::workspace()
{
    if (impl_ == nullptr || impl_->workspace == nullptr) {
        throw std::runtime_error("FEM GPU orbit field workspace requested from a moved-from object");
    }
    return *impl_->workspace;
}

void OrbitField::evaluate_batch(
    const double *m, std::size_t phases, double *h, double *tau, double current)
{
    if (impl_ == nullptr || !impl_->prepared || m == nullptr || h == nullptr || phases == 0u ||
        !std::isfinite(current)) {
        throw std::runtime_error("FEM GPU orbit field batch received invalid or unprepared inputs");
    }
    try {
        (void)checked_product(checked_product(phases, impl_->view.spin_count), 3u);
        orbit_field_launch_batch(impl_->view, m, phases, h, tau, current, *impl_->workspace);
    } catch (...) {
        impl_->workspace->synchronize_noexcept();
        throw;
    }
}

void OrbitField::evaluate_jvp_batch(
    const double *m, const double *dm, std::size_t phases, std::size_t directions,
    double *dh, double *dtau, double current)
{
    if (impl_ == nullptr || !impl_->prepared || m == nullptr || dm == nullptr || dh == nullptr ||
        phases == 0u || directions == 0u || !std::isfinite(current)) {
        throw std::runtime_error("FEM GPU orbit field JVP received invalid or unprepared inputs");
    }
    try {
        (void)checked_product(checked_product(checked_product(phases, directions), impl_->view.spin_count), 3u);
        orbit_field_launch_jvp_batch(impl_->view, m, dm, phases, directions, dh, dtau, current, *impl_->workspace);
    } catch (...) {
        impl_->workspace->synchronize_noexcept();
        throw;
    }
}

void OrbitField::evaluate_periodic_cell_bloch_jvp_batch(
    const double *, const Complex64 *, std::size_t, std::size_t, Complex64 *)
{
    if (impl_ == nullptr || !impl_->periodic_bloch_ready) {
        throw std::runtime_error("FEM GPU periodic-cell Bloch JVP requires a prepared Q operator");
    }
    throw std::runtime_error("FEM GPU periodic-cell Bloch JVP kernel is not available");
}

} // namespace fullmag::fem::nonlinear::gpu
