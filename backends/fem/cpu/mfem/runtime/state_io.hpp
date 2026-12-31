#pragma once

#include "fullmag_fem.h"

#include <cstdint>
#include <string>

namespace fullmag::fem {

struct Context;

/*
 * Synchronize and expose native FEM context state I/O.
 *
 * This module owns host/device magnetization readback, observable field copy
 * semantics, external magnetization upload, cache invalidation, and post-upload
 * field-buffer refresh. It keeps C ABI state I/O behavior out of context
 * construction and interaction modules.
 *
 * It does not compute fields, advance integrators, own snapshots, or publish
 * step metrics.
 */
bool context_sync_gpu_magnetization_to_host(Context &ctx, std::string &error);
int context_copy_field_f64(
    Context &ctx,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len,
    std::string &error);
int context_copy_linearization_field_f64(
    const Context &ctx,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len,
    std::string &error);
int context_upload_magnetization_f64(
    Context &ctx,
    const double *m_xyz,
    uint64_t len,
    std::string &error);
int context_restore_accepted_state_v1(
    Context &ctx,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s,
    std::string &error);
int context_export_accepted_control_v1(
    const Context &ctx,
    uint64_t accepted_step,
    double accepted_time_s,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written,
    std::string &error);
int context_restore_accepted_state_v2(
    Context &ctx,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s,
    const uint8_t *control,
    uint64_t control_len,
    std::string &error);
int context_export_cpu_poisson_v1(
    Context &ctx,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written,
    std::string &error);
int context_restore_cpu_poisson_v1(
    Context &ctx,
    const uint8_t *data,
    uint64_t len,
    std::string &error);

} // namespace fullmag::fem
