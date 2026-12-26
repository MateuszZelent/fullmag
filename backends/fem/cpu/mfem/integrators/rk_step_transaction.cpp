#include "cpu/mfem/integrators/rk_step_transaction.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/demag_poisson_cache.hpp"
#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"
#include "gpu/cuda/demag_fem_bem/fem_bem.hpp"
#include "gpu/cuda/demag_poisson/demag_predictor.hpp"
#include "gpu/cuda/integrators/rk/rk_step_transaction_device.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <utility>
#include <vector>
#include <new>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <limits>

#if defined(__linux__) || defined(__APPLE__)
#include <sys/resource.h>
#endif

namespace fullmag::fem {
namespace {

thread_local Context *active_step_transaction_context = nullptr;

using SteadyClock = std::chrono::steady_clock;

uint64_t elapsed_wall_time_ns(SteadyClock::time_point start,
                              SteadyClock::time_point end)
{
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::nanoseconds>(end - start).count());
}

template <typename T>
uint64_t vector_payload_bytes(const std::vector<T> &values)
{
    constexpr uint64_t max_value = std::numeric_limits<uint64_t>::max();
    if (values.size() > max_value / sizeof(T)) {
        return max_value;
    }
    return static_cast<uint64_t>(values.size()) * sizeof(T);
}

void add_payload_bytes(uint64_t &total, uint64_t value)
{
    const uint64_t max_value = std::numeric_limits<uint64_t>::max();
    total = max_value - total < value ? max_value : total + value;
}

bool step_profile_enabled(const Context &ctx)
{
    const auto &timings = ctx.gpu_state.rk_phase_timings;
    if (timings.override_configured) {
        return timings.override_enabled;
    }
    const char *raw = std::getenv("FULLMAG_FEM_STEP_PROFILE");
    if (raw == nullptr || *raw == '\0') {
        return false;
    }
    return std::strcmp(raw, "1") == 0 ||
        std::strcmp(raw, "true") == 0 ||
        std::strcmp(raw, "TRUE") == 0 ||
        std::strcmp(raw, "on") == 0 ||
        std::strcmp(raw, "ON") == 0 ||
        std::strcmp(raw, "yes") == 0 ||
        std::strcmp(raw, "YES") == 0;
}

uint64_t process_peak_rss_bytes()
{
#if defined(__linux__) || defined(__APPLE__)
    rusage usage{};
    if (getrusage(RUSAGE_SELF, &usage) != 0 || usage.ru_maxrss < 0) {
        return 0;
    }
#if defined(__APPLE__)
    return static_cast<uint64_t>(usage.ru_maxrss);
#else
    constexpr uint64_t bytes_per_kibibyte = 1024;
    const auto peak_kibibytes = static_cast<uint64_t>(usage.ru_maxrss);
    return peak_kibibytes >
            std::numeric_limits<uint64_t>::max() / bytes_per_kibibyte
        ? std::numeric_limits<uint64_t>::max()
        : peak_kibibytes * bytes_per_kibibyte;
#endif
#else
    return 0;
#endif
}

#if FULLMAG_HAS_MFEM_STACK
void restore_vector(mfem::Vector *vector, const std::vector<double> &snapshot)
{
    if (vector == nullptr || snapshot.empty()) {
        return;
    }
    if (vector->Size() != static_cast<int>(snapshot.size())) {
        vector->SetSize(static_cast<int>(snapshot.size()));
    }
    std::copy(snapshot.begin(), snapshot.end(), vector->GetData());
}

void capture_vector_into(const mfem::Vector *vector, std::vector<double> &snapshot)
{
    if (vector == nullptr) {
        snapshot.clear();
        return;
    }
    snapshot.resize(static_cast<size_t>(vector->Size()));
    std::copy(vector->GetData(), vector->GetData() + vector->Size(), snapshot.begin());
}
#endif

struct PhaseTimingSnapshot {
    bool configured = false;
    bool enabled = false;
    uint64_t exchange_wall_time_ns = 0;
    uint64_t demag_assemble_wall_time_ns = 0;
    uint64_t demag_recover_wall_time_ns = 0;
    uint64_t demag_energy_wall_time_ns = 0;
    uint64_t rhs_wall_time_ns = 0;
    size_t exchange_used = 0;
    size_t demag_assemble_used = 0;
    size_t demag_recover_used = 0;
    size_t demag_energy_used = 0;
    size_t rhs_used = 0;
    uint64_t exchange_overflow_count = 0;
    uint64_t demag_assemble_overflow_count = 0;
    uint64_t demag_recover_overflow_count = 0;
    uint64_t demag_energy_overflow_count = 0;
    uint64_t rhs_overflow_count = 0;
};

#if FULLMAG_HAS_MFEM_STACK
struct PoissonStepStateSnapshot {
    int last_iterations = 0;
    double last_residual = 0.0;
    double last_residual_dual_norm = 0.0;
    uint64_t last_setup_wall_time_ns = 0;
    uint64_t last_solver_apply_wall_time_ns = 0;
    uint64_t step_assemble_wall_time_ns = 0;
    uint64_t step_solver_apply_wall_time_ns = 0;
    uint64_t step_recover_wall_time_ns = 0;
    uint64_t step_energy_wall_time_ns = 0;
    bool last_solver_setup_reused = false;
    uint32_t solves_current_step = 0;
    uint32_t linear_iterations_current_step = 0;
    uint32_t setup_count_current_step = 0;
    uint32_t fresh_zero_guess_count_current_step = 0;
    uint32_t event_wait_count_current_step = 0;
    uint32_t global_sync_count_current_step = 0;
    bool fresh_initial_guess_required = false;
};

PoissonStepStateSnapshot capture_poisson_step_state(
    const PoissonDemagRuntimeState &source)
{
    return {
        source.last_iterations,
        source.last_residual,
        source.last_residual_dual_norm,
        source.last_setup_wall_time_ns,
        source.last_solver_apply_wall_time_ns,
        source.step_assemble_wall_time_ns,
        source.step_solver_apply_wall_time_ns,
        source.step_recover_wall_time_ns,
        source.step_energy_wall_time_ns,
        source.last_solver_setup_reused,
        source.solves_current_step,
        source.linear_iterations_current_step,
        source.setup_count_current_step,
        source.fresh_zero_guess_count_current_step,
        source.event_wait_count_current_step,
        source.global_sync_count_current_step,
        source.fresh_initial_guess_required,
    };
}

void restore_poisson_step_state(
    PoissonDemagRuntimeState &target,
    const PoissonStepStateSnapshot &source)
{
    target.last_iterations = source.last_iterations;
    target.last_residual = source.last_residual;
    target.last_residual_dual_norm = source.last_residual_dual_norm;
    target.last_setup_wall_time_ns = source.last_setup_wall_time_ns;
    target.last_solver_apply_wall_time_ns = source.last_solver_apply_wall_time_ns;
    target.step_assemble_wall_time_ns = source.step_assemble_wall_time_ns;
    target.step_solver_apply_wall_time_ns = source.step_solver_apply_wall_time_ns;
    target.step_recover_wall_time_ns = source.step_recover_wall_time_ns;
    target.step_energy_wall_time_ns = source.step_energy_wall_time_ns;
    target.last_solver_setup_reused = source.last_solver_setup_reused;
    target.solves_current_step = source.solves_current_step;
    target.linear_iterations_current_step = source.linear_iterations_current_step;
    target.setup_count_current_step = source.setup_count_current_step;
    target.fresh_zero_guess_count_current_step =
        source.fresh_zero_guess_count_current_step;
    target.event_wait_count_current_step = source.event_wait_count_current_step;
    target.global_sync_count_current_step = source.global_sync_count_current_step;
    target.fresh_initial_guess_required = source.fresh_initial_guess_required;
}
#endif

PhaseTimingSnapshot capture_phase_timings(const GpuRkPhaseTimingRuntimeState &source)
{
    return {
        source.configured,
        source.enabled,
        source.exchange_wall_time_ns,
        source.demag_assemble_wall_time_ns,
        source.demag_recover_wall_time_ns,
        source.demag_energy_wall_time_ns,
        source.rhs_wall_time_ns,
        source.exchange_used,
        source.demag_assemble_used,
        source.demag_recover_used,
        source.demag_energy_used,
        source.rhs_used,
        source.exchange_overflow_count,
        source.demag_assemble_overflow_count,
        source.demag_recover_overflow_count,
        source.demag_energy_overflow_count,
        source.rhs_overflow_count,
    };
}

void restore_phase_timings(
    GpuRkPhaseTimingRuntimeState &target,
    const PhaseTimingSnapshot &source)
{
    target.configured = source.configured;
    target.enabled = source.enabled;
    target.exchange_wall_time_ns = source.exchange_wall_time_ns;
    target.demag_assemble_wall_time_ns = source.demag_assemble_wall_time_ns;
    target.demag_recover_wall_time_ns = source.demag_recover_wall_time_ns;
    target.demag_energy_wall_time_ns = source.demag_energy_wall_time_ns;
    target.rhs_wall_time_ns = source.rhs_wall_time_ns;
    target.exchange_used = source.exchange_used;
    target.demag_assemble_used = source.demag_assemble_used;
    target.demag_recover_used = source.demag_recover_used;
    target.demag_energy_used = source.demag_energy_used;
    target.rhs_used = source.rhs_used;
    target.exchange_overflow_count = source.exchange_overflow_count;
    target.demag_assemble_overflow_count = source.demag_assemble_overflow_count;
    target.demag_recover_overflow_count = source.demag_recover_overflow_count;
    target.demag_energy_overflow_count = source.demag_energy_overflow_count;
    target.rhs_overflow_count = source.rhs_overflow_count;
}

template <typename T>
uint64_t prepare_vector_capacity(std::vector<T> &target, const std::vector<T> &source)
{
    const uint64_t allocated = source.size() > target.capacity() ? 1u : 0u;
    target.resize(source.size());
    return allocated;
}

struct TunnelTransportSnapshot {
    bool enabled = false;
    bool interface_stt_enabled = false;
    bool vcma_bound = false;
    bool has_valid_solution = false;
    bool unit_potential_valid = false;
    bool breakdown_triggered = false;
    bool last_converged = false;
    bool circuit_enabled = false;
    bool oersted_enabled = false;
    bool circuit_has_snapshot = false;
    uint32_t last_newton_iterations = 0u;
    uint32_t last_linear_iterations = 0u;
    uint32_t oersted_lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z;
    uint64_t solve_count = 0u;
    uint64_t cache_hit_count = 0u;
    uint64_t breakdown_warning_count = 0u;
    double minus_terminal_potential_v = 0.0;
    double plus_terminal_potential_v = 0.0;
    double last_stage_time_s = 0.0;
    double current_a = 0.0;
    double terminal_current_a = 0.0;
    double mean_delta_phi_v = 0.0;
    double max_abs_delta_phi_v = 0.0;
    double resistance_ohm = 0.0;
    double breakdown_ratio = 0.0;
    double flux_balance_rel_error = 0.0;
    double unit_current_a = 0.0;
    double unit_terminal_current_a = 0.0;
    double unit_mean_delta_phi_v = 0.0;
    double unit_max_abs_delta_phi_v = 0.0;
    double unit_resistance_ohm = 0.0;
    double unit_flux_balance_rel_error = 0.0;
    std::string resolved_solver;
    bool stt_enabled = false;
    double stt_max_torque_per_s = 0.0;
    uint64_t barrier_voltage_view_revision = 0u;
    uint64_t barrier_voltage_view_facet_count = 0u;
    bool barrier_voltage_view_m_dependent_nonvariational = false;
    const double *barrier_voltage_view_device_delta_phi = nullptr;
    std::vector<double> potential_v;
    std::vector<double> unit_potential_v;
    std::vector<double> delta_phi_per_facet;
    std::vector<double> vcma_delta_phi_buffer;
    std::vector<double> refresh_ref_m;
    std::vector<double> stt_torque_g_xyz_per_s;
    std::vector<double> oersted_h_xyz;
    transport::MtjCircuitSnapshotData circuit_snapshot{};

    uint64_t prepare_like(const Context &ctx)
    {
        const auto &tt = ctx.tunnel_transport;
        if (!tt.enabled) {
            return 0u;
        }
        uint64_t allocations = 0u;
        allocations += prepare_vector_capacity(potential_v, tt.potential_v);
        allocations += prepare_vector_capacity(unit_potential_v, tt.unit_potential_v);
        allocations += prepare_vector_capacity(delta_phi_per_facet, tt.delta_phi_per_facet);
        allocations += prepare_vector_capacity(vcma_delta_phi_buffer, tt.vcma_delta_phi_buffer);
        allocations += prepare_vector_capacity(refresh_ref_m, tt.refresh_ref_m);
        allocations += prepare_vector_capacity(stt_torque_g_xyz_per_s, tt.stt.torque_g_xyz_per_s);
        allocations += prepare_vector_capacity(oersted_h_xyz, tt.oersted_h_xyz);
        return allocations;
    }

    void capture_from(const Context &ctx)
    {
        const auto &tt = ctx.tunnel_transport;
        enabled = tt.enabled;
        if (!enabled) {
            return;
        }
        interface_stt_enabled = tt.interface_stt_enabled;
        vcma_bound = tt.vcma_bound;
        has_valid_solution = tt.has_valid_solution;
        unit_potential_valid = tt.unit_potential_valid;
        breakdown_triggered = tt.breakdown_triggered;
        last_converged = tt.last_converged;
        circuit_enabled = tt.circuit_enabled;
        oersted_enabled = tt.oersted_enabled;
        oersted_lead_closure = tt.oersted_lead_closure;
        minus_terminal_potential_v = tt.minus_terminal_potential_v;
        plus_terminal_potential_v = tt.plus_terminal_potential_v;
        last_stage_time_s = tt.last_stage_time_s;
        last_newton_iterations = tt.last_newton_iterations;
        last_linear_iterations = tt.last_linear_iterations;
        solve_count = tt.solve_count;
        cache_hit_count = tt.cache_hit_count;
        breakdown_warning_count = tt.breakdown_warning_count;
        current_a = tt.current_a;
        terminal_current_a = tt.terminal_current_a;
        mean_delta_phi_v = tt.mean_delta_phi_v;
        max_abs_delta_phi_v = tt.max_abs_delta_phi_v;
        resistance_ohm = tt.resistance_ohm;
        breakdown_ratio = tt.breakdown_ratio;
        flux_balance_rel_error = tt.flux_balance_rel_error;
        unit_current_a = tt.unit_current_a;
        unit_terminal_current_a = tt.unit_terminal_current_a;
        unit_mean_delta_phi_v = tt.unit_mean_delta_phi_v;
        unit_max_abs_delta_phi_v = tt.unit_max_abs_delta_phi_v;
        unit_resistance_ohm = tt.unit_resistance_ohm;
        unit_flux_balance_rel_error = tt.unit_flux_balance_rel_error;
        resolved_solver = tt.resolved_solver;
        stt_enabled = tt.stt.enabled;
        stt_max_torque_per_s = tt.stt.max_torque_per_s;
        barrier_voltage_view_revision = ctx.interfacial_anisotropy.barrier_voltage_view.revision;
        barrier_voltage_view_facet_count =
            ctx.interfacial_anisotropy.barrier_voltage_view.facet_count;
        barrier_voltage_view_m_dependent_nonvariational =
            ctx.interfacial_anisotropy.barrier_voltage_view.m_dependent_nonvariational;
        barrier_voltage_view_device_delta_phi =
            ctx.interfacial_anisotropy.barrier_voltage_view.device_delta_phi;
        if (tt.gpu == nullptr) {
            potential_v.assign(tt.potential_v.begin(), tt.potential_v.end());
            unit_potential_v.assign(tt.unit_potential_v.begin(), tt.unit_potential_v.end());
            delta_phi_per_facet.assign(tt.delta_phi_per_facet.begin(), tt.delta_phi_per_facet.end());
            vcma_delta_phi_buffer.assign(
                tt.vcma_delta_phi_buffer.begin(), tt.vcma_delta_phi_buffer.end());
            refresh_ref_m.assign(tt.refresh_ref_m.begin(), tt.refresh_ref_m.end());
            stt_torque_g_xyz_per_s.assign(
                tt.stt.torque_g_xyz_per_s.begin(), tt.stt.torque_g_xyz_per_s.end());
            oersted_h_xyz.assign(tt.oersted_h_xyz.begin(), tt.oersted_h_xyz.end());
        }
        if (tt.gpu == nullptr && tt.circuit_enabled && tt.circuit != nullptr) {
            circuit_has_snapshot = true;
            circuit_snapshot = tt.circuit->capture_snapshot();
        } else {
            circuit_has_snapshot = false;
            circuit_snapshot.runtime_bytes.clear();
        }
    }

    void restore_into(Context &ctx) const
    {
        auto &tt = ctx.tunnel_transport;
        if (!enabled && !tt.enabled) {
            return;
        }
        tt.enabled = enabled;
        tt.interface_stt_enabled = interface_stt_enabled;
        tt.vcma_bound = vcma_bound;
        tt.has_valid_solution = has_valid_solution;
        tt.unit_potential_valid = unit_potential_valid;
        tt.breakdown_triggered = breakdown_triggered;
        tt.last_converged = last_converged;
        tt.circuit_enabled = circuit_enabled;
        tt.oersted_enabled = oersted_enabled;
        tt.oersted_lead_closure = oersted_lead_closure;
        tt.minus_terminal_potential_v = minus_terminal_potential_v;
        tt.plus_terminal_potential_v = plus_terminal_potential_v;
        tt.last_stage_time_s = last_stage_time_s;
        tt.last_newton_iterations = last_newton_iterations;
        tt.last_linear_iterations = last_linear_iterations;
        tt.solve_count = solve_count;
        tt.cache_hit_count = cache_hit_count;
        tt.breakdown_warning_count = breakdown_warning_count;
        tt.current_a = current_a;
        tt.terminal_current_a = terminal_current_a;
        tt.mean_delta_phi_v = mean_delta_phi_v;
        tt.max_abs_delta_phi_v = max_abs_delta_phi_v;
        tt.resistance_ohm = resistance_ohm;
        tt.breakdown_ratio = breakdown_ratio;
        tt.flux_balance_rel_error = flux_balance_rel_error;
        tt.unit_current_a = unit_current_a;
        tt.unit_terminal_current_a = unit_terminal_current_a;
        tt.unit_mean_delta_phi_v = unit_mean_delta_phi_v;
        tt.unit_max_abs_delta_phi_v = unit_max_abs_delta_phi_v;
        tt.unit_resistance_ohm = unit_resistance_ohm;
        tt.unit_flux_balance_rel_error = unit_flux_balance_rel_error;
        tt.resolved_solver = resolved_solver;
        tt.stt.enabled = stt_enabled;
        tt.stt.max_torque_per_s = stt_max_torque_per_s;
        if (tt.gpu == nullptr) {
            tt.potential_v.assign(potential_v.begin(), potential_v.end());
            tt.unit_potential_v.assign(unit_potential_v.begin(), unit_potential_v.end());
            tt.delta_phi_per_facet.assign(delta_phi_per_facet.begin(), delta_phi_per_facet.end());
            tt.vcma_delta_phi_buffer.assign(vcma_delta_phi_buffer.begin(), vcma_delta_phi_buffer.end());
            tt.refresh_ref_m.assign(refresh_ref_m.begin(), refresh_ref_m.end());
            tt.stt.torque_g_xyz_per_s.assign(
                stt_torque_g_xyz_per_s.begin(), stt_torque_g_xyz_per_s.end());
            tt.oersted_h_xyz.assign(oersted_h_xyz.begin(), oersted_h_xyz.end());
            if (circuit_has_snapshot && tt.circuit != nullptr) {
                tt.circuit->restore_snapshot(circuit_snapshot);
            }
        }
        if (tt.vcma_bound && ctx.interfacial_anisotropy.enabled) {
            ctx.interfacial_anisotropy.barrier_voltage_view.host_delta_phi =
                (tt.gpu == nullptr && !tt.vcma_delta_phi_buffer.empty())
                    ? tt.vcma_delta_phi_buffer.data()
                    : nullptr;
            ctx.interfacial_anisotropy.barrier_voltage_view.device_delta_phi =
                barrier_voltage_view_device_delta_phi;
            ctx.interfacial_anisotropy.barrier_voltage_view.facet_count =
                barrier_voltage_view_facet_count;
            ctx.interfacial_anisotropy.barrier_voltage_view.revision =
                barrier_voltage_view_revision;
            ctx.interfacial_anisotropy.barrier_voltage_view.m_dependent_nonvariational =
                barrier_voltage_view_m_dependent_nonvariational;
            ctx.interfacial_anisotropy.m_dependent_nonvariational =
                barrier_voltage_view_m_dependent_nonvariational;
        }
    }

    uint64_t payload_bytes() const
    {
        if (!enabled) {
            return 0u;
        }
        uint64_t bytes = 0u;
        add_payload_bytes(bytes, vector_payload_bytes(potential_v));
        add_payload_bytes(bytes, vector_payload_bytes(unit_potential_v));
        add_payload_bytes(bytes, vector_payload_bytes(delta_phi_per_facet));
        add_payload_bytes(bytes, vector_payload_bytes(vcma_delta_phi_buffer));
        add_payload_bytes(bytes, vector_payload_bytes(refresh_ref_m));
        add_payload_bytes(bytes, vector_payload_bytes(stt_torque_g_xyz_per_s));
        add_payload_bytes(bytes, vector_payload_bytes(oersted_h_xyz));
        add_payload_bytes(bytes, vector_payload_bytes(circuit_snapshot.runtime_bytes));
        return bytes;
    }
};

struct Tier2SpinTransportSnapshot {
    bool enabled = false;
    bool apply_torque_in_rk = true;
    bool has_valid_solution = false;
    bool last_converged = false;
    bool resolved_on_gpu = false;
    uint32_t execution_lane = FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE;
    uint32_t last_linear_iterations = 0u;
    uint64_t solve_count = 0u;
    double relative_residual = 0.0;
    double max_onsager_asymmetry = 0.0;
    double total_charge_current_a = 0.0;
    double max_torque_per_s = 0.0;
    double torque_balance_rel_error = 0.0;
    std::string resolved_solver;
    std::vector<double> potential_v;
    std::vector<double> mu_s_xyz;
    std::vector<double> torque_g_xyz_per_s;
    std::vector<fullmag_fem_tier2_interface_obs_v1> interface_obs;

    uint64_t prepare_like(const Context &ctx)
    {
        const auto &t2 = ctx.tier2_spin_transport;
        if (!t2.enabled) {
            return 0u;
        }
        uint64_t allocations = 0u;
        allocations += prepare_vector_capacity(potential_v, t2.potential_v);
        allocations += prepare_vector_capacity(mu_s_xyz, t2.mu_s_xyz);
        allocations += prepare_vector_capacity(torque_g_xyz_per_s, t2.torque_g_xyz_per_s);
        allocations += prepare_vector_capacity(interface_obs, t2.interface_obs);
        return allocations;
    }

    void capture_from(const Context &ctx)
    {
        const auto &t2 = ctx.tier2_spin_transport;
        enabled = t2.enabled;
        if (!enabled) {
            return;
        }
        apply_torque_in_rk = t2.apply_torque_in_rk;
        has_valid_solution = t2.has_valid_solution;
        last_converged = t2.last_converged;
        resolved_on_gpu = t2.resolved_on_gpu;
        execution_lane = t2.execution_lane;
        last_linear_iterations = t2.last_linear_iterations;
        solve_count = t2.solve_count;
        relative_residual = t2.relative_residual;
        max_onsager_asymmetry = t2.max_onsager_asymmetry;
        total_charge_current_a = t2.total_charge_current_a;
        max_torque_per_s = t2.max_torque_per_s;
        torque_balance_rel_error = t2.torque_balance_rel_error;
        resolved_solver = t2.resolved_solver;
        if (!t2.resolved_on_gpu) {
            potential_v.assign(t2.potential_v.begin(), t2.potential_v.end());
            mu_s_xyz.assign(t2.mu_s_xyz.begin(), t2.mu_s_xyz.end());
            torque_g_xyz_per_s.assign(t2.torque_g_xyz_per_s.begin(), t2.torque_g_xyz_per_s.end());
            interface_obs.assign(t2.interface_obs.begin(), t2.interface_obs.end());
        }
    }

    void restore_into(Context &ctx) const
    {
        auto &t2 = ctx.tier2_spin_transport;
        if (!enabled && !t2.enabled) {
            return;
        }
        t2.enabled = enabled;
        t2.apply_torque_in_rk = apply_torque_in_rk;
        t2.has_valid_solution = has_valid_solution;
        t2.last_converged = last_converged;
        t2.resolved_on_gpu = resolved_on_gpu;
        t2.execution_lane = execution_lane;
        t2.last_linear_iterations = last_linear_iterations;
        t2.solve_count = solve_count;
        t2.relative_residual = relative_residual;
        t2.max_onsager_asymmetry = max_onsager_asymmetry;
        t2.total_charge_current_a = total_charge_current_a;
        t2.max_torque_per_s = max_torque_per_s;
        t2.torque_balance_rel_error = torque_balance_rel_error;
        t2.resolved_solver = resolved_solver;
        if (!t2.resolved_on_gpu) {
            t2.potential_v.assign(potential_v.begin(), potential_v.end());
            t2.mu_s_xyz.assign(mu_s_xyz.begin(), mu_s_xyz.end());
            t2.torque_g_xyz_per_s.assign(torque_g_xyz_per_s.begin(), torque_g_xyz_per_s.end());
            t2.interface_obs.assign(interface_obs.begin(), interface_obs.end());
        }
    }

    uint64_t payload_bytes() const
    {
        if (!enabled) {
            return 0u;
        }
        uint64_t bytes = 0u;
        add_payload_bytes(bytes, vector_payload_bytes(potential_v));
        add_payload_bytes(bytes, vector_payload_bytes(mu_s_xyz));
        add_payload_bytes(bytes, vector_payload_bytes(torque_g_xyz_per_s));
        add_payload_bytes(bytes, vector_payload_bytes(interface_obs));
        return bytes;
    }
};

/*
 * CPU RK keeps published fields in one generation and evaluates the trial in
 * another.  Moving a generation across the transaction boundary is a vector
 * swap: no payload is copied and the rejected generation becomes reusable
 * storage for the next attempt.
 */
struct CpuPublishedFieldBuffers {
    bool hold_demag_cache = false;
    bool hold_static_oersted = false;
    std::vector<double> anisotropy_uniaxial;
    std::vector<double> anisotropy_cubic;
    std::vector<double> magnetoelastic;
    std::vector<double> exchange;
    std::vector<double> demag;
    std::vector<double> demag_visual;
    std::vector<double> demag_cached;
    std::vector<double> demag_cached_visual;
    std::vector<double> zeeman_drive;
    std::vector<double> dmi_interfacial;
    std::vector<double> dmi_bulk;
    std::vector<double> effective;
    std::vector<double> effective_visual;
    std::vector<double> oersted;
    std::vector<double> transport;
    std::vector<double> thermal_draw;
    std::vector<double> thermal_field;
    std::vector<double> mtj_iec;
    std::vector<double> mtj_eb;
    std::vector<double> mtj_ipma;

    uint64_t prepare_like(const Context &ctx)
    {
        uint64_t allocations = 0;
        const auto resize = [&allocations](auto &target, const auto &source) {
            if (source.size() > target.capacity()) {
                ++allocations;
            }
            target.resize(source.size());
        };
        resize(anisotropy_uniaxial, ctx.anisotropy.h_uniaxial_xyz);
        resize(anisotropy_cubic, ctx.anisotropy.h_cubic_xyz);
        resize(magnetoelastic, ctx.magnetoelastic.h_xyz);
        resize(exchange, ctx.exchange.h_xyz);
        resize(demag, ctx.demag.h_xyz);
        resize(demag_visual, ctx.demag.h_visual_xyz);
        resize(demag_cached, ctx.demag.cached_xyz);
        resize(demag_cached_visual, ctx.demag.cached_visual_xyz);
        resize(zeeman_drive, ctx.zeeman.h_drive_xyz);
        resize(dmi_interfacial, ctx.dmi.h_interfacial_xyz);
        resize(dmi_bulk, ctx.dmi.h_bulk_xyz);
        resize(effective, ctx.effective_field.h_xyz);
        resize(effective_visual, ctx.effective_field.h_visual_xyz);
        resize(oersted, ctx.oersted.h_xyz);
        resize(transport, ctx.stage_transport.torque_xyz_per_s);
        resize(thermal_draw, ctx.thermal_brown.xi_xyz);
        resize(thermal_field, ctx.thermal_brown.h_xyz);
        resize(mtj_iec, ctx.interlayer_exchange.h_xyz);
        resize(mtj_eb, ctx.exchange_bias.h_xyz);
        resize(mtj_ipma, ctx.interfacial_anisotropy.h_xyz);
        return allocations;
    }

    void swap_with(Context &ctx) noexcept
    {
        anisotropy_uniaxial.swap(ctx.anisotropy.h_uniaxial_xyz);
        anisotropy_cubic.swap(ctx.anisotropy.h_cubic_xyz);
        magnetoelastic.swap(ctx.magnetoelastic.h_xyz);
        exchange.swap(ctx.exchange.h_xyz);
        demag.swap(ctx.demag.h_xyz);
        demag_visual.swap(ctx.demag.h_visual_xyz);
        if (!hold_demag_cache) {
            demag_cached.swap(ctx.demag.cached_xyz);
            demag_cached_visual.swap(ctx.demag.cached_visual_xyz);
        }
        zeeman_drive.swap(ctx.zeeman.h_drive_xyz);
        dmi_interfacial.swap(ctx.dmi.h_interfacial_xyz);
        dmi_bulk.swap(ctx.dmi.h_bulk_xyz);
        effective.swap(ctx.effective_field.h_xyz);
        effective_visual.swap(ctx.effective_field.h_visual_xyz);
        if (!hold_static_oersted) oersted.swap(ctx.oersted.h_xyz);
        transport.swap(ctx.stage_transport.torque_xyz_per_s);
        thermal_draw.swap(ctx.thermal_brown.xi_xyz);
        thermal_field.swap(ctx.thermal_brown.h_xyz);
        mtj_iec.swap(ctx.interlayer_exchange.h_xyz);
        mtj_eb.swap(ctx.exchange_bias.h_xyz);
        mtj_ipma.swap(ctx.interfacial_anisotropy.h_xyz);
    }
};

struct CpuStepScalarSnapshot {
    FemBasePlanRuntimeState base_plan{};
    AdaptiveDtRuntimeState adaptive_dt{};
    StageCompletionRuntimeState stage_completion{};
    uint64_t step_count = 0;
    double current_time = 0.0;
    bool exchange_ready = false;
    bool demag_cache_valid = false;
    double demag_last_refresh_time = -1.0;
    double demag_cached_robin_boundary_energy = 0.0;
    double anisotropy_energy_joules = 0.0;
    double magnetoelastic_energy_joules = 0.0;
    double dmi_energy_joules = 0.0;
    double mtj_iec_energy_joules = 0.0;
    double mtj_iec_max_field_apm = 0.0;
    double mtj_eb_energy_joules = 0.0;
    double mtj_eb_max_field_apm = 0.0;
    double mtj_ipma_energy_joules = 0.0;
    double mtj_ipma_max_field_apm = 0.0;
    double zeeman_last_evaluation_time_s = 0.0;
    uint64_t zeeman_regional_drive_revision = 0;
    bool zeeman_materialized = false;
    uint64_t zeeman_materialized_revision = 0;
    double zeeman_materialized_origin = 0.0;
    bool oersted_materialized = false;
    double oersted_materialized_time = 0.0;
    double oersted_materialized_scale = 0.0;
    uint64_t oersted_stage_identity = 0;
    uint64_t oersted_stage_source_state_revision = 0;
    bool oersted_stage_attempt_active = false;
    uint64_t oersted_stage_attempt_target_step = 0;
    uint64_t oersted_stage_attempt_identity = 0;
    double oersted_stage_attempt_time_start_s = 0.0;
    double oersted_stage_attempt_dt_seconds = 0.0;
    uint64_t transport_stage_identity = 0;
    uint64_t transport_stage_source_state_revision = 0;
    bool transport_stage_attempt_active = false;
    uint64_t transport_stage_attempt_target_step = 0;
    uint64_t transport_stage_attempt_identity = 0;
    double transport_stage_attempt_time_start_s = 0.0;
    double transport_stage_attempt_dt_seconds = 0.0;
    double thermal_sigma = 0.0;
    double thermal_last_refresh_time = -1.0;
    double thermal_last_refresh_dt = -1.0;
    uint64_t thermal_accepted_interval_index = UINT64_MAX;
    bool thermal_raw_draw_valid = false;
};

} // namespace

struct RkStepTransaction::Impl {
    explicit Impl(Context &context)
        : ctx(context)
    {
    }

    void prepare_cpu_storage()
    {
        if (!cpu_storage_prepared) {
            cpu_storage_allocation_count += cpu_buffers.prepare_like(ctx);
            cpu_storage_allocation_count += tunnel_transport_snapshot.prepare_like(ctx);
            cpu_storage_allocation_count += tier2_spin_transport_snapshot.prepare_like(ctx);
            cpu_storage_prepared = true;
        }
    }

    void capture_cpu_host()
    {
        prepare_cpu_storage();
        cpu_scalars.base_plan = ctx.base_plan;
        cpu_scalars.adaptive_dt = ctx.adaptive_dt;
        cpu_scalars.stage_completion = ctx.stage_completion;
        cpu_scalars.step_count = ctx.state.step_count;
        cpu_scalars.current_time = ctx.state.current_time;
        cpu_scalars.exchange_ready = ctx.exchange.mfem.ready;
        cpu_scalars.demag_cache_valid = ctx.demag.cache_valid;
        cpu_scalars.demag_last_refresh_time = ctx.demag.last_refresh_time;
        cpu_scalars.demag_cached_robin_boundary_energy =
            ctx.demag.cached_robin_boundary_energy;
        cpu_scalars.anisotropy_energy_joules = ctx.anisotropy.energy_joules;
        cpu_scalars.magnetoelastic_energy_joules =
            ctx.magnetoelastic.energy_joules;
        cpu_scalars.dmi_energy_joules = ctx.dmi.energy_joules;
        cpu_scalars.mtj_iec_energy_joules = ctx.interlayer_exchange.energy_joules;
        cpu_scalars.mtj_iec_max_field_apm = ctx.interlayer_exchange.max_field_apm;
        cpu_scalars.mtj_eb_energy_joules = ctx.exchange_bias.energy_joules;
        cpu_scalars.mtj_eb_max_field_apm = ctx.exchange_bias.max_field_apm;
        cpu_scalars.mtj_ipma_energy_joules = ctx.interfacial_anisotropy.energy_joules;
        cpu_scalars.mtj_ipma_max_field_apm = ctx.interfacial_anisotropy.max_field_apm;
        cpu_scalars.zeeman_last_evaluation_time_s =
            ctx.zeeman.last_evaluation_time_s;
        cpu_scalars.zeeman_regional_drive_revision =
            ctx.zeeman.regional_drive_revision;
        cpu_scalars.zeeman_materialized = ctx.zeeman.h_drive_materialized;
        cpu_scalars.zeeman_materialized_revision = ctx.zeeman.last_materialized_revision;
        cpu_scalars.zeeman_materialized_origin = ctx.zeeman.last_materialized_stage_start_time_s;
        cpu_scalars.oersted_materialized = ctx.oersted.materialized_valid;
        cpu_scalars.oersted_materialized_time = ctx.oersted.materialized_time_s;
        cpu_scalars.oersted_materialized_scale = ctx.oersted.materialized_scale;
        cpu_scalars.oersted_stage_identity = ctx.oersted.stage_identity;
        cpu_scalars.oersted_stage_source_state_revision =
            ctx.oersted.stage_source_state_revision;
        cpu_scalars.oersted_stage_attempt_active =
            ctx.oersted.stage_attempt_active;
        cpu_scalars.oersted_stage_attempt_target_step =
            ctx.oersted.stage_attempt_target_step;
        cpu_scalars.oersted_stage_attempt_identity =
            ctx.oersted.stage_attempt_identity;
        cpu_scalars.oersted_stage_attempt_time_start_s =
            ctx.oersted.stage_attempt_time_start_s;
        cpu_scalars.oersted_stage_attempt_dt_seconds =
            ctx.oersted.stage_attempt_dt_seconds;
        cpu_scalars.transport_stage_identity = ctx.stage_transport.stage_identity;
        cpu_scalars.transport_stage_source_state_revision =
            ctx.stage_transport.stage_source_state_revision;
        cpu_scalars.transport_stage_attempt_active =
            ctx.stage_transport.stage_attempt_active;
        cpu_scalars.transport_stage_attempt_target_step =
            ctx.stage_transport.stage_attempt_target_step;
        cpu_scalars.transport_stage_attempt_identity =
            ctx.stage_transport.stage_attempt_identity;
        cpu_scalars.transport_stage_attempt_time_start_s =
            ctx.stage_transport.stage_attempt_time_start_s;
        cpu_scalars.transport_stage_attempt_dt_seconds =
            ctx.stage_transport.stage_attempt_dt_seconds;
        cpu_scalars.thermal_sigma = ctx.thermal_brown.sigma;
        cpu_scalars.thermal_last_refresh_time =
            ctx.thermal_brown.last_refresh_time;
        cpu_scalars.thermal_last_refresh_dt = ctx.thermal_brown.last_refresh_dt;
        cpu_scalars.thermal_accepted_interval_index =
            ctx.thermal_brown.accepted_interval_index;
        cpu_scalars.thermal_raw_draw_valid = ctx.thermal_brown.raw_draw_valid;
        // The held demag cache and a prescribed static Oersted field are
        // read-only throughout the trial. Other payloads are scratch after
        // the swap and must not inherit the published generation's validity.
        cpu_buffers.hold_demag_cache = !demag_poisson_should_refresh_field(ctx);
        cpu_buffers.hold_static_oersted = ctx.oersted.has_explicit_field &&
            !ctx.oersted.has_stage_callback && !ctx.oersted.has_cylinder &&
            !ctx.oersted.has_scaled_basis_field;
        cpu_buffers.swap_with(ctx);
        ctx.demag.cache_valid = cpu_buffers.hold_demag_cache;
        ctx.zeeman.h_drive_materialized = false;
        ctx.thermal_brown.raw_draw_valid = false;
        if (!cpu_buffers.hold_static_oersted) ctx.oersted.materialized_valid = false;
        tunnel_transport_snapshot.capture_from(ctx);
        tier2_spin_transport_snapshot.capture_from(ctx);
    }

    void capture_host()
    {
        minimal_cpu_journal = !ctx.gpu_state.device.lifecycle.allocated;
        if (minimal_cpu_journal) {
            capture_cpu_host();
            return;
        }
        base_plan = ctx.base_plan;
        adaptive_dt = ctx.adaptive_dt;
        anisotropy = ctx.anisotropy;
        magnetoelastic = ctx.magnetoelastic;
        stage_completion = ctx.stage_completion;
        state = ctx.state;
        exchange = ctx.exchange;
        demag = ctx.demag;
        zeeman = ctx.zeeman;
        dmi = ctx.dmi;
        effective_field = ctx.effective_field;
        oersted = ctx.oersted;
        stage_transport = ctx.stage_transport;
        thermal_brown = ctx.thermal_brown;
        mtj_iec_h_xyz = ctx.interlayer_exchange.h_xyz;
        mtj_iec_energy_joules = ctx.interlayer_exchange.energy_joules;
        mtj_iec_max_field_apm = ctx.interlayer_exchange.max_field_apm;
        mtj_eb_h_xyz = ctx.exchange_bias.h_xyz;
        mtj_eb_energy_joules = ctx.exchange_bias.energy_joules;
        mtj_eb_max_field_apm = ctx.exchange_bias.max_field_apm;
        mtj_ipma_h_xyz = ctx.interfacial_anisotropy.h_xyz;
        mtj_ipma_energy_joules = ctx.interfacial_anisotropy.energy_joules;
        mtj_ipma_max_field_apm = ctx.interfacial_anisotropy.max_field_apm;
        tunnel_transport_snapshot.capture_from(ctx);
        tier2_spin_transport_snapshot.capture_from(ctx);
        transfer_audit = ctx.transfer_audit.audit;
        gpu_residency = ctx.gpu_state.device.residency;
        gpu_fsal_valid = ctx.gpu_state.device.rk.fsal_valid;
        gpu_fsal_time_seconds = ctx.gpu_state.device.rk.fsal_time_seconds;
        gpu_fsal_operator_signature = ctx.gpu_state.device.rk.fsal_operator_signature;
        gpu_active_step_dt_s = ctx.gpu_state.device.rk.active_step_dt_s;
        {
            const auto &predictor = ctx.gpu_state.device.demag_poisson.predictor;
            gpu_predictor_d_phi_curr = predictor.d_phi_curr;
            gpu_predictor_d_phi_prev = predictor.d_phi_prev;
            gpu_predictor_history_count = predictor.history_count;
            gpu_predictor_t_curr = predictor.t_curr;
            gpu_predictor_t_prev = predictor.t_prev;
            gpu_predictor_operator_signature = predictor.operator_signature;
            gpu_predictor_last_solved_stage_time_s =
                predictor.last_solved_stage_time_s;
            gpu_predictor_commit_generation = predictor.commit_generation;
        }
        gpu_hybrid_stage_m = ctx.gpu_state.device.demag_poisson.hybrid_stage_m_xyz;
        gpu_hybrid_demag = ctx.gpu_state.device.demag_poisson.hybrid_demag_xyz;
        gpu_hybrid_demag_energy =
            ctx.gpu_state.device.demag_poisson.hybrid_demag_energy_joules;
        phase_timings = capture_phase_timings(ctx.gpu_state.rk_phase_timings);
        cpu_fsal_valid = ctx.stepper.workspace.fsal_valid;
        cpu_k0 = ctx.stepper.workspace.k[0];
        attempt_trace = ctx.stepper.attempt_trace;
#if FULLMAG_HAS_MFEM_STACK
        poisson_step_state = capture_poisson_step_state(ctx.poisson_demag);
        capture_vector_into(ctx.poisson_demag.solution_vec, poisson_solution);
        capture_vector_into(ctx.poisson_demag.periodic_solution, periodic_solution);
        capture_vector_into(ctx.poisson_demag.gf_potential, poisson_grid_function);
        if (auto *workspace = demag_fem_bem_workspace(ctx)) {
            capture_vector_into(workspace->u1.get(), fem_bem_u1);
            capture_vector_into(workspace->u2.get(), fem_bem_u2);
            capture_vector_into(workspace->total_potential.get(), fem_bem_total);
            capture_vector_into(workspace->boundary_values_global.get(), fem_bem_boundary);
            capture_vector_into(workspace->laplace_rhs.get(), fem_bem_rhs);
            fem_bem_last_u1_iterations = workspace->last_u1_iterations;
            fem_bem_last_u2_iterations = workspace->last_u2_iterations;
            fem_bem_last_u1_residual = workspace->last_u1_residual;
            fem_bem_last_u2_residual = workspace->last_u2_residual;
        } else {
            fem_bem_u1.clear();
            fem_bem_u2.clear();
            fem_bem_total.clear();
            fem_bem_boundary.clear();
            fem_bem_rhs.clear();
            fem_bem_last_u1_iterations = 0;
            fem_bem_last_u2_iterations = 0;
            fem_bem_last_u1_residual = 0.0;
            fem_bem_last_u2_residual = 0.0;
        }
#endif
    }

    void prepare_for_begin(bool enabled)
    {
        profile_enabled = enabled;
        capture_host();
        begun = false;
        finished = false;
    }

    uint64_t host_snapshot_payload_bytes() const
    {
        if (minimal_cpu_journal) {
            return 0;
        }
        uint64_t bytes = 0;
        const auto add = [&bytes](uint64_t value) { add_payload_bytes(bytes, value); };
        add(vector_payload_bytes(state.m_xyz));
        add(vector_payload_bytes(attempt_trace.records));
        add(vector_payload_bytes(anisotropy.uniaxial_axis_x_field));
        add(vector_payload_bytes(anisotropy.uniaxial_axis_y_field));
        add(vector_payload_bytes(anisotropy.uniaxial_axis_z_field));
        add(vector_payload_bytes(anisotropy.h_uniaxial_xyz));
        add(vector_payload_bytes(anisotropy.h_cubic_xyz));
        add(vector_payload_bytes(magnetoelastic.strain_voigt));
        add(vector_payload_bytes(magnetoelastic.h_xyz));
        add(vector_payload_bytes(exchange.h_xyz));
        add(vector_payload_bytes(exchange.mfem.h_x));
        add(vector_payload_bytes(exchange.mfem.h_y));
        add(vector_payload_bytes(exchange.mfem.h_z));
        add(vector_payload_bytes(exchange.mfem.component_tmp));
        add(vector_payload_bytes(demag.h_xyz));
        add(vector_payload_bytes(demag.h_visual_xyz));
        add(vector_payload_bytes(demag.cached_xyz));
        add(vector_payload_bytes(demag.cached_visual_xyz));
        add(vector_payload_bytes(zeeman.h_ext_xyz));
        add(vector_payload_bytes(zeeman.h_drive_xyz));
        for (const auto &drive : zeeman.regional_drives) {
            add(vector_payload_bytes(drive.target_element_markers));
            add(vector_payload_bytes(drive.waveform.points));
            add(vector_payload_bytes(drive.waveform.time_program));
            add(vector_payload_bytes(drive.geometry_nodes));
            add(vector_payload_bytes(drive.basis_h_xyz));
        }
        add(vector_payload_bytes(dmi.h_interfacial_xyz));
        add(vector_payload_bytes(dmi.h_bulk_xyz));
        add(vector_payload_bytes(effective_field.h_xyz));
        add(vector_payload_bytes(effective_field.h_visual_xyz));
        add(vector_payload_bytes(oersted.h_basis_per_ampere_xyz));
        add(vector_payload_bytes(oersted.h_xyz));
        add(vector_payload_bytes(stage_transport.torque_xyz_per_s));
        add(vector_payload_bytes(thermal_brown.xi_xyz));
        add(vector_payload_bytes(thermal_brown.h_xyz));
        add(vector_payload_bytes(mtj_iec_h_xyz));
        add(vector_payload_bytes(mtj_eb_h_xyz));
        add(vector_payload_bytes(mtj_ipma_h_xyz));
        add(tunnel_transport_snapshot.payload_bytes());
        add(tier2_spin_transport_snapshot.payload_bytes());
        add(vector_payload_bytes(gpu_hybrid_stage_m));
        add(vector_payload_bytes(gpu_hybrid_demag));
        add(vector_payload_bytes(cpu_k0));
        add(static_cast<uint64_t>(transfer_audit.hot_loop_violation_message.size()));
#if FULLMAG_HAS_MFEM_STACK
        add(vector_payload_bytes(poisson_solution));
        add(vector_payload_bytes(periodic_solution));
        add(vector_payload_bytes(poisson_grid_function));
        add(vector_payload_bytes(fem_bem_u1));
        add(vector_payload_bytes(fem_bem_u2));
        add(vector_payload_bytes(fem_bem_total));
        add(vector_payload_bytes(fem_bem_boundary));
        add(vector_payload_bytes(fem_bem_rhs));
#endif
        return bytes;
    }

    void restore_host()
    {
        if (minimal_cpu_journal) {
            if (ctx.state.step_count != cpu_scalars.step_count) {
                ctx.state.m_xyz.swap(ctx.stepper.workspace.m_candidate);
            }
            cpu_buffers.swap_with(ctx);
            const uint64_t rejected_steps = ctx.adaptive_dt.rejected_steps;
            ctx.base_plan = cpu_scalars.base_plan;
            ctx.adaptive_dt = cpu_scalars.adaptive_dt;
            ctx.adaptive_dt.rejected_steps = rejected_steps;
            ctx.stage_completion = cpu_scalars.stage_completion;
            ctx.state.step_count = cpu_scalars.step_count;
            ctx.state.current_time = cpu_scalars.current_time;
            ctx.exchange.mfem.ready = cpu_scalars.exchange_ready;
            ctx.demag.cache_valid = cpu_scalars.demag_cache_valid;
            ctx.demag.last_refresh_time = cpu_scalars.demag_last_refresh_time;
            ctx.demag.cached_robin_boundary_energy =
                cpu_scalars.demag_cached_robin_boundary_energy;
            ctx.anisotropy.energy_joules =
                cpu_scalars.anisotropy_energy_joules;
            ctx.magnetoelastic.energy_joules =
                cpu_scalars.magnetoelastic_energy_joules;
            ctx.dmi.energy_joules = cpu_scalars.dmi_energy_joules;
            ctx.interlayer_exchange.energy_joules = cpu_scalars.mtj_iec_energy_joules;
            ctx.interlayer_exchange.max_field_apm = cpu_scalars.mtj_iec_max_field_apm;
            ctx.exchange_bias.energy_joules = cpu_scalars.mtj_eb_energy_joules;
            ctx.exchange_bias.max_field_apm = cpu_scalars.mtj_eb_max_field_apm;
            ctx.interfacial_anisotropy.energy_joules = cpu_scalars.mtj_ipma_energy_joules;
            ctx.interfacial_anisotropy.max_field_apm = cpu_scalars.mtj_ipma_max_field_apm;
            ctx.zeeman.last_evaluation_time_s =
                cpu_scalars.zeeman_last_evaluation_time_s;
            ctx.zeeman.regional_drive_revision =
                cpu_scalars.zeeman_regional_drive_revision;
            ctx.zeeman.h_drive_materialized = cpu_scalars.zeeman_materialized;
            ctx.zeeman.last_materialized_revision = cpu_scalars.zeeman_materialized_revision;
            ctx.zeeman.last_materialized_stage_start_time_s = cpu_scalars.zeeman_materialized_origin;
            ctx.oersted.materialized_valid = cpu_scalars.oersted_materialized;
            ctx.oersted.materialized_time_s = cpu_scalars.oersted_materialized_time;
            ctx.oersted.materialized_scale = cpu_scalars.oersted_materialized_scale;
            ctx.oersted.stage_identity = cpu_scalars.oersted_stage_identity;
            ctx.oersted.stage_source_state_revision =
                cpu_scalars.oersted_stage_source_state_revision;
            ctx.oersted.stage_attempt_active =
                cpu_scalars.oersted_stage_attempt_active;
            ctx.oersted.stage_attempt_target_step =
                cpu_scalars.oersted_stage_attempt_target_step;
            ctx.oersted.stage_attempt_identity =
                cpu_scalars.oersted_stage_attempt_identity;
            ctx.oersted.stage_attempt_time_start_s =
                cpu_scalars.oersted_stage_attempt_time_start_s;
            ctx.oersted.stage_attempt_dt_seconds =
                cpu_scalars.oersted_stage_attempt_dt_seconds;
            ctx.stage_transport.stage_identity =
                cpu_scalars.transport_stage_identity;
            ctx.stage_transport.stage_source_state_revision =
                cpu_scalars.transport_stage_source_state_revision;
            ctx.stage_transport.stage_attempt_active =
                cpu_scalars.transport_stage_attempt_active;
            ctx.stage_transport.stage_attempt_target_step =
                cpu_scalars.transport_stage_attempt_target_step;
            ctx.stage_transport.stage_attempt_identity =
                cpu_scalars.transport_stage_attempt_identity;
            ctx.stage_transport.stage_attempt_time_start_s =
                cpu_scalars.transport_stage_attempt_time_start_s;
            ctx.stage_transport.stage_attempt_dt_seconds =
                cpu_scalars.transport_stage_attempt_dt_seconds;
            ctx.thermal_brown.sigma = cpu_scalars.thermal_sigma;
            ctx.thermal_brown.last_refresh_time =
                cpu_scalars.thermal_last_refresh_time;
            ctx.thermal_brown.last_refresh_dt =
                cpu_scalars.thermal_last_refresh_dt;
            ctx.thermal_brown.accepted_interval_index =
                cpu_scalars.thermal_accepted_interval_index;
            ctx.thermal_brown.raw_draw_valid =
                cpu_scalars.thermal_raw_draw_valid;
            ctx.stepper.workspace.fsal_valid = false;
            tunnel_transport_snapshot.restore_into(ctx);
            tier2_spin_transport_snapshot.restore_into(ctx);
#if FULLMAG_HAS_MFEM_STACK
            ctx.poisson_demag.fresh_initial_guess_required = true;
            if (auto *workspace = demag_fem_bem_workspace(ctx)) {
                workspace->fresh_initial_guess_required = true;
            }
#endif
            return;
        }
        ctx.base_plan = base_plan;
        ctx.adaptive_dt = adaptive_dt;
        ctx.anisotropy = anisotropy;
        ctx.magnetoelastic = magnetoelastic;
        ctx.stage_completion = stage_completion;
        ctx.state = state;
        ctx.exchange = exchange;
        ctx.demag = demag;
        ctx.zeeman = zeeman;
        ctx.dmi.h_interfacial_xyz = dmi.h_interfacial_xyz;
        ctx.dmi.h_bulk_xyz = dmi.h_bulk_xyz;
        ctx.dmi.energy_joules = dmi.energy_joules;
        ctx.effective_field = effective_field;
        ctx.oersted = oersted;
        ctx.stage_transport = stage_transport;
        ctx.thermal_brown = thermal_brown;
        ctx.interlayer_exchange.h_xyz = mtj_iec_h_xyz;
        ctx.interlayer_exchange.energy_joules = mtj_iec_energy_joules;
        ctx.interlayer_exchange.max_field_apm = mtj_iec_max_field_apm;
        ctx.exchange_bias.h_xyz = mtj_eb_h_xyz;
        ctx.exchange_bias.energy_joules = mtj_eb_energy_joules;
        ctx.exchange_bias.max_field_apm = mtj_eb_max_field_apm;
        ctx.interfacial_anisotropy.h_xyz = mtj_ipma_h_xyz;
        ctx.interfacial_anisotropy.energy_joules = mtj_ipma_energy_joules;
        ctx.interfacial_anisotropy.max_field_apm = mtj_ipma_max_field_apm;
        tunnel_transport_snapshot.restore_into(ctx);
        tier2_spin_transport_snapshot.restore_into(ctx);
        ctx.transfer_audit.audit = transfer_audit;
        ctx.gpu_state.device.residency = gpu_residency;
        ctx.gpu_state.device.rk.fsal_valid = gpu_fsal_valid;
        ctx.gpu_state.device.rk.fsal_time_seconds = gpu_fsal_time_seconds;
        ctx.gpu_state.device.rk.fsal_operator_signature = gpu_fsal_operator_signature;
        ctx.gpu_state.device.rk.active_step_dt_s = gpu_active_step_dt_s;
        {
            auto &predictor = ctx.gpu_state.device.demag_poisson.predictor;
            if (predictor.d_phi_curr == gpu_predictor_d_phi_curr &&
                predictor.d_phi_prev == gpu_predictor_d_phi_prev &&
                predictor.commit_generation == gpu_predictor_commit_generation) {
                predictor.history_count = gpu_predictor_history_count;
                predictor.t_curr = gpu_predictor_t_curr;
                predictor.t_prev = gpu_predictor_t_prev;
                predictor.operator_signature = gpu_predictor_operator_signature;
                predictor.last_solved_stage_time_s =
                    gpu_predictor_last_solved_stage_time_s;
            } else {
                gpu_demag_predictor_invalidate(predictor);
            }
        }
        gpu_demag_fem_bem_predictor_invalidate(ctx);
        // Endpoint tokens are attempt-local and are never valid across a
        // transaction rollback, even when the pre-step FSAL k0 is restored.
        ctx.gpu_state.device.rk.endpoint_valid = false;
        ctx.gpu_state.device.rk.endpoint_consumed = true;
        ctx.gpu_state.device.demag_poisson.hybrid_stage_m_xyz = gpu_hybrid_stage_m;
        ctx.gpu_state.device.demag_poisson.hybrid_demag_xyz = gpu_hybrid_demag;
        ctx.gpu_state.device.demag_poisson.hybrid_demag_energy_joules =
            gpu_hybrid_demag_energy;
        restore_phase_timings(ctx.gpu_state.rk_phase_timings, phase_timings);
        ctx.stepper.workspace.fsal_valid = cpu_fsal_valid;
        ctx.stepper.workspace.k[0] = cpu_k0;
        ctx.stepper.attempt_trace = attempt_trace;
#if FULLMAG_HAS_MFEM_STACK
        restore_poisson_step_state(ctx.poisson_demag, poisson_step_state);
        restore_vector(ctx.poisson_demag.solution_vec, poisson_solution);
        restore_vector(ctx.poisson_demag.periodic_solution, periodic_solution);
        restore_vector(ctx.poisson_demag.gf_potential, poisson_grid_function);
        if (auto *workspace = demag_fem_bem_workspace(ctx)) {
            restore_vector(workspace->u1.get(), fem_bem_u1);
            restore_vector(workspace->u2.get(), fem_bem_u2);
            restore_vector(workspace->total_potential.get(), fem_bem_total);
            restore_vector(workspace->boundary_values_global.get(), fem_bem_boundary);
            restore_vector(workspace->laplace_rhs.get(), fem_bem_rhs);
            workspace->last_u1_iterations = fem_bem_last_u1_iterations;
            workspace->last_u2_iterations = fem_bem_last_u2_iterations;
            workspace->last_u1_residual = fem_bem_last_u1_residual;
            workspace->last_u2_residual = fem_bem_last_u2_residual;
        }
#endif
    }

    Context &ctx;
    bool profile_enabled = false;
    bool minimal_cpu_journal = false;
    bool cpu_storage_prepared = false;
    uint64_t cpu_storage_allocation_count = 0;
    CpuPublishedFieldBuffers cpu_buffers{};
    CpuStepScalarSnapshot cpu_scalars{};
    FemBasePlanRuntimeState base_plan;
    AdaptiveDtRuntimeState adaptive_dt;
    AnisotropyRuntimeState anisotropy;
    MagnetoelasticRuntimeState magnetoelastic;
    StageCompletionRuntimeState stage_completion;
    FemStateRuntimeState state;
    ExchangeRuntimeState exchange;
    DemagRuntimeState demag;
    ZeemanRuntimeState zeeman;
    DmiRuntimeState dmi;
    EffectiveFieldRuntimeState effective_field;
    OerstedRuntimeState oersted;
    TransportStageRuntimeState stage_transport;
    TunnelTransportSnapshot tunnel_transport_snapshot{};
    Tier2SpinTransportSnapshot tier2_spin_transport_snapshot{};
    ThermalBrownRuntimeState thermal_brown;
    std::vector<double> mtj_iec_h_xyz;
    double mtj_iec_energy_joules = 0.0;
    double mtj_iec_max_field_apm = 0.0;
    std::vector<double> mtj_eb_h_xyz;
    double mtj_eb_energy_joules = 0.0;
    double mtj_eb_max_field_apm = 0.0;
    std::vector<double> mtj_ipma_h_xyz;
    double mtj_ipma_energy_joules = 0.0;
    double mtj_ipma_max_field_apm = 0.0;
    TransferAudit transfer_audit;
    FemGpuResidencyDeviceState gpu_residency;
    bool gpu_fsal_valid = false;
    double gpu_fsal_time_seconds = 0.0;
    uint64_t gpu_fsal_operator_signature = 0;
    double gpu_active_step_dt_s = 0.0;
    const double *gpu_predictor_d_phi_curr = nullptr;
    const double *gpu_predictor_d_phi_prev = nullptr;
    uint32_t gpu_predictor_history_count = 0;
    double gpu_predictor_t_curr = 0.0;
    double gpu_predictor_t_prev = 0.0;
    uint64_t gpu_predictor_operator_signature = 0;
    double gpu_predictor_last_solved_stage_time_s =
        -std::numeric_limits<double>::infinity();
    uint64_t gpu_predictor_commit_generation = 0;
    std::vector<double> gpu_hybrid_stage_m;
    std::vector<double> gpu_hybrid_demag;
    double gpu_hybrid_demag_energy = 0.0;
    PhaseTimingSnapshot phase_timings;
    bool cpu_fsal_valid = false;
    std::vector<double> cpu_k0;
    RkAttemptTraceState attempt_trace;
#if FULLMAG_HAS_MFEM_STACK
    PoissonStepStateSnapshot poisson_step_state{};
    std::vector<double> poisson_solution;
    std::vector<double> periodic_solution;
    std::vector<double> poisson_grid_function;
    std::vector<double> fem_bem_u1;
    std::vector<double> fem_bem_u2;
    std::vector<double> fem_bem_total;
    std::vector<double> fem_bem_boundary;
    std::vector<double> fem_bem_rhs;
    int fem_bem_last_u1_iterations = 0;
    int fem_bem_last_u2_iterations = 0;
    double fem_bem_last_u1_residual = 0.0;
    double fem_bem_last_u2_residual = 0.0;
#endif
    bool begun = false;
    bool finished = false;
};

struct RkStepTransactionJournal {
    std::unique_ptr<RkStepTransaction::Impl> snapshot;
};

void RkStepTransactionJournalDeleter::operator()(
    RkStepTransactionJournal *journal) const noexcept
{
    delete journal;
}

void rk_step_transaction_prepare_workspace(Context &ctx)
{
    auto &workspace = ctx.stepper.workspace;
    if (workspace.transaction_journal == nullptr) {
        workspace.transaction_journal.reset(new RkStepTransactionJournal());
    }
    if (workspace.transaction_journal->snapshot == nullptr) {
        workspace.transaction_journal->snapshot =
            std::make_unique<RkStepTransaction::Impl>(ctx);
    }
    if (!ctx.gpu_state.device.lifecycle.allocated) {
        workspace.transaction_journal->snapshot->prepare_cpu_storage();
    }
}

void rk_step_transaction_reset_workspace(StepperWorkspace &workspace) noexcept
{
    workspace.transaction_journal.reset();
}

RkStepTransaction::RkStepTransaction(Context &ctx)
    : ctx_(&ctx)
{
}

RkStepTransaction::~RkStepTransaction()
{
    if (impl_ != nullptr && impl_->begun && !impl_->finished) {
        std::string ignored;
        rollback(ignored);
    }
}

bool RkStepTransaction::begin(std::string &error)
{
    if (impl_ != nullptr && impl_->begun) {
        return true;
    }
    const bool profile_enabled = step_profile_enabled(*ctx_);
    const auto begin_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    uint64_t cpu_allocations_before = 0;
    if (ctx_->stepper.workspace.transaction_journal != nullptr &&
        ctx_->stepper.workspace.transaction_journal->snapshot != nullptr) {
        cpu_allocations_before = ctx_->stepper.workspace.transaction_journal
            ->snapshot->cpu_storage_allocation_count;
    }
    try {
        rk_step_transaction_prepare_workspace(*ctx_);
        journal_ = ctx_->stepper.workspace.transaction_journal.get();
        if (journal_->snapshot != nullptr &&
            journal_->snapshot->begun && !journal_->snapshot->finished) {
            error = "RK step transaction is already active for this Context";
            return false;
        }
        journal_->snapshot->prepare_for_begin(profile_enabled);
        impl_ = journal_->snapshot.get();
    } catch (const std::bad_alloc &) {
        error = "RK step transaction host snapshot allocation failed";
        return false;
    }
    const auto host_capture_done = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    const uint64_t host_payload_bytes = profile_enabled
        ? impl_->host_snapshot_payload_bytes()
        : 0;
#if FULLMAG_HAS_CUDA_RUNTIME
    const auto device_capture_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    if (!gpu_rk_capture_step_transaction_device(impl_->ctx, error)) {
        impl_->restore_host();
        impl_->finished = true;
        return false;
    }
    if (profile_enabled) {
        const auto device_capture_done = SteadyClock::now();
        ctx_->stepper.transaction_telemetry.step_transaction_device_capture_enqueue_wall_time_ns +=
            elapsed_wall_time_ns(device_capture_start, device_capture_done);
    }
#endif
    if (profile_enabled) {
        const auto begin_done = SteadyClock::now();
        auto &telemetry = ctx_->stepper.transaction_telemetry;
        telemetry.step_transaction_begin_count += 1;
        telemetry.step_transaction_begin_wall_time_ns +=
            elapsed_wall_time_ns(begin_start, begin_done);
        telemetry.step_transaction_host_capture_wall_time_ns +=
            elapsed_wall_time_ns(begin_start, host_capture_done);
        telemetry.step_transaction_host_snapshot_payload_bytes += host_payload_bytes;
        telemetry.step_transaction_cpu_snapshot_allocation_count +=
            impl_->cpu_storage_allocation_count - cpu_allocations_before;
        telemetry.step_transaction_peak_rss_bytes = std::max(
            telemetry.step_transaction_peak_rss_bytes,
            process_peak_rss_bytes());
    }
    impl_->begun = true;
    active_step_transaction_context = &impl_->ctx;
    return true;
}

bool RkStepTransaction::rollback(std::string &error)
{
    if (impl_ == nullptr || !impl_->begun || impl_->finished) {
        return true;
    }
    const bool profile_enabled = impl_->profile_enabled;
    const auto rollback_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    bool device_ok = true;
#if FULLMAG_HAS_CUDA_RUNTIME
    const auto device_restore_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    device_ok = gpu_rk_restore_step_transaction_device(impl_->ctx, error);
    if (profile_enabled) {
        const auto device_restore_done = SteadyClock::now();
        ctx_->stepper.transaction_telemetry.step_transaction_device_restore_wall_time_ns +=
            elapsed_wall_time_ns(device_restore_start, device_restore_done);
    }
#endif
    const auto host_restore_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    impl_->restore_host();
#if FULLMAG_HAS_CUDA_RUNTIME
    if (ctx_->gpu_state.device.lifecycle.allocated) {
        // The minimal device journal restores only authoritative state. Trial
        // fields must not be published, and the next Poisson application must
        // cold-start instead of reusing a failed candidate's guess.
        ctx_->gpu_state.device.fields.accepted_observables_valid = false;
        ctx_->gpu_state.device.fields.accepted_observables_step =
            ctx_->state.step_count;
        ctx_->poisson_demag.fresh_initial_guess_required = true;
    }
#endif
    const auto host_restore_done = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    impl_->finished = true;
    if (active_step_transaction_context == &impl_->ctx) {
        active_step_transaction_context = nullptr;
    }
    if (profile_enabled) {
        const auto rollback_done = SteadyClock::now();
        auto &telemetry = ctx_->stepper.transaction_telemetry;
        telemetry.step_transaction_rollback_count += 1;
        telemetry.step_transaction_rollback_wall_time_ns +=
            elapsed_wall_time_ns(rollback_start, rollback_done);
        telemetry.step_transaction_host_restore_wall_time_ns +=
            elapsed_wall_time_ns(host_restore_start, host_restore_done);
        telemetry.step_transaction_host_restore_payload_bytes +=
            impl_->host_snapshot_payload_bytes();
        telemetry.step_transaction_peak_rss_bytes = std::max(
            telemetry.step_transaction_peak_rss_bytes,
            process_peak_rss_bytes());
    }
    return device_ok;
}

void RkStepTransaction::commit()
{
    if (impl_ == nullptr) {
        return;
    }
    const bool profile_enabled = impl_->profile_enabled;
    const auto commit_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
#if FULLMAG_HAS_CUDA_RUNTIME
    if (ctx_->gpu_state.device.lifecycle.allocated) {
        ctx_->gpu_state.device.fields.accepted_observables_valid = true;
        ctx_->gpu_state.device.fields.accepted_observables_step =
            ctx_->state.step_count;
    }
#endif
    impl_->finished = true;
    if (active_step_transaction_context == &impl_->ctx) {
        active_step_transaction_context = nullptr;
    }
    if (profile_enabled) {
        const auto commit_done = SteadyClock::now();
        auto &telemetry = ctx_->stepper.transaction_telemetry;
        telemetry.step_transaction_commit_count += 1;
        telemetry.step_transaction_commit_wall_time_ns +=
            elapsed_wall_time_ns(commit_start, commit_done);
        telemetry.step_transaction_peak_rss_bytes = std::max(
            telemetry.step_transaction_peak_rss_bytes,
            process_peak_rss_bytes());
    }
}

bool rk_restore_active_step_device_checkpoint(Context &ctx, std::string &error)
{
    if (active_step_transaction_context != &ctx) {
        return true;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    return gpu_rk_restore_step_transaction_device(ctx, error);
#else
    (void)error;
    return true;
#endif
}

struct RkAttemptCacheSnapshot::Impl {
    explicit Impl(Context &context)
        : ctx(context)
    {
    }

    void capture()
    {
        // Trial fields are overwritten by the next attempt. Cache validity and
        // stateful tunnel-transport / VCMA buffers cross the retry boundary.
        hold_demag_cache = !ctx.gpu_state.device.lifecycle.allocated &&
            !demag_poisson_should_refresh_field(ctx);
        tunnel_transport_snapshot.capture_from(ctx);
        tier2_spin_transport_snapshot.capture_from(ctx);
    }

    void restore()
    {
        ctx.exchange.mfem.ready = false;
        ctx.demag.cache_valid = hold_demag_cache;
        gpu_demag_predictor_invalidate(ctx.gpu_state.device.demag_poisson.predictor);
        gpu_demag_fem_bem_predictor_invalidate(ctx);
#if FULLMAG_HAS_MFEM_STACK
        ctx.poisson_demag.fresh_initial_guess_required = true;
        if (auto *workspace = demag_fem_bem_workspace(ctx)) {
            workspace->fresh_initial_guess_required = true;
        }
#endif
        tunnel_transport_snapshot.restore_into(ctx);
        tier2_spin_transport_snapshot.restore_into(ctx);
    }

    uint64_t snapshot_payload_bytes() const
    {
        return tunnel_transport_snapshot.payload_bytes() +
               tier2_spin_transport_snapshot.payload_bytes();
    }

    Context &ctx;
    bool hold_demag_cache = false;
    TunnelTransportSnapshot tunnel_transport_snapshot{};
    Tier2SpinTransportSnapshot tier2_spin_transport_snapshot{};
};

RkAttemptCacheSnapshot::RkAttemptCacheSnapshot(Context &ctx)
    : RkAttemptCacheSnapshot(ctx, true)
{
}

RkAttemptCacheSnapshot::RkAttemptCacheSnapshot(Context &ctx, bool capture_now)
    : impl_(nullptr)
{
    const bool profile_enabled = step_profile_enabled(ctx);
    const auto capture_start =
        capture_now && profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    impl_ = std::make_unique<Impl>(ctx);
    if (capture_now) {
        impl_->capture();
        if (profile_enabled) {
            const auto capture_done = SteadyClock::now();
            auto &telemetry = ctx.stepper.transaction_telemetry;
            telemetry.attempt_cache_capture_count += 1;
            telemetry.attempt_cache_capture_wall_time_ns +=
                elapsed_wall_time_ns(capture_start, capture_done);
            telemetry.attempt_cache_snapshot_payload_bytes += impl_->snapshot_payload_bytes();
        }
    }
}

bool RkAttemptCacheSnapshot::prepare(std::string &error)
{
    if (impl_ == nullptr) {
        error = "RK attempt cache snapshot is not initialized";
        return false;
    }
    try {
        impl_->capture();
    } catch (const std::bad_alloc &) {
        error = "RK attempt cache snapshot preparation allocation failed";
        return false;
    }
    return true;
}

bool RkAttemptCacheSnapshot::capture(std::string &error)
{
    if (impl_ == nullptr) {
        error = "RK attempt cache snapshot is not initialized";
        return false;
    }
    const bool profile_enabled = step_profile_enabled(impl_->ctx);
    const auto capture_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    try {
        impl_->capture();
    } catch (const std::bad_alloc &) {
        error = "RK attempt cache snapshot capture allocation failed";
        return false;
    }
    if (profile_enabled) {
        const auto capture_done = SteadyClock::now();
        auto &telemetry = impl_->ctx.stepper.transaction_telemetry;
        telemetry.attempt_cache_capture_count += 1;
        telemetry.attempt_cache_capture_wall_time_ns +=
            elapsed_wall_time_ns(capture_start, capture_done);
        telemetry.attempt_cache_snapshot_payload_bytes += impl_->snapshot_payload_bytes();
    }
    return true;
}

RkAttemptCacheSnapshot::~RkAttemptCacheSnapshot() = default;

void RkAttemptCacheSnapshot::restore_preserving_attempt_counters()
{
    const bool profile_enabled = step_profile_enabled(impl_->ctx);
    const auto restore_start = profile_enabled ? SteadyClock::now() : SteadyClock::time_point{};
    impl_->restore();
    if (profile_enabled) {
        const auto restore_done = SteadyClock::now();
        auto &telemetry = impl_->ctx.stepper.transaction_telemetry;
        telemetry.attempt_cache_restore_count += 1;
        telemetry.attempt_cache_restore_wall_time_ns +=
            elapsed_wall_time_ns(restore_start, restore_done);
        telemetry.attempt_cache_restore_payload_bytes += impl_->snapshot_payload_bytes();
    }
}

} // namespace fullmag::fem
