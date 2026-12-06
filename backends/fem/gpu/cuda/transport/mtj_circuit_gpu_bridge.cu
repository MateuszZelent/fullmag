#include "gpu/cuda/transport/mtj_circuit_gpu_bridge.hpp"

// Isolated CUDA translation unit: only this file (and mtj_circuit_bridge.cpp /
// circuit_network.cpp) sees mtj_abi_v1.h and circuit_network_cuda.cuh.
#include "circuit_network.hpp"
#include "circuit_network_cuda.cuh"

#include <cuda_runtime.h>

#include <cstring>
#include <string>
#include <type_traits>
#include <vector>

namespace fullmag::fem::transport {

namespace {

static_assert(
    std::is_trivially_copyable_v<fullmag::fdm::mtj_circuit::CircuitParamsPod>,
    "CircuitParamsPod must remain trivially copyable for GPU upload");
static_assert(
    std::is_trivially_copyable_v<fullmag::fdm::mtj_circuit::CircuitRuntimePod>,
    "CircuitRuntimePod must remain trivially copyable for atomic device RK rollback");
static_assert(
    std::is_trivially_copyable_v<fullmag::fdm::mtj_circuit::DeviceCircuitStageStatus>,
    "DeviceCircuitStageStatus must remain trivially copyable for pinned bounce readback");

bool cuda_ok(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("FEM GPU MTJ circuit ") + what + " failed: " + cudaGetErrorString(rc);
    return false;
}

template <typename T>
void free_dev(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFree(ptr);
        ptr = nullptr;
    }
}

template <typename T>
void free_pinned(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFreeHost(ptr);
        ptr = nullptr;
    }
}

} // namespace

struct MtjCircuitGpuBridge::Impl {
    fullmag::fdm::mtj_circuit::CircuitParamsPod params{};
    fullmag::fdm::mtj_circuit::CircuitParamsPod *d_params = nullptr;
    fullmag::fdm::mtj_circuit::CircuitRuntimePod *d_runtime = nullptr;
    fullmag::fdm::mtj_circuit::CircuitRuntimePod *d_runtime_backup = nullptr;
    double *d_dc_prog = nullptr;
    uint64_t dc_prog_len = 0u;
    double *d_fl_prog = nullptr;
    uint64_t fl_prog_len = 0u;
    double *d_v_junc_guess = nullptr;
    double *h_v_junc_pinned = nullptr;
    fullmag::fdm::mtj_circuit::DeviceCircuitStageStatus *d_status = nullptr;
    fullmag::fdm::mtj_circuit::DeviceCircuitStageStatus *h_status_pinned = nullptr;
    bool initialized_mirror = false;
    bool initialized_backup = false;

    ~Impl()
    {
        release();
    }

    void release() noexcept
    {
        free_dev(d_params);
        free_dev(d_runtime);
        free_dev(d_runtime_backup);
        free_dev(d_dc_prog);
        free_dev(d_fl_prog);
        free_dev(d_v_junc_guess);
        free_pinned(h_v_junc_pinned);
        free_dev(d_status);
        free_pinned(h_status_pinned);
        dc_prog_len = 0u;
        fl_prog_len = 0u;
        initialized_mirror = false;
        initialized_backup = false;
    }
};

MtjCircuitGpuBridge::MtjCircuitGpuBridge()
    : impl_(std::make_unique<Impl>())
{
}

MtjCircuitGpuBridge::~MtjCircuitGpuBridge() = default;

bool MtjCircuitGpuBridge::initialize(const MtjCircuitBridgeConfig &cfg, std::string &error)
{
    error.clear();
    impl_->release();

    fullmag_fdm_mtj_circuit_attach_desc_v1 attach{};
    attach.base.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    attach.base.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    attach.base.prefix.struct_size = static_cast<uint32_t>(sizeof(fullmag_mtj_circuit_desc_v1));
    attach.base.prefix.reserved_flags = 0u;
    attach.base.prefix.required_features = FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE;
    attach.base.prefix.reserved0 = 0u;
    attach.base.topology = cfg.topology;
    attach.base.dc_source_kind = cfg.dc_source_kind;
    attach.base.rf_enabled = cfg.rf_enabled;
    attach.base.has_r_load = cfg.has_r_load;
    attach.base.z0_ohm = cfg.z0_ohm;
    attach.base.r_series_ohm = cfg.r_series_ohm;
    attach.base.r_shunt_ohm = cfg.r_shunt_ohm;
    attach.base.c_pad_f = cfg.c_pad_f;
    attach.base.l_field_line_h = cfg.l_field_line_h;
    attach.base.bias_tee_c_f = cfg.bias_tee_c_f;
    attach.base.bias_tee_l_h = cfg.bias_tee_l_h;
    attach.base.r_load_ohm = cfg.r_load_ohm;
    attach.base.dc_bias_si = cfg.dc_bias_si;
    attach.base.rf_v_th_peak_v = cfg.rf_v_th_peak_v;
    attach.base.rf_frequency_hz = cfg.rf_frequency_hz;
    attach.base.rf_phase_rad = cfg.rf_phase_rad;

    attach.tunnel_barrier_index = 0u;
    attach.ideal_bias_tee = cfg.ideal_bias_tee;
    attach.lockin_enabled = cfg.lockin_enabled;
    attach.newton_max_iters = cfg.newton_max_iters;
    attach.newton_tol_v = cfg.newton_tol_v;
    attach.lockin_window_start_s = cfg.lockin_window_start_s;
    attach.lockin_window_end_s = cfg.lockin_window_end_s;
    attach.dc_envelope_program =
        cfg.dc_envelope_program.empty() ? nullptr : cfg.dc_envelope_program.data();
    attach.dc_envelope_program_len = static_cast<uint64_t>(cfg.dc_envelope_program.size());
    attach.fl_ext_program =
        cfg.fl_ext_program.empty() ? nullptr : cfg.fl_ext_program.data();
    attach.fl_ext_program_len = static_cast<uint64_t>(cfg.fl_ext_program.size());
    attach.initial_state = nullptr;
    attach.fl_ext_current_a = cfg.fl_ext_current_a;
    attach.v_dc_baseline_v = cfg.v_dc_baseline_v;

    bool abi_error = false;
    const char *err_cstr = nullptr;
    if (!fullmag::fdm::mtj_circuit::circuit_params_from_attach_desc(
            attach,
            cfg.r_p_ref_4t_ohm,
            cfg.v_breakdown_v,
            impl_->params,
            abi_error,
            err_cstr)) {
        (void)abi_error;
        error = err_cstr != nullptr ? err_cstr : "mtj_circuit_init_failed";
        return false;
    }

    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&impl_->d_params),
                            sizeof(impl_->params)), "allocate CircuitParamsPod", error) ||
        !cuda_ok(cudaMemcpy(impl_->d_params, &impl_->params, sizeof(impl_->params),
                            cudaMemcpyHostToDevice), "upload CircuitParamsPod", error) ||
        !cuda_ok(cudaMalloc(reinterpret_cast<void **>(&impl_->d_runtime),
                            sizeof(fullmag::fdm::mtj_circuit::CircuitRuntimePod)),
                 "allocate CircuitRuntimePod", error) ||
        !cuda_ok(cudaMemset(impl_->d_runtime, 0,
                            sizeof(fullmag::fdm::mtj_circuit::CircuitRuntimePod)),
                 "zero CircuitRuntimePod", error) ||
        !cuda_ok(cudaMalloc(reinterpret_cast<void **>(&impl_->d_runtime_backup),
                            sizeof(fullmag::fdm::mtj_circuit::CircuitRuntimePod)),
                 "allocate CircuitRuntimePod backup", error) ||
        !cuda_ok(cudaMemset(impl_->d_runtime_backup, 0,
                            sizeof(fullmag::fdm::mtj_circuit::CircuitRuntimePod)),
                 "zero CircuitRuntimePod backup", error) ||
        !cuda_ok(cudaMalloc(reinterpret_cast<void **>(&impl_->d_v_junc_guess), sizeof(double)),
                 "allocate v_junc guess", error) ||
        !cuda_ok(cudaMallocHost(reinterpret_cast<void **>(&impl_->h_v_junc_pinned), sizeof(double)),
                 "allocate pinned v_junc guess", error) ||
        !cuda_ok(cudaMalloc(reinterpret_cast<void **>(&impl_->d_status),
                            sizeof(fullmag::fdm::mtj_circuit::DeviceCircuitStageStatus)),
                 "allocate DeviceCircuitStageStatus", error) ||
        !cuda_ok(cudaMallocHost(reinterpret_cast<void **>(&impl_->h_status_pinned),
                                sizeof(fullmag::fdm::mtj_circuit::DeviceCircuitStageStatus)),
                 "allocate pinned DeviceCircuitStageStatus", error)) {
        impl_->release();
        return false;
    }

    if (!cfg.dc_envelope_program.empty()) {
        impl_->dc_prog_len = static_cast<uint64_t>(cfg.dc_envelope_program.size());
        const size_t bytes = cfg.dc_envelope_program.size() * sizeof(double);
        if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&impl_->d_dc_prog), bytes),
                     "allocate dc_envelope_program", error) ||
            !cuda_ok(cudaMemcpy(impl_->d_dc_prog, cfg.dc_envelope_program.data(), bytes,
                                cudaMemcpyHostToDevice),
                     "upload dc_envelope_program", error)) {
            impl_->release();
            return false;
        }
    }
    if (!cfg.fl_ext_program.empty()) {
        impl_->fl_prog_len = static_cast<uint64_t>(cfg.fl_ext_program.size());
        const size_t bytes = cfg.fl_ext_program.size() * sizeof(double);
        if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&impl_->d_fl_prog), bytes),
                     "allocate fl_ext_program", error) ||
            !cuda_ok(cudaMemcpy(impl_->d_fl_prog, cfg.fl_ext_program.data(), bytes,
                                cudaMemcpyHostToDevice),
                     "upload fl_ext_program", error)) {
            impl_->release();
            return false;
        }
    }

    impl_->initialized_mirror = false;
    impl_->initialized_backup = false;
    return true;
}

const double *MtjCircuitGpuBridge::device_stage_v_junc_ptr() const noexcept
{
    return impl_->d_runtime != nullptr ? &impl_->d_runtime->y_stage[0] : nullptr;
}

const double *MtjCircuitGpuBridge::device_stage_i_field_line_ptr() const noexcept
{
    return impl_->d_runtime != nullptr ? &impl_->d_runtime->stage.i_field_line_a : nullptr;
}

const uint32_t *MtjCircuitGpuBridge::device_last_converged_ptr() const noexcept
{
    return impl_->d_runtime != nullptr ? &impl_->d_runtime->last_converged : nullptr;
}

bool MtjCircuitGpuBridge::launch_linear_stage_solve(
    double t_stage_s,
    double dt_stage_s,
    const double *d_g_mtj,
    const double *d_max_unit_delta_phi,
    void *raw_stream,
    std::string &error)
{
    if (impl_->d_params == nullptr || impl_->d_runtime == nullptr || d_g_mtj == nullptr) {
        error = "FEM GPU MTJ circuit linear solve called before initialization";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    fullmag::fdm::mtj_circuit::circuit_linear_stage_solve_kernel<<<1, 1, 0, stream>>>(
        impl_->d_params,
        impl_->d_runtime,
        t_stage_s,
        dt_stage_s,
        d_g_mtj,
        d_max_unit_delta_phi,
        nullptr,
        impl_->d_dc_prog,
        impl_->dc_prog_len,
        impl_->d_fl_prog,
        impl_->fl_prog_len,
        nullptr);
    if (!cuda_ok(cudaPeekAtLastError(), "launch circuit_linear_stage_solve_kernel", error)) {
        return false;
    }
    impl_->initialized_mirror = true;
    return true;
}

bool MtjCircuitGpuBridge::launch_prepare_stage(
    double t_stage_s,
    const double *d_g0_linear,
    void *raw_stream,
    double &out_v_junc_guess,
    uint64_t &out_d2h_bytes,
    std::string &error)
{
    out_d2h_bytes = 0u;
    if (impl_->d_params == nullptr || impl_->d_runtime == nullptr) {
        error = "FEM GPU MTJ circuit prepare stage called before initialization";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    fullmag::fdm::mtj_circuit::circuit_prepare_stage_kernel<<<1, 1, 0, stream>>>(
        impl_->d_params,
        impl_->d_runtime,
        t_stage_s,
        d_g0_linear,
        impl_->d_dc_prog,
        impl_->dc_prog_len,
        impl_->d_fl_prog,
        impl_->fl_prog_len,
        impl_->d_v_junc_guess);
    if (!cuda_ok(cudaPeekAtLastError(), "launch circuit_prepare_stage_kernel", error) ||
        !cuda_ok(cudaMemcpyAsync(
                     impl_->h_v_junc_pinned,
                     impl_->d_v_junc_guess,
                     sizeof(double),
                     cudaMemcpyDeviceToHost,
                     stream),
                 "copy v_junc_guess", error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync v_junc_guess", error)) {
        return false;
    }
    out_v_junc_guess = *impl_->h_v_junc_pinned;
    out_d2h_bytes = sizeof(double);
    return true;
}

bool MtjCircuitGpuBridge::launch_nonlinear_newton_step(
    double t_stage_s,
    double dt_stage_s,
    const double *d_i_mtj,
    const double *d_g_tan,
    const double *d_max_delta_phi,
    uint32_t iter_index,
    bool force_dc_steady,
    void *raw_stream,
    MtjGpuCircuitStepStatus &out_status,
    uint64_t &out_d2h_bytes,
    std::string &error)
{
    out_status = {};
    out_d2h_bytes = 0u;
    if (impl_->d_params == nullptr || impl_->d_runtime == nullptr ||
        d_i_mtj == nullptr || d_g_tan == nullptr) {
        error = "FEM GPU MTJ circuit nonlinear Newton step called before initialization";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    fullmag::fdm::mtj_circuit::circuit_nonlinear_newton_step_kernel<<<1, 1, 0, stream>>>(
        impl_->d_params,
        impl_->d_runtime,
        t_stage_s,
        dt_stage_s,
        d_i_mtj,
        d_g_tan,
        d_max_delta_phi,
        nullptr,
        impl_->d_dc_prog,
        impl_->dc_prog_len,
        impl_->d_fl_prog,
        impl_->fl_prog_len,
        iter_index,
        force_dc_steady ? 1u : 0u,
        impl_->d_status);
    if (!cuda_ok(cudaPeekAtLastError(), "launch circuit_nonlinear_newton_step_kernel", error) ||
        !cuda_ok(cudaMemcpyAsync(
                     impl_->h_status_pinned,
                     impl_->d_status,
                     sizeof(fullmag::fdm::mtj_circuit::DeviceCircuitStageStatus),
                     cudaMemcpyDeviceToHost,
                     stream),
                 "copy circuit stage status", error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync circuit stage status", error)) {
        return false;
    }
    out_status.v_junc_v = impl_->h_status_pinned->v_junc_v;
    out_status.dv_junc_v = impl_->h_status_pinned->dv_junc_v;
    out_status.dv_junc_signed_v = impl_->h_status_pinned->dv_junc_signed_v;
    out_status.max_residual = impl_->h_status_pinned->max_residual;
    out_status.singular = impl_->h_status_pinned->singular;
    out_d2h_bytes = sizeof(fullmag::fdm::mtj_circuit::DeviceCircuitStageStatus);
    return true;
}

bool MtjCircuitGpuBridge::launch_commit_dc_equilibrium(
    double t0,
    const double *d_i_mtj,
    const double *d_g_tan,
    const double *d_max_delta_phi,
    void *raw_stream,
    std::string &error)
{
    if (impl_->d_params == nullptr || impl_->d_runtime == nullptr ||
        d_i_mtj == nullptr || d_g_tan == nullptr) {
        error = "FEM GPU MTJ circuit commit DC equilibrium called before initialization";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    fullmag::fdm::mtj_circuit::circuit_commit_dc_equilibrium_kernel<<<1, 1, 0, stream>>>(
        impl_->d_params,
        impl_->d_runtime,
        t0,
        d_i_mtj,
        d_g_tan,
        d_max_delta_phi,
        impl_->d_dc_prog,
        impl_->dc_prog_len,
        impl_->d_fl_prog,
        impl_->fl_prog_len);
    if (!cuda_ok(cudaPeekAtLastError(), "launch circuit_commit_dc_equilibrium_kernel", error)) {
        return false;
    }
    impl_->initialized_mirror = true;
    return true;
}

bool MtjCircuitGpuBridge::launch_sync_nonlinear_stage_record(
    double t_stage_s,
    bool commit_initial_accepted,
    const double *d_i_mtj,
    const double *d_g_tan,
    const double *d_max_delta_phi,
    void *raw_stream,
    std::string &error)
{
    if (impl_->d_params == nullptr || impl_->d_runtime == nullptr ||
        d_i_mtj == nullptr || d_g_tan == nullptr) {
        error = "FEM GPU MTJ circuit sync stage record called before initialization";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    fullmag::fdm::mtj_circuit::circuit_sync_nonlinear_stage_record_kernel<<<1, 1, 0, stream>>>(
        impl_->d_params,
        impl_->d_runtime,
        t_stage_s,
        commit_initial_accepted ? 1u : 0u,
        d_i_mtj,
        d_g_tan,
        d_max_delta_phi,
        nullptr,
        impl_->d_dc_prog,
        impl_->dc_prog_len,
        impl_->d_fl_prog,
        impl_->fl_prog_len);
    return cuda_ok(cudaPeekAtLastError(), "launch circuit_sync_nonlinear_stage_record_kernel", error);
}

bool MtjCircuitGpuBridge::launch_commit_accepted_step(
    double t_n,
    double dt,
    void *raw_stream,
    std::string &error)
{
    if (impl_->d_params == nullptr || impl_->d_runtime == nullptr) {
        error = "FEM GPU MTJ circuit commit accepted step called before initialization";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    fullmag::fdm::mtj_circuit::circuit_commit_accepted_step_kernel<<<1, 1, 0, stream>>>(
        impl_->d_params,
        impl_->d_runtime,
        t_n,
        dt,
        impl_->d_dc_prog,
        impl_->dc_prog_len);
    return cuda_ok(cudaPeekAtLastError(), "launch circuit_commit_accepted_step_kernel", error);
}

bool MtjCircuitGpuBridge::copy_transaction_state(
    bool restore,
    void *raw_stream,
    std::string &error)
{
    if (impl_->d_runtime == nullptr || impl_->d_runtime_backup == nullptr) {
        return true;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    auto *src = restore ? impl_->d_runtime_backup : impl_->d_runtime;
    auto *dst = restore ? impl_->d_runtime : impl_->d_runtime_backup;
    if (!cuda_ok(cudaMemcpyAsync(
                     dst,
                     src,
                     sizeof(fullmag::fdm::mtj_circuit::CircuitRuntimePod),
                     cudaMemcpyDeviceToDevice,
                     stream),
                 "copy circuit transaction state",
                 error)) {
        return false;
    }
    if (restore) {
        impl_->initialized_mirror = impl_->initialized_backup;
    } else {
        impl_->initialized_backup = impl_->initialized_mirror;
    }
    return true;
}

bool MtjCircuitGpuBridge::sync_to_host_observables(
    void *raw_stream,
    MtjCircuitStageStateData *out_stage,
    MtjElectricalObservablesData *out_obs,
    double *out_r_p_ref_ohm,
    std::string &error) const
{
    if (impl_->d_runtime == nullptr) {
        error = "FEM GPU MTJ circuit runtime not initialized";
        return false;
    }
    auto stream = static_cast<cudaStream_t>(raw_stream);
    fullmag::fdm::mtj_circuit::CircuitRuntimePod host_rt{};
    if (!cuda_ok(cudaStreamSynchronize(stream), "sync stream for observables query", error) ||
        !cuda_ok(cudaMemcpy(&host_rt, impl_->d_runtime, sizeof(host_rt), cudaMemcpyDeviceToHost),
                 "download CircuitRuntimePod", error)) {
        return false;
    }
    if (out_stage != nullptr) {
        const auto &s = host_rt.stage;
        out_stage->time_s = s.time_s;
        out_stage->v_c_pad_v = s.v_c_pad_v;
        out_stage->v_c_bias_tee_v = s.v_c_bias_tee_v;
        out_stage->i_l_bias_tee_a = s.i_l_bias_tee_a;
        out_stage->i_l_field_line_a = s.i_l_field_line_a;
        out_stage->v_mtj_v = s.v_mtj_v;
        out_stage->i_mtj_a = s.i_mtj_a;
        out_stage->i_field_line_a = s.i_field_line_a;
        out_stage->r_mtj_ohm = s.r_mtj_ohm;
        out_stage->g_mtj_s = s.g_mtj_s;
        out_stage->max_barrier_voltage_v = s.max_barrier_voltage_v;
        out_stage->lockin_v_dc_acc = s.lockin_v_dc_acc;
        out_stage->lockin_in_phase_acc = s.lockin_in_phase_acc;
        out_stage->lockin_quad_acc = s.lockin_quad_acc;
        out_stage->lockin_weight_s = s.lockin_weight_s;
    }
    if (out_obs != nullptr) {
        fullmag_mtj_electrical_observables_v1 obs{};
        fullmag::fdm::mtj_circuit::compute_electrical_observables(impl_->params, host_rt, obs);
        out_obs->time_s = obs.time_s;
        out_obs->mtj_resistance_ohm = obs.mtj_resistance_ohm;
        out_obs->mtj_conductance_s = obs.mtj_conductance_s;
        out_obs->mtj_voltage_v = obs.mtj_voltage_v;
        out_obs->mtj_current_a = obs.mtj_current_a;
        out_obs->mtj_tmr_ratio = obs.mtj_tmr_ratio;
        out_obs->mtj_joule_power_w = obs.mtj_joule_power_w;
        out_obs->mtj_breakdown_ratio = obs.mtj_breakdown_ratio;
        out_obs->spin_diode_rectified_voltage_v = obs.spin_diode_rectified_voltage_v;
        out_obs->spin_diode_in_phase_v = obs.spin_diode_in_phase_v;
        out_obs->spin_diode_quadrature_v = obs.spin_diode_quadrature_v;
        out_obs->spin_diode_sensitivity_v_per_w = obs.spin_diode_sensitivity_v_per_w;
    }
    if (out_r_p_ref_ohm != nullptr) {
        *out_r_p_ref_ohm = impl_->params.r_p_ref_ohm;
    }
    return true;
}

bool MtjCircuitGpuBridge::is_initialized_host_mirror() const noexcept
{
    return impl_->initialized_mirror;
}

void MtjCircuitGpuBridge::set_initialized_host_mirror(bool v) noexcept
{
    impl_->initialized_mirror = v;
}

uint32_t MtjCircuitGpuBridge::newton_max_iters() const noexcept
{
    return (impl_->params.newton_max_iters > 0u) ? impl_->params.newton_max_iters : 24u;
}

double MtjCircuitGpuBridge::newton_tol_v() const noexcept
{
    return (impl_->params.newton_tol_v > 0.0) ? impl_->params.newton_tol_v : 1.0e-12;
}

double MtjCircuitGpuBridge::r_p_ref_ohm() const noexcept
{
    return impl_->params.r_p_ref_ohm;
}

} // namespace fullmag::fem::transport
