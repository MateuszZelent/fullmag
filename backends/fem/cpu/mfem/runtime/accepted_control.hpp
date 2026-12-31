#pragma once

#include "context.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <type_traits>

namespace fullmag::fem::accepted_control {

// Each wire word has byte alignment and little-endian order, including FP64.
// The record never contains native enums, bools, pointers, or ABI struct padding.
struct Word {
    uint8_t bytes[8]{};

    static Word integer(uint64_t value)
    {
        Word word{};
        for (size_t i = 0; i < sizeof(word.bytes); ++i) {
            word.bytes[i] = static_cast<uint8_t>(value >> (8u * i));
        }
        return word;
    }

    uint64_t integer() const
    {
        uint64_t value = 0;
        for (size_t i = 0; i < sizeof(bytes); ++i) {
            value |= static_cast<uint64_t>(bytes[i]) << (8u * i);
        }
        return value;
    }

    static Word real(double value)
    {
        uint64_t bits;
        std::memcpy(&bits, &value, sizeof(bits));
        return integer(bits);
    }

    double real() const
    {
        const uint64_t bits = integer();
        double value;
        std::memcpy(&value, &bits, sizeof(value));
        return value;
    }
};

struct Binding {
    char magic[4] = {'F', 'E', 'M', 'C'};
    uint8_t version = 1;
    uint8_t precession = 0;
    uint8_t stop_flags = 0;
    uint8_t reserved = 0;
    Word size, step, time_s, waveform_origin_s, integrator;
    Word torque_tolerance_apm, energy_tolerance_j, max_steps, max_pseudotime_s, max_physical_time_s;
    Word dt_min, max_reject, atol, rtol;
};

struct Record {
    Binding binding;
    Word dt_s, current_dt_s, rejected_steps;
    Word pseudotime_s, previous_energy_j, max_error_floor;
    Word torque_confirmations, energy_rejections, tightenings, window_count, window_next;
    uint8_t previous_energy_valid, max_error_floor_valid, at_floor;
    uint8_t has_reason, reason, has_metric_name;
    uint8_t reserved[2];
    std::array<Word, 50> window_j;
    char metric_name[64];
    Word metric_value, threshold;
    Word checksum;
};

static_assert(sizeof(double) == 8 && std::numeric_limits<double>::is_iec559);
static_assert(RELAX_ENERGY_PLATEAU_WINDOW_STEPS == 50);
static_assert(sizeof(Record::metric_name) == sizeof(fullmag_fem_stage_completion::metric_name));
static_assert(std::is_trivially_copyable_v<Record> && std::is_standard_layout_v<Record>);
static_assert(alignof(Record) == 1 && sizeof(Record) == 704);
static_assert(sizeof(Record) <= FULLMAG_FEM_ACCEPTED_CONTROL_MAX_BYTES_V1);

// Keep the fixed-step worker record byte-for-byte compatible. The script
// manifest also binds the mesh, complete drive definitions and solver plan.
struct TimeBinding {
    Word flags, temperature, seed, interval_offset, demag_realization;
    Word dt_max, safety, growth, shrink, max_spin_rotation, norm_tolerance;
    Word drive_count, drive_ids;
};

struct TimeRecord {
    Record state;
    TimeBinding policy;
    Word prev_error_norm, has_prev_error_norm;
    Word checksum;
};

static_assert(std::is_trivially_copyable_v<TimeRecord> && std::is_standard_layout_v<TimeRecord>);
static_assert(alignof(TimeRecord) == 1 && sizeof(TimeRecord) <= FULLMAG_FEM_ACCEPTED_CONTROL_MAX_BYTES_V1);

inline bool extended(const Context &ctx)
{
    return ctx.adaptive_dt.enabled || ctx.demag.enabled || ctx.thermal_brown.temperature > 0.0 ||
        !ctx.zeeman.regional_drives.empty();
}

inline size_t record_size(const Context &ctx)
{
    return extended(ctx) ? sizeof(TimeRecord) : sizeof(Record);
}

inline TimeBinding time_binding(const Context &ctx)
{
    const auto &a = ctx.adaptive_dt;
    const auto &t = ctx.thermal_brown;
    uint64_t ids = 0;
    for (const auto &drive : ctx.zeeman.regional_drives) {
        ids = (ids ^ drive.stable_id_hash) * UINT64_C(1099511628211);
    }
    const auto flags = (a.enabled ? 1u : 0u) | (ctx.demag.enabled ? 2u : 0u) |
        (a.has_max_spin_rotation ? 4u : 0u) | (a.has_norm_tolerance ? 8u : 0u);
    return {
        Word::integer(flags), Word::real(t.temperature), Word::integer(t.seed),
        Word::integer(t.interval_offset), Word::integer(ctx.demag.realization),
        Word::real(a.dt_max), Word::real(a.safety_factor), Word::real(a.dt_grow_max),
        Word::real(a.dt_shrink_min), Word::real(a.max_spin_rotation), Word::real(a.norm_tolerance),
        Word::integer(ctx.zeeman.regional_drives.size()), Word::integer(ids),
    };
}

inline Binding binding(const Context &ctx, uint64_t step, double time_s, double origin_s)
{
    const auto &stop = ctx.stage_completion.relax_stop;
    Binding b{};
    b.version = extended(ctx) ? 2 : 1;
    b.size = Word::integer(record_size(ctx));
    b.step = Word::integer(step);
    b.time_s = Word::real(time_s);
    b.waveform_origin_s = Word::real(origin_s);
    b.integrator = Word::integer(ctx.base_plan.integrator);
    b.precession = ctx.base_plan.precession_enabled;
    b.stop_flags = (stop.has_torque_tolerance_apm != 0) |
        ((stop.has_energy_tolerance_j != 0) << 1) | ((stop.has_max_steps != 0) << 2) |
        ((stop.has_max_pseudotime_s != 0) << 3) | ((stop.has_max_physical_time_s != 0) << 4);
    b.torque_tolerance_apm = Word::real(stop.has_torque_tolerance_apm ? stop.torque_tolerance_apm : 0.0);
    b.energy_tolerance_j = Word::real(stop.has_energy_tolerance_j ? stop.energy_tolerance_j : 0.0);
    b.max_steps = Word::integer(stop.has_max_steps ? stop.max_steps : 0);
    b.max_pseudotime_s = Word::real(stop.has_max_pseudotime_s ? stop.max_pseudotime_s : 0.0);
    b.max_physical_time_s = Word::real(stop.has_max_physical_time_s ? stop.max_physical_time_s : 0.0);
    b.dt_min = Word::real(ctx.adaptive_dt.dt_min);
    b.max_reject = Word::integer(ctx.adaptive_dt.max_reject);
    b.atol = Word::real(ctx.adaptive_dt.atol);
    b.rtol = Word::real(ctx.adaptive_dt.rtol);
    return b;
}

// FNV-1a detects accidental corruption for standalone C callers. The durable
// checkpoint separately checks the integrity of these bytes and the field.
template<class Payload>
inline Word checksum(const Payload &record)
{
    const auto *bytes = reinterpret_cast<const unsigned char *>(&record);
    uint64_t hash = UINT64_C(14695981039346656037);
    for (size_t i = 0; i < offsetof(Payload, checksum); ++i) {
        hash = (hash ^ bytes[i]) * UINT64_C(1099511628211);
    }
    return Word::integer(hash);
}

inline Record capture(const Context &ctx)
{
    const auto &s = ctx.stage_completion;
    const auto &stop = s.snapshot;
    Record r{};
    r.binding = binding(ctx, ctx.state.step_count, ctx.state.current_time, ctx.zeeman.stage_start_time_s);
    r.dt_s = Word::real(ctx.base_plan.dt_seconds);
    r.current_dt_s = Word::real(ctx.adaptive_dt.current_dt);
    r.rejected_steps = Word::integer(ctx.adaptive_dt.rejected_steps);
    r.pseudotime_s = Word::real(s.relax_pseudotime_s);
    r.previous_energy_j = Word::real(s.relax_previous_total_energy_j);
    r.previous_energy_valid = s.relax_previous_total_energy_valid;
    r.max_error_floor = Word::real(s.relax_max_error_floor);
    r.max_error_floor_valid = s.relax_max_error_floor_valid;
    r.torque_confirmations = Word::integer(s.relax_torque_confirmation_count);
    r.energy_rejections = Word::integer(s.relax_energy_rejected_attempts);
    r.tightenings = Word::integer(s.relax_controller_tightening_count);
    r.at_floor = s.relax_controller_at_floor;
    r.window_count = Word::integer(s.relax_energy_window_count);
    r.window_next = Word::integer(s.relax_energy_window_next);
    for (size_t i = 0; i < r.window_j.size(); ++i) {
        r.window_j[i] = Word::real(s.relax_energy_window_j[i]);
    }
    r.has_reason = stop.has_reason != 0;
    r.reason = static_cast<uint8_t>(stop.reason);
    r.has_metric_name = stop.has_metric_name != 0;
    std::memcpy(r.metric_name, stop.metric_name, sizeof(r.metric_name));
    r.metric_value = Word::real(stop.metric_value);
    r.threshold = Word::real(stop.threshold);
    r.checksum = checksum(r);
    return r;
}

inline bool valid(const Record &r, const Binding &expected)
{
    if (std::memcmp(&r.binding, &expected, sizeof(expected)) != 0 ||
        r.checksum.integer() != checksum(r).integer() || r.reserved[0] || r.reserved[1]) {
        return false;
    }
    if (r.has_reason > 1 || r.has_metric_name > 1 || (r.has_metric_name && !r.has_reason) ||
        r.reason > FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT || (r.reason != 0) != (r.has_reason != 0) ||
        (r.metric_name[0] != '\0') != (r.has_metric_name != 0) ||
        !std::memchr(r.metric_name, '\0', sizeof(r.metric_name)) ||
        !std::isfinite(r.metric_value.real()) || !std::isfinite(r.threshold.real())) {
        return false;
    }
    const uint64_t count = r.window_count.integer();
    const uint64_t next = r.window_next.integer();
    if (r.previous_energy_valid > 1 || r.max_error_floor_valid > 1 || r.at_floor > 1 ||
        r.torque_confirmations.integer() > RELAX_TORQUE_CONFIRMATION_STEPS ||
        count > r.window_j.size() || next >= r.window_j.size() ||
        (count < r.window_j.size() && next != count) || (count != 0) != (r.previous_energy_valid != 0) ||
        (expected.stop_flags != 0 && !r.previous_energy_valid)) {
        return false;
    }
    const auto last_sample = (next + r.window_j.size() - 1) % r.window_j.size();
    if (count && r.previous_energy_j.integer() != r.window_j[last_sample].integer()) {
        return false;
    }
    return std::isfinite(r.dt_s.real()) && r.dt_s.real() > 0.0 &&
        std::isfinite(r.current_dt_s.real()) && r.current_dt_s.real() > 0.0 &&
        std::isfinite(r.pseudotime_s.real()) && r.pseudotime_s.real() >= 0.0 &&
        std::isfinite(r.previous_energy_j.real()) && std::isfinite(r.max_error_floor.real()) &&
        r.max_error_floor.real() >= 0.0 &&
        std::all_of(r.window_j.begin(), r.window_j.end(), [](const Word &w) { return std::isfinite(w.real()); });
}

inline TimeRecord capture_time(const Context &ctx)
{
    TimeRecord r{};
    r.state = capture(ctx);
    if (extended(ctx)) {
        r.policy = time_binding(ctx);
        r.prev_error_norm = Word::real(ctx.adaptive_dt.prev_error_norm);
        r.has_prev_error_norm = Word::integer(ctx.adaptive_dt.has_prev_error_norm);
        r.checksum = checksum(r);
    }
    return r;
}

inline bool valid_time(const TimeRecord &r, const Context &ctx, const Binding &expected)
{
    if (!valid(r.state, expected)) {
        return false;
    }
    if (!extended(ctx)) {
        return true;
    }
    const auto policy = time_binding(ctx);
    return r.checksum.integer() == checksum(r).integer() &&
        std::memcmp(&r.policy, &policy, sizeof(policy)) == 0 &&
        r.has_prev_error_norm.integer() <= (ctx.adaptive_dt.enabled ? 1u : 0u) &&
        r.prev_error_norm.real() > 0.0 && std::isfinite(r.prev_error_norm.real());
}

// Called only after record validation, field validation and the device upload.
inline void install(Context &ctx, const Record &r)
{
    auto &s = ctx.stage_completion;
    ctx.base_plan.dt_seconds = r.dt_s.real();
    ctx.adaptive_dt.current_dt = r.current_dt_s.real();
    ctx.adaptive_dt.rejected_steps = r.rejected_steps.integer();
    s.relax_pseudotime_s = r.pseudotime_s.real();
    s.relax_previous_total_energy_j = r.previous_energy_j.real();
    s.relax_previous_total_energy_valid = r.previous_energy_valid != 0;
    s.relax_max_error_floor = r.max_error_floor.real();
    s.relax_max_error_floor_valid = r.max_error_floor_valid != 0;
    s.relax_torque_confirmation_count = static_cast<uint32_t>(r.torque_confirmations.integer());
    s.relax_energy_rejected_attempts = r.energy_rejections.integer();
    s.relax_controller_tightening_count = r.tightenings.integer();
    s.relax_controller_at_floor = r.at_floor != 0;
    s.relax_energy_window_count = static_cast<uint32_t>(r.window_count.integer());
    s.relax_energy_window_next = static_cast<uint32_t>(r.window_next.integer());
    for (size_t i = 0; i < r.window_j.size(); ++i) {
        s.relax_energy_window_j[i] = r.window_j[i].real();
    }
    auto &stop = s.snapshot;
    stop = {};
    stop.has_reason = r.has_reason;
    stop.reason = static_cast<fullmag_fem_stage_stop_reason>(r.reason);
    stop.has_metric_name = r.has_metric_name;
    std::memcpy(stop.metric_name, r.metric_name, sizeof(stop.metric_name));
    stop.metric_value = r.metric_value.real();
    stop.threshold = r.threshold.real();
    // stage_completion_snapshot derives the public policy and counter fields from s.
}

} // namespace fullmag::fem::accepted_control
