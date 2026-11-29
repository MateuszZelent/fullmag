/*
 * dmi_contract.cpp - native FEM DMI module contract tests.
 *
 * Full iDMI and bulk DMI field recovery requires the MFEM element-loop stack.
 * The local non-MFEM contract still verifies module ownership of disabled
 * behavior and explicit error reporting when DMI is requested without MFEM.
 */

#include "context.hpp"
#include "cpu/mfem/interactions/dmi.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"

#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <sstream>
#include <string>
#include <vector>

namespace {

void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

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

void dmi_workspace_is_owned_by_workspace_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string dmi =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi.cpp");
    const std::string workspace_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_workspace.hpp");
    const std::string workspace_impl =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_workspace.cpp");

    const char *workspace_type = "struct DmiElementWorkspace";
    const char *workspace_getter = "DmiElementWorkspace *dmi_element_workspace(";
    const char *destroy_symbol = "void destroy_dmi_workspace(";

    check(
        dmi.find(workspace_type) == std::string::npos,
        "DMI element workspace type must not be defined in dmi.cpp");
    check(
        dmi.find(workspace_getter) == std::string::npos,
        "DMI workspace getter must not be defined in dmi.cpp");
    check(
        dmi.find(destroy_symbol) == std::string::npos,
        "DMI workspace destroy helper must not be defined in dmi.cpp");
    check(
        workspace_header.find(workspace_type) != std::string::npos,
        "DMI element workspace type must be declared in dmi_workspace.hpp");
    check(
        workspace_header.find("DmiRuntimeState::workspace") != std::string::npos,
        "DMI workspace header must document runtime-state workspace ownership");
    check(
        workspace_header.find("Context::mfem_dmi_workspace") == std::string::npos,
        "DMI workspace header must not document flat Context workspace ownership");
    check(
        workspace_impl.find(workspace_getter) != std::string::npos,
        "DMI workspace getter must be defined in dmi_workspace.cpp");
    check(
        workspace_impl.find(destroy_symbol) != std::string::npos,
        "DMI workspace destroy helper must be defined in dmi_workspace.cpp");
}

void dmi_plan_fields_are_owned_by_dmi_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string context = read_text_file(root / "src" / "context.cpp");
    const std::string dmi =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi.cpp");
    const std::string dmi_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi.hpp");

    check(
        context.find("ctx.dmi.interfacial_enabled = plan.has_interfacial_dmi") == std::string::npos,
        "Context must not own DMI plan flag import");
    check(
        context.find("plan.has_rotated_interfacial_dmi") == std::string::npos,
        "Context must not own rotated-interfacial DMI plan import");
    check(
        context.find("plan.dmi_interface_normal") == std::string::npos,
        "Context must not own DMI interface-normal normalization");
    check(
        dmi.find("void initialize_dmi_plan_fields(") != std::string::npos,
        "DMI plan import must be defined in dmi.cpp");
    check(
        dmi_header.find("Initialize DMI plan fields and normalize the interface normal") !=
            std::string::npos,
        "DMI aggregate header must document plan-field initialization ownership");
    check(
        dmi_header.find("owns ABI plan import, runtime output storage, and") !=
            std::string::npos,
        "DMI aggregate header must document runtime-output ownership");
    check(
        dmi_header.find("does not assemble conventional or") !=
                std::string::npos &&
            dmi_header.find("interfacial or bulk residuals, project H_DMI") !=
                std::string::npos &&
            dmi_header.find("own element-loop scratch") !=
            std::string::npos,
        "DMI aggregate header must document its non-owning residual/energy/workspace boundary");
    check(
        dmi_header.find("dmi_interfacial.*") != std::string::npos,
        "DMI aggregate header must name the interfacial owner");
    check(
        dmi_header.find("dmi_bulk.*") != std::string::npos,
        "DMI aggregate header must name the bulk owner");
    check(
        dmi_header.find("dmi_workspace.*") != std::string::npos,
        "DMI aggregate header must name the workspace owner");
}

void dmi_source_files_document_module_boundaries() {
    const std::filesystem::path root = fem_source_root();
    const std::string dmi =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi.cpp");
    const std::string interfacial = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_interfacial.cpp");
    const std::string bulk =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_bulk.cpp");
    const std::string workspace =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_workspace.cpp");

    check(
        dmi.find("DMI aggregate source contract") != std::string::npos,
        "DMI aggregate source file must document its source contract");
    check(
        dmi.find("does not assemble DMI") != std::string::npos &&
            dmi.find("residuals, project H_DMI") != std::string::npos,
        "DMI aggregate source file must document its non-owning residual boundary");
    check(
        interfacial.find("Interfacial DMI source contract") != std::string::npos,
        "interfacial DMI source file must document its source contract");
    check(
        interfacial.find("does not own bulk DMI") != std::string::npos,
        "interfacial DMI source file must document its non-owning bulk boundary");
    check(
        bulk.find("Bulk DMI source contract") != std::string::npos,
        "bulk DMI source file must document its source contract");
    check(
        bulk.find("does not own interfacial DMI") != std::string::npos,
        "bulk DMI source file must document its non-owning interfacial boundary");
    check(
        workspace.find("DMI workspace source contract") != std::string::npos,
        "DMI workspace source file must document its source contract");
    check(
        workspace.find("does not choose DMI energy density") != std::string::npos,
        "DMI workspace source file must document its non-owning physics boundary");
}

void rotated_dmi_tangent_activation_is_independent_of_conventional_dmi() {
    const std::filesystem::path root = fem_source_root();
    const std::string tangent = read_text_file(
        root / "cpu" / "mfem" / "relaxation" / "tangent_plane_implicit.cpp");

    check(
        tangent.find("ctx.dmi.rotated_interfacial_enabled && ctx.dmi.rotated_interfacial_D != 0.0") !=
            std::string::npos,
        "rotated-interfacial DMI tangent activation must not depend on conventional DMI state");
}

void dmi_leaf_headers_document_non_owning_boundaries() {
    const std::filesystem::path root = fem_source_root();
    const std::string interfacial_header = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_interfacial.hpp");
    const std::string bulk_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_bulk.hpp");
    const std::string workspace_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_workspace.hpp");

    check(
        interfacial_header.find("does not own bulk/Bloch residual assembly") !=
                std::string::npos &&
            interfacial_header.find("shared DMI scratch allocation") !=
                std::string::npos &&
            interfacial_header.find("effective-field") != std::string::npos &&
            interfacial_header.find("composition") != std::string::npos,
        "interfacial DMI header must document its non-owning bulk/scratch/composition boundary");
    check(
        bulk_header.find("does not own interfacial boundary tilt, shared DMI scratch allocation, direct torque scaling, or effective-field composition") !=
            std::string::npos,
        "bulk DMI header must document its non-owning interfacial/scratch/composition boundary");
    check(
        workspace_header.find("does not own interfacial or bulk DMI physics, field projection, energy accumulation, or effective-field composition") !=
            std::string::npos,
        "DMI workspace header must document its non-owning physics/projection/composition boundary");
}

void dmi_element_loops_are_parallelized_with_thread_local_residuals() {
    const std::filesystem::path root = fem_source_root();
    const std::string interfacial = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_interfacial.cpp");
    const std::string bulk =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_bulk.cpp");
    const std::string workspace_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_workspace.hpp");

    check(
        workspace_header.find("residual_xyz_by_thread") != std::string::npos,
        "DMI workspace must own reusable per-thread residual buffers");
    const auto policy_source = read_text_file(
        root / "cpu" / "mfem" / "runtime" / "element_parallel_policy.cpp");
    check(policy_source.find("defined(_OPENMP) && defined(MFEM_USE_OPENMP) && defined(MFEM_THREAD_SAFE)") != std::string::npos,
          "native element parallel policy requires both compiler and provider thread safety");
    for (const std::string *source : {&interfacial, &bulk}) {
        check(
            source->find("#pragma omp parallel") != std::string::npos,
            "DMI element residual assembly must use an OpenMP parallel region");
        check(
            source->find("residual_xyz_by_thread") != std::string::npos,
            "DMI element residual assembly must accumulate into per-thread residual buffers");
        check(
            source->find("#pragma omp for") != std::string::npos,
            "DMI element residual assembly must distribute element work across threads");
        check(
            source->find("thread_energy") != std::string::npos,
            "DMI energy accumulation must use thread-local reductions");
        check(source->find("mfem_shared_element_evaluation_parallel_safe()") != std::string::npos,
              "DMI element parallelism requires the actual MFEM provider safety policy");
        check(source->find("mesh->GetElementTransformation(elem, T)") != std::string::npos &&
              source->find("mesh->GetElementTransformation(elem)") == std::string::npos,
              "DMI workers must populate their owned transformation rather than shared mesh scratch");
        check(source->find("IntRules.Get(") == std::string::npos &&
              source->find("element_rules[static_cast<size_t>(elem)]") != std::string::npos,
              "DMI workers consume serially prepared quadrature rules");
    }
}

void dmi_periodic_projection_has_one_owner() {
    const std::filesystem::path root = fem_source_root();
    const std::string interfacial = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_interfacial.cpp");
    const std::string bulk =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_bulk.cpp");
    const std::string workspace_header = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_workspace.hpp");
    const std::string workspace_impl = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_workspace.cpp");

    const char *periodic_helper = "prepare_dmi_periodic_input(";
    check(
        workspace_header.find(periodic_helper) != std::string::npos,
        "DMI workspace header must own the shared periodic-input helper");
    check(
        workspace_impl.find(periodic_helper) != std::string::npos,
        "DMI workspace implementation must own the shared periodic-input helper");
    check(
        workspace_impl.find("project_static_periodic_aos_checked(ctx, projected_m_xyz, error)") !=
            std::string::npos,
        "DMI workspace must apply the checked canonical periodic projection");
    for (const std::string *source : {&interfacial, &bulk}) {
        check(
            source->find(periodic_helper) != std::string::npos,
            "both DMI owners must use the shared periodic-input helper");
        check(
            source->find("project_static_periodic_aos") == std::string::npos,
            "DMI owners must not duplicate periodic projection policy");
    }
}

void dmi_runtime_state_is_owned_by_aggregate_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string context_header = read_text_file(root / "include" / "context.hpp");
    const std::string dmi_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi.hpp");

    check(
        dmi_header.find("struct DmiRuntimeState") != std::string::npos,
        "DMI runtime state must be declared by dmi.hpp");
    check(
        dmi_header.find("std::vector<double> h_interfacial_xyz") != std::string::npos,
        "DMI runtime state must own the interfacial H_DMI field buffer");
    check(
        dmi_header.find("std::vector<double> h_bulk_xyz") != std::string::npos,
        "DMI runtime state must own the bulk H_DMI field buffer");
    check(
        dmi_header.find("double energy_joules") != std::string::npos,
        "DMI runtime state must own the combined DMI energy diagnostic");
    check(
        dmi_header.find("bool interfacial_enabled") != std::string::npos,
        "DMI runtime state must own the interfacial DMI enable flag");
    check(
        dmi_header.find("double interfacial_D") != std::string::npos,
        "DMI runtime state must own the interfacial DMI constant");
    check(
        dmi_header.find("bool rotated_interfacial_enabled") != std::string::npos,
        "DMI runtime state must own the rotated-interfacial DMI enable flag");
    check(
        dmi_header.find("double rotated_interfacial_D") != std::string::npos,
        "DMI runtime state must own the rotated-interfacial DMI constant");
    check(
        dmi_header.find("std::array<double, 3> interface_normal") != std::string::npos,
        "DMI runtime state must own the normalized interfacial normal");
    check(
        dmi_header.find("bool bulk_enabled") != std::string::npos,
        "DMI runtime state must own the bulk DMI enable flag");
    check(
        dmi_header.find("double bulk_D") != std::string::npos,
        "DMI runtime state must own the bulk DMI constant");
    check(
        dmi_header.find("DmiElementWorkspace *workspace") != std::string::npos,
        "DMI runtime state must own reusable MFEM element-loop scratch");
    check(
        context_header.find("DmiRuntimeState dmi") != std::string::npos,
        "Context must store DMI runtime output through the DMI owner");
    check(
        context_header.find("h_dmi_xyz") == std::string::npos,
        "Context must not own a flat interfacial DMI field buffer");
    check(
        context_header.find("h_bulk_dmi_xyz") == std::string::npos,
        "Context must not own a flat bulk DMI field buffer");
    check(
        context_header.find("last_dmi_energy_joules") == std::string::npos,
        "Context must not own flat DMI energy state");
    check(
        context_header.find("mfem_dmi_workspace") == std::string::npos,
        "Context must not own flat DMI workspace scratch");
    check(
        context_header.find("bool enable_dmi") == std::string::npos,
        "Context must not own a flat interfacial DMI enable flag");
    check(
        context_header.find("double dmi_D") == std::string::npos,
        "Context must not own a flat interfacial DMI constant");
    check(
        context_header.find("std::array<double, 3> dmi_n_hat") == std::string::npos,
        "Context must not own a flat DMI interface normal");
    check(
        context_header.find("bool enable_bulk_dmi") == std::string::npos,
        "Context must not own a flat bulk DMI enable flag");
    check(
        context_header.find("double bulk_dmi_D") == std::string::npos,
        "Context must not own a flat bulk DMI constant");
}

void bulk_dmi_is_owned_by_bulk_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string dmi =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi.cpp");
    const std::string bulk =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_bulk.cpp");
    const std::string bulk_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_bulk.hpp");

    const char *bulk_symbol = "bool compute_bulk_dmi_field(";
    const char *bulk_residual_call = "dmi_accumulate_bulk_residual(";
    const char *bulk_error = "Bulk DMI computation requires MFEM stack";

    check(
        dmi.find(bulk_symbol) == std::string::npos,
        "bulk DMI compute entry point must not be defined in dmi.cpp");
    check(
        dmi.find(bulk_residual_call) == std::string::npos,
        "bulk DMI residual assembly must not be defined in dmi.cpp");
    check(
        dmi.find(bulk_error) == std::string::npos,
        "bulk DMI no-MFEM fallback must not be defined in dmi.cpp");
    check(
        bulk.find(bulk_symbol) != std::string::npos,
        "bulk DMI compute entry point must be defined in dmi_bulk.cpp");
    check(
        bulk.find(bulk_residual_call) != std::string::npos,
        "bulk DMI residual assembly must be defined in dmi_bulk.cpp");
    check(
        bulk.find(bulk_error) != std::string::npos,
        "bulk DMI no-MFEM fallback must be defined in dmi_bulk.cpp");
    check(
        bulk_header.find("Compute bulk/Bloch DMI effective field") != std::string::npos,
        "bulk DMI module header must document its physical contract");
}

void interfacial_dmi_is_owned_by_interfacial_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string dmi =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi.cpp");
    const std::string interfacial = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_interfacial.cpp");
    const std::string interfacial_header = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_interfacial.hpp");

    const char *interfacial_symbol = "bool compute_interfacial_dmi_field(";
    const char *interfacial_residual_call = "dmi_accumulate_interfacial_residual(";
    const char *interfacial_error = "DMI computation requires MFEM stack";

    check(
        dmi.find(interfacial_symbol) == std::string::npos,
        "interfacial DMI compute entry point must not be defined in dmi.cpp");
    check(
        dmi.find(interfacial_residual_call) == std::string::npos,
        "interfacial DMI residual assembly must not be defined in dmi.cpp");
    check(
        dmi.find(interfacial_error) == std::string::npos,
        "interfacial DMI no-MFEM fallback must not be defined in dmi.cpp");
    check(
        interfacial.find(interfacial_symbol) != std::string::npos,
        "interfacial DMI compute entry point must be defined in dmi_interfacial.cpp");
    check(
        interfacial.find(interfacial_residual_call) != std::string::npos,
        "interfacial DMI residual assembly must be defined in dmi_interfacial.cpp");
    check(
        interfacial.find(interfacial_error) != std::string::npos,
        "interfacial DMI no-MFEM fallback must be defined in dmi_interfacial.cpp");
    check(
        interfacial_header.find("Compute interfacial DMI effective field") != std::string::npos,
        "interfacial DMI module header must document its physical contract");
}

void check_zero_field(const std::vector<double> &field, const char *label) {
    for (double value : field) {
        if (value != 0.0) {
            std::fprintf(stderr, "FAIL: %s is not zero\n", label);
            std::exit(1);
        }
    }
}

void make_context(fullmag::fem::Context &ctx) {
    ctx.mesh.n_nodes = 2;
    ctx.material_fields.material.saturation_magnetisation = 800e3;
}

void disabled_interfacial_dmi_is_zero() {
    fullmag::fem::Context ctx;
    make_context(ctx);
    ctx.dmi.interfacial_enabled = false;
    const std::vector<double> m = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
    };
    std::vector<double> h_dmi;
    double energy = 5.0;
    std::string error;

    check(
        fullmag::fem::compute_interfacial_dmi_field(ctx, m, h_dmi, &energy, error),
        "disabled interfacial DMI succeeds");
    check(h_dmi.size() == m.size(), "disabled interfacial DMI field size");
    check_zero_field(h_dmi, "disabled interfacial DMI field");
    check(energy == 0.0, "disabled interfacial DMI energy");
    check(error.empty(), "disabled interfacial DMI leaves error empty");
}

void disabled_bulk_dmi_is_zero() {
    fullmag::fem::Context ctx;
    make_context(ctx);
    ctx.dmi.bulk_enabled = false;
    const std::vector<double> m = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
    };
    std::vector<double> h_dmi;
    double energy = 5.0;
    std::string error;

    check(
        fullmag::fem::compute_bulk_dmi_field(ctx, m, h_dmi, &energy, error),
        "disabled bulk DMI succeeds");
    check(h_dmi.size() == m.size(), "disabled bulk DMI field size");
    check_zero_field(h_dmi, "disabled bulk DMI field");
    check(energy == 0.0, "disabled bulk DMI energy");
    check(error.empty(), "disabled bulk DMI leaves error empty");
}

void active_dmi_reports_mfem_requirement_without_stack() {
    fullmag::fem::Context ctx;
    make_context(ctx);
    ctx.dmi.interfacial_enabled = true;
    ctx.dmi.interfacial_D = 1.0e-3;
    const std::vector<double> m = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
    };
    std::vector<double> h_dmi;
    double energy = 0.0;
    std::string error;

#if FULLMAG_HAS_MFEM_STACK
    (void) ctx;
    (void) m;
    (void) h_dmi;
    (void) energy;
    (void) error;
#else
    check(
        !fullmag::fem::compute_interfacial_dmi_field(ctx, m, h_dmi, &energy, error),
        "active interfacial DMI requires MFEM");
    check(error.find("MFEM stack") != std::string::npos, "active interfacial DMI error");
#endif
}

void active_bulk_dmi_reports_mfem_requirement_without_stack() {
    fullmag::fem::Context ctx;
    make_context(ctx);
    ctx.dmi.bulk_enabled = true;
    ctx.dmi.bulk_D = 1.0e-3;
    const std::vector<double> m = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
    };
    std::vector<double> h_dmi;
    double energy = 0.0;
    std::string error;

#if FULLMAG_HAS_MFEM_STACK
    (void) ctx;
    (void) m;
    (void) h_dmi;
    (void) energy;
    (void) error;
#else
    check(
        !fullmag::fem::compute_bulk_dmi_field(ctx, m, h_dmi, &energy, error),
        "active bulk DMI requires MFEM");
    check(error.find("MFEM stack") != std::string::npos, "active bulk DMI error");
#endif
}

void dmi_plan_import_normalizes_interface_normal_and_defaults_zero() {
    fullmag::fem::Context ctx;
    fullmag_fem_plan_desc plan{};
    plan.has_interfacial_dmi = 1;
    plan.dmi_constant = 1.25e-3;
    plan.dmi_interface_normal[0] = 0.0;
    plan.dmi_interface_normal[1] = 0.0;
    plan.dmi_interface_normal[2] = 4.0;
    plan.has_bulk_dmi = 1;
    plan.bulk_dmi_constant = 2.5e-3;
    fullmag::fem::initialize_dmi_plan_fields(ctx, plan);
    fullmag::fem::initialize_rotated_dmi_plan_fields(ctx, 1, 3.75e-3);

    check(ctx.dmi.interfacial_enabled, "interfacial DMI flag copied");
    check(ctx.dmi.interfacial_D == 1.25e-3, "interfacial DMI constant copied");
    check(ctx.dmi.bulk_enabled, "bulk DMI flag copied");
    check(ctx.dmi.bulk_D == 2.5e-3, "bulk DMI constant copied");
    check(ctx.dmi.rotated_interfacial_enabled, "rotated-interfacial DMI flag copied");
    check(
        ctx.dmi.rotated_interfacial_D == 3.75e-3,
        "rotated-interfacial DMI constant copied");
    check(ctx.dmi.interface_normal[0] == 0.0, "DMI normal x normalized");
    check(ctx.dmi.interface_normal[1] == 0.0, "DMI normal y normalized");
    check(ctx.dmi.interface_normal[2] == 1.0, "DMI normal z normalized");

    fullmag_fem_plan_desc zero_normal_plan{};
    fullmag::fem::initialize_rotated_dmi_plan_fields(ctx, 0, 0.0);
    fullmag::fem::initialize_dmi_plan_fields(ctx, zero_normal_plan);
    check(!ctx.dmi.rotated_interfacial_enabled, "rotated-interfacial DMI defaults disabled");
    check(ctx.dmi.rotated_interfacial_D == 0.0, "rotated-interfacial DMI defaults zero");
    check(ctx.dmi.interface_normal[0] == 0.0, "zero DMI normal defaults x");
    check(ctx.dmi.interface_normal[1] == 0.0, "zero DMI normal defaults y");
    check(ctx.dmi.interface_normal[2] == 1.0, "zero DMI normal defaults z");
}

void dmi_cpu_reuses_preassembled_p1_csr_operator() {
    const std::filesystem::path root = fem_source_root();
    const std::string interfacial = read_text_file(
        root / "cpu" / "mfem" / "interactions" / "dmi_interfacial.cpp");
    const std::string bulk =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_bulk.cpp");
    const std::string workspace_header =
        read_text_file(root / "cpu" / "mfem" / "interactions" / "dmi_workspace.hpp");

    check(
        workspace_header.find("struct CpuDmiCsrCacheEntry") != std::string::npos &&
            workspace_header.find("interfacial_csr_cache") != std::string::npos &&
            workspace_header.find("bulk_csr_cache") != std::string::npos,
        "DMI workspace header must store reusable CPU P1 CSR operator caches");
    check(
        interfacial.find("build_gpu_dmi_csr_from_mfem(") != std::string::npos &&
            interfacial.find("interfacial_csr_cache") != std::string::npos,
        "interfacial CPU DMI must cache and apply the preassembled P1 CSR operator");
    check(
        bulk.find("build_gpu_dmi_csr_from_mfem(") != std::string::npos &&
            bulk.find("bulk_csr_cache") != std::string::npos,
        "bulk CPU DMI must cache and apply the preassembled P1 CSR operator");
}

#if FULLMAG_HAS_MFEM_STACK
void cpu_p1_csr_dmi_reuses_cache_and_tracks_parameter_updates() {
    fullmag::fem::Context ctx;
    constexpr int nx = 2;
    constexpr int ny = 2;
    constexpr int nz = 1;
    constexpr double L = 20.0e-9;
    const auto vid = [](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>((iz * (ny + 1) + iy) * (nx + 1) + ix);
    };
    const uint32_t n_nodes = static_cast<uint32_t>((nx + 1) * (ny + 1) * (nz + 1));
    ctx.mesh.n_nodes = n_nodes;
    ctx.mesh.nodes_xyz.resize(static_cast<size_t>(n_nodes) * 3u);
    std::vector<double> m(static_cast<size_t>(n_nodes) * 3u, 0.0);
    for (int iz = 0; iz <= nz; ++iz) {
        for (int iy = 0; iy <= ny; ++iy) {
            for (int ix = 0; ix <= nx; ++ix) {
                const uint32_t id = vid(ix, iy, iz);
                const size_t base = static_cast<size_t>(id) * 3u;
                const double x = L * static_cast<double>(ix) / static_cast<double>(nx);
                const double y = L * static_cast<double>(iy) / static_cast<double>(ny);
                const double z = 5.0e-9 * static_cast<double>(iz);
                ctx.mesh.nodes_xyz[base + 0u] = x;
                ctx.mesh.nodes_xyz[base + 1u] = y;
                ctx.mesh.nodes_xyz[base + 2u] = z;
                const double ax = 0.5 + 1.1 * (x / L) + 0.4 * (y / L);
                const double ay = -0.3 + 0.8 * (y / L) - 0.2 * (x / L);
                const double az = 0.9 - 0.3 * (x / L);
                const double inv = 1.0 / std::sqrt(ax * ax + ay * ay + az * az);
                m[base + 0u] = ax * inv;
                m[base + 1u] = ay * inv;
                m[base + 2u] = az * inv;
            }
        }
    }
    ctx.mesh.cell_offsets.push_back(0u);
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
                const std::array<std::array<uint32_t, 4>, 6> tets = {{
                    {v000, v100, v110, v111},
                    {v000, v110, v010, v111},
                    {v000, v010, v011, v111},
                    {v000, v011, v001, v111},
                    {v000, v001, v101, v111},
                    {v000, v101, v100, v111},
                }};
                for (const auto &tet : tets) {
                    ctx.mesh.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
                    ctx.mesh.cell_markers.push_back(1u);
                    for (uint32_t node : tet) {
                        ctx.mesh.cell_nodes.push_back(node);
                    }
                    ctx.mesh.cell_offsets.push_back(
                        static_cast<uint32_t>(ctx.mesh.cell_nodes.size()));
                }
            }
        }
    }
    ctx.mesh.n_elements = static_cast<uint32_t>(ctx.mesh.cell_types.size());
    ctx.mesh.magnetic_element_mask.assign(ctx.mesh.n_elements, 1u);
    ctx.mesh.magnetic_node_mask.assign(n_nodes, 1u);
    ctx.material_fields.material.saturation_magnetisation = 8.0e5;
    ctx.material_fields.material.exchange_stiffness = 1.3e-11;
    ctx.exchange.enabled = true;
    ctx.demag.enabled = false;
    ctx.state.m_xyz = m;
    ctx.dmi.interfacial_enabled = true;
    ctx.dmi.interfacial_D = 1.5e-3;
    ctx.dmi.rotated_interfacial_enabled = true;
    ctx.dmi.rotated_interfacial_D = -0.5e-3;
    ctx.dmi.interface_normal = {0.0, 0.0, 1.0};
    ctx.dmi.bulk_enabled = true;
    ctx.dmi.bulk_D = 2.0e-3;

    std::string error;
    check(fullmag::fem::context_initialize_mfem(ctx, error), error.c_str());

    std::vector<double> h_int_1, h_int_2, h_int_scaled;
    double e_int_1 = 0.0, e_int_2 = 0.0, e_int_scaled = 0.0;
    check(fullmag::fem::compute_interfacial_dmi_field(ctx, m, h_int_1, &e_int_1, error),
          error.c_str());
    check(fullmag::fem::compute_interfacial_dmi_field(ctx, m, h_int_2, &e_int_2, error),
          error.c_str());
    check(h_int_1 == h_int_2 && e_int_1 == e_int_2 && std::isfinite(e_int_1),
          "repeated P1 CSR interfacial DMI calls must be bitwise deterministic");

    ctx.dmi.interfacial_D *= 2.0;
    ctx.dmi.rotated_interfacial_D *= 2.0;
    check(fullmag::fem::compute_interfacial_dmi_field(ctx, m, h_int_scaled, &e_int_scaled, error),
          error.c_str());
    check(std::abs(e_int_scaled - 2.0 * e_int_1) <= 1.0e-12 * std::max(1.0e-30, std::abs(e_int_1)),
          "mutating interfacial DMI constants must invalidate CSR cache and scale energy");
    for (size_t i = 0; i < h_int_1.size(); ++i) {
        const double scale = std::max(1.0, std::abs(h_int_1[i]));
        check(std::abs(h_int_scaled[i] - 2.0 * h_int_1[i]) <= 1.0e-12 * scale,
              "mutating interfacial DMI constants must invalidate CSR cache and scale field");
    }

    std::vector<double> h_bulk_1, h_bulk_2, h_bulk_scaled;
    double e_bulk_1 = 0.0, e_bulk_2 = 0.0, e_bulk_scaled = 0.0;
    check(fullmag::fem::compute_bulk_dmi_field(ctx, m, h_bulk_1, &e_bulk_1, error),
          error.c_str());
    check(fullmag::fem::compute_bulk_dmi_field(ctx, m, h_bulk_2, &e_bulk_2, error),
          error.c_str());
    check(h_bulk_1 == h_bulk_2 && e_bulk_1 == e_bulk_2 && std::isfinite(e_bulk_1),
          "repeated P1 CSR bulk DMI calls must be bitwise deterministic");

    ctx.dmi.bulk_D *= -3.0;
    check(fullmag::fem::compute_bulk_dmi_field(ctx, m, h_bulk_scaled, &e_bulk_scaled, error),
          error.c_str());
    check(std::abs(e_bulk_scaled + 3.0 * e_bulk_1) <= 1.0e-12 * std::max(1.0e-30, std::abs(e_bulk_1)),
          "mutating bulk DMI constant must invalidate CSR cache and scale energy");
    for (size_t i = 0; i < h_bulk_1.size(); ++i) {
        const double scale = std::max(1.0, std::abs(h_bulk_1[i]));
        check(std::abs(h_bulk_scaled[i] + 3.0 * h_bulk_1[i]) <= 1.0e-12 * scale,
              "mutating bulk DMI constant must invalidate CSR cache and scale field");
    }

    fullmag::fem::context_destroy_mfem(ctx);
}
#endif

} // namespace

int main() {
    dmi_workspace_is_owned_by_workspace_module();
    dmi_plan_fields_are_owned_by_dmi_module();
    dmi_source_files_document_module_boundaries();
    rotated_dmi_tangent_activation_is_independent_of_conventional_dmi();
    dmi_leaf_headers_document_non_owning_boundaries();
    dmi_element_loops_are_parallelized_with_thread_local_residuals();
    dmi_periodic_projection_has_one_owner();
    dmi_runtime_state_is_owned_by_aggregate_module();
    bulk_dmi_is_owned_by_bulk_module();
    interfacial_dmi_is_owned_by_interfacial_module();
    dmi_cpu_reuses_preassembled_p1_csr_operator();
    disabled_interfacial_dmi_is_zero();
    disabled_bulk_dmi_is_zero();
    active_dmi_reports_mfem_requirement_without_stack();
    active_bulk_dmi_reports_mfem_requirement_without_stack();
    dmi_plan_import_normalizes_interface_normal_and_defaults_zero();
#if FULLMAG_HAS_MFEM_STACK
    cpu_p1_csr_dmi_reuses_cache_and_tracks_parameter_updates();
#endif
    return 0;
}
