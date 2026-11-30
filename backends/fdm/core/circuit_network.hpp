#ifndef FULLMAG_FDM_CORE_CIRCUIT_NETWORK_HPP
#define FULLMAG_FDM_CORE_CIRCUIT_NETWORK_HPP

#include <cmath>
#include <cstdint>
#include <cstring>

#include "fullmag_time_expression.h"
#include "mtj_abi_v1.h"

#ifdef __CUDACC__
#define FULLMAG_CIRCUIT_HD __host__ __device__
#else
#define FULLMAG_CIRCUIT_HD
#endif

namespace fullmag {
namespace fdm {
namespace mtj_circuit {

inline constexpr double kPi = 3.141592653589793238462643383279502884;

/// Trivially copyable circuit parameter pod shared by host and device code.
struct CircuitParamsPod {
    uint32_t topology = FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL;
    uint32_t dc_source_kind = FULLMAG_MTJ_DC_SOURCE_NONE;
    uint32_t rf_enabled = 0;
    uint32_t has_r_load = 0;
    uint32_t ideal_bias_tee = 1;
    uint32_t lockin_enabled = 0;
    uint32_t newton_max_iters = 24;
    uint32_t reserved0 = 0;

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
    double r_p_ref_ohm = 0.0;
    double v_breakdown_v = 0.0;
};

/// Device-resident / rollback-capable circuit state pod.
struct CircuitRuntimePod {
    fullmag_mtj_circuit_stage_state_v1 stage{};
    /// Accepted endpoint state y_n = [V_junc, I_tot, V_C, I_dc].
    double y_n[4] = {0.0, 0.0, 0.0, 0.0};
    /// Accepted endpoint RHS F(y_n, t_n) for implicit trapezoidal integration.
    double f_n[4] = {0.0, 0.0, 0.0, 0.0};
    /// Active working stage iterate y_s = [V_junc, I_tot, V_C, I_dc].
    double y_stage[4] = {0.0, 0.0, 0.0, 0.0};
    /// Active stage RHS F(y_s, t_s) cached to become f_n on step acceptance.
    double f_stage[4] = {0.0, 0.0, 0.0, 0.0};
    double t_n = 0.0;
    double v_sense_n = 0.0;
    double v_node_n = 0.0;
    double i_tot_n = 0.0;
    double stage_v_node = 0.0;
    double stage_joule_power_w = 0.0;
    double cycle_t_elapsed_s = 0.0;
    double cycle_v_node_acc = 0.0;
    double cycle_i_tot_acc = 0.0;
    double last_kcl_kvl_residual = 0.0;
    double last_dv_junc = 0.0;
    uint32_t bdf1_next_step = 1;
    uint32_t initialized = 0;
    uint32_t last_newton_iters = 0;
    uint32_t last_converged = 1;
};

/// Result of a single damped Newton circuit step at fixed (I_MTJ, G_tan).
struct CircuitNewtonStepResult {
    double dv_junc = 0.0;
    double dv_junc_signed = 0.0;
    double max_residual = 0.0;
    double v_node = 0.0;
    bool singular = false;
};

/// Device-safe mirror of fullmag_time_expression_eval (fullmag_time_expr.v1).
FULLMAG_CIRCUIT_HD inline double eval_time_program(
    const double *code,
    uint64_t len,
    double t_s)
{
    if (code == nullptr || len == 0) {
        return 1.0;
    }
    double stack[FULLMAG_TIME_EXPRESSION_MAX_STACK];
    uint64_t depth = 0;
    uint64_t cursor = 0;
    while (cursor < len) {
        const double word = code[cursor++];
        if (!(word >= 0.0 && word <= static_cast<double>(FULLMAG_TIME_OP_HEAVISIDE)) ||
            word != floor(word)) {
            return NAN;
        }
        const int opcode = static_cast<int>(word);
        switch (opcode) {
        case FULLMAG_TIME_OP_RETURN:
            return (depth == 1 && cursor == len) ? stack[0] : NAN;
        case FULLMAG_TIME_OP_PUSH:
        case FULLMAG_TIME_OP_LOAD_T:
            if (depth == FULLMAG_TIME_EXPRESSION_MAX_STACK) {
                return NAN;
            }
            if (opcode == FULLMAG_TIME_OP_PUSH) {
                if (cursor == len) {
                    return NAN;
                }
                stack[depth++] = code[cursor++];
            } else {
                stack[depth++] = t_s;
            }
            break;
        case FULLMAG_TIME_OP_ADD:
        case FULLMAG_TIME_OP_SUB:
        case FULLMAG_TIME_OP_MUL:
        case FULLMAG_TIME_OP_DIV:
        case FULLMAG_TIME_OP_POW:
        case FULLMAG_TIME_OP_ATAN2:
        case FULLMAG_TIME_OP_MIN:
        case FULLMAG_TIME_OP_MAX: {
            if (depth < 2) {
                return NAN;
            }
            const double right = stack[depth - 1];
            const double left = stack[depth - 2];
            depth -= 1;
            double result = 0.0;
            switch (opcode) {
            case FULLMAG_TIME_OP_ADD: result = left + right; break;
            case FULLMAG_TIME_OP_SUB: result = left - right; break;
            case FULLMAG_TIME_OP_MUL: result = left * right; break;
            case FULLMAG_TIME_OP_DIV: result = left / right; break;
            case FULLMAG_TIME_OP_POW: result = pow(left, right); break;
            case FULLMAG_TIME_OP_ATAN2: result = atan2(left, right); break;
            case FULLMAG_TIME_OP_MIN: result = fmin(left, right); break;
            default: result = fmax(left, right); break;
            }
            stack[depth - 1] = result;
            break;
        }
        default: {
            if (depth < 1) {
                return NAN;
            }
            double value = stack[depth - 1];
            switch (opcode) {
            case FULLMAG_TIME_OP_NEG: value = -value; break;
            case FULLMAG_TIME_OP_SIN: value = sin(value); break;
            case FULLMAG_TIME_OP_COS: value = cos(value); break;
            case FULLMAG_TIME_OP_TAN: value = tan(value); break;
            case FULLMAG_TIME_OP_ASIN: value = asin(value); break;
            case FULLMAG_TIME_OP_ACOS: value = acos(value); break;
            case FULLMAG_TIME_OP_ATAN: value = atan(value); break;
            case FULLMAG_TIME_OP_SINH: value = sinh(value); break;
            case FULLMAG_TIME_OP_COSH: value = cosh(value); break;
            case FULLMAG_TIME_OP_TANH: value = tanh(value); break;
            case FULLMAG_TIME_OP_EXP: value = exp(value); break;
            case FULLMAG_TIME_OP_LOG: value = log(value); break;
            case FULLMAG_TIME_OP_SQRT: value = sqrt(value); break;
            case FULLMAG_TIME_OP_HEAVISIDE:
                value = !isfinite(value) ? NAN
                      : (value == 0.0 ? 0.5 : (value > 0.0 ? 1.0 : 0.0));
                break;
            default: value = fabs(value); break;
            }
            stack[depth - 1] = value;
            break;
        }
        }
    }
    return NAN;
}

FULLMAG_CIRCUIT_HD inline int circuit_mode(const CircuitParamsPod &p) {
    if (p.rf_enabled == 0) {
        return 3; // Pure DC
    }
    if (p.ideal_bias_tee == 0 && p.bias_tee_c_f > 0.0 && p.bias_tee_l_h > 0.0) {
        return 1; // Finite bias-tee 4x4 DAE
    }
    return 2; // Ideal bias-tee 2x2 DAE + cycle-synchronous update
}

FULLMAG_CIRCUIT_HD inline double effective_r_series(const CircuitParamsPod &p) {
    return (p.topology == FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL) ? 0.0 : p.r_series_ohm;
}

FULLMAG_CIRCUIT_HD inline double eval_rf_source(const CircuitParamsPod &p, double t_s) {
    if (p.rf_enabled == 0) {
        return 0.0;
    }
    return p.rf_v_th_peak_v * cos(2.0 * kPi * p.rf_frequency_hz * t_s + p.rf_phase_rad);
}

FULLMAG_CIRCUIT_HD inline double eval_dc_drive(
    const CircuitParamsPod &p,
    const double *dc_prog,
    uint64_t dc_len,
    double t_s)
{
    if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_NONE) {
        return 0.0;
    }
    const double mult = (dc_prog != nullptr && dc_len > 0)
        ? eval_time_program(dc_prog, dc_len, t_s)
        : 1.0;
    return p.dc_bias_si * mult;
}

FULLMAG_CIRCUIT_HD inline double eval_fl_ext_current(
    const CircuitParamsPod &p,
    const double *fl_prog,
    uint64_t fl_len,
    double t_s)
{
    if (p.topology != FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL) {
        return 0.0;
    }
    const double mult = (fl_prog != nullptr && fl_len > 0)
        ? eval_time_program(fl_prog, fl_len, t_s)
        : 1.0;
    return p.fl_ext_current_a * mult;
}

/// Evaluate DAE mass diagonal M[0..dim-1], RHS F[0..dim-1], Jacobian dF[dim][dim], and V_node.
FULLMAG_CIRCUIT_HD inline void evaluate_dae_system(
    const CircuitParamsPod &p,
    const double y[4],
    double i_mtj,
    double g_tan,
    double v_s,
    double dc_drive,
    int &out_dim,
    double out_m[4],
    double out_f[4],
    double out_df[4][4],
    double &out_v_node,
    bool force_dc_steady = false)
{
    const int mode = force_dc_steady ? 3 : circuit_mode(p);
    const double r_s = effective_r_series(p);
    const double g_p_shunt = (p.r_shunt_ohm > 0.0) ? (1.0 / p.r_shunt_ohm) : 0.0;
    const double r_load_opt = (p.has_r_load != 0 && p.r_load_ohm > 0.0) ? p.r_load_ohm : 0.0;

    for (int i = 0; i < 4; ++i) {
        out_m[i] = 0.0;
        out_f[i] = 0.0;
        for (int j = 0; j < 4; ++j) {
            out_df[i][j] = 0.0;
        }
    }

    const double v_junc = y[0];
    const double i_tot = y[1];
    const double v_c = y[2];
    const double i_dc = y[3];

    if (mode == 1) {
        out_dim = 4;
        const double v_node = v_s - p.z0_ohm * (i_tot - i_dc) - v_c;
        out_v_node = v_node;

        out_m[0] = p.c_pad_f;
        out_f[0] = i_tot - i_mtj - g_p_shunt * v_junc;
        out_df[0][0] = -(g_tan + g_p_shunt);
        out_df[0][1] = 1.0;

        out_m[1] = p.l_field_line_h;
        out_f[1] = v_node - v_junc - r_s * i_tot;
        out_df[1][0] = -1.0;
        out_df[1][1] = -(p.z0_ohm + r_s);
        out_df[1][2] = -1.0;
        out_df[1][3] = p.z0_ohm;

        out_m[2] = p.bias_tee_c_f;
        out_f[2] = i_tot - i_dc;
        out_df[2][1] = 1.0;
        out_df[2][3] = -1.0;

        if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_CURRENT && p.has_r_load == 0) {
            out_m[3] = 0.0;
            out_f[3] = i_dc - dc_drive;
            out_df[3][3] = 1.0;
        } else if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_CURRENT && p.has_r_load != 0) {
            out_m[3] = p.bias_tee_l_h;
            out_f[3] = r_load_opt * (dc_drive - i_dc) - v_node;
            out_df[3][1] = p.z0_ohm;
            out_df[3][2] = 1.0;
            out_df[3][3] = -(r_load_opt + p.z0_ohm);
        } else if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_VOLTAGE) {
            out_m[3] = p.bias_tee_l_h;
            out_f[3] = dc_drive - r_load_opt * i_dc - v_node;
            out_df[3][1] = p.z0_ohm;
            out_df[3][2] = 1.0;
            out_df[3][3] = -(r_load_opt + p.z0_ohm);
        } else if (p.has_r_load == 0) {
            out_m[3] = 0.0;
            out_f[3] = i_dc;
            out_df[3][3] = 1.0;
        } else {
            out_m[3] = p.bias_tee_l_h;
            out_f[3] = -r_load_opt * i_dc - v_node;
            out_df[3][1] = p.z0_ohm;
            out_df[3][2] = 1.0;
            out_df[3][3] = -(r_load_opt + p.z0_ohm);
        }
    } else if (mode == 2) {
        out_dim = 2;
        const double v_node = v_s - p.z0_ohm * (i_tot - i_dc) - v_c;
        out_v_node = v_node;

        out_m[0] = p.c_pad_f;
        out_f[0] = i_tot - i_mtj - g_p_shunt * v_junc;
        out_df[0][0] = -(g_tan + g_p_shunt);
        out_df[0][1] = 1.0;

        out_m[1] = p.l_field_line_h;
        out_f[1] = v_node - v_junc - r_s * i_tot;
        out_df[1][0] = -1.0;
        out_df[1][1] = -(p.z0_ohm + r_s);
    } else {
        out_dim = 2;
        out_m[0] = force_dc_steady ? 0.0 : p.c_pad_f;
        out_f[0] = i_tot - i_mtj - g_p_shunt * v_junc;
        out_df[0][0] = -(g_tan + g_p_shunt);
        out_df[0][1] = 1.0;

        const double l_dc = p.l_field_line_h + p.bias_tee_l_h;
        const double frac = (l_dc > 0.0 && !force_dc_steady) ? (p.l_field_line_h / l_dc) : 0.0;
        if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_CURRENT && p.has_r_load == 0) {
            out_m[1] = 0.0;
            out_f[1] = i_tot - dc_drive;
            out_df[1][1] = 1.0;
            out_v_node = v_junc + r_s * i_tot;
        } else if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_CURRENT && p.has_r_load != 0) {
            const double f1 = r_load_opt * (dc_drive - i_tot) - v_junc - r_s * i_tot;
            out_m[1] = force_dc_steady ? 0.0 : l_dc;
            out_f[1] = f1;
            out_df[1][0] = -1.0;
            out_df[1][1] = -(r_load_opt + r_s);
            out_v_node = v_junc + r_s * i_tot + frac * f1;
        } else if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_VOLTAGE) {
            const double f1 = dc_drive - (r_s + r_load_opt) * i_tot - v_junc;
            out_m[1] = force_dc_steady ? 0.0 : l_dc;
            out_f[1] = f1;
            out_df[1][0] = -1.0;
            out_df[1][1] = -(r_s + r_load_opt);
            out_v_node = v_junc + r_s * i_tot + frac * f1;
        } else if (p.has_r_load == 0) {
            out_m[1] = 0.0;
            out_f[1] = i_tot;
            out_df[1][1] = 1.0;
            out_v_node = v_junc + r_s * i_tot;
        } else {
            const double f1 = -r_load_opt * i_tot - v_junc - r_s * i_tot;
            out_m[1] = force_dc_steady ? 0.0 : l_dc;
            out_f[1] = f1;
            out_df[1][0] = -1.0;
            out_df[1][1] = -(r_load_opt + r_s);
            out_v_node = v_junc + r_s * i_tot + frac * f1;
        }
    }
}

/// Partial-pivoted Gaussian elimination for small dense systems (dim <= 4).
FULLMAG_CIRCUIT_HD inline bool solve_small_linear(
    int dim,
    const double a_in[4][4],
    const double b_in[4],
    double x_out[4])
{
    double a[4][4];
    double b[4];
    for (int i = 0; i < dim; ++i) {
        b[i] = b_in[i];
        x_out[i] = 0.0;
        for (int j = 0; j < dim; ++j) {
            a[i][j] = a_in[i][j];
        }
    }
    for (int col = 0; col < dim; ++col) {
        int pivot = col;
        double max_abs = fabs(a[col][col]);
        for (int row = col + 1; row < dim; ++row) {
            const double val = fabs(a[row][col]);
            if (val > max_abs) {
                max_abs = val;
                pivot = row;
            }
        }
        if (!(max_abs > 1.0e-30) || !isfinite(max_abs)) {
            return false;
        }
        if (pivot != col) {
            for (int j = col; j < dim; ++j) {
                const double tmp = a[col][j];
                a[col][j] = a[pivot][j];
                a[pivot][j] = tmp;
            }
            const double tmp_b = b[col];
            b[col] = b[pivot];
            b[pivot] = tmp_b;
        }
        const double inv_piv = 1.0 / a[col][col];
        for (int row = col + 1; row < dim; ++row) {
            const double factor = a[row][col] * inv_piv;
            a[row][col] = 0.0;
            for (int j = col + 1; j < dim; ++j) {
                a[row][j] -= factor * a[col][j];
            }
            b[row] -= factor * b[col];
        }
    }
    for (int i = dim - 1; i >= 0; --i) {
        double sum = b[i];
        for (int j = i + 1; j < dim; ++j) {
            sum -= a[i][j] * x_out[j];
        }
        x_out[i] = sum / a[i][i];
        if (!isfinite(x_out[i])) {
            return false;
        }
    }
    return true;
}

/// Perform one index-1 DAE Newton step on runtime.y_stage at stage time t_stage = t_n + dt_stage.
/// Differential rows (M_ii > 0): held at dt_stage == 0, BDF1 if use_bdf1, else trapezoidal.
/// Algebraic rows (M_ii == 0): ALWAYS enforced purely at stage time (eliminates (-1)^n ringing).
/// When force_dc_steady == true: solves pure DC steady state (v_s = 0, d/dt = 0) across all rows.
FULLMAG_CIRCUIT_HD inline CircuitNewtonStepResult perform_stage_newton_step(
    const CircuitParamsPod &p,
    CircuitRuntimePod &rt,
    double t_stage,
    double dt_stage,
    double i_mtj,
    double g_tan,
    const double *dc_prog,
    uint64_t dc_len,
    double max_dv_clamp = 0.0,
    bool force_dc_steady = false)
{
    CircuitNewtonStepResult res{};
    const double v_s = force_dc_steady ? 0.0 : eval_rf_source(p, t_stage);
    const double dc_drive = eval_dc_drive(p, dc_prog, dc_len, t_stage);

    int dim = 2;
    double m_diag[4];
    double f_cur[4];
    double df[4][4];
    double v_node = 0.0;

    evaluate_dae_system(
        p, rt.y_stage, i_mtj, g_tan, v_s, dc_drive, dim, m_diag, f_cur, df, v_node, force_dc_steady);

    const bool use_bdf1 = (rt.bdf1_next_step != 0 || rt.initialized == 0);
    double r_vec[4] = {0.0, 0.0, 0.0, 0.0};
    double jac[4][4];
    for (int i = 0; i < 4; ++i) {
        for (int j = 0; j < 4; ++j) {
            jac[i][j] = 0.0;
        }
    }

    double max_res = 0.0;
    for (int i = 0; i < dim; ++i) {
        const bool ideal_v_clamp_row0 =
            (i == 0 && !force_dc_steady && dt_stage <= 0.0 && m_diag[1] == 0.0 && df[1][1] == 0.0);
        if (!force_dc_steady && m_diag[i] > 0.0 && !ideal_v_clamp_row0) {
            if (dt_stage <= 0.0) {
                r_vec[i] = rt.y_stage[i] - rt.y_n[i];
                jac[i][i] = 1.0;
            } else if (use_bdf1) {
                const double inv_dt = m_diag[i] / dt_stage;
                r_vec[i] = inv_dt * (rt.y_stage[i] - rt.y_n[i]) - f_cur[i];
                for (int j = 0; j < dim; ++j) {
                    jac[i][j] = ((i == j) ? inv_dt : 0.0) - df[i][j];
                }
            } else {
                const double inv_dt = m_diag[i] / dt_stage;
                r_vec[i] = inv_dt * (rt.y_stage[i] - rt.y_n[i]) - 0.5 * (f_cur[i] + rt.f_n[i]);
                for (int j = 0; j < dim; ++j) {
                    jac[i][j] = ((i == j) ? inv_dt : 0.0) - 0.5 * df[i][j];
                }
            }
        } else {
            r_vec[i] = -f_cur[i];
            for (int j = 0; j < dim; ++j) {
                jac[i][j] = -df[i][j];
            }
        }
        const double abs_r = fabs(r_vec[i]);
        if (abs_r > max_res) {
            max_res = abs_r;
        }
    }

    double neg_r[4] = {-r_vec[0], -r_vec[1], -r_vec[2], -r_vec[3]};
    double dy[4] = {0.0, 0.0, 0.0, 0.0};
    if (!solve_small_linear(dim, jac, neg_r, dy)) {
        res.singular = true;
        res.max_residual = max_res;
        res.v_node = v_node;
        return res;
    }

    double alpha = 1.0;
    if (max_dv_clamp > 0.0 && fabs(dy[0]) > max_dv_clamp) {
        alpha = max_dv_clamp / fabs(dy[0]);
    }
    for (int i = 0; i < dim; ++i) {
        rt.y_stage[i] += alpha * dy[i];
    }

    // Recompute stage RHS f_stage and exact v_node at updated y_stage using linearized I_MTJ + G_tan * dy0
    const double i_mtj_upd = i_mtj + g_tan * (alpha * dy[0]);
    int dim_post = 2;
    double m_post[4];
    double df_post[4][4];
    evaluate_dae_system(
        p, rt.y_stage, i_mtj_upd, g_tan, v_s, dc_drive,
        dim_post, m_post, rt.f_stage, df_post, v_node, force_dc_steady);

    const int mode = force_dc_steady ? 3 : circuit_mode(p);
    if (mode == 3) {
        rt.y_stage[3] = rt.y_stage[1];
        rt.y_stage[2] = -v_node;
    }

    double post_max_res = 0.0;
    for (int i = 0; i < dim_post; ++i) {
        double ri = 0.0;
        double row_scale = 1.0;
        const bool ideal_v_clamp_row0 =
            (i == 0 && !force_dc_steady && dt_stage <= 0.0 && m_post[1] == 0.0 && df_post[1][1] == 0.0);
        if (!force_dc_steady && m_post[i] > 0.0 && !ideal_v_clamp_row0) {
            if (dt_stage <= 0.0) {
                ri = rt.y_stage[i] - rt.y_n[i];
            } else if (use_bdf1) {
                const double inv_dt = m_post[i] / dt_stage;
                ri = inv_dt * (rt.y_stage[i] - rt.y_n[i]) - rt.f_stage[i];
                row_scale = fmax(1.0, inv_dt * fmax(fabs(rt.y_stage[i]), fabs(rt.y_n[i])));
            } else {
                const double inv_dt = m_post[i] / dt_stage;
                ri = inv_dt * (rt.y_stage[i] - rt.y_n[i]) - 0.5 * (rt.f_stage[i] + rt.f_n[i]);
                row_scale = fmax(1.0, inv_dt * fmax(fabs(rt.y_stage[i]), fabs(rt.y_n[i])));
            }
        } else {
            ri = -rt.f_stage[i];
        }
        const double abs_ri = fabs(ri) / row_scale;
        if (abs_ri > post_max_res) {
            post_max_res = abs_ri;
        }
    }

    rt.stage_v_node = v_node;
    rt.last_kcl_kvl_residual = post_max_res;
    rt.last_dv_junc = fabs(alpha * dy[0]);

    res.dv_junc = fabs(alpha * dy[0]);
    res.dv_junc_signed = alpha * dy[0];
    res.max_residual = post_max_res;
    res.v_node = v_node;
    res.singular = false;
    return res;
}

/// Synchronize frozen §5.1 stage record from working stage iterate y_stage.
FULLMAG_CIRCUIT_HD inline void sync_stage_record(
    const CircuitParamsPod &p,
    CircuitRuntimePod &rt,
    double t_stage,
    double i_mtj,
    double g_barrier_chord,
    double max_barrier_voltage_v,
    double joule_power_w,
    const double *fl_prog,
    uint64_t fl_len)
{
    const double r_s = effective_r_series(p);
    const double v_junc = rt.y_stage[0];
    const double i_tot = rt.y_stage[1];
    const double v_c = rt.y_stage[2];
    const double i_dc = rt.y_stage[3];

    const double g_bar = (g_barrier_chord > 0.0 && isfinite(g_barrier_chord))
        ? g_barrier_chord
        : ((fabs(v_junc) > 1.0e-18) ? fabs(i_mtj / v_junc) : 0.0);
    const double r_4t = (g_bar > 0.0) ? (1.0 / g_bar) : 0.0;
    const double r_mtj = r_4t + r_s;
    const double g_mtj = g_bar;

    double i_fl = 0.0;
    if (p.topology == FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA) {
        i_fl = i_tot;
    } else if (p.topology == FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL) {
        i_fl = eval_fl_ext_current(p, fl_prog, fl_len, t_stage);
    }

    rt.stage.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    rt.stage.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    rt.stage.prefix.struct_size =
        static_cast<uint32_t>(sizeof(fullmag_mtj_circuit_stage_state_v1));
    rt.stage.prefix.reserved_flags = 0;
    rt.stage.prefix.required_features = FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE;
    rt.stage.prefix.reserved0 = 0;

    rt.stage.time_s = t_stage;
    rt.stage.v_c_pad_v = v_junc;
    rt.stage.v_c_bias_tee_v = v_c;
    rt.stage.i_l_bias_tee_a = i_dc;
    rt.stage.i_l_field_line_a = i_tot;
    rt.stage.v_mtj_v =
        (p.topology == FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL) ? v_junc : rt.stage_v_node;
    rt.stage.i_mtj_a = i_mtj;
    rt.stage.i_field_line_a = i_fl;
    rt.stage.r_mtj_ohm = r_mtj;
    rt.stage.g_mtj_s = g_mtj;
    rt.stage.max_barrier_voltage_v = max_barrier_voltage_v;
    rt.stage_joule_power_w = joule_power_w;
}

/// Initialize DC steady state at t = t0 when no explicit initial_state was provided.
FULLMAG_CIRCUIT_HD inline void initialize_dc_equilibrium(
    const CircuitParamsPod &p,
    CircuitRuntimePod &rt,
    double t0,
    double g_mtj_0,
    const double *dc_prog,
    uint64_t dc_len,
    const double *fl_prog,
    uint64_t fl_len)
{
    const double r_s = effective_r_series(p);
    const double g_p_shunt = (p.r_shunt_ohm > 0.0) ? (1.0 / p.r_shunt_ohm) : 0.0;
    const double g_tot = g_mtj_0 + g_p_shunt;
    const double r_load_opt = (p.has_r_load != 0 && p.r_load_ohm > 0.0) ? p.r_load_ohm : 0.0;
    const double dc_drive = eval_dc_drive(p, dc_prog, dc_len, t0);

    double v_junc = 0.0;
    double i_tot = 0.0;
    double v_node = 0.0;

    if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_CURRENT) {
        if (p.has_r_load == 0) {
            i_tot = dc_drive;
            v_junc = (g_tot > 0.0) ? (i_tot / g_tot) : 0.0;
            v_node = v_junc + r_s * i_tot;
        } else {
            // I_tot = g_tot * V_junc, V_junc + (r_s + r_load)*I_tot = r_load * I_bias
            const double denom = 1.0 + g_tot * (r_s + r_load_opt);
            v_junc = (denom > 0.0) ? ((r_load_opt * dc_drive) / denom) : 0.0;
            i_tot = g_tot * v_junc;
            v_node = r_load_opt * (dc_drive - i_tot);
        }
    } else if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_VOLTAGE) {
        const double denom = 1.0 + g_tot * (r_s + r_load_opt);
        v_junc = (denom > 0.0) ? (dc_drive / denom) : 0.0;
        i_tot = g_tot * v_junc;
        v_node = dc_drive - r_load_opt * i_tot;
    }

    rt.y_n[0] = v_junc;
    rt.y_n[1] = i_tot;
    rt.y_n[2] = -v_node;
    rt.y_n[3] = i_tot;
    for (int i = 0; i < 4; ++i) {
        rt.y_stage[i] = rt.y_n[i];
    }

    const double v_s0 = eval_rf_source(p, t0);
    int dim = 2;
    double m_diag[4];
    double df[4][4];
    double v_node_eval = v_node;
    evaluate_dae_system(
        p, rt.y_n, g_mtj_0 * v_junc, g_mtj_0, v_s0, dc_drive, dim, m_diag, rt.f_n, df, v_node_eval);
    for (int i = 0; i < 4; ++i) {
        rt.f_stage[i] = rt.f_n[i];
    }
    rt.t_n = t0;
    rt.v_sense_n = (p.topology == FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL) ? v_junc : v_node_eval;
    rt.v_node_n = v_node_eval;
    rt.i_tot_n = i_tot;
    rt.stage_v_node = v_node_eval;
    rt.cycle_t_elapsed_s = 0.0;
    rt.cycle_v_node_acc = 0.0;
    rt.cycle_i_tot_acc = 0.0;
    rt.bdf1_next_step = 1;
    rt.initialized = 1;

    sync_stage_record(
        p,
        rt,
        t0,
        g_mtj_0 * v_junc,
        g_mtj_0,
        fabs(v_junc),
        v_junc * (g_mtj_0 * v_junc) + r_s * i_tot * i_tot,
        fl_prog,
        fl_len);
}

/// Commit accepted step t_n -> t_next: updates accepted y_n/f_n, cycle-synchronous ideal bias-tee,
/// and event-clipped FP64 trapezoidal lock-in accumulators.
FULLMAG_CIRCUIT_HD inline void commit_accepted_step(
    const CircuitParamsPod &p,
    CircuitRuntimePod &rt,
    double t_n,
    double dt,
    const double *dc_prog,
    uint64_t dc_len)
{
    const double t_next = t_n + dt;
    const double v_sense_next = rt.stage.v_mtj_v;
    double v_node_next = rt.stage_v_node;
    const double i_tot_next = rt.y_stage[1];

    // 1. Event-clipped FP64 trapezoidal lock-in quadrature over [lockin_window_start_s, lockin_window_end_s]
    if (p.lockin_enabled != 0 && p.lockin_window_end_s > p.lockin_window_start_s && dt > 0.0) {
        const double t_lo = fmax(t_n, p.lockin_window_start_s);
        const double t_hi = fmin(t_next, p.lockin_window_end_s);
        if (t_hi > t_lo) {
            const double inv_dt = 1.0 / dt;
            const double a_lo = (t_lo - t_n) * inv_dt;
            const double a_hi = (t_hi - t_n) * inv_dt;
            const double v_lo = rt.v_sense_n + a_lo * (v_sense_next - rt.v_sense_n);
            const double v_hi = rt.v_sense_n + a_hi * (v_sense_next - rt.v_sense_n);
            const double dt_w = t_hi - t_lo;
            const double omega = 2.0 * kPi * p.rf_frequency_hz;
            const double ph_lo = omega * t_lo + p.rf_phase_rad;
            const double ph_hi = omega * t_hi + p.rf_phase_rad;
            rt.stage.lockin_v_dc_acc += 0.5 * (v_lo + v_hi) * dt_w;
            rt.stage.lockin_in_phase_acc += 0.5 * (v_lo * cos(ph_lo) + v_hi * cos(ph_hi)) * dt_w;
            rt.stage.lockin_quad_acc += 0.5 * (v_lo * sin(ph_lo) + v_hi * sin(ph_hi)) * dt_w;
            rt.stage.lockin_weight_s += dt_w;
        }
    }

    // 2. Cycle-synchronous ideal bias-tee update (Mode 2)
    bool cycle_updated = false;
    if (circuit_mode(p) == 2 && p.rf_frequency_hz > 0.0 && dt > 0.0) {
        const double period = 1.0 / p.rf_frequency_hz;
        double seg_t0 = t_n;
        double seg_v0 = rt.v_node_n;
        double seg_i0 = rt.i_tot_n;
        double rem_dt = dt;
        const double dv_dt = (v_node_next - rt.v_node_n) / dt;
        const double di_dt = (i_tot_next - rt.i_tot_n) / dt;
        while (rem_dt > 0.0) {
            const double to_end = period - rt.cycle_t_elapsed_s;
            // Match CPU ExternalCircuitDae (1e-12 * period snap tolerance) so N ~ 100..2000
            // fixed-dt additions (`sum(dt)` drifting by a few 1e-15 * period in FP64) trigger
            // on the exact cycle boundary step identically on CPU and GPU.
            if (rem_dt >= to_end - 1.0e-12 * period) {
                const double step_part = (to_end > 0.0) ? fmin(rem_dt, to_end) : 0.0;
                const double seg_t1 = seg_t0 + step_part;
                const double seg_v1 = seg_v0 + dv_dt * step_part;
                const double seg_i1 = seg_i0 + di_dt * step_part;
                rt.cycle_v_node_acc += 0.5 * (seg_v0 + seg_v1) * step_part;
                rt.cycle_i_tot_acc += 0.5 * (seg_i0 + seg_i1) * step_part;
                const double cycle_weight = rt.cycle_t_elapsed_s + step_part;
                const double denom = (cycle_weight > 0.0) ? cycle_weight : period;
                const double v_node_avg = rt.cycle_v_node_acc / denom;
                const double i_tot_avg = rt.cycle_i_tot_acc / denom;
                const double dc_at_split = eval_dc_drive(p, dc_prog, dc_len, seg_t1);
                const double g_load = (p.has_r_load != 0 && p.r_load_ohm > 0.0)
                    ? (1.0 / p.r_load_ohm)
                    : 0.0;
                const double old_vc = rt.y_stage[2];
                const double old_idc = rt.y_stage[3];
                const double r_s = effective_r_series(p);
                const double g_p_shunt = (p.r_shunt_ohm > 0.0) ? (1.0 / p.r_shunt_ohm) : 0.0;
                const double g_tot = rt.stage.g_mtj_s + g_p_shunt;
                double g_dc = 0.0;
                if (g_tot > 0.0 && isfinite(g_tot)) {
                    const double r_dc = r_s + 1.0 / g_tot;
                    if (r_dc > 0.0 && isfinite(r_dc)) {
                        g_dc = 1.0 / r_dc;
                    }
                }

                if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_VOLTAGE && p.has_r_load == 0) {
                    rt.y_stage[2] = -dc_at_split;
                    rt.y_stage[3] = (g_dc > 0.0)
                        ? (i_tot_avg + g_dc * (dc_at_split - v_node_avg))
                        : i_tot_avg;
                } else {
                    double v_star = v_node_avg;
                    if (g_dc > 0.0) {
                        if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_CURRENT) {
                            v_star = v_node_avg +
                                (dc_at_split - g_load * v_node_avg - i_tot_avg) / (g_dc + g_load);
                        } else if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_VOLTAGE) {
                            v_star = v_node_avg +
                                (g_load * (dc_at_split - v_node_avg) - i_tot_avg) / (g_dc + g_load);
                        } else {
                            v_star = v_node_avg +
                                (-g_load * v_node_avg - i_tot_avg) / (g_dc + g_load);
                        }
                    }
                    rt.y_stage[2] = -v_star;
                    if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_CURRENT) {
                        rt.y_stage[3] = dc_at_split - v_star * g_load;
                    } else if (p.dc_source_kind == FULLMAG_MTJ_DC_SOURCE_VOLTAGE) {
                        rt.y_stage[3] = (dc_at_split - v_star) * g_load;
                    } else {
                        rt.y_stage[3] = -v_star * g_load;
                    }
                }
                const double dv_node_shift =
                    (old_vc - rt.y_stage[2]) + p.z0_ohm * (rt.y_stage[3] - old_idc);
                v_node_next += dv_node_shift;
                rt.stage_v_node += dv_node_shift;
                rt.f_stage[1] += dv_node_shift;
                if (fabs(rt.y_stage[2] - old_vc) > 1.0e-3) {
                    cycle_updated = true;
                }
                rt.stage.v_c_bias_tee_v = rt.y_stage[2];
                rt.stage.i_l_bias_tee_a = rt.y_stage[3];
                rt.cycle_t_elapsed_s = 0.0;
                rt.cycle_v_node_acc = 0.0;
                rt.cycle_i_tot_acc = 0.0;
                seg_t0 = seg_t1;
                seg_v0 = seg_v1;
                seg_i0 = seg_i1;
                rem_dt -= step_part;
                if (step_part <= 0.0) {
                    break;
                }
            } else {
                const double seg_v1 = seg_v0 + dv_dt * rem_dt;
                const double seg_i1 = seg_i0 + di_dt * rem_dt;
                rt.cycle_v_node_acc += 0.5 * (seg_v0 + seg_v1) * rem_dt;
                rt.cycle_i_tot_acc += 0.5 * (seg_i0 + seg_i1) * rem_dt;
                rt.cycle_t_elapsed_s += rem_dt;
                rem_dt = 0.0;
            }
        }
    }

    // 3. Advance accepted state snapshot
    for (int i = 0; i < 4; ++i) {
        rt.y_n[i] = rt.y_stage[i];
        rt.f_n[i] = rt.f_stage[i];
    }
    rt.t_n = t_next;
    rt.v_sense_n = v_sense_next;
    rt.v_node_n = v_node_next;
    rt.i_tot_n = i_tot_next;
    rt.bdf1_next_step = cycle_updated ? 1u : 0u;
    rt.initialized = 1;
}

/// Derive frozen §5.1 electrical observables record from current circuit params & runtime.
FULLMAG_CIRCUIT_HD inline void compute_electrical_observables(
    const CircuitParamsPod &p,
    const CircuitRuntimePod &rt,
    fullmag_mtj_electrical_observables_v1 &out_obs)
{
    out_obs.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    out_obs.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    out_obs.prefix.struct_size =
        static_cast<uint32_t>(sizeof(fullmag_mtj_electrical_observables_v1));
    out_obs.prefix.reserved_flags = 0;
    out_obs.prefix.required_features = FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE;
    out_obs.prefix.reserved0 = 0;

    out_obs.time_s = rt.stage.time_s;
    out_obs.mtj_resistance_ohm = rt.stage.r_mtj_ohm;
    out_obs.mtj_conductance_s = rt.stage.g_mtj_s;
    out_obs.mtj_voltage_v = rt.stage.v_mtj_v;
    out_obs.mtj_current_a = rt.stage.i_mtj_a;
    out_obs.mtj_tmr_ratio = (p.r_p_ref_ohm > 0.0)
        ? ((rt.stage.r_mtj_ohm - p.r_p_ref_ohm) / p.r_p_ref_ohm)
        : 0.0;
    out_obs.mtj_joule_power_w = rt.stage_joule_power_w;
    out_obs.mtj_breakdown_ratio = (p.v_breakdown_v > 0.0)
        ? (rt.stage.max_barrier_voltage_v / p.v_breakdown_v)
        : 0.0;

    if (p.lockin_enabled != 0 && rt.stage.lockin_weight_s > 0.0) {
        const double inv_w = 1.0 / rt.stage.lockin_weight_s;
        const double v_dc_mean = rt.stage.lockin_v_dc_acc * inv_w;
        const double v_rec = v_dc_mean - p.v_dc_baseline_v;
        const double v_in_phase = 2.0 * rt.stage.lockin_in_phase_acc * inv_w;
        const double v_quad = 2.0 * rt.stage.lockin_quad_acc * inv_w;
        const double p_inc = (p.rf_enabled != 0 && p.z0_ohm > 0.0)
            ? ((p.rf_v_th_peak_v * p.rf_v_th_peak_v) / (8.0 * p.z0_ohm))
            : 0.0;
        out_obs.spin_diode_rectified_voltage_v = v_rec;
        out_obs.spin_diode_in_phase_v = v_in_phase;
        out_obs.spin_diode_quadrature_v = v_quad;
        out_obs.spin_diode_sensitivity_v_per_w = (p_inc > 0.0) ? (v_rec / p_inc) : 0.0;
    } else {
        out_obs.spin_diode_rectified_voltage_v = 0.0;
        out_obs.spin_diode_in_phase_v = 0.0;
        out_obs.spin_diode_quadrature_v = 0.0;
        out_obs.spin_diode_sensitivity_v_per_w = 0.0;
    }
}

/// Host helper to populate CircuitParamsPod from ABI attach descriptor with validation.
bool circuit_params_from_attach_desc(
    const fullmag_fdm_mtj_circuit_attach_desc_v1 &desc,
    double r_p_ref_4t_ohm,
    double v_breakdown_v,
    CircuitParamsPod &out_params,
    bool &out_abi_error,
    const char *&out_error);

/// Host helper to solve one coupled stage given an arbitrary junction I(V), dI/dV callback.
using MtjIvCallback = void (*)(void *user_data, double v_junc, double &out_i_mtj, double &out_g_tan);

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
    uint64_t fl_len);

/// Host helper to restore runtime state from a checkpoint fullmag_mtj_circuit_stage_state_v1.
void circuit_restore_stage_state_host(
    const CircuitParamsPod &p,
    CircuitRuntimePod &rt,
    const fullmag_mtj_circuit_stage_state_v1 &state,
    const double *dc_prog,
    uint64_t dc_len);

} // namespace mtj_circuit
} // namespace fdm
} // namespace fullmag

#endif // FULLMAG_FDM_CORE_CIRCUIT_NETWORK_HPP
