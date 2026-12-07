/*
 * Oersted aggregate source contract.
 *
 * This compatibility source owns plan import, realization exclusivity, and
 * dispatch between analytical-cylinder and explicit nodal Oersted paths.
 * It does not sample analytical cylinders or add explicit nodal fields.
 */
#include "cpu/mfem/interactions/oersted.hpp"

#include "context.hpp"
#include "gpu/cuda/state/gpu_state.hpp"

#include <algorithm>
#include <cmath>
#include <sstream>

namespace fullmag::fem {

bool initialize_oersted_plan_fields(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error)
{
    const uint64_t expected_field_len = static_cast<uint64_t>(ctx.mesh.n_nodes) * 3ull;
    if (plan.oersted_field_xyz != nullptr &&
        plan.oersted_field_len != expected_field_len) {
        error = "oersted_field_xyz length mismatch";
        return false;
    }
    if (plan.has_oersted_cylinder != 0 &&
        plan.oersted_field_xyz != nullptr &&
        plan.oersted_field_len > 0) {
        error = "oersted cylinder and explicit oersted_field_xyz are mutually exclusive";
        return false;
    }

    ctx.oersted.has_cylinder = plan.has_oersted_cylinder != 0;
    ctx.oersted.has_explicit_field = plan.oersted_field_xyz != nullptr && plan.oersted_field_len > 0;
    ctx.oersted.current = plan.oersted_current;
    ctx.oersted.radius = plan.oersted_radius;
    for (int i = 0; i < 3; ++i) {
        ctx.oersted.center[i] = plan.oersted_center[i];
        ctx.oersted.axis[i] = plan.oersted_axis[i];
    }
    if (!normalize_oersted_cylinder_axis(ctx, error)) {
        return false;
    }
    ctx.oersted.time_dep_kind = plan.oersted_time_dep_kind;
    ctx.oersted.time_dep_freq = plan.oersted_time_dep_freq;
    ctx.oersted.time_dep_phase = plan.oersted_time_dep_phase;
    ctx.oersted.time_dep_offset = plan.oersted_time_dep_offset;
    ctx.oersted.time_dep_t_on = plan.oersted_time_dep_t_on;
    ctx.oersted.time_dep_t_off = plan.oersted_time_dep_t_off;

    ctx.oersted.materialized_valid = false;
    ctx.oersted.materialized_time_s = 0.0;
    ctx.oersted.materialized_scale = 0.0;

    if (ctx.oersted.has_explicit_field) {
        ctx.oersted.h_xyz.assign(
            plan.oersted_field_xyz,
            plan.oersted_field_xyz + static_cast<size_t>(plan.oersted_field_len));
        ctx.oersted.h_basis_per_ampere_xyz.clear();
        return true;
    }
    if (!initialize_oersted_cylinder_field(ctx, error)) {
        return false;
    }
    materialize_oersted_field(ctx, ctx.state.current_time);
    return true;
}

const std::vector<double> &materialize_oersted_field(
    Context &ctx,
    double evaluation_time_s)
{
    if (!ctx.oersted.has_cylinder && !ctx.oersted.has_scaled_basis_field) {
        return ctx.oersted.h_xyz;
    }
    const double scale = ctx.oersted.has_scaled_basis_field
        ? evaluate_oersted_scaled_envelope(
              ctx.oersted, evaluation_time_s, ctx.zeeman.stage_start_time_s)
        : oersted_current_scale(ctx, evaluation_time_s);
    const size_t expected_size = ctx.oersted.h_basis_per_ampere_xyz.size();
    if (ctx.oersted.materialized_valid &&
        ctx.oersted.h_xyz.size() == expected_size &&
        ctx.oersted.materialized_scale == scale) {
        ctx.oersted.materialized_time_s = evaluation_time_s;
        return ctx.oersted.h_xyz;
    }
    ctx.oersted.h_xyz.resize(expected_size);
    for (size_t i = 0; i < expected_size; ++i) {
        ctx.oersted.h_xyz[i] = scale * ctx.oersted.h_basis_per_ampere_xyz[i];
    }
    ctx.oersted.materialized_valid = true;
    ctx.oersted.materialized_time_s = evaluation_time_s;
    ctx.oersted.materialized_scale = scale;
    return ctx.oersted.h_xyz;
}

namespace {

void copy_callback_error(
    std::string &error,
    const char *buffer,
    uint64_t capacity,
    const char *fallback)
{
    if (buffer != nullptr && capacity > 0u && buffer[0] != '\0') {
        error = buffer;
    } else {
        error = fallback;
    }
}

bool callback_layout_is_valid(
    const fullmag_fem_stage_oersted_callback_v1 &callback,
    std::string &error)
{
    if (callback.abi_version != FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ABI_VERSION) {
        error = "stage Oersted callback ABI version is unsupported";
        return false;
    }
    if (callback.struct_size < sizeof(fullmag_fem_stage_oersted_callback_v1)) {
        error = "stage Oersted callback struct_size is smaller than v1";
        return false;
    }
    if (callback.evaluate == nullptr) {
        error = "stage Oersted callback requires an evaluate function";
        return false;
    }
    return true;
}

bool invoke_attempt_callback(
    const fullmag_fem_stage_oersted_callback_v1 &callback,
    fullmag_fem_stage_oersted_attempt_fn function,
    uint64_t target_step,
    uint64_t attempt_identity,
    double time_start_s,
    double dt_seconds,
    std::string &error,
    const char *operation)
{
    if (function == nullptr) {
        return true;
    }
    char callback_error[FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ERROR_CAPACITY]{};
    const int status = function(
        callback.user_data,
        target_step,
        attempt_identity,
        time_start_s,
        dt_seconds,
        callback_error,
        sizeof(callback_error));
    if (status == 0) {
        return true;
    }
    std::ostringstream message;
    message << "stage Oersted callback " << operation << " failed";
    if (callback_error[0] != '\0') {
        message << ": " << callback_error;
    }
    error = message.str();
    return false;
}

} // namespace

bool materialize_oersted_stage_field(
    Context &ctx,
    const std::vector<double> &m_xyz,
    double evaluation_time_s,
    uint64_t stage_identity,
    std::string &error)
{
    if (!ctx.oersted.has_stage_callback) {
        materialize_oersted_field(ctx, evaluation_time_s);
        return true;
    }
    if (mfem_device_requests_gpu(ctx)) {
        error = "stage Oersted callback is CPU-only until its device-resident lane is qualified";
        return false;
    }
    const auto &callback = ctx.oersted.stage_callback;
    const uint64_t field_len = static_cast<uint64_t>(m_xyz.size());
    ctx.oersted.h_xyz.assign(m_xyz.size(), 0.0);
    uint64_t source_state_revision = 0;
    char callback_error[FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ERROR_CAPACITY]{};
    const int status = callback.evaluate(
        callback.user_data,
        m_xyz.data(),
        field_len,
        evaluation_time_s,
        stage_identity,
        ctx.oersted.h_xyz.data(),
        field_len,
        &source_state_revision,
        callback_error,
        sizeof(callback_error));
    if (status != 0) {
        copy_callback_error(
            error,
            callback_error,
            sizeof(callback_error),
            "stage Oersted callback evaluate failed");
        ctx.oersted.h_xyz.clear();
        return false;
    }
    if (!std::all_of(
            ctx.oersted.h_xyz.begin(),
            ctx.oersted.h_xyz.end(),
            [](double value) { return std::isfinite(value); })) {
        error = "stage Oersted callback returned a non-finite field";
        ctx.oersted.h_xyz.clear();
        return false;
    }
    ctx.oersted.stage_identity = stage_identity;
    ctx.oersted.stage_source_state_revision = source_state_revision;
    return true;
}

bool begin_oersted_stage_attempt(
    Context &ctx,
    uint64_t target_step,
    uint64_t attempt_identity,
    double time_start_s,
    double dt_seconds,
    std::string &error)
{
    if (!ctx.oersted.has_stage_callback) {
        return true;
    }
    if (ctx.oersted.stage_attempt_active) {
        error = "stage Oersted callback attempt is already active";
        return false;
    }
    if (!invoke_attempt_callback(
            ctx.oersted.stage_callback,
            ctx.oersted.stage_callback.begin_attempt,
            target_step,
            attempt_identity,
            time_start_s,
            dt_seconds,
            error,
            "begin_attempt")) {
        return false;
    }
    ctx.oersted.stage_attempt_active = true;
    ctx.oersted.stage_attempt_target_step = target_step;
    ctx.oersted.stage_attempt_identity = attempt_identity;
    ctx.oersted.stage_attempt_time_start_s = time_start_s;
    ctx.oersted.stage_attempt_dt_seconds = dt_seconds;
    return true;
}

bool commit_oersted_stage_attempt(Context &ctx, std::string &error)
{
    if (!ctx.oersted.has_stage_callback || !ctx.oersted.stage_attempt_active) {
        return true;
    }
    const bool ok = invoke_attempt_callback(
        ctx.oersted.stage_callback,
        ctx.oersted.stage_callback.commit_attempt,
        ctx.oersted.stage_attempt_target_step,
        ctx.oersted.stage_attempt_identity,
        ctx.oersted.stage_attempt_time_start_s,
        ctx.oersted.stage_attempt_dt_seconds,
        error,
        "commit_attempt");
    if (ok) {
        ctx.oersted.stage_attempt_active = false;
        ctx.oersted.stage_attempt_target_step = 0;
        ctx.oersted.stage_attempt_identity = 0;
        ctx.oersted.stage_attempt_time_start_s = 0.0;
        ctx.oersted.stage_attempt_dt_seconds = 0.0;
    }
    return ok;
}

bool rollback_oersted_stage_attempt(Context &ctx, std::string &error)
{
    if (!ctx.oersted.has_stage_callback || !ctx.oersted.stage_attempt_active) {
        return true;
    }
    const bool ok = invoke_attempt_callback(
        ctx.oersted.stage_callback,
        ctx.oersted.stage_callback.rollback_attempt,
        ctx.oersted.stage_attempt_target_step,
        ctx.oersted.stage_attempt_identity,
        ctx.oersted.stage_attempt_time_start_s,
        ctx.oersted.stage_attempt_dt_seconds,
        error,
        "rollback_attempt");
    ctx.oersted.stage_attempt_active = false;
    ctx.oersted.stage_attempt_target_step = 0;
    ctx.oersted.stage_attempt_identity = 0;
    ctx.oersted.stage_attempt_time_start_s = 0.0;
    ctx.oersted.stage_attempt_dt_seconds = 0.0;
    return ok;
}

bool configure_oersted_stage_callback(
    Context &ctx,
    const fullmag_fem_stage_oersted_callback_v1 *callback,
    std::string &error)
{
    if (callback == nullptr) {
        ctx.oersted.has_stage_callback = false;
        ctx.oersted.stage_callback = {};
        ctx.oersted.stage_attempt_active = false;
        ctx.oersted.stage_attempt_target_step = 0;
        ctx.oersted.stage_attempt_identity = 0;
        ctx.oersted.stage_attempt_time_start_s = 0.0;
        ctx.oersted.stage_attempt_dt_seconds = 0.0;
        ctx.oersted.stage_identity = 0;
        ctx.oersted.stage_source_state_revision = 0;
        ctx.oersted.h_xyz.clear();
        ctx.oersted.materialized_valid = false;
        ctx.oersted.materialized_time_s = 0.0;
        ctx.oersted.materialized_scale = 0.0;
        ctx.stepper.workspace.fsal_valid = false;
        return true;
    }
    if (!callback_layout_is_valid(*callback, error)) {
        return false;
    }
    if (ctx.oersted.stage_attempt_active) {
        error = "cannot replace a stage Oersted callback during an active attempt";
        return false;
    }
    ctx.oersted.stage_callback = *callback;
    ctx.oersted.has_stage_callback = true;
    ctx.oersted.stage_identity = 0;
    ctx.oersted.stage_source_state_revision = 0;
    ctx.oersted.materialized_valid = false;
    ctx.oersted.materialized_time_s = 0.0;
    ctx.oersted.materialized_scale = 0.0;
    ctx.stepper.workspace.fsal_valid = false;
    return true;
}

double evaluate_oersted_scaled_envelope(
    const OerstedRuntimeState &oersted,
    double evaluation_time_s,
    double stage_start_time_s)
{
    const double time_s = oersted.scaled_envelope_time_origin == FULLMAG_FEM_TIME_STAGE_LOCAL
        ? evaluation_time_s - stage_start_time_s
        : evaluation_time_s;
    switch (oersted.scaled_envelope_kind) {
    case FULLMAG_FEM_TIME_CONSTANT:
        return oersted.scaled_envelope_value;
    case FULLMAG_FEM_TIME_SINUSOIDAL:
        return oersted.scaled_envelope_offset + oersted.scaled_envelope_amplitude * std::sin(
            2.0 * M_PI * oersted.scaled_envelope_frequency_hz * time_s +
            oersted.scaled_envelope_phase_rad);
    case FULLMAG_FEM_TIME_PULSE:
        return time_s >= oersted.scaled_envelope_t_on_s && time_s < oersted.scaled_envelope_t_off_s
            ? oersted.scaled_envelope_amplitude
            : 0.0;
    case FULLMAG_FEM_TIME_PIECEWISE_LINEAR: {
        if (oersted.scaled_envelope_point_times_s.empty()) {
            return 0.0;
        }
        if (time_s <= oersted.scaled_envelope_point_times_s.front()) {
            return oersted.scaled_envelope_point_values.front();
        }
        if (time_s >= oersted.scaled_envelope_point_times_s.back()) {
            return oersted.scaled_envelope_point_values.back();
        }
        const auto upper = std::upper_bound(
            oersted.scaled_envelope_point_times_s.begin(),
            oersted.scaled_envelope_point_times_s.end(),
            time_s);
        const size_t upper_index = static_cast<size_t>(
            upper - oersted.scaled_envelope_point_times_s.begin());
        const size_t lower_index = upper_index - 1u;
        const double u = (time_s - oersted.scaled_envelope_point_times_s[lower_index]) /
            (oersted.scaled_envelope_point_times_s[upper_index] -
             oersted.scaled_envelope_point_times_s[lower_index]);
        return oersted.scaled_envelope_point_values[lower_index] + u *
            (oersted.scaled_envelope_point_values[upper_index] -
             oersted.scaled_envelope_point_values[lower_index]);
    }
    case FULLMAG_FEM_TIME_SINC_PULSE: {
        const double x = oersted.scaled_envelope_bandwidth_hz *
            (time_s - oersted.scaled_envelope_center_s);
        const double ax = std::abs(x);
        const double sinc = ax <= 1.0e-4
            ? (1.0 - ((M_PI * x) * (M_PI * x)) / 6.0 +
               (((M_PI * x) * (M_PI * x)) * ((M_PI * x) * (M_PI * x))) / 120.0)
            : (std::sin(M_PI * x) / (M_PI * x));
        return oersted.scaled_envelope_offset + oersted.scaled_envelope_amplitude * sinc;
    }
    default:
        return 0.0;
    }
}

bool configure_oersted_scaled_field(
    Context &ctx,
    const double *basis_h_xyz,
    uint64_t basis_h_len,
    const fullmag_fem_sot_envelope_desc *envelope,
    std::string &error)
{
    if (basis_h_xyz == nullptr) {
        ctx.oersted.has_scaled_basis_field = false;
        ctx.oersted.scaled_envelope_kind = FULLMAG_FEM_TIME_CONSTANT;
        ctx.oersted.scaled_envelope_time_origin = FULLMAG_FEM_TIME_ABSOLUTE;
        ctx.oersted.scaled_envelope_value = 1.0;
        ctx.oersted.scaled_envelope_point_times_s.clear();
        ctx.oersted.scaled_envelope_point_values.clear();
        if (!ctx.oersted.has_cylinder) {
            ctx.oersted.h_basis_per_ampere_xyz.clear();
            if (!ctx.oersted.has_explicit_field) {
                ctx.oersted.h_xyz.clear();
            }
        }
        ctx.oersted.materialized_valid = false;
        ctx.oersted.scaled_basis_revision += 1;
        ctx.stepper.workspace.fsal_valid = false;
        ctx.gpu_state.device.rk.fsal_valid = false;
        ctx.gpu_state.device.rk.endpoint_valid = false;
        return true;
    }
    if (ctx.oersted.has_cylinder) {
        error = "scaled Oersted basis field cannot be combined with analytical cylinder";
        return false;
    }
    const uint64_t expected_len = static_cast<uint64_t>(ctx.mesh.n_nodes) * 3ull;
    if (basis_h_len != expected_len || expected_len == 0u) {
        error = "scaled Oersted basis field length must equal 3 * n_nodes";
        return false;
    }
    for (uint64_t i = 0; i < basis_h_len; ++i) {
        if (!std::isfinite(basis_h_xyz[i])) {
            error = "scaled Oersted basis field contains a non-finite value";
            return false;
        }
    }

    uint32_t kind = FULLMAG_FEM_TIME_CONSTANT;
    uint32_t time_origin = FULLMAG_FEM_TIME_ABSOLUTE;
    double value = 1.0;
    double amplitude = 1.0;
    double frequency_hz = 0.0;
    double phase_rad = 0.0;
    double offset = 0.0;
    double t_on_s = 0.0;
    double t_off_s = 0.0;
    double center_s = 0.0;
    double bandwidth_hz = 0.0;
    std::vector<double> point_times;
    std::vector<double> point_values;

    if (envelope != nullptr) {
        if (envelope->abi_version != FULLMAG_FEM_SOT_ENVELOPE_ABI_VERSION ||
            envelope->struct_size < sizeof(fullmag_fem_sot_envelope_desc)) {
            error = "scaled Oersted envelope ABI version or struct_size is invalid";
            return false;
        }
        if (envelope->time_origin != FULLMAG_FEM_TIME_STAGE_LOCAL &&
            envelope->time_origin != FULLMAG_FEM_TIME_ABSOLUTE) {
            error = "scaled Oersted envelope time_origin is invalid";
            return false;
        }
        kind = envelope->kind;
        time_origin = envelope->time_origin;
        switch (kind) {
        case FULLMAG_FEM_TIME_CONSTANT:
            if (!std::isfinite(envelope->amplitude)) {
                error = "scaled Oersted constant envelope value must be finite";
                return false;
            }
            value = envelope->amplitude;
            break;
        case FULLMAG_FEM_TIME_SINUSOIDAL:
            if (!std::isfinite(envelope->amplitude) ||
                !std::isfinite(envelope->frequency_hz) ||
                !std::isfinite(envelope->phase_rad) ||
                !std::isfinite(envelope->offset) ||
                !(envelope->frequency_hz >= 0.0)) {
                error = "scaled Oersted sinusoidal envelope parameters are invalid";
                return false;
            }
            amplitude = envelope->amplitude;
            frequency_hz = envelope->frequency_hz;
            phase_rad = envelope->phase_rad;
            offset = envelope->offset;
            break;
        case FULLMAG_FEM_TIME_PULSE:
            if (!std::isfinite(envelope->amplitude) ||
                !std::isfinite(envelope->t_on_s) ||
                !std::isfinite(envelope->t_off_s) ||
                !(envelope->t_off_s > envelope->t_on_s)) {
                error = "scaled Oersted pulse envelope parameters are invalid";
                return false;
            }
            amplitude = envelope->amplitude;
            t_on_s = envelope->t_on_s;
            t_off_s = envelope->t_off_s;
            break;
        case FULLMAG_FEM_TIME_PIECEWISE_LINEAR:
            if (envelope->point_count == 0u || envelope->points == nullptr) {
                error = "scaled Oersted piecewise-linear envelope requires at least one point";
                return false;
            }
            point_times.reserve(static_cast<size_t>(envelope->point_count));
            point_values.reserve(static_cast<size_t>(envelope->point_count));
            for (uint64_t i = 0; i < envelope->point_count; ++i) {
                const auto &pt = envelope->points[i];
                if (!std::isfinite(pt.time_s) || !std::isfinite(pt.value)) {
                    error = "scaled Oersted piecewise-linear envelope points must be finite";
                    return false;
                }
                if (i > 0 && !(pt.time_s > envelope->points[i - 1].time_s)) {
                    error = "scaled Oersted piecewise-linear envelope point times must strictly increase";
                    return false;
                }
                point_times.push_back(pt.time_s);
                point_values.push_back(pt.value);
            }
            break;
        case FULLMAG_FEM_TIME_SINC_PULSE:
            if (!std::isfinite(envelope->amplitude) ||
                !std::isfinite(envelope->center_s) ||
                !std::isfinite(envelope->bandwidth_hz) ||
                !std::isfinite(envelope->offset) ||
                !(envelope->bandwidth_hz > 0.0)) {
                error = "scaled Oersted sinc envelope parameters are invalid";
                return false;
            }
            amplitude = envelope->amplitude;
            center_s = envelope->center_s;
            bandwidth_hz = envelope->bandwidth_hz;
            offset = envelope->offset;
            break;
        default:
            error = "scaled Oersted envelope kind is unsupported";
            return false;
        }
    }

    ctx.oersted.has_scaled_basis_field = true;
    ctx.oersted.has_explicit_field = false;
    ctx.oersted.scaled_envelope_kind = kind;
    ctx.oersted.scaled_envelope_time_origin = time_origin;
    ctx.oersted.scaled_envelope_value = value;
    ctx.oersted.scaled_envelope_amplitude = amplitude;
    ctx.oersted.scaled_envelope_frequency_hz = frequency_hz;
    ctx.oersted.scaled_envelope_phase_rad = phase_rad;
    ctx.oersted.scaled_envelope_offset = offset;
    ctx.oersted.scaled_envelope_t_on_s = t_on_s;
    ctx.oersted.scaled_envelope_t_off_s = t_off_s;
    ctx.oersted.scaled_envelope_center_s = center_s;
    ctx.oersted.scaled_envelope_bandwidth_hz = bandwidth_hz;
    ctx.oersted.scaled_envelope_point_times_s = std::move(point_times);
    ctx.oersted.scaled_envelope_point_values = std::move(point_values);
    ctx.oersted.h_basis_per_ampere_xyz.assign(
        basis_h_xyz, basis_h_xyz + static_cast<size_t>(basis_h_len));
    ctx.oersted.materialized_valid = false;
    materialize_oersted_field(ctx, ctx.state.current_time);
    ctx.oersted.scaled_basis_revision += 1;
    ctx.stepper.workspace.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.gpu_state.device.rk.endpoint_valid = false;

    if (ctx.gpu_state.device.lifecycle.allocated) {
        if (!gpu_state_upload_local_vector_fields_aos(
                ctx.gpu_state.device,
                nullptr,
                nullptr,
                nullptr,
                nullptr,
                ctx.oersted.h_basis_per_ampere_xyz.data(),
                ctx.oersted.h_xyz.data(),
                nullptr,
                nullptr,
                basis_h_len,
                ctx.gpu_state.transfer_audit,
                error)) {
            return false;
        }
    }
    return true;
}

void add_materialized_oersted_field(
    const Context &ctx,
    std::vector<double> &h_eff_xyz)
{
    const auto &h_oe_xyz = ctx.oersted.h_xyz;
    if (h_oe_xyz.empty()) {
        return;
    }
    const size_t count = std::min(h_eff_xyz.size(), h_oe_xyz.size());
    for (size_t i = 0; i < count; ++i) {
        h_eff_xyz[i] += h_oe_xyz[i];
    }
}

void add_oersted_field(
    const Context &ctx,
    double evaluation_time_s,
    std::vector<double> &h_eff_xyz)
{
    if (!ctx.oersted.has_stage_callback) {
        materialize_oersted_field(const_cast<Context &>(ctx), evaluation_time_s);
    }
    add_materialized_oersted_field(ctx, h_eff_xyz);
}

} // namespace fullmag::fem
