/* Closed, allocation-free regional-drive waveform evaluation. */
#include "cpu/mfem/interactions/zeeman_time_dependence.hpp"

#include "fullmag_time_expression.h"

#include <algorithm>
#include <cmath>

namespace fullmag::fem {
namespace {

double stable_sinc(double x)
{
    const double ax = std::abs(x);
    if (ax < 1.0e-4) {
        const double x2 = x * x;
        return 1.0 - x2 / 6.0 + x2 * x2 / 120.0 - x2 * x2 * x2 / 5040.0;
    }
    return std::sin(x) / x;
}

} // namespace

bool copy_time_dependence(
    const fullmag_fem_time_dependence_desc &source,
    OwnedTimeDependence &destination,
    std::string &error)
{
    if (source.abi_version != FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION ||
        source.struct_size != sizeof(fullmag_fem_time_dependence_desc)) {
        error = "regional field drive waveform ABI version/size mismatch";
        return false;
    }
    if (source.kind > FULLMAG_FEM_TIME_HOST_EXPRESSION) {
        error = "regional field drive waveform kind is unsupported";
        return false;
    }
    if ((source.time_program_len == 0) != (source.time_program == nullptr)) {
        error = "regional field drive time program null/length mismatch";
        return false;
    }
    if ((source.kind == FULLMAG_FEM_TIME_HOST_EXPRESSION) != (source.time_program_len != 0)) {
        error = "regional field drive time program belongs to the host-expression waveform only";
        return false;
    }
    if ((source.point_count == 0) != (source.points == nullptr)) {
        error = "regional field drive PWL points null/count mismatch";
        return false;
    }
    if (source.kind == FULLMAG_FEM_TIME_PIECEWISE_LINEAR && source.point_count < 2) {
        error = "regional field drive PWL waveform requires at least two points";
        return false;
    }
    if (source.kind != FULLMAG_FEM_TIME_PIECEWISE_LINEAR && source.point_count != 0) {
        error = "regional field drive non-PWL waveform must not define control points";
        return false;
    }
    switch (source.kind) {
    case FULLMAG_FEM_TIME_CONSTANT:
    case FULLMAG_FEM_TIME_PIECEWISE_LINEAR:
        break;
    case FULLMAG_FEM_TIME_HOST_EXPRESSION:
        if (fullmag_time_expression_reads_t(source.time_program, source.time_program_len) < 0) {
            error = "regional field drive time program is malformed";
            return false;
        }
        break;
    case FULLMAG_FEM_TIME_SINUSOIDAL: {
        const auto &parameters = source.parameters.sinusoidal;
        if (!std::isfinite(parameters.frequency_hz) || parameters.frequency_hz <= 0.0 ||
            !std::isfinite(parameters.phase_rad) || !std::isfinite(parameters.offset)) {
            error = "regional field drive sinusoidal parameters must be finite with positive frequency";
            return false;
        }
        break;
    }
    case FULLMAG_FEM_TIME_PULSE: {
        const auto &parameters = source.parameters.pulse;
        if (!std::isfinite(parameters.t_on_s) || !std::isfinite(parameters.t_off_s) ||
            parameters.t_off_s <= parameters.t_on_s) {
            error = "regional field drive pulse requires finite t_off greater than t_on";
            return false;
        }
        break;
    }
    case FULLMAG_FEM_TIME_SINC_PULSE: {
        const auto &parameters = source.parameters.sinc_pulse;
        if (!std::isfinite(parameters.cutoff_hz) || parameters.cutoff_hz <= 0.0 ||
            !std::isfinite(parameters.t0_s) || parameters.t0_s < 0.0 ||
            !std::isfinite(parameters.amplitude)) {
            error = "regional field drive sinc parameters must be finite with positive cutoff and non-negative t0";
            return false;
        }
        break;
    }
    default:
        error = "regional field drive waveform kind is unsupported";
        return false;
    }
    destination.kind = source.kind;
    destination.parameters = source.parameters;
    destination.time_program.clear();
    if (source.time_program_len > 0) {
        destination.time_program.assign(
            source.time_program, source.time_program + source.time_program_len);
    }
    destination.points.clear();
    if (source.point_count > 0) {
        destination.points.assign(source.points, source.points + source.point_count);
    }
    for (size_t i = 0; i < destination.points.size(); ++i) {
        if (!std::isfinite(destination.points[i].time_s) ||
            !std::isfinite(destination.points[i].value) ||
            (i > 0 && destination.points[i].time_s <= destination.points[i - 1].time_s)) {
            error = "regional field drive PWL points must be finite and strictly increasing";
            return false;
        }
    }
    return true;
}

double evaluate_time_dependence(
    const OwnedTimeDependence &waveform, double absolute_time_s, double origin_s, bool incoming)
{
    const double time_s = absolute_time_s - origin_s;
    switch (waveform.kind) {
    case FULLMAG_FEM_TIME_CONSTANT:
        return 1.0;
    case FULLMAG_FEM_TIME_SINUSOIDAL: {
        const auto &p = waveform.parameters.sinusoidal;
        return p.offset + std::sin(2.0 * 3.14159265358979323846 * p.frequency_hz * time_s + p.phase_rad);
    }
    case FULLMAG_FEM_TIME_PULSE: {
        const auto &p = waveform.parameters.pulse;
        const double on = p.t_on_s + origin_s;
        const double off = p.t_off_s + origin_s;
        return (incoming ? absolute_time_s > on && absolute_time_s <= off
                         : absolute_time_s >= on && absolute_time_s < off) ? 1.0 : 0.0;
    }
    case FULLMAG_FEM_TIME_PIECEWISE_LINEAR: {
        if (time_s <= waveform.points.front().time_s) return waveform.points.front().value;
        if (time_s >= waveform.points.back().time_s) return waveform.points.back().value;
        const auto upper = std::upper_bound(
            waveform.points.begin(), waveform.points.end(), time_s,
            [](double value, const fullmag_fem_time_point &point) { return value < point.time_s; });
        const auto &b = *upper;
        const auto &a = *(upper - 1);
        const double u = (time_s - a.time_s) / (b.time_s - a.time_s);
        return a.value + u * (b.value - a.value);
    }
    case FULLMAG_FEM_TIME_SINC_PULSE: {
        const auto &p = waveform.parameters.sinc_pulse;
        const double x = 2.0 * 3.14159265358979323846 * p.cutoff_hz * (time_s - p.t0_s);
        return p.amplitude * stable_sinc(x);
    }
    case FULLMAG_FEM_TIME_HOST_EXPRESSION:
        return fullmag_time_expression_eval(
            waveform.time_program.data(), waveform.time_program.size(), time_s);
    default:
        return 0.0;
    }
}

} // namespace fullmag::fem
