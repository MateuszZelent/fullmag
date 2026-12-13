#include "nonlinear_execution.hpp"

int fullmag_fem_backend_trace_driven_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    (void)request;
    (void)on_accepted_point;
    (void)callback_user_data;
    (void)summary;
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, [&](auto) {
        fullmag_fem_set_handle_error(handle, "GPU continuation is unavailable in this build");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    });
}

int fullmag_fem_backend_trace_autonomous_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    (void)request;
    (void)on_accepted_point;
    (void)callback_user_data;
    (void)summary;
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, [&](auto) {
        fullmag_fem_set_handle_error(handle, "GPU continuation is unavailable in this build");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    });
}
