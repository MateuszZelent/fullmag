/*
 * mtj_m3_1d_tier2_cuda_contract.cpp — C++17/C11 ABI layout & CUDA + cuDSS
 * runtime contract for variable-dz multilayer Tier-2 3D coupled (Phi, mu_s)
 * Valet-Fert + MixingConductance + SML + Broken-H1 Robin tunnel barrier.
 */

#include "fullmag_fdm.h"
#include "mtj_tier2_abi_v1.h"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace {

constexpr double kPi = 3.141592653589793238462643383279502884;
constexpr double kGammaE = 2.211e5 / (4.0 * kPi * 1.0e-7);

void check(bool cond, const char *msg, fullmag_fdm_backend *handle = nullptr) {
    if (!cond) {
        if (handle != nullptr) {
            const char *err = fullmag_fdm_backend_last_error(handle);
            std::fprintf(stderr, "FAIL: %s (last_error=%s)\n", msg, err ? err : "<null>");
        } else {
            std::fprintf(stderr, "FAIL: %s\n", msg);
        }
        std::exit(1);
    }
}

fullmag_abi_prefix_v1 make_tier2_prefix(uint32_t size) {
    fullmag_abi_prefix_v1 p{};
    p.abi_version = FULLMAG_FDM_MTJ_TIER2_ABI_V1;
    p.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    p.struct_size = size;
    p.reserved_flags = 0;
    p.required_features = FULLMAG_FDM_TIER2_FEAT_VALET_FERT;
    p.reserved0 = 0;
    return p;
}

void verify_abi_and_null_guards() {
    check(sizeof(fullmag_fdm_tier2_cell_material_v1) == 96, "cell material size");
    check(sizeof(fullmag_fdm_tier2_layer_desc_v1) == 72, "layer desc size");
    check(sizeof(fullmag_fdm_tier2_transparent_iface_desc_v1) == 40, "transparent size");
    check(sizeof(fullmag_fdm_tier2_mixing_iface_desc_v1) == 128, "mixing size");
    check(sizeof(fullmag_fdm_tier2_tunnel_iface_desc_v1) == 64, "tunnel size");
    check(sizeof(fullmag_fdm_tier2_charge_dirichlet_face_v1) == 40, "charge bc size");
    check(sizeof(fullmag_fdm_tier2_spin_dirichlet_face_v1) == 56, "spin bc size");
    check(sizeof(fullmag_fdm_tier2_transport_desc_v1) == 152, "transport desc size");
    check(sizeof(fullmag_fdm_tier2_interface_obs_v1) == 224, "iface obs size");
    check(sizeof(fullmag_fdm_tier2_telemetry_v1) == 120, "telemetry size");

    const uint64_t caps = fullmag_fdm_capability_bits_v1();
    check((caps & FULLMAG_FDM_CAPABILITY_TIER2_SPIN_TRANSPORT_V1) != 0,
          "capability bit FULLMAG_FDM_CAPABILITY_TIER2_SPIN_TRANSPORT_V1 must be advertised");
    check(fullmag_fdm_backend_set_multilayer_tier2_transport_v1(nullptr, nullptr) == FULLMAG_FDM_ERR_INVALID,
          "null set tier2");
    check(fullmag_fdm_backend_evaluate_multilayer_tier2_transport_v1(
              nullptr, 0.0, nullptr, 0, nullptr, 0, nullptr, 0, nullptr, 0, nullptr) == FULLMAG_FDM_ERR_INVALID,
          "null eval tier2");
    check(fullmag_fdm_backend_get_multilayer_tier2_telemetry_v1(nullptr, nullptr, 0, nullptr) == FULLMAG_FDM_ERR_INVALID,
          "null telemetry tier2");
}

void run_unequal_dz_nm_fm_and_rk_contract() {
    constexpr uint32_t nx = 2, ny = 2, nz_pt = 4, nz_fm = 2;
    constexpr double dx = 4.0e-9, dy = 4.0e-9, dz_pt = 0.5e-9, dz_fm = 2.0e-9;
    constexpr uint64_t n_pt = nx * ny * nz_pt;
    constexpr uint64_t n_fm = nx * ny * nz_fm;

    const double m0[3]{0.6, 0.0, 0.8};
    std::vector<double> m_init(n_fm * 3u, 0.0);
    for (uint64_t i = 0; i < n_fm; ++i) {
        m_init[3u * i + 0u] = m0[0];
        m_init[3u * i + 1u] = m0[1];
        m_init[3u * i + 2u] = m0[2];
    }

    fullmag_fdm_layer_desc_v2 mag_layer{};
    mag_layer.native_grid = {nx, ny, nz_fm, dx, dy, dz_fm};
    mag_layer.convolution_grid = {nx, ny, nz_fm, dx, dy, dz_fm};
    mag_layer.transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
    mag_layer.layer_index = 0;
    mag_layer.z_offset_cells = 0;
    mag_layer.material = {1.0e6, 1.3e-11, 0.02, 2.211e5};
    mag_layer.initial_magnetization_xyz = m_init.data();
    mag_layer.initial_magnetization_len = m_init.size();

    fullmag_fdm_multilayer_plan_desc_v2 plan{};
    plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.layers = &mag_layer;
    plan.layer_count = 1;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "create_v2 NM|FM failed");

    fullmag_fdm_tier2_cell_material_v1 pt_mat{};
    pt_mat.sigma_spm = 5.0e6;
    pt_mat.sigma_parallel_spm = 5.0e6;
    pt_mat.sigma_perpendicular_spm = 5.0e6;
    pt_mat.sigma_s_spm = 4.5e6;
    pt_mat.theta_sh = 0.12;
    pt_mat.inv_2_lambda_sf_sq = 0.5 / (3.0e-9 * 3.0e-9);
    pt_mat.is_magnetic = 0;
    pt_mat.is_torque_target = 0;

    fullmag_fdm_tier2_cell_material_v1 fm_mat{};
    fm_mat.sigma_spm = 2.0e6;
    fm_mat.sigma_parallel_spm = 2.2e6;
    fm_mat.sigma_perpendicular_spm = 1.9e6;
    fm_mat.sigma_ahe_spm = 0.05e6;
    fm_mat.sigma_s_spm = 1.8e6;
    fm_mat.polarization_p = 0.4;
    fm_mat.inv_2_lambda_sf_sq = 0.5 / (10.0e-9 * 10.0e-9);
    fm_mat.inv_2_lambda_j_sq = 0.5 / (1.5e-9 * 1.5e-9);
    fm_mat.inv_2_lambda_phi_sq = 0.5 / (2.0e-9 * 2.0e-9);
    fm_mat.ms_apm = 1.0e6;
    fm_mat.is_magnetic = 1;
    fm_mat.is_torque_target = 1;

    std::vector<uint8_t> mask_pt(n_pt, 1), mask_fm(n_fm, 1);
    std::vector<fullmag_fdm_tier2_cell_material_v1> mats_pt(n_pt, pt_mat), mats_fm(n_fm, fm_mat);
    fullmag_fdm_tier2_layer_desc_v1 t2_layers[2]{};
    t2_layers[0] = {nx, ny, nz_pt, UINT32_MAX, dx, dy, dz_pt, 0.0, n_pt, mask_pt.data(), mats_pt.data()};
    t2_layers[1] = {nx, ny, nz_fm, 0u, dx, dy, dz_fm, nz_pt * dz_pt, n_fm, mask_fm.data(), mats_fm.data()};

    std::vector<uint32_t> n_ids, f_ids;
    std::vector<double> areas;
    std::vector<fullmag_fdm_tier2_charge_dirichlet_face_v1> c_bcs;
    std::vector<fullmag_fdm_tier2_spin_dirichlet_face_v1> s_bcs;
    for (uint32_t y = 0; y < ny; ++y) {
        for (uint32_t x = 0; x < nx; ++x) {
            const uint32_t pt_bot = x + nx * y;
            const uint32_t pt_top = x + nx * (y + ny * (nz_pt - 1u));
            const uint32_t fm_bot = x + nx * y;
            const uint32_t fm_top = x + nx * (y + ny * (nz_fm - 1u));
            n_ids.push_back(pt_top);
            f_ids.push_back(fm_bot);
            areas.push_back(dx * dy);
            c_bcs.push_back({0u, pt_bot, 2u, 0u, dx * dy, 0.5 * dz_pt, 0.04});
            c_bcs.push_back({1u, fm_top, 2u, 1u, dx * dy, 0.5 * dz_fm, 0.0});
            s_bcs.push_back({0u, pt_bot, 2u, 0u, dx * dy, 0.5 * dz_pt, {1.0e-3, 0.0, 0.0}});
            s_bcs.push_back({1u, fm_top, 2u, 1u, dx * dy, 0.5 * dz_fm, {0.0, 0.0, 0.0}});
        }
    }

    fullmag_fdm_tier2_mixing_iface_desc_v1 mix{};
    mix.normal_layer_index = 0u;
    mix.ferromagnet_layer_index = 1u;
    mix.pair_count = static_cast<uint32_t>(n_ids.size());
    mix.has_sml_reservoir = 1u;
    mix.is_torque_target_f = 1u;
    mix.normal_n_to_f[2] = 1.0;
    mix.g_up_spm2 = 1.8e14;
    mix.g_down_spm2 = 0.6e14;
    mix.g_r_spm2 = 4.2e14;
    mix.g_i_spm2 = 0.5e14;
    mix.sml_g_n_spm2 = 1.0e14;
    mix.sml_g_f_spm2 = 0.9e14;
    mix.sml_g_lattice_spm2 = 0.8e14;
    mix.normal_cell_ids = n_ids.data();
    mix.ferromagnet_cell_ids = f_ids.data();
    mix.face_areas_m2 = areas.data();

    fullmag_fdm_tier2_transport_desc_v1 desc{};
    desc.prefix = make_tier2_prefix(sizeof(desc));
    desc.layer_count = 2u;
    desc.mixing_iface_count = 1u;
    desc.charge_dirichlet_count = static_cast<uint32_t>(c_bcs.size());
    desc.spin_dirichlet_count = static_cast<uint32_t>(s_bcs.size());
    desc.apply_torque_in_rk = 1u;
    desc.linear_max_iters = 2000u;
    desc.gamma_e_rad_per_s_t = kGammaE;
    desc.linear_rel_tol = 1.0e-12;
    desc.layers = t2_layers;
    desc.mixing_ifaces = &mix;
    desc.charge_dirichlet_faces = c_bcs.data();
    desc.spin_dirichlet_faces = s_bcs.data();

    check(fullmag_fdm_backend_set_multilayer_tier2_transport_v1(handle, &desc) == FULLMAG_FDM_OK,
          "set_multilayer_tier2_transport_v1 failed", handle);

    std::vector<double> pot(n_pt + n_fm, 0.0), mu((n_pt + n_fm) * 3u, 0.0), tg(n_fm * 3u, 0.0);
    fullmag_fdm_tier2_interface_obs_v1 obs{};
    fullmag_fdm_tier2_telemetry_v1 tel{};
    check(fullmag_fdm_backend_evaluate_multilayer_tier2_transport_v1(
              handle, 0.0, pot.data(), pot.size(), mu.data(), mu.size(), tg.data(), tg.size(),
              &obs, 1u, &tel) == FULLMAG_FDM_OK,
          "evaluate_multilayer_tier2_transport_v1 failed", handle);
    check(tel.relative_residual < 1.0e-11, "tier2 relative residual");
    check(tel.max_onsager_asymmetry < 1.0e-14, "tier2 onsager symmetry");
    check(tel.max_sml_flux_balance_err_a < 1.0e-13, "tier2 sml balance");
    check(tel.torque_balance_rel_error < 1.0e-12, "tier2 torque balance");
    check(tel.total_charge_current_a > 0.0, "tier2 charge current > 0");
    check(tel.max_torque_per_s > 0.0, "tier2 torque > 0");

    // Step 3 Heun steps and verify m rotates & zero warm H2D/D2H bytes!
    fullmag_fdm_step_stats stats{};
    for (int s = 0; s < 3; ++s) {
        check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
              "tier2 Heun step failed", handle);
    }

    std::vector<double> m_after(n_fm * 3u, 0.0);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 0u, FULLMAG_FDM_OBSERVABLE_M, m_after.data(), m_after.size()) == FULLMAG_FDM_OK,
          "copy layer m failed", handle);
    const double dm = std::fabs(m_after[0] - m0[0]) + std::fabs(m_after[1] - m0[1]) + std::fabs(m_after[2] - m0[2]);
    check(dm > 1.0e-8, "FM magnetization must evolve under Tier-2 torque");

    fullmag_fdm_tier2_telemetry_v1 tel_after{};
    check(fullmag_fdm_backend_get_multilayer_tier2_telemetry_v1(handle, &obs, 1u, &tel_after) == FULLMAG_FDM_OK,
          "get telemetry after steps", handle);
    check(tel_after.solve_count >= 4u, "tier2 solve_count incremented in RK stages");
    check(tel_after.warm_step_h2d_bytes == 0u, "zero warm-step H2D bytes");
    check(tel_after.warm_step_d2h_bytes == 0u, "zero warm-step D2H bytes");

    fullmag_fdm_execution_receipt_v2 rcpt{};
    rcpt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    rcpt.struct_size = sizeof(rcpt);
    check(fullmag_fdm_backend_execution_receipt_v2(handle, &rcpt) == FULLMAG_FDM_OK, "receipt v2", handle);
    check(rcpt.execution_class == FULLMAG_FDM_EXECUTION_DEVICE_RESIDENT, "DEVICE_RESIDENT required");
    check(rcpt.fallback_count == 0u, "zero fallback");
    check(rcpt.hot_loop_full_vector_h2d_count == 0u && rcpt.hot_loop_full_vector_d2h_count == 0u,
          "zero warm-step vector transfers in receipt");

    // Nonconservative Tier-2 torque must fail closed on PG-BB relaxation!
    double bb_scalars[22]{};
    check(fullmag_fdm_backend_multilayer_bb(handle, 0u, 0.0, bb_scalars, 22u) == FULLMAG_FDM_ERR_INVALID,
          "PG-BB with nonconservative Tier-2 torque must fail closed");
    const char *bb_err = fullmag_fdm_backend_last_error(handle);
    check(bb_err != nullptr && std::strstr(bb_err, "mtj_relaxation_nonconservative_stt_forbidden") != nullptr,
          "PG-BB error string mismatch");

    fullmag_fdm_backend_destroy(handle);
}

void run_pmtj_tunnel_contract() {
    constexpr uint32_t nx = 2, ny = 2, nz = 2;
    constexpr double dx = 4.0e-9, dy = 4.0e-9, dz_rl = 1.0e-9, dz_fl = 0.5e-9;
    constexpr uint64_t n_cell = nx * ny * nz;

    auto eval_pmtj = [&](double fl_x, double fl_z, double &out_cur, double &out_max_t) {
        std::vector<double> m_rl(n_cell * 3u, 0.0), m_fl(n_cell * 3u, 0.0);
        for (uint64_t i = 0; i < n_cell; ++i) {
            m_rl[3u * i + 2u] = 1.0;
            m_fl[3u * i + 0u] = fl_x;
            m_fl[3u * i + 2u] = fl_z;
        }
        fullmag_fdm_layer_desc_v2 layers[2]{};
        layers[0].native_grid = {nx, ny, nz, dx, dy, dz_rl};
        layers[0].convolution_grid = {nx, ny, nz, dx, dy, dz_rl};
        layers[0].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[0].layer_index = 0;
        layers[0].material = {1.0e6, 1.3e-11, 0.02, 2.211e5};
        layers[0].initial_magnetization_xyz = m_rl.data();
        layers[0].initial_magnetization_len = m_rl.size();

        layers[1].native_grid = {nx, ny, nz, dx, dy, dz_fl};
        layers[1].convolution_grid = {nx, ny, nz, dx, dy, dz_fl};
        layers[1].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[1].layer_index = 1;
        layers[1].z_offset_cells = nz;
        layers[1].material = {1.0e6, 1.3e-11, 0.02, 2.211e5};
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
        check(handle != nullptr, "create_v2 pmtj failed");

        fullmag_fdm_tier2_cell_material_v1 rl_mat{};
        rl_mat.sigma_spm = 2.0e6; rl_mat.sigma_parallel_spm = 2.2e6; rl_mat.sigma_perpendicular_spm = 1.9e6;
        rl_mat.sigma_s_spm = 1.8e6; rl_mat.polarization_p = 0.4;
        rl_mat.inv_2_lambda_sf_sq = 0.5 / (10.0e-9 * 10.0e-9);
        rl_mat.inv_2_lambda_j_sq = 0.5 / (1.5e-9 * 1.5e-9);
        rl_mat.inv_2_lambda_phi_sq = 0.5 / (2.0e-9 * 2.0e-9);
        rl_mat.ms_apm = 1.0e6; rl_mat.is_magnetic = 1; rl_mat.is_torque_target = 0;
        fullmag_fdm_tier2_cell_material_v1 fl_mat = rl_mat;
        fl_mat.is_torque_target = 1;

        std::vector<uint8_t> mask(n_cell, 1);
        std::vector<fullmag_fdm_tier2_cell_material_v1> mats_rl(n_cell, rl_mat), mats_fl(n_cell, fl_mat);
        fullmag_fdm_tier2_layer_desc_v1 t2_layers[2]{};
        t2_layers[0] = {nx, ny, nz, 0u, dx, dy, dz_rl, 0.0, n_cell, mask.data(), mats_rl.data()};
        t2_layers[1] = {nx, ny, nz, 1u, dx, dy, dz_fl, 3.0e-9, n_cell, mask.data(), mats_fl.data()};

        std::vector<uint32_t> m_ids, p_ids;
        std::vector<double> areas;
        std::vector<fullmag_fdm_tier2_charge_dirichlet_face_v1> c_bcs;
        std::vector<fullmag_fdm_tier2_spin_dirichlet_face_v1> s_bcs;
        for (uint32_t y = 0; y < ny; ++y) {
            for (uint32_t x = 0; x < nx; ++x) {
                const uint32_t c0 = x + nx * y;
                const uint32_t c_top = x + nx * (y + ny * (nz - 1u));
                m_ids.push_back(c_top);
                p_ids.push_back(c0);
                areas.push_back(dx * dy);
                c_bcs.push_back({0u, c0, 2u, 0u, dx * dy, 0.5 * dz_rl, 0.05});
                c_bcs.push_back({1u, c_top, 2u, 1u, dx * dy, 0.5 * dz_fl, 0.0});
                s_bcs.push_back({0u, c0, 2u, 0u, dx * dy, 0.5 * dz_rl, {0.0, 0.0, 0.0}});
                s_bcs.push_back({1u, c_top, 2u, 1u, dx * dy, 0.5 * dz_fl, {0.0, 0.0, 0.0}});
            }
        }
        const double g_p = 1.0e11, tmr = 1.5, g_ap = g_p / (1.0 + tmr);
        fullmag_fdm_tier2_tunnel_iface_desc_v1 tb{};
        tb.minus_layer_index = 0u;
        tb.plus_layer_index = 1u;
        tb.pair_count = static_cast<uint32_t>(m_ids.size());
        tb.spin_coupling_mode = FULLMAG_FDM_TIER2_TUNNEL_SPIN_POLARIZED;
        tb.g_p_spm2 = g_p;
        tb.g_ap_spm2 = g_ap;
        tb.polarization_t = std::sqrt(tmr / (2.0 + tmr));
        tb.minus_cell_ids = m_ids.data();
        tb.plus_cell_ids = p_ids.data();
        tb.face_areas_m2 = areas.data();

        fullmag_fdm_tier2_transport_desc_v1 desc{};
        desc.prefix = make_tier2_prefix(sizeof(desc));
        desc.layer_count = 2u;
        desc.tunnel_iface_count = 1u;
        desc.charge_dirichlet_count = static_cast<uint32_t>(c_bcs.size());
        desc.spin_dirichlet_count = static_cast<uint32_t>(s_bcs.size());
        desc.apply_torque_in_rk = 1u;
        desc.linear_max_iters = 2000u;
        desc.gamma_e_rad_per_s_t = kGammaE;
        desc.linear_rel_tol = 1.0e-12;
        desc.layers = t2_layers;
        desc.tunnel_ifaces = &tb;
        desc.charge_dirichlet_faces = c_bcs.data();
        desc.spin_dirichlet_faces = s_bcs.data();

        check(fullmag_fdm_backend_set_multilayer_tier2_transport_v1(handle, &desc) == FULLMAG_FDM_OK,
              "set pmtj tier2 failed", handle);
        fullmag_fdm_tier2_telemetry_v1 tel{};
        check(fullmag_fdm_backend_evaluate_multilayer_tier2_transport_v1(
                  handle, 0.0, nullptr, 0, nullptr, 0, nullptr, 0, nullptr, 0, &tel) == FULLMAG_FDM_OK,
              "eval pmtj tier2 failed", handle);
        out_cur = tel.total_charge_current_a;
        out_max_t = tel.max_torque_per_s;
        fullmag_fdm_backend_destroy(handle);
    };

    double ip = 0.0, tp = 0.0, iap = 0.0, tap = 0.0, i90 = 0.0, t90 = 0.0;
    eval_pmtj(0.0, 1.0, ip, tp);
    eval_pmtj(0.0, -1.0, iap, tap);
    eval_pmtj(1.0, 0.0, i90, t90);
    check(ip > iap, "p-MTJ I_P > I_AP required");
    check(t90 > 0.0, "p-MTJ orthogonal torque > 0 required");
}

} // namespace

int main() {
    verify_abi_and_null_guards();
    run_unequal_dz_nm_fm_and_rk_contract();
    run_pmtj_tunnel_contract();
    std::printf("PASS: mtj_m3_1d_tier2_cuda_contract\n");
    return 0;
}
