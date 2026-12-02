/* Pure C++ policy helpers for binding CUDA device selection and applying host
 * wait-mode scheduling flags cleanly without exposing raw CUDA headers to tests.
 */
#ifndef FULLMAG_FDM_CUDA_WAIT_MODE_POLICY_HPP
#define FULLMAG_FDM_CUDA_WAIT_MODE_POLICY_HPP

#include "fullmag_cuda_wait_mode.h"

#include <cstring>
#include <optional>
#include <string>

namespace fullmag::fdm {

struct CudaWaitModeMaskConfig {
    unsigned int schedule_mask = 0;
    unsigned int schedule_auto = 0;
    unsigned int schedule_spin = 0;
    unsigned int schedule_yield = 0;
    unsigned int schedule_blocking = 0;
    unsigned int writable_non_schedule_mask = 0;
};

struct CudaWaitModePolicyOps {
    void *ctx = nullptr;
    int (*get_device)(void *, int *) = nullptr;
    int (*set_device)(void *, int) = nullptr;
    int (*get_device_flags)(void *, unsigned int *) = nullptr;
    int (*set_device_flags)(void *, unsigned int) = nullptr;
    const char *(*error_string)(void *, int) = nullptr;
};

inline std::string format_cuda_policy_op_error(
    const char *operation,
    const CudaWaitModePolicyOps &ops,
    int code)
{
    const char *detail =
        (ops.error_string != nullptr) ? ops.error_string(ops.ctx, code) : nullptr;
    if (detail != nullptr && *detail != '\0') {
        return std::string(operation) + " failed: " + detail;
    }
    return std::string(operation) + " failed";
}

inline unsigned int compute_cuda_set_device_flags(
    unsigned int current_flags,
    unsigned int schedule,
    const CudaWaitModeMaskConfig &cfg) noexcept
{
    // Preserve only flags explicitly known to be accepted by cudaSetDeviceFlags;
    // implicit read-only bits such as cudaDeviceMapHost must be stripped.
    return (current_flags & cfg.writable_non_schedule_mask) |
           (schedule & cfg.schedule_mask);
}

inline bool parse_cuda_wait_mode_env(
    const char *raw,
    uint32_t &requested,
    uint32_t &resolution,
    unsigned int &schedule,
    const CudaWaitModeMaskConfig &cfg,
    std::string &error)
{
    requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT;
    resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT;
    schedule = 0;
    if (raw == nullptr || *raw == '\0' || std::strcmp(raw, "default") == 0) {
        return true;
    }
    if (std::strcmp(raw, "spin") == 0) {
        requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_SPIN;
        resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED;
        schedule = cfg.schedule_spin;
        return true;
    }
    if (std::strcmp(raw, "yield") == 0) {
        requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_YIELD;
        resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED;
        schedule = cfg.schedule_yield;
        return true;
    }
    if (std::strcmp(raw, "blocking") == 0) {
        requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_BLOCKING;
        resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED;
        schedule = cfg.schedule_blocking;
        return true;
    }
    error = std::string(
                "FULLMAG_CUDA_WAIT_MODE must be default, spin, yield or blocking; got '") +
            raw + "'";
    return false;
}

inline uint32_t resolve_effective_wait_mode(
    unsigned int schedule_flags,
    const CudaWaitModeMaskConfig &cfg) noexcept
{
    if (schedule_flags == cfg.schedule_auto) {
        return FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_AUTO;
    }
    if (schedule_flags == cfg.schedule_spin) {
        return FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_SPIN;
    }
    if (schedule_flags == cfg.schedule_yield) {
        return FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_YIELD;
    }
    if (schedule_flags == cfg.schedule_blocking) {
        return FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_BLOCKING;
    }
    return FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_UNKNOWN;
}

inline bool resolve_and_apply_cuda_wait_mode(
    std::optional<int> requested_device,
    const char *env_wait_mode,
    const CudaWaitModeMaskConfig &cfg,
    const CudaWaitModePolicyOps &ops,
    int &out_device,
    fullmag_cuda_wait_mode_provenance_v1 &out_provenance,
    std::string &error)
{
    error.clear();
    if (ops.get_device == nullptr || ops.set_device == nullptr ||
        ops.get_device_flags == nullptr || ops.set_device_flags == nullptr) {
        error = "CUDA wait-mode policy callbacks are incomplete";
        return false;
    }

    int target_device = -1;
    if (requested_device.has_value()) {
        target_device = *requested_device;
    } else {
        const int get_dev_rc = ops.get_device(ops.ctx, &target_device);
        if (get_dev_rc != 0) {
            error = format_cuda_policy_op_error("cudaGetDevice", ops, get_dev_rc);
            return false;
        }
    }
    const int set_dev_rc = ops.set_device(ops.ctx, target_device);
    if (set_dev_rc != 0) {
        error = format_cuda_policy_op_error("cudaSetDevice", ops, set_dev_rc);
        return false;
    }
    out_device = target_device;

    uint32_t requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT;
    uint32_t resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT;
    unsigned int schedule = 0;
    if (!parse_cuda_wait_mode_env(
            env_wait_mode, requested, resolution, schedule, cfg, error)) {
        return false;
    }

    unsigned int current_flags = 0;
    const int get_flags_rc = ops.get_device_flags(ops.ctx, &current_flags);
    if (get_flags_rc != 0) {
        error = format_cuda_policy_op_error("cudaGetDeviceFlags", ops, get_flags_rc);
        return false;
    }
    if (resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED) {
        const unsigned int next_flags =
            compute_cuda_set_device_flags(current_flags, schedule, cfg);
        const int set_flags_rc = ops.set_device_flags(ops.ctx, next_flags);
        if (set_flags_rc != 0) {
            error = format_cuda_policy_op_error("cudaSetDeviceFlags", ops, set_flags_rc);
            return false;
        }
    }

    unsigned int applied = 0;
    const int applied_rc = ops.get_device_flags(ops.ctx, &applied);
    if (applied_rc != 0) {
        error = format_cuda_policy_op_error("cudaGetDeviceFlags", ops, applied_rc);
        return false;
    }

    const unsigned int schedule_flags = applied & cfg.schedule_mask;
    if (resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED &&
        schedule_flags != schedule) {
        const char *mode_name =
            (env_wait_mode != nullptr && *env_wait_mode != '\0') ? env_wait_mode : "default";
        error = std::string("FULLMAG_CUDA_WAIT_MODE=") + mode_name +
                " was not applied by CUDA";
        return false;
    }

    const uint32_t effective = resolve_effective_wait_mode(schedule_flags, cfg);
    out_provenance = {
        FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1,
        static_cast<uint32_t>(sizeof(fullmag_cuda_wait_mode_provenance_v1)),
        requested,
        resolution,
        effective,
        schedule_flags};
    return true;
}

} // namespace fullmag::fdm

#endif
