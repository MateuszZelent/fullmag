#include "fullmag_fem_driven_orbit.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <vector>

namespace {

constexpr std::size_t kNodeCount = 4;
constexpr std::size_t kFieldLength = 3 * kNodeCount;
constexpr std::size_t kOutputPhases = 64;
constexpr double kMu0 = 1.2566370614359173e-6;
constexpr double kMs = 6.0e5;
constexpr double kGamma0 = 2.211e5;
constexpr double kBiasField = 6.0e4;
constexpr double kAnisotropyField = 4.0e4;
constexpr double kAlpha = 0.018;
constexpr double kHref = 1.0e5;
constexpr double kDrive = 900.0;
constexpr double kOmegaReference = kGamma0 * kHref;
constexpr double kStopFrequency = 0.90 * kOmegaReference;
constexpr double kPi = 3.1415926535897932384626433832795;
constexpr double kEdge = 12.0e-9;

const std::array<double, kFieldLength> kNodes = {
    0.0, 0.0, 0.0,
    kEdge, 0.0, 0.0,
    0.0, kEdge, 0.0,
    0.0, 0.0, kEdge,
};
const std::array<uint32_t, 4> kElements = {0, 1, 2, 3};
const std::array<uint32_t, 1> kCellTypes = {FULLMAG_FEM_CELL_TET4};
const std::array<uint32_t, 2> kCellOffsets = {0, 4};
const std::array<uint64_t, 1> kCellOrdinals = {0};
const std::array<uint32_t, 1> kElementMarkers = {1};
const std::array<uint32_t, 12> kBoundaryFaces = {
    0, 2, 1,
    0, 1, 3,
    0, 3, 2,
    1, 2, 3,
};
const std::array<uint32_t, 4> kBoundaryMarkers = {1, 1, 1, 1};
const std::array<uint32_t, 4> kFacetTypes = {
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3};
const std::array<uint32_t, 4> kFacetRoles = {
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR};
const std::array<uint32_t, 5> kFacetOffsets = {0, 3, 6, 9, 12};
const std::array<uint64_t, 4> kFacetOrdinals = {0, 1, 2, 3};

void check(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "driven_orbit_abi_contract: %s\n", message);
        std::exit(1);
    }
}

double scalar_orbit_residual(double mz, double normalized_omega) {
    const double alpha_scaled = kAlpha * normalized_omega * mz;
    const double longitudinal = 0.6 + 0.4 * mz - normalized_omega;
    const double drive = kDrive / kHref;
    return (1.0 - mz * mz) *
            (longitudinal * longitudinal + alpha_scaled * alpha_scaled) -
        drive * drive * mz * mz;
}

fullmag_fem_plan_desc rotating_drive_tetrahedron(
    const std::array<double, kFieldLength> &reference) {
    fullmag_fem_plan_desc plan{};
    plan.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    plan.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
    plan.mesh.nodes_xyz = kNodes.data();
    plan.mesh.nodes_xyz_len = kNodes.size();
    plan.mesh.cell_types = kCellTypes.data();
    plan.mesh.cell_types_len = kCellTypes.size();
    plan.mesh.cell_offsets = kCellOffsets.data();
    plan.mesh.cell_offsets_len = kCellOffsets.size();
    plan.mesh.cell_nodes = kElements.data();
    plan.mesh.cell_nodes_len = kElements.size();
    plan.mesh.cell_global_ordinals = kCellOrdinals.data();
    plan.mesh.cell_global_ordinals_len = kCellOrdinals.size();
    plan.mesh.cell_markers = kElementMarkers.data();
    plan.mesh.cell_markers_len = kElementMarkers.size();
    plan.mesh.facet_types = kFacetTypes.data();
    plan.mesh.facet_types_len = kFacetTypes.size();
    plan.mesh.facet_roles = kFacetRoles.data();
    plan.mesh.facet_roles_len = kFacetRoles.size();
    plan.mesh.facet_offsets = kFacetOffsets.data();
    plan.mesh.facet_offsets_len = kFacetOffsets.size();
    plan.mesh.facet_nodes = kBoundaryFaces.data();
    plan.mesh.facet_nodes_len = kBoundaryFaces.size();
    plan.mesh.facet_global_ordinals = kFacetOrdinals.data();
    plan.mesh.facet_global_ordinals_len = kFacetOrdinals.size();
    plan.mesh.facet_markers = kBoundaryMarkers.data();
    plan.mesh.facet_markers_len = kBoundaryMarkers.size();
    plan.material.saturation_magnetisation = kMs;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = kAlpha;
    plan.material.gyromagnetic_ratio = kGamma0;
    plan.fe_order = 1;
    plan.hmax = kEdge;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    // Exchange leaves the exact uniform orbit unchanged and adds stiffness
    // to nonuniform perturbations during the full FEM Newton solve.
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.initial_magnetization_xyz = reference.data();
    plan.initial_magnetization_len = reference.size();
    plan.dt_seconds = 1e-14;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.has_external_field = 1;
    plan.external_field_am[2] = kBiasField;
    plan.has_uniaxial_anisotropy = 1;
    plan.uniaxial_anisotropy_constant = 0.5 * kMu0 * kMs * kAnisotropyField;
    plan.anisotropy_axis[2] = 1.0;
    plan.has_precession_enabled = 1;
    plan.precession_enabled = 1;
    return plan;
}

struct BranchTrace {
    std::uint64_t next_index = 0;
    std::vector<uint32_t> fold_kinds;
    bool reached_stop = false;
};

int accept_certified_point(
    void *user_data,
    const fullmag_fem_driven_orbit_point_v1 *point,
    const double *samples,
    uint64_t samples_len) {
    auto &trace = *static_cast<BranchTrace *>(user_data);
    check(point != nullptr, "accepted-point metadata must be non-null");
    check(samples != nullptr, "accepted phase samples must be non-null");
    check(point->abi_version == FULLMAG_FEM_DRIVEN_ORBIT_POINT_ABI_V1 &&
              point->struct_size == sizeof(*point),
          "accepted-point metadata must match ABI v1");
    check(point->point_index == trace.next_index++, "callback points must remain in branch order");
    check(point->node_count == kNodeCount && point->output_phase_count == kOutputPhases,
          "callback samples must use the requested full-mesh dimensions");
    check(samples_len == kOutputPhases * kFieldLength,
          "callback sample length must be phase-major full-mesh xyz");
    check(point->phase_samples >= 4 * point->harmonics + 1 &&
              point->validation_samples >= 2 * point->phase_samples + 1,
          "the callback must publish resolved collocation and validation grids");
    check(std::isfinite(point->angular_frequency_rad_s) && point->angular_frequency_rad_s > 0.0,
          "accepted frequency must be finite and positive");
    check(point->drive_scale == 1.0, "accepted FRC points must use the explicit full RF amplitude");
    check(point->relative_gilbert_residual <= 1e-8 &&
              std::isfinite(point->relative_gilbert_residual),
          "every callback point must pass the independent Gilbert-LLG residual gate");
    check(std::isfinite(point->projected_residual) && point->projected_residual >= 0.0,
          "projected residual must be finite and non-negative");

    const double normalized_omega = point->angular_frequency_rad_s / kOmegaReference;
    for (std::size_t phase_index = 0; phase_index < kOutputPhases; ++phase_index) {
        const double phase = 2.0 * kPi * static_cast<double>(phase_index) /
            static_cast<double>(kOutputPhases);
        const double cosine = std::cos(phase);
        const double sine = std::sin(phase);
        const double *first = samples + phase_index * kFieldLength;
        for (std::size_t node = 0; node < kNodeCount; ++node) {
            const double *m = first + 3 * node;
            const double norm = std::hypot(m[0], m[1], m[2]);
            check(std::isfinite(norm) && std::abs(norm - 1.0) < 2e-7,
                  "every phase sample must stay on the unit sphere");
            for (std::size_t other = 1; other < kNodeCount; ++other) {
                const double *candidate = first + 3 * other;
                check(std::max({std::abs(m[0] - candidate[0]),
                                std::abs(m[1] - candidate[1]),
                                std::abs(m[2] - candidate[2])}) < 2e-7,
                      "the uniform tetrahedral macrospin orbit must remain spatially uniform");
            }
            const double local_mz = m[2];
            const double drive = kDrive / kHref;
            const double longitudinal = 0.6 + 0.4 * local_mz - normalized_omega;
            const double scalar_residual = scalar_orbit_residual(local_mz, normalized_omega);
            check(std::abs(scalar_residual) < 2e-7,
                  "each FEM sample must satisfy the independent rotating-Gilbert scalar oracle");
            const double rotating_x = (1.0 - local_mz * local_mz) * longitudinal /
                (drive * local_mz);
            const double rotating_y = -kAlpha * normalized_omega *
                (1.0 - local_mz * local_mz) / drive;
            const double expected_x = rotating_x * cosine - rotating_y * sine;
            const double expected_y = rotating_x * sine + rotating_y * cosine;
            check(std::abs(m[0] - expected_x) < 2e-5 && std::abs(m[1] - expected_y) < 2e-5,
                  "the phase-resolved samples must match the exact rotating-drive macrospin orbit");
        }
    }

    if (point->has_frequency_fold_bracket != 0) {
        check(point->fold_right_point_index == point->point_index &&
                  point->fold_turning_point_index + 1 == point->fold_right_point_index &&
                  point->fold_left_point_index + 2 == point->fold_right_point_index,
              "fold brackets must reference three consecutive accepted branch points");
        check(point->fold_arclength_lower >= 0.0 &&
                  point->fold_arclength_lower < point->fold_arclength_upper,
              "fold brackets must preserve ordered arclength bounds");
        check(point->fold_frequency_lower_rad_s > 0.0 &&
                  point->fold_frequency_lower_rad_s <= point->fold_frequency_upper_rad_s,
              "fold brackets must preserve an ordered positive frequency envelope");
        trace.fold_kinds.push_back(point->fold_kind);
    }
    trace.reached_stop = point->caller_may_complete != 0 &&
        point->angular_frequency_rad_s <= kStopFrequency;
    if (trace.reached_stop) {
        check(trace.fold_kinds.size() == 2,
              "the FRC must pass both certified fold brackets before the stop crossing");
        check(trace.fold_kinds[0] == FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MINIMUM &&
                  trace.fold_kinds[1] == FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MAXIMUM,
              "decreasing-frequency branch must report minimum then maximum fold");
        return FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_COMPLETE;
    }
    return FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_CONTINUE;
}

void test_rotating_drive_frc_abi() {
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kNodeCount; ++node) {
        reference[3 * node + 2] = 1.0;
    }
    const auto plan = rotating_drive_tetrahedron(reference);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    fullmag_fem_driven_orbit_request_v1 request{};
    request.abi_version = FULLMAG_FEM_DRIVEN_ORBIT_ABI_V1;
    request.struct_size = sizeof(request);
    request.harmonics = 1;
    request.phase_samples = 64;
    request.validation_samples = 129;
    request.output_phase_count = kOutputPhases;
    request.max_newton_iterations = 20;
    request.drive_ramp_steps = 16;
    request.max_branch_steps = 160;
    request.node_count = kNodeCount;
    request.newton_rtol = 1e-10;
    request.llg_residual_rtol = 1e-8;
    request.drive_cos_a_per_m_xyz[0] = kDrive;
    request.drive_sin_a_per_m_xyz[1] = kDrive;
    request.first_frequency_rad_s = 1.05 * kOmegaReference;
    request.second_frequency_rad_s = 0.99 * request.first_frequency_rad_s;
    request.initial_arc_step = 0.01;
    request.min_arc_step = 1e-5;
    request.max_arc_step = 0.05;
    request.physics_fingerprint[0] = 0x7f;

    BranchTrace trace;
    fullmag_fem_driven_orbit_summary_v1 summary{};
    const int status = fullmag_fem_backend_trace_driven_orbit_v1(
        backend.get(), &request, accept_certified_point, &trace, &summary);
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(trace.reached_stop && trace.next_index == summary.accepted_point_count,
          "the ABI must complete only after publishing the requested stop-frequency crossing");
    check(summary.abi_version == FULLMAG_FEM_DRIVEN_ORBIT_SUMMARY_ABI_V1 &&
              summary.struct_size == sizeof(summary) &&
              summary.branch_status == FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_COMPLETED,
          "branch summary must certify successful continuation");
    check(summary.accepted_point_count >= 5 && summary.accepted_palc_step_count >= 3,
          "the reported branch must contain both fixed-frequency anchors and PALC points");

    std::array<double, kFieldLength> copied{};
    check(fullmag_fem_backend_copy_field_f64(
              backend.get(), FULLMAG_FEM_OBSERVABLE_M, copied.data(), copied.size()) == FULLMAG_FEM_OK,
          "Failed to read the accepted magnetization after FRC computation");
    check(copied == reference,
          "FRC field binding and accepted-point streaming must not mutate native accepted M");

    auto invalid_request = request;
    invalid_request.drive_cos_a_per_m_xyz[0] = 0.0;
    invalid_request.drive_sin_a_per_m_xyz[1] = 0.0;
    BranchTrace invalid_trace;
    check(fullmag_fem_backend_trace_driven_orbit_v1(
              backend.get(), &invalid_request, accept_certified_point, &invalid_trace, &summary) ==
              FULLMAG_FEM_ERR_INVALID,
          "an absent RF request must fail closed");
    check(invalid_trace.next_index == 0 && copied == reference,
          "invalid RF must publish no points and leave accepted M unchanged");

    int poll_count = 0;
    check(fullmag_fem_backend_set_interrupt_poll(
              backend.get(), [](void *count) { return ++*static_cast<int *>(count) ? 1 : 0; },
              &poll_count) == FULLMAG_FEM_OK,
          "Failed to register a native cancellation callback");
    BranchTrace cancelled_trace;
    check(fullmag_fem_backend_trace_driven_orbit_v1(
              backend.get(), &request, accept_certified_point, &cancelled_trace, &summary) ==
              FULLMAG_FEM_ERR_INTERRUPTED,
          "native backend cancellation must interrupt the FRC trace");
    check(cancelled_trace.next_index == 0,
          "cancellation before work must not publish accepted orbit points");
    check(fullmag_fem_backend_set_interrupt_poll(backend.get(), nullptr, nullptr) == FULLMAG_FEM_OK,
          "Failed to clear the native cancellation callback");
    copied.fill(0.0);
    check(fullmag_fem_backend_copy_field_f64(
              backend.get(), FULLMAG_FEM_OBSERVABLE_M, copied.data(), copied.size()) == FULLMAG_FEM_OK &&
              copied == reference,
          "cancellation must leave the accepted magnetization untouched");
}

} // namespace

int main() {
    test_rotating_drive_frc_abi();
    return 0;
}
