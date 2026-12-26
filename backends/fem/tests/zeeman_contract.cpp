/*
 * zeeman_contract.cpp - native FEM Zeeman/external-field contract tests.
 *
 * The Zeeman interaction is local and should be testable without MFEM: a
 * uniform field is copied to nodal H_ext in A/m, added to H_eff without gamma
 * or damping factors, and integrated as E = -mu0 integral Ms m.H dV.
 */

#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/mfem/interactions/zeeman.hpp"
#include "fullmag_fem.h"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <limits>
#include <sstream>
#include <string>
#include <vector>

namespace {

constexpr double kPiTest = 3.14159265358979323846;
constexpr double kMu0Test = 4.0e-7 * kPiTest;

void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

void check_near(double actual, double expected, double tol, const char *msg);

std::string read_text_file(const std::filesystem::path &path) {
    std::ifstream in(path);
    if (!in) {
        std::fprintf(stderr, "FAIL: unable to read %s\n", path.string().c_str());
        std::exit(1);
    }
    std::ostringstream buffer;
    buffer << in.rdbuf();
    return buffer.str();
}

std::filesystem::path fem_source_root() {
    const std::filesystem::path this_file(__FILE__);
    if (this_file.is_absolute()) {
        return this_file.parent_path().parent_path();
    }
    return std::filesystem::current_path() / this_file.parent_path().parent_path();
}

void zeeman_responsibilities_are_owned_by_separate_modules() {
    const std::filesystem::path root = fem_source_root();
    const std::string aggregate =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman.cpp");
    const std::string aggregate_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman.hpp");
    const std::string uniform =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_uniform_field.cpp");
    const std::string uniform_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_uniform_field.hpp");
    const std::string field =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_field.cpp");
    const std::string field_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_field.hpp");
    const std::string energy =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_energy.cpp");
    const std::string energy_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_energy.hpp");
    const std::string context_cpp = read_text_file(root / "src" / "context.cpp");

    const char *plan_symbol = "void initialize_zeeman_plan_fields(";
    const char *broadcast_symbol = "void initialize_uniform_zeeman_field(";
    const char *add_symbol = "void add_zeeman_field(";
    const char *energy_symbol = "double zeeman_energy_from_field(";

    check(
        aggregate.find(broadcast_symbol) == std::string::npos,
        "Zeeman broadcast must not be defined in zeeman.cpp");
    check(
        aggregate.find(add_symbol) == std::string::npos,
        "Zeeman H_eff addition must not be defined in zeeman.cpp");
    check(
        aggregate.find(energy_symbol) == std::string::npos,
        "Zeeman energy must not be defined in zeeman.cpp");
    check(
        uniform.find(broadcast_symbol) != std::string::npos,
        "Zeeman broadcast must be defined in zeeman_uniform_field.cpp");
    check(
        field.find(add_symbol) != std::string::npos,
        "Zeeman H_eff addition must be defined in zeeman_field.cpp");
    check(
        energy.find(energy_symbol) != std::string::npos,
        "Zeeman energy must be defined in zeeman_energy.cpp");
    check(
        aggregate.find(plan_symbol) != std::string::npos,
        "Zeeman plan import must be defined in zeeman.cpp");
    check(
        aggregate_header.find("Initialize native FEM Zeeman plan fields") !=
            std::string::npos,
        "Zeeman aggregate header must document plan import ownership");
    check(
        aggregate_header.find("does not broadcast H_ext, add H_eff, or integrate energy") !=
            std::string::npos,
        "Zeeman aggregate header must document its non-owning field/energy boundary");
    check(
        aggregate_header.find("runtime output") != std::string::npos &&
            aggregate_header.find("storage only") != std::string::npos,
        "Zeeman aggregate header must document runtime-output ownership");
    check(
        aggregate_header.find("zeeman_uniform_field.*") != std::string::npos,
        "Zeeman aggregate header must name the uniform-field owner");
    check(
        aggregate_header.find("zeeman_field.*") != std::string::npos,
        "Zeeman aggregate header must name the field-add owner");
    check(
        aggregate_header.find("zeeman_energy.*") != std::string::npos,
        "Zeeman aggregate header must name the energy owner");
    check(
        uniform_header.find("Initialize the native FEM Zeeman field buffer") !=
            std::string::npos,
        "Zeeman uniform-field header must document its physical contract");
    check(
        uniform_header.find("does not add H_ext to H_eff or integrate Zeeman energy") !=
            std::string::npos,
        "Zeeman uniform-field header must document its non-owning add/energy boundary");
    check(
        field_header.find("Add the Zeeman field contribution") != std::string::npos,
        "Zeeman field-add header must document its physical contract");
    check(
        field_header.find("does not broadcast uniform fields or integrate Zeeman energy") !=
            std::string::npos,
        "Zeeman field-add header must document its non-owning broadcast/energy boundary");
    check(
        energy_header.find("Compute Zeeman energy") != std::string::npos,
        "Zeeman energy header must document its physical contract");
    check(
        energy_header.find("does not broadcast H_ext or add H_ext to H_eff") !=
            std::string::npos,
        "Zeeman energy header must document its non-owning field boundary");
    check(
        context_cpp.find("ctx.zeeman.has_external_field = plan.has_external_field != 0;") ==
            std::string::npos,
        "context_from_plan must delegate Zeeman enable import to zeeman.cpp");
    check(
        context_cpp.find("ctx.zeeman.external_field_am = {\n        plan.external_field_am[0]") ==
            std::string::npos,
        "context_from_plan must delegate Zeeman field import to zeeman.cpp");
}

void zeeman_source_files_document_module_boundaries() {
    const std::filesystem::path root = fem_source_root();
    const std::string aggregate =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman.cpp");
    const std::string uniform =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_uniform_field.cpp");
    const std::string field =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_field.cpp");
    const std::string energy =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman_energy.cpp");

    check(
        aggregate.find("Zeeman aggregate source contract") != std::string::npos,
        "Zeeman aggregate source file must document its source contract");
    check(
        aggregate.find("does not broadcast H_ext, add H_eff, or integrate energy") !=
            std::string::npos,
        "Zeeman aggregate source file must document its non-owning field/energy boundary");
    check(
        uniform.find("Zeeman uniform-field source contract") != std::string::npos,
        "Zeeman uniform-field source file must document its source contract");
    check(
        uniform.find("does not add H_ext to H_eff or integrate Zeeman energy") !=
            std::string::npos,
        "Zeeman uniform-field source file must document its non-owning add/energy boundary");
    check(
        field.find("Zeeman field-add source contract") != std::string::npos,
        "Zeeman field-add source file must document its source contract");
    check(
        field.find("does not broadcast uniform fields or integrate Zeeman energy") !=
            std::string::npos,
        "Zeeman field-add source file must document its non-owning broadcast/energy boundary");
    check(
        energy.find("Zeeman energy source contract") != std::string::npos,
        "Zeeman energy source file must document its source contract");
    check(
        energy.find("does not broadcast H_ext or add H_ext to H_eff") != std::string::npos,
        "Zeeman energy source file must document its non-owning field boundary");
}

void zeeman_runtime_state_is_owned_by_aggregate_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string context_header = read_text_file(root / "include" / "context.hpp");
    const std::string zeeman_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "zeeman.hpp");

    check(
        zeeman_header.find("struct ZeemanRuntimeState") != std::string::npos,
        "Zeeman runtime state must be declared by zeeman.hpp");
    check(
        zeeman_header.find("std::vector<double> h_ext_xyz") != std::string::npos,
        "Zeeman runtime state must own the nodal H_ext field buffer");
    check(
        zeeman_header.find("bool has_external_field") != std::string::npos,
        "Zeeman runtime state must own the external-field enable flag");
    check(
        zeeman_header.find("std::array<double, 3> external_field_am") !=
            std::string::npos,
        "Zeeman runtime state must own the uniform external-field vector");
    check(
        context_header.find("ZeemanRuntimeState zeeman") != std::string::npos,
        "Context must store Zeeman runtime output through the Zeeman owner");
    check(
        context_header.find("std::vector<double> h_ext_xyz") == std::string::npos,
        "Context must not own a flat Zeeman field buffer");
    check(
        context_header.find("bool has_external_field") == std::string::npos,
        "Context must not own a flat Zeeman enable flag");
    check(
        context_header.find("std::array<double, 3> external_field_am") ==
            std::string::npos,
        "Context must not own a flat Zeeman external-field vector");
}

void regional_pulse_respects_incoming_and_observed_boundaries() {
    fullmag::fem::OwnedTimeDependence pulse{};
    pulse.kind = FULLMAG_FEM_TIME_PULSE;
    pulse.parameters.pulse = {1.0e-12, 2.0e-12};
    check_near(fullmag::fem::evaluate_time_dependence(pulse, 1.0e-12, 0.0, true), 0.0, 0.0, "incoming at pulse start");
    check_near(fullmag::fem::evaluate_time_dependence(pulse, 1.0e-12), 1.0, 0.0, "observed at pulse start");
    check_near(fullmag::fem::evaluate_time_dependence(pulse, 2.0e-12, 0.0, true), 1.0, 0.0, "incoming at pulse end");
    check_near(fullmag::fem::evaluate_time_dependence(pulse, 2.0e-12), 0.0, 0.0, "observed at pulse end");
    const double origin = 7.0e-12;
    check_near(fullmag::fem::evaluate_time_dependence(pulse, origin + 1.0e-12, origin, true), 0.0, 0.0, "local incoming at pulse start");
    check_near(fullmag::fem::evaluate_time_dependence(pulse, origin + 2.0e-12, origin, true), 1.0, 0.0, "local incoming at pulse end");
    check_near(fullmag::fem::evaluate_time_dependence(pulse, origin + 2.0e-12, origin), 0.0, 0.0, "local observed at pulse end");
}

fullmag_fem_time_dependence_desc constant_waveform_desc() {
    fullmag_fem_time_dependence_desc waveform{};
    waveform.abi_version = FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION;
    waveform.struct_size = sizeof(waveform);
    waveform.kind = FULLMAG_FEM_TIME_CONSTANT;
    return waveform;
}

fullmag_fem_regional_field_drive_desc global_uniform_drive_desc() {
    fullmag_fem_regional_field_drive_desc drive{};
    drive.abi_version = FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION;
    drive.struct_size = sizeof(drive);
    drive.target.abi_version = FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION;
    drive.target.struct_size = sizeof(drive.target);
    drive.target.kind = FULLMAG_FEM_FIELD_TARGET_GLOBAL;
    drive.spatial_profile.abi_version = FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION;
    drive.spatial_profile.struct_size = sizeof(drive.spatial_profile);
    drive.spatial_profile.kind = FULLMAG_FEM_SPATIAL_PROFILE_UNIFORM;
    drive.amplitude_b_t = kMu0Test * 7.0;
    drive.direction[1] = 1.0;
    drive.waveform = constant_waveform_desc();
    drive.time_origin = FULLMAG_FEM_TIME_STAGE_LOCAL;
    return drive;
}

void regional_drive_descriptor_validation_and_owned_copy() {
    fullmag::fem::Context ctx;
    std::string error;
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drive_count = 1;
    check(
        !fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error),
        "regional drive null/count mismatch rejected");

    auto drive = global_uniform_drive_desc();
    plan.regional_field_drives = &drive;
    drive.abi_version = 99;
    check(
        !fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error),
        "regional drive ABI mismatch rejected");

    drive = global_uniform_drive_desc();
    check(
        fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error),
        error.c_str());
    drive.amplitude_b_t = 0.0;
    check_near(
        ctx.zeeman.regional_drives[0].amplitude_b_t,
        kMu0Test * 7.0,
        0.0,
        "native runtime owns copied drive amplitude");
}

void regional_drive_abi_layout_is_self_consistent() {
    fullmag_fem_regional_field_drive_abi_layout layout{};
    check(
        fullmag_fem_get_regional_field_drive_abi_layout(&layout) == FULLMAG_FEM_OK,
        "regional drive ABI layout query succeeds");
    check(layout.abi_version == FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION, "regional ABI version");
    check(layout.struct_size == sizeof(layout), "regional ABI layout size");
    check(layout.regional_field_drive_desc_size == sizeof(fullmag_fem_regional_field_drive_desc), "regional descriptor size");
    check(layout.plan_desc_size == sizeof(fullmag_fem_plan_desc), "regional plan size");
    check(layout.plan_regional_field_drives_offset == offsetof(fullmag_fem_plan_desc, regional_field_drives), "regional plan pointer offset");
    check(layout.step_stats_drive_energy_joules_offset == offsetof(fullmag_fem_step_stats, drive_energy_joules), "drive energy offset");
    check(
        layout.step_stats_rk_transaction_capture_host_wall_time_ns_offset ==
            offsetof(fullmag_fem_step_stats, rk_transaction_capture_host_wall_time_ns),
        "RK transaction capture offset");
    check(
        layout.step_stats_demag_hypre_timed_solve_count_offset ==
            offsetof(fullmag_fem_step_stats, demag_hypre_timed_solve_count),
        "HYPRE timed solve offset");
}

void regional_drive_waveform_golden_values() {
    fullmag::fem::OwnedTimeDependence waveform;
    std::string error;
    auto desc = constant_waveform_desc();
    check(fullmag::fem::copy_time_dependence(desc, waveform, error), error.c_str());
    check_near(fullmag::fem::evaluate_time_dependence(waveform, 123.0), 1.0, 0.0, "constant waveform");

    desc.kind = FULLMAG_FEM_TIME_SINC_PULSE;
    desc.parameters.sinc_pulse = {2.0e9, 3.0e-10, 0.25};
    check(fullmag::fem::copy_time_dependence(desc, waveform, error), error.c_str());
    check_near(fullmag::fem::evaluate_time_dependence(waveform, 3.0e-10), 0.25, 1e-16, "sinc center limit");

    fullmag_fem_time_point points[] = {{0.0, 1.0}, {2.0, 5.0}};
    desc.kind = FULLMAG_FEM_TIME_PIECEWISE_LINEAR;
    desc.points = points;
    desc.point_count = 2;
    check(fullmag::fem::copy_time_dependence(desc, waveform, error), error.c_str());
    points[1].value = 99.0;
    check_near(fullmag::fem::evaluate_time_dependence(waveform, 1.0), 3.0, 1e-15, "owned PWL interpolation");

    // Host expression (mask terms): 3 t + 1 as fullmag_time_expr.v1 words
    // (PUSH 3, LOAD_T, MUL, PUSH 1, ADD, RETURN); the program is copied.
    double program[] = {1.0, 3.0, 2.0, 5.0, 1.0, 1.0, 3.0, 0.0};
    desc = constant_waveform_desc();
    desc.kind = FULLMAG_FEM_TIME_HOST_EXPRESSION;
    desc.time_program = program;
    desc.time_program_len = 8;
    check(fullmag::fem::copy_time_dependence(desc, waveform, error), error.c_str());
    program[1] = 99.0;
    check_near(fullmag::fem::evaluate_time_dependence(waveform, 2.0), 7.0, 0.0, "owned host expression");
    check_near(fullmag_fem_time_expression_eval_v1(program, 8, 2.0), 199.0, 0.0, "exported interpreter");
}

void regional_drive_invalid_numeric_descriptors_fail_closed() {
    fullmag::fem::OwnedTimeDependence waveform;
    std::string error;
    const double nan = std::numeric_limits<double>::quiet_NaN();
    const double infinity = std::numeric_limits<double>::infinity();

    auto waveform_desc = constant_waveform_desc();
    waveform_desc.kind = FULLMAG_FEM_TIME_SINUSOIDAL;
    waveform_desc.parameters.sinusoidal = {nan, 0.0, 0.0};
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "non-finite sinusoidal frequency rejected");
    waveform_desc.parameters.sinusoidal = {1.0e9, infinity, 0.0};
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "non-finite sinusoidal phase rejected");

    waveform_desc = constant_waveform_desc();
    waveform_desc.kind = FULLMAG_FEM_TIME_PULSE;
    waveform_desc.parameters.pulse = {2.0, 1.0};
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "non-increasing pulse interval rejected");

    const double valid_program[] = {1.0, 1.0, 0.0};
    const double malformed_program[] = {5.0, 0.0};
    waveform_desc = constant_waveform_desc();
    waveform_desc.kind = FULLMAG_FEM_TIME_HOST_EXPRESSION;
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "host expression without a program rejected");
    waveform_desc.time_program = malformed_program;
    waveform_desc.time_program_len = 2;
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "malformed host-expression program rejected");
    waveform_desc = constant_waveform_desc();
    waveform_desc.time_program = valid_program;
    waveform_desc.time_program_len = 3;
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "time program on a built-in waveform rejected");

    waveform_desc = constant_waveform_desc();
    waveform_desc.kind = FULLMAG_FEM_TIME_SINC_PULSE;
    waveform_desc.parameters.sinc_pulse = {nan, 0.0, 1.0};
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "non-finite sinc cutoff rejected");
    waveform_desc.parameters.sinc_pulse = {1.0e9, -1.0, 1.0};
    check(
        !fullmag::fem::copy_time_dependence(waveform_desc, waveform, error),
        "negative sinc center time rejected");

    fullmag::fem::Context ctx;
    auto drive = global_uniform_drive_desc();
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive;
    plan.regional_field_drive_count = 1;

    drive.amplitude_b_t = -1.0;
    check(
        !fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error),
        "negative regional drive amplitude rejected");
    drive = global_uniform_drive_desc();
    drive.time_origin = FULLMAG_FEM_TIME_ABSOLUTE + 1u;
    check(
        !fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error),
        "invalid regional drive time origin rejected");
    drive = global_uniform_drive_desc();
    plan.stage_start_time_s = nan;
    check(
        !fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error),
        "non-finite stage start time rejected");
}

void global_uniform_regional_drive_projects_and_materializes_exactly() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0,0,0, 1,0,0, 0,1,0, 0,0,1};
    ctx.mesh.cell_nodes = {0,1,2,3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0/24.0, 1.0/24.0, 1.0/24.0, 1.0/24.0};
    auto drive_desc = global_uniform_drive_desc();
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    fullmag::fem::materialize_regional_field_drive(ctx, 4.0);
    for (size_t node = 0; node < 4; ++node) {
        check_near(ctx.zeeman.h_drive_xyz[3*node], 0.0, 1e-14, "global drive Hx");
        check_near(ctx.zeeman.h_drive_xyz[3*node+1], 7.0, 1e-14, "global drive Hy exact");
        check_near(ctx.zeeman.h_drive_xyz[3*node+2], 0.0, 1e-14, "global drive Hz");
    }
}

void mixed_global_uniform_drive_uses_canonical_magnetic_nodes() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 8;
    ctx.mesh.n_elements = 3;
    ctx.mesh.nodes_xyz = {
        0,0,0, 1,0,0, 0,1,0, 0,0,1, 1,0,1, 0,1,1,
        0.5,-1,0.5, 1.5,-1,0.5};
    ctx.mesh.cell_types = {
        FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PYRAMID5, FULLMAG_FEM_CELL_TET4};
    ctx.mesh.cell_offsets = {0, 6, 11, 15};
    ctx.mesh.cell_nodes = {0,1,2,3,4,5, 0,1,4,3,6, 1,4,6,7};
    ctx.mesh.magnetic_element_mask = {1, 0, 0};
    ctx.mesh.node_volumes = {1, 1, 1, 1, 1, 1, 0, 0};

    auto drive_desc = global_uniform_drive_desc();
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    fullmag::fem::materialize_regional_field_drive(ctx, 0.0);
    for (size_t node = 0; node < 8; ++node) {
        const double expected_y = node < 6 ? 7.0 : 0.0;
        check_near(ctx.zeeman.h_drive_xyz[3 * node], 0.0, 1e-14,
            "mixed global drive Hx");
        check_near(ctx.zeeman.h_drive_xyz[3 * node + 1], expected_y, 1e-14,
            "mixed global drive Hy");
        check_near(ctx.zeeman.h_drive_xyz[3 * node + 2], 0.0, 1e-14,
            "mixed global drive Hz");
    }
}

void preprojected_antenna_basis_is_owned_and_materialized_at_exact_time() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 2;
    ctx.mesh.node_volumes = {1.0, 1.0};
    std::vector<double> basis{1.0, 2.0, 3.0, -1.0, -2.0, -3.0};
    auto drive_desc = global_uniform_drive_desc();
    drive_desc.spatial_profile.kind = FULLMAG_FEM_SPATIAL_PROFILE_PREPROJECTED_NODAL;
    drive_desc.spatial_profile.preprojected_h_xyz_a_per_m = basis.data();
    drive_desc.spatial_profile.preprojected_h_value_count = basis.size();
    drive_desc.amplitude_b_t = 0.0;
    drive_desc.direction[1] = 0.0;
    drive_desc.waveform.kind = FULLMAG_FEM_TIME_SINUSOIDAL;
    drive_desc.waveform.parameters.sinusoidal = {0.25, 0.0, 0.0};
    drive_desc.time_origin = FULLMAG_FEM_TIME_STAGE_LOCAL;
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    plan.stage_start_time_s = 10.0;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    basis.assign(basis.size(), 99.0);
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    fullmag::fem::materialize_regional_field_drive(ctx, 11.0);
    const std::vector<double> expected{1.0, 2.0, 3.0, -1.0, -2.0, -3.0};
    for (size_t index = 0; index < expected.size(); ++index) {
        check_near(ctx.zeeman.h_drive_xyz[index], expected[index], 1e-12,
            "preprojected antenna basis exact stage-time value");
    }

    drive_desc.spatial_profile.preprojected_h_value_count = expected.size() - 1;
    check(!fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error),
        "preprojected antenna basis rejects a stale node count");
}

void spatial_sinc_regional_drive_uses_tetra_volume_projection() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0,0,0, 1,0,0, 0,1,0, 0,0,1};
    ctx.mesh.cell_nodes = {0,1,2,3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0/24.0, 1.0/24.0, 1.0/24.0, 1.0/24.0};
    auto drive_desc = global_uniform_drive_desc();
    drive_desc.spatial_profile.kind = FULLMAG_FEM_SPATIAL_PROFILE_SINC;
    drive_desc.spatial_profile.sinc_axis[0] = 1.0;
    drive_desc.spatial_profile.sinc_period_m = 1.0;
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    const auto &basis = ctx.zeeman.regional_drives[0].basis_h_xyz;
    check(basis.size() == 12, "spatial sinc basis AOS-3 length");
    check(basis[1] > basis[4], "spatial sinc lumped projection varies along x");
    check(basis[4] > 0.0 && basis[1] < 7.0, "spatial sinc basis is a bounded volume projection");
}

void spatial_gaussian_plane_wave_uses_global_carrier_origin() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0,0,0, 49e-9,0,0, 0,1e-9,0, 0,0,1e-9};
    ctx.mesh.cell_nodes = {0,1,2,3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0/24.0, 1.0/24.0, 1.0/24.0, 1.0/24.0};
    auto drive_desc = global_uniform_drive_desc();
    drive_desc.spatial_profile.kind = FULLMAG_FEM_SPATIAL_PROFILE_GAUSSIAN_PLANE_WAVE;
    drive_desc.spatial_profile.gaussian_center_x_m = -1.0e-6;
    drive_desc.spatial_profile.gaussian_center_y_m = 0.0;
    drive_desc.spatial_profile.gaussian_carrier_origin_x_m = 0.0;
    drive_desc.spatial_profile.gaussian_sigma_x_m = 196.0e-9;
    drive_desc.spatial_profile.gaussian_sigma_y_m = 196.0e-9;
    drive_desc.spatial_profile.gaussian_wavelength_m = 196.0e-9;
    drive_desc.spatial_profile.gaussian_carrier_phase_rad = 0.0;
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    const auto &basis = ctx.zeeman.regional_drives[0].basis_h_xyz;
    const double expected_at_carrier_origin = 7.0 * std::exp(-0.5 * std::pow(1.0e-6 / 196.0e-9, 2.0));
    check_near(basis[1], expected_at_carrier_origin, 2.0e-4, "Gaussian basis at global carrier origin");
    check(std::fabs(basis[4]) < 2.0e-6, "Gaussian quarter-wave quadrature is near zero");
}

void geometry_mask_projection_matches_analytic_clipped_tetra_volume() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0,0,0, 1,0,0, 0,1,0, 0,0,1};
    ctx.mesh.cell_nodes = {0,1,2,3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0/24.0, 1.0/24.0, 1.0/24.0, 1.0/24.0};
    fullmag_fem_geometry_mask_node box{};
    box.kind = FULLMAG_FEM_GEOMETRY_BOX;
    box.center_m[0] = 0.25;
    box.center_m[1] = 0.5;
    box.center_m[2] = 0.5;
    box.size_m[0] = 0.5;
    box.size_m[1] = 2.0;
    box.size_m[2] = 2.0;
    fullmag_fem_geometry_mask_desc geometry{
        FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
        sizeof(fullmag_fem_geometry_mask_desc), &box, 1, 0};
    auto drive_desc = global_uniform_drive_desc();
    drive_desc.spatial_profile.kind = FULLMAG_FEM_SPATIAL_PROFILE_GEOMETRY_MASK;
    drive_desc.spatial_profile.geometry_mask = &geometry;
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    const auto &basis = ctx.zeeman.regional_drives[0].basis_h_xyz;
    double projected_volume = 0.0;
    for (size_t node = 0; node < 4; ++node) {
        projected_volume += (basis[3 * node + 1] / 7.0) * ctx.mesh.node_volumes[node];
    }
    check_near(projected_volume, 7.0 / 48.0, 2e-7,
        "geometry mask clipped tetra volume");

    fullmag_fem_geometry_mask_node cylinder{};
    cylinder.kind = FULLMAG_FEM_GEOMETRY_CYLINDER;
    cylinder.center_m[2] = 0.5;
    cylinder.axis[2] = 1.0;
    cylinder.radius_m = 2.0;
    cylinder.height_m = 2.0;
    geometry.nodes = &cylinder;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    for (size_t node = 0; node < 4; ++node) {
        check_near(ctx.zeeman.regional_drives[0].basis_h_xyz[3 * node + 1], 7.0, 1e-12,
            "enclosing cylinder geometry mask is exact");
    }
}

void periodic_node_pair_requires_identical_projected_basis_without_averaging() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0,0,0, 1,0,0, 0,1,0, 0,0,1};
    ctx.mesh.cell_nodes = {0,1,2,3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0/24.0, 1.0/24.0, 1.0/24.0, 1.0/24.0};
    ctx.mesh.periodic_node_pairs = {0, 1};
    auto drive_desc = global_uniform_drive_desc();
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error),
        "global uniform basis must satisfy every periodic pair exactly");
    drive_desc.spatial_profile.kind = FULLMAG_FEM_SPATIAL_PROFILE_SINC;
    drive_desc.spatial_profile.sinc_axis[0] = 1.0;
    drive_desc.spatial_profile.sinc_period_m = 1.0;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(!fullmag::fem::project_regional_field_drive_bases(ctx, error),
        "nonperiodic projected sinc basis must fail instead of averaging paired nodes");
    check(error.find("periodic node pair") != std::string::npos,
        "PBC projection failure identifies the periodic pair contract");
}

void multiple_regional_drives_superpose_and_cancel() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0,0,0, 1,0,0, 0,1,0, 0,0,1};
    ctx.mesh.cell_nodes = {0,1,2,3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0/24.0, 1.0/24.0, 1.0/24.0, 1.0/24.0};
    fullmag_fem_regional_field_drive_desc drives[] = {
        global_uniform_drive_desc(), global_uniform_drive_desc()};
    drives[1].direction[1] = -1.0;
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = drives;
    plan.regional_field_drive_count = 2;
    std::string error;
    check(fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error), error.c_str());
    check(fullmag::fem::project_regional_field_drive_bases(ctx, error), error.c_str());
    fullmag::fem::materialize_regional_field_drive(ctx, 0.0);
    for (double value : ctx.zeeman.h_drive_xyz) {
        check_near(value, 0.0, 1e-14, "opposite regional drives cancel exactly");
    }
}

void check_near(double actual, double expected, double tol, const char *msg) {
    if (std::fabs(actual - expected) > tol) {
        std::fprintf(
            stderr,
            "FAIL: %s: expected %.17g, got %.17g\n",
            msg,
            expected,
            actual);
        std::exit(1);
    }
}

void make_context(fullmag::fem::Context &ctx) {
    ctx.mesh.n_nodes = 2;
    ctx.material_fields.material.saturation_magnetisation = 800e3;
    ctx.material_fields.Ms_field = {800e3, 1.0e6};
    ctx.integration_weights.mfem_lumped_mass = {2.0e-27, 3.0e-27};
}

void plan_fields_are_imported_by_zeeman_module() {
    fullmag::fem::Context ctx;
    ctx.zeeman.has_external_field = false;
    ctx.zeeman.external_field_am = {-1.0, -2.0, -3.0};

    fullmag_fem_plan_desc plan{};
    plan.has_external_field = 1;
    plan.external_field_am[0] = 11.0;
    plan.external_field_am[1] = 22.0;
    plan.external_field_am[2] = 33.0;

    fullmag::fem::initialize_zeeman_plan_fields(ctx, plan);

    check(ctx.zeeman.has_external_field, "Zeeman plan import enables external field");
    check_near(ctx.zeeman.external_field_am[0], 11.0, 0.0, "Zeeman plan Hx import");
    check_near(ctx.zeeman.external_field_am[1], 22.0, 0.0, "Zeeman plan Hy import");
    check_near(ctx.zeeman.external_field_am[2], 33.0, 0.0, "Zeeman plan Hz import");

    plan.has_external_field = 0;
    plan.external_field_am[0] = 44.0;
    plan.external_field_am[1] = 55.0;
    plan.external_field_am[2] = 66.0;

    fullmag::fem::initialize_zeeman_plan_fields(ctx, plan);

    check(!ctx.zeeman.has_external_field, "Zeeman plan import disables external field");
    check_near(ctx.zeeman.external_field_am[0], 44.0, 0.0, "disabled Zeeman plan still imports Hx");
    check_near(ctx.zeeman.external_field_am[1], 55.0, 0.0, "disabled Zeeman plan still imports Hy");
    check_near(ctx.zeeman.external_field_am[2], 66.0, 0.0, "disabled Zeeman plan still imports Hz");
}

void disabled_zeeman_is_zero() {
    fullmag::fem::Context ctx;
    make_context(ctx);
    ctx.zeeman.has_external_field = false;
    ctx.zeeman.external_field_am = {10.0, 20.0, 30.0};

    fullmag::fem::initialize_uniform_zeeman_field(ctx);

    check(ctx.zeeman.h_ext_xyz.size() == 6u, "disabled Zeeman h_ext size");
    for (double value : ctx.zeeman.h_ext_xyz) {
        check_near(value, 0.0, 0.0, "disabled Zeeman field component");
    }

    std::vector<double> h_eff(6u, 5.0);
    fullmag::fem::add_zeeman_field(ctx, h_eff);
    for (double value : h_eff) {
        check_near(value, 5.0, 0.0, "disabled Zeeman does not alter H_eff");
    }

    const std::vector<double> m = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
    };
    check_near(
        fullmag::fem::zeeman_energy_from_field(ctx, m),
        0.0,
        0.0,
        "disabled Zeeman energy");
}

void uniform_field_is_broadcast_added_and_integrated() {
    fullmag::fem::Context ctx;
    make_context(ctx);
    ctx.zeeman.has_external_field = true;
    ctx.zeeman.external_field_am = {100.0, 200.0, 300.0};

    fullmag::fem::initialize_uniform_zeeman_field(ctx);

    const std::vector<double> expected_h = {
        100.0, 200.0, 300.0,
        100.0, 200.0, 300.0,
    };
    check(ctx.zeeman.h_ext_xyz == expected_h, "Zeeman field broadcast");

    std::vector<double> h_eff = {
        1.0, 2.0, 3.0,
        4.0, 5.0, 6.0,
    };
    fullmag::fem::add_zeeman_field(ctx, h_eff);
    const std::vector<double> expected_eff = {
        101.0, 202.0, 303.0,
        104.0, 205.0, 306.0,
    };
    check(h_eff == expected_eff, "Zeeman field added to H_eff");

    const std::vector<double> m = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
    };
    const double expected_energy =
        -kMu0Test * (800e3 * 100.0 * 2.0e-27 + 1.0e6 * 200.0 * 3.0e-27);

    check_near(
        fullmag::fem::zeeman_energy_from_field(ctx, m),
        expected_energy,
        std::fabs(expected_energy) * 1e-12,
        "Zeeman energy sign and units");
}

void cylinder_geometry_mask_rejects_outside_tets_and_preserves_enclosing_and_edge_tets() {
    auto run_cylinder_projection = [](const std::vector<double> &nodes_xyz,
                                      const fullmag_fem_geometry_mask_node &cylinder,
                                      double tet_vol) {
        fullmag::fem::Context ctx;
        ctx.mesh.n_nodes = 4;
        ctx.mesh.n_elements = 1;
        ctx.mesh.nodes_xyz = nodes_xyz;
        ctx.mesh.cell_nodes = {0, 1, 2, 3};
        ctx.mesh.magnetic_element_mask = {1};
        ctx.mesh.node_volumes = {tet_vol / 4.0, tet_vol / 4.0, tet_vol / 4.0, tet_vol / 4.0};
        fullmag_fem_geometry_mask_desc geometry{
            FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
            sizeof(fullmag_fem_geometry_mask_desc),
            &cylinder,
            1,
            0};
        auto drive_desc = global_uniform_drive_desc();
        drive_desc.spatial_profile.kind = FULLMAG_FEM_SPATIAL_PROFILE_GEOMETRY_MASK;
        drive_desc.spatial_profile.geometry_mask = &geometry;
        fullmag_fem_plan_desc plan{};
        plan.regional_field_drives = &drive_desc;
        plan.regional_field_drive_count = 1;
        std::string error;
        const bool copied = fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error);
        check(copied, error.c_str());
        const bool projected = fullmag::fem::project_regional_field_drive_bases(ctx, error);
        check(projected, error.c_str());
        double projected_volume = 0.0;
        const auto &basis = ctx.zeeman.regional_drives[0].basis_h_xyz;
        for (size_t node = 0; node < 4; ++node) {
            projected_volume += (basis[3 * node + 1] / 7.0) * ctx.mesh.node_volumes[node];
        }
        return projected_volume;
    };

    fullmag_fem_geometry_mask_node cylinder{};
    cylinder.kind = FULLMAG_FEM_GEOMETRY_CYLINDER;
    cylinder.center_m[0] = 0.0;
    cylinder.center_m[1] = 0.0;
    cylinder.center_m[2] = 0.0;
    cylinder.axis[0] = 0.0;
    cylinder.axis[1] = 0.0;
    cylinder.axis[2] = 1.0;
    cylinder.radius_m = 0.25;
    cylinder.height_m = 0.4;

    // 1. Disjoint outside tets (radial, axial, and diagonal corner) must project to exact zero.
    check_near(
        run_cylinder_projection({2.0, 0.0, 0.0, 3.0, 0.0, 0.0, 2.0, 1.0, 0.0, 2.0, 0.0, 1.0},
                                cylinder, 1.0 / 6.0),
        0.0,
        0.0,
        "radially outside tet projects to exact zero");
    check_near(
        run_cylinder_projection({0.0, 0.0, 2.0, 1.0, 0.0, 2.0, 0.0, 1.0, 2.0, 0.0, 0.0, 3.0},
                                cylinder, 1.0 / 6.0),
        0.0,
        0.0,
        "axially outside tet projects to exact zero");
    check_near(
        run_cylinder_projection({0.24, 0.24, 0.0, 0.40, 0.24, 0.0, 0.24, 0.40, 0.0, 0.24, 0.24, 0.1},
                                cylinder, 0.16 * 0.16 * 0.1 / 6.0),
        0.0,
        0.0,
        "diagonal-corner outside tet projects to exact zero");

    // 2. Enclosing regular tet whose 4 vertices are ALL strictly outside the cylinder
    //    (r = 0.6*sqrt(2) > 0.25, |z| = 0.6 > 0.2) while the entire cylinder lies strictly
    //    inside the tet (|x|+|y|+|z| <= 0.25*sqrt(2)+0.2 < 0.6) MUST NOT be falsely
    //    discarded as Outside.
    const double enclosing_vol = run_cylinder_projection(
        {-0.6, -0.6, -0.6,
          0.6,  0.6, -0.6,
         -0.6,  0.6,  0.6,
          0.6, -0.6,  0.6},
        cylinder,
        8.0 * 0.6 * 0.6 * 0.6 / 3.0);
    const double expected_cyl_vol = kPiTest * 0.25 * 0.25 * 0.4;
    check(
        enclosing_vol > 0.9 * expected_cyl_vol && enclosing_vol < 1.1 * expected_cyl_vol,
        "enclosing tet with all vertices outside cylinder must retain accurate cylinder volume");

    // 3. Edge-piercing tet with all 4 vertices outside the cylinder must also retain overlap.
    const double piercing_vol = run_cylinder_projection(
        {-1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0},
        cylinder,
        2.0 / 6.0);
    check(
        piercing_vol > 0.0,
        "edge-piercing tet with all vertices outside cylinder must not be classified as Outside");
}

void materialize_regional_field_drive_caches_hits_skips_empty_and_tracks_active_nodes() {
    fullmag::fem::Context empty_ctx;
    empty_ctx.mesh.n_nodes = 4;
    empty_ctx.zeeman.h_drive_xyz = {1.0, 2.0, 3.0};
    fullmag::fem::materialize_regional_field_drive(empty_ctx, 1.0);
    check(empty_ctx.zeeman.h_drive_xyz.size() == 12u && empty_ctx.zeeman.h_drive_materialized,
          "empty regional drives should materialize a cached zero buffer");
    for (double v : empty_ctx.zeeman.h_drive_xyz) {
        check_near(v, 0.0, 0.0, "empty regional drive entry is zero");
    }
    // Second call with empty regional_drives must be an O(1) cache hit (no refilling).
    empty_ctx.zeeman.h_drive_xyz[0] = 42.0;
    fullmag::fem::materialize_regional_field_drive(empty_ctx, 2.0);
    check_near(empty_ctx.zeeman.h_drive_xyz[0], 42.0, 0.0,
               "repeated empty regional drive materialization hits O(1) cache");
    check_near(
        fullmag::fem::regional_field_drive_energy(empty_ctx, std::vector<double>(12, 1.0)),
        0.0,
        0.0,
        "empty regional drives energy must fast-path to zero");

    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1};
    ctx.mesh.cell_nodes = {0, 1, 2, 3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0 / 24.0, 1.0 / 24.0, 1.0 / 24.0, 1.0 / 24.0};
    auto drive_desc = global_uniform_drive_desc();
    drive_desc.waveform.kind = FULLMAG_FEM_TIME_SINUSOIDAL;
    drive_desc.waveform.parameters.sinusoidal = {0.25, 0.0, 0.0};
    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = &drive_desc;
    plan.regional_field_drive_count = 1;
    std::string error;
    const bool copied = fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error);
    check(copied, error.c_str());
    const bool projected = fullmag::fem::project_regional_field_drive_bases(ctx, error);
    check(projected, error.c_str());
    check(ctx.zeeman.regional_drives[0].active_nodes_built &&
              ctx.zeeman.regional_drives[0].active_nodes.size() == 4u,
          "projected regional drive must populate active_nodes");

    fullmag::fem::materialize_regional_field_drive(ctx, 1.0);
    check_near(ctx.zeeman.h_drive_xyz[1], 7.0, 1e-14, "sinusoidal drive at peak t=1");

    // Plant sentinel and re-materialize at identical time/revision -> cache hit skips overwrite.
    ctx.zeeman.h_drive_xyz[1] = 12345.0;
    fullmag::fem::materialize_regional_field_drive(ctx, 1.0);
    check_near(ctx.zeeman.h_drive_xyz[1], 12345.0, 0.0,
               "identical evaluation time and revision must hit regional drive cache");

    // Advancing evaluation time or bumping revision must refresh h_drive_xyz.
    fullmag::fem::materialize_regional_field_drive(ctx, 3.0);
    check_near(ctx.zeeman.h_drive_xyz[1], -7.0, 1e-14,
               "new evaluation time must refresh regional drive buffer");

    ctx.zeeman.h_drive_xyz[1] = 99999.0;
    ctx.zeeman.regional_drive_revision += 1u;
    fullmag::fem::materialize_regional_field_drive(ctx, 3.0);
    check_near(ctx.zeeman.h_drive_xyz[1], -7.0, 1e-14,
               "bumping regional_drive_revision must invalidate cache");
}

void reconfigure_regional_field_drives_is_atomic_and_invalidates_gpu_caches() {
    fullmag_fem_backend handle{};
    auto &ctx = handle.context;
    ctx.mesh.n_nodes = 4;
    ctx.mesh.n_elements = 1;
    ctx.mesh.nodes_xyz = {0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1};
    ctx.mesh.cell_nodes = {0, 1, 2, 3};
    ctx.mesh.magnetic_element_mask = {1};
    ctx.mesh.node_volumes = {1.0 / 24.0, 1.0 / 24.0, 1.0 / 24.0, 1.0 / 24.0};
    ctx.state.current_time = 2.5e-9;

    // Verify cheap scalar current_time C ABI and null checks.
    double reported_time = -1.0;
    check(fullmag_fem_backend_current_time(nullptr, &reported_time) == FULLMAG_FEM_ERR_INVALID,
          "current_time rejects null handle");
    check(fullmag_fem_backend_current_time(&handle, nullptr) == FULLMAG_FEM_ERR_INVALID,
          "current_time rejects null output pointer");
    check(fullmag_fem_backend_current_time(&handle, &reported_time) == FULLMAG_FEM_OK,
          "current_time succeeds on valid backend handle");
    check_near(reported_time, 2.5e-9, 0.0, "current_time returns exact host current_time");

    // Verify managed OpenMPI C ABI validation.
    check(fullmag_fem_configure_managed_openmpi_v1(nullptr) == FULLMAG_FEM_ERR_INVALID,
          "configure_managed_openmpi_v1 rejects null config");
    fullmag_fem_managed_openmpi_config_v1 bad_cfg{};
    bad_cfg.abi_version = 999u;
    bad_cfg.struct_size = sizeof(bad_cfg);
    check(fullmag_fem_configure_managed_openmpi_v1(&bad_cfg) == FULLMAG_FEM_ERR_INVALID,
          "configure_managed_openmpi_v1 rejects bad ABI version");
    fullmag_fem_managed_openmpi_config_v1 empty_cfg{};
    empty_cfg.abi_version = FULLMAG_FEM_MANAGED_OPENMPI_CONFIG_ABI_VERSION;
    empty_cfg.struct_size = sizeof(empty_cfg);
    empty_cfg.defaults = nullptr;
    empty_cfg.default_count = 0u;
    check(fullmag_fem_configure_managed_openmpi_v1(&empty_cfg) == FULLMAG_FEM_OK,
          "configure_managed_openmpi_v1 accepts empty defaults");

    auto initial_drive = global_uniform_drive_desc();
    check(
        fullmag_fem_backend_reconfigure_regional_field_drives(&handle, &initial_drive, 1u, 0.0) ==
            FULLMAG_FEM_OK,
        "initial regional drive reconfigure must succeed");
    const uint64_t rev_after_initial = ctx.zeeman.regional_drive_revision;

    // 1. Active GPU step attempt must reject reconfiguration without modifying existing drives.
    ctx.gpu_state.execution_receipt.attempt_active = true;
    auto replacement_drive = global_uniform_drive_desc();
    replacement_drive.direction[1] = -1.0;
    check(
        fullmag_fem_backend_reconfigure_regional_field_drives(
            &handle, &replacement_drive, 1u, 0.0) == FULLMAG_FEM_ERR_INVALID,
        "reconfigure must fail closed during active GPU step attempt");
    check(ctx.zeeman.regional_drive_revision == rev_after_initial &&
              ctx.zeeman.regional_drives.size() == 1u &&
              ctx.zeeman.regional_drives[0].direction[1] == 1.0,
          "rejected active-attempt reconfigure must preserve existing regional drives");
    ctx.gpu_state.execution_receipt.attempt_active = false;

    // 2. Invalid drive descriptor must roll back atomically and preserve prior drives & revision.
    auto bad_drive = global_uniform_drive_desc();
    bad_drive.amplitude_b_t = std::numeric_limits<double>::quiet_NaN();
    check(
        fullmag_fem_backend_reconfigure_regional_field_drives(&handle, &bad_drive, 1u, 0.0) ==
            FULLMAG_FEM_ERR_INVALID,
        "reconfigure must reject invalid regional drive descriptor");
    check(ctx.zeeman.regional_drive_revision == rev_after_initial &&
              ctx.zeeman.regional_drives.size() == 1u &&
              ctx.zeeman.regional_drives[0].direction[1] == 1.0,
          "failed reconfigure must atomically preserve previous regional drives");

    // 3. Valid reconfigure must invalidate RK FSAL, relaxation cache, predictor, and h_drive cache.
    ctx.zeeman.h_drive_materialized = true;
    ctx.stepper.workspace.fsal_valid = true;
    ctx.gpu_state.device.rk.fsal_valid = true;
    ctx.gpu_state.device.relaxation.accepted_evaluation.valid = true;
    ctx.gpu_state.device.demag_poisson.predictor.history_count = 2u;
    const uint64_t old_gen = ctx.gpu_state.device.relaxation.state_generation;
    check(
        fullmag_fem_backend_reconfigure_regional_field_drives(
            &handle, &replacement_drive, 1u, 0.0) == FULLMAG_FEM_OK,
        "valid replacement regional drive reconfigure must succeed");
    check(ctx.zeeman.regional_drive_revision == rev_after_initial + 1u,
          "valid reconfigure must increment regional_drive_revision");
    check(!ctx.zeeman.h_drive_materialized,
          "valid reconfigure must invalidate materialized h_drive cache");
    check(!ctx.stepper.workspace.fsal_valid && !ctx.gpu_state.device.rk.fsal_valid,
          "valid reconfigure must invalidate CPU and GPU RK FSAL state");
    check(!ctx.gpu_state.device.relaxation.accepted_evaluation.valid &&
              ctx.gpu_state.device.relaxation.state_generation > old_gen,
          "valid reconfigure must notify GPU relaxation of external state change");
    check(ctx.gpu_state.device.demag_poisson.predictor.history_count == 0u,
          "valid reconfigure must invalidate GPU demag predictor history");
}

} // namespace

int main() {
    regional_pulse_respects_incoming_and_observed_boundaries();
    zeeman_responsibilities_are_owned_by_separate_modules();
    zeeman_source_files_document_module_boundaries();
    zeeman_runtime_state_is_owned_by_aggregate_module();
    regional_drive_descriptor_validation_and_owned_copy();
    regional_drive_abi_layout_is_self_consistent();
    regional_drive_waveform_golden_values();
    regional_drive_invalid_numeric_descriptors_fail_closed();
    global_uniform_regional_drive_projects_and_materializes_exactly();
    mixed_global_uniform_drive_uses_canonical_magnetic_nodes();
    preprojected_antenna_basis_is_owned_and_materialized_at_exact_time();
    spatial_sinc_regional_drive_uses_tetra_volume_projection();
    spatial_gaussian_plane_wave_uses_global_carrier_origin();
    geometry_mask_projection_matches_analytic_clipped_tetra_volume();
    periodic_node_pair_requires_identical_projected_basis_without_averaging();
    multiple_regional_drives_superpose_and_cancel();
    plan_fields_are_imported_by_zeeman_module();
    disabled_zeeman_is_zero();
    uniform_field_is_broadcast_added_and_integrated();
    cylinder_geometry_mask_rejects_outside_tets_and_preserves_enclosing_and_edge_tets();
    materialize_regional_field_drive_caches_hits_skips_empty_and_tracks_active_nodes();
    reconfigure_regional_field_drives_is_atomic_and_invalidates_gpu_caches();
    return 0;
}
