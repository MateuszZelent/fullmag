/*
 * GPU zero-warm-transfer & zero-atomicAdd regression test for M2.1 FEM MTJ
 * interfaces (RKKY IEC, Exchange Bias, iPMA + device-resident BarrierVoltageView).
 *
 * Honors FULLMAG_REQUIRE_CUDA_TESTS=1 (never skips when set).
 */

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

namespace {

[[noreturn]] void fail(const char *msg)
{
    std::fprintf(stderr, "FAIL: %s\n", msg);
    std::exit(1);
}

void check(bool cond, const char *msg)
{
    if (!cond) {
        fail(msg);
    }
}

bool require_cuda_tests_env()
{
    const char *raw = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
    return raw != nullptr && std::strcmp(raw, "1") == 0;
}

template <typename T>
inline void init_mtj_prefix(T &record)
{
    record.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    record.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    record.prefix.struct_size = static_cast<uint32_t>(sizeof(T));
}

} // namespace

int main()
{
#if !FULLMAG_HAS_CUDA_RUNTIME || !FULLMAG_HAS_MFEM_STACK
    if (require_cuda_tests_env()) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 set but CUDA runtime or MFEM stack is disabled");
    }
    std::printf("SKIP: fem_mtj_gpu_zero_warm_transfer_test (CUDA or MFEM disabled)\n");
    return 77;
#else
    int device_count = 0;
    if (cudaGetDeviceCount(&device_count) != cudaSuccess || device_count <= 0) {
        if (require_cuda_tests_env()) {
            fail("FULLMAG_REQUIRE_CUDA_TESTS=1 set but no CUDA GPU device found");
        }
        std::printf("SKIP: fem_mtj_gpu_zero_warm_transfer_test (no CUDA device)\n");
        return 77;
    }

    // 12-node 3-cell prism6 stack (FL marker 1, Barrier marker 0, RL marker 2).
    const double nodes_xyz[36] = {
        0.0, 0.0, 0.0, 18e-9, 0.0, 0.0, 0.0, 14e-9, 0.0,
        0.0, 0.0, 2e-9, 16e-9, 0.0, 2e-9, 0.0, 12e-9, 2e-9,
        0.0, 0.0, 3e-9, 16e-9, 0.0, 3e-9, 0.0, 12e-9, 3e-9,
        0.0, 0.0, 6e-9, 15e-9, 0.0, 6e-9, 0.0, 11e-9, 6e-9,
    };
    const uint32_t cell_types[3] = {
        FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PRISM6};
    const uint32_t cell_offsets[4] = {0u, 6u, 12u, 18u};
    const uint32_t cell_nodes[18] = {
        0u, 1u, 2u, 3u, 4u, 5u,
        3u, 4u, 5u, 6u, 7u, 8u,
        6u, 7u, 8u, 9u, 10u, 11u,
    };
    const uint64_t cell_globals[3] = {0u, 1u, 2u};
    const uint32_t cell_markers[3] = {1u, 0u, 2u};
    const double ms_node[12] = {
        1.1e6, 1.1e6, 1.1e6, 1.1e6, 1.1e6, 1.1e6,
        1.3e6, 1.3e6, 1.3e6, 1.3e6, 1.3e6, 1.3e6,
    };
    const double a_node[12] = {
        16e-12, 16e-12, 16e-12, 16e-12, 16e-12, 16e-12,
        20e-12, 20e-12, 20e-12, 20e-12, 20e-12, 20e-12,
    };

    const uint32_t minus_tri[3] = {3u, 4u, 5u};
    const uint32_t plus_tri[3] = {6u, 7u, 8u};
    const uint32_t eb_tri[3] = {9u, 10u, 11u};
    const uint32_t facet_types[13] = {
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_QUAD4, FULLMAG_FEM_FACET_QUAD4, FULLMAG_FEM_FACET_QUAD4,
        FULLMAG_FEM_FACET_QUAD4, FULLMAG_FEM_FACET_QUAD4, FULLMAG_FEM_FACET_QUAD4,
        FULLMAG_FEM_FACET_QUAD4, FULLMAG_FEM_FACET_QUAD4, FULLMAG_FEM_FACET_QUAD4,
    };
    const uint32_t facet_roles[13] = {
        FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
        FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    };
    const uint32_t facet_offsets[14] = {
        0u, 3u, 6u, 9u, 12u,
        16u, 20u, 24u, 28u, 32u, 36u, 40u, 44u, 48u,
    };
    const uint32_t facet_nodes[48] = {
        3u, 4u, 5u,
        6u, 7u, 8u,
        9u, 10u, 11u,
        0u, 2u, 1u,
        0u, 1u, 4u, 3u,
        1u, 2u, 5u, 4u,
        2u, 0u, 3u, 5u,
        3u, 4u, 7u, 6u,
        4u, 5u, 8u, 7u,
        5u, 3u, 6u, 8u,
        6u, 7u, 10u, 9u,
        7u, 8u, 11u, 10u,
        8u, 6u, 9u, 11u,
    };
    const uint64_t facet_globals[13] = {0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u, 12u};
    const uint32_t facet_markers[13] = {10u, 11u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u, 12u};

    fullmag_fem_mesh_desc mesh{};
    mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
    mesh.nodes_xyz = nodes_xyz;
    mesh.nodes_xyz_len = 36u;
    mesh.cell_types = cell_types;
    mesh.cell_types_len = 3u;
    mesh.cell_offsets = cell_offsets;
    mesh.cell_offsets_len = 4u;
    mesh.cell_nodes = cell_nodes;
    mesh.cell_nodes_len = 18u;
    mesh.cell_global_ordinals = cell_globals;
    mesh.cell_global_ordinals_len = 3u;
    mesh.cell_markers = cell_markers;
    mesh.cell_markers_len = 3u;
    mesh.facet_types = facet_types;
    mesh.facet_types_len = 13u;
    mesh.facet_roles = facet_roles;
    mesh.facet_roles_len = 13u;
    mesh.facet_offsets = facet_offsets;
    mesh.facet_offsets_len = 14u;
    mesh.facet_nodes = facet_nodes;
    mesh.facet_nodes_len = 48u;
    mesh.facet_global_ordinals = facet_globals;
    mesh.facet_global_ordinals_len = 13u;
    mesh.facet_markers = facet_markers;
    mesh.facet_markers_len = 13u;

    std::vector<double> m0(36u, 0.0);
    for (size_t i = 0; i < 6u; ++i) {
        m0[i * 3u + 0u] = 0.8;
        m0[i * 3u + 1u] = 0.6;
    }
    for (size_t i = 6u; i < 12u; ++i) {
        m0[i * 3u + 0u] = -0.8;
        m0[i * 3u + 2u] = 0.6;
    }

    fullmag_fem_plan_desc plan{};
    plan.mesh = mesh;
    plan.material = {1.1e6, 16e-12, 0.05, 2.211e5};
    plan.fe_order = 1u;
    plan.hmax = 18e-9;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK4;
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.demag_solver = {
        FULLMAG_FEM_LINEAR_SOLVER_CG, FULLMAG_FEM_PRECONDITIONER_NONE, 1e-8, 0, 0.0, 200, 0};
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.dt_seconds = 1.0e-13;
    plan.ms_field = ms_node;
    plan.ms_field_len = 12u;
    plan.a_field = a_node;
    plan.a_field_len = 12u;
    plan.use_consistent_mass = 0;
    plan.eager_initial_effective_field = 1;
    plan.gpu_device_index = 0;
    plan.mfem_device_string = "cuda";
    plan.gpu_demag_mode = FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON;

    const uint32_t v2_body_markers[2] = {1u, 2u};
    const uint64_t v2_body_node_offsets[3] = {0u, 6u, 12u};
    const uint32_t v2_body_node_indices[12] = {
        0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 8u, 9u, 10u, 11u};
    const uint32_t v2_pair_a[1] = {0u};
    const uint32_t v2_pair_b[1] = {1u};
    const double v2_pair_gap[1] = {1.0e-9};
    const uint32_t v2_pair_state[1] = {FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED};
    fullmag_fem_mixed_body_certificate_v2 cert_v2{};
    cert_v2.abi_version = FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION;
    cert_v2.struct_size = sizeof(fullmag_fem_mixed_body_certificate_v2);
    cert_v2.body_count = 2u;
    cert_v2.body_markers = v2_body_markers;
    cert_v2.body_node_offsets = v2_body_node_offsets;
    cert_v2.body_node_offsets_len = 3u;
    cert_v2.body_node_indices = v2_body_node_indices;
    cert_v2.body_node_index_count = 12u;
    cert_v2.pair_count = 1u;
    cert_v2.pair_body_a = v2_pair_a;
    cert_v2.pair_body_b = v2_pair_b;
    cert_v2.pair_min_gap_m = v2_pair_gap;
    cert_v2.pair_contact_state = v2_pair_state;

    fullmag_fem_plan_desc_v2 plan_v2{};
    plan_v2.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    plan_v2.struct_size = sizeof(fullmag_fem_plan_desc_v2);
    plan_v2.base = plan;

    fullmag_fem_plan_desc_v3 plan_v3{};
    plan_v3.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    plan_v3.struct_size = sizeof(fullmag_fem_plan_desc_v3);
    plan_v3.base = plan_v2;
    plan_v3.mixed_body_certificate_v2 = &cert_v2;

    fullmag_fem_plan_desc_v4 plan_v4{};
    plan_v4.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    plan_v4.struct_size = sizeof(fullmag_fem_plan_desc_v4);
    plan_v4.base = plan_v3;
    plan_v4.poisson_boundary_marker = 12u;
    plan_v4.reserved = 0u;

    fullmag_fem_backend *gpu = fullmag_fem_backend_create_v5(&plan_v4, nullptr);
    if (gpu == nullptr) {
        std::fprintf(
            stderr,
            "fullmag_fem_backend_create_v5(&plan_v4) error: %s\n",
            fullmag_fem_backend_last_error(nullptr));
    }
    check(gpu != nullptr, "GPU backend create");
    check(
        fullmag_fem_backend_set_gpu_execution_request_v1(
            gpu, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
        "set STRICT_DEVICE");

    // Allocate one M2.2-owned device voltage buffer directly on device.
    double *d_delta_phi = nullptr;
    const double h_delta_phi = 0.65;
    check(cudaMalloc(&d_delta_phi, sizeof(double)) == cudaSuccess, "cudaMalloc d_delta_phi");
    check(
        cudaMemcpy(d_delta_phi, &h_delta_phi, sizeof(double), cudaMemcpyHostToDevice) ==
            cudaSuccess,
        "cudaMemcpy d_delta_phi");

    fullmag_fem_mtj_barrier_voltage_view_v1 dev_view{};
    init_mtj_prefix(dev_view);
    dev_view.device_delta_phi_per_facet = d_delta_phi;
    dev_view.facet_count = 1u;
    dev_view.revision = 1u;

    fullmag_fem_mtj_interlayer_coupling_desc_v1 iec{};
    init_mtj_prefix(iec);
    iec.j1_j_per_m2 = -1.1e-3;
    iec.j2_j_per_m2 = -0.25e-3;
    iec.pair_count = 1u;
    iec.minus_nodes = minus_tri;
    iec.minus_nodes_len = 3u;
    iec.plus_nodes = plus_tri;
    iec.plus_nodes_len = 3u;

    fullmag_fem_mtj_exchange_bias_desc_v1 eb{};
    init_mtj_prefix(eb);
    eb.af_model = FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL;
    eb.j_eb_j_per_m2 = 0.6e-3;
    eb.k_rot_j_per_m2 = 0.1e-3;
    eb.direction[0] = 1.0;
    eb.facet_count = 1u;
    eb.facet_nodes = eb_tri;
    eb.facet_nodes_len = 3u;

    fullmag_fem_mtj_interfacial_anisotropy_desc_v1 ipma{};
    init_mtj_prefix(ipma);
    ipma.ks0_j_per_m2 = 1.0e-3;
    ipma.xi_vcma_j_per_vm = 50.0e-15;
    ipma.barrier_thickness_m = 1.0e-9;
    ipma.normal[2] = 1.0;
    ipma.facet_count = 1u;
    ipma.facet_nodes = minus_tri;
    ipma.facet_nodes_len = 3u;

    const double facet_area = 0.5 * 16e-9 * 12e-9;
    fullmag_fem_mixed_body_interface_v3_desc iface_v3{};
    init_mtj_prefix(iface_v3);
    iface_v3.pairing_kind = FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR;
    iface_v3.minus_body_index = 0u;
    iface_v3.plus_body_index = 1u;
    iface_v3.minus_facet_marker = 10u;
    iface_v3.plus_facet_marker = 11u;
    iface_v3.unit_normal[2] = 1.0;
    iface_v3.facet_count = 1u;
    iface_v3.minus_facet_nodes = minus_tri;
    iface_v3.minus_facet_nodes_len = 3u;
    iface_v3.plus_facet_nodes = plus_tri;
    iface_v3.plus_facet_nodes_len = 3u;
    iface_v3.facet_areas_m2 = &facet_area;
    iface_v3.facet_areas_m2_len = 1u;
    iface_v3.total_area_m2 = facet_area;

    const uint32_t v3_basis[2] = {
        FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1,
        FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1};
    const uint32_t v3_spacer_kind[1] = {FULLMAG_FEM_SPACER_KIND_INSULATING};
    const uint32_t v3_spacer_lower[1] = {0u};
    const uint32_t v3_spacer_upper[1] = {1u};
    const uint64_t v3_spacer_offsets[2] = {0u, 1u};
    const uint32_t v3_spacer_indices[1] = {1u};
    const uint32_t v3_pair_state[1] = {FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED};
    const uint64_t v3_pair_shared[1] = {0u};
    const uint32_t v3_pair_spacer_idx[1] = {0u};
    const uint32_t v3_pair_iface_idx[1] = {0u};
    fullmag_fem_mixed_body_certificate_v3 cert_v3{};
    init_mtj_prefix(cert_v3);
    cert_v3.body_count = 2u;
    cert_v3.body_markers = v2_body_markers;
    cert_v3.body_material_basis = v3_basis;
    cert_v3.body_node_offsets = v2_body_node_offsets;
    cert_v3.body_node_offsets_len = 3u;
    cert_v3.body_node_indices = v2_body_node_indices;
    cert_v3.body_node_index_count = 12u;
    cert_v3.spacer_count = 1u;
    cert_v3.spacer_kind = v3_spacer_kind;
    cert_v3.spacer_lower_body_index = v3_spacer_lower;
    cert_v3.spacer_upper_body_index = v3_spacer_upper;
    cert_v3.spacer_element_offsets = v3_spacer_offsets;
    cert_v3.spacer_element_offsets_len = 2u;
    cert_v3.spacer_element_indices = v3_spacer_indices;
    cert_v3.spacer_element_index_count = 1u;
    cert_v3.pair_count = 1u;
    cert_v3.pair_body_a = v2_pair_a;
    cert_v3.pair_body_b = v2_pair_b;
    cert_v3.pair_min_gap_m = v2_pair_gap;
    cert_v3.pair_contact_state = v3_pair_state;
    cert_v3.pair_shared_node_count = v3_pair_shared;
    cert_v3.pair_spacer_index = v3_pair_spacer_idx;
    cert_v3.pair_interface_index = v3_pair_iface_idx;
    cert_v3.interface_count = 1u;
    cert_v3.interfaces = &iface_v3;
    cert_v3.scaled_jacobian_p05 = 1.0;

    fullmag_fem_mtj_interfaces_config_v1 cfg{};
    init_mtj_prefix(cfg);
    cfg.iec_count = 1u;
    cfg.iec_terms = &iec;
    cfg.eb_count = 1u;
    cfg.eb_terms = &eb;
    cfg.ipma_count = 1u;
    cfg.ipma_terms = &ipma;
    cfg.mixed_certificate_v3 = &cert_v3;
    cfg.barrier_voltage_view = &dev_view;
    cfg.refresh_effective_fields = 1;

    const int cfg_rc = fullmag_fem_mtj_configure_interfaces_v1(gpu, &cfg);
    if (cfg_rc != FULLMAG_FEM_OK) {
        std::fprintf(stderr, "fullmag_fem_mtj_configure_interfaces_v1 error: %s\n",
                     fullmag_fem_backend_last_error(gpu));
    }
    check(cfg_rc == FULLMAG_FEM_OK, "GPU configure MTJ");

    fullmag_fem_mtj_interfaces_state_v1 state_before_reject{};
    init_mtj_prefix(state_before_reject);
    check(
        fullmag_fem_mtj_query_interfaces_state_v1(gpu, &state_before_reject) == FULLMAG_FEM_OK,
        "query GPU MTJ state before invalid voltage");

    // Negative check: host-only BarrierVoltageView without device buffer must fail closed on GPU
    // and roll back atomically without clobbering the active device-resident view.
    fullmag_fem_mtj_barrier_voltage_view_v1 host_only_view{};
    init_mtj_prefix(host_only_view);
    host_only_view.host_delta_phi_per_facet = &h_delta_phi;
    host_only_view.facet_count = 1u;
    host_only_view.revision = 2u;
    check(
        fullmag_fem_mtj_set_barrier_voltage_view_v1(gpu, &host_only_view) != FULLMAG_FEM_OK,
        "GPU must refuse host-only dynamic BarrierVoltageView (no warm H2D transfer)");

    fullmag_fem_mtj_interfaces_state_v1 state_after_reject{};
    init_mtj_prefix(state_after_reject);
    check(
        fullmag_fem_mtj_compute_effective_fields_v1(gpu) == FULLMAG_FEM_OK,
        "compute fields after rejected GPU voltage update");
    check(
        fullmag_fem_mtj_query_interfaces_state_v1(gpu, &state_after_reject) == FULLMAG_FEM_OK,
        "query GPU MTJ state after invalid voltage rollback");
    check(
        std::abs(state_after_reject.ipma_energy_j - state_before_reject.ipma_energy_j) <=
            1.0e-30 + 1.0e-14 * std::abs(state_before_reject.ipma_energy_j),
        "rejected BarrierVoltageView must preserve prior GPU IPMA energy");
    check(
        std::abs(state_after_reject.max_ipma_field_apm - state_before_reject.max_ipma_field_apm) <=
            1.0e-18 + 1.0e-14 * std::abs(state_before_reject.max_ipma_field_apm),
        "rejected BarrierVoltageView must preserve prior GPU IPMA field");

    // Restore device-resident view.
    check(fullmag_fem_mtj_set_barrier_voltage_view_v1(gpu, &dev_view) == FULLMAG_FEM_OK, "restore dev_view");

    // Map both IEC coefficients per quadrature point before the warm loop.
    const double map_j1[6] = {-0.4e-3, -1.8e-3, -2.1e-3, -0.9e-3, -2.6e-3, -1.1e-3};
    const double map_j2[6] = {0.1e-3, -0.7e-3, 0.3e-3, -0.8e-3, 0.2e-3, -0.4e-3};
    check(fullmag_fem_mtj_configure_interfaces_v2(gpu, &cfg, 6u, map_j1, map_j2) == FULLMAG_FEM_OK,
          "configure GPU mapped IEC before warm steps");

    // Snapshot TransferAudit baseline AFTER setup.
    fullmag_fem_transfer_audit before_audit{};
    check(fullmag_fem_backend_get_transfer_audit(gpu, &before_audit) == FULLMAG_FEM_OK, "get before_audit");

    constexpr uint64_t kRkSteps = 50u;
    constexpr uint64_t kAttemptControlPacketBytes = 48u;
    for (uint64_t step = 0u; step < kRkSteps; ++step) {
        fullmag_fem_step_stats stats{};
        const int rc = fullmag_fem_backend_step(gpu, 1.0e-13, &stats);
        if (rc != FULLMAG_FEM_OK) {
            std::fprintf(
                stderr,
                "GPU RK4 step %llu failed (rc=%d): %s\n",
                static_cast<unsigned long long>(step),
                rc,
                fullmag_fem_backend_last_error(gpu));
        }
        check(rc == FULLMAG_FEM_OK, "GPU RK4 step");
    }

    fullmag_fem_transfer_audit after_rk{};
    check(fullmag_fem_backend_get_transfer_audit(gpu, &after_rk) == FULLMAG_FEM_OK, "get after_rk");
    check(
        after_rk.hot_loop_compute_h2d_bytes == before_audit.hot_loop_compute_h2d_bytes,
        "zero warm H2D compute bytes during 50 GPU RK4 steps");
    check(
        after_rk.hot_loop_compute_d2h_bytes == before_audit.hot_loop_compute_d2h_bytes,
        "zero warm D2H compute bytes during 50 GPU RK4 steps");
    check(
        after_rk.hot_loop_compute_host_sync_count == before_audit.hot_loop_compute_host_sync_count,
        "zero warm compute host syncs during 50 GPU RK4 steps");

    const uint64_t hot_ctrl_syncs =
        after_rk.hot_loop_control_scalar_host_sync_count -
        before_audit.hot_loop_control_scalar_host_sync_count;
    const uint64_t hot_ctrl_bytes =
        after_rk.hot_loop_control_scalar_d2h_bytes -
        before_audit.hot_loop_control_scalar_d2h_bytes;
    const uint64_t total_host_reads = after_rk.host_read_count - before_audit.host_read_count;
    if (hot_ctrl_syncs != kRkSteps) {
        std::fprintf(
            stderr,
            "hot_loop_control_scalar_host_sync_count delta=%llu expected=%llu\n",
            static_cast<unsigned long long>(hot_ctrl_syncs),
            static_cast<unsigned long long>(kRkSteps));
    }
    check(
        hot_ctrl_syncs == kRkSteps,
        "zero extra MTJ control-scalar syncs during 50 GPU RK4 steps");
    if (hot_ctrl_bytes != kRkSteps * kAttemptControlPacketBytes) {
        std::fprintf(
            stderr,
            "hot_loop_control_scalar_d2h_bytes delta=%llu expected=%llu\n",
            static_cast<unsigned long long>(hot_ctrl_bytes),
            static_cast<unsigned long long>(kRkSteps * kAttemptControlPacketBytes));
    }
    check(
        hot_ctrl_bytes == kRkSteps * kAttemptControlPacketBytes,
        "zero extra MTJ control-scalar D2H bytes during 50 GPU RK4 steps");
    if (total_host_reads != 2u * kRkSteps) {
        std::fprintf(
            stderr,
            "host_read_count delta=%llu expected=%llu\n",
            static_cast<unsigned long long>(total_host_reads),
            static_cast<unsigned long long>(2u * kRkSteps));
    }
    check(
        total_host_reads == 2u * kRkSteps,
        "exact attempt-packet + final-stats read count (zero extra MTJ query_state reads)");

    fullmag_fem_gpu_execution_receipt_v1 receipt{};
    receipt.abi_version = FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1;
    receipt.struct_size = sizeof(fullmag_fem_gpu_execution_receipt_v1);
    check(fullmag_fem_backend_gpu_execution_receipt_v1(gpu, &receipt) == FULLMAG_FEM_OK, "gpu receipt");
    check(
        receipt.execution_class == FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT,
        "GPU MTJ execution class must remain DEVICE_RESIDENT");

    // Also run GPU PG-BB relaxation steps and verify zero warm compute transfers.
    for (int r = 0; r < 5; ++r) {
        fullmag_fem_step_stats rstats{};
        check(
            fullmag_fem_backend_relax_step(gpu, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &rstats) ==
                FULLMAG_FEM_OK,
            "GPU PG-BB step");
    }
    fullmag_fem_transfer_audit after_pgbb{};
    check(fullmag_fem_backend_get_transfer_audit(gpu, &after_pgbb) == FULLMAG_FEM_OK, "get after_pgbb");
    check(
        after_pgbb.hot_loop_compute_h2d_bytes == after_rk.hot_loop_compute_h2d_bytes,
        "zero warm H2D compute bytes during GPU PG-BB steps");
    check(
        after_pgbb.hot_loop_compute_d2h_bytes == after_rk.hot_loop_compute_d2h_bytes,
        "zero warm D2H compute bytes during GPU PG-BB steps");
    check(
        after_pgbb.hot_loop_compute_host_sync_count == after_rk.hot_loop_compute_host_sync_count,
        "zero warm compute host syncs during GPU PG-BB steps");

    cudaFree(d_delta_phi);
    fullmag_fem_backend_destroy(gpu);
    std::printf("PASS: fem_mtj_gpu_zero_warm_transfer_test\n");
    return 0;
#endif
}
