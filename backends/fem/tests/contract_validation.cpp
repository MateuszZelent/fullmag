/*
 * contract_validation.cpp — native FEM ABI contract smoke tests.
 *
 * Covers the early validation gates that must fire before the MFEM runtime
 * starts: availability lane separation, FEM magnetization order, and adaptive-RK
 * parameter sanity.
 */

#include "fullmag_fem.h"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <vector>

static void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

static fullmag_fem_plan_desc make_plan(const std::vector<double> &m0) {
    static const double nodes[] = {
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    static const uint32_t elements[] = {0, 1, 2, 3};
    static const uint32_t cell_types[] = {FULLMAG_FEM_CELL_TET4};
    static const uint32_t cell_offsets[] = {0, 4};
    static const uint64_t cell_ordinals[] = {0};
    static const uint32_t element_markers[] = {1};
    static const uint32_t boundary_faces[] = {0, 1, 2};
    static const uint32_t facet_types[] = {FULLMAG_FEM_FACET_TRI3};
    static const uint32_t facet_roles[] = {FULLMAG_FEM_FACET_ROLE_EXTERIOR};
    static const uint32_t facet_offsets[] = {0, 3};
    static const uint64_t facet_ordinals[] = {0};
    static const uint32_t boundary_markers[] = {1};

    fullmag_fem_plan_desc plan = {};
    plan.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    plan.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
    plan.mesh.nodes_xyz = nodes;
    plan.mesh.nodes_xyz_len = 12;
    plan.mesh.cell_types = cell_types;
    plan.mesh.cell_types_len = 1;
    plan.mesh.cell_offsets = cell_offsets;
    plan.mesh.cell_offsets_len = 2;
    plan.mesh.cell_nodes = elements;
    plan.mesh.cell_nodes_len = 4;
    plan.mesh.cell_global_ordinals = cell_ordinals;
    plan.mesh.cell_global_ordinals_len = 1;
    plan.mesh.cell_markers = element_markers;
    plan.mesh.cell_markers_len = 1;
    plan.mesh.facet_types = facet_types;
    plan.mesh.facet_types_len = 1;
    plan.mesh.facet_roles = facet_roles;
    plan.mesh.facet_roles_len = 1;
    plan.mesh.facet_offsets = facet_offsets;
    plan.mesh.facet_offsets_len = 2;
    plan.mesh.facet_nodes = boundary_faces;
    plan.mesh.facet_nodes_len = 3;
    plan.mesh.facet_global_ordinals = facet_ordinals;
    plan.mesh.facet_global_ordinals_len = 1;
    plan.mesh.facet_markers = boundary_markers;
    plan.mesh.facet_markers_len = 1;
    plan.material.saturation_magnetisation = 800e3;
    plan.material.exchange_stiffness = 13e-12;
    plan.material.damping = 0.1;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1;
    plan.hmax = 1.0;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK23_BS;
    plan.enable_exchange = 1;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = static_cast<uint64_t>(m0.size());
    plan.dt_seconds = 1e-13;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.gpu_device_index = -1;
    return plan;
}

static void check_create_diagnostic(const char *needle) {
    const char *error = fullmag_fem_backend_last_error(nullptr);
    if (error == nullptr || std::strstr(error, needle) == nullptr) {
        std::fprintf(stderr, "FAIL: expected '%s', got '%s'\n",
                     needle, error == nullptr ? "<no diagnostic>" : error);
        std::exit(1);
    }
}

static void expect_create_error(fullmag_fem_plan_desc &plan, const char *needle) {
    fullmag_fem_backend *handle = fullmag_fem_backend_create(&plan);
    check(handle == nullptr, "fullmag_fem_backend_create should reject invalid plan");
    check_create_diagnostic(needle);
}

static void expect_create_v3_error(
    const fullmag_fem_plan_desc_v2 &plan,
    const char *needle) {
    fullmag_fem_backend *handle = fullmag_fem_backend_create_v3(&plan, nullptr);
    check(handle == nullptr, "fullmag_fem_backend_create_v3 should reject invalid plan");
    check_create_diagnostic(needle);
}

int main() {
    fullmag_fem_availability_info availability = {};
    check(
        fullmag_fem_get_availability_info(&availability) == FULLMAG_FEM_OK,
        "fullmag_fem_get_availability_info failed");
    check(
        availability.available_any == availability.available,
        "available_any must mirror legacy available");
    check(
        availability.available_cpu == availability.native_fem_cpu_available,
        "available_cpu must mirror native_fem_cpu_available");
    check(
        availability.available_gpu == availability.native_fem_gpu_available,
        "available_gpu must mirror native_fem_gpu_available");
    if (availability.available_cpu != 0) {
        check(std::strlen(availability.reason_cpu) > 0, "available CPU lane must report reason_cpu");
    }
    if (availability.available_gpu == 0) {
        check(std::strlen(availability.reason_gpu) > 0, "unavailable GPU lane must report reason_gpu");
    }

    std::vector<double> m0 = {
        1.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
    };

    fullmag_fem_plan_desc plan = make_plan(m0);
    plan.fe_order = 3;
    expect_create_error(plan, "fe_order = 1 or 2");
    plan.fe_order = 2;
    plan.mfem_device_string = "cuda";
    expect_create_error(plan, "P2 magnetization requires explicit CPU");
    plan.mfem_device_string = "cpu";
    plan.use_consistent_mass = 1;
    expect_create_error(plan, "P2 magnetization requires lumped mass");
    plan.use_consistent_mass = 0;
    plan.has_interfacial_dmi = 1;
    expect_create_error(plan, "P2 magnetization supports only");

    fullmag_fem_adaptive_config adaptive = {};
    adaptive.atol = 1e-6;
    adaptive.rtol = 1e-3;
    adaptive.dt_initial = 1e-13;
    adaptive.dt_min = 1e-16;
    adaptive.dt_max = 1e-10;
    adaptive.growth_limit = 2.0;
    adaptive.shrink_limit = 0.2;
    adaptive.max_reject = 50;

    plan = make_plan(m0);
    plan.adaptive_config = &adaptive;
    for (double safety : {
             0.0,
             std::nextafter(1.0, std::numeric_limits<double>::infinity()),
             std::numeric_limits<double>::infinity(),
             std::numeric_limits<double>::quiet_NaN()}) {
        adaptive.safety = safety;
        expect_create_error(plan, "adaptive_config.safety must be finite and satisfy 0 < safety <= 1");
    }

    // The inclusive limit must reach the next invalid field before MFEM starts.
    adaptive.safety = 1.0;
    adaptive.max_reject = 0;
    expect_create_error(plan, "adaptive_config.max_reject must be > 0");

    fullmag_fem_plan_desc_v2 rotated_open = {};
    rotated_open.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    rotated_open.struct_size = sizeof(rotated_open);
    rotated_open.base.enable_exchange = 0;
    rotated_open.base.mesh.periodic_node_pairs_len = 0;
    rotated_open.has_rotated_interfacial_dmi = 1;
    rotated_open.rotated_interfacial_dmi_constant = 3.0e-3;
    expect_create_v3_error(
        rotated_open,
        "RotatedInterfacialDmi with open magnetic boundaries requires Exchange");

    fullmag_fem_plan_desc_v2 rotated_abi = {};
    rotated_abi.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    rotated_abi.struct_size = sizeof(rotated_abi);
    // Keep this fixture away from the independent open-boundary gate so each
    // case below exercises the rDMI ABI/composition validation itself.
    rotated_abi.base.enable_exchange = 1;
    rotated_abi.base.mesh.periodic_node_pairs_len = 0;

    rotated_abi.has_rotated_interfacial_dmi = 2;
    rotated_abi.rotated_interfacial_dmi_constant = 3.0e-3;
    expect_create_v3_error(
        rotated_abi,
        "fullmag_fem_backend_create_v3 rotated-interfacial DMI flag must be 0 or 1");

    rotated_abi.has_rotated_interfacial_dmi = 1;
    rotated_abi.rotated_interfacial_dmi_constant =
        std::numeric_limits<double>::quiet_NaN();
    expect_create_v3_error(
        rotated_abi,
        "fullmag_fem_backend_create_v3 rotated-interfacial DMI constant must be finite");

    rotated_abi.rotated_interfacial_dmi_constant =
        std::numeric_limits<double>::infinity();
    expect_create_v3_error(
        rotated_abi,
        "fullmag_fem_backend_create_v3 rotated-interfacial DMI constant must be finite");

    rotated_abi.has_rotated_interfacial_dmi = 0;
    rotated_abi.rotated_interfacial_dmi_constant =
        std::numeric_limits<double>::quiet_NaN();
    expect_create_v3_error(
        rotated_abi,
        "fullmag_fem_backend_create_v3 rotated-interfacial DMI constant must be finite");

    rotated_abi.has_rotated_interfacial_dmi = 1;
    rotated_abi.rotated_interfacial_dmi_constant = 3.0e-3;
    rotated_abi.base.has_interfacial_dmi = 1;
    expect_create_v3_error(
        rotated_abi,
        "fullmag_fem_backend_create_v3 rotated-interfacial DMI cannot be combined with interfacial or bulk DMI");

    rotated_abi.base.has_interfacial_dmi = 0;
    rotated_abi.base.has_bulk_dmi = 1;
    expect_create_v3_error(
        rotated_abi,
        "fullmag_fem_backend_create_v3 rotated-interfacial DMI cannot be combined with interfacial or bulk DMI");

    rotated_abi.base.has_bulk_dmi = 0;
    rotated_abi.base.mesh.periodic_node_pairs_len = 1;
    expect_create_v3_error(
        rotated_abi,
        "FEM RotatedInterfacialDmi with periodic node pairs is unsupported until the weak residual and mass projection are reduced over periodic node classes");

    // A zero coefficient retains the requested term but contributes no natural
    // boundary or periodic residual. Both signs of zero must reach the later
    // order validation without requiring Exchange or a periodic DMI operator.
    for (double d : {0.0, -0.0}) {
        fullmag_fem_plan_desc_v2 rotated_zero = {};
        rotated_zero.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
        rotated_zero.struct_size = sizeof(rotated_zero);
        rotated_zero.base = make_plan(m0);
        rotated_zero.base.fe_order = 3;
        rotated_zero.base.enable_exchange = 0;
        rotated_zero.has_rotated_interfacial_dmi = 1;
        rotated_zero.rotated_interfacial_dmi_constant = d;
        expect_create_v3_error(rotated_zero, "fe_order = 1 or 2");
        rotated_zero.base.mesh.periodic_node_pairs_len = 1;
        expect_create_v3_error(rotated_zero, "fe_order = 1 or 2");
    }

    std::puts("PASS: fem_contract_validation");
    return 0;
}
