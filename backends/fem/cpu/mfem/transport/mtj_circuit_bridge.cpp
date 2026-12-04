#include "mtj_circuit_bridge.hpp"

// Isolated translation unit: only this file and circuit_network.cpp see mtj_abi_v1.h.
#include "circuit_network.hpp"

#include <cstring>
#include <string>
#include <type_traits>

namespace fullmag::fem::transport {

namespace {

static_assert(
    std::is_trivially_copyable_v<fullmag::fdm::mtj_circuit::CircuitRuntimePod>,
    "CircuitRuntimePod must remain trivially copyable for atomic RK rollback");

} // namespace

struct MtjCircuitBridge::Impl {
    fullmag::fdm::mtj_circuit::CircuitParamsPod params{};
    fullmag::fdm::mtj_circuit::CircuitRuntimePod runtime{};
    std::vector<double> dc_envelope_program;
    std::vector<double> fl_ext_program;
};

MtjCircuitBridge::MtjCircuitBridge()
    : impl_(std::make_unique<Impl>())
{
}

MtjCircuitBridge::~MtjCircuitBridge() = default;

bool MtjCircuitBridge::initialize(const MtjCircuitBridgeConfig &cfg, std::string &error)
{
    error.clear();
    impl_->dc_envelope_program = cfg.dc_envelope_program;
    impl_->fl_ext_program = cfg.fl_ext_program;

    fullmag_fdm_mtj_circuit_attach_desc_v1 attach{};
    attach.base.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    attach.base.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    attach.base.prefix.struct_size = static_cast<uint32_t>(sizeof(fullmag_mtj_circuit_desc_v1));
    attach.base.prefix.reserved_flags = 0u;
    attach.base.prefix.required_features = FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE;
    attach.base.prefix.reserved0 = 0u;
    attach.base.topology = cfg.topology;
    attach.base.dc_source_kind = cfg.dc_source_kind;
    attach.base.rf_enabled = cfg.rf_enabled;
    attach.base.has_r_load = cfg.has_r_load;
    attach.base.z0_ohm = cfg.z0_ohm;
    attach.base.r_series_ohm = cfg.r_series_ohm;
    attach.base.r_shunt_ohm = cfg.r_shunt_ohm;
    attach.base.c_pad_f = cfg.c_pad_f;
    attach.base.l_field_line_h = cfg.l_field_line_h;
    attach.base.bias_tee_c_f = cfg.bias_tee_c_f;
    attach.base.bias_tee_l_h = cfg.bias_tee_l_h;
    attach.base.r_load_ohm = cfg.r_load_ohm;
    attach.base.dc_bias_si = cfg.dc_bias_si;
    attach.base.rf_v_th_peak_v = cfg.rf_v_th_peak_v;
    attach.base.rf_frequency_hz = cfg.rf_frequency_hz;
    attach.base.rf_phase_rad = cfg.rf_phase_rad;

    attach.tunnel_barrier_index = 0u;
    attach.ideal_bias_tee = cfg.ideal_bias_tee;
    attach.lockin_enabled = cfg.lockin_enabled;
    attach.newton_max_iters = cfg.newton_max_iters;
    attach.newton_tol_v = cfg.newton_tol_v;
    attach.lockin_window_start_s = cfg.lockin_window_start_s;
    attach.lockin_window_end_s = cfg.lockin_window_end_s;
    attach.dc_envelope_program =
        impl_->dc_envelope_program.empty() ? nullptr : impl_->dc_envelope_program.data();
    attach.dc_envelope_program_len = static_cast<uint64_t>(impl_->dc_envelope_program.size());
    attach.fl_ext_program =
        impl_->fl_ext_program.empty() ? nullptr : impl_->fl_ext_program.data();
    attach.fl_ext_program_len = static_cast<uint64_t>(impl_->fl_ext_program.size());
    attach.initial_state = nullptr;
    attach.fl_ext_current_a = cfg.fl_ext_current_a;
    attach.v_dc_baseline_v = cfg.v_dc_baseline_v;

    bool abi_error = false;
    const char *err_cstr = nullptr;
    if (!fullmag::fdm::mtj_circuit::circuit_params_from_attach_desc(
            attach,
            cfg.r_p_ref_4t_ohm,
            cfg.v_breakdown_v,
            impl_->params,
            abi_error,
            err_cstr)) {
        (void)abi_error;
        error = err_cstr != nullptr ? err_cstr : "mtj_circuit_init_failed";
        return false;
    }

    impl_->runtime = {};
    return true;
}

bool MtjCircuitBridge::solve_stage(
    double t_stage_s,
    double dt_stage_s,
    MtjBridgeIvCallback eval_iv,
    void *user_data,
    std::string &error)
{
    const double *dc_prog =
        impl_->dc_envelope_program.empty() ? nullptr : impl_->dc_envelope_program.data();
    const uint64_t dc_len = static_cast<uint64_t>(impl_->dc_envelope_program.size());
    const double *fl_prog =
        impl_->fl_ext_program.empty() ? nullptr : impl_->fl_ext_program.data();
    const uint64_t fl_len = static_cast<uint64_t>(impl_->fl_ext_program.size());

    if (!fullmag::fdm::mtj_circuit::circuit_solve_stage_host(
            impl_->params,
            impl_->runtime,
            t_stage_s,
            dt_stage_s,
            eval_iv,
            user_data,
            dc_prog,
            dc_len,
            fl_prog,
            fl_len)) {
        if (error.empty()) {
            error = "FEM MTJ external circuit DAE Newton solve failed (residual=" +
                    std::to_string(impl_->runtime.last_kcl_kvl_residual) + ")";
        }
        return false;
    }
    return true;
}

void MtjCircuitBridge::set_stage_max_barrier_voltage(double max_abs_delta_phi_v) noexcept
{
    impl_->runtime.stage.max_barrier_voltage_v = max_abs_delta_phi_v;
}

void MtjCircuitBridge::commit_accepted_step(double t_n, double dt) noexcept
{
    const double *dc_prog =
        impl_->dc_envelope_program.empty() ? nullptr : impl_->dc_envelope_program.data();
    const uint64_t dc_len = static_cast<uint64_t>(impl_->dc_envelope_program.size());
    fullmag::fdm::mtj_circuit::commit_accepted_step(
        impl_->params,
        impl_->runtime,
        t_n,
        dt,
        dc_prog,
        dc_len);
}

double MtjCircuitBridge::stage_v_junc_v() const noexcept
{
    return impl_->runtime.y_stage[0];
}

double MtjCircuitBridge::stage_i_field_line_a() const noexcept
{
    return impl_->runtime.stage.i_field_line_a;
}

double MtjCircuitBridge::r_p_ref_ohm() const noexcept
{
    return impl_->params.r_p_ref_ohm;
}

double MtjCircuitBridge::last_kcl_kvl_residual() const noexcept
{
    return impl_->runtime.last_kcl_kvl_residual;
}

MtjCircuitStageStateData MtjCircuitBridge::stage_state() const noexcept
{
    const auto &s = impl_->runtime.stage;
    MtjCircuitStageStateData out{};
    out.time_s = s.time_s;
    out.v_c_pad_v = s.v_c_pad_v;
    out.v_c_bias_tee_v = s.v_c_bias_tee_v;
    out.i_l_bias_tee_a = s.i_l_bias_tee_a;
    out.i_l_field_line_a = s.i_l_field_line_a;
    out.v_mtj_v = s.v_mtj_v;
    out.i_mtj_a = s.i_mtj_a;
    out.i_field_line_a = s.i_field_line_a;
    out.r_mtj_ohm = s.r_mtj_ohm;
    out.g_mtj_s = s.g_mtj_s;
    out.max_barrier_voltage_v = s.max_barrier_voltage_v;
    out.lockin_v_dc_acc = s.lockin_v_dc_acc;
    out.lockin_in_phase_acc = s.lockin_in_phase_acc;
    out.lockin_quad_acc = s.lockin_quad_acc;
    out.lockin_weight_s = s.lockin_weight_s;
    return out;
}

MtjElectricalObservablesData MtjCircuitBridge::electrical_observables() const noexcept
{
    fullmag_mtj_electrical_observables_v1 obs{};
    fullmag::fdm::mtj_circuit::compute_electrical_observables(
        impl_->params, impl_->runtime, obs);
    MtjElectricalObservablesData out{};
    out.time_s = obs.time_s;
    out.mtj_resistance_ohm = obs.mtj_resistance_ohm;
    out.mtj_conductance_s = obs.mtj_conductance_s;
    out.mtj_voltage_v = obs.mtj_voltage_v;
    out.mtj_current_a = obs.mtj_current_a;
    out.mtj_tmr_ratio = obs.mtj_tmr_ratio;
    out.mtj_joule_power_w = obs.mtj_joule_power_w;
    out.mtj_breakdown_ratio = obs.mtj_breakdown_ratio;
    out.spin_diode_rectified_voltage_v = obs.spin_diode_rectified_voltage_v;
    out.spin_diode_in_phase_v = obs.spin_diode_in_phase_v;
    out.spin_diode_quadrature_v = obs.spin_diode_quadrature_v;
    out.spin_diode_sensitivity_v_per_w = obs.spin_diode_sensitivity_v_per_w;
    return out;
}

MtjCircuitSnapshotData MtjCircuitBridge::capture_snapshot() const
{
    MtjCircuitSnapshotData snap{};
    snap.runtime_bytes.resize(sizeof(impl_->runtime));
    std::memcpy(snap.runtime_bytes.data(), &impl_->runtime, sizeof(impl_->runtime));
    return snap;
}

void MtjCircuitBridge::restore_snapshot(const MtjCircuitSnapshotData &snap)
{
    if (snap.runtime_bytes.size() == sizeof(impl_->runtime)) {
        std::memcpy(&impl_->runtime, snap.runtime_bytes.data(), sizeof(impl_->runtime));
    }
}

} // namespace fullmag::fem::transport
