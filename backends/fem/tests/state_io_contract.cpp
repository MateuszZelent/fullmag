/*
 * state_io_contract.cpp - native FEM runtime state I/O contracts.
 */

#include "context.hpp"
#include "cpu/mfem/runtime/state_io.hpp"

#include <cstdio>
#include <cstdlib>
#include <cmath>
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

void context_state_io_is_owned_by_runtime_module() {
    const std::filesystem::path root = fem_source_root();
    const std::string context = read_text_file(root / "src" / "context.cpp");
    const std::string context_header = read_text_file(root / "include" / "context.hpp");
    const std::string state_io =
        read_text_file(root / "cpu" / "mfem" / "runtime" / "state_io.cpp");
    const std::string state_io_header =
        read_text_file(root / "cpu" / "mfem" / "runtime" / "state_io.hpp");

    check(
        context.find("bool context_sync_gpu_magnetization_to_host(") == std::string::npos,
        "GPU magnetization readback must not be defined in context.cpp");
    check(
        context.find("int context_copy_field_f64(") == std::string::npos,
        "observable field copy must not be defined in context.cpp");
    check(
        context.find("int context_upload_magnetization_f64(") == std::string::npos,
        "magnetization upload must not be defined in context.cpp");
    check(
        context_header.find("context_sync_gpu_magnetization_to_host") == std::string::npos,
        "GPU magnetization readback declaration must not live in context.hpp");
    check(
        context_header.find("context_copy_field_f64") == std::string::npos,
        "observable field copy declaration must not live in context.hpp");
    check(
        context_header.find("context_upload_magnetization_f64") == std::string::npos,
        "magnetization upload declaration must not live in context.hpp");
    check(
        state_io.find("bool context_sync_gpu_magnetization_to_host(") != std::string::npos,
        "GPU magnetization readback must be defined in state_io.cpp");
    check(
        state_io.find("int context_copy_field_f64(") != std::string::npos,
        "observable field copy must be defined in state_io.cpp");
    check(
        state_io.find("int context_upload_magnetization_f64(") != std::string::npos,
        "magnetization upload must be defined in state_io.cpp");
    check(
        state_io_header.find("Synchronize and expose native FEM context state I/O") !=
            std::string::npos,
        "state_io header must document runtime state I/O ownership");

    const std::string stage_compute = read_text_file(
        root / "gpu" / "cuda" / "demag_poisson" / "stage_compute.cpp");
    check(
        state_io.find("gpu_state_download_component_aos_packed(") != std::string::npos &&
            state_io.find("gpu_state_download_magnetization_aos_packed(") !=
                std::string::npos &&
            state_io.find("gpu_state_upload_magnetization_aos_packed(") !=
                std::string::npos &&
            state_io.find("ctx.gpu_state.cuda.compute_stream") != std::string::npos,
        "state_io GPU transfer paths must use packed device AoS/SoA helpers on compute_stream");
    const std::size_t visual_pos =
        stage_compute.find("bool recover_device_demag_visual_field(");
    const std::size_t next_pos =
        stage_compute.find("bool reduce_device_demag_robin_boundary_energy(", visual_pos);
    check(
        visual_pos != std::string::npos && next_pos != std::string::npos &&
            next_pos > visual_pos,
        "stage_compute must define recover_device_demag_visual_field");
    const std::string visual_body =
        stage_compute.substr(visual_pos, next_pos - visual_pos);
    check(
        visual_body.find("gpu_state_download_component_aos_packed(") !=
                std::string::npos &&
            visual_body.find("raw_stream") != std::string::npos &&
            visual_body.find("cudaStreamSynchronize(") == std::string::npos,
        "recover_device_demag_visual_field must download via packed AoS helper on raw_stream without redundant pre-copy sync");
}

void observable_copy_prefers_visual_demag_and_effective_fields() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 2;
    ctx.demag.h_xyz = {1.0, 2.0, 3.0, 4.0, 5.0, 6.0};
    ctx.demag.h_visual_xyz = {11.0, 12.0, 13.0, 14.0, 15.0, 16.0};
    ctx.effective_field.h_xyz = {21.0, 22.0, 23.0, 24.0, 25.0, 26.0};
    ctx.effective_field.h_visual_xyz = {31.0, 32.0, 33.0, 34.0, 35.0, 36.0};
    ctx.gpu_state.device.lifecycle.allocated = true;

    double out[6] = {};
    std::string error;
    check(
        fullmag::fem::context_copy_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_DEMAG,
            out,
            6,
            error) == FULLMAG_FEM_OK,
        "visual demag field copy should succeed without downloading the masked GPU field");
    check(out[0] == 11.0 && out[5] == 16.0, "demag copy must prefer visual field");
    check(
        ctx.transfer_audit.audit.counters.d2h_bytes == sizeof(out) &&
            ctx.transfer_audit.audit.counters.host_read_count == 1,
        "observable copy must record D2H transfer audit");

    check(
        fullmag::fem::context_copy_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_EFF,
            out,
            6,
            error) == FULLMAG_FEM_OK,
        "visual effective field copy should succeed without downloading the masked GPU field");
    check(out[0] == 31.0 && out[5] == 36.0, "effective field copy must prefer visual field");
}

void linearization_copy_uses_llg_demag_and_effective_fields() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 2;
    ctx.demag.h_xyz = {1.0, 2.0, 3.0, 4.0, 5.0, 6.0};
    ctx.demag.h_visual_xyz = {11.0, 12.0, 13.0, 14.0, 15.0, 16.0};
    ctx.effective_field.h_xyz = {21.0, 22.0, 23.0, 24.0, 25.0, 26.0};
    ctx.effective_field.h_visual_xyz = {31.0, 32.0, 33.0, 34.0, 35.0, 36.0};

    double out[6] = {};
    std::string error;
    check(
        fullmag::fem::context_copy_linearization_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_DEMAG,
            out,
            6,
            error) == FULLMAG_FEM_OK,
        "linearization demag field copy should succeed");
    check(out[0] == 1.0 && out[5] == 6.0,
          "linearization demag copy must use the magnetic-domain LLG field");

    check(
        fullmag::fem::context_copy_linearization_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_EFF,
            out,
            6,
            error) == FULLMAG_FEM_OK,
        "linearization effective field copy should succeed");
    check(out[0] == 21.0 && out[5] == 26.0,
          "linearization effective-field copy must use the magnetic-domain LLG field");
}

void linearization_copy_supports_cubic_anisotropy_and_dmi_fields() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 2;
    ctx.anisotropy.h_cubic_xyz = {101.0, 102.0, 103.0, 104.0, 105.0, 106.0};
    ctx.dmi.h_interfacial_xyz = {201.0, 202.0, 203.0, 204.0, 205.0, 206.0};
    ctx.dmi.h_bulk_xyz = {301.0, 302.0, 303.0, 304.0, 305.0, 306.0};

    double out[6] = {};
    std::string error;
    check(
        fullmag::fem::context_copy_linearization_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC,
            out,
            6,
            error) == FULLMAG_FEM_OK,
        "linearization cubic anisotropy field copy should succeed");
    check(out[0] == 101.0 && out[5] == 106.0,
          "linearization cubic anisotropy copy must return h_cubic_xyz");

    check(
        fullmag::fem::context_copy_linearization_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_DMI,
            out,
            6,
            error) == FULLMAG_FEM_OK,
        "linearization interfacial DMI field copy should succeed");
    check(out[0] == 201.0 && out[5] == 206.0,
          "linearization interfacial DMI copy must return h_interfacial_xyz");

    check(
        fullmag::fem::context_copy_linearization_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_DMI_BULK,
            out,
            6,
            error) == FULLMAG_FEM_OK,
        "linearization bulk DMI field copy should succeed");
    check(out[0] == 301.0 && out[5] == 306.0,
          "linearization bulk DMI copy must return h_bulk_xyz");

    check(
        fullmag::fem::context_copy_linearization_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_H_THERM,
            out,
            6,
            error) == FULLMAG_FEM_ERR_INVALID,
        "unsupported observable must remain rejected by linearization field copy");
}

void upload_magnetization_updates_host_state_and_invalidates_runtime_caches() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 2;
    ctx.mesh.periodic_reduced_node = {0u, 0u};
    ctx.mesh.periodic_representative_nodes = {0u};
    ctx.mesh.periodic_reduced_node_count = 1u;
    ctx.mesh.periodic_map_revision = 1u;
    ctx.zeeman.has_external_field = true;
    ctx.exchange.enabled = false;
    ctx.demag.enabled = false;
    ctx.zeeman.h_ext_xyz = {1.0, 0.0, 0.0, 0.0, 1.0, 0.0};
    ctx.exchange.h_xyz.assign(6, 9.0);
    ctx.demag.h_xyz.assign(6, 8.0);
    ctx.effective_field.h_xyz.assign(6, 7.0);
    ctx.thermal_brown.h_xyz.assign(6, 6.0);
    ctx.stepper.workspace.fsal_valid = true;
    ctx.adaptive_dt.prev_error_norm = 0.5;
    ctx.adaptive_dt.has_prev_error_norm = true;
    ctx.demag.cache_valid = true;
    ctx.demag.last_refresh_time = 4.0;
    ctx.thermal_brown.sigma = 5.0;
    ctx.thermal_brown.last_refresh_time = 2.0;
    ctx.thermal_brown.last_refresh_dt = 3.0;

    const double m_xyz[] = {
        0.0, 0.0, 5.0,
        2.0, 0.0, 0.0,
    };
    std::string error;
    check(
        fullmag::fem::context_upload_magnetization_f64(ctx, m_xyz, 6, error) ==
            FULLMAG_FEM_OK,
        "host-resident magnetization upload should succeed");
    const std::vector<double> expected_m = {
        0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,
    };
    check(ctx.state.m_xyz == expected_m, "magnetization normalized and periodic-projected");
    check(!ctx.stepper.workspace.fsal_valid, "FSAL cache invalidated");
    check(ctx.adaptive_dt.prev_error_norm == 1.0, "adaptive previous error reset");
    check(!ctx.adaptive_dt.has_prev_error_norm, "adaptive PI history activation reset");
    check(!ctx.demag.cache_valid, "demag cache invalidated");
    check(ctx.demag.last_refresh_time == -1.0, "demag refresh timestamp reset");
    check(ctx.exchange.h_xyz == std::vector<double>(6, 0.0), "disabled exchange field zeroed");
    check(ctx.demag.h_xyz == std::vector<double>(6, 0.0), "disabled demag field zeroed");
    const std::vector<double> expected_h_eff = {
        1.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
    };
    check(ctx.effective_field.h_xyz == expected_h_eff, "H_eff seeded and periodic-projected from external field");
    check(ctx.thermal_brown.sigma == 0.0, "thermal sigma reset");
    check(ctx.thermal_brown.last_refresh_time == -1.0, "thermal refresh time reset");
    check(ctx.thermal_brown.last_refresh_dt == -1.0, "thermal refresh dt reset");
    for (double value : ctx.thermal_brown.h_xyz) {
        check(value == 0.0, "thermal field zeroed on upload");
    }
    check(
        ctx.transfer_audit.audit.counters.h2d_bytes == sizeof(m_xyz) &&
            ctx.transfer_audit.audit.counters.host_write_count == 1,
        "host-resident upload must record H2D transfer audit");
}

void upload_rejects_zero_active_magnetization() {
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = 1;
    ctx.zeeman.has_external_field = false;
    ctx.exchange.enabled = false;
    ctx.demag.enabled = false;
    const double m_xyz[] = {0.0, 0.0, 0.0};
    std::string error;
    check(
        fullmag::fem::context_upload_magnetization_f64(ctx, m_xyz, 3, error) ==
            FULLMAG_FEM_ERR_INVALID,
        "zero active upload must be rejected");
    check(
        error.find("zero, subnormal, or invalid magnetization norm") != std::string::npos,
        "zero active upload error string");
}

void torque_observable_is_computed_in_native_state_io() {
    fullmag::fem::Context ctx;
    constexpr double mu0 = 1.2566370614359172953850573533118e-6;
    ctx.mesh.n_nodes = 1;
    ctx.state.m_xyz = {1.0, 0.0, 0.0};
    ctx.effective_field.h_xyz = {0.0, 1.0 / mu0, 0.0};
    ctx.material_fields.material.damping = 0.5;

    double out[3] = {};
    std::string error;
    check(
        fullmag::fem::context_copy_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_TORQUE,
            out,
            3,
            error) == FULLMAG_FEM_OK,
        "native torque observable copy should succeed");
    check(std::abs(out[0]) < 1e-12, "torque x component");
    check(std::abs(out[1] - 0.4) < 1e-12, "torque y component");
    check(std::abs(out[2] + 0.8) < 1e-12, "torque z component");
}

void torque_observable_uses_per_node_damping_field() {
    fullmag::fem::Context ctx;
    constexpr double mu0 = 1.2566370614359172953850573533118e-6;
    ctx.mesh.n_nodes = 3;
    ctx.mesh.magnetic_node_mask = {1u, 1u, 0u};
    ctx.state.m_xyz = {
        1.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 0.0, 0.0,
    };
    ctx.effective_field.h_xyz = {
        0.0, 1.0 / mu0, 0.0,
        0.0, 1.0 / mu0, 0.0,
        0.0, 1.0 / mu0, 0.0,
    };
    ctx.material_fields.material.damping = 0.5;
    ctx.material_fields.alpha_field = {0.0, 1.0, 0.5};

    double out[9] = {};
    std::string error;
    check(
        fullmag::fem::context_copy_field_f64(
            ctx,
            FULLMAG_FEM_OBSERVABLE_TORQUE,
            out,
            9,
            error) == FULLMAG_FEM_OK,
        "native torque observable copy with per-node damping should succeed");

    check(std::abs(out[0]) < 1e-12, "alpha=0 torque x component");
    check(std::abs(out[1]) < 1e-12, "alpha=0 torque y component");
    check(std::abs(out[2] + 1.0) < 1e-12, "alpha=0 torque z component");
    check(std::abs(out[3]) < 1e-12, "alpha=1 torque x component");
    check(std::abs(out[4] - 0.5) < 1e-12, "alpha=1 torque y component");
    check(std::abs(out[5] + 0.5) < 1e-12, "alpha=1 torque z component");
    check(std::abs(out[6]) < 1e-12, "nonmagnetic torque x component");
    check(std::abs(out[7]) < 1e-12, "nonmagnetic torque y component");
    check(std::abs(out[8]) < 1e-12, "nonmagnetic torque z component");
}

} // namespace

int main(int argc, char **argv) {
    if (argc == 2 && std::string(argv[1]) == "--torque-only") {
        torque_observable_is_computed_in_native_state_io();
        torque_observable_uses_per_node_damping_field();
        return 0;
    }
    if (argc != 1) {
        std::fprintf(stderr, "usage: fem_state_io_contract [--torque-only]\n");
        return 2;
    }

    context_state_io_is_owned_by_runtime_module();
    observable_copy_prefers_visual_demag_and_effective_fields();
    linearization_copy_uses_llg_demag_and_effective_fields();
    linearization_copy_supports_cubic_anisotropy_and_dmi_fields();
    upload_magnetization_updates_host_state_and_invalidates_runtime_caches();
    upload_rejects_zero_active_magnetization();
    torque_observable_is_computed_in_native_state_io();
    torque_observable_uses_per_node_damping_field();
    return 0;
}
