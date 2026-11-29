#include "fullmag_fem.h"

#include <algorithm>
#include <cstring>
#include <cmath>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <limits>
#include <sstream>
#include <stdexcept>

namespace {

void require(bool condition, const char *message)
{
    if (!condition) {
        throw std::runtime_error(message);
    }
}

std::string read_text_file(const std::filesystem::path &path)
{
    std::ifstream input(path);
    if (!input) {
        throw std::runtime_error("unable to read " + path.string());
    }
    std::ostringstream contents;
    contents << input.rdbuf();
    return contents.str();
}

std::filesystem::path fem_source_root()
{
    const std::filesystem::path this_file(__FILE__);
    if (this_file.is_absolute()) {
        return this_file.parent_path().parent_path();
    }
    return std::filesystem::current_path() / this_file.parent_path().parent_path();
}

fullmag_fem_steady_transport_request_v1 base_request()
{
    fullmag_fem_steady_transport_request_v1 request{};
    request.abi_version = FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION;
    request.struct_size = sizeof(request);
    request.execution_lane = FULLMAG_FEM_STEADY_TRANSPORT_CPU_DOUBLE;
    request.interface_model = FULLMAG_FEM_STEADY_TRANSPORT_TRANSPARENT_CONFORMING_H1;
    request.charge_gauge = FULLMAG_FEM_STEADY_TRANSPORT_BOUNDARY_REFERENCE;
    request.constitutive_version = "transport_constitutive.one_way.fullmag.v1";
    request.operator_version = "fem_charge_spin_conforming_h1_p1.transparent.v1";
    request.physical_residual_version = "transport_balance_integrated_l2.v1";
    return request;
}

fullmag_fem_steady_transport_result_v1 base_result()
{
    fullmag_fem_steady_transport_result_v1 result{};
    result.abi_version = FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION;
    result.struct_size = sizeof(result);
    return result;
}

void wrong_abi_version_fails_before_mesh_import()
{
    auto request = base_request();
    auto result = base_result();
    request.abi_version += 1;
    const int status = fullmag_fem_solve_steady_transport_v1(&request, &result);
    require(status == FULLMAG_FEM_ERR_INVALID, "wrong transport ABI version was accepted");
    require(std::strstr(result.error_message, "abi_version") != nullptr,
        "wrong-version diagnostic is not stable");
}

void gpu_fails_closed_before_mesh_import()
{
    auto request = base_request();
    auto result = base_result();
    request.execution_lane = FULLMAG_FEM_STEADY_TRANSPORT_GPU_DOUBLE;
    const int status = fullmag_fem_solve_steady_transport_v1(&request, &result);
    require(status == FULLMAG_FEM_ERR_UNAVAILABLE, "GPU transport silently fell back to CPU");
    require(std::strstr(result.error_message, "GPU") != nullptr,
        "GPU rejection diagnostic is missing");
}

void mixing_fails_closed_before_mesh_import()
{
    auto request = base_request();
    auto result = base_result();
    request.interface_model = FULLMAG_FEM_STEADY_TRANSPORT_MIXING_BROKEN_H1;
    const int status = fullmag_fem_solve_steady_transport_v1(&request, &result);
    require(status == FULLMAG_FEM_ERR_UNAVAILABLE,
        "mixing transport silently used conforming H1");
    require(std::strstr(result.error_message, "broken-H1") != nullptr,
        "mixing rejection diagnostic is missing");
}

void rt0_extension_requires_explicit_closure_before_mesh_import()
{
    auto request = fullmag_fem_steady_transport_rt0_request_v1{};
    request.abi_version = FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_VERSION;
    request.struct_size = sizeof(request);
    request.closure_kind = FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_CLOSED_GEOMETRY;
    request.base = base_request();
    auto result = fullmag_fem_steady_transport_rt0_result_v1{};
    result.abi_version = FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_VERSION;
    result.struct_size = sizeof(result);

    const int status = fullmag_fem_solve_steady_transport_rt0_v1(&request, &result);
    require(status == FULLMAG_FEM_ERR_INVALID,
        "RT0 extension accepted a missing closure descriptor");
    require(std::strstr(result.error_message, "closure") != nullptr,
        "RT0 missing-closure diagnostic is not stable");
}

void solved_current_oersted_public_boundary_exposes_append_only_rt0()
{
    const auto root = fem_source_root();
    const auto repo = root.parent_path().parent_path();
    const auto header = read_text_file(repo / "native" / "include" / "fullmag_fem.h");
    const auto runner = read_text_file(
        repo / "crates" / "fullmag-runner" / "src" / "native_fem" / "steady_transport.rs");
    const auto physics = read_text_file(
        repo / "docs" / "physics" / "0980-dynamic-current-and-oersted-coupling.md");

    require(header.find("not a conservative RT0/H(div) current view") != std::string::npos,
        "steady transport ABI must label nodal current as non-conservative");
    require(header.find("FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION 1u") != std::string::npos,
        "steady transport ABI v1 marker disappeared");
    require(runner.find("solved_current_h1_nodal_midpoint_reference") != std::string::npos,
        "legacy H1 reference source kind must remain explicit");
    require(runner.find("fem_conservative_current_rt0_view.v1") != std::string::npos,
        "runner must publish the implemented RT0 source view identity");
    require(header.find("fullmag_fem_solve_steady_transport_rt0_oersted_v1") != std::string::npos,
        "legacy RT0 OE-F1 symbol must remain in the public ABI");
    require(runner.find("fullmag_fem_solve_steady_transport_rt0_oersted_with_source_snapshot_v2") != std::string::npos &&
            runner.find("fullmag_fem_solve_steady_transport_rt0_oersted_with_snapshots_v1") != std::string::npos,
        "runner must use the current append-only RT0 OE-F1 snapshot symbols");
    require(header.find("FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_ABI_VERSION 1u") !=
            std::string::npos,
        "RT0 OE-F1 ABI marker disappeared");
    require(header.find(
                "FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_VECTOR_POTENTIAL_ABI_VERSION 1u") !=
            std::string::npos,
        "RT0 OE-F2 ABI marker disappeared");
    require(physics.find(
                "fullmag_fem_solve_steady_transport_rt0_oersted_vector_potential_v1") !=
            std::string::npos,
        "physics note must describe the append-only OE-F2 ABI symbol");
    require(physics.find("Public ABI boundary and implemented append-only RT0/OE-F1 extension") !=
            std::string::npos,
        "physics note must freeze the public ABI boundary and extension contract");
}

void cpu_double_transparent_request_materializes_all_transport_fields()
{
    const double nodes[] = {
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    const uint32_t cell_types[] = {FULLMAG_FEM_CELL_TET4};
    const uint32_t cell_offsets[] = {0, 4};
    const uint32_t cell_nodes[] = {0, 1, 2, 3};
    const uint32_t facet_types[] = {
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    };
    const uint32_t facet_roles[] = {
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    };
    const uint32_t facet_offsets[] = {0, 3, 6, 9, 12};
    const uint32_t facet_nodes[] = {
        0, 2, 1,
        0, 1, 3,
        0, 3, 2,
        1, 2, 3,
    };
    const uint32_t facet_markers[] = {1, 1, 1, 1};
    const double conductivity[] = {4.0};
    const double magnetization[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const uint32_t charge_attributes[] = {1};
    const double charge_values[] = {1.0};

    double potential[4]{};
    double current[12]{};
    double spin[12]{};
    double spin_current[36]{};
    double torque[12]{};

    auto request = base_request();
    request.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    request.mesh.struct_size = sizeof(request.mesh);
    request.mesh.nodes_xyz = nodes;
    request.mesh.nodes_xyz_len = 12;
    request.mesh.cell_types = cell_types;
    request.mesh.cell_types_len = 1;
    request.mesh.cell_offsets = cell_offsets;
    request.mesh.cell_offsets_len = 2;
    request.mesh.cell_nodes = cell_nodes;
    request.mesh.cell_nodes_len = 4;
    request.mesh.facet_types = facet_types;
    request.mesh.facet_types_len = 4;
    request.mesh.facet_roles = facet_roles;
    request.mesh.facet_roles_len = 4;
    request.mesh.facet_offsets = facet_offsets;
    request.mesh.facet_offsets_len = 5;
    request.mesh.facet_nodes = facet_nodes;
    request.mesh.facet_nodes_len = 12;
    request.mesh.facet_markers = facet_markers;
    request.mesh.facet_markers_len = 4;
    request.charge_conductivity_spm_per_element = conductivity;
    request.charge_conductivity_spm_per_element_len = 1;
    request.magnetization_xyz = magnetization;
    request.magnetization_xyz_len = 12;
    request.sigma_s_spm = 5.0;
    request.polarization_p = 0.2;
    request.theta_sh = 0.1;
    request.lambda_sf_m = 0.5;
    request.has_lambda_j = 1;
    request.lambda_j_m = 0.4;
    request.has_lambda_phi = 1;
    request.lambda_phi_m = 0.6;
    request.gamma_e_per_ts = 1.76085963023e11;
    request.saturation_magnetization_apm = 8.0e5;
    request.relative_tolerance = 1.0e-10;
    request.absolute_tolerance = 0.0;
    request.maximum_iterations = 500;
    request.charge_dirichlet_boundary_attributes = charge_attributes;
    request.charge_dirichlet_values_v = charge_values;
    request.charge_dirichlet_count = 1;

    auto result = base_result();
    result.electric_potential_v = potential;
    result.electric_potential_v_len = 4;
    result.charge_current_density_xyz_apm2 = current;
    result.charge_current_density_xyz_apm2_len = 12;
    result.spin_potential_xyz_v = spin;
    result.spin_potential_xyz_v_len = 12;
    result.spin_current_tensor_row_major_qia_apm2 = spin_current;
    result.spin_current_tensor_row_major_qia_apm2_len = 36;
    result.torque_xyz_per_s = torque;
    result.torque_xyz_len = 12;

    const int status = fullmag_fem_solve_steady_transport_v1(&request, &result);
    if (status != FULLMAG_FEM_OK) {
        std::cerr << "steady transport solve error: " << result.error_message << '\n';
    }
    require(status == FULLMAG_FEM_OK, "CPU-double transparent transport solve failed");
    require(result.charge_converged != 0, "charge solve did not converge");
    require(result.spin_converged != 0, "spin solve did not converge");
    require(std::isfinite(result.charge_relative_residual), "charge residual is non-finite");
    require(std::isfinite(result.spin_relative_residual), "spin residual is non-finite");
    require(std::strstr(result.diagnostics_json, "fem_steady_transport_diagnostics.v1") != nullptr,
        "versioned transport diagnostics were not published");
    require(std::abs(potential[0] - 1.0) < 1.0e-12,
        "charge boundary potential was not imported by attribute");
    for (double value : spin_current) {
        require(std::isfinite(value), "spin current tensor contains a non-finite value");
    }
}

void cpu_double_reciprocal_m2_request_is_explicit_and_fail_closed()
{
    const double nodes[] = {
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    const uint32_t cell_types[] = {FULLMAG_FEM_CELL_TET4};
    const uint32_t cell_offsets[] = {0, 4};
    const uint32_t cell_nodes[] = {0, 1, 2, 3};
    const uint32_t facet_types[] = {
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    };
    const uint32_t facet_roles[] = {
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    };
    const uint32_t facet_offsets[] = {0, 3, 6, 9, 12};
    const uint32_t facet_nodes[] = {
        0, 2, 1,
        0, 1, 3,
        0, 3, 2,
        1, 2, 3,
    };
    const uint32_t facet_markers[] = {1, 1, 1, 1};
    const double conductivity[] = {4.0};
    const double magnetization[] = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    const uint32_t boundary_attributes[] = {1};
    const double charge_values[] = {1.0};
    const double spin_values[] = {0.0, 0.0, 0.0};

    double potential[4]{};
    double current[12]{};
    double spin[12]{};
    double spin_current[36]{};
    double torque[12]{};

    auto request = fullmag_fem_steady_transport_m2_request_v1{};
    request.base = base_request();
    request.base.constitutive_version = "transport_constitutive.reciprocal.fullmag.v1";
    request.base.operator_version = "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1";
    request.base.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    request.base.mesh.struct_size = sizeof(request.base.mesh);
    request.base.mesh.nodes_xyz = nodes;
    request.base.mesh.nodes_xyz_len = 12;
    request.base.mesh.cell_types = cell_types;
    request.base.mesh.cell_types_len = 1;
    request.base.mesh.cell_offsets = cell_offsets;
    request.base.mesh.cell_offsets_len = 2;
    request.base.mesh.cell_nodes = cell_nodes;
    request.base.mesh.cell_nodes_len = 4;
    request.base.mesh.facet_types = facet_types;
    request.base.mesh.facet_types_len = 4;
    request.base.mesh.facet_roles = facet_roles;
    request.base.mesh.facet_roles_len = 4;
    request.base.mesh.facet_offsets = facet_offsets;
    request.base.mesh.facet_offsets_len = 5;
    request.base.mesh.facet_nodes = facet_nodes;
    request.base.mesh.facet_nodes_len = 12;
    request.base.mesh.facet_markers = facet_markers;
    request.base.mesh.facet_markers_len = 4;
    request.base.charge_conductivity_spm_per_element = conductivity;
    request.base.charge_conductivity_spm_per_element_len = 1;
    request.base.magnetization_xyz = magnetization;
    request.base.magnetization_xyz_len = 12;
    request.base.sigma_s_spm = 3.0;
    request.base.polarization_p = 0.0;
    request.base.theta_sh = 0.1;
    request.base.lambda_sf_m = std::numeric_limits<double>::infinity();
    request.base.gamma_e_per_ts = 1.76085963023e11;
    request.base.saturation_magnetization_apm = 8.0e5;
    request.base.relative_tolerance = 1.0e-10;
    request.base.absolute_tolerance = 0.0;
    request.base.maximum_iterations = 500;
    request.base.charge_dirichlet_boundary_attributes = boundary_attributes;
    request.base.charge_dirichlet_values_v = charge_values;
    request.base.charge_dirichlet_count = 1;
    request.base.spin_dirichlet_boundary_attributes = boundary_attributes;
    request.base.spin_dirichlet_values_v = spin_values;
    request.base.spin_dirichlet_count = 1;
    request.sigma_parallel_spm = 4.0;
    request.sigma_perpendicular_spm = 4.0;
    request.sigma_ahe_spm = 0.0;

    auto result = base_result();
    result.electric_potential_v = potential;
    result.electric_potential_v_len = 4;
    result.charge_current_density_xyz_apm2 = current;
    result.charge_current_density_xyz_apm2_len = 12;
    result.spin_potential_xyz_v = spin;
    result.spin_potential_xyz_v_len = 12;
    result.spin_current_tensor_row_major_qia_apm2 = spin_current;
    result.spin_current_tensor_row_major_qia_apm2_len = 36;
    result.torque_xyz_per_s = torque;
    result.torque_xyz_len = 12;

    const int status = fullmag_fem_solve_steady_transport_m2_v1(&request, &result);
    if (status != FULLMAG_FEM_OK) {
        std::cerr << "steady transport M2 solve error: " << result.error_message << '\n';
    }
    require(status == FULLMAG_FEM_OK, "CPU-double reciprocal M2 transport solve failed");
    require(result.charge_converged != 0, "reciprocal M2 charge solve did not converge");
    require(result.spin_converged != 0, "reciprocal M2 spin solve did not converge");
    require(std::strstr(result.diagnostics_json, "reciprocal_m2") != nullptr,
        "reciprocal M2 diagnostics did not publish the constitutive model");
    for (double value : potential) {
        require(std::abs(value - 1.0) < 1.0e-10,
            "reciprocal M2 charge Dirichlet value was not imported");
    }
    for (double value : spin) {
        require(std::abs(value) < 1.0e-10,
            "reciprocal M2 spin Dirichlet value was not imported");
    }

    request.base.constitutive_version = "transport_constitutive.one_way.fullmag.v1";
    auto rejected_result = base_result();
    rejected_result.electric_potential_v = potential;
    rejected_result.electric_potential_v_len = 4;
    rejected_result.charge_current_density_xyz_apm2 = current;
    rejected_result.charge_current_density_xyz_apm2_len = 12;
    rejected_result.spin_potential_xyz_v = spin;
    rejected_result.spin_potential_xyz_v_len = 12;
    rejected_result.spin_current_tensor_row_major_qia_apm2 = spin_current;
    rejected_result.spin_current_tensor_row_major_qia_apm2_len = 36;
    rejected_result.torque_xyz_per_s = torque;
    rejected_result.torque_xyz_len = 12;
    const int rejected_status = fullmag_fem_solve_steady_transport_m2_v1(
        &request, &rejected_result);
    require(rejected_status == FULLMAG_FEM_ERR_INVALID,
        "M2 accepted a request carrying the M1 constitutive version");
}

void cpu_double_reciprocal_m2_affine_constitutive_oracle(bool sparse = false)
{
    // Six positively oriented tetrahedra partition the unit cube.  Attributes
    // 1 and 2 are the x=0/x=1 faces; all other faces are natural boundaries.
    // With m=e_x, theta_SH=sigma_AHE=0 and all spin-reaction lengths disabled,
    // V=x and mu_s=(u_x,u_y,u_z)x are an exact solution of the coupled block.
    const double nodes[] = {
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        1.0, 1.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
        1.0, 0.0, 1.0,
        1.0, 1.0, 1.0,
        0.0, 1.0, 1.0,
    };
    const uint32_t cell_types[] = {
        FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
        FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
        FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
    };
    const uint32_t cell_offsets[] = {0, 4, 8, 12, 16, 20, 24};
    const uint32_t cell_nodes[] = {
        0, 1, 2, 6,
        0, 2, 3, 6,
        0, 4, 5, 6,
        0, 5, 1, 6,
        0, 3, 7, 6,
        0, 7, 4, 6,
    };
    const uint32_t facet_types[] = {
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    };
    const uint32_t facet_roles[] = {
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    };
    const uint32_t facet_offsets[] = {
        0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 33, 36,
    };
    const uint32_t facet_nodes[] = {
        // x=0 (attribute 1)
        0, 7, 3, 0, 4, 7,
        // x=1 (attribute 2)
        1, 2, 6, 5, 1, 6,
        // y=0 (attribute 3)
        0, 1, 5, 0, 5, 4,
        // y=1 (attribute 4)
        2, 3, 6, 3, 7, 6,
        // z=0 (attribute 5)
        0, 2, 1, 0, 3, 2,
        // z=1 (attribute 6)
        4, 5, 6, 7, 4, 6,
    };
    const uint32_t left = sparse ? 2147483648u : 1u;
    const uint32_t right = sparse ? std::numeric_limits<uint32_t>::max() : 2u;
    const uint32_t facet_markers[] = {
        left, left, right, right, 3, 3, 4, 4, 5, 5, 6, 6,
    };
    const double conductivity[] = {
        3.0, 3.0, 3.0, 3.0, 3.0, 3.0,
    };
    const double magnetization[] = {
        1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
    };
    const uint32_t dirichlet_attributes[] = {left, right};
    double charge_values[] = {0.0, 1.0};
    double spin_values[] = {
        0.0, 0.0, 0.0,
        0.2, 0.3, 0.4,
    };

    double potential[8]{};
    double current[24]{};
    double spin[24]{};
    double spin_current[72]{};
    double torque[24]{};

    auto request = fullmag_fem_steady_transport_m2_request_v1{};
    request.base = base_request();
    request.base.constitutive_version = "transport_constitutive.reciprocal.fullmag.v1";
    request.base.operator_version = "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1";
    request.base.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    request.base.mesh.struct_size = sizeof(request.base.mesh);
    request.base.mesh.nodes_xyz = nodes;
    request.base.mesh.nodes_xyz_len = 24;
    request.base.mesh.cell_types = cell_types;
    request.base.mesh.cell_types_len = 6;
    request.base.mesh.cell_offsets = cell_offsets;
    request.base.mesh.cell_offsets_len = 7;
    request.base.mesh.cell_nodes = cell_nodes;
    request.base.mesh.cell_nodes_len = 24;
    request.base.mesh.facet_types = facet_types;
    request.base.mesh.facet_types_len = 12;
    request.base.mesh.facet_roles = facet_roles;
    request.base.mesh.facet_roles_len = 12;
    request.base.mesh.facet_offsets = facet_offsets;
    request.base.mesh.facet_offsets_len = 13;
    request.base.mesh.facet_nodes = facet_nodes;
    request.base.mesh.facet_nodes_len = 36;
    request.base.mesh.facet_markers = facet_markers;
    request.base.mesh.facet_markers_len = 12;
    request.base.charge_conductivity_spm_per_element = conductivity;
    request.base.charge_conductivity_spm_per_element_len = 6;
    request.base.magnetization_xyz = magnetization;
    request.base.magnetization_xyz_len = 24;
    request.base.sigma_s_spm = 5.0;
    request.base.polarization_p = 0.25;
    request.base.theta_sh = 0.0;
    request.base.lambda_sf_m = std::numeric_limits<double>::infinity();
    request.base.has_lambda_j = 0;
    request.base.has_lambda_phi = 0;
    request.base.gamma_e_per_ts = 1.76085963023e11;
    request.base.saturation_magnetization_apm = 8.0e5;
    request.base.relative_tolerance = 1.0e-11;
    request.base.absolute_tolerance = 0.0;
    request.base.maximum_iterations = 500;
    request.base.charge_dirichlet_boundary_attributes = dirichlet_attributes;
    request.base.charge_dirichlet_values_v = charge_values;
    request.base.charge_dirichlet_count = 2;
    request.base.spin_dirichlet_boundary_attributes = dirichlet_attributes;
    request.base.spin_dirichlet_values_v = spin_values;
    request.base.spin_dirichlet_count = 2;
    request.sigma_parallel_spm = 6.0;
    request.sigma_perpendicular_spm = 4.0;
    request.sigma_ahe_spm = 0.0;

    auto result = base_result();
    result.electric_potential_v = potential;
    result.electric_potential_v_len = 8;
    result.charge_current_density_xyz_apm2 = current;
    result.charge_current_density_xyz_apm2_len = 24;
    result.spin_potential_xyz_v = spin;
    result.spin_potential_xyz_v_len = 24;
    result.spin_current_tensor_row_major_qia_apm2 = spin_current;
    result.spin_current_tensor_row_major_qia_apm2_len = 72;
    result.torque_xyz_per_s = torque;
    result.torque_xyz_len = 24;

    const int status = fullmag_fem_solve_steady_transport_m2_v1(&request, &result);
    if (status != FULLMAG_FEM_OK) {
        std::cerr << "steady transport affine M2 solve error: " << result.error_message << '\n';
    }
    require(status == FULLMAG_FEM_OK, "affine reciprocal M2 transport solve failed");
    require(result.charge_converged != 0 && result.spin_converged != 0,
        "affine reciprocal M2 solve did not converge");

    constexpr double u[3] = {0.2, 0.3, 0.4};
    constexpr double sigma = 3.0;
    constexpr double sigma_parallel = 6.0;
    constexpr double sigma_spin = 5.0;
    constexpr double polarization = 0.25;
    constexpr double expected_charge_x[] = {
        -sigma_parallel - 0.5 * polarization * sigma * u[0],
        0.0,
        0.0,
    };
    constexpr double expected_spin_x[] = {
        -0.5 * sigma_spin * u[0] - polarization * sigma,
        -0.5 * sigma_spin * u[1],
        -0.5 * sigma_spin * u[2],
    };
    for (int node = 0; node < 8; ++node) {
        const double x = nodes[3 * node];
        require(std::abs(potential[node] - x) < 1.0e-8,
            "affine reciprocal M2 charge potential is not exact");
        for (int component = 0; component < 3; ++component) {
            require(std::abs(spin[3 * node + component] - u[component] * x) < 1.0e-8,
                "affine reciprocal M2 spin potential is not exact");
            require(std::abs(current[3 * node + component] - expected_charge_x[component]) < 1.0e-8,
                "affine reciprocal M2 charge current has the wrong constitutive value");
            for (int spin_component = 0; spin_component < 3; ++spin_component) {
                const double expected = component == 0
                    ? expected_spin_x[spin_component]
                    : 0.0;
                const int index = (node * 9) + (component * 3) + spin_component;
                require(std::abs(spin_current[index] - expected) < 1.0e-8,
                    "affine reciprocal M2 spin current has the wrong constitutive value");
            }
        }
    }

    // Two additional affine drives isolate the reciprocal P*sigma cross block.
    // The charge-only drive has E_x=-1 V/m and G_xx=0; the spin-only drive has
    // E_x=0 and G_xx=-1/2 V/m.  Reciprocity requires
    // J_x(G_xx)/G_xx = Q_xx(E_x)/E_x, while both diagonal powers must be positive.
    const auto solve_drive = [&]() {
        std::fill(std::begin(potential), std::end(potential), 0.0);
        std::fill(std::begin(current), std::end(current), 0.0);
        std::fill(std::begin(spin), std::end(spin), 0.0);
        std::fill(std::begin(spin_current), std::end(spin_current), 0.0);
        std::fill(std::begin(torque), std::end(torque), 0.0);
        const int drive_status = fullmag_fem_solve_steady_transport_m2_v1(&request, &result);
        if (drive_status != FULLMAG_FEM_OK) {
            std::cerr << "steady transport affine M2 drive error: " << result.error_message << '\n';
        }
        require(drive_status == FULLMAG_FEM_OK, "affine reciprocal M2 drive failed");
        require(result.charge_converged != 0 && result.spin_converged != 0,
            "affine reciprocal M2 drive did not converge");
    };
    const auto average_current_x = [&]() {
        double value = 0.0;
        for (int node = 0; node < 8; ++node) {
            value += current[3 * node];
        }
        return value / 8.0;
    };
    const auto average_spin_q_xx = [&]() {
        double value = 0.0;
        for (int node = 0; node < 8; ++node) {
            value += spin_current[9 * node];
        }
        return value / 8.0;
    };

    std::fill(std::begin(spin_values), std::end(spin_values), 0.0);
    charge_values[0] = 0.0;
    charge_values[1] = 1.0;
    solve_drive();
    const double charge_only_jx = average_current_x();
    const double charge_only_qxx = average_spin_q_xx();

    charge_values[0] = 0.0;
    charge_values[1] = 0.0;
    spin_values[3] = 1.0;
    solve_drive();
    const double spin_only_jx = average_current_x();
    const double spin_only_qxx = average_spin_q_xx();

    constexpr double charge_only_e = -1.0;
    constexpr double spin_only_g = -0.5;
    require(std::abs(charge_only_jx + sigma_parallel) < 1.0e-8,
        "charge-only affine reciprocal M2 current is not the expected diagonal response");
    require(std::abs(spin_only_qxx - sigma_spin * spin_only_g) < 1.0e-8,
        "spin-only affine reciprocal M2 current is not the expected diagonal response");
    require(std::abs(charge_only_qxx / charge_only_e - spin_only_jx / spin_only_g) < 1.0e-8,
        "affine reciprocal M2 cross response violates Onsager reciprocity");
    require(charge_only_e * charge_only_jx > 0.0 && spin_only_g * spin_only_qxx > 0.0,
        "affine reciprocal M2 diagonal response has negative dissipation");
}

void persistent_session_c_abi_m1_and_m2_parity_and_diagnostics()
{
    // Null destroy and invalidate must be safe no-ops.
    fullmag_fem_steady_transport_session_destroy_v1(nullptr);
    fullmag_fem_steady_transport_session_invalidate_v1(nullptr);

    const double nodes[] = {
        0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 1.0, 1.0,
    };
    const uint32_t cell_types[] = {
        FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
        FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4,
    };
    const uint32_t cell_offsets[] = {0, 4, 8, 12, 16, 20, 24};
    const uint32_t cell_nodes[] = {
        0, 1, 2, 6, 0, 2, 3, 6, 0, 4, 5, 6,
        0, 5, 1, 6, 0, 3, 7, 6, 0, 7, 4, 6,
    };
    const uint32_t facet_types[] = {
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    };
    const uint32_t facet_roles[] = {
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    };
    const uint32_t facet_offsets[] = {0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 33, 36};
    const uint32_t facet_nodes[] = {
        0, 7, 3, 0, 4, 7, 1, 2, 6, 5, 1, 6,
        0, 1, 5, 0, 5, 4, 2, 3, 6, 3, 7, 6,
        0, 2, 1, 0, 3, 2, 4, 5, 6, 7, 4, 6,
    };
    const uint32_t facet_markers[] = {1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6};
    const double conductivity[] = {3.5, 3.5, 3.5, 3.5, 3.5, 3.5};
    double m0[24]{};
    double m1[24]{};
    for (int i = 0; i < 8; ++i) {
        m0[3 * i + 0] = 0.0; m0[3 * i + 1] = 0.0; m0[3 * i + 2] = 1.0;
        const double inv = 1.0 / std::sqrt(1.0 + 0.02 * 0.02 + 0.01 * 0.01);
        m1[3 * i + 0] = 0.02 * inv;
        m1[3 * i + 1] = 0.01 * inv;
        m1[3 * i + 2] = 1.0 * inv;
    }
    const uint32_t charge_attrs[] = {1, 2};
    double charge_vals_base[] = {0.0, 1.0};
    double charge_vals_scaled[] = {0.2, 0.7};

    auto make_base = [&](const double *m_ptr, const double *v_ptr, bool is_m2) {
        auto req = base_request();
        if (is_m2) {
            req.constitutive_version = "transport_constitutive.reciprocal.fullmag.v1";
            req.operator_version = "fem_charge_spin_conforming_h1_p1.reciprocal_m2.v1";
        }
        req.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
        req.mesh.struct_size = sizeof(req.mesh);
        req.mesh.nodes_xyz = nodes; req.mesh.nodes_xyz_len = 24;
        req.mesh.cell_types = cell_types; req.mesh.cell_types_len = 6;
        req.mesh.cell_offsets = cell_offsets; req.mesh.cell_offsets_len = 7;
        req.mesh.cell_nodes = cell_nodes; req.mesh.cell_nodes_len = 24;
        req.mesh.facet_types = facet_types; req.mesh.facet_types_len = 12;
        req.mesh.facet_roles = facet_roles; req.mesh.facet_roles_len = 12;
        req.mesh.facet_offsets = facet_offsets; req.mesh.facet_offsets_len = 13;
        req.mesh.facet_nodes = facet_nodes; req.mesh.facet_nodes_len = 36;
        req.mesh.facet_markers = facet_markers; req.mesh.facet_markers_len = 12;
        req.charge_conductivity_spm_per_element = conductivity;
        req.charge_conductivity_spm_per_element_len = 6;
        req.magnetization_xyz = m_ptr; req.magnetization_xyz_len = 24;
        req.sigma_s_spm = 5.0;
        req.polarization_p = 0.2;
        req.theta_sh = 0.12;
        req.lambda_sf_m = 0.4;
        req.has_lambda_j = 1; req.lambda_j_m = 0.2;
        req.has_lambda_phi = 1; req.lambda_phi_m = 0.3;
        req.gamma_e_per_ts = 1.76085963023e11;
        req.saturation_magnetization_apm = 8.0e5;
        req.relative_tolerance = 1.0e-12;
        req.absolute_tolerance = 0.0;
        req.maximum_iterations = 1000;
        req.charge_dirichlet_boundary_attributes = charge_attrs;
        req.charge_dirichlet_values_v = v_ptr;
        req.charge_dirichlet_count = 2;
        return req;
    };

    auto check_array_parity = [](const double *a, const double *b, std::size_t n, const char *label) {
        double max_diff = 0.0;
        double max_ref = 1.0;
        for (std::size_t i = 0; i < n; ++i) {
            max_diff = std::max(max_diff, std::abs(a[i] - b[i]));
            max_ref = std::max(max_ref, std::abs(b[i]));
        }
        require(max_diff <= 1.0e-11 * max_ref, label);
    };

    // 1. M1 persistent session create + 3 evaluations (initial, rotated m, affine scaled V).
    fullmag_fem_steady_transport_session_create_request_v1 create_m1{};
    create_m1.abi_version = FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION;
    create_m1.struct_size = sizeof(create_m1);
    create_m1.base = make_base(m0, charge_vals_base, false);
    create_m1.is_reciprocal_m2 = 0;

    fullmag_fem_steady_transport_session_v1 *session_m1 = nullptr;
    char err_buf[256]{};
    require(fullmag_fem_steady_transport_session_create_v1(
                &create_m1, &session_m1, err_buf, sizeof(err_buf)) == FULLMAG_FEM_OK &&
            session_m1 != nullptr,
        "M1 persistent session create failed");

    double s_pot[8]{}, s_cur[24]{}, s_spin[24]{}, s_scur[72]{}, s_trq[24]{};
    double c_pot[8]{}, c_cur[24]{}, c_spin[24]{}, c_scur[72]{}, c_trq[24]{};
    auto bind_result = [](double *pot, double *cur, double *sp, double *sc, double *trq) {
        auto r = base_result();
        r.electric_potential_v = pot; r.electric_potential_v_len = 8;
        r.charge_current_density_xyz_apm2 = cur; r.charge_current_density_xyz_apm2_len = 24;
        r.spin_potential_xyz_v = sp; r.spin_potential_xyz_v_len = 24;
        r.spin_current_tensor_row_major_qia_apm2 = sc; r.spin_current_tensor_row_major_qia_apm2_len = 72;
        r.torque_xyz_per_s = trq; r.torque_xyz_len = 24;
        return r;
    };
    auto make_diag = []() {
        fullmag_fem_steady_transport_session_diagnostics_v1 d{};
        d.abi_version = FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION;
        d.struct_size = sizeof(d);
        return d;
    };

    auto req_m1_0 = make_base(m0, charge_vals_base, false);
    auto res_s = bind_result(s_pot, s_cur, s_spin, s_scur, s_trq);
    auto diag = make_diag();
    require(fullmag_fem_steady_transport_session_evaluate_v1(
                session_m1, &req_m1_0, &res_s, &diag) == FULLMAG_FEM_OK,
        "M1 session eval 0 failed");
    require(diag.mesh_rebuild_count == 0 && diag.charge_solve_count == 1 && diag.charge_cache_hits == 0,
        "M1 session eval 0 diagnostics mismatch");

    auto req_m1_1 = make_base(m1, charge_vals_scaled, false);
    diag = make_diag();
    require(fullmag_fem_steady_transport_session_evaluate_v1(
                session_m1, &req_m1_1, &res_s, &diag) == FULLMAG_FEM_OK,
        "M1 session eval 1 (rotated m + scaled V) failed");
    require(diag.mesh_rebuild_count == 0 && diag.charge_solve_count == 1 &&
            diag.charge_cache_hits == 1 && diag.charge_scaled_from_cache == 1,
        "M1 session eval 1 must scale cached charge without re-solving");

    auto res_c = bind_result(c_pot, c_cur, c_spin, c_scur, c_trq);
    require(fullmag_fem_solve_steady_transport_v1(&req_m1_1, &res_c) == FULLMAG_FEM_OK,
        "M1 cold reference solve failed");
    check_array_parity(s_pot, c_pot, 8, "M1 session C ABI potential parity");
    check_array_parity(s_cur, c_cur, 24, "M1 session C ABI charge current parity");
    check_array_parity(s_spin, c_spin, 24, "M1 session C ABI spin potential parity");
    check_array_parity(s_trq, c_trq, 24, "M1 session C ABI torque parity");
    fullmag_fem_steady_transport_session_destroy_v1(session_m1);

    // 2. M2 persistent session create + 2 evaluations vs cold M2 one-shot.
    fullmag_fem_steady_transport_session_create_request_v1 create_m2{};
    create_m2.abi_version = FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION;
    create_m2.struct_size = sizeof(create_m2);
    create_m2.base = make_base(m0, charge_vals_base, true);
    create_m2.is_reciprocal_m2 = 1;
    create_m2.sigma_parallel_spm = 5.5;
    create_m2.sigma_perpendicular_spm = 3.5;
    create_m2.sigma_ahe_spm = 0.3;

    fullmag_fem_steady_transport_session_v1 *session_m2 = nullptr;
    require(fullmag_fem_steady_transport_session_create_v1(
                &create_m2, &session_m2, err_buf, sizeof(err_buf)) == FULLMAG_FEM_OK &&
            session_m2 != nullptr,
        "M2 persistent session create failed");

    fullmag_fem_steady_transport_m2_request_v1 m2_req_0{};
    m2_req_0.base = make_base(m0, charge_vals_base, true);
    m2_req_0.sigma_parallel_spm = 5.5;
    m2_req_0.sigma_perpendicular_spm = 3.5;
    m2_req_0.sigma_ahe_spm = 0.3;
    diag = make_diag();
    require(fullmag_fem_steady_transport_session_evaluate_m2_v1(
                session_m2, &m2_req_0, &res_s, &diag) == FULLMAG_FEM_OK,
        "M2 session eval 0 failed");

    fullmag_fem_steady_transport_m2_request_v1 m2_req_1 = m2_req_0;
    m2_req_1.base = make_base(m1, charge_vals_scaled, true);
    diag = make_diag();
    require(fullmag_fem_steady_transport_session_evaluate_m2_v1(
                session_m2, &m2_req_1, &res_s, &diag) == FULLMAG_FEM_OK,
        "M2 session eval 1 failed");
    require(diag.mesh_rebuild_count == 0, "M2 session must never rebuild mesh");

    require(fullmag_fem_solve_steady_transport_m2_v1(&m2_req_1, &res_c) == FULLMAG_FEM_OK,
        "M2 cold reference solve failed");
    check_array_parity(s_pot, c_pot, 8, "M2 session C ABI potential parity");
    check_array_parity(s_spin, c_spin, 24, "M2 session C ABI spin potential parity");
    check_array_parity(s_trq, c_trq, 24, "M2 session C ABI torque parity");
    fullmag_fem_steady_transport_session_invalidate_v1(session_m2);
    fullmag_fem_steady_transport_session_destroy_v1(session_m2);
}

struct FsalCallbackProbe {
    uint64_t eval_count = 0;
    uint64_t revision_to_publish = 42u;
};

extern "C" int fsal_probe_transport_eval(
    void *user_data,
    const double *m_xyz,
    uint64_t m_xyz_len,
    double evaluation_time_s,
    uint64_t,
    double *out_torque,
    uint64_t out_len,
    uint64_t *out_rev,
    char *,
    uint64_t)
{
    auto *p = static_cast<FsalCallbackProbe *>(user_data);
    if (!p || !m_xyz || !out_torque || m_xyz_len != out_len) return -1;
    p->eval_count += 1u;
    for (uint64_t i = 0; i < m_xyz_len; i += 3u) {
        out_torque[i + 0] = 1.0e8 * (0.2 + 0.1 * m_xyz[i + 2] + 1.0e9 * evaluation_time_s);
        out_torque[i + 1] = -0.5e8 * m_xyz[i + 0];
        out_torque[i + 2] = 0.3e8 * m_xyz[i + 1];
    }
    if (out_rev) *out_rev = p->revision_to_publish;
    return 0;
}

extern "C" int fsal_probe_oersted_eval(
    void *user_data,
    const double *m_xyz,
    uint64_t m_xyz_len,
    double evaluation_time_s,
    uint64_t,
    double *out_h,
    uint64_t out_len,
    uint64_t *out_rev,
    char *,
    uint64_t)
{
    auto *p = static_cast<FsalCallbackProbe *>(user_data);
    if (!p || !m_xyz || !out_h || m_xyz_len != out_len) return -1;
    p->eval_count += 1u;
    for (uint64_t i = 0; i < m_xyz_len; i += 3u) {
        out_h[i + 0] = 0.0;
        out_h[i + 1] = 0.0;
        out_h[i + 2] = 1.0e3 * (1.0 + 0.1 * m_xyz[i + 0] + 1.0e9 * evaluation_time_s);
    }
    if (out_rev) *out_rev = p->revision_to_publish;
    return 0;
}

extern "C" int fsal_probe_noop_attempt(
    void *, uint64_t, uint64_t, double, double, char *, uint64_t)
{
    return 0;
}

void rk_fsal_and_endpoint_cache_reuse_with_stage_callbacks()
{
    const double nodes[] = {
        0.0, 0.0, 0.0,
        1.0e-8, 0.0, 0.0,
        0.0, 1.0e-8, 0.0,
        0.0, 0.0, 1.0e-8,
    };
    const uint32_t cell_types[] = {FULLMAG_FEM_CELL_TET4};
    const uint32_t cell_offsets[] = {0, 4};
    const uint32_t cell_nodes[] = {0, 1, 2, 3};
    const uint64_t cell_ordinals[] = {0};
    const uint32_t cell_markers[] = {1};
    const uint32_t facet_types[] = {
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    };
    const uint32_t facet_roles[] = {
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    };
    const uint32_t facet_offsets[] = {0, 3, 6, 9, 12};
    const uint32_t facet_nodes[] = {0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3};
    const uint64_t facet_ordinals[] = {0, 1, 2, 3};
    const uint32_t facet_markers[] = {1, 1, 1, 1};
    const double m_init[] = {
        1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
        1.0, 0.0, 0.0, 1.0, 0.0, 0.0,
    };

    fullmag_fem_plan_desc plan{};
    plan.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    plan.mesh.struct_size = sizeof(plan.mesh);
    plan.mesh.nodes_xyz = nodes; plan.mesh.nodes_xyz_len = 12;
    plan.mesh.cell_types = cell_types; plan.mesh.cell_types_len = 1;
    plan.mesh.cell_offsets = cell_offsets; plan.mesh.cell_offsets_len = 2;
    plan.mesh.cell_nodes = cell_nodes; plan.mesh.cell_nodes_len = 4;
    plan.mesh.cell_global_ordinals = cell_ordinals; plan.mesh.cell_global_ordinals_len = 1;
    plan.mesh.cell_markers = cell_markers; plan.mesh.cell_markers_len = 1;
    plan.mesh.facet_types = facet_types; plan.mesh.facet_types_len = 4;
    plan.mesh.facet_roles = facet_roles; plan.mesh.facet_roles_len = 4;
    plan.mesh.facet_offsets = facet_offsets; plan.mesh.facet_offsets_len = 5;
    plan.mesh.facet_nodes = facet_nodes; plan.mesh.facet_nodes_len = 12;
    plan.mesh.facet_global_ordinals = facet_ordinals; plan.mesh.facet_global_ordinals_len = 4;
    plan.mesh.facet_markers = facet_markers; plan.mesh.facet_markers_len = 4;
    plan.material.saturation_magnetisation = 8.0e5;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = 0.1;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1;
    plan.hmax = 1.0e-8;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK23_BS;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.has_external_field = 1;
    plan.external_field_am[2] = 1.0e4;
    plan.initial_magnetization_xyz = m_init;
    plan.initial_magnetization_len = 12;
    plan.dt_seconds = 1.0e-13;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;

    fullmag_fem_backend *backend = fullmag_fem_backend_create(&plan);
    const std::string create_err =
        std::string("RK23 FSAL callback test backend create failed: ") +
        (fullmag_fem_backend_last_error(nullptr) ? fullmag_fem_backend_last_error(nullptr) : "(no error)");
    require(backend != nullptr, create_err.c_str());

    FsalCallbackProbe tr_probe{};
    FsalCallbackProbe oe_probe{};
    fullmag_fem_stage_transport_callback_v1 tr_cb{};
    tr_cb.abi_version = FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ABI_VERSION;
    tr_cb.struct_size = sizeof(tr_cb);
    tr_cb.user_data = &tr_probe;
    tr_cb.evaluate = &fsal_probe_transport_eval;
    tr_cb.begin_attempt = &fsal_probe_noop_attempt;
    tr_cb.commit_attempt = &fsal_probe_noop_attempt;
    tr_cb.rollback_attempt = &fsal_probe_noop_attempt;

    fullmag_fem_stage_oersted_callback_v1 oe_cb{};
    oe_cb.abi_version = FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ABI_VERSION;
    oe_cb.struct_size = sizeof(oe_cb);
    oe_cb.user_data = &oe_probe;
    oe_cb.evaluate = &fsal_probe_oersted_eval;
    oe_cb.begin_attempt = &fsal_probe_noop_attempt;
    oe_cb.commit_attempt = &fsal_probe_noop_attempt;
    oe_cb.rollback_attempt = &fsal_probe_noop_attempt;

    require(fullmag_fem_backend_set_stage_transport_callback_v1(backend, &tr_cb) == FULLMAG_FEM_OK,
        "failed to bind stage transport callback");
    require(fullmag_fem_backend_set_stage_oersted_callback_v1(backend, &oe_cb) == FULLMAG_FEM_OK,
        "failed to bind stage oersted callback");

    fullmag_fem_step_stats stats{};
    fullmag_fem_endpoint_cache_telemetry_v1 ep{};
    ep.abi_version = FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION;
    ep.struct_size = sizeof(ep);

    // Step 1: RK23 has 4 stages; endpoint cache hit eliminates the 5th (0xffff) solve.
    require(fullmag_fem_backend_step(backend, 1.0e-13, &stats) == FULLMAG_FEM_OK,
        "RK23 FSAL callback step 1 failed");
    require(fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1(backend, &ep) == FULLMAG_FEM_OK,
        "endpoint cache telemetry snapshot failed on step 1");
    require(stats.fsal_reused == 0, "step 1 must not reuse FSAL");
    require(ep.endpoint_cache_hits == 1u && ep.endpoint_refreshes == 0u &&
            ep.final_refresh_reason == FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_HIT,
        "step 1 with revisioned callbacks must hit accepted endpoint cache");
    require(tr_probe.eval_count == 4u && oe_probe.eval_count == 4u,
        "step 1 must evaluate exactly 4 RK23 stages without extra 0xffff refresh");

    // Step 2: FSAL reuses k0 AND hits endpoint cache -> exactly 3 callback evaluations!
    tr_probe.eval_count = 0;
    oe_probe.eval_count = 0;
    require(fullmag_fem_backend_step(backend, 1.0e-13, &stats) == FULLMAG_FEM_OK,
        "RK23 FSAL callback step 2 failed");
    require(fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1(backend, &ep) == FULLMAG_FEM_OK,
        "endpoint cache telemetry snapshot failed on step 2");
    require(stats.fsal_reused == 1, "step 2 with revisioned callbacks must reuse FSAL");
    require(ep.endpoint_cache_hits == 1u && ep.endpoint_refreshes == 0u,
        "step 2 with revisioned callbacks must keep endpoint cache hit");
    require(tr_probe.eval_count == 3u && oe_probe.eval_count == 3u,
        "step 2 must save both k1 (FSAL) and 0xffff refresh (3 evaluations instead of 5)");

    // External state mutation must invalidate FSAL cleanly.
    require(fullmag_fem_backend_upload_magnetization_f64(backend, m_init, 12) == FULLMAG_FEM_OK,
        "upload magnetization failed");
    tr_probe.eval_count = 0;
    oe_probe.eval_count = 0;
    require(fullmag_fem_backend_step(backend, 1.0e-13, &stats) == FULLMAG_FEM_OK,
        "RK23 step after magnetization upload failed");
    require(stats.fsal_reused == 0 && tr_probe.eval_count == 4u && oe_probe.eval_count == 4u,
        "magnetization upload must invalidate FSAL while retaining endpoint cache hit");

    // Zero revision sentinel (mutable/discontinuous state) must conservatively disable FSAL & endpoint cache.
    // On this transition step, k0 was already cached by the previous revisioned step (3 stages),
    // then stages 1..3 publish revision 0, triggering the 0xffff endpoint refresh (4 total evals)
    // and invalidating FSAL so the following step does all 4 stages + 0xffff (5 evals).
    tr_probe.revision_to_publish = 0u;
    oe_probe.revision_to_publish = 0u;
    tr_probe.eval_count = 0;
    oe_probe.eval_count = 0;
    require(fullmag_fem_backend_step(backend, 1.0e-13, &stats) == FULLMAG_FEM_OK,
        "RK23 step with zero revision sentinel failed");
    require(fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1(backend, &ep) == FULLMAG_FEM_OK,
        "endpoint cache telemetry snapshot failed on zero-revision step");
    require(ep.endpoint_refreshes == 1u && tr_probe.eval_count == 4u && oe_probe.eval_count == 4u,
        "zero revision sentinel must trigger conservative 0xffff endpoint refresh");
    tr_probe.eval_count = 0;
    oe_probe.eval_count = 0;
    require(fullmag_fem_backend_step(backend, 1.0e-13, &stats) == FULLMAG_FEM_OK,
        "RK23 second step with zero revision sentinel failed");
    require(stats.fsal_reused == 0 && tr_probe.eval_count == 5u && oe_probe.eval_count == 5u,
        "zero revision sentinel must disable next-step FSAL reuse");

    fullmag_fem_backend_destroy(backend);
}

} // namespace

int run_steady_transport_abi_contract()
{
    struct Case { const char *name; void (*run)(); };
    const Case cases[] = {
        {"wrong_abi_version_fails_before_mesh_import", wrong_abi_version_fails_before_mesh_import},
        {"gpu_fails_closed_before_mesh_import", gpu_fails_closed_before_mesh_import},
        {"mixing_fails_closed_before_mesh_import", mixing_fails_closed_before_mesh_import},
        {"rt0_extension_requires_explicit_closure_before_mesh_import", rt0_extension_requires_explicit_closure_before_mesh_import},
        {"solved_current_oersted_public_boundary_exposes_append_only_rt0", solved_current_oersted_public_boundary_exposes_append_only_rt0},
        {"cpu_double_transparent_request_materializes_all_transport_fields", cpu_double_transparent_request_materializes_all_transport_fields},
        {"cpu_double_reciprocal_m2_request_is_explicit_and_fail_closed", cpu_double_reciprocal_m2_request_is_explicit_and_fail_closed},
        {"reciprocal_m2_affine", +[] { cpu_double_reciprocal_m2_affine_constitutive_oracle(); }},
        {"reciprocal_m2_sparse_u32", +[] { cpu_double_reciprocal_m2_affine_constitutive_oracle(true); }},
        {"persistent_session_c_abi_m1_and_m2_parity_and_diagnostics", persistent_session_c_abi_m1_and_m2_parity_and_diagnostics},
        {"rk_fsal_and_endpoint_cache_reuse_with_stage_callbacks", rk_fsal_and_endpoint_cache_reuse_with_stage_callbacks},
    };
    unsigned failures = 0;
    for (const auto &test : cases) {
        try { test.run(); }
        catch (const std::exception &error) {
            ++failures;
            std::cerr << "fem steady transport case FAIL: " << test.name << ": " << error.what() << '\n';
        }
    }
    std::cout << "fem steady transport ABI contract: " << (failures ? "FAIL" : "PASS")
              << " failures=" << failures << '\n';
    return failures ? 1 : 0;
}

#ifndef FULLMAG_EMBED_STEADY_TRANSPORT_CONTRACT
int main() { return run_steady_transport_abi_contract(); }
#endif
