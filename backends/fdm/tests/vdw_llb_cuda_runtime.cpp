/*
 * vdw_llb_cuda_runtime.cpp — CUDA FP64 runtime contract tests for Tasks 2-5
 * (physics note 1070):
 *   1) ABI layout, capability bit, and FP32 fail-closed rejection.
 *   2) Task 2: Spatial Dind (dmi_vector_xyz) + variable Aex (exchange_faces) +
 *      T0+ cut-cell periodic seam wrapping in FP64.
 *   3) Task 3: Curvilinear vdW 18-neighbor conservative anisotropic exchange
 *      (open + PBC variational gradient, self-adjointness, 45deg tilted ridge).
 *   4) Task 4: Zero-Ms paramagnetic cell masking (Ms >= 0 -> exact H_eff = 0,
 *      dm/dt = 0, zero NaN/Inf).
 *   5) Task 5: Singularity-free Brillouin-Landau LLB in R^3 (exact m=0 at T=Tc,
 *      Curie-Weiss chi_par, ferromagnetic equilibrium, low-T 4K stability,
 *      stochastic FDT noise reproducibility + PBC + vdW exchange).
 */

#include "fullmag_fdm.h"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr double kMu0 = 4.0 * kPi * 1.0e-7;
constexpr double kKb = 1.380649e-23;
constexpr double kBohrMagneton = 9.2740100783e-24;

void check(bool cond, const char *msg) {
    if (!cond) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

fullmag_fdm_plan_desc_v2 make_base_plan_v2(
    uint32_t nx, uint32_t ny, uint32_t nz,
    double dx, double dy, double dz,
    const std::vector<double> &m0,
    fullmag_fdm_precision precision = FULLMAG_FDM_PRECISION_DOUBLE)
{
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid.nx = nx;
    plan.base.grid.ny = ny;
    plan.base.grid.nz = nz;
    plan.base.grid.dx = dx;
    plan.base.grid.dy = dy;
    plan.base.grid.dz = dz;
    plan.base.material.saturation_magnetisation = 1.8e5;
    plan.base.material.exchange_stiffness = 1.5e-12;
    plan.base.material.damping = 0.02;
    plan.base.material.gyromagnetic_ratio = 2.211e5;
    plan.base.precision = precision;
    plan.base.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.base.enable_exchange = 1;
    plan.base.enable_demag = 0;
    plan.base.stats_mode = FULLMAG_FDM_STATS_FULL;
    plan.base.stats_stride = 1;
    plan.base.initial_magnetization_xyz = m0.data();
    plan.base.initial_magnetization_len = m0.size();
    return plan;
}

fullmag_fdm_vdw_thermo_llb_desc_v1 make_empty_vdw_desc() {
    fullmag_fdm_vdw_thermo_llb_desc_v1 desc{};
    desc.abi_version = FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1;
    desc.struct_size = sizeof(desc);
    return desc;
}

void test_abi_and_fp32_fail_closed() {
    static_assert(sizeof(fullmag_fdm_vdw_thermo_llb_desc_v1) == 184, "ABI size must be 184 B");
    const uint64_t caps = fullmag_fdm_capability_bits_v1();
    check((caps & FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1) != 0,
          "FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1 must be advertised");

    const std::vector<double> m0 = {0.0, 0.0, 1.0, 0.0, 0.0, 1.0};
    auto plan_fp32 = make_base_plan_v2(2, 1, 1, 2e-9, 2e-9, 2e-9, m0, FULLMAG_FDM_PRECISION_SINGLE);

    // Bad ABI version rejected before allocation
    {
        auto bad = make_empty_vdw_desc();
        bad.abi_version = 999u;
        fullmag_fdm_backend *h = nullptr;
        check(fullmag_fdm_backend_create_v3_checked(&plan_fp32, &bad, &h) == FULLMAG_FDM_ERR_ABI,
              "create_v3_checked must reject bad abi_version");
        check(h == nullptr, "bad abi_version must not allocate handle");
    }

    // FP32 create_v3_checked with vdW/LLB/zero-Ms must reject fail-closed
    {
        auto desc = make_empty_vdw_desc();
        desc.has_exchange_stiffness_perp = 1;
        desc.exchange_stiffness_perp = 1.5e-13;
        fullmag_fdm_backend *h = nullptr;
        check(fullmag_fdm_backend_create_v3_checked(&plan_fp32, &desc, &h) == FULLMAG_FDM_ERR_UNSUPPORTED,
              "FP32 create_v3_checked with vdW exchange must return UNSUPPORTED");
        check(h == nullptr, "FP32 create_v3_checked failure must leave handle null");
    }

    // FP32 post-create setter must reject fail-closed
    {
        fullmag_fdm_backend *h = nullptr;
        check(fullmag_fdm_backend_create_time_policy_v2_checked(&plan_fp32, &h) == FULLMAG_FDM_OK && h != nullptr,
              "baseline FP32 handle creation");
        auto desc = make_empty_vdw_desc();
        desc.enable_llb = 1;
        desc.llb_temperature_k = 100.0;
        desc.llb_spin_s = 1.5;
        desc.llb_lambda_damp = 0.02;
        desc.llb_curie_temperature_k = 120.0;
        check(fullmag_fdm_backend_set_vdw_thermo_llb_v1(h, &desc) == FULLMAG_FDM_ERR_UNSUPPORTED,
              "FP32 set_vdw_thermo_llb_v1 must return UNSUPPORTED");
        fullmag_fdm_backend_destroy(h);
    }
}

void test_task2_spatial_dind_variable_a_and_t0_pbc_seam() {
    // Part A: variable a_field + exchange_faces + curvilinear dmi_vector_xyz in FP64
    const uint32_t nx = 4, ny = 3, nz = 2;
    const size_t n = static_cast<size_t>(nx) * ny * nz;
    std::vector<double> m0(3 * n);
    std::vector<double> a_field(n);
    std::vector<double> fx(n), fy(n), fz(n);
    std::vector<double> dmi_vec(3 * n);
    for (size_t i = 0; i < n; ++i) {
        const double f = static_cast<double>(i);
        double vx = std::sin(0.6 * f + 0.2);
        double vy = std::cos(0.9 * f - 0.4);
        double vz = std::sin(0.5 * f + 1.1);
        const double inv = 1.0 / std::sqrt(vx * vx + vy * vy + vz * vz);
        m0[3 * i + 0] = vx * inv;
        m0[3 * i + 1] = vy * inv;
        m0[3 * i + 2] = vz * inv;
        a_field[i] = 1.2e-12 + 3.0e-13 * static_cast<double>(i % 4);
        dmi_vec[3 * i + 0] = 0.0;
        dmi_vec[3 * i + 1] = 1.0e-4 * std::sin(0.3 * f);
        dmi_vec[3 * i + 2] = 3.0e-4 + 1.0e-4 * std::cos(0.2 * f);
    }
    auto harmonic = [](double a, double b) {
        return (a == 0.0 || b == 0.0) ? 0.0 : (2.0 * a * b / (a + b));
    };
    for (uint32_t z = 0; z < nz; ++z) {
        for (uint32_t y = 0; y < ny; ++y) {
            for (uint32_t x = 0; x < nx; ++x) {
                const size_t idx = (static_cast<size_t>(z) * ny + y) * nx + x;
                const size_t xp = (static_cast<size_t>(z) * ny + y) * nx + ((x + 1) % nx);
                const size_t yp = (static_cast<size_t>(z) * ny + ((y + 1) % ny)) * nx + x;
                fx[idx] = harmonic(a_field[idx], a_field[xp]);
                fy[idx] = harmonic(a_field[idx], a_field[yp]);
                fz[idx] = (z + 1 < nz)
                    ? harmonic(a_field[idx], a_field[(static_cast<size_t>(z + 1) * ny + y) * nx + x])
                    : 0.0;
            }
        }
    }

    auto plan = make_base_plan_v2(nx, ny, nz, 2e-9, 2e-9, 2e-9, m0);
    plan.base.periodic_x = 1;
    plan.base.periodic_y = 1;
    plan.base.has_interfacial_dmi = 1;
    plan.base.dmi_D_interfacial = 3.0e-4;
    plan.base.a_field = a_field.data();
    plan.base.a_field_len = a_field.size();
    plan.exchange_operator_mode = FULLMAG_FDM_EXCHANGE_OPERATOR_FACES;
    plan.exchange_face_x_plus = fx.data();
    plan.exchange_face_y_plus = fy.data();
    plan.exchange_face_z_plus = fz.data();
    plan.exchange_face_len = n;

    fullmag_fdm_backend *h = nullptr;
    check(fullmag_fdm_backend_create_time_policy_v2_checked(&plan, &h) == FULLMAG_FDM_OK && h != nullptr,
          "FP64 variable a_field + interfacial DMI must succeed");
    const char *err = fullmag_fdm_backend_last_error(h);
    check(err == nullptr || err[0] == '\0', "FP64 variable a_field + DMI must have no create error");

    fullmag_fdm_curvilinear_dmi_desc_v1 dmi_desc{};
    dmi_desc.abi_version = FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1;
    dmi_desc.struct_size = sizeof(dmi_desc);
    dmi_desc.dmi_vector_xyz = dmi_vec.data();
    dmi_desc.dmi_vector_len = dmi_vec.size();
    check(fullmag_fdm_backend_set_curvilinear_dmi_v1(h, &dmi_desc) == FULLMAG_FDM_OK,
          "set_curvilinear_dmi_v1 with variable a_field must succeed");

    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(h, 1.0e-14, &stats) == FULLMAG_FDM_OK,
          "FP64 step with variable a_field + spatial Dind must succeed");
    check(std::isfinite(stats.exchange_energy_joules) && std::isfinite(stats.dmi_energy_joules),
          "energies must be finite");
    fullmag_fdm_backend_destroy(h);

    // Part B: T0+ cut-cell periodic seam wrapping invariance under cyclic x-shift
    const uint32_t pnx = 6, pny = 2, pnz = 1;
    const size_t pn = static_cast<size_t>(pnx) * pny * pnz;
    std::vector<double> m_orig(3 * pn), m_shifted(3 * pn);
    std::vector<double> phi(pn, 0.75), fl(pn, 0.6);
    for (uint32_t y = 0; y < pny; ++y) {
        for (uint32_t x = 0; x < pnx; ++x) {
            const size_t idx = static_cast<size_t>(y) * pnx + x;
            const double ang = 2.0 * kPi * static_cast<double>(x) / static_cast<double>(pnx)
                + 0.3 * static_cast<double>(y);
            m_orig[3 * idx + 0] = std::sin(ang);
            m_orig[3 * idx + 1] = 0.0;
            m_orig[3 * idx + 2] = std::cos(ang);
        }
    }
    for (uint32_t y = 0; y < pny; ++y) {
        for (uint32_t x = 0; x < pnx; ++x) {
            const size_t dst = static_cast<size_t>(y) * pnx + x;
            const size_t src = static_cast<size_t>(y) * pnx + ((x + 1) % pnx);
            m_shifted[3 * dst + 0] = m_orig[3 * src + 0];
            m_shifted[3 * dst + 1] = m_orig[3 * src + 1];
            m_shifted[3 * dst + 2] = m_orig[3 * src + 2];
        }
    }

    auto eval_t0_pbc = [&](const std::vector<double> &m_in, double &e_ex_out, std::vector<double> &h_ex_out) {
        auto p = make_base_plan_v2(pnx, pny, pnz, 2e-9, 2e-9, 2e-9, m_in);
        p.base.periodic_x = 1;
        p.base.periodic_y = 1;
        p.base.boundary_correction = FULLMAG_FDM_BOUNDARY_VOLUME;
        p.base.volume_fraction = phi.data();
        p.base.volume_fraction_len = pn;
        p.base.face_link_xp = fl.data();
        p.base.face_link_xm = fl.data();
        p.base.face_link_yp = fl.data();
        p.base.face_link_ym = fl.data();
        p.base.face_link_zp = fl.data();
        p.base.face_link_zm = fl.data();
        fullmag_fdm_backend *bh = nullptr;
        check(fullmag_fdm_backend_create_time_policy_v2_checked(&p, &bh) == FULLMAG_FDM_OK && bh != nullptr,
              "T0 PBC handle creation");
        const char *berr = fullmag_fdm_backend_last_error(bh);
        check(berr == nullptr || berr[0] == '\0', "T0 PBC handle has no error");
        fullmag_fdm_step_stats st{};
        check(fullmag_fdm_backend_snapshot_stats(bh, &st) == FULLMAG_FDM_OK, "T0 PBC snapshot stats");
        e_ex_out = st.exchange_energy_joules;
        h_ex_out.assign(3 * pn, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(bh, FULLMAG_FDM_OBSERVABLE_H_EX, h_ex_out.data(), h_ex_out.size()) == FULLMAG_FDM_OK,
              "T0 PBC copy H_ex");
        fullmag_fdm_backend_destroy(bh);
    };

    double e0 = 0.0, e1 = 0.0;
    std::vector<double> hex0, hex1;
    eval_t0_pbc(m_orig, e0, hex0);
    eval_t0_pbc(m_shifted, e1, hex1);
    check(e0 > 0.0 && std::abs(e0 - e1) <= 1.0e-13 * e0,
          "T0 PBC exchange energy must be invariant under cyclic seam shift");
    for (uint32_t y = 0; y < pny; ++y) {
        for (uint32_t x = 0; x < pnx; ++x) {
            const size_t dst = static_cast<size_t>(y) * pnx + x;
            const size_t src = static_cast<size_t>(y) * pnx + ((x + 1) % pnx);
            for (int c = 0; c < 3; ++c) {
                const double diff = std::abs(hex1[3 * dst + c] - hex0[3 * src + c]);
                const double scale = std::max(1.0, std::abs(hex0[3 * src + c]));
                check(diff <= 1.0e-12 * scale, "T0 PBC H_ex seam cells must match cyclically shifted field");
            }
        }
    }
}

void test_task3_vdw_18neighbor_variational_and_tilted_ridge() {
    // Part A: Variational finite-difference gradient & self-adjoint identity (open + PBC)
    const uint32_t nx = 4, ny = 3, nz = 3;
    const size_t n = static_cast<size_t>(nx) * ny * nz;
    const double dx = 2.0e-9, dy = 2.5e-9, dz = 2.0e-9;
    const double vol = dx * dy * dz;

    std::vector<double> ms(n), a_par(n), a_perp(n), normals(3 * n), m(3 * n);
    for (size_t i = 0; i < n; ++i) {
        const double f = static_cast<double>(i);
        ms[i] = 1.5e5 + 1.2e4 * static_cast<double>(i % 4);
        a_par[i] = 1.5e-12 + 2.0e-13 * static_cast<double>(i % 3);
        a_perp[i] = 1.5e-13 + 3.0e-14 * static_cast<double>(i % 2);
        const double theta = 0.35 + 0.1 * std::sin(0.37 * f);
        const double phi = 0.25 * f;
        normals[3 * i + 0] = std::sin(theta) * std::cos(phi);
        normals[3 * i + 1] = std::sin(theta) * std::sin(phi);
        normals[3 * i + 2] = std::cos(theta);
        double vx = std::sin(0.7 * f + 0.3);
        double vy = std::cos(1.1 * f - 0.5);
        double vz = std::sin(0.4 * f + 1.2);
        const double inv = 1.0 / std::sqrt(vx * vx + vy * vy + vz * vz);
        m[3 * i + 0] = vx * inv;
        m[3 * i + 1] = vy * inv;
        m[3 * i + 2] = vz * inv;
    }

    for (int periodic : {0, 1}) {
        auto plan = make_base_plan_v2(nx, ny, nz, dx, dy, dz, m);
        plan.base.periodic_x = periodic;
        plan.base.periodic_y = periodic;
        plan.base.periodic_z = periodic;
        plan.base.ms_field = ms.data();
        plan.base.ms_field_len = ms.size();
        plan.base.a_field = a_par.data();
        plan.base.a_field_len = a_par.size();

        auto vdw = make_empty_vdw_desc();
        vdw.a_perp_field = a_perp.data();
        vdw.a_perp_field_len = a_perp.size();
        vdw.exchange_normal_xyz_field = normals.data();
        vdw.exchange_normal_xyz_field_len = normals.size();

        fullmag_fdm_backend *h = nullptr;
        check(fullmag_fdm_backend_create_v3_checked(&plan, &vdw, &h) == FULLMAG_FDM_OK && h != nullptr,
              "vdW 18-neighbor create_v3_checked must succeed");
        const char *err = fullmag_fdm_backend_last_error(h);
        check(err == nullptr || err[0] == '\0', "vdW 18-neighbor handle must have no error");

        fullmag_fdm_step_stats st0{};
        check(fullmag_fdm_backend_snapshot_stats(h, &st0) == FULLMAG_FDM_OK, "vdW snapshot stats");
        std::vector<double> h_ex(3 * n, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(h, FULLMAG_FDM_OBSERVABLE_H_EX, h_ex.data(), h_ex.size()) == FULLMAG_FDM_OK,
              "vdW copy H_ex");

        // Self-adjoint identity: E == -0.5 * mu0 * V * sum_i Ms_i (m_i . H_ex_i)
        double e_from_field = 0.0;
        for (size_t i = 0; i < n; ++i) {
            const double dot_mh =
                m[3 * i + 0] * h_ex[3 * i + 0] +
                m[3 * i + 1] * h_ex[3 * i + 1] +
                m[3 * i + 2] * h_ex[3 * i + 2];
            e_from_field += -0.5 * kMu0 * ms[i] * vol * dot_mh;
        }
        check(std::abs(st0.exchange_energy_joules - e_from_field) <=
                  1.0e-12 * std::max(1.0e-30, std::abs(st0.exchange_energy_joules)),
              "vdW 18-neighbor energy must satisfy self-adjoint identity");

        // Finite-difference variational gradient check on interior + seam cells
        // (E is purely quadratic in m -> eps = 1e-4 avoids cancellation roundoff)
        const double eps = 1.0e-4;
        const size_t probe_cells[4] = {0, 5, 17, n - 1};
        for (size_t cell : probe_cells) {
            for (int c = 0; c < 3; ++c) {
                std::vector<double> mp = m, mm = m;
                mp[3 * cell + c] += eps;
                mm[3 * cell + c] -= eps;
                check(fullmag_fdm_backend_upload_magnetization_f64(h, mp.data(), mp.size()) == FULLMAG_FDM_OK, "set mp");
                fullmag_fdm_step_stats stp{};
                check(fullmag_fdm_backend_snapshot_stats(h, &stp) == FULLMAG_FDM_OK, "snap mp");
                check(fullmag_fdm_backend_upload_magnetization_f64(h, mm.data(), mm.size()) == FULLMAG_FDM_OK, "set mm");
                fullmag_fdm_step_stats stm{};
                check(fullmag_fdm_backend_snapshot_stats(h, &stm) == FULLMAG_FDM_OK, "snap mm");
                const double de_fd = (stp.exchange_energy_joules - stm.exchange_energy_joules) / (2.0 * eps);
                const double expected = -kMu0 * ms[cell] * vol * h_ex[3 * cell + c];
                const double tol = 1.0e-9 * std::max(1.0e-28, std::abs(expected));
                check(std::abs(de_fd - expected) <= tol,
                      "vdW 18-neighbor CUDA field must match -dE/(mu0*Ms*V*dm)");
            }
        }
        fullmag_fdm_backend_destroy(h);
    }

    // Part B: 45-deg tilted ridge periodic energy ratio A_par / A_perp == 10
    // Periodic 24x2x24 grid checks both continuum ratio (<2.5% O(h^2)) and exact
    // 18-neighbor discrete dispersion 1 + 0.5*(A_par/A_perp - 1)*(1 + cos(2*pi/N)).
    const uint32_t rnx = 24, rny = 2, rnz = 24;
    const size_t rn = static_cast<size_t>(rnx) * rny * rnz;
    const double rh = 2.0e-9;
    const double inv_s2 = 1.0 / std::sqrt(2.0);
    const double amp = 0.05;
    const double q_wave = 2.0 * kPi * std::sqrt(2.0) / (static_cast<double>(rnx) * rh);
    std::vector<double> m_tan(3 * rn), m_nor(3 * rn);
    for (uint32_t z = 0; z < rnz; ++z) {
        for (uint32_t y = 0; y < rny; ++y) {
            for (uint32_t x = 0; x < rnx; ++x) {
                const size_t idx = (static_cast<size_t>(z) * rny + y) * rnx + x;
                const double rx = static_cast<double>(x) * rh;
                const double rz = static_cast<double>(z) * rh;
                const double st = (rx - rz) * inv_s2;
                const double sn = (rx + rz) * inv_s2;
                const double th_t = amp * std::sin(q_wave * st);
                const double th_n = amp * std::sin(q_wave * sn);
                m_tan[3 * idx + 0] = std::sin(th_t);
                m_tan[3 * idx + 1] = 0.0;
                m_tan[3 * idx + 2] = std::cos(th_t);
                m_nor[3 * idx + 0] = std::sin(th_n);
                m_nor[3 * idx + 1] = 0.0;
                m_nor[3 * idx + 2] = std::cos(th_n);
            }
        }
    }
    auto rplan = make_base_plan_v2(rnx, rny, rnz, rh, rh, rh, m_tan);
    rplan.base.periodic_x = 1;
    rplan.base.periodic_y = 1;
    rplan.base.periodic_z = 1;
    rplan.base.material.exchange_stiffness = 2.0e-12;
    auto rvdw = make_empty_vdw_desc();
    rvdw.has_exchange_stiffness_perp = 1;
    rvdw.exchange_stiffness_perp = 2.0e-13;
    rvdw.has_exchange_normal = 1;
    rvdw.exchange_normal_xyz[0] = inv_s2;
    rvdw.exchange_normal_xyz[1] = 0.0;
    rvdw.exchange_normal_xyz[2] = inv_s2;

    fullmag_fdm_backend *rh_handle = nullptr;
    check(fullmag_fdm_backend_create_v3_checked(&rplan, &rvdw, &rh_handle) == FULLMAG_FDM_OK && rh_handle != nullptr,
          "45deg ridge create_v3_checked");
    fullmag_fdm_step_stats st_tan{}, st_nor{};
    check(fullmag_fdm_backend_snapshot_stats(rh_handle, &st_tan) == FULLMAG_FDM_OK, "45deg ridge snap tan");
    check(fullmag_fdm_backend_upload_magnetization_f64(rh_handle, m_nor.data(), m_nor.size()) == FULLMAG_FDM_OK, "set m_nor");
    check(fullmag_fdm_backend_snapshot_stats(rh_handle, &st_nor) == FULLMAG_FDM_OK, "45deg ridge snap nor");
    const double e_exact_perp = 2.0e-13 * (amp * q_wave) * (amp * q_wave) * 0.5 * (static_cast<double>(rn) * rh * rh * rh);
    check(std::abs(st_nor.exchange_energy_joules - e_exact_perp) / e_exact_perp < 0.015,
          "45deg interlayer GPU energy must match continuum A_perp * k^2 * V");
    const double ratio = st_tan.exchange_energy_joules / st_nor.exchange_energy_joules;
    const double phi_wave = 2.0 * kPi / static_cast<double>(rnx);
    const double expected_discrete_ratio = 1.0 + 0.5 * (10.0 - 1.0) * (1.0 + std::cos(phi_wave));
    check(std::abs(ratio - 10.0) / 10.0 < 0.025,
          "45deg tilted vdW ridge GPU continuum energy ratio must match A_par / A_perp = 10");
    check(std::abs(ratio - expected_discrete_ratio) / expected_discrete_ratio < 1.0e-3,
          "45deg tilted vdW ridge GPU ratio must match exact 18-neighbor discrete dispersion");
    fullmag_fdm_backend_destroy(rh_handle);
}

void test_task4_zero_ms_paramagnetic_masking() {
    const uint32_t nx = 4, ny = 2, nz = 1;
    const size_t n = static_cast<size_t>(nx) * ny * nz;
    const std::vector<double> ms_field = {0.0, 0.0, 1.8e5, 1.8e5, 0.0, 1.8e5, 1.8e5, 0.0};
    const std::vector<double> a_field = {0.0, 0.0, 1.5e-12, 1.5e-12, 0.0, 1.5e-12, 1.5e-12, 0.0};
    std::vector<double> m0(3 * n);
    for (size_t i = 0; i < n; ++i) {
        m0[3 * i + 0] = 0.6;
        m0[3 * i + 1] = 0.0;
        m0[3 * i + 2] = 0.8;
    }

    auto plan = make_base_plan_v2(nx, ny, nz, 2e-9, 2e-9, 2e-9, m0);
    plan.base.ms_field = ms_field.data();
    plan.base.ms_field_len = ms_field.size();
    plan.base.a_field = a_field.data();
    plan.base.a_field_len = a_field.size();
    plan.base.has_external_field = 1;
    plan.base.external_field_am[0] = 5.0e3;
    plan.base.external_field_am[1] = -2.0e3;
    plan.base.external_field_am[2] = 1.0e4;
    plan.base.has_uniaxial_anisotropy = 1;
    plan.base.uniaxial_anisotropy_constant = 5.0e4;
    plan.base.anisotropy_axis[2] = 1.0;
    plan.base.has_cubic_anisotropy = 1;
    plan.base.cubic_Kc1 = 2.0e3;
    plan.base.cubic_axis1[0] = 1.0;
    plan.base.cubic_axis2[1] = 1.0;
    plan.base.has_interfacial_dmi = 1;
    plan.base.dmi_D_interfacial = 3.0e-4;

    // allow_zero_ms == 0 must reject Ms == 0
    {
        auto strict_desc = make_empty_vdw_desc();
        strict_desc.allow_zero_ms = 0;
        strict_desc.has_exchange_stiffness_perp = 1;
        strict_desc.exchange_stiffness_perp = 1.5e-13;
        fullmag_fdm_backend *h_bad = nullptr;
        check(fullmag_fdm_backend_create_v3_checked(&plan, &strict_desc, &h_bad) == FULLMAG_FDM_OK && h_bad != nullptr,
              "strict create_v3 returns handle with last_error");
        const char *err = fullmag_fdm_backend_last_error(h_bad);
        check(err != nullptr && err[0] != '\0', "allow_zero_ms=0 must reject Ms==0 active cell");
        fullmag_fdm_backend_destroy(h_bad);
    }

    // allow_zero_ms == 1 must yield exact H_eff = 0, dm/dt = 0, zero NaN/Inf on Ms == 0 cells
    auto desc = make_empty_vdw_desc();
    desc.allow_zero_ms = 1;
    desc.has_exchange_stiffness_perp = 1;
    desc.exchange_stiffness_perp = 1.5e-13;
    desc.has_exchange_normal = 1;
    desc.exchange_normal_xyz[0] = 0.2;
    desc.exchange_normal_xyz[1] = 0.0;
    desc.exchange_normal_xyz[2] = std::sqrt(1.0 - 0.04);

    fullmag_fdm_backend *h = nullptr;
    check(fullmag_fdm_backend_create_v3_checked(&plan, &desc, &h) == FULLMAG_FDM_OK && h != nullptr,
          "zero-Ms create_v3_checked must succeed");
    const char *err = fullmag_fdm_backend_last_error(h);
    check(err == nullptr || err[0] == '\0', "zero-Ms handle must have no error");

    fullmag_fdm_step_stats st{};
    check(fullmag_fdm_backend_snapshot_stats(h, &st) == FULLMAG_FDM_OK, "zero-Ms snapshot");
    check(std::isfinite(st.total_energy_joules) && std::isfinite(st.max_rhs_amplitude),
          "zero-Ms snapshot stats must be finite");

    std::vector<double> h_eff(3 * n, 0.0), h_ex(3 * n, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(h, FULLMAG_FDM_OBSERVABLE_H_EFF, h_eff.data(), h_eff.size()) == FULLMAG_FDM_OK,
          "zero-Ms copy H_eff");
    check(fullmag_fdm_backend_copy_field_f64(h, FULLMAG_FDM_OBSERVABLE_H_EX, h_ex.data(), h_ex.size()) == FULLMAG_FDM_OK,
          "zero-Ms copy H_ex");
    for (size_t i = 0; i < n; ++i) {
        for (int c = 0; c < 3; ++c) {
            check(std::isfinite(h_eff[3 * i + c]) && std::isfinite(h_ex[3 * i + c]),
                  "H_eff and H_ex must be finite");
            if (ms_field[i] == 0.0) {
                check(h_eff[3 * i + c] == 0.0, "Ms==0 cell must have exact H_eff == 0");
                check(h_ex[3 * i + c] == 0.0, "Ms==0 cell must have exact H_ex == 0");
            }
        }
    }

    for (int step = 0; step < 5; ++step) {
        check(fullmag_fdm_backend_step(h, 1.0e-14, &st) == FULLMAG_FDM_OK, "zero-Ms Heun step");
        check(std::isfinite(st.total_energy_joules) && std::isfinite(st.max_rhs_amplitude),
              "zero-Ms step stats finite");
    }
    std::vector<double> m_after(3 * n, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(h, FULLMAG_FDM_OBSERVABLE_M, m_after.data(), m_after.size()) == FULLMAG_FDM_OK, "copy m after");
    for (size_t i = 0; i < n; ++i) {
        for (int c = 0; c < 3; ++c) {
            check(std::isfinite(m_after[3 * i + c]), "m after zero-Ms step finite");
        }
        if (ms_field[i] == 0.0) {
            check(m_after[3 * i + 0] == 0.6 && m_after[3 * i + 1] == 0.0 && m_after[3 * i + 2] == 0.8,
                  "Ms==0 cell magnetization must remain frozen (dm/dt == 0)");
        }
    }
    fullmag_fdm_backend_destroy(h);
}

void test_task5_llb_isotherm_curie_weiss_low_t_and_fdt() {
    // Part A: Spatial Tc(x) crossing T = 100 K with exact m = 0 at T = Tc
    const uint32_t nx = 9, ny = 1, nz = 1;
    const std::vector<double> tc_field = {60.0, 80.0, 99.0, 100.0, 101.0, 120.0, 160.0, 200.0, 260.0};
    const double temp = 100.0;
    const double spin_s = 1.5;
    const double mu_at = 2.0 * spin_s * kBohrMagneton;
    const double h_ext = 1.0e3;

    std::vector<double> m0(3 * nx, 0.0);
    for (uint32_t i = 0; i < nx; ++i) {
        m0[3 * i + 2] = (i == 3) ? 0.0 : 0.05;
    }

    auto plan = make_base_plan_v2(nx, ny, nz, 5e-9, 5e-9, 5e-9, m0);
    plan.base.enable_exchange = 0;
    plan.base.has_external_field = 1;
    plan.base.external_field_am[2] = h_ext;
    plan.base.stats_mode = FULLMAG_FDM_STATS_NONE;

    auto llb = make_empty_vdw_desc();
    llb.enable_llb = 1;
    llb.llb_temperature_k = temp;
    llb.llb_spin_s = spin_s;
    llb.llb_lambda_damp = 0.05;
    llb.llb_mu_at_j_per_t = mu_at;
    llb.llb_curie_temperature_k = 100.0;
    llb.llb_m_reg = 1.0e-12;
    llb.tc_field = tc_field.data();
    llb.tc_field_len = tc_field.size();

    fullmag_fdm_backend *h = nullptr;
    check(fullmag_fdm_backend_create_v3_checked(&plan, &llb, &h) == FULLMAG_FDM_OK && h != nullptr,
          "LLB create_v3_checked");
    const char *err = fullmag_fdm_backend_last_error(h);
    check(err == nullptr || err[0] == '\0', "LLB handle has no error");

    fullmag_fdm_step_stats st{};
    for (int step = 0; step < 8000; ++step) {
        check(fullmag_fdm_backend_step(h, 2.0e-14, &st) == FULLMAG_FDM_OK, "LLB Heun step");
    }

    std::vector<double> m_final(3 * nx, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(h, FULLMAG_FDM_OBSERVABLE_M, m_final.data(), m_final.size()) == FULLMAG_FDM_OK, "copy LLB m");
    for (size_t i = 0; i < 3 * nx; ++i) {
        check(std::isfinite(m_final[i]), "LLB m must remain finite everywhere");
    }

    // Paramagnetic Curie-Weiss check at Tc = 60 K, T = 100 K
    const double chi_expected = kMu0 * mu_at / (kKb * (temp - tc_field[0]));
    const double chi_actual = m_final[2] / h_ext;
    const double rel_err_cw = std::abs(chi_actual - chi_expected) / chi_expected;
    check(rel_err_cw < 5.0e-3, "GPU LLB must match Curie-Weiss susceptibility < 0.5%");

    // Exact T == Tc cell started from m = 0 stayed finite & positive along H_ext
    check(m_final[3 * 3 + 2] > 0.0 && m_final[3 * 3 + 2] < m_final[3 * 8 + 2],
          "GPU LLB T==Tc isotherm cell must relax smoothly from exact m=0");

    // Deep FM cell (Tc = 260 K) relaxed to unprojected |m| in (0.7, 1.0)
    const double mz_fm = m_final[3 * 8 + 2];
    check(mz_fm > 0.7 && mz_fm < 1.0, "GPU LLB FM cell must relax to Brillouin equilibrium");
    fullmag_fdm_backend_destroy(h);

    // Part B: Low-T 4K high-Tc saturation stability regression (#17)
    {
        const std::vector<double> m_sat = {0.0, 0.0, 1.0, 0.0, 0.0, 0.999};
        const std::vector<double> tc_sat = {126.0, 331.0};
        auto p4 = make_base_plan_v2(2, 1, 1, 5e-9, 5e-9, 5e-9, m_sat);
        p4.base.enable_exchange = 0;
        p4.base.has_external_field = 1;
        p4.base.external_field_am[2] = 1.0e4;
        p4.base.stats_mode = FULLMAG_FDM_STATS_NONE;
        auto l4 = make_empty_vdw_desc();
        l4.enable_llb = 1;
        l4.llb_temperature_k = 4.0;
        l4.llb_spin_s = 1.5;
        l4.llb_lambda_damp = 0.02;
        l4.llb_mu_at_j_per_t = mu_at;
        l4.llb_curie_temperature_k = 331.0;
        l4.llb_m_reg = 1.0e-12;
        l4.tc_field = tc_sat.data();
        l4.tc_field_len = tc_sat.size();

        fullmag_fdm_backend *h4 = nullptr;
        check(fullmag_fdm_backend_create_v3_checked(&p4, &l4, &h4) == FULLMAG_FDM_OK && h4 != nullptr,
              "4K LLB create");
        for (int s = 0; s < 500; ++s) {
            check(fullmag_fdm_backend_step(h4, 1.0e-14, &st) == FULLMAG_FDM_OK, "4K LLB step");
        }
        std::vector<double> m4(6, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(h4, FULLMAG_FDM_OBSERVABLE_M, m4.data(), m4.size()) == FULLMAG_FDM_OK, "4K copy m");
        for (int i = 0; i < 2; ++i) {
            const double r = std::sqrt(
                m4[3 * i] * m4[3 * i] + m4[3 * i + 1] * m4[3 * i + 1] + m4[3 * i + 2] * m4[3 * i + 2]);
            check(std::isfinite(r) && r >= 0.999 && r <= 1.0 + 1.0e-12,
                  "4K high-Tc LLB must remain stably bounded at |m| <= 1.0");
        }
        fullmag_fdm_backend_destroy(h4);
    }

    // Part C: Stochastic FDT thermal noise + PBC + vdW 18-neighbor exchange reproducibility
    auto run_stochastic_llb = [&](uint64_t seed) {
        const uint32_t snx = 4, sny = 4, snz = 2;
        const size_t sn = static_cast<size_t>(snx) * sny * snz;
        std::vector<double> ms_init(3 * sn, 0.0);
        for (size_t i = 0; i < sn; ++i) ms_init[3 * i + 2] = 0.6;
        auto ps = make_base_plan_v2(snx, sny, snz, 2e-9, 2e-9, 2e-9, ms_init);
        ps.base.periodic_x = 1;
        ps.base.periodic_y = 1;
        auto ls = make_empty_vdw_desc();
        ls.has_exchange_stiffness_perp = 1;
        ls.exchange_stiffness_perp = 1.5e-13;
        ls.has_exchange_normal = 1;
        ls.exchange_normal_xyz[0] = 0.3;
        ls.exchange_normal_xyz[1] = 0.0;
        ls.exchange_normal_xyz[2] = std::sqrt(1.0 - 0.09);
        ls.enable_llb = 1;
        ls.llb_temperature_k = 90.0;
        ls.llb_spin_s = 1.5;
        ls.llb_lambda_damp = 0.02;
        ls.llb_mu_at_j_per_t = mu_at;
        ls.llb_curie_temperature_k = 120.0;
        ls.llb_m_reg = 1.0e-12;
        ls.llb_enable_thermal_noise = 1;
        ls.llb_thermal_seed = seed;

        fullmag_fdm_backend *hs = nullptr;
        check(fullmag_fdm_backend_create_v3_checked(&ps, &ls, &hs) == FULLMAG_FDM_OK && hs != nullptr,
              "stochastic LLB + vdW + PBC create");
        fullmag_fdm_step_stats sst{};
        for (int s = 0; s < 10; ++s) {
            check(fullmag_fdm_backend_step(hs, 1.0e-14, &sst) == FULLMAG_FDM_OK, "stochastic LLB step");
            check(std::isfinite(sst.total_energy_joules) && std::isfinite(sst.max_rhs_amplitude),
                  "stochastic LLB stats finite");
        }
        std::vector<double> out(3 * sn, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(hs, FULLMAG_FDM_OBSERVABLE_M, out.data(), out.size()) == FULLMAG_FDM_OK, "copy stochastic m");
        fullmag_fdm_backend_destroy(hs);
        return out;
    };

    const auto r1 = run_stochastic_llb(4242ULL);
    const auto r2 = run_stochastic_llb(4242ULL);
    const auto r3 = run_stochastic_llb(9999ULL);
    check(r1 == r2, "stochastic LLB GPU must be bitwise deterministic for identical seed");
    double diff_seed = 0.0;
    for (size_t i = 0; i < r1.size(); ++i) {
        check(std::isfinite(r1[i]) && std::isfinite(r3[i]), "stochastic LLB outputs finite");
        diff_seed += std::abs(r1[i] - r3[i]);
    }
    check(diff_seed > 1.0e-6, "stochastic LLB GPU must vary across different RNG seeds");
}

} // namespace

int main() {
    test_abi_and_fp32_fail_closed();
    test_task2_spatial_dind_variable_a_and_t0_pbc_seam();
    test_task3_vdw_18neighbor_variational_and_tilted_ridge();
    test_task4_zero_ms_paramagnetic_masking();
    test_task5_llb_isotherm_curie_weiss_low_t_and_fdt();
    std::printf("PASS: vdw_llb_cuda_runtime\n");
    return 0;
}
