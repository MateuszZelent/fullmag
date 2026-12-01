#include "circuit_network.hpp"

#include <cmath>

namespace fullmag {
namespace fdm {
namespace mtj_circuit {

static bool validate_prefix_local(
    const fullmag_abi_prefix_v1 &prefix,
    uint32_t min_size,
    const char *&out_error)
{
    if (prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
        prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
        prefix.struct_size < min_size ||
        prefix.reserved_flags != 0 ||
        prefix.reserved0 != 0) {
        out_error = "mtj_circuit_abi_v1_prefix_mismatch";
        return false;
    }
    if ((prefix.required_features & ~FULLMAG_MTJ_KNOWN_FEATURES_V1) != 0) {
        out_error = "mtj_circuit_abi_v1_unknown_required_feature";
        return false;
    }
    return true;
}

bool circuit_params_from_attach_desc(
    const fullmag_fdm_mtj_circuit_attach_desc_v1 &desc,
    double r_p_ref_4t_ohm,
    double v_breakdown_v,
    CircuitParamsPod &out_params,
    bool &out_abi_error,
    const char *&out_error)
{
    out_abi_error = false;
    out_error = nullptr;

    if (!validate_prefix_local(
            desc.base.prefix,
            static_cast<uint32_t>(sizeof(fullmag_mtj_circuit_desc_v1)),
            out_error)) {
        out_abi_error = true;
        return false;
    }

    const fullmag_mtj_circuit_desc_v1 &b = desc.base;
    if (b.topology > FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA) {
        out_error = "mtj_circuit_invalid_topology";
        return false;
    }
    if (b.dc_source_kind > FULLMAG_MTJ_DC_SOURCE_VOLTAGE) {
        out_error = "mtj_circuit_invalid_dc_source_kind";
        return false;
    }
    if (b.rf_enabled > 1 || b.has_r_load > 1 || desc.ideal_bias_tee > 1 || desc.lockin_enabled > 1) {
        out_abi_error = true;
        out_error = "mtj_circuit_invalid_boolean_flag";
        return false;
    }
    if (!std::isfinite(b.z0_ohm) || !std::isfinite(b.r_series_ohm) ||
        !std::isfinite(b.r_shunt_ohm) || !std::isfinite(b.c_pad_f) ||
        !std::isfinite(b.l_field_line_h) || !std::isfinite(b.bias_tee_c_f) ||
        !std::isfinite(b.bias_tee_l_h) || !std::isfinite(b.r_load_ohm) ||
        !std::isfinite(b.dc_bias_si) || !std::isfinite(b.rf_v_th_peak_v) ||
        !std::isfinite(b.rf_frequency_hz) || !std::isfinite(b.rf_phase_rad) ||
        !std::isfinite(desc.newton_tol_v) || !std::isfinite(desc.lockin_window_start_s) ||
        !std::isfinite(desc.lockin_window_end_s) || !std::isfinite(desc.fl_ext_current_a) ||
        !std::isfinite(desc.v_dc_baseline_v)) {
        out_error = "mtj_circuit_nonfinite_parameter";
        return false;
    }
    if (b.r_series_ohm < 0.0 || b.r_shunt_ohm < 0.0 || b.c_pad_f < 0.0 ||
        b.l_field_line_h < 0.0 || b.bias_tee_c_f < 0.0 || b.bias_tee_l_h < 0.0 ||
        b.r_load_ohm < 0.0) {
        out_error = "mtj_circuit_negative_passive_element";
        return false;
    }
    if (b.rf_enabled != 0 && (b.z0_ohm <= 0.0 || b.rf_frequency_hz < 0.0)) {
        out_error = "mtj_circuit_invalid_rf_source";
        return false;
    }
    if (b.has_r_load != 0 && b.r_load_ohm <= 0.0) {
        out_error = "mtj_circuit_invalid_r_load";
        return false;
    }
    if ((desc.dc_envelope_program_len > 0 && desc.dc_envelope_program == nullptr) ||
        (desc.fl_ext_program_len > 0 && desc.fl_ext_program == nullptr)) {
        out_abi_error = true;
        out_error = "mtj_circuit_null_time_program";
        return false;
    }
    if (desc.dc_envelope_program_len > 0 &&
        fullmag_time_expression_reads_t(desc.dc_envelope_program, desc.dc_envelope_program_len) < 0) {
        out_error = "mtj_circuit_malformed_dc_envelope_program";
        return false;
    }
    if (desc.fl_ext_program_len > 0 &&
        fullmag_time_expression_reads_t(desc.fl_ext_program, desc.fl_ext_program_len) < 0) {
        out_error = "mtj_circuit_malformed_fl_ext_program";
        return false;
    }

    CircuitParamsPod p{};
    p.topology = b.topology;
    p.dc_source_kind = b.dc_source_kind;
    p.rf_enabled = b.rf_enabled;
    p.has_r_load = b.has_r_load;
    p.ideal_bias_tee = desc.ideal_bias_tee;
    p.lockin_enabled = desc.lockin_enabled;
    p.newton_max_iters = (desc.newton_max_iters > 0) ? desc.newton_max_iters : 24u;
    p.z0_ohm = (b.z0_ohm > 0.0) ? b.z0_ohm : 50.0;
    p.r_series_ohm = b.r_series_ohm;
    p.r_shunt_ohm = b.r_shunt_ohm;
    p.c_pad_f = b.c_pad_f;
    p.l_field_line_h = b.l_field_line_h;
    p.bias_tee_c_f = b.bias_tee_c_f;
    p.bias_tee_l_h = b.bias_tee_l_h;
    p.r_load_ohm = b.r_load_ohm;
    p.dc_bias_si = b.dc_bias_si;
    p.rf_v_th_peak_v = b.rf_v_th_peak_v;
    p.rf_frequency_hz = b.rf_frequency_hz;
    p.rf_phase_rad = b.rf_phase_rad;
    p.newton_tol_v = (desc.newton_tol_v > 0.0) ? desc.newton_tol_v : 1.0e-12;
    p.lockin_window_start_s = desc.lockin_window_start_s;
    p.lockin_window_end_s = desc.lockin_window_end_s;
    p.fl_ext_current_a = desc.fl_ext_current_a;
    p.v_dc_baseline_v = desc.v_dc_baseline_v;
    p.r_p_ref_ohm = r_p_ref_4t_ohm + effective_r_series(p);
    p.v_breakdown_v = v_breakdown_v;

    out_params = p;
    return true;
}

bool circuit_solve_stage_host(
    const CircuitParamsPod &p,
    CircuitRuntimePod &rt,
    double t_stage,
    double dt_stage,
    MtjIvCallback eval_iv,
    void *user_data,
    const double *dc_prog,
    uint64_t dc_len,
    const double *fl_prog,
    uint64_t fl_len)
{
    if (eval_iv == nullptr) {
        return false;
    }

    const uint32_t max_iters = (p.newton_max_iters > 0) ? p.newton_max_iters : 24u;
    const double tol_v = (p.newton_tol_v > 0.0) ? p.newton_tol_v : 1.0e-12;

    const bool just_initialized = (rt.initialized == 0);
    if (just_initialized) {
        double i0 = 0.0;
        double g0 = 0.0;
        eval_iv(user_data, 0.0, i0, g0);
        if (!(g0 > 0.0) || !std::isfinite(g0)) {
            return false;
        }
        initialize_dc_equilibrium(p, rt, t_stage, g0, dc_prog, dc_len, fl_prog, fl_len);
        // Refine exact nonlinear DC steady state (v_s = 0, d/dt = 0) before holding
        // differential states (c_pad, l_fl, bias_tee) at t_stage.
        bool dc_conv = false;
        for (uint32_t iter = 0; iter < max_iters; ++iter) {
            double i_dc_cur = 0.0;
            double g_dc_cur = 0.0;
            eval_iv(user_data, rt.y_stage[0], i_dc_cur, g_dc_cur);
            if (!std::isfinite(i_dc_cur) || !std::isfinite(g_dc_cur) || !(g_dc_cur > 0.0)) {
                return false;
            }
            const CircuitNewtonStepResult dc_step = perform_stage_newton_step(
                p, rt, t_stage, 0.0, i_dc_cur, g_dc_cur, dc_prog, dc_len, 2.0, true);
            if (dc_step.singular) {
                return false;
            }
            double i_dc_post = 0.0;
            double g_dc_post = 0.0;
            eval_iv(user_data, rt.y_stage[0], i_dc_post, g_dc_post);
            if (!std::isfinite(i_dc_post) || !std::isfinite(g_dc_post) || !(g_dc_post > 0.0)) {
                return false;
            }
            const double dc_drive = eval_dc_drive(p, dc_prog, dc_len, t_stage);
            int dc_dim = 2;
            double dc_m[4];
            double dc_df[4][4];
            double dc_vnode = 0.0;
            evaluate_dae_system(
                p, rt.y_stage, i_dc_post, g_dc_post, 0.0, dc_drive,
                dc_dim, dc_m, rt.f_stage, dc_df, dc_vnode, true);
            rt.y_stage[3] = rt.y_stage[1];
            rt.y_stage[2] = -dc_vnode;
            rt.stage_v_node = dc_vnode;
            double dc_res = 0.0;
            for (int i = 0; i < dc_dim; ++i) {
                if (std::fabs(rt.f_stage[i]) > dc_res) {
                    dc_res = std::fabs(rt.f_stage[i]);
                }
            }
            if (dc_step.dv_junc <= tol_v && dc_res <= 1.0e-12) {
                dc_conv = true;
                break;
            }
        }
        if (!dc_conv) {
            return false;
        }
        for (int i = 0; i < 4; ++i) {
            rt.y_n[i] = rt.y_stage[i];
            rt.f_n[i] = rt.f_stage[i];
        }
        rt.t_n = t_stage;
        rt.v_node_n = rt.stage_v_node;
        rt.v_sense_n = (p.topology == FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL)
            ? rt.y_n[0]
            : rt.stage_v_node;
        rt.i_tot_n = rt.y_n[1];
        rt.bdf1_next_step = 1;
        rt.initialized = 1;
    }

    // Start stage iterate from accepted y_n
    for (int i = 0; i < 4; ++i) {
        rt.y_stage[i] = rt.y_n[i];
    }

    bool converged = false;
    double i_mtj = 0.0;
    double g_tan = 0.0;

    for (uint32_t iter = 0; iter < max_iters; ++iter) {
        eval_iv(user_data, rt.y_stage[0], i_mtj, g_tan);
        if (!std::isfinite(i_mtj) || !std::isfinite(g_tan) || !(g_tan > 0.0)) {
            rt.last_converged = 0;
            return false;
        }
        const CircuitNewtonStepResult step = perform_stage_newton_step(
            p, rt, t_stage, dt_stage, i_mtj, g_tan, dc_prog, dc_len, 2.0);
        rt.last_newton_iters = iter + 1;
        if (step.singular) {
            rt.last_converged = 0;
            return false;
        }
        // Re-evaluate exact nonlinear I(V_junc) at the updated voltage to verify true residual
        double i_post = 0.0;
        double g_post = 0.0;
        eval_iv(user_data, rt.y_stage[0], i_post, g_post);
        if (!std::isfinite(i_post) || !std::isfinite(g_post) || !(g_post > 0.0)) {
            rt.last_converged = 0;
            return false;
        }
        const double v_s = eval_rf_source(p, t_stage);
        const double dc_drive = eval_dc_drive(p, dc_prog, dc_len, t_stage);
        int dim = 2;
        double m_diag[4];
        double df[4][4];
        double v_node_post = 0.0;
        evaluate_dae_system(
            p, rt.y_stage, i_post, g_post, v_s, dc_drive, dim, m_diag, rt.f_stage, df, v_node_post);
        const bool use_bdf1 = (rt.bdf1_next_step != 0 || rt.initialized == 0);
        double true_res = 0.0;
        for (int i = 0; i < dim; ++i) {
            double ri = 0.0;
            double row_scale = 1.0;
            const bool ideal_v_clamp_row0 =
                (i == 0 && dt_stage <= 0.0 && m_diag[1] == 0.0 && df[1][1] == 0.0);
            if (m_diag[i] > 0.0 && !ideal_v_clamp_row0) {
                if (dt_stage <= 0.0) {
                    ri = rt.y_stage[i] - rt.y_n[i];
                } else if (use_bdf1) {
                    const double inv_dt = m_diag[i] / dt_stage;
                    ri = inv_dt * (rt.y_stage[i] - rt.y_n[i]) - rt.f_stage[i];
                    row_scale = std::fmax(1.0, inv_dt * std::fmax(std::fabs(rt.y_stage[i]), std::fabs(rt.y_n[i])));
                } else {
                    const double inv_dt = m_diag[i] / dt_stage;
                    ri = inv_dt * (rt.y_stage[i] - rt.y_n[i]) -
                         0.5 * (rt.f_stage[i] + rt.f_n[i]);
                    row_scale = std::fmax(1.0, inv_dt * std::fmax(std::fabs(rt.y_stage[i]), std::fabs(rt.y_n[i])));
                }
            } else {
                ri = -rt.f_stage[i];
            }
            const double scaled = std::fabs(ri) / row_scale;
            if (scaled > true_res) {
                true_res = scaled;
            }
        }
        rt.stage_v_node = v_node_post;
        rt.last_kcl_kvl_residual = true_res;
        i_mtj = i_post;
        g_tan = g_post;
        if (step.dv_junc <= tol_v && true_res <= 1.0e-12) {
            converged = true;
            break;
        }
    }

    rt.last_converged = converged ? 1u : 0u;
    if (!converged) {
        return false;
    }

    const double v_junc = rt.y_stage[0];
    const double i_tot = rt.y_stage[1];
    const double r_s = effective_r_series(p);
    const double g_chord = (std::fabs(v_junc) > 1.0e-18) ? (i_mtj / v_junc) : g_tan;
    const double joule = v_junc * i_mtj + r_s * i_tot * i_tot;
    sync_stage_record(
        p, rt, t_stage, i_mtj, g_chord, std::fabs(v_junc), joule, fl_prog, fl_len);
    if (just_initialized && dt_stage <= 0.0) {
        for (int i = 0; i < 4; ++i) {
            rt.y_n[i] = rt.y_stage[i];
            rt.f_n[i] = rt.f_stage[i];
        }
        rt.t_n = t_stage;
        rt.v_sense_n = rt.stage.v_mtj_v;
        rt.v_node_n = rt.stage_v_node;
        rt.i_tot_n = rt.y_stage[1];
    }
    return true;
}

void circuit_restore_stage_state_host(
    const CircuitParamsPod &p,
    CircuitRuntimePod &rt,
    const fullmag_mtj_circuit_stage_state_v1 &state,
    const double *dc_prog,
    uint64_t dc_len)
{
    rt.stage = state;
    rt.y_n[0] = state.v_c_pad_v;
    const double r_s = effective_r_series(p);
    rt.y_n[1] = state.i_l_field_line_a;
    rt.y_n[2] = state.v_c_bias_tee_v;
    rt.y_n[3] = state.i_l_bias_tee_a;
    for (int i = 0; i < 4; ++i) {
        rt.y_stage[i] = rt.y_n[i];
    }
    const double v_s = eval_rf_source(p, state.time_s);
    const double dc_drive = eval_dc_drive(p, dc_prog, dc_len, state.time_s);
    const double g_est = (state.r_mtj_ohm > r_s)
        ? (1.0 / (state.r_mtj_ohm - r_s))
        : ((state.g_mtj_s > 0.0) ? state.g_mtj_s : 1.0);
    int dim = 2;
    double m_diag[4];
    double df[4][4];
    double v_node = 0.0;
    evaluate_dae_system(
        p, rt.y_n, state.i_mtj_a, g_est, v_s, dc_drive, dim, m_diag, rt.f_n, df, v_node);
    for (int i = 0; i < 4; ++i) {
        rt.f_stage[i] = rt.f_n[i];
    }
    rt.t_n = state.time_s;
    rt.v_sense_n = state.v_mtj_v;
    rt.v_node_n = v_node;
    rt.i_tot_n = rt.y_n[1];
    rt.stage_v_node = v_node;
    rt.stage_joule_power_w = state.v_c_pad_v * state.i_mtj_a + r_s * rt.y_n[1] * rt.y_n[1];
    rt.cycle_t_elapsed_s = 0.0;
    rt.cycle_v_node_acc = 0.0;
    rt.cycle_i_tot_acc = 0.0;
    rt.bdf1_next_step = 1;
    rt.initialized = 1;
    rt.last_kcl_kvl_residual = 0.0;
    rt.last_dv_junc = 0.0;
    rt.last_converged = 1;
}

} // namespace mtj_circuit
} // namespace fdm
} // namespace fullmag
