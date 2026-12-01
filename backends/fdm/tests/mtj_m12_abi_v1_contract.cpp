/*
 * mtj_m12_abi_v1_contract.cpp - Verify Slice M1.2A+B additive MTJ ABI v1
 * struct layouts, error codes, capability bit, fail-closed C API guards,
 * and shared ExternalCircuit DAE + lock-in physics on host.
 */

#include "circuit_network.hpp"
#include "fullmag_fdm.h"
#include "mtj_abi_v1.h"

#include <cmath>
#include <cstddef>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace {

using namespace fullmag::fdm::mtj_circuit;

void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

void check_close(double actual, double expected, double tol, const char *msg) {
    if (!std::isfinite(actual) || std::fabs(actual - expected) > tol) {
        std::fprintf(
            stderr,
            "FAIL: %s (actual=%.15g expected=%.15g diff=%.3e tol=%.3e)\n",
            msg, actual, expected, std::fabs(actual - expected), tol);
        std::exit(1);
    }
}

void verify_abi_layouts_and_constants() {
    // Frozen §5.1 structs must remain completely unchanged.
    check(sizeof(fullmag_abi_prefix_v1) == 32, "prefix size");
    check(alignof(fullmag_abi_prefix_v1) == 8, "prefix align");
    check(sizeof(fullmag_mtj_interlayer_exchange_desc_v1) == 88, "iec size");
    check(sizeof(fullmag_mtj_exchange_bias_desc_v1) == 120, "eb size");
    check(sizeof(fullmag_mtj_interfacial_anisotropy_desc_v1) == 112, "ipma size");
    check(sizeof(fullmag_mtj_tunnel_barrier_desc_v1) == 184, "tb size");
    check(sizeof(fullmag_mtj_circuit_desc_v1) == 144, "circuit size");
    check(sizeof(fullmag_mtj_circuit_stage_state_v1) == 152, "stage state size");
    check(sizeof(fullmag_mtj_electrical_observables_v1) == 128, "observables size");
    check(sizeof(fullmag_vortex_core_state_v1) == 80, "vortex core state size");
    check(sizeof(fullmag_fdm_mtj_iec_desc_v1) == 96, "fdm iec size");
    check(sizeof(fullmag_fdm_mtj_eb_desc_v1) == 128, "fdm eb size");
    check(sizeof(fullmag_fdm_mtj_ipma_desc_v1) == 120, "fdm ipma size");

    // Additive M1.2A+B structs: exact 8-byte-aligned ABI sizes & key offsets.
    check(sizeof(fullmag_mtj_complex64_v1) == 16, "complex64 size");
    check(alignof(fullmag_mtj_complex64_v1) == 8, "complex64 align");

    check(sizeof(fullmag_fdm_mtj_charge_layer_desc_v1) == 88, "charge layer desc size");
    check(alignof(fullmag_fdm_mtj_charge_layer_desc_v1) == 8, "charge layer desc align");
    check(offsetof(fullmag_fdm_mtj_charge_layer_desc_v1, dx_m) == 24, "charge layer dx_m offset");
    check(offsetof(fullmag_fdm_mtj_charge_layer_desc_v1, sigma_cell_spm) == 64, "charge layer sigma ptr offset");
    check(offsetof(fullmag_fdm_mtj_charge_layer_desc_v1, active_mask) == 72, "charge layer mask offset");
    check(offsetof(fullmag_fdm_mtj_charge_layer_desc_v1, cell_count) == 80, "charge layer cell_count offset");

    check(sizeof(fullmag_fdm_mtj_tunnel_barrier_desc_v1) == 248, "fdm tunnel barrier desc size");
    check(alignof(fullmag_fdm_mtj_tunnel_barrier_desc_v1) == 8, "fdm tunnel barrier desc align");
    check(offsetof(fullmag_fdm_mtj_tunnel_barrier_desc_v1, lower_charge_layer_index) == 184, "tb lower charge offset");
    check(offsetof(fullmag_fdm_mtj_tunnel_barrier_desc_v1, lower_cell_ids) == 216, "tb lower ids offset");
    check(offsetof(fullmag_fdm_mtj_tunnel_barrier_desc_v1, barrier_thickness_m) == 240, "tb thickness offset");

    check(sizeof(fullmag_fdm_mtj_vcma_binding_v1) == 24, "vcma binding size");
    check(alignof(fullmag_fdm_mtj_vcma_binding_v1) == 8, "vcma binding align");
    check(offsetof(fullmag_fdm_mtj_vcma_binding_v1, ipma_to_barrier_face_map) == 16, "vcma map offset");

    check(sizeof(fullmag_fdm_mtj_oersted_kernel_pair_v1) == 64, "oersted kernel pair size");
    check(alignof(fullmag_fdm_mtj_oersted_kernel_pair_v1) == 8, "oersted kernel pair align");
    check(offsetof(fullmag_fdm_mtj_oersted_kernel_pair_v1, dst_iz) == 8, "oersted dst_iz offset");
    check(offsetof(fullmag_fdm_mtj_oersted_kernel_pair_v1, src_iz) == 12, "oersted src_iz offset");
    check(offsetof(fullmag_fdm_mtj_oersted_kernel_pair_v1, kernel_kind) == 28, "oersted kind offset");
    check(offsetof(fullmag_fdm_mtj_oersted_kernel_pair_v1, gx) == 32, "oersted gx offset");
    check(offsetof(fullmag_fdm_mtj_oersted_kernel_pair_v1, kernel_len) == 56, "oersted len offset");

    check(sizeof(fullmag_fdm_mtj_transport_stack_desc_v1) == 168, "transport stack desc size");
    check(alignof(fullmag_fdm_mtj_transport_stack_desc_v1) == 8, "transport stack desc align");
    check(offsetof(fullmag_fdm_mtj_transport_stack_desc_v1, cg_rel_tol) == 112, "transport cg_rel_tol offset");
    check(offsetof(fullmag_fdm_mtj_transport_stack_desc_v1, oersted_kernels) == 144, "transport oersted_kernels offset");
    check(offsetof(fullmag_fdm_mtj_transport_stack_desc_v1, field_line_basis_xyz_per_mag_layer) == 152, "transport fl basis offset");

    check(sizeof(fullmag_fdm_mtj_circuit_attach_desc_v1) == 240, "circuit attach desc size");
    check(alignof(fullmag_fdm_mtj_circuit_attach_desc_v1) == 8, "circuit attach desc align");
    check(offsetof(fullmag_fdm_mtj_circuit_attach_desc_v1, tunnel_barrier_index) == 144, "circuit barrier idx offset");
    check(offsetof(fullmag_fdm_mtj_circuit_attach_desc_v1, newton_tol_v) == 160, "circuit newton_tol offset");
    check(offsetof(fullmag_fdm_mtj_circuit_attach_desc_v1, initial_state) == 216, "circuit initial_state offset");
    check(offsetof(fullmag_fdm_mtj_circuit_attach_desc_v1, fl_ext_current_a) == 224, "circuit fl_ext offset");
    check(offsetof(fullmag_fdm_mtj_circuit_attach_desc_v1, v_dc_baseline_v) == 232, "circuit v_dc_baseline offset");

    check(sizeof(fullmag_fdm_mtj_breakdown_info_v1) == 88, "breakdown info size");
    check(alignof(fullmag_fdm_mtj_breakdown_info_v1) == 8, "breakdown info align");
    check(offsetof(fullmag_fdm_mtj_breakdown_info_v1, triggered) == 32, "breakdown triggered offset");
    check(offsetof(fullmag_fdm_mtj_breakdown_info_v1, breakdown_ratio) == 80, "breakdown ratio offset");

    // Additive M1.2C vortex tracker config layout & flag bit.
    check(sizeof(fullmag_mtj_vortex_tracker_config_v1) == 88, "vortex tracker config size");
    check(alignof(fullmag_mtj_vortex_tracker_config_v1) == 8, "vortex tracker config align");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, target_layer_index) == 32,
          "vortex config target_layer_index offset");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, enabled) == 36,
          "vortex config enabled offset");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, min_abs_mz) == 40,
          "vortex config min_abs_mz offset");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, weight_power) == 48,
          "vortex config weight_power offset");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, chirality_r_in_m) == 56,
          "vortex config chirality_r_in_m offset");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, local_energy_aperture_m) == 64,
          "vortex config local_energy_aperture_m offset");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, origin_x_m) == 72,
          "vortex config origin_x_m offset");
    check(offsetof(fullmag_mtj_vortex_tracker_config_v1, origin_y_m) == 80,
          "vortex config origin_y_m offset");
    check(FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED == 1u,
          "FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED == 1u");

    // Error codes & capability bit.
    check(FULLMAG_FDM_ERR_MTJ_BREAKDOWN == -7, "ERR_MTJ_BREAKDOWN == -7");
    check(FULLMAG_FDM_ERR_MTJ_NUMERICAL == -8, "ERR_MTJ_NUMERICAL == -8");
    const uint64_t caps = fullmag_fdm_capability_bits_v1();
    check((caps & FULLMAG_FDM_CAPABILITY_MTJ_TRANSPORT_CIRCUIT_V1) != 0,
          "capability bit MTJ_TRANSPORT_CIRCUIT_V1 must be advertised");
}

void verify_fail_closed_null_api_calls() {
    const int expected_rc =
#if FULLMAG_FDM_TEST_CUDA_BUILD
        FULLMAG_FDM_ERR_INVALID;
#else
        FULLMAG_FDM_ERR_CUDA;
#endif
    check(fullmag_fdm_backend_set_multilayer_mtj_transport_v1(nullptr, nullptr) == expected_rc,
          "null handle set_multilayer_mtj_transport_v1");
    check(fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(nullptr, nullptr) == expected_rc,
          "null handle set_multilayer_mtj_circuit_v1");
    check(fullmag_fdm_backend_reconfigure_multilayer_mtj_circuit_v1(
              nullptr, nullptr, nullptr, 0, 0) == expected_rc,
          "null handle reconfigure_multilayer_mtj_circuit_v1");
    check(fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
              nullptr, nullptr, nullptr, nullptr) == expected_rc,
          "null handle get_multilayer_mtj_electrical_v1");
    check(fullmag_fdm_backend_set_multilayer_mtj_circuit_state_v1(nullptr, nullptr) == expected_rc,
          "null handle set_multilayer_mtj_circuit_state_v1");
    double dummy[3] = {0.0, 0.0, 0.0};
    check(fullmag_fdm_backend_copy_layer_h_oersted_f64(nullptr, 0, dummy, 3) == expected_rc,
          "null handle copy_layer_h_oersted_f64");
    check(fullmag_fdm_backend_configure_mtj_observables_v1(nullptr, nullptr) == expected_rc,
          "null handle configure_mtj_observables_v1");
    check(fullmag_fdm_backend_snapshot_mtj_observables_v1(nullptr, nullptr, nullptr) == expected_rc,
          "null handle snapshot_mtj_observables_v1");
}

struct LinearResistor {
    double g;
};

void linear_iv(void *ud, double v, double &out_i, double &out_g) {
    const auto *r = static_cast<const LinearResistor *>(ud);
    out_i = r->g * v;
    out_g = r->g;
}

struct BdrNonlinearJunction {
    double g0;
    double c2;
};

void bdr_iv(void *ud, double v, double &out_i, double &out_g) {
    const auto *j = static_cast<const BdrNonlinearJunction *>(ud);
    out_i = j->g0 * (1.0 + j->c2 * v * v) * v;
    out_g = j->g0 * (1.0 + 3.0 * j->c2 * v * v);
}

void verify_4t_kelvin_vs_2t_series_resistance() {
    LinearResistor res{1.0 / 250.0}; // R_j = 250 Ohm
    const double r_s = 35.0;
    const double i_dc = 1.0e-3;

    CircuitParamsPod p4t{};
    p4t.topology = FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL;
    p4t.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_CURRENT;
    p4t.r_series_ohm = r_s;
    p4t.dc_bias_si = i_dc;
    p4t.r_p_ref_ohm = 250.0;

    CircuitRuntimePod rt4{};
    check(circuit_solve_stage_host(p4t, rt4, 0.0, 0.0, linear_iv, &res, nullptr, 0, nullptr, 0),
          "4T DC solve failed");
    check_close(rt4.stage.r_mtj_ohm, 250.0, 1.0e-12, "4T R_mtj must exclude r_series");
    check_close(rt4.stage.g_mtj_s, 1.0 / 250.0, 1.0e-15, "4T G_mtj must be intrinsic");
    check_close(rt4.stage.v_mtj_v, 0.25, 1.0e-12, "4T V_mtj must equal V_junc");
    check_close(rt4.stage.i_field_line_a, 0.0, 1.0e-15, "4T i_field_line_a == 0");
    check_close(rt4.stage.i_l_field_line_a, i_dc, 1.0e-15, "4T i_l_field_line_a stores y[1] == i_tot");

    CircuitParamsPod p2t = p4t;
    p2t.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
    p2t.r_p_ref_ohm = 250.0 + r_s;

    CircuitRuntimePod rt2{};
    check(circuit_solve_stage_host(p2t, rt2, 0.0, 0.0, linear_iv, &res, nullptr, 0, nullptr, 0),
          "2T series_rectenna DC solve failed");
    check_close(rt2.stage.r_mtj_ohm - rt4.stage.r_mtj_ohm, r_s, 1.0e-12,
                "R_2T - R_4T must equal r_series");
    check_close(rt2.stage.g_mtj_s, 1.0 / 250.0, 1.0e-15,
                "2T G_mtj must report intrinsic conductance excluding r_series");
    check_close(rt2.stage.v_mtj_v, (250.0 + r_s) * i_dc, 1.0e-12, "2T V_mtj == (R_j + R_s)*I");
    check_close(rt2.stage.i_field_line_a, i_dc, 1.0e-15,
                "series_rectenna i_field_line_a == i_tot");
}

void verify_zero_parasitic_no_ringing_on_step() {
    // Heaviside step bytecode: heaviside(t - 5e-12)
    const double step_prog[] = {
        static_cast<double>(FULLMAG_TIME_OP_LOAD_T),
        static_cast<double>(FULLMAG_TIME_OP_PUSH), 5.0e-12,
        static_cast<double>(FULLMAG_TIME_OP_SUB),
        static_cast<double>(FULLMAG_TIME_OP_HEAVISIDE),
        static_cast<double>(FULLMAG_TIME_OP_RETURN),
    };
    LinearResistor res{1.0 / 200.0};
    CircuitParamsPod p{};
    p.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
    p.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
    p.r_series_ohm = 50.0;
    p.c_pad_f = 0.0;
    p.l_field_line_h = 0.0;
    p.dc_bias_si = 0.5;

    CircuitRuntimePod rt{};
    const double dt = 1.0e-12;
    for (int step = 0; step < 15; ++step) {
        const double t_n = step * dt;
        const double t_next = (step + 1) * dt;
        check(circuit_solve_stage_host(
                  p, rt, t_next, dt, linear_iv, &res,
                  step_prog, sizeof(step_prog) / sizeof(step_prog[0]), nullptr, 0),
              "step response solve failed");
        commit_accepted_step(
            p, rt, t_n, dt, step_prog, sizeof(step_prog) / sizeof(step_prog[0]));
        if (t_next > 5.5e-12) {
            // Must sit identically on exact DC value with ZERO (-1)^n ringing!
            check_close(rt.y_n[0], 0.5 * (200.0 / 250.0), 1.0e-13,
                        "zero-parasitic step must have zero trapezoidal ringing");
            check_close(rt.y_n[1], 0.5 / 250.0, 1.0e-15,
                        "zero-parasitic current must have zero ringing");
        }
    }
}

void verify_rc_pad_charging() {
    LinearResistor res{1.0 / 400.0}; // R_j = 400 Ohm
    const double r_s = 100.0;
    const double c_p = 50.0e-15; // 50 fF => tau = (80 Ohm)*(50 fF) = 4 ps
    const double v_src = 0.5;
    const double r_eff = (400.0 * r_s) / (400.0 + r_s); // 80 Ohm
    const double tau = r_eff * c_p;
    const double v_inf = v_src * (400.0 / (400.0 + r_s));

    // Step on at t > 0 via heaviside(t - 1e-16)
    const double step_prog[] = {
        static_cast<double>(FULLMAG_TIME_OP_LOAD_T),
        static_cast<double>(FULLMAG_TIME_OP_PUSH), 1.0e-16,
        static_cast<double>(FULLMAG_TIME_OP_SUB),
        static_cast<double>(FULLMAG_TIME_OP_HEAVISIDE),
        static_cast<double>(FULLMAG_TIME_OP_RETURN),
    };
    const uint64_t prog_len = sizeof(step_prog) / sizeof(step_prog[0]);

    CircuitParamsPod p{};
    p.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
    p.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
    p.r_series_ohm = r_s;
    p.c_pad_f = c_p;
    p.dc_bias_si = v_src;

    CircuitRuntimePod rt{};
    // Initialize at t=0 (drive == 0 => V_c(0) == 0).
    check(circuit_solve_stage_host(p, rt, 0.0, 0.0, linear_iv, &res, step_prog, prog_len, nullptr, 0),
          "RC init solve failed");
    check_close(rt.y_n[0], 0.0, 1.0e-14, "RC initial voltage == 0");

    const double dt = 0.05e-12; // tau / 80
    for (int step = 0; step < 80; ++step) {
        const double t_n = step * dt;
        const double t_next = (step + 1) * dt;
        check(circuit_solve_stage_host(
                  p, rt, t_next, dt, linear_iv, &res, step_prog, prog_len, nullptr, 0),
              "RC charging solve failed");
        commit_accepted_step(p, rt, t_n, dt, step_prog, prog_len);
    }
    const double t_end = 80 * dt;
    const double v_exact = v_inf * (1.0 - std::exp(-t_end / tau));
    check_close(rt.y_n[0], v_exact, 5.0e-4 * v_inf, "RC charging exponential match");
}

void verify_nonlinear_bdr_newton() {
    // I(V) = G_0 * (1 + c2 * V^2) * V in series with R_s under V_src = 0.8 V.
    BdrNonlinearJunction junc{1.0 / 300.0, 1.2};
    const double r_s = 50.0;
    const double v_src = 0.8;

    CircuitParamsPod p{};
    p.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
    p.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
    p.r_series_ohm = r_s;
    p.c_pad_f = 50.0e-15;
    p.l_field_line_h = 50.0e-12;
    p.dc_bias_si = v_src;

    CircuitRuntimePod rt{};
    check(circuit_solve_stage_host(p, rt, 0.0, 0.0, bdr_iv, &junc, nullptr, 0, nullptr, 0),
          "nonlinear BDR solve failed");
    check(rt.last_converged == 1, "nonlinear BDR must converge");
    check(rt.last_newton_iters <= 12, "nonlinear BDR must converge rapidly");
    check(rt.last_kcl_kvl_residual <= 1.0e-12, "nonlinear BDR residual <= 1e-12");

    const double v_j = rt.y_stage[0];
    const double i_j = junc.g0 * (1.0 + junc.c2 * v_j * v_j) * v_j;
    check_close(v_j + r_s * i_j, v_src, 1.0e-12,
                "exact nonlinear KVL even with nonzero c_pad and l_field_line");
    check_close(rt.stage.v_mtj_v, rt.stage_v_node, 1.0e-15,
                "non-4T v_mtj_v must report sense-node v_node");
}

void verify_rf_bias_tee_and_event_clipped_lockin() {
    LinearResistor res{1.0 / 200.0}; // G = 5 mS
    const double z0 = 50.0;
    const double r_s = 25.0;
    const double p_inc = 1.0e-6; // 1 uW
    const double v_th_peak = std::sqrt(8.0 * z0 * p_inc);
    const double f_rf = 5.0e9; // 5 GHz, T = 200 ps
    const double period = 1.0 / f_rf;
    const double i_dc = 0.4e-3; // 0.4 mA => V_dc_sense = (200+25)*0.4mA = 0.09 V

    // Mode 2 (Ideal bias-tee) + event-clipped lock-in over [1*T, 3*T] with non-commensurate dt!
    CircuitParamsPod p{};
    p.topology = FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL;
    p.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_CURRENT;
    p.rf_enabled = 1;
    p.ideal_bias_tee = 1;
    p.lockin_enabled = 1;
    p.z0_ohm = z0;
    p.r_series_ohm = r_s;
    p.dc_bias_si = i_dc;
    p.rf_v_th_peak_v = v_th_peak;
    p.rf_frequency_hz = f_rf;
    p.rf_phase_rad = 0.0;
    p.lockin_window_start_s = 1.0 * period;
    p.lockin_window_end_s = 3.0 * period;
    p.fl_ext_current_a = 2.5e-3;
    p.v_dc_baseline_v = (200.0 + r_s) * i_dc;
    p.r_p_ref_ohm = 200.0 + r_s;

    CircuitRuntimePod rt{};
    // Solve t = 0
    check(circuit_solve_stage_host(p, rt, 0.0, 0.0, linear_iv, &res, nullptr, 0, nullptr, 0),
          "RF ideal bias-tee init failed");
    check_close(rt.stage.i_field_line_a, 2.5e-3, 1.0e-15, "2T+FL external field-line current");

    // Non-commensurate step dt = period / 63.7 forces exact fractional clipping on both window edges.
    const double dt = period / 63.7;
    double t = 0.0;
    while (t < 3.15 * period) {
        const double t_next = t + dt;
        check(circuit_solve_stage_host(
                  p, rt, t_next, dt, linear_iv, &res, nullptr, 0, nullptr, 0),
              "RF ideal bias-tee step failed");
        commit_accepted_step(p, rt, t, dt, nullptr, 0);
        t = t_next;
    }

    fullmag_mtj_electrical_observables_v1 obs{};
    compute_electrical_observables(p, rt, obs);

    // Exact analytical divider for ideal bias-tee + static resistor:
    // V_sense(t) = (R_j + R_s) * I_dc + V_th_peak * ((R_j + R_s) / (Z0 + R_j + R_s)) * cos(w t)
    // On non-commensurate dt = T / 63.7, event-clipped piecewise-linear trapezoid quadrature of
    // cos(w t) has exact O(dt^3) boundary error (~1.6e-8 V, < 1e-6 of AC amplitude).
    const double expected_ac_sense = v_th_peak * ((200.0 + r_s) / (z0 + 200.0 + r_s));
    check_close(rt.stage.lockin_weight_s, 2.0 * period, 1.0e-22,
                "event-clipped lockin weight must equal exact window duration");
    check_close(obs.spin_diode_rectified_voltage_v, 0.0, 5.0e-8,
                "non-commensurate static resistor must have bounded O(dt^3) rectified leakage");
    check_close(obs.spin_diode_in_phase_v, expected_ac_sense, 1.5e-3 * expected_ac_sense,
                "in-phase AC lock-in amplitude must match analytical divider");
    check_close(obs.spin_diode_quadrature_v, 0.0, 5.0e-8,
                "non-commensurate static resistor must have bounded O(dt^3) quadrature leakage");

    // Commensurate step dt = period / 64.0: periodic trapezoid must cancel DC & quadrature to < 1e-10 V.
    CircuitRuntimePod rt_comm{};
    check(circuit_solve_stage_host(p, rt_comm, 0.0, 0.0, linear_iv, &res, nullptr, 0, nullptr, 0),
          "RF ideal bias-tee commensurate init failed");
    const double dt_comm = period / 64.0;
    for (int s = 0; s < 192; ++s) {
        const double tn = s * dt_comm;
        check(circuit_solve_stage_host(
                  p, rt_comm, tn + dt_comm, dt_comm, linear_iv, &res, nullptr, 0, nullptr, 0),
              "RF ideal bias-tee commensurate step failed");
        commit_accepted_step(p, rt_comm, tn, dt_comm, nullptr, 0);
    }
    fullmag_mtj_electrical_observables_v1 obs_comm{};
    compute_electrical_observables(p, rt_comm, obs_comm);
    check_close(rt_comm.stage.lockin_weight_s, 2.0 * period, 1.0e-22,
                "commensurate lockin weight must equal exact window duration");
    check_close(obs_comm.spin_diode_rectified_voltage_v, 0.0, 1.0e-10,
                "commensurate static resistor must yield zero rectified voltage");
    check_close(obs_comm.spin_diode_quadrature_v, 0.0, 1.0e-10,
                "commensurate static resistor must have zero quadrature leakage");

    // Also verify Mode 1 (finite bias-tee 4x4 DAE) runs cleanly and matches AC divider at high f.
    CircuitParamsPod p_fin = p;
    p_fin.ideal_bias_tee = 0;
    p_fin.bias_tee_c_f = 1.0e-9; // 1 nF => X_C = 0.03 Ohm << 50 Ohm at 5 GHz
    p_fin.bias_tee_l_h = 1.0e-6; // 1 uH => X_L = 31.4 kOhm >> 50 Ohm at 5 GHz
    CircuitRuntimePod rt_fin{};
    check(circuit_solve_stage_host(p_fin, rt_fin, 0.0, 0.0, linear_iv, &res, nullptr, 0, nullptr, 0),
          "Mode 1 finite bias-tee init failed");
    const double dt_fin = period / 64.0;
    for (int s = 0; s < 192; ++s) {
        const double tn = s * dt_fin;
        check(circuit_solve_stage_host(
                  p_fin, rt_fin, tn + dt_fin, dt_fin, linear_iv, &res, nullptr, 0, nullptr, 0),
              "Mode 1 finite bias-tee step failed");
        commit_accepted_step(p_fin, rt_fin, tn, dt_fin, nullptr, 0);
    }
    fullmag_mtj_electrical_observables_v1 obs_fin{};
    compute_electrical_observables(p_fin, rt_fin, obs_fin);
    check_close(obs_fin.spin_diode_in_phase_v, expected_ac_sense, 5.0e-3 * expected_ac_sense,
                "Mode 1 finite bias-tee AC divider match");

    // Verify checkpoint stage state restore round-trip.
    CircuitRuntimePod rt_restored{};
    circuit_restore_stage_state_host(p, rt_restored, rt.stage, nullptr, 0);
    check_close(rt_restored.stage.time_s, rt.stage.time_s, 0.0, "restore time_s");
    check_close(rt_restored.stage.v_c_pad_v, rt.stage.v_c_pad_v, 0.0, "restore v_c_pad_v");
    check_close(rt_restored.stage.lockin_weight_s, rt.stage.lockin_weight_s, 0.0, "restore lockin_weight");
    check_close(rt_restored.stage.lockin_in_phase_acc, rt.stage.lockin_in_phase_acc, 0.0, "restore lockin_ip");
}

} // namespace

int main() {
    verify_abi_layouts_and_constants();
    verify_fail_closed_null_api_calls();
    verify_4t_kelvin_vs_2t_series_resistance();
    verify_zero_parasitic_no_ringing_on_step();
    verify_rc_pad_charging();
    verify_nonlinear_bdr_newton();
    verify_rf_bias_tee_and_event_clipped_lockin();
    std::printf("MTJ M1.2 ABI v1 & ExternalCircuit contract: PASS\n");
    return 0;
}
