#pragma once

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem::transport {

/**
 * Pure C++ configuration POD decoupling FEM tunnel transport from FDM ABI headers.
 * Mirrors fullmag_fdm_mtj_circuit_attach_desc_v1 without header collision.
 */
struct MtjCircuitBridgeConfig {
    uint32_t topology = 0u;
    uint32_t dc_source_kind = 0u;
    uint32_t rf_enabled = 0u;
    uint32_t has_r_load = 0u;
    uint32_t ideal_bias_tee = 1u;
    uint32_t lockin_enabled = 0u;
    uint32_t newton_max_iters = 24u;
    double z0_ohm = 50.0;
    double r_series_ohm = 0.0;
    double r_shunt_ohm = 0.0;
    double c_pad_f = 0.0;
    double l_field_line_h = 0.0;
    double bias_tee_c_f = 0.0;
    double bias_tee_l_h = 0.0;
    double r_load_ohm = 0.0;
    double dc_bias_si = 0.0;
    double rf_v_th_peak_v = 0.0;
    double rf_frequency_hz = 0.0;
    double rf_phase_rad = 0.0;
    double newton_tol_v = 1.0e-12;
    double lockin_window_start_s = 0.0;
    double lockin_window_end_s = 0.0;
    double fl_ext_current_a = 0.0;
    double v_dc_baseline_v = 0.0;
    double r_p_ref_4t_ohm = 0.0;
    double v_breakdown_v = 0.0;
    std::vector<double> dc_envelope_program;
    std::vector<double> fl_ext_program;
};

struct MtjCircuitStageStateData {
    double time_s = 0.0;
    double v_c_pad_v = 0.0;
    double v_c_bias_tee_v = 0.0;
    double i_l_bias_tee_a = 0.0;
    double i_l_field_line_a = 0.0;
    double v_mtj_v = 0.0;
    double i_mtj_a = 0.0;
    double i_field_line_a = 0.0;
    double r_mtj_ohm = 0.0;
    double g_mtj_s = 0.0;
    double max_barrier_voltage_v = 0.0;
    double lockin_v_dc_acc = 0.0;
    double lockin_in_phase_acc = 0.0;
    double lockin_quad_acc = 0.0;
    double lockin_weight_s = 0.0;
};

struct MtjElectricalObservablesData {
    double time_s = 0.0;
    double mtj_resistance_ohm = 0.0;
    double mtj_conductance_s = 0.0;
    double mtj_voltage_v = 0.0;
    double mtj_current_a = 0.0;
    double mtj_tmr_ratio = 0.0;
    double mtj_joule_power_w = 0.0;
    double mtj_breakdown_ratio = 0.0;
    double spin_diode_rectified_voltage_v = 0.0;
    double spin_diode_in_phase_v = 0.0;
    double spin_diode_quadrature_v = 0.0;
    double spin_diode_sensitivity_v_per_w = 0.0;
};

struct MtjCircuitSnapshotData {
    std::vector<uint8_t> runtime_bytes;
};

using MtjBridgeIvCallback = void (*)(
    void *user_data,
    double v_junc,
    double &out_i_mtj,
    double &out_g_tan);

/**
 * pImpl bridge reusing backends/fdm/core/circuit_network.{hpp,cpp} inside FEM CPU
 * while keeping mtj_abi_v1.h completely isolated from fullmag_fem_mtj_transport.h.
 */
class MtjCircuitBridge {
public:
    MtjCircuitBridge();
    ~MtjCircuitBridge();

    MtjCircuitBridge(const MtjCircuitBridge &) = delete;
    MtjCircuitBridge &operator=(const MtjCircuitBridge &) = delete;

    bool initialize(const MtjCircuitBridgeConfig &cfg, std::string &error);

    bool solve_stage(
        double t_stage_s,
        double dt_stage_s,
        MtjBridgeIvCallback eval_iv,
        void *user_data,
        std::string &error);

    void set_stage_max_barrier_voltage(double max_abs_delta_phi_v) noexcept;

    void commit_accepted_step(double t_n, double dt) noexcept;

    double stage_v_junc_v() const noexcept;
    double stage_i_field_line_a() const noexcept;
    double r_p_ref_ohm() const noexcept;
    double last_kcl_kvl_residual() const noexcept;

    MtjCircuitStageStateData stage_state() const noexcept;
    MtjElectricalObservablesData electrical_observables() const noexcept;

    MtjCircuitSnapshotData capture_snapshot() const;
    void restore_snapshot(const MtjCircuitSnapshotData &snap);

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fem::transport
