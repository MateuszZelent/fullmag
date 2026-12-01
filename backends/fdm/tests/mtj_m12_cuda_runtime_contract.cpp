/*
 * mtj_m12_cuda_runtime_contract.cpp - End-to-end CUDA runtime contract for
 * Slice M1.2A+B: variable-dz multilayer FVM + MgO Robin (linear & nonlinear BDR),
 * live VCMA, InterfaceCppSTT (FL + RL reaction), nonvariational Oersted +
 * elevated field-line superposition, persistent sweep reconfigure, dielectric
 * breakdown ABORT_STAGE + atomic rollback, checkpoint state restore, and strict
 * zero-warm-H2D/D2H device residency.
 */

#include "fullmag_fdm.h"
#include "mtj_abi_v1.h"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <vector>

namespace {

constexpr double kPi = 3.141592653589793238462643383279502884;
constexpr double kMu0 = 4.0 * kPi * 1.0e-7;

fullmag_fdm_mtj_charge_layer_desc_v1 make_charge_layer(
    uint32_t is_mag,
    uint32_t mag_idx,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    double dx,
    double dy,
    double dz,
    double origin_z,
    double sigma)
{
    fullmag_fdm_mtj_charge_layer_desc_v1 cl{};
    cl.is_magnetic_layer = is_mag;
    cl.magnetic_layer_index = mag_idx;
    cl.nx = nx;
    cl.ny = ny;
    cl.nz = nz;
    cl.reserved0 = 0;
    cl.dx_m = dx;
    cl.dy_m = dy;
    cl.dz_m = dz;
    cl.origin_z_m = origin_z;
    cl.sigma_scalar_spm = sigma;
    cl.sigma_cell_spm = nullptr;
    cl.active_mask = nullptr;
    cl.cell_count = static_cast<uint64_t>(nx) * ny * nz;
    return cl;
}

void check(bool condition, const char *msg, fullmag_fdm_backend *handle = nullptr) {
    if (!condition) {
        if (handle != nullptr) {
            const char *err = fullmag_fdm_backend_last_error(handle);
            std::fprintf(stderr, "FAIL: %s (last_error=%s)\n", msg, err ? err : "<null>");
        } else {
            std::fprintf(stderr, "FAIL: %s\n", msg);
        }
        std::exit(1);
    }
}

void check_close(double actual, double expected, double tol, const char *msg) {
    if (!std::isfinite(actual) || std::fabs(actual - expected) > tol) {
        std::fprintf(
            stderr,
            "FAIL: %s (actual=%.15g expected=%.15g diff=%.3e tol=%.3e)\n",
            msg, actual, expected, std::fabs(actual - expected), tol);
        std::exit(1);
    }
}

fullmag_abi_prefix_v1 make_prefix(uint32_t size, uint64_t features) {
    fullmag_abi_prefix_v1 p{};
    p.abi_version = FULLMAG_MTJ_ABI_V1;
    p.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    p.struct_size = size;
    p.reserved_flags = 0;
    p.required_features = features;
    p.reserved0 = 0;
    return p;
}

fullmag_fdm_execution_receipt_v2 get_receipt(fullmag_fdm_backend *handle) {
    fullmag_fdm_execution_receipt_v2 r{};
    r.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    r.struct_size = sizeof(r);
    check(fullmag_fdm_backend_execution_receipt_v2(handle, &r) == FULLMAG_FDM_OK,
          "execution_receipt_v2 failed");
    return r;
}

void run_linear_mtj_transport_vcma_stt_oersted_and_rollback_contract() {
    constexpr uint32_t nx = 4;
    constexpr uint32_t ny = 4;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;
    constexpr double dx = 5.0e-9;
    constexpr double dy = 5.0e-9;
    constexpr double dz_rl = 2.0e-9;
    constexpr double dz_fl = 1.5e-9;
    constexpr double dz_spacer = 0.21e-9; // Non-magnetic sub-nm bottom contact layer
    constexpr double face_area = dx * dy;
    constexpr double total_area = face_area * static_cast<double>(n_cells);

    // RL polarized along +z; FL tilted at 60 deg from +z in xz-plane so both
    // TMR, VCMA (m_z != 0), and InterfaceCppSTT (m_fl x m_rl != 0) are active!
    const double theta = kPi / 3.0;
    const double fl_mx0 = std::sin(theta);
    const double fl_mz0 = std::cos(theta);
    std::vector<double> m_rl(n_cells * 3, 0.0);
    std::vector<double> m_fl(n_cells * 3, 0.0);
    for (uint64_t i = 0; i < n_cells; ++i) {
        m_rl[3 * i + 2] = 1.0;
        m_fl[3 * i + 0] = fl_mx0;
        m_fl[3 * i + 2] = fl_mz0;
    }

    fullmag_fdm_layer_desc_v2 layers[2]{};
    layers[0].native_grid = {nx, ny, nz, dx, dy, dz_rl};
    layers[0].convolution_grid = {nx, ny, nz, dx, dy, dz_rl};
    layers[0].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
    layers[0].layer_index = 0;
    layers[0].z_offset_cells = 0;
    layers[0].material = {1.0e6, 1.5e-11, 0.02, 2.211e5};
    layers[0].initial_magnetization_xyz = m_rl.data();
    layers[0].initial_magnetization_len = m_rl.size();

    layers[1].native_grid = {nx, ny, nz, dx, dy, dz_fl};
    layers[1].convolution_grid = {nx, ny, nz, dx, dy, dz_fl};
    layers[1].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
    layers[1].layer_index = 1;
    layers[1].z_offset_cells = 1;
    layers[1].material = {1.0e6, 1.5e-11, 0.02, 2.211e5};
    layers[1].initial_magnetization_xyz = m_fl.data();
    layers[1].initial_magnetization_len = m_fl.size();

    fullmag_fdm_multilayer_plan_desc_v2 plan{};
    plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.layers = layers;
    plan.layer_count = 2;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "create_v2 returned null");

    // 1. Configure iPMA with live VCMA enabled on FL (layer 1).
    std::vector<uint32_t> face_cells(n_cells);
    std::vector<double> face_areas(n_cells, face_area);
    std::vector<uint32_t> vcma_map(n_cells);
    for (uint32_t i = 0; i < n_cells; ++i) {
        face_cells[i] = i;
        vcma_map[i] = i;
    }

    constexpr double k_s = 1.2e-3;           // J/m^2
    constexpr double vcma_xi = 60.0e-15;     // 60 fJ/(V*m)
    constexpr double t_b = 1.0e-9;           // 1 nm MgO barrier
    fullmag_fdm_mtj_ipma_desc_v1 ipma{};
    ipma.base.prefix = make_prefix(
        sizeof(fullmag_mtj_interfacial_anisotropy_desc_v1),
        FULLMAG_MTJ_FEAT_IPMA_VCMA);
    ipma.base.pointer_space = FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY;
    ipma.base.face_count = static_cast<uint32_t>(n_cells);
    ipma.base.k_s_j_per_m2 = k_s;
    ipma.base.vcma_xi_j_per_v_m = vcma_xi;
    ipma.base.barrier_thickness_m = t_b;
    ipma.base.normal_unit[2] = 1.0;
    ipma.base.vcma_enabled = 1;
    ipma.base.target_cell_or_node_ids = face_cells.data();
    ipma.base.face_area_m2 = face_areas.data();
    ipma.target_layer_index = 1;

    check(fullmag_fdm_backend_set_multilayer_mtj_v1(
              handle, nullptr, 0, nullptr, 0, &ipma, 1) == FULLMAG_FDM_OK,
          "set_multilayer_mtj_v1 with live VCMA failed");

    // 2. Configure 3-layer conducting stack:
    //    layer 0: non-magnetic 0.21 nm Ta seed (sigma = 5e5 S/m)
    //    layer 1: RL (mag layer 0, dz=2nm, sigma = 2e6 S/m)
    //    layer 2: FL (mag layer 1, dz=1.5nm, sigma = 2e6 S/m)
    //    barrier 0: MgO between charge layer 1 (RL) and charge layer 2 (FL)
    constexpr double sig_ta = 5.0e5;
    constexpr double sig_fm = 2.0e6;
    constexpr double g_p = 1.0e11;   // S/m^2 (RA_P = 10 Ohm*um^2)
    constexpr double g_ap = 4.0e10;  // S/m^2 (RA_AP = 25 Ohm*um^2)
    constexpr double r_s = 15.0;     // Ohm
    constexpr double v_bd = 1.2;     // V

    fullmag_fdm_mtj_charge_layer_desc_v1 charge_layers[3] = {
        make_charge_layer(0, UINT32_MAX, nx, ny, nz, dx, dy, dz_spacer, -dz_spacer, sig_ta),
        make_charge_layer(1, 0, nx, ny, nz, dx, dy, dz_rl, 0.0, sig_fm),
        make_charge_layer(1, 1, nx, ny, nz, dx, dy, dz_fl, dz_rl + t_b, sig_fm),
    };

    const double contact_rc[2] = {0.0, 0.0};

    fullmag_fdm_mtj_tunnel_barrier_desc_v1 barrier{};
    barrier.base.prefix = make_prefix(
        sizeof(fullmag_mtj_tunnel_barrier_desc_v1),
        FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN | FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT);
    barrier.base.barrier_formulation = FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN;
    barrier.base.refresh_mode = FULLMAG_MTJ_REFRESH_PER_RK_STAGE;
    barrier.base.reaction_on_reference = 1;
    barrier.base.breakdown_policy = FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE;
    barrier.base.g_p_s_per_m2 = g_p;
    barrier.base.g_ap_s_per_m2 = g_ap;
    barrier.base.torkance_dl_a1 = 2.0e-4; // J/(m^2*V)
    barrier.base.torkance_fl_b1 = 5.0e-5; // J/(m^2*V)
    barrier.base.v_breakdown_v = v_bd;
    barrier.lower_charge_layer_index = 1;
    barrier.upper_charge_layer_index = 2;
    barrier.lower_mag_layer_index = 0;
    barrier.upper_mag_layer_index = 1;
    barrier.pair_count = static_cast<uint32_t>(n_cells);
    barrier.pointer_space = FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY;
    barrier.enable_stt = 1;
    barrier.lower_cell_ids = face_cells.data();
    barrier.upper_cell_ids = face_cells.data();
    barrier.face_area_m2 = face_areas.data();
    barrier.barrier_thickness_m = t_b;

    fullmag_fdm_mtj_vcma_binding_v1 vcma_binding{};
    vcma_binding.ipma_index = 0;
    vcma_binding.tunnel_barrier_index = 0;
    vcma_binding.face_count = static_cast<uint32_t>(n_cells);
    vcma_binding.ipma_to_barrier_face_map = vcma_map.data();

    // Elevated field-line basis h_FL(r) = (0, 2.5e6, 0) m^-1 on FL and (0, 1.0e6, 0) on RL.
    std::vector<double> fl_basis_rl(n_cells * 3, 0.0);
    std::vector<double> fl_basis_fl(n_cells * 3, 0.0);
    for (uint64_t i = 0; i < n_cells; ++i) {
        fl_basis_rl[3 * i + 1] = 1.0e6;
        fl_basis_fl[3 * i + 1] = 2.5e6;
    }
    const double *fl_bases[2] = {fl_basis_rl.data(), fl_basis_fl.data()};

    fullmag_fdm_mtj_transport_stack_desc_v1 tr_desc{};
    tr_desc.prefix = make_prefix(
        sizeof(fullmag_fdm_mtj_transport_stack_desc_v1),
        FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN |
            FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT |
            FULLMAG_MTJ_FEAT_IPMA_VCMA |
            FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER);
    tr_desc.charge_layers = charge_layers;
    tr_desc.charge_layer_count = 3;
    tr_desc.barriers = &barrier;
    tr_desc.barrier_count = 1;
    tr_desc.vcma_bindings = &vcma_binding;
    tr_desc.vcma_binding_count = 1;
    tr_desc.interlayer_contact_resistance_ohm_m2 = contact_rc;
    tr_desc.bottom_terminal_layer_index = 0;
    tr_desc.top_terminal_layer_index = 2;
    tr_desc.bottom_terminal_cells = face_cells.data();
    tr_desc.bottom_terminal_cell_count = static_cast<uint32_t>(n_cells);
    tr_desc.top_terminal_cells = face_cells.data();
    tr_desc.top_terminal_cell_count = static_cast<uint32_t>(n_cells);
    tr_desc.cg_max_iters = 512;
    tr_desc.newton_max_iters = 16;
    tr_desc.cg_rel_tol = 1.0e-12;
    tr_desc.flux_balance_tol = 1.0e-10;
    tr_desc.oersted_enabled = 0;
    tr_desc.field_line_basis_xyz_per_mag_layer = fl_bases;
    tr_desc.field_line_basis_layer_count = 2;

    check(fullmag_fdm_backend_set_multilayer_mtj_transport_v1(handle, &tr_desc) == FULLMAG_FDM_OK,
          "set_multilayer_mtj_transport_v1 failed");

    // 3. Attach series_rectenna DC current source (I_dc = 10 uA => V_barrier ~ 0.35 V < 1.2 V).
    constexpr double i_dc = 1.0e-5;
    fullmag_fdm_mtj_circuit_attach_desc_v1 circ_desc{};
    circ_desc.base.prefix = make_prefix(
        sizeof(fullmag_mtj_circuit_desc_v1), FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    circ_desc.base.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
    circ_desc.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_CURRENT;
    circ_desc.base.z0_ohm = 50.0;
    circ_desc.base.r_series_ohm = r_s;
    circ_desc.base.dc_bias_si = i_dc;
    circ_desc.tunnel_barrier_index = 0;
    circ_desc.ideal_bias_tee = 1;
    circ_desc.newton_max_iters = 24;
    circ_desc.newton_tol_v = 1.0e-12;

    check(fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(handle, &circ_desc) == FULLMAG_FDM_OK,
          "set_multilayer_mtj_circuit_v1 failed");

    // 4. Verify analytic 1D series resistance & live VCMA & Oersted field-line superposition at t=0.
    std::vector<double> h_oe_fl(n_cells * 3, 0.0);
    check(fullmag_fdm_backend_copy_layer_h_oersted_f64(
              handle, 1, h_oe_fl.data(), h_oe_fl.size()) == FULLMAG_FDM_OK,
          "copy_layer_h_oersted_f64 failed", handle);
    check_close(h_oe_fl[1], i_dc * 2.5e6, 1.0e-6, "h_oersted_y must equal I_FL * h_FL_y");

    fullmag_mtj_circuit_stage_state_v1 st0{};
    fullmag_mtj_electrical_observables_v1 obs0{};
    fullmag_fdm_mtj_breakdown_info_v1 bd0{};
    check(fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
              handle, &st0, &obs0, &bd0) == FULLMAG_FDM_OK,
          "get_multilayer_mtj_electrical_v1 failed");

    // Exact 1D series resistance for uniform theta = 60 deg (cos_theta = 0.5):
    const double g_theta = 0.5 * (1.0 + fl_mz0) * g_p + 0.5 * (1.0 - fl_mz0) * g_ap;
    const double r_stack_exact =
        (dz_spacer / sig_ta + dz_rl / sig_fm + dz_fl / sig_fm + 1.0 / g_theta) / total_area;
    const double r_tot_exact = r_stack_exact + r_s;
    check_close(obs0.mtj_resistance_ohm, r_tot_exact, 1.0e-8 * r_tot_exact,
                "analytic 1D multilayer FVM + MgO Robin series resistance mismatch");
    check_close(st0.i_mtj_a, i_dc, 1.0e-14, "1D DC current conservation");
    check(bd0.triggered == 0, "breakdown must not trigger below v_breakdown");

    // Verify live VCMA in H_eff on FL (layer 1):
    // H_ipma_z = 2 * A_f * (k_s + (xi / t_b) * DeltaPhi) * m_z / (mu0 * Ms * V_cell)
    //          = 2 * (k_s + (xi / t_b) * DeltaPhi) * m_z / (mu0 * Ms * dz_fl)
    std::vector<double> h_eff_fl(n_cells * 3, 0.0);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 1, FULLMAG_FDM_OBSERVABLE_H_EFF,
              h_eff_fl.data(), h_eff_fl.size()) == FULLMAG_FDM_OK,
          "copy_layer_field_f64(H_EFF) failed");
    const double dphi_exact = i_dc / (g_theta * total_area);
    const double ks_eff_exact = k_s + (vcma_xi / t_b) * dphi_exact;
    const double h_ipma_z_exact =
        2.0 * ks_eff_exact * fl_mz0 / (kMu0 * 1.0e6 * dz_fl);
    check_close(h_eff_fl[2], h_ipma_z_exact, 1.0e-6 * std::fabs(h_ipma_z_exact),
                "H_eff_z must include live VCMA xi * DeltaPhi / t_b");
    check_close(h_eff_fl[1], i_dc * 2.5e6, 1.0e-6,
                "H_eff_y must include nonvariational h_oersted");

    // 5. Advance 5 Heun steps, verify RL & FL both evolve (InterfaceCppSTT + reaction_on_reference=1)
    //    and verify strict zero-warm-H2D/D2H device residency receipt!
    fullmag_fdm_step_stats stats{};
    for (int s = 0; s < 5; ++s) {
        check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
              "multilayer MTJ step failed");
    }

    std::vector<double> m_rl_after(n_cells * 3, 0.0);
    std::vector<double> m_fl_after(n_cells * 3, 0.0);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 0, FULLMAG_FDM_OBSERVABLE_M, m_rl_after.data(), m_rl_after.size()) ==
              FULLMAG_FDM_OK,
          "copy RL m failed");
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 1, FULLMAG_FDM_OBSERVABLE_M, m_fl_after.data(), m_fl_after.size()) ==
              FULLMAG_FDM_OK,
          "copy FL m failed");

    // Both FL and RL must have rotated due to InterfaceCppSTT with reaction_on_reference=1!
    const double fl_delta =
        std::fabs(m_fl_after[0] - fl_mx0) + std::fabs(m_fl_after[1]) + std::fabs(m_fl_after[2] - fl_mz0);
    const double rl_delta =
        std::fabs(m_rl_after[0]) + std::fabs(m_rl_after[1]) + std::fabs(m_rl_after[2] - 1.0);
    check(fl_delta > 1.0e-8, "FL must rotate under InterfaceCppSTT + VCMA + Oersted");
    check(rl_delta > 1.0e-9, "RL must experience reaction torque when reaction_on_reference=1");

    const auto receipt = get_receipt(handle);
    check(receipt.execution_class == FULLMAG_FDM_EXECUTION_DEVICE_RESIDENT,
          "execution_class must be DEVICE_RESIDENT");
    check(receipt.fallback_count == 0, "fallback_count must be 0");
    check(receipt.hot_loop_full_vector_h2d_count == 0, "zero warm-step full-vector H2D");
    check(receipt.hot_loop_full_vector_d2h_count == 0, "zero warm-step full-vector D2H");
    check(receipt.accounting_valid == 1, "execution receipt accounting must be valid");

    // 6. Test persistent sweep reconfigure -> trigger ABORT_STAGE breakdown -> verify ATOMIC ROLLBACK!
    fullmag_mtj_circuit_stage_state_v1 st_pre{};
    check(fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
              handle, &st_pre, nullptr, nullptr) == FULLMAG_FDM_OK,
          "pre-breakdown state query failed");

    // Drive I_dc = 100 uA => V_barrier ~ 3.5 V >> v_breakdown (1.2 V)!
    circ_desc.base.dc_bias_si = 1.0e-4;
    const double ext_h[3] = {0.0, 0.0, 1.0e4};
    check(fullmag_fdm_backend_reconfigure_multilayer_mtj_circuit_v1(
              handle, &circ_desc, ext_h, 1, 0) == FULLMAG_FDM_OK,
          "reconfigure_multilayer_mtj_circuit_v1 failed");

    fullmag_fdm_step_stats bd_stats{};
    const int bd_rc = fullmag_fdm_backend_step(handle, 1.0e-13, &bd_stats);
    check(bd_rc == FULLMAG_FDM_ERR_MTJ_BREAKDOWN,
          "step exceeding v_breakdown with ABORT_STAGE must return FULLMAG_FDM_ERR_MTJ_BREAKDOWN");

    // Verify magnetization and circuit stage state rolled back bit-for-bit!
    std::vector<double> m_fl_rolled(n_cells * 3, 0.0);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 1, FULLMAG_FDM_OBSERVABLE_M, m_fl_rolled.data(), m_fl_rolled.size()) ==
              FULLMAG_FDM_OK,
          "copy FL m after breakdown rollback failed");
    for (size_t i = 0; i < m_fl_after.size(); ++i) {
        check_close(m_fl_rolled[i], m_fl_after[i], 0.0,
                    "FL magnetization must roll back bit-for-bit on ABORT_STAGE breakdown");
    }

    fullmag_mtj_circuit_stage_state_v1 st_rolled{};
    fullmag_fdm_mtj_breakdown_info_v1 bd_info{};
    check(fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
              handle, &st_rolled, nullptr, &bd_info) == FULLMAG_FDM_OK,
          "post-breakdown electrical query failed");
    check_close(st_rolled.time_s, st_pre.time_s, 0.0,
                "circuit time_s must roll back bit-for-bit");
    check(bd_info.triggered == 1, "latched breakdown must report triggered == 1");
    check(bd_info.barrier_index == 0, "breakdown barrier_index == 0");
    check(bd_info.breakdown_ratio >= 1.0, "breakdown_ratio >= 1.0");
    check(bd_info.peak_voltage_v >= v_bd, "peak_voltage_v >= v_breakdown");

    // 7. Test explicit checkpoint state restore round-trip.
    st_pre.lockin_v_dc_acc = 1.25e-11;
    st_pre.lockin_weight_s = 2.0e-10;
    check(fullmag_fdm_backend_set_multilayer_mtj_circuit_state_v1(handle, &st_pre) ==
              FULLMAG_FDM_OK,
          "set_multilayer_mtj_circuit_state_v1 failed");
    fullmag_mtj_circuit_stage_state_v1 st_chk{};
    check(fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
              handle, &st_chk, nullptr, nullptr) == FULLMAG_FDM_OK,
          "checkpoint round-trip query failed");
    check_close(st_chk.lockin_v_dc_acc, 1.25e-11, 0.0, "checkpoint lockin_v_dc_acc");
    check_close(st_chk.lockin_weight_s, 2.0e-10, 0.0, "checkpoint lockin_weight_s");

    fullmag_fdm_backend_destroy(handle);
}

void run_nonlinear_bdr_v_half_cuda_contract() {
    constexpr uint32_t nx = 2;
    constexpr uint32_t ny = 2;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;
    constexpr double dx = 5.0e-9;
    constexpr double dy = 5.0e-9;
    constexpr double dz = 2.0e-9;
    constexpr double face_area = dx * dy;
    constexpr double total_area = face_area * static_cast<double>(n_cells);

    std::vector<double> m_p(n_cells * 3, 0.0);
    for (uint64_t i = 0; i < n_cells; ++i) {
        m_p[3 * i + 2] = 1.0; // Parallel alignment (cos_theta = +1)
    }

    fullmag_fdm_layer_desc_v2 layers[2]{};
    for (uint32_t li = 0; li < 2; ++li) {
        layers[li].native_grid = {nx, ny, nz, dx, dy, dz};
        layers[li].convolution_grid = {nx, ny, nz, dx, dy, dz};
        layers[li].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[li].layer_index = li;
        layers[li].z_offset_cells = static_cast<int32_t>(li);
        layers[li].material = {1.0e6, 1.5e-11, 0.02, 2.211e5};
        layers[li].initial_magnetization_xyz = m_p.data();
        layers[li].initial_magnetization_len = m_p.size();
    }

    fullmag_fdm_multilayer_plan_desc_v2 plan{};
    plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.layers = layers;
    plan.layer_count = 2;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "nonlinear create_v2 returned null");

    std::vector<uint32_t> face_cells(n_cells);
    std::vector<double> face_areas(n_cells, face_area);
    for (uint32_t i = 0; i < n_cells; ++i) face_cells[i] = i;

    constexpr double sigma = 1.0e7;
    constexpr double g_p = 1.0e11;
    constexpr double g_ap = 4.0e10;
    constexpr double c2_p = 0.8;   // V^-2
    constexpr double v_half = 0.6; // V
    constexpr double r_s = 10.0;
    constexpr double v_src = 0.5;

    fullmag_fdm_mtj_charge_layer_desc_v1 charge_layers[2] = {
        make_charge_layer(1, 0, nx, ny, nz, dx, dy, dz, 0.0, sigma),
        make_charge_layer(1, 1, nx, ny, nz, dx, dy, dz, 3.0e-9, sigma),
    };

    fullmag_fdm_mtj_tunnel_barrier_desc_v1 barrier{};
    barrier.base.prefix = make_prefix(
        sizeof(fullmag_mtj_tunnel_barrier_desc_v1), FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    barrier.base.barrier_formulation = FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN;
    barrier.base.refresh_mode = FULLMAG_MTJ_REFRESH_PER_RK_STAGE;
    barrier.base.breakdown_policy = FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD;
    barrier.base.g_p_s_per_m2 = g_p;
    barrier.base.g_ap_s_per_m2 = g_ap;
    barrier.base.v_half_v = v_half;
    barrier.base.bdr_c2_p_per_v2 = c2_p;
    barrier.base.bdr_c2_ap_per_v2 = 0.5;
    barrier.lower_charge_layer_index = 0;
    barrier.upper_charge_layer_index = 1;
    barrier.lower_mag_layer_index = 0;
    barrier.upper_mag_layer_index = 1;
    barrier.pair_count = static_cast<uint32_t>(n_cells);
    barrier.pointer_space = FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY;
    barrier.lower_cell_ids = face_cells.data();
    barrier.upper_cell_ids = face_cells.data();
    barrier.face_area_m2 = face_areas.data();
    barrier.barrier_thickness_m = 1.0e-9;

    fullmag_fdm_mtj_transport_stack_desc_v1 tr_desc{};
    tr_desc.prefix = make_prefix(
        sizeof(fullmag_fdm_mtj_transport_stack_desc_v1), FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN);
    tr_desc.charge_layers = charge_layers;
    tr_desc.charge_layer_count = 2;
    tr_desc.barriers = &barrier;
    tr_desc.barrier_count = 1;
    tr_desc.bottom_terminal_layer_index = 0;
    tr_desc.top_terminal_layer_index = 1;
    tr_desc.bottom_terminal_cells = face_cells.data();
    tr_desc.bottom_terminal_cell_count = static_cast<uint32_t>(n_cells);
    tr_desc.top_terminal_cells = face_cells.data();
    tr_desc.top_terminal_cell_count = static_cast<uint32_t>(n_cells);
    tr_desc.cg_rel_tol = 1.0e-12;
    tr_desc.flux_balance_tol = 1.0e-10;

    check(fullmag_fdm_backend_set_multilayer_mtj_transport_v1(handle, &tr_desc) == FULLMAG_FDM_OK,
          "nonlinear transport attach failed");

    fullmag_fdm_mtj_circuit_attach_desc_v1 circ_desc{};
    circ_desc.base.prefix = make_prefix(
        sizeof(fullmag_mtj_circuit_desc_v1), FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE);
    circ_desc.base.topology = FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA;
    circ_desc.base.dc_source_kind = FULLMAG_MTJ_DC_SOURCE_VOLTAGE;
    circ_desc.base.z0_ohm = 50.0;
    circ_desc.base.r_series_ohm = r_s;
    circ_desc.base.c_pad_f = 50.0e-15; // exercises exact two-pass nonlinear DC init with c_pad > 0
    circ_desc.base.dc_bias_si = v_src;
    circ_desc.tunnel_barrier_index = 0;
    circ_desc.ideal_bias_tee = 1;
    circ_desc.newton_max_iters = 24;
    circ_desc.newton_tol_v = 1.0e-12;

    check(fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(handle, &circ_desc) == FULLMAG_FDM_OK,
          "nonlinear circuit attach failed");

    // Configure electrical-only MTJ observables before step 0.
    fullmag_mtj_vortex_tracker_config_v1 obs_cfg{};
    obs_cfg.prefix = make_prefix(sizeof(obs_cfg), 0);
    obs_cfg.target_layer_index = 1;
    obs_cfg.enabled = 0;
    check(fullmag_fdm_backend_configure_mtj_observables_v1(handle, &obs_cfg) == FULLMAG_FDM_OK,
          "configure_mtj_observables_v1 (electrical-only) failed", handle);

    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
          "nonlinear BDR + v_half RK4 step failed");

    fullmag_mtj_circuit_stage_state_v1 st{};
    fullmag_mtj_electrical_observables_v1 obs{};
    check(fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
              handle, &st, &obs, nullptr) == FULLMAG_FDM_OK,
          "nonlinear electrical query failed");

    // Verify device-resident snapshot_mtj_observables_v1 matches get_multilayer_mtj_electrical_v1 bit-for-bit.
    fullmag_mtj_electrical_observables_v1 obs_snap{};
    check(fullmag_fdm_backend_snapshot_mtj_observables_v1(
              handle, &obs_snap, nullptr) == FULLMAG_FDM_OK,
          "snapshot_mtj_observables_v1 (electrical) failed", handle);
    check_close(obs_snap.time_s, obs.time_s, 0.0, "snapshot time_s parity");
    check_close(obs_snap.mtj_resistance_ohm, obs.mtj_resistance_ohm, 0.0, "snapshot R parity");
    check_close(obs_snap.mtj_conductance_s, obs.mtj_conductance_s, 0.0, "snapshot G parity");
    check_close(obs_snap.mtj_voltage_v, obs.mtj_voltage_v, 0.0, "snapshot V parity");
    check_close(obs_snap.mtj_current_a, obs.mtj_current_a, 0.0, "snapshot I parity");
    check_close(obs_snap.mtj_tmr_ratio, obs.mtj_tmr_ratio, 0.0, "snapshot TMR parity");
    check_close(obs_snap.mtj_joule_power_w, obs.mtj_joule_power_w, 1.0e-15 * std::fabs(obs.mtj_joule_power_w) + 1.0e-30,
                "snapshot Joule power parity");
    check_close(obs_snap.mtj_breakdown_ratio, obs.mtj_breakdown_ratio, 0.0, "snapshot breakdown parity");

    // Requesting vortex snapshot when enabled == 0 must fail closed.
    fullmag_vortex_core_state_v1 vortex_unused{};
    check(fullmag_fdm_backend_snapshot_mtj_observables_v1(
              handle, nullptr, &vortex_unused) == FULLMAG_FDM_ERR_INVALID,
          "snapshot vortex when disabled must fail closed");

    // Verify exact 1D nonlinear KVL: V_src == DeltaPhi + I * (R_metal_total + R_s)
    const double v_b = st.max_barrier_voltage_v;
    const double gp_v = g_p * (1.0 + c2_p * v_b * v_b);
    const double gap_v = g_ap * (1.0 + 0.5 * v_b * v_b);
    const double g_eff = gap_v + (gp_v - gap_v) / (1.0 + (v_b / v_half) * (v_b / v_half));
    const double i_expected = total_area * g_eff * v_b;
    const double r_metal_tot = (2.0 * dz / sigma) / total_area;
    check_close(st.i_mtj_a, i_expected, 1.0e-8 * i_expected,
                "nonlinear BDR + v_half current match");
    check_close(v_b + i_expected * (r_metal_tot + r_s), v_src, 1.0e-8,
                "nonlinear BDR + v_half KVL conservation");
    check_close(st.g_mtj_s, st.i_mtj_a / st.v_c_pad_v, 1.0e-10 * st.g_mtj_s,
                "g_mtj_s must report intrinsic conductance excluding r_series");
    check_close(st.r_mtj_ohm, 1.0 / st.g_mtj_s + r_s, 1.0e-10 * st.r_mtj_ohm,
                "r_mtj_ohm must equal 1/g_mtj_s + r_series");
    const double expected_joule =
        st.v_c_pad_v * st.i_mtj_a + r_s * st.i_l_field_line_a * st.i_l_field_line_a;
    check_close(obs.mtj_joule_power_w, expected_joule, 1.0e-10 * expected_joule,
                "mtj_joule_power_w must match full-stack Tellegen power");

    const auto receipt = get_receipt(handle);
    check(receipt.execution_class == FULLMAG_FDM_EXECUTION_DEVICE_RESIDENT,
          "nonlinear execution_class must be DEVICE_RESIDENT");
    check(receipt.hot_loop_full_vector_h2d_count == 0, "nonlinear zero warm H2D");
    check(receipt.hot_loop_full_vector_d2h_count == 0, "nonlinear zero warm D2H");

    fullmag_fdm_backend_destroy(handle);
}

struct CpuVortexRef {
    double x_m;
    double y_m;
    int32_t polarity;
    int32_t chirality;
    double core_radius_m;
    double core_local_energy_j;
    bool multi_core;
};

CpuVortexRef compute_cpu_vortex_reference(
    const std::vector<double> &m_xyz,
    const std::vector<uint8_t> &mask,
    const std::vector<double> &h_ex_xyz,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    double dx,
    double dy,
    double dz,
    double origin_x,
    double origin_y,
    double ms,
    double ku1,
    double ku2,
    const double h_ext[3],
    double min_abs_mz,
    double weight_power,
    double r_in,
    double r_ap)
{
    const uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;
    double peak_abs = -1.0;
    double peak_mz = 0.0;
    for (uint64_t i = 0; i < n_cells; ++i) {
        if (!mask.empty() && mask[i] == 0u) continue;
        const double mz = m_xyz[3 * i + 2];
        const double amz = std::fabs(mz);
        if (amz > peak_abs) {
            peak_abs = amz;
            peak_mz = mz;
        }
    }
    if (!std::isfinite(peak_abs) || peak_abs < min_abs_mz || peak_abs < 1.0e-30) {
        const double qnan = std::numeric_limits<double>::quiet_NaN();
        return CpuVortexRef{qnan, qnan, 0, 0, qnan, qnan, false};
    }

    const int32_t polarity = (peak_mz > 0.0) ? 1 : -1;
    const double pol_f = static_cast<double>(polarity);
    double sum_w = 0.0;
    double sum_wx = 0.0;
    double sum_wy = 0.0;
    for (uint32_t iz = 0; iz < nz; ++iz) {
        for (uint32_t iy = 0; iy < ny; ++iy) {
            const double y = origin_y + (static_cast<double>(iy) + 0.5) * dy;
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t idx = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                if (!mask.empty() && mask[idx] == 0u) continue;
                const double pmz = pol_f * m_xyz[3 * idx + 2];
                if (pmz > 0.0) {
                    const double x = origin_x + (static_cast<double>(ix) + 0.5) * dx;
                    const double w = std::pow(pmz, weight_power);
                    sum_w += w;
                    sum_wx += w * x;
                    sum_wy += w * y;
                }
            }
        }
    }
    const double xc = sum_wx / sum_w;
    const double yc = sum_wy / sum_w;

    const double vol = dx * dy * dz;
    const double w_mag = kMu0 * ms * vol;
    double sum_w_r2 = 0.0;
    double circ_num = 0.0;
    double circ_den = 0.0;
    double e_core = 0.0;
    for (uint32_t iz = 0; iz < nz; ++iz) {
        for (uint32_t iy = 0; iy < ny; ++iy) {
            const double y = origin_y + (static_cast<double>(iy) + 0.5) * dy;
            const double dy_c = y - yc;
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t idx = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                if (!mask.empty() && mask[idx] == 0u) continue;
                const double x = origin_x + (static_cast<double>(ix) + 0.5) * dx;
                const double dx_c = x - xc;
                const double r_sq = dx_c * dx_c + dy_c * dy_c;
                const double mx = m_xyz[3 * idx + 0];
                const double my = m_xyz[3 * idx + 1];
                const double mz = m_xyz[3 * idx + 2];
                const double pmz = pol_f * mz;
                if (pmz > 0.0) {
                    sum_w_r2 += std::pow(pmz, weight_power) * r_sq;
                }
                if (r_sq >= r_in * r_in) {
                    const double r = std::sqrt(r_sq);
                    circ_num += dx_c * my - dy_c * mx;
                    circ_den += r * std::hypot(mx, my);
                }
                if (r_sq <= r_ap * r_ap) {
                    const double hx = h_ex_xyz[3 * idx + 0];
                    const double hy = h_ex_xyz[3 * idx + 1];
                    const double hz = h_ex_xyz[3 * idx + 2];
                    double cell_e = -0.5 * w_mag * (mx * hx + my * hy + mz * hz);
                    cell_e += -w_mag * (mx * h_ext[0] + my * h_ext[1] + mz * h_ext[2]);
                    const double a2 = mz * mz;
                    cell_e += -vol * (ku1 * a2 + ku2 * a2 * a2);
                    e_core += cell_e;
                }
            }
        }
    }
    const double r_core = std::sqrt(std::fmax(0.0, sum_w_r2 / sum_w));
    const double c_raw = (circ_den > 1.0e-30) ? (circ_num / circ_den) : 0.0;
    const int32_t chirality = (c_raw > 0.0) ? 1 : ((c_raw < 0.0) ? -1 : 0);

    const double excl_r = std::fmax(3.0 * r_core, 2.0 * r_in);
    const double excl_r_sq = excl_r * excl_r;
    bool multi_core = false;
    for (uint32_t iz = 0; iz < nz && !multi_core; ++iz) {
        for (uint32_t iy = 0; iy < ny && !multi_core; ++iy) {
            const double y = origin_y + (static_cast<double>(iy) + 0.5) * dy;
            const double dy_c = y - yc;
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t idx = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                if (!mask.empty() && mask[idx] == 0u) continue;
                const double x = origin_x + (static_cast<double>(ix) + 0.5) * dx;
                const double dx_c = x - xc;
                if (dx_c * dx_c + dy_c * dy_c > excl_r_sq &&
                    std::fabs(m_xyz[3 * idx + 2]) >= min_abs_mz) {
                    multi_core = true;
                    break;
                }
            }
        }
    }
    return CpuVortexRef{xc, yc, polarity, chirality, r_core, e_core, multi_core};
}

void build_vortex_disk_state(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    double dx,
    double dy,
    double disk_radius_m,
    double core_x_m,
    double core_y_m,
    double core_width_m,
    int32_t polarity,
    int32_t chirality,
    double edge_mz_cant,
    std::vector<double> &out_m_xyz,
    std::vector<uint8_t> &out_mask)
{
    const uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;
    const double origin_x = -0.5 * static_cast<double>(nx) * dx;
    const double origin_y = -0.5 * static_cast<double>(ny) * dy;
    out_m_xyz.assign(n_cells * 3u, 0.0);
    out_mask.assign(n_cells, 0u);
    const double pol = static_cast<double>(polarity);
    const double chir = static_cast<double>(chirality);

    for (uint32_t iz = 0; iz < nz; ++iz) {
        for (uint32_t iy = 0; iy < ny; ++iy) {
            const double y = origin_y + (static_cast<double>(iy) + 0.5) * dy;
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const double x = origin_x + (static_cast<double>(ix) + 0.5) * dx;
                const uint64_t idx = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                if (x * x + y * y > disk_radius_m * disk_radius_m) {
                    out_m_xyz[3 * idx + 0] = 1.0;
                    continue;
                }
                out_mask[idx] = 1u;
                const double rx = x - core_x_m;
                const double ry = y - core_y_m;
                const double r = std::hypot(rx, ry);
                const double u = r / core_width_m;
                double mz = pol * std::exp(-u * u) + edge_mz_cant;
                if (mz > 0.999999999) mz = 0.999999999;
                if (mz < -0.999999999) mz = -0.999999999;
                const double mp = std::sqrt(std::fmax(0.0, 1.0 - mz * mz));
                const double mx = (r > 1.0e-18) ? (-chir * (ry / r) * mp) : 0.0;
                const double my = (r > 1.0e-18) ? (chir * (rx / r) * mp) : 0.0;
                const double norm = std::sqrt(mx * mx + my * my + mz * mz);
                out_m_xyz[3 * idx + 0] = mx / norm;
                out_m_xyz[3 * idx + 1] = my / norm;
                out_m_xyz[3 * idx + 2] = mz / norm;
            }
        }
    }
}

void run_vortex_core_and_local_energy_cuda_contract() {
    constexpr uint32_t nx = 48;
    constexpr uint32_t ny = 48;
    constexpr uint32_t nz = 2;
    constexpr uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;
    constexpr double dx = 5.0e-9;
    constexpr double dy = 5.0e-9;
    constexpr double dz = 10.0e-9;
    constexpr double origin_x = -0.5 * static_cast<double>(nx) * dx;
    constexpr double origin_y = -0.5 * static_cast<double>(ny) * dy;
    constexpr double disk_radius = 115.0e-9;
    constexpr double ms = 5.5e5;
    constexpr double a_ex = 1.0e-11;
    constexpr double ku1 = 1.2e4;
    constexpr double ku2 = 1.5e3;
    const double h_ext[3] = {0.0, 1.5e4, 0.0};
    constexpr double min_abs_mz = 0.5;
    constexpr double weight_power = 4.0;
    constexpr double r_in = 15.0e-9;
    constexpr double r_ap = 16.0e-9;

    const int32_t polarities[2] = {-1, 1};
    const int32_t chiralities[2] = {-1, 1};

    for (int32_t p : polarities) {
        for (int32_t c : chiralities) {
            std::vector<double> m_vortex;
            std::vector<uint8_t> mask;
            // +0.05 positive edge canting verifies polarity-agnostic P=-1 detection.
            build_vortex_disk_state(
                nx, ny, nz, dx, dy, disk_radius,
                28.0e-9, -20.0e-9, 12.0e-9,
                p, c, 0.05, m_vortex, mask);

            fullmag_fdm_layer_desc_v2 layer{};
            layer.native_grid = {nx, ny, nz, dx, dy, dz};
            layer.convolution_grid = {nx, ny, nz, dx, dy, dz};
            layer.transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
            layer.layer_index = 0;
            layer.z_offset_cells = 0;
            layer.material = {ms, a_ex, 0.01, 2.211e5};
            layer.has_uniaxial_anisotropy = 1;
            layer.uniaxial_anisotropy_constant = ku1;
            layer.uniaxial_anisotropy_k2 = ku2;
            layer.anisotropy_axis[2] = 1.0;
            layer.initial_magnetization_xyz = m_vortex.data();
            layer.initial_magnetization_len = m_vortex.size();
            layer.active_mask = mask.data();
            layer.active_mask_len = mask.size();

            fullmag_fdm_multilayer_plan_desc_v2 plan{};
            plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
            plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
            plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
            plan.enable_exchange = 1;
            plan.enable_demag = 0;
            plan.has_external_field = 1;
            plan.external_field_am[0] = h_ext[0];
            plan.external_field_am[1] = h_ext[1];
            plan.external_field_am[2] = h_ext[2];
            plan.layers = &layer;
            plan.layer_count = 1;
            plan.stats_mode = FULLMAG_FDM_STATS_NONE;
            plan.stats_stride = 1;

            fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
            check(handle != nullptr, "vortex create_v2 failed");

            fullmag_mtj_vortex_tracker_config_v1 vcfg{};
            vcfg.prefix = make_prefix(sizeof(vcfg), 0);
            vcfg.target_layer_index = 0;
            vcfg.enabled = 1;
            vcfg.min_abs_mz = min_abs_mz;
            vcfg.weight_power = weight_power;
            vcfg.chirality_r_in_m = r_in;
            vcfg.local_energy_aperture_m = r_ap;
            vcfg.origin_x_m = origin_x;
            vcfg.origin_y_m = origin_y;
            check(fullmag_fdm_backend_configure_mtj_observables_v1(handle, &vcfg) == FULLMAG_FDM_OK,
                  "configure_mtj_observables_v1 (vortex) failed", handle);

            fullmag_vortex_core_state_v1 gpu_vortex{};
            check(fullmag_fdm_backend_snapshot_mtj_observables_v1(
                      handle, nullptr, &gpu_vortex) == FULLMAG_FDM_OK,
                  "snapshot_mtj_observables_v1 (vortex step 0) failed", handle);

            std::vector<double> h_ex(n_cells * 3u, 0.0);
            check(fullmag_fdm_backend_copy_layer_field_f64(
                      handle, 0, FULLMAG_FDM_OBSERVABLE_H_EX, h_ex.data(), h_ex.size()) ==
                      FULLMAG_FDM_OK,
                  "copy H_EX for vortex CPU oracle failed", handle);

            const CpuVortexRef cpu_ref = compute_cpu_vortex_reference(
                m_vortex, mask, h_ex, nx, ny, nz, dx, dy, dz,
                origin_x, origin_y, ms, ku1, ku2, h_ext,
                min_abs_mz, weight_power, r_in, r_ap);

            check(gpu_vortex.polarity == p && cpu_ref.polarity == p,
                  "GPU & CPU vortex polarity must match ground truth (P=-1/+1)");
            check(gpu_vortex.chirality == c && cpu_ref.chirality == c,
                  "GPU & CPU vortex chirality must match ground truth (C=-1/+1)");
            check((gpu_vortex.prefix.reserved_flags & FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED) == 0u,
                  "single vortex must not trigger multi_core_detected");
            check_close(gpu_vortex.x_core_m, cpu_ref.x_m,
                        1.0e-11 * std::fabs(cpu_ref.x_m) + 1.0e-22,
                        "GPU vs CPU vortex x_core_m parity (< 1e-11)");
            check_close(gpu_vortex.y_core_m, cpu_ref.y_m,
                        1.0e-11 * std::fabs(cpu_ref.y_m) + 1.0e-22,
                        "GPU vs CPU vortex y_core_m parity (< 1e-11)");
            check_close(gpu_vortex.core_radius_m, cpu_ref.core_radius_m,
                        1.0e-11 * std::fabs(cpu_ref.core_radius_m) + 1.0e-22,
                        "GPU vs CPU vortex core_radius_m parity (< 1e-11)");
            check_close(
                gpu_vortex.core_local_energy_j,
                cpu_ref.core_local_energy_j,
                1.0e-11 * std::fabs(cpu_ref.core_local_energy_j) + 1.0e-30,
                "GPU vs CPU vortex core_local_energy_j parity (< 1e-11)");

            // Advance 3 steps and snapshot online, asserting zero warm-step H2D/D2H and zero step allocations.
            if (p == -1 && c == 1) {
                fullmag_fdm_step_stats stats{};
                for (int s = 0; s < 3; ++s) {
                    check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
                          "vortex step failed", handle);
                }
                fullmag_vortex_core_state_v1 gpu_after{};
                check(fullmag_fdm_backend_snapshot_mtj_observables_v1(
                          handle, nullptr, &gpu_after) == FULLMAG_FDM_OK,
                      "snapshot_mtj_observables_v1 after stepping failed", handle);
                check(gpu_after.polarity == -1 && gpu_after.chirality == 1,
                      "vortex P=-1, C=+1 preserved across steps");
                check(std::isfinite(gpu_after.core_local_energy_j),
                      "vortex E_core must remain finite after stepping");

                const auto receipt = get_receipt(handle);
                check(receipt.hot_loop_full_vector_h2d_count == 0,
                      "vortex online tracking must have zero warm-step H2D");
                check(receipt.hot_loop_full_vector_d2h_count == 0,
                      "vortex online tracking must have zero warm-step D2H");
                check(receipt.accounting_valid == 1,
                      "vortex execution receipt accounting must be valid");

                fullmag_fdm_gpu_workspace_telemetry_v1 ws{};
                ws.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
                ws.struct_size = sizeof(ws);
                check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &ws) ==
                          FULLMAG_FDM_OK,
                      "gpu workspace telemetry failed");
                check(ws.step_device_allocation_count == 0,
                      "vortex snapshot must allocate zero device buffers during stepping");
            }

            fullmag_fdm_backend_destroy(handle);
        }
    }

    // Expelled state (uniform in-plane m_z = 0.05 < 0.5) & synthetic 2-core state.
    {
        std::vector<double> m_exp(n_cells * 3u, 0.0);
        for (uint64_t i = 0; i < n_cells; ++i) {
            m_exp[3 * i + 0] = std::sqrt(1.0 - 0.05 * 0.05);
            m_exp[3 * i + 2] = 0.05;
        }
        fullmag_fdm_layer_desc_v2 layer{};
        layer.native_grid = {nx, ny, nz, dx, dy, dz};
        layer.convolution_grid = {nx, ny, nz, dx, dy, dz};
        layer.transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layer.material = {ms, a_ex, 0.01, 2.211e5};
        layer.initial_magnetization_xyz = m_exp.data();
        layer.initial_magnetization_len = m_exp.size();

        fullmag_fdm_multilayer_plan_desc_v2 plan{};
        plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
        plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
        plan.enable_exchange = 1;
        plan.layers = &layer;
        plan.layer_count = 1;
        plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        plan.stats_stride = 1;

        fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
        check(handle != nullptr, "expelled vortex create_v2 failed");
        fullmag_mtj_vortex_tracker_config_v1 vcfg{};
        vcfg.prefix = make_prefix(sizeof(vcfg), 0);
        vcfg.target_layer_index = 0;
        vcfg.enabled = 1;
        vcfg.min_abs_mz = min_abs_mz;
        vcfg.weight_power = weight_power;
        vcfg.chirality_r_in_m = r_in;
        vcfg.local_energy_aperture_m = r_ap;
        vcfg.origin_x_m = origin_x;
        vcfg.origin_y_m = origin_y;
        check(fullmag_fdm_backend_configure_mtj_observables_v1(handle, &vcfg) == FULLMAG_FDM_OK,
              "configure expelled vortex failed");

        fullmag_vortex_core_state_v1 exp_state{};
        check(fullmag_fdm_backend_snapshot_mtj_observables_v1(
                  handle, nullptr, &exp_state) == FULLMAG_FDM_OK,
              "snapshot expelled vortex failed");
        check(exp_state.polarity == 0 && exp_state.chirality == 0,
              "expelled state must report polarity=0, chirality=0");
        check(std::isnan(exp_state.x_core_m) && std::isnan(exp_state.y_core_m) &&
                  std::isnan(exp_state.core_radius_m) && std::isnan(exp_state.core_local_energy_j),
              "expelled state must report NaN coordinates, radius, and core energy");
        check((exp_state.prefix.reserved_flags & FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED) == 0u,
              "expelled state must not set multi_core_detected");
        fullmag_fdm_backend_destroy(handle);
    }

    {
        std::vector<double> m_two;
        std::vector<uint8_t> mask;
        build_vortex_disk_state(
            nx, ny, nz, dx, dy, disk_radius,
            -50.0e-9, 0.0, 10.0e-9,
            1, 1, 0.0, m_two, mask);
        // Inject unit-norm secondary -m_z core (|m_z| = 0.72 < primary peak ~0.8825,
        // >= min_abs_mz = 0.5) at (+50 nm, 0) well outside exclusion radius.
        const uint64_t idx2 = (0u * ny + 24u) * nx + 34u;
        m_two[3 * idx2 + 0] = std::sqrt(1.0 - 0.72 * 0.72);
        m_two[3 * idx2 + 1] = 0.0;
        m_two[3 * idx2 + 2] = -0.72;

        fullmag_fdm_layer_desc_v2 layer{};
        layer.native_grid = {nx, ny, nz, dx, dy, dz};
        layer.convolution_grid = {nx, ny, nz, dx, dy, dz};
        layer.transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layer.material = {ms, a_ex, 0.01, 2.211e5};
        layer.initial_magnetization_xyz = m_two.data();
        layer.initial_magnetization_len = m_two.size();
        layer.active_mask = mask.data();
        layer.active_mask_len = mask.size();

        fullmag_fdm_multilayer_plan_desc_v2 plan{};
        plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
        plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
        plan.enable_exchange = 1;
        plan.layers = &layer;
        plan.layer_count = 1;
        plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        plan.stats_stride = 1;

        fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
        check(handle != nullptr, "multi-core create_v2 failed");
        fullmag_mtj_vortex_tracker_config_v1 vcfg{};
        vcfg.prefix = make_prefix(sizeof(vcfg), 0);
        vcfg.target_layer_index = 0;
        vcfg.enabled = 1;
        vcfg.min_abs_mz = min_abs_mz;
        vcfg.weight_power = weight_power;
        vcfg.chirality_r_in_m = r_in;
        vcfg.local_energy_aperture_m = r_ap;
        vcfg.origin_x_m = origin_x;
        vcfg.origin_y_m = origin_y;
        check(fullmag_fdm_backend_configure_mtj_observables_v1(handle, &vcfg) == FULLMAG_FDM_OK,
              "configure multi-core vortex failed");

        fullmag_vortex_core_state_v1 mc_state{};
        check(fullmag_fdm_backend_snapshot_mtj_observables_v1(
                  handle, nullptr, &mc_state) == FULLMAG_FDM_OK,
              "snapshot multi-core vortex failed");
        check(mc_state.polarity == 1, "primary core polarity == +1");
        check((mc_state.prefix.reserved_flags & FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED) != 0u,
              "synthetic 2-core state must set FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED");
        fullmag_fdm_backend_destroy(handle);
    }
}

} // namespace

int main() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("MTJ M1.2 CUDA runtime contract skipped: CUDA backend unavailable\n");
        return 0;
    }
    run_linear_mtj_transport_vcma_stt_oersted_and_rollback_contract();
    run_nonlinear_bdr_v_half_cuda_contract();
    run_vortex_core_and_local_energy_cuda_contract();
    std::printf("MTJ M1.2 CUDA runtime contract: PASS\n");
    return 0;
}
