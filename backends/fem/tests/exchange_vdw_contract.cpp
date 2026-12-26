/*
 * exchange_vdw_contract.cpp - Contract tests for:
 *   1. C-API v6/v7 ABI layout & fail-closed validation (fullmag_fem_plan_desc_v6)
 *   2. Curvilinear vdW anisotropic exchange tensor A(r) = A_par (I - n n^T) + A_perp (n n^T)
 *      (symmetry, PSD, nullspace, central-FD variational gradient, 45-degree tilted ridge
 *       interlayer vs in-plane stiffness ratio, CPU/GPU FP64 parity with identical CSR sparsity)
 *   3. Zero-Ms paramagnetic subdomain masking (Ms >= 0 with allow_zero_ms=1):
 *      exact H_eff = 0, dm/dt = 0, zero NaN/Inf across exchange + anisotropy + DMI + Zeeman +
 *      Heun step + PGBB relaxation on both FEM CPU and FEM GPU FP64.
 */

#include "fullmag_fem.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>
#include <vector>

#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/interactions/exchange_field.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include "fem_common.hpp"
#include <mfem.hpp>
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

namespace {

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

struct OwnedTetBox {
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

OwnedTetBox make_tet_box(int nx, int ny, int nz, double lx, double ly, double lz)
{
    OwnedTetBox box{};
    const auto vid = [nx, ny](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>((iz * (ny + 1) + iy) * (nx + 1) + ix);
    };
    box.n_nodes = static_cast<uint32_t>((nx + 1) * (ny + 1) * (nz + 1));
    box.nodes_xyz.resize(static_cast<size_t>(box.n_nodes) * 3u);
    for (int iz = 0; iz <= nz; ++iz) {
        for (int iy = 0; iy <= ny; ++iy) {
            for (int ix = 0; ix <= nx; ++ix) {
                const size_t base = static_cast<size_t>(vid(ix, iy, iz)) * 3u;
                box.nodes_xyz[base + 0u] = lx * static_cast<double>(ix) / static_cast<double>(nx);
                box.nodes_xyz[base + 1u] = ly * static_cast<double>(iy) / static_cast<double>(ny);
                box.nodes_xyz[base + 2u] = lz * static_cast<double>(iz) / static_cast<double>(nz);
            }
        }
    }
    box.cell_offsets.push_back(0u);
    box.facet_offsets.push_back(0u);
    uint64_t ord = 0u;
    uint64_t ford = 0u;
    auto push_facet = [&](uint32_t a, uint32_t b, uint32_t c) {
        box.facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        box.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        box.facet_nodes.push_back(a);
        box.facet_nodes.push_back(b);
        box.facet_nodes.push_back(c);
        box.facet_offsets.push_back(static_cast<uint32_t>(box.facet_nodes.size()));
        box.facet_global_ordinals.push_back(ford++);
        box.facet_markers.push_back(99u);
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
                    box.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
                    box.cell_markers.push_back(1u);
                    box.cell_global_ordinals.push_back(ord++);
                    for (uint32_t v : tet) {
                        box.cell_nodes.push_back(v);
                    }
                    box.cell_offsets.push_back(static_cast<uint32_t>(box.cell_nodes.size()));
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
    return box;
}

fullmag_fem_plan_desc make_base_plan(
    const OwnedTetBox &box,
    const std::vector<double> &m0,
    const char *device_str)
{
    fullmag_fem_plan_desc plan{};
    plan.mesh = box.to_desc();
    plan.material.saturation_magnetisation = 2.0e5;
    plan.material.exchange_stiffness = 2.0e-12;
    plan.material.damping = 0.05;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1u;
    plan.hmax = 5.0e-9;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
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
    plan.dt_seconds = 1.0e-13;
    plan.gpu_device_index = -1;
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
    v6.base.reserved = 0u;
    v6.base.base.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    v6.base.base.struct_size = sizeof(fullmag_fem_plan_desc_v4);
    v6.base.base.poisson_boundary_marker = 0u;
    v6.base.base.reserved = 0u;
    v6.base.base.base.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    v6.base.base.base.struct_size = sizeof(fullmag_fem_plan_desc_v3);
    v6.base.base.base.base.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    v6.base.base.base.base.struct_size = sizeof(fullmag_fem_plan_desc_v2);
    v6.base.base.base.base.base = base;
    return v6;
}

bool has_cuda_gpu()
{
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
    int count = 0;
    return cudaGetDeviceCount(&count) == cudaSuccess && count > 0;
#else
    return false;
#endif
}

void test_abi_and_fail_closed_validation()
{
    check(sizeof(fullmag_fem_vdw_thermo_llb_ext_v1) == 200u,
          "fullmag_fem_vdw_thermo_llb_ext_v1 must be exactly 200 bytes");
    check(sizeof(fullmag_fem_plan_desc_v6) == 1736u,
          "fullmag_fem_plan_desc_v6 must be exactly 1736 bytes");

    const OwnedTetBox box = make_tet_box(2, 2, 2, 20e-9, 20e-9, 20e-9);
    std::vector<double> m0(static_cast<size_t>(box.n_nodes) * 3u, 0.0);
    for (uint32_t i = 0; i < box.n_nodes; ++i) {
        m0[static_cast<size_t>(i) * 3u + 2u] = 1.0;
    }

    // 1. Null plan fails closed
    check(fullmag_fem_backend_create_v7(nullptr, nullptr) == nullptr,
          "create_v7(nullptr) must fail closed");

    // 2. Bad ext ABI version / reserved0 != 0 / negative A_perp fails closed
    {
        fullmag_fem_vdw_thermo_llb_ext_v1 bad_ext{};
        bad_ext.abi_version = 99u;
        bad_ext.struct_size = sizeof(bad_ext);
        const auto plan = make_base_plan(box, m0, "cpu");
        const auto v6 = wrap_plan_v6(plan, &bad_ext);
        check(fullmag_fem_backend_create_v7(&v6, nullptr) == nullptr,
              "invalid ext abi_version must fail closed");
    }
    {
        fullmag_fem_vdw_thermo_llb_ext_v1 bad_ext{};
        bad_ext.abi_version = FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION;
        bad_ext.struct_size = sizeof(bad_ext);
        bad_ext.reserved0 = 1u;
        const auto plan = make_base_plan(box, m0, "cpu");
        const auto v6 = wrap_plan_v6(plan, &bad_ext);
        check(fullmag_fem_backend_create_v7(&v6, nullptr) == nullptr,
              "non-zero reserved0 must fail closed");
    }
    {
        fullmag_fem_vdw_thermo_llb_ext_v1 bad_ext{};
        bad_ext.abi_version = FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION;
        bad_ext.struct_size = sizeof(bad_ext);
        bad_ext.has_exchange_stiffness_perp = 1;
        bad_ext.exchange_stiffness_perp = -1.0e-12;
        const auto plan = make_base_plan(box, m0, "cpu");
        const auto v6 = wrap_plan_v6(plan, &bad_ext);
        check(fullmag_fem_backend_create_v7(&v6, nullptr) == nullptr,
              "negative exchange_stiffness_perp must fail closed");
    }

    // 3. Zero Ms rejected when allow_zero_ms == 0; negative Ms rejected even when allow_zero_ms == 1
    {
        std::vector<double> ms_zero(box.n_nodes, 2.0e5);
        ms_zero[0] = 0.0;
        auto plan = make_base_plan(box, m0, "cpu");
        plan.ms_field = ms_zero.data();
        plan.ms_field_len = static_cast<uint64_t>(ms_zero.size());
        fullmag_fem_vdw_thermo_llb_ext_v1 ext{};
        ext.abi_version = FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION;
        ext.struct_size = sizeof(ext);
        ext.allow_zero_ms = 0;
        const auto v6 = wrap_plan_v6(plan, &ext);
        check(fullmag_fem_backend_create_v7(&v6, nullptr) == nullptr,
              "Ms == 0 must fail closed when allow_zero_ms == 0");

        std::vector<double> ms_neg(box.n_nodes, 2.0e5);
        ms_neg[0] = -10.0;
        plan.ms_field = ms_neg.data();
        ext.allow_zero_ms = 1;
        const auto v6_neg = wrap_plan_v6(plan, &ext);
        check(fullmag_fem_backend_create_v7(&v6_neg, nullptr) == nullptr,
              "negative Ms must fail closed even when allow_zero_ms == 1");
    }
}

void test_vdw_anisotropic_exchange_tensor_and_45deg_ridge()
{
    // 1. Isotropic limit (A_perp == A_par) must match scalar exchange to machine precision.
    const OwnedTetBox box = make_tet_box(4, 4, 4, 40e-9, 40e-9, 40e-9);
    const size_t n = box.n_nodes;
    std::vector<double> m_wave(n * 3u, 0.0);
    std::vector<double> delta_m(n * 3u, 0.0);
    for (size_t i = 0; i < n; ++i) {
        const double x = box.nodes_xyz[i * 3u + 0u];
        const double y = box.nodes_xyz[i * 3u + 1u];
        const double z = box.nodes_xyz[i * 3u + 2u];
        const double mx = std::sin(0.8e8 * x + 0.3) * std::cos(0.5e8 * y);
        const double my = std::cos(0.7e8 * y - 0.2) * std::cos(0.6e8 * z);
        const double mz = 0.65 + 0.25 * std::sin(0.9e8 * (x + z));
        const double mn = std::sqrt(mx * mx + my * my + mz * mz);
        m_wave[i * 3u + 0u] = mx / mn;
        m_wave[i * 3u + 1u] = my / mn;
        m_wave[i * 3u + 2u] = mz / mn;

        delta_m[i * 3u + 0u] = std::cos(1.3e8 * x + 0.2 * static_cast<double>(i));
        delta_m[i * 3u + 1u] = std::sin(1.1e8 * y - 0.3 * static_cast<double>(i));
        delta_m[i * 3u + 2u] = std::cos(0.9e8 * z + 0.5 * static_cast<double>(i));
    }

    auto make_ctx_exchange = [&](bool enable_vdw,
                                 double a_par,
                                 double a_perp,
                                 std::array<double, 3> normal,
                                 std::vector<double> &out_h,
                                 double &out_e,
                                 std::vector<double> *out_volumes = nullptr,
                                 const std::vector<double> *m_override = nullptr) {
        fullmag::fem::Context ctx{};
        ctx.mesh.n_nodes = box.n_nodes;
        ctx.mesh.n_elements = static_cast<uint32_t>(box.cell_types.size());
        ctx.mesh.nodes_xyz = box.nodes_xyz;
        ctx.mesh.cell_types = box.cell_types;
        ctx.mesh.cell_offsets = box.cell_offsets;
        ctx.mesh.cell_nodes = box.cell_nodes;
        ctx.mesh.cell_global_ordinals = box.cell_global_ordinals;
        ctx.mesh.cell_markers = box.cell_markers;
        ctx.mesh.magnetic_element_mask.assign(ctx.mesh.n_elements, 1u);
        ctx.mesh.magnetic_node_mask.assign(ctx.mesh.n_nodes, 1u);
        ctx.base_plan.fe_order = 1u;
        ctx.exchange.enabled = true;
        ctx.material_fields.material.saturation_magnetisation = 2.0e5;
        ctx.material_fields.material.exchange_stiffness = a_par;
        ctx.material_fields.material.damping = 0.05;
        ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
        if (enable_vdw) {
            ctx.material_fields.has_exchange_stiffness_perp = true;
            ctx.material_fields.exchange_stiffness_perp = a_perp;
            ctx.material_fields.has_exchange_normal = true;
            const double norm = std::sqrt(
                normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]);
            ctx.material_fields.exchange_normal = {
                normal[0] / norm, normal[1] / norm, normal[2] / norm};
        }
        ctx.state.m_xyz = (m_override != nullptr) ? *m_override : m_wave;
        ctx.mfem_device.device_string_override = "cpu";
        std::string error;
        check(fullmag::fem::initialize_material_runtime(ctx, error), error.c_str());
        check(fullmag::fem::context_initialize_mfem(ctx, error), error.c_str());

        // Verify K_A symmetry and zero row sums directly on assembled SpMat.
        auto *ex_form = ctx.exchange.mfem.exchange_form;
        check(ex_form != nullptr, "exchange_form must be initialized");
        const auto &K = ex_form->SpMat();
        mfem::Vector ones(K.Height());
        ones = 1.0;
        mfem::Vector k_ones(K.Height());
        K.Mult(ones, k_ones);
        check(k_ones.Normlinf() <= 1.0e-22, "vdW exchange K_A must have exact zero row sums");

        check(fullmag::fem::compute_exchange_for_magnetization(
                  ctx, ctx.state.m_xyz, out_h, nullptr, &out_e, false, error),
              error.c_str());
        if (out_volumes != nullptr) {
            *out_volumes = ctx.integration_weights.mfem_lumped_mass;
        }
        fullmag::fem::context_destroy_mfem(ctx);
    };

    const double a_par = 2.0e-12;
    const double a_perp = 0.2e-12; // 10:1 vdW anisotropy ratio
    const double inv_sqrt2 = 0.70710678118654752440;
    const std::array<double, 3> n45{inv_sqrt2, 0.0, inv_sqrt2};
    const std::array<double, 3> t45{inv_sqrt2, 0.0, -inv_sqrt2};

    std::vector<double> h_iso, h_vdw_iso;
    double e_iso = 0.0, e_vdw_iso = 0.0;
    make_ctx_exchange(false, a_par, a_par, n45, h_iso, e_iso);
    make_ctx_exchange(true, a_par, a_par, n45, h_vdw_iso, e_vdw_iso);
    double max_iso_diff = 0.0;
    double max_iso_mag = 0.0;
    for (size_t i = 0; i < h_iso.size(); ++i) {
        max_iso_diff = std::max(max_iso_diff, std::abs(h_iso[i] - h_vdw_iso[i]));
        max_iso_mag = std::max(max_iso_mag, std::abs(h_iso[i]));
    }
    check(max_iso_mag > 0.0, "isotropic exchange field must be non-zero");
    check(max_iso_diff / max_iso_mag < 1.0e-13,
          "vdW tensor with A_perp == A_par must reproduce isotropic exchange field");
    check(std::abs(e_iso - e_vdw_iso) <= 1.0e-13 * std::abs(e_iso),
          "vdW tensor with A_perp == A_par must reproduce isotropic exchange energy");

    // 2. Central-FD variational gradient check on 45-degree tilted anisotropic tensor
    std::vector<double> h_aniso, volumes;
    double e_aniso = 0.0;
    make_ctx_exchange(true, a_par, a_perp, n45, h_aniso, e_aniso, &volumes);
    check(e_aniso > 0.0, "anisotropic vdW exchange energy must be strictly positive (PSD)");

    const double eps = 1.0e-3;
    std::vector<double> m_plus(n * 3u), m_minus(n * 3u), h_tmp;
    for (size_t i = 0; i < n * 3u; ++i) {
        m_plus[i] = m_wave[i] + eps * delta_m[i];
        m_minus[i] = m_wave[i] - eps * delta_m[i];
    }
    double e_plus = 0.0, e_minus = 0.0;
    make_ctx_exchange(true, a_par, a_perp, n45, h_tmp, e_plus, nullptr, &m_plus);
    make_ctx_exchange(true, a_par, a_perp, n45, h_tmp, e_minus, nullptr, &m_minus);
    const double fd_deriv = (e_plus - e_minus) / (2.0 * eps);
    double field_deriv = 0.0;
    for (size_t i = 0; i < n; ++i) {
        const double h_dot_dm =
            h_aniso[i * 3u + 0u] * delta_m[i * 3u + 0u] +
            h_aniso[i * 3u + 1u] * delta_m[i * 3u + 1u] +
            h_aniso[i * 3u + 2u] * delta_m[i * 3u + 2u];
        field_deriv += -fullmag::fem::kMu0 * 2.0e5 * volumes[i] * h_dot_dm;
    }
    const double rel_grad = std::abs(fd_deriv - field_deriv) / std::max(1.0e-30, std::abs(fd_deriv));
    check(rel_grad < 1.0e-12,
          "vdW anisotropic exchange directional derivative must match H_ex = -dE/dm");

    // 3a. Exact P1 linear gradient along n45 vs t45: zero interpolation error,
    //     so K_A must recover A_perp * (1/L)^2 * V and A_par * (1/L)^2 * V to < 1e-13!
    const double volume_total = 40e-9 * 40e-9 * 40e-9;
    const double inv_l = 1.0 / 40e-9;
    std::vector<double> m_lin_n(n * 3u, 0.0), m_lin_t(n * 3u, 0.0);
    for (size_t i = 0; i < n; ++i) {
        const double x = box.nodes_xyz[i * 3u + 0u];
        const double z = box.nodes_xyz[i * 3u + 2u];
        m_lin_n[i * 3u + 0u] = (n45[0] * x + n45[2] * z) * inv_l;
        m_lin_t[i * 3u + 0u] = (t45[0] * x + t45[2] * z) * inv_l;
    }
    double e_lin_n = 0.0, e_lin_t = 0.0;
    make_ctx_exchange(true, a_par, a_perp, n45, h_tmp, e_lin_n, nullptr, &m_lin_n);
    make_ctx_exchange(true, a_par, a_perp, n45, h_tmp, e_lin_t, nullptr, &m_lin_t);
    const double e_lin_n_exact = a_perp * inv_l * inv_l * volume_total;
    const double e_lin_t_exact = a_par * inv_l * inv_l * volume_total;
    check(std::abs(e_lin_n - e_lin_n_exact) / e_lin_n_exact < 1.0e-13,
          "45-degree tilted linear interlayer gradient must recover exact A_perp/L^2 * V to < 1e-13");
    check(std::abs(e_lin_t - e_lin_t_exact) / e_lin_t_exact < 1.0e-13,
          "45-degree tilted linear in-plane gradient must recover exact A_par/L^2 * V to < 1e-13");

    // 3b. Smooth unit-vector 45-degree tilted spin wave: interlayer wave along n45 recovers A_perp,
    //     in-plane wave along t45 recovers A_par (~10x ratio, well below P1 leakage threshold).
    const double k_wave = 0.2 / 40e-9;
    std::vector<double> m_along_n(n * 3u), m_along_t(n * 3u);
    for (size_t i = 0; i < n; ++i) {
        const double x = box.nodes_xyz[i * 3u + 0u];
        const double z = box.nodes_xyz[i * 3u + 2u];
        const double xi_n = n45[0] * x + n45[2] * z;
        const double xi_t = t45[0] * x + t45[2] * z;
        m_along_n[i * 3u + 0u] = std::cos(k_wave * xi_n);
        m_along_n[i * 3u + 1u] = std::sin(k_wave * xi_n);
        m_along_n[i * 3u + 2u] = 0.0;
        m_along_t[i * 3u + 0u] = std::cos(k_wave * xi_t);
        m_along_t[i * 3u + 1u] = std::sin(k_wave * xi_t);
        m_along_t[i * 3u + 2u] = 0.0;
    }
    double e_along_n = 0.0, e_along_t = 0.0;
    make_ctx_exchange(true, a_par, a_perp, n45, h_tmp, e_along_n, nullptr, &m_along_n);
    make_ctx_exchange(true, a_par, a_perp, n45, h_tmp, e_along_t, nullptr, &m_along_t);
    const double e_n_analytic = a_perp * k_wave * k_wave * volume_total;
    const double e_t_analytic = a_par * k_wave * k_wave * volume_total;
    check(std::abs(e_along_n - e_n_analytic) / e_n_analytic < 0.005,
          "45-degree tilted interlayer spin wave energy must recover A_perp * k^2 * V");
    check(std::abs(e_along_t - e_t_analytic) / e_t_analytic < 0.005,
          "45-degree tilted in-plane spin wave energy must recover A_par * k^2 * V");
    check(std::abs((e_along_t / e_along_n) - (a_par / a_perp)) / (a_par / a_perp) < 0.005,
          "45-degree tilted ridge energy ratio must recover A_par / A_perp = 10");

    // 4. Spatially varying A_par(r), A_perp(r), n_hat(r): CPU vs strict GPU FP64 parity via v7 ABI.
    if (has_cuda_gpu()) {
        std::vector<double> a_par_field(n), a_perp_field(n), nx(n), ny(n), nz(n);
        for (size_t i = 0; i < n; ++i) {
            const double x = box.nodes_xyz[i * 3u + 0u];
            const double y = box.nodes_xyz[i * 3u + 1u];
            a_par_field[i] = 1.5e-12 * (1.0 + 0.5 * (x / 40e-9));
            a_perp_field[i] = 0.15e-12 * (1.0 + 0.8 * (y / 40e-9));
            const double vx = 0.4 * std::sin(3.14159265358979323846 * x / 40e-9);
            const double vy = -0.3 * std::cos(3.14159265358979323846 * y / 40e-9);
            const double vz = 0.9;
            const double vn = std::sqrt(vx * vx + vy * vy + vz * vz);
            nx[i] = vx / vn;
            ny[i] = vy / vn;
            nz[i] = vz / vn;
        }
        fullmag_fem_vdw_thermo_llb_ext_v1 ext{};
        ext.abi_version = FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION;
        ext.struct_size = sizeof(ext);
        ext.has_exchange_stiffness_perp = 1;
        ext.exchange_stiffness_perp = 0.15e-12;
        ext.a_perp_field = a_perp_field.data();
        ext.a_perp_field_len = static_cast<uint64_t>(n);
        ext.exchange_normal_x_field = nx.data();
        ext.exchange_normal_x_field_len = static_cast<uint64_t>(n);
        ext.exchange_normal_y_field = ny.data();
        ext.exchange_normal_y_field_len = static_cast<uint64_t>(n);
        ext.exchange_normal_z_field = nz.data();
        ext.exchange_normal_z_field_len = static_cast<uint64_t>(n);

        auto cpu_plan = make_base_plan(box, m_wave, "cpu");
        cpu_plan.a_field = a_par_field.data();
        cpu_plan.a_field_len = static_cast<uint64_t>(n);
        auto gpu_plan = cpu_plan;
        gpu_plan.mfem_device_string = "cuda";
        gpu_plan.gpu_device_index = 0;

        const auto cpu_v6 = wrap_plan_v6(cpu_plan, &ext);
        const auto gpu_v6 = wrap_plan_v6(gpu_plan, &ext);
        BackendHandle h_cpu(fullmag_fem_backend_create_v7(&cpu_v6, nullptr), fullmag_fem_backend_destroy);
        BackendHandle h_gpu(fullmag_fem_backend_create_v7(&gpu_v6, nullptr), fullmag_fem_backend_destroy);
        check_handle(h_cpu.get(), "CPU v7 vdW exchange backend creation failed");
        check_handle(h_gpu.get(), "GPU v7 vdW exchange backend creation failed");
        check(fullmag_fem_backend_set_gpu_execution_request_v1(
                  h_gpu.get(), FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
              "strict GPU request failed");

        fullmag_fem_step_stats s_cpu{}, s_gpu{};
        for (int step = 0; step < 5; ++step) {
            check(fullmag_fem_backend_step(h_cpu.get(), 1.0e-13, &s_cpu) == FULLMAG_FEM_OK,
                  "CPU vdW exchange step failed");
            check(fullmag_fem_backend_step(h_gpu.get(), 1.0e-13, &s_gpu) == FULLMAG_FEM_OK,
                  "GPU vdW exchange step failed");
        }
        std::vector<double> m_cpu_out(n * 3u), m_gpu_out(n * 3u);
        check(fullmag_fem_backend_copy_field_f64(
                  h_cpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_cpu_out.data(), n * 3u) == FULLMAG_FEM_OK,
              "CPU copy M failed");
        check(fullmag_fem_backend_copy_field_f64(
                  h_gpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_gpu_out.data(), n * 3u) == FULLMAG_FEM_OK,
              "GPU copy M failed");

        double max_m_diff = 0.0;
        for (size_t i = 0; i < n * 3u; ++i) {
            max_m_diff = std::max(max_m_diff, std::abs(m_cpu_out[i] - m_gpu_out[i]));
        }
        check(max_m_diff < 1.0e-12, "vdW anisotropic exchange CPU/GPU FP64 parity must be < 1e-12");
        check(std::abs(s_cpu.exchange_energy_joules - s_gpu.exchange_energy_joules) <=
                  1.0e-12 * std::max(1.0e-30, std::abs(s_cpu.exchange_energy_joules)),
              "vdW anisotropic exchange CPU/GPU energy parity must be < 1e-12");
    }
}

void test_zero_ms_paramagnetic_masking_cpu_and_gpu()
{
    const OwnedTetBox box = make_tet_box(4, 2, 2, 40e-9, 20e-9, 10e-9);
    const size_t n = box.n_nodes;
    std::vector<double> ms_field(n, 2.0e5);
    std::vector<double> ku_field(n, 2.0e4);
    std::vector<double> dind_field(n, 0.5e-3);
    std::vector<double> m0(n * 3u, 0.0);
    size_t zero_ms_count = 0u;
    for (size_t i = 0; i < n; ++i) {
        const double x = box.nodes_xyz[i * 3u + 0u];
        if (x < 20e-9) {
            ms_field[i] = 0.0; // paramagnetic subdomain
            // Deliberately test m = (0, 0, 0) on half of zero-Ms nodes and (0, 0, 1) on the other half
            m0[i * 3u + 2u] = (zero_ms_count % 2u == 0u) ? 0.0 : 1.0;
            ++zero_ms_count;
        } else {
            const double angle = 0.3 + 0.4 * ((x - 20e-9) / 20e-9);
            m0[i * 3u + 0u] = std::sin(angle);
            m0[i * 3u + 1u] = 0.0;
            m0[i * 3u + 2u] = std::cos(angle);
        }
    }
    check(zero_ms_count > 0u && zero_ms_count < n, "test mesh must have both Ms==0 and Ms>0 nodes");

    fullmag_fem_vdw_thermo_llb_ext_v1 ext{};
    ext.abi_version = FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION;
    ext.struct_size = sizeof(ext);
    ext.has_exchange_stiffness_perp = 1;
    ext.exchange_stiffness_perp = 0.2e-12;
    ext.has_exchange_normal = 1;
    ext.exchange_normal[0] = 0.0;
    ext.exchange_normal[1] = 0.0;
    ext.exchange_normal[2] = 1.0;
    ext.allow_zero_ms = 1;

    auto configure_plan = [&](const char *device_str) {
        auto plan = make_base_plan(box, m0, device_str);
        plan.ms_field = ms_field.data();
        plan.ms_field_len = static_cast<uint64_t>(n);
        plan.has_uniaxial_anisotropy = 1;
        plan.uniaxial_anisotropy_constant = 2.0e4;
        plan.ku_field = ku_field.data();
        plan.ku_field_len = static_cast<uint64_t>(n);
        plan.anisotropy_axis[0] = 0.0;
        plan.anisotropy_axis[1] = 0.0;
        plan.anisotropy_axis[2] = 1.0;
        plan.has_interfacial_dmi = 1;
        plan.dmi_constant = 0.5e-3;
        plan.dind_field = dind_field.data();
        plan.dind_field_len = static_cast<uint64_t>(n);
        plan.dmi_interface_normal[0] = 0.0;
        plan.dmi_interface_normal[1] = 0.0;
        plan.dmi_interface_normal[2] = 1.0;
        plan.has_external_field = 1;
        plan.external_field_am[0] = 5.0e4;
        plan.external_field_am[1] = -2.0e4;
        plan.external_field_am[2] = 3.0e4;
        if (std::string(device_str) == "cuda") {
            plan.gpu_device_index = 0;
        }
        return plan;
    };

    const auto cpu_plan = configure_plan("cpu");
    const auto cpu_v6 = wrap_plan_v6(cpu_plan, &ext);
    BackendHandle h_cpu(fullmag_fem_backend_create_v7(&cpu_v6, nullptr), fullmag_fem_backend_destroy);
    check_handle(h_cpu.get(), "CPU zero-Ms backend creation failed");

    fullmag_fem_step_stats s_cpu{};
    for (int step = 0; step < 4; ++step) {
        check(fullmag_fem_backend_step(h_cpu.get(), 1.0e-13, &s_cpu) == FULLMAG_FEM_OK,
              "CPU zero-Ms Heun step failed");
    }
    std::vector<double> m_cpu(n * 3u), h_eff_cpu(n * 3u);
    check(fullmag_fem_backend_copy_field_f64(
              h_cpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_cpu.data(), n * 3u) == FULLMAG_FEM_OK,
          "CPU copy M failed");
    check(fullmag_fem_backend_copy_field_f64(
              h_cpu.get(), FULLMAG_FEM_OBSERVABLE_H_EFF, h_eff_cpu.data(), n * 3u) == FULLMAG_FEM_OK,
          "CPU copy H_eff failed");

    check(std::isfinite(s_cpu.total_energy_joules) && std::isfinite(s_cpu.max_rhs_amplitude),
          "CPU zero-Ms step stats must be finite");
    double fm_motion = 0.0;
    for (size_t i = 0; i < n; ++i) {
        for (int c = 0; c < 3; ++c) {
            const size_t idx = i * 3u + static_cast<size_t>(c);
            check(std::isfinite(m_cpu[idx]) && std::isfinite(h_eff_cpu[idx]),
                  "CPU zero-Ms fields must contain zero NaN/Inf");
        }
        if (ms_field[i] == 0.0) {
            for (int c = 0; c < 3; ++c) {
                const size_t idx = i * 3u + static_cast<size_t>(c);
                check(h_eff_cpu[idx] == 0.0, "CPU Ms==0 node must have exact H_eff == 0");
                check(m_cpu[idx] == m0[idx], "CPU Ms==0 node must have exact dm/dt == 0");
            }
        } else {
            for (int c = 0; c < 3; ++c) {
                const size_t idx = i * 3u + static_cast<size_t>(c);
                fm_motion = std::max(fm_motion, std::abs(m_cpu[idx] - m0[idx]));
            }
        }
    }
    check(fm_motion > 1.0e-6, "CPU Ms>0 ferromagnetic nodes must evolve dynamically");

    // Also verify PGBB relaxation on CPU with Ms==0 subdomain succeeds without NaN/Inf
    {
        auto relax_plan = configure_plan("cpu");
        relax_plan.precession_enabled = 0;
        const auto relax_v6 = wrap_plan_v6(relax_plan, &ext);
        BackendHandle h_relax(
            fullmag_fem_backend_create_v7(&relax_v6, nullptr), fullmag_fem_backend_destroy);
        check(h_relax != nullptr, "CPU zero-Ms relaxation backend creation failed");
        fullmag_fem_step_stats r_stats{};
        check(fullmag_fem_backend_relax_step(
                  h_relax.get(), FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &r_stats) == FULLMAG_FEM_OK,
              "CPU zero-Ms PGBB relaxation step failed");
        check(std::isfinite(r_stats.total_energy_joules), "CPU zero-Ms PGBB energy must be finite");
    }

    if (has_cuda_gpu()) {
        const auto gpu_plan = configure_plan("cuda");
        const auto gpu_v6 = wrap_plan_v6(gpu_plan, &ext);
        BackendHandle h_gpu(fullmag_fem_backend_create_v7(&gpu_v6, nullptr), fullmag_fem_backend_destroy);
        check_handle(h_gpu.get(), "GPU zero-Ms backend creation failed");
        check(fullmag_fem_backend_set_gpu_execution_request_v1(
                  h_gpu.get(), FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
              "strict GPU request failed");

        fullmag_fem_step_stats s_gpu{};
        for (int step = 0; step < 4; ++step) {
            check(fullmag_fem_backend_step(h_gpu.get(), 1.0e-13, &s_gpu) == FULLMAG_FEM_OK,
                  "GPU zero-Ms Heun step failed");
        }
        std::vector<double> m_gpu(n * 3u), h_eff_gpu(n * 3u);
        check(fullmag_fem_backend_copy_field_f64(
                  h_gpu.get(), FULLMAG_FEM_OBSERVABLE_M, m_gpu.data(), n * 3u) == FULLMAG_FEM_OK,
              "GPU copy M failed");
        check(fullmag_fem_backend_copy_field_f64(
                  h_gpu.get(), FULLMAG_FEM_OBSERVABLE_H_EFF, h_eff_gpu.data(), n * 3u) == FULLMAG_FEM_OK,
              "GPU copy H_eff failed");

        double max_m_diff = 0.0;
        for (size_t i = 0; i < n; ++i) {
            if (ms_field[i] == 0.0) {
                for (int c = 0; c < 3; ++c) {
                    const size_t idx = i * 3u + static_cast<size_t>(c);
                    check(h_eff_gpu[idx] == 0.0, "GPU Ms==0 node must have exact H_eff == 0");
                    check(m_gpu[idx] == m0[idx], "GPU Ms==0 node must have exact dm/dt == 0");
                }
            }
            for (int c = 0; c < 3; ++c) {
                const size_t idx = i * 3u + static_cast<size_t>(c);
                check(std::isfinite(m_gpu[idx]) && std::isfinite(h_eff_gpu[idx]),
                      "GPU zero-Ms fields must contain zero NaN/Inf");
                max_m_diff = std::max(max_m_diff, std::abs(m_cpu[idx] - m_gpu[idx]));
            }
        }
        check(max_m_diff < 1.0e-12, "zero-Ms masking CPU/GPU FP64 parity must be < 1e-12");

        // GPU PGBB relaxation with Ms == 0 subdomain
        auto gpu_relax_plan = configure_plan("cuda");
        gpu_relax_plan.precession_enabled = 0;
        const auto gpu_relax_v6 = wrap_plan_v6(gpu_relax_plan, &ext);
        BackendHandle h_gpu_relax(
            fullmag_fem_backend_create_v7(&gpu_relax_v6, nullptr), fullmag_fem_backend_destroy);
        check(h_gpu_relax != nullptr, "GPU zero-Ms relaxation backend creation failed");
        fullmag_fem_step_stats gr_stats{};
        check(fullmag_fem_backend_relax_step(
                  h_gpu_relax.get(), FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &gr_stats) == FULLMAG_FEM_OK,
              "GPU zero-Ms PGBB relaxation step failed");
        check(std::isfinite(gr_stats.total_energy_joules), "GPU zero-Ms PGBB energy must be finite");
    }
}

} // namespace

int main()
{
    test_abi_and_fail_closed_validation();
    test_vdw_anisotropic_exchange_tensor_and_45deg_ridge();
    test_zero_ms_paramagnetic_masking_cpu_and_gpu();
    std::printf("PASS: fem_exchange_vdw_contract\n");
    return 0;
}

#else

int main()
{
    std::printf("SKIP: fem_exchange_vdw_contract (MFEM stack not enabled)\n");
    return 0;
}

#endif
