/*
 * llb_cuda_contract.cpp - Contract tests for singularity-free Brillouin-Landau
 * LLB integration in R^3 on FEM CPU and strict FEM GPU FP64:
 *   1. Exact Brillouin inverse B_S^{-1}(m)/m across [0, 1 - 1e-9] + low-T wall
 *   2. Exact 1/m^2 cancellation at T == Tc with m == (0, 0, 0)
 *   3. Fail-closed FP32 rejection, Brown-thermal mutual exclusion, relax rejection
 *   4. Spatially varying Tc(x) in [61, 261] K at T = 100 K (exact Tc = 100 K crossing)
 *      on FEM CPU and strict FEM GPU FP64 for both Heun and adaptive RK23 + zero hot-loop H2D
 *   5. Curie-Weiss paramagnetic susceptibility chi_par ~ (T - Tc)^{-1} (< 0.5%)
 *      and ultra-low T = 4 K saturation stability (|m| stays ~ 1.0, no blowup)
 *   6. Evans FDT stochastic transverse + longitudinal thermal LLB CPU/GPU parity
 */

#include "core/llb_math.hpp"
#include "fullmag_fem.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>
#include <vector>

#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

namespace {

constexpr double kMuBohr = 9.2740100783e-24;
constexpr double kCgtMuAt = 3.0 * kMuBohr;

void check(bool condition, const char *msg)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

void check_handle(const fullmag_fem_backend *handle, const char *msg)
{
    if (handle == nullptr) {
        const char *err = fullmag_fem_backend_last_error(nullptr);
        std::fprintf(stderr, "FAIL: %s (%s)\n", msg, err != nullptr ? err : "no error");
        std::exit(1);
    }
}

using BackendHandle = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;

bool has_cuda_gpu()
{
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
    int count = 0;
    return cudaGetDeviceCount(&count) == cudaSuccess && count > 0;
#else
    return false;
#endif
}

struct OwnedTetStrip {
    std::vector<double> nodes_xyz;
    std::vector<uint32_t> cell_types;
    std::vector<uint32_t> cell_offsets;
    std::vector<uint32_t> cell_nodes;
    std::vector<uint64_t> cell_global_ordinals;
    std::vector<uint32_t> cell_markers;
    std::vector<uint32_t> facet_types;
    std::vector<uint32_t> facet_roles;
    std::vector<uint32_t> facet_offsets;
    std::vector<uint32_t> facet_nodes;
    std::vector<uint64_t> facet_global_ordinals;
    std::vector<uint32_t> facet_markers;
    uint32_t n_nodes = 0u;

    fullmag_fem_mesh_desc to_desc() const
    {
        fullmag_fem_mesh_desc desc{};
        desc.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
        desc.struct_size = sizeof(fullmag_fem_mesh_desc);
        desc.nodes_xyz = nodes_xyz.data();
        desc.nodes_xyz_len = static_cast<uint64_t>(nodes_xyz.size());
        desc.cell_types = cell_types.data();
        desc.cell_types_len = static_cast<uint64_t>(cell_types.size());
        desc.cell_offsets = cell_offsets.data();
        desc.cell_offsets_len = static_cast<uint64_t>(cell_offsets.size());
        desc.cell_nodes = cell_nodes.data();
        desc.cell_nodes_len = static_cast<uint64_t>(cell_nodes.size());
        desc.cell_global_ordinals = cell_global_ordinals.data();
        desc.cell_global_ordinals_len = static_cast<uint64_t>(cell_global_ordinals.size());
        desc.cell_markers = cell_markers.data();
        desc.cell_markers_len = static_cast<uint64_t>(cell_markers.size());
        desc.facet_types = facet_types.data();
        desc.facet_types_len = static_cast<uint64_t>(facet_types.size());
        desc.facet_roles = facet_roles.data();
        desc.facet_roles_len = static_cast<uint64_t>(facet_roles.size());
        desc.facet_offsets = facet_offsets.data();
        desc.facet_offsets_len = static_cast<uint64_t>(facet_offsets.size());
        desc.facet_nodes = facet_nodes.data();
        desc.facet_nodes_len = static_cast<uint64_t>(facet_nodes.size());
        desc.facet_global_ordinals = facet_global_ordinals.data();
        desc.facet_global_ordinals_len = static_cast<uint64_t>(facet_global_ordinals.size());
        desc.facet_markers = facet_markers.data();
        desc.facet_markers_len = static_cast<uint64_t>(facet_markers.size());
        return desc;
    }
};

OwnedTetStrip make_tet_strip(int nx, int ny, int nz, double lx, double ly, double lz)
{
    OwnedTetStrip strip{};
    const auto vid = [nx, ny](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>((iz * (ny + 1) + iy) * (nx + 1) + ix);
    };
    strip.n_nodes = static_cast<uint32_t>((nx + 1) * (ny + 1) * (nz + 1));
    strip.nodes_xyz.resize(static_cast<size_t>(strip.n_nodes) * 3u);
    for (int iz = 0; iz <= nz; ++iz) {
        for (int iy = 0; iy <= ny; ++iy) {
            for (int ix = 0; ix <= nx; ++ix) {
                const size_t base = static_cast<size_t>(vid(ix, iy, iz)) * 3u;
                strip.nodes_xyz[base + 0u] =
                    -0.5 * lx + lx * static_cast<double>(ix) / static_cast<double>(nx);
                strip.nodes_xyz[base + 1u] = ly * static_cast<double>(iy) / static_cast<double>(ny);
                strip.nodes_xyz[base + 2u] = lz * static_cast<double>(iz) / static_cast<double>(nz);
            }
        }
    }
    strip.cell_offsets.push_back(0u);
    strip.facet_offsets.push_back(0u);
    uint64_t ord = 0u;
    uint64_t ford = 0u;
    auto push_facet = [&](uint32_t a, uint32_t b, uint32_t c) {
        strip.facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        strip.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        strip.facet_nodes.push_back(a);
        strip.facet_nodes.push_back(b);
        strip.facet_nodes.push_back(c);
        strip.facet_offsets.push_back(static_cast<uint32_t>(strip.facet_nodes.size()));
        strip.facet_global_ordinals.push_back(ford++);
        strip.facet_markers.push_back(99u);
    };
    for (int iz = 0; iz < nz; ++iz) {
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const uint32_t v000 = vid(ix, iy, iz);
                const uint32_t v100 = vid(ix + 1, iy, iz);
                const uint32_t v010 = vid(ix, iy + 1, iz);
                const uint32_t v110 = vid(ix + 1, iy + 1, iz);
                const uint32_t v001 = vid(ix, iy, iz + 1);
                const uint32_t v101 = vid(ix + 1, iy, iz + 1);
                const uint32_t v011 = vid(ix, iy + 1, iz + 1);
                const uint32_t v111 = vid(ix + 1, iy + 1, iz + 1);
                const uint32_t tets[6][4] = {
                    {v000, v100, v110, v111},
                    {v000, v110, v010, v111},
                    {v000, v010, v011, v111},
                    {v000, v011, v001, v111},
                    {v000, v001, v101, v111},
                    {v000, v101, v100, v111},
                };
                for (const auto &tet : tets) {
                    strip.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
                    strip.cell_markers.push_back(1u);
                    strip.cell_global_ordinals.push_back(ord++);
                    for (uint32_t v : tet) {
                        strip.cell_nodes.push_back(v);
                    }
                    strip.cell_offsets.push_back(static_cast<uint32_t>(strip.cell_nodes.size()));
                }
                if (iz == 0) {
                    push_facet(v000, v110, v100);
                    push_facet(v000, v010, v110);
                }
                if (iz + 1 == nz) {
                    push_facet(v001, v101, v111);
                    push_facet(v001, v111, v011);
                }
                if (iy == 0) {
                    push_facet(v000, v100, v101);
                    push_facet(v000, v101, v001);
                }
                if (iy + 1 == ny) {
                    push_facet(v010, v111, v110);
                    push_facet(v010, v011, v111);
                }
                if (ix == 0) {
                    push_facet(v000, v001, v011);
                    push_facet(v000, v011, v010);
                }
                if (ix + 1 == nx) {
                    push_facet(v100, v110, v111);
                    push_facet(v100, v111, v101);
                }
            }
        }
    }
    return strip;
}

fullmag_fem_plan_desc make_llb_base_plan(
    const OwnedTetStrip &strip,
    const std::vector<double> &m0,
    fullmag_fem_integrator integrator,
    double dt_seconds,
    const char *device_str,
    bool enable_exchange = false)
{
    fullmag_fem_plan_desc plan{};
    plan.mesh = strip.to_desc();
    plan.material.saturation_magnetisation = 2.0e5;
    plan.material.exchange_stiffness = enable_exchange ? 2.0e-12 : 0.0;
    plan.material.damping = 0.05;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1u;
    plan.hmax = 50.0e-9;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = integrator;
    plan.enable_exchange = enable_exchange ? 1 : 0;
    plan.enable_demag = 0;
    plan.has_external_field = 0;
    plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
    plan.demag_solver.relative_tolerance = 1.0e-10;
    plan.demag_solver.max_iterations = 500u;
    plan.air_box_factor = 1.0;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.poisson_boundary_marker = 99;
    plan.robin_beta_mode = 2;
    plan.robin_beta_factor = 2.0;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = static_cast<uint64_t>(m0.size());
    plan.dt_seconds = dt_seconds;
    plan.gpu_device_index = (std::string(device_str) == "cuda") ? 0 : -1;
    plan.mfem_device_string = device_str;
    plan.eager_initial_effective_field = 1;
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;
    return plan;
}

fullmag_fem_plan_desc_v6 wrap_plan_v6(
    const fullmag_fem_plan_desc &base,
    const fullmag_fem_vdw_thermo_llb_ext_v1 *ext)
{
    fullmag_fem_plan_desc_v6 v6{};
    v6.abi_version = FULLMAG_FEM_PLAN_DESC_V6_ABI_VERSION;
    v6.struct_size = sizeof(fullmag_fem_plan_desc_v6);
    v6.vdw_thermo_llb_ext = ext;
    v6.base.abi_version = FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION;
    v6.base.struct_size = sizeof(fullmag_fem_plan_desc_v5);
    v6.base.gpu_demag_solver_strategy = FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO;
    v6.base.base.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    v6.base.base.struct_size = sizeof(fullmag_fem_plan_desc_v4);
    v6.base.base.base.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    v6.base.base.base.struct_size = sizeof(fullmag_fem_plan_desc_v3);
    v6.base.base.base.base.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    v6.base.base.base.base.struct_size = sizeof(fullmag_fem_plan_desc_v2);
    v6.base.base.base.base.base = base;
    return v6;
}

fullmag_fem_vdw_thermo_llb_ext_v1 make_llb_ext(
    double temperature_k,
    double tc_k,
    const std::vector<double> *tc_field = nullptr,
    bool stochastic = false,
    uint64_t seed = 0u,
    double lambda_damp = 0.05)
{
    fullmag_fem_vdw_thermo_llb_ext_v1 ext{};
    ext.abi_version = FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION;
    ext.struct_size = sizeof(ext);
    ext.enable_llb = 1;
    ext.llb_temperature_k = temperature_k;
    ext.llb_spin_s = 1.5;
    ext.llb_lambda_damp = lambda_damp;
    ext.llb_mu_at_j_per_t = kCgtMuAt;
    ext.llb_curie_temperature_k = tc_k;
    ext.llb_m_reg = 1.0e-12;
    ext.llb_enable_thermal_noise = stochastic ? 1 : 0;
    ext.llb_thermal_seed = seed;
    if (tc_field != nullptr && !tc_field->empty()) {
        ext.tc_field = tc_field->data();
        ext.tc_field_len = static_cast<uint64_t>(tc_field->size());
    }
    return ext;
}

void test_brillouin_math_and_singularity_cancellation()
{
    using namespace fullmag::fem::llb_math;
    const double spins[] = {0.5, 1.5, 3.5};
    const double ms[] = {0.0, 1.0e-10, 5.0e-5, 1.0e-4, 1.0e-2, 0.25, 0.75, 0.99, 1.0 - 1.0e-9};
    for (double S : spins) {
        const double a1 = (3.0 * S) / (S + 1.0);
        check(std::abs(inv_brillouin_over_m(S, 0.0) - a1) < 1.0e-14,
              "inv_brillouin_over_m(S, 0) must equal exact 3S/(S+1)");
        const double q_lo = inv_brillouin_over_m(S, 1.0e-4 - 1.0e-10);
        const double q_hi = inv_brillouin_over_m(S, 1.0e-4 + 1.0e-10);
        check(std::abs(q_lo - q_hi) / q_lo < 1.0e-9,
              "inv_brillouin_over_m must be smooth across m = 1e-4 Taylor/Newton crossover");
        for (double m : ms) {
            const double q = inv_brillouin_over_m(S, m);
            check(std::isfinite(q) && q > 0.0, "inv_brillouin_over_m must be finite and positive");
            if (m >= 1.0e-4) {
                const double m_back = brillouin_value(S, m * q);
                check(std::abs(m_back - m) < 1.0e-13,
                      "B_S(m * inv_brillouin_over_m(S, m)) must invert to < 1e-13");
            }
        }
    }

    // Exact 1/m^2 cancellation at T == Tc with m == (0, 0, 0)
    const double gamma0 = 2.211e5;
    const double lambda = 0.05;
    double rx = 0.0, ry = 0.0, rz = 0.0;
    evaluate_llb_node_rhs(
        0.0, 0.0, 0.0,
        1.0e4, -2.0e4, 3.0e4,
        gamma0, lambda, 100.0, 100.0, 1.0e-12,
        true, false, 2.0e5, 1.0e-24, 1.0e-13, 0u, 0u, 0u,
        rx, ry, rz);
    const double alpha_par = lambda * (2.0 / 3.0);
    check(std::isfinite(rx) && std::isfinite(ry) && std::isfinite(rz),
          "LLB RHS at m=0, T=Tc must be strictly finite");
    check(std::abs(rx - gamma0 * alpha_par * 1.0e4) < 1.0e-9 &&
          std::abs(ry - gamma0 * alpha_par * (-2.0e4)) < 1.0e-9 &&
          std::abs(rz - gamma0 * alpha_par * 3.0e4) < 1.0e-9,
          "LLB RHS at m=0, T=Tc must reduce exactly to gamma0 * alpha_par * H_eff");

    // Low-T saturation wall check (T = 4 K, Tc = 261 K): H_parallel must be restoring for |m| > 1
    const double c_over = longitudinal_field_coeff(1.5, kCgtMuAt, 4.0, 261.0, 1.01);
    check(std::isfinite(c_over) && c_over < 0.0,
          "LLB longitudinal_field_coeff must be negative (restoring) for |m| > 1 at T = 4 K");
}

void test_llb_fail_closed_validation()
{
    const OwnedTetStrip strip = make_tet_strip(2, 1, 1, 40e-9, 10e-9, 10e-9);
    std::vector<double> m0(static_cast<size_t>(strip.n_nodes) * 3u, 0.0);
    for (uint32_t i = 0; i < strip.n_nodes; ++i) {
        m0[static_cast<size_t>(i) * 3u + 2u] = 0.5;
    }

    // 1. FP32 must fail closed
    {
        auto plan = make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_HEUN, 1.0e-14, "cpu");
        plan.precision = FULLMAG_FEM_PRECISION_SINGLE;
        const auto ext = make_llb_ext(100.0, 200.0);
        const auto v6 = wrap_plan_v6(plan, &ext);
        check(fullmag_fem_backend_create_v7(&v6, nullptr) == nullptr,
              "LLB with FP32 precision must fail closed");
    }

    // 2. Mutual exclusion with classical Brown thermal noise
    {
        auto plan = make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_HEUN, 1.0e-14, "cpu");
        plan.temperature = 100.0;
        const auto ext = make_llb_ext(100.0, 200.0);
        const auto v6 = wrap_plan_v6(plan, &ext);
        check(fullmag_fem_backend_create_v7(&v6, nullptr) == nullptr,
              "LLB combined with classical Brown temperature > 0 must fail closed");
    }

    // 3. Invalid Tc <= 0 in tc_field must fail closed
    {
        auto plan = make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_HEUN, 1.0e-14, "cpu");
        std::vector<double> bad_tc(strip.n_nodes, 200.0);
        bad_tc[0] = 0.0;
        const auto ext = make_llb_ext(100.0, 200.0, &bad_tc);
        const auto v6 = wrap_plan_v6(plan, &ext);
        check(fullmag_fem_backend_create_v7(&v6, nullptr) == nullptr,
              "LLB tc_field containing 0.0 must fail closed");
    }

    // 4. Direct spherical relaxation must fail closed when LLB is enabled
    {
        auto plan = make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_HEUN, 1.0e-14, "cpu");
        const auto ext = make_llb_ext(100.0, 200.0);
        const auto v6 = wrap_plan_v6(plan, &ext);
        BackendHandle h(fullmag_fem_backend_create_v7(&v6, nullptr), fullmag_fem_backend_destroy);
        check_handle(h.get(), "valid CPU LLB backend must create");
        fullmag_fem_step_stats stats{};
        check(fullmag_fem_backend_relax_step(
                  h.get(), FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &stats) != FULLMAG_FEM_OK,
              "direct spherical relaxation must fail closed when LLB is enabled");
    }
}

void test_wrinkle_tc_isotherm_crossing_cpu_and_gpu()
{
    // Strip along x in [-400, 400] nm with Tc(x) in [61, 261] K and an exact Tc = 100.0 K node.
    const OwnedTetStrip strip = make_tet_strip(16, 1, 1, 800e-9, 50e-9, 20e-9);
    const size_t n = strip.n_nodes;
    std::vector<double> tc_field(n, 61.0);
    std::vector<double> m0(n * 3u, 0.0);
    size_t exact_isotherm_node = n;
    size_t crest_node = n;
    size_t flank_node = n;

    for (size_t i = 0; i < n; ++i) {
        const double x = strip.nodes_xyz[i * 3u + 0u];
        const double y = strip.nodes_xyz[i * 3u + 1u];
        const double z = strip.nodes_xyz[i * 3u + 2u];
        double tc = 61.0 + 200.0 * std::exp(-0.5 * (x / 120.0e-9) * (x / 120.0e-9));
        if (std::abs(x + 200.0e-9) < 1.0e-12) {
            tc = 100.0; // Exact Curie isotherm crossing T_c == T == 100.0 K!
            if (y == 0.0 && z == 0.0) {
                exact_isotherm_node = i;
            }
        }
        if (std::abs(x) < 1.0e-12 && y == 0.0 && z == 0.0) {
            crest_node = i;
        }
        if (std::abs(x - 400.0e-9) < 1.0e-12 && y == 0.0 && z == 0.0) {
            flank_node = i;
        }
        tc_field[i] = tc;
        // Start with non-unit |m| = 0.50 tilted in (x, z) to test unprojected R^3 dynamics
        m0[i * 3u + 0u] = 0.15;
        m0[i * 3u + 1u] = 0.05;
        m0[i * 3u + 2u] = 0.48;
    }
    check(exact_isotherm_node < n && crest_node < n && flank_node < n,
          "wrinkle strip test must locate exact isotherm, crest, and flank nodes");

    // 1. Fixed-step Heun (450 steps of 2e-14 s = 9 ps; analytical flank decay tau_par = 2.69 ps ->
    //    0.50 * exp(-9/2.69) = 0.017 < 0.05) with exchange: crest converges to Brillouin m_e ~ 0.90!
    const double dt = 2.0e-14;
    const auto ext = make_llb_ext(100.0, 61.0, &tc_field, false, 0u, 0.10);
    auto cpu_plan = make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_HEUN, dt, "cpu", true);
    const auto cpu_v6 = wrap_plan_v6(cpu_plan, &ext);
    BackendHandle h_cpu(fullmag_fem_backend_create_v7(&cpu_v6, nullptr), fullmag_fem_backend_destroy);
    check_handle(h_cpu.get(), "CPU LLB wrinkle backend creation failed");

    fullmag_fem_step_stats s_cpu{};
    for (int step = 0; step < 450; ++step) {
        check(fullmag_fem_backend_step(h_cpu.get(), dt, &s_cpu) == FULLMAG_FEM_OK,
              "CPU LLB wrinkle Heun step failed");
    }
    std::vector<double> m_cpu(n * 3u);
    check(fullmag_fem_backend_copy_field_f64(
              h_cpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_cpu.data(), n * 3u) == FULLMAG_FEM_OK,
          "CPU copy M failed");

    auto node_norm = [](const std::vector<double> &m, size_t idx) {
        return std::sqrt(
            m[idx * 3u + 0u] * m[idx * 3u + 0u] +
            m[idx * 3u + 1u] * m[idx * 3u + 1u] +
            m[idx * 3u + 2u] * m[idx * 3u + 2u]);
    };
    for (size_t i = 0; i < n * 3u; ++i) {
        check(std::isfinite(m_cpu[i]), "CPU LLB wrinkle magnetization must be strictly finite");
    }
    const double m_crest_cpu = node_norm(m_cpu, crest_node);
    const double m_flank_cpu = node_norm(m_cpu, flank_node);
    const double m_iso_cpu = node_norm(m_cpu, exact_isotherm_node);
    check(m_crest_cpu > 0.80 && m_crest_cpu < 0.98,
          "LLB wrinkle crest (Tc=261 K at T=100 K) must converge to ferromagnetic Brillouin m_e > 0.80");
    check(m_flank_cpu < 0.05,
          "LLB wrinkle flank (Tc=61 K at T=100 K) must collapse toward paramagnetic |m| < 0.05");
    check(std::isfinite(m_iso_cpu) && m_iso_cpu < 0.50,
          "LLB exact Curie isotherm node (Tc == 100.0 K) must evolve smoothly without singularity");

    if (has_cuda_gpu()) {
        auto gpu_plan = make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_HEUN, dt, "cuda", true);
        const auto gpu_v6 = wrap_plan_v6(gpu_plan, &ext);
        BackendHandle h_gpu(
            fullmag_fem_backend_create_v7(&gpu_v6, nullptr), fullmag_fem_backend_destroy);
        check_handle(h_gpu.get(), "GPU LLB wrinkle backend creation failed");
        check(fullmag_fem_backend_set_gpu_execution_request_v1(
                  h_gpu.get(), FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
              "strict GPU request failed");

        fullmag_fem_step_stats s_gpu{};
        for (int step = 0; step < 450; ++step) {
            check(fullmag_fem_backend_step(h_gpu.get(), dt, &s_gpu) == FULLMAG_FEM_OK,
                  "GPU LLB wrinkle Heun step failed");
        }
        fullmag_fem_transfer_audit audit{};
        check(fullmag_fem_backend_get_transfer_audit(h_gpu.get(), &audit) == FULLMAG_FEM_OK,
              "GPU transfer audit read failed");
        check(audit.hot_loop_compute_h2d_bytes == 0u && audit.hot_loop_compute_d2h_bytes == 0u,
              "GPU LLB hot loop must perform zero host-device compute transfers");

        std::vector<double> m_gpu(n * 3u);
        check(fullmag_fem_backend_copy_field_f64(
                  h_gpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_gpu.data(), n * 3u) == FULLMAG_FEM_OK,
              "GPU copy M failed");

        double max_diff = 0.0;
        for (size_t i = 0; i < n * 3u; ++i) {
            max_diff = std::max(max_diff, std::abs(m_cpu[i] - m_gpu[i]));
        }
        check(max_diff < 1.0e-11, "LLB wrinkle Heun CPU/GPU FP64 parity must be < 1e-11");

        // 2. Adaptive RK23 on FEM CPU vs strict FEM GPU FP64
        fullmag_fem_adaptive_config_v2 adapt{};
        adapt.abi_version = FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION;
        adapt.struct_size = sizeof(adapt);
        adapt.base.atol = 1.0e-7;
        adapt.base.rtol = 1.0e-5;
        adapt.base.dt_initial = 2.0e-14;
        adapt.base.dt_min = 1.0e-17;
        adapt.base.dt_max = 1.0e-12;
        adapt.base.safety = 0.9;
        adapt.base.growth_limit = 2.0;
        adapt.base.shrink_limit = 0.2;
        adapt.base.max_reject = 50u;

        auto rk23_cpu_plan =
            make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_RK23_BS, 2.0e-14, "cpu", true);
        auto rk23_gpu_plan =
            make_llb_base_plan(strip, m0, FULLMAG_FEM_INTEGRATOR_RK23_BS, 2.0e-14, "cuda", true);
        const auto rk23_cpu_v6 = wrap_plan_v6(rk23_cpu_plan, &ext);
        const auto rk23_gpu_v6 = wrap_plan_v6(rk23_gpu_plan, &ext);
        BackendHandle h_rk_cpu(
            fullmag_fem_backend_create_v7(&rk23_cpu_v6, &adapt), fullmag_fem_backend_destroy);
        BackendHandle h_rk_gpu(
            fullmag_fem_backend_create_v7(&rk23_gpu_v6, &adapt), fullmag_fem_backend_destroy);
        check(h_rk_cpu != nullptr && h_rk_gpu != nullptr, "adaptive RK23 LLB creation failed");
        check(fullmag_fem_backend_set_gpu_execution_request_v1(
                  h_rk_gpu.get(), FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
              "strict GPU request failed for RK23");

        double t_cpu = 0.0, t_gpu = 0.0;
        double dt_c = 2.0e-14, dt_g = 2.0e-14;
        for (int step = 0; step < 15; ++step) {
            fullmag_fem_step_stats sc{}, sg{};
            check(fullmag_fem_backend_step(h_rk_cpu.get(), dt_c, &sc) == FULLMAG_FEM_OK,
                  "CPU adaptive RK23 LLB step failed");
            check(fullmag_fem_backend_step(h_rk_gpu.get(), dt_g, &sg) == FULLMAG_FEM_OK,
                  "GPU adaptive RK23 LLB step failed");
            t_cpu = sc.time_seconds;
            t_gpu = sg.time_seconds;
            dt_c = sc.dt_suggested;
            dt_g = sg.dt_suggested;
        }
        check(t_cpu > 0.0 && t_gpu > 0.0, "adaptive RK23 LLB must advance physical time");
        std::vector<double> mrk_cpu(n * 3u), mrk_gpu(n * 3u);
        check(fullmag_fem_backend_copy_field_f64(
                  h_rk_cpu.get(), FULLMAG_FEM_OBSERVABLE_M, mrk_cpu.data(), n * 3u) == FULLMAG_FEM_OK,
              "CPU RK23 copy M failed");
        check(fullmag_fem_backend_copy_field_f64(
                  h_rk_gpu.get(), FULLMAG_FEM_OBSERVABLE_M, mrk_gpu.data(), n * 3u) == FULLMAG_FEM_OK,
              "GPU RK23 copy M failed");
        for (size_t i = 0; i < n * 3u; ++i) {
            check(std::isfinite(mrk_cpu[i]) && std::isfinite(mrk_gpu[i]),
                  "adaptive RK23 LLB states must be finite");
        }
    }
}

void test_curie_weiss_and_low_t_4k_and_stochastic_fdt()
{
    const OwnedTetStrip strip = make_tet_strip(2, 1, 1, 40e-9, 20e-9, 10e-9);
    const size_t n = strip.n_nodes;

    // 1. Curie-Weiss paramagnetic susceptibility above Tc (T = 100 K, Tc = 61 K, m0 = (0,0,0)!)
    {
        std::vector<double> m_zero(n * 3u, 0.0);
        const double H_probe = 1.0e4; // A/m
        const double T_k = 100.0;
        const double Tc_k = 61.0;
        // Relaxation time constant tau = 1 / (gamma0 * alpha_par * |C_par|) = 2.69 ps.
        // Integrate 25.0 ps (~9.3 tau, exp(-9.3) ~ 9e-5 << 0.5% tolerance) with
        // dt = 5e-14 s (dt / tau = 0.0186, well inside Heun stability).
        const double dt = 5.0e-14;
        const auto ext = make_llb_ext(T_k, Tc_k, nullptr, false, 0u, 0.10);
        auto run_cw = [&](const char *dev) -> double {
            auto plan = make_llb_base_plan(strip, m_zero, FULLMAG_FEM_INTEGRATOR_HEUN, dt, dev, false);
            plan.has_external_field = 1;
            plan.external_field_am[0] = 0.0;
            plan.external_field_am[1] = 0.0;
            plan.external_field_am[2] = H_probe;
            const auto v6 = wrap_plan_v6(plan, &ext);
            BackendHandle h(fullmag_fem_backend_create_v7(&v6, nullptr), fullmag_fem_backend_destroy);
            check_handle(h.get(), "Curie-Weiss LLB backend creation failed");
            if (std::string(dev) == "cuda") {
                check(fullmag_fem_backend_set_gpu_execution_request_v1(
                          h.get(), FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
                      "strict GPU request failed");
            }
            fullmag_fem_step_stats stats{};
            for (int step = 0; step < 500; ++step) {
                check(fullmag_fem_backend_step(h.get(), dt, &stats) == FULLMAG_FEM_OK,
                      "Curie-Weiss LLB step failed");
            }
            return stats.mz;
        };
        const double mz_expected =
            (fullmag::fem::llb_math::kMu0 * kCgtMuAt * H_probe) /
            (fullmag::fem::llb_math::kBoltzmann * (T_k - Tc_k));
        const double mz_cpu = run_cw("cpu");
        check(std::abs(mz_cpu - mz_expected) / mz_expected < 0.005,
              "CPU LLB paramagnetic response must match exact Curie-Weiss chi_par within 0.5%");
        if (has_cuda_gpu()) {
            const double mz_gpu = run_cw("cuda");
            check(std::abs(mz_gpu - mz_expected) / mz_expected < 0.005,
                  "GPU LLB paramagnetic response must match exact Curie-Weiss chi_par within 0.5%");
            check(std::abs(mz_cpu - mz_gpu) < 1.0e-12,
                  "Curie-Weiss LLB CPU/GPU parity must be < 1e-12");
        }
    }

    // 2. Ultra-low T = 4 K stability (Tc = 261 K): |m| must stay cleanly near 1.0 (no blowup!)
    {
        std::vector<double> m_sat(n * 3u, 0.0);
        for (size_t i = 0; i < n; ++i) {
            m_sat[i * 3u + 2u] = 1.0;
        }
        const double dt = 1.0e-13;
        const auto ext = make_llb_ext(4.0, 261.0, nullptr, false, 0u, 0.02);
        auto run_4k = [&](const char *dev) -> double {
            auto plan = make_llb_base_plan(strip, m_sat, FULLMAG_FEM_INTEGRATOR_HEUN, dt, dev, true);
            const auto v6 = wrap_plan_v6(plan, &ext);
            BackendHandle h(fullmag_fem_backend_create_v7(&v6, nullptr), fullmag_fem_backend_destroy);
            check_handle(h.get(), "4 K LLB backend creation failed");
            if (std::string(dev) == "cuda") {
                check(fullmag_fem_backend_set_gpu_execution_request_v1(
                          h.get(), FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
                      "strict GPU request failed");
            }
            fullmag_fem_step_stats stats{};
            for (int step = 0; step < 100; ++step) {
                check(fullmag_fem_backend_step(h.get(), dt, &stats) == FULLMAG_FEM_OK,
                      "4 K LLB step failed");
            }
            std::vector<double> m_out(n * 3u);
            check(fullmag_fem_backend_copy_field_f64(
                      h.get(), FULLMAG_FEM_OBSERVABLE_M, m_out.data(), n * 3u) == FULLMAG_FEM_OK,
                  "4 K copy M failed");
            double max_norm = 0.0;
            double min_norm = 1e9;
            for (size_t i = 0; i < n; ++i) {
                const double nm = std::sqrt(
                    m_out[i * 3u + 0u] * m_out[i * 3u + 0u] +
                    m_out[i * 3u + 1u] * m_out[i * 3u + 1u] +
                    m_out[i * 3u + 2u] * m_out[i * 3u + 2u]);
                check(std::isfinite(nm), "4 K LLB norm must be finite");
                max_norm = std::max(max_norm, nm);
                min_norm = std::min(min_norm, nm);
            }
            check(min_norm > 0.99 && max_norm < 1.01,
                  "4 K LLB |m| must remain stably bounded in [0.99, 1.01]");
            return max_norm;
        };
        (void)run_4k("cpu");
        if (has_cuda_gpu()) {
            (void)run_4k("cuda");
        }
    }

    // 3. Evans FDT stochastic transverse + longitudinal thermal LLB: CPU vs GPU bit-tight parity
    {
        std::vector<double> m_init(n * 3u, 0.0);
        std::vector<double> tc_mix(n, 200.0);
        for (size_t i = 0; i < n; ++i) {
            m_init[i * 3u + 2u] = 0.7;
            // Half below Tc (both transverse + longitudinal FDT active), half above Tc (longitudinal only)
            tc_mix[i] = (i % 2u == 0u) ? 200.0 : 61.0;
        }
        const double dt = 1.0e-14;
        const auto ext = make_llb_ext(100.0, 200.0, &tc_mix, true, 424242ULL, 0.05);
        auto cpu_plan = make_llb_base_plan(strip, m_init, FULLMAG_FEM_INTEGRATOR_HEUN, dt, "cpu", true);
        const auto cpu_v6 = wrap_plan_v6(cpu_plan, &ext);
        BackendHandle h_cpu(fullmag_fem_backend_create_v7(&cpu_v6, nullptr), fullmag_fem_backend_destroy);
        check(h_cpu != nullptr, "CPU stochastic LLB creation failed");
        fullmag_fem_step_stats sc{};
        for (int step = 0; step < 10; ++step) {
            check(fullmag_fem_backend_step(h_cpu.get(), dt, &sc) == FULLMAG_FEM_OK,
                  "CPU stochastic LLB step failed");
        }
        std::vector<double> m_cpu(n * 3u);
        check(fullmag_fem_backend_copy_field_f64(
                  h_cpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_cpu.data(), n * 3u) == FULLMAG_FEM_OK,
              "CPU stochastic copy M failed");
        double transverse_disp = 0.0;
        for (size_t i = 0; i < n; ++i) {
            check(std::isfinite(m_cpu[i * 3u + 0u]) &&
                  std::isfinite(m_cpu[i * 3u + 1u]) &&
                  std::isfinite(m_cpu[i * 3u + 2u]),
                  "CPU stochastic LLB must remain strictly finite");
            transverse_disp = std::max(
                transverse_disp,
                std::hypot(m_cpu[i * 3u + 0u], m_cpu[i * 3u + 1u]));
        }
        check(transverse_disp > 1.0e-8,
              "Evans FDT stochastic LLB must generate non-zero thermal fluctuations");

        if (has_cuda_gpu()) {
            auto gpu_plan =
                make_llb_base_plan(strip, m_init, FULLMAG_FEM_INTEGRATOR_HEUN, dt, "cuda", true);
            const auto gpu_v6 = wrap_plan_v6(gpu_plan, &ext);
            BackendHandle h_gpu(
                fullmag_fem_backend_create_v7(&gpu_v6, nullptr), fullmag_fem_backend_destroy);
            check(h_gpu != nullptr, "GPU stochastic LLB creation failed");
            check(fullmag_fem_backend_set_gpu_execution_request_v1(
                      h_gpu.get(), FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
                  "strict GPU request failed");
            fullmag_fem_step_stats sg{};
            for (int step = 0; step < 10; ++step) {
                check(fullmag_fem_backend_step(h_gpu.get(), dt, &sg) == FULLMAG_FEM_OK,
                      "GPU stochastic LLB step failed");
            }
            std::vector<double> m_gpu(n * 3u);
            check(fullmag_fem_backend_copy_field_f64(
                      h_gpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_gpu.data(), n * 3u) == FULLMAG_FEM_OK,
                  "GPU stochastic copy M failed");
            double max_diff = 0.0;
            for (size_t i = 0; i < n * 3u; ++i) {
                max_diff = std::max(max_diff, std::abs(m_cpu[i] - m_gpu[i]));
            }
            check(max_diff < 1.0e-11,
                  "Evans FDT stochastic LLB CPU/GPU FP64 parity must be < 1e-11");
        }
    }
}

} // namespace

int main()
{
    test_brillouin_math_and_singularity_cancellation();
    test_llb_fail_closed_validation();
    test_wrinkle_tc_isotherm_crossing_cpu_and_gpu();
    test_curie_weiss_and_low_t_4k_and_stochastic_fdt();
    std::printf("PASS: fem_llb_cuda_contract\n");
    return 0;
}

#else

int main()
{
    std::printf("SKIP: fem_llb_cuda_contract (MFEM stack not enabled)\n");
    return 0;
}

#endif
