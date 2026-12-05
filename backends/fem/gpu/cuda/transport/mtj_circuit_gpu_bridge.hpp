#pragma once

#include "cpu/mfem/transport/mtj_circuit_bridge.hpp"

#include <cstdint>
#include <memory>
#include <string>

namespace fullmag::fem::transport {

/**
 * Plain-C++ POD mirroring DeviceCircuitStageStatus without including
 * backends/fdm/core/circuit_network_cuda.cuh or mtj_abi_v1.h.
 */
struct MtjGpuCircuitStepStatus {
    double v_junc_v = 0.0;
    double dv_junc_v = 0.0;
    double dv_junc_signed_v = 0.0;
    double max_residual = 0.0;
    uint32_t singular = 0u;
    uint32_t reserved0 = 0u;
};

/**
 * Isolated CUDA translation-unit bridge wrapping backends/fdm/core/circuit_network_cuda.cuh
 * for FEM GPU while keeping mtj_abi_v1.h isolated from fullmag_fem_mtj_transport.h.
 */
class MtjCircuitGpuBridge {
public:
    MtjCircuitGpuBridge();
    ~MtjCircuitGpuBridge();

    MtjCircuitGpuBridge(const MtjCircuitGpuBridge &) = delete;
    MtjCircuitGpuBridge &operator=(const MtjCircuitGpuBridge &) = delete;

    bool initialize(const MtjCircuitBridgeConfig &cfg, std::string &error);

    const double *device_stage_v_junc_ptr() const noexcept;
    const double *device_stage_i_field_line_ptr() const noexcept;
    const uint32_t *device_last_converged_ptr() const noexcept;

    bool launch_linear_stage_solve(
        double t_stage_s,
        double dt_stage_s,
        const double *d_g_mtj,
        const double *d_max_unit_delta_phi,
        void *raw_stream,
        std::string &error);

    bool launch_prepare_stage(
        double t_stage_s,
        const double *d_g0_linear,
        void *raw_stream,
        double &out_v_junc_guess,
        uint64_t &out_d2h_bytes,
        std::string &error);

    bool launch_nonlinear_newton_step(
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
        std::string &error);

    bool launch_commit_dc_equilibrium(
        double t0,
        const double *d_i_mtj,
        const double *d_g_tan,
        const double *d_max_delta_phi,
        void *raw_stream,
        std::string &error);

    bool launch_sync_nonlinear_stage_record(
        double t_stage_s,
        bool commit_initial_accepted,
        const double *d_i_mtj,
        const double *d_g_tan,
        const double *d_max_delta_phi,
        void *raw_stream,
        std::string &error);

    bool launch_commit_accepted_step(
        double t_n,
        double dt,
        void *raw_stream,
        std::string &error);

    bool copy_transaction_state(
        bool restore,
        void *raw_stream,
        std::string &error);

    bool sync_to_host_observables(
        void *raw_stream,
        MtjCircuitStageStateData *out_stage,
        MtjElectricalObservablesData *out_obs,
        double *out_r_p_ref_ohm,
        std::string &error) const;

    bool is_initialized_host_mirror() const noexcept;
    void set_initialized_host_mirror(bool v) noexcept;
    uint32_t newton_max_iters() const noexcept;
    double newton_tol_v() const noexcept;
    double r_p_ref_ohm() const noexcept;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fem::transport
